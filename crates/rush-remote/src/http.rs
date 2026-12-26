//! The little of HTTP/1.1 serve needs, on std's sockets: a thread per
//! connection, requests read whole (a body by its Content-Length), and a
//! response either whole or streamed until the client goes (Server-Sent
//! Events). Nothing runs while no request comes: the accept blocks.
//! Stands in for Go's net/http server as server.go's Run uses it
//! (ReadHeaderTimeout 10s, Shutdown on the end).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use flate2::Compression;
use flate2::write::GzEncoder;

use crate::ctx::Ctx;

/// The most a request's body may be: an op's, its images base64 in it
/// (server.go opMost), and a little.
pub const BODY_MOST: usize = (64 << 20) + 1024;

/// One request.
pub struct Request {
    pub method: String,
    /// The path as sent, before its query.
    pub path: String,
    pub query: String,
    /// Names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Over TLS: never, here; what's in front of serve says so in a header.
    pub tls: bool,
    /// Ends when the server does, or what owns the request ends it.
    pub ctx: Ctx,
    /// The body was longer than BODY_MOST.
    pub too_big: bool,
    /// Where its body ends can't be told for sure, so it isn't answered.
    pub unclear: bool,
}

impl Request {
    /// A request for tests and for handing on.
    pub fn new(method: &str, target: &str) -> Request {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        Request {
            method: method.into(),
            path: path.into(),
            query: query.into(),
            headers: Vec::new(),
            body: Vec::new(),
            tls: false,
            ctx: Ctx::new(),
            too_big: false,
            unclear: false,
        }
    }

    /// With header name set to v.
    pub fn with_header(mut self, name: &str, v: &str) -> Request {
        self.headers
            .push((name.to_ascii_lowercase(), v.to_string()));
        self
    }

    /// With body b.
    pub fn with_body(mut self, b: impl Into<Vec<u8>>) -> Request {
        self.body = b.into();
        self
    }

    /// Header name's first value, "" when it has none.
    pub fn header(&self, name: &str) -> &str {
        let name = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(n, _)| *n == name)
            .map_or("", |(_, v)| v.as_str())
    }

    /// The cookie called name.
    pub fn cookie(&self, name: &str) -> Option<String> {
        for (n, v) in &self.headers {
            if n != "cookie" {
                continue;
            }
            for part in v.split(';') {
                if let Some((k, v)) = part.trim().split_once('=')
                    && k.trim() == name
                {
                    let v = v.trim();
                    let v = v
                        .strip_prefix('"')
                        .and_then(|v| v.strip_suffix('"'))
                        .unwrap_or(v);
                    return Some(v.to_string());
                }
            }
        }
        None
    }

    /// Query parameter k's value.
    pub fn query_get(&self, k: &str) -> Option<String> {
        self.query.split('&').find_map(|kv| {
            let (a, b) = kv.split_once('=').unwrap_or((kv, ""));
            (unescape(a) == k).then(|| unescape(b))
        })
    }

    /// The Host it was asked for.
    pub fn host(&self) -> &str {
        self.header("host")
    }
}

/// %xx in a part of a path, where a + is itself.
pub(crate) fn unescape_path(s: &str) -> String {
    unescape(&s.replace('+', "%2B"))
}

/// %xx and + in a query part.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match std::str::from_utf8(&b[i + 1..i + 3])
                    .ok()
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
                {
                    Some(v) => {
                        out.push(v);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Writes a streamed response's body, flushing as it goes.
pub type StreamFn = Box<dyn FnOnce(&mut dyn Write) + Send>;

/// What a response carries.
pub enum Body {
    Bytes(Vec<u8>),
    /// Written until it returns, then the connection closes.
    Stream(StreamFn),
}

/// One response.
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Body,
    /// Kept until the response is written whole, or its stream has ended.
    pub hold: Option<Box<dyn std::any::Any + Send>>,
}

impl Response {
    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Response {
        Response {
            status,
            headers: Vec::new(),
            body: Body::Bytes(body.into()),
            hold: None,
        }
    }

    /// One streamed by f.
    pub fn stream(status: u16, f: StreamFn) -> Response {
        Response {
            status,
            headers: Vec::new(),
            body: Body::Stream(f),
            hold: None,
        }
    }

    /// Sets header name, replacing it.
    pub fn set(&mut self, name: &str, v: &str) {
        self.headers.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
        self.headers.push((name.to_string(), v.to_string()));
    }

    /// Adds a value for header name.
    pub fn add(&mut self, name: &str, v: &str) {
        self.headers.push((name.to_string(), v.to_string()));
    }

    /// Header name's first value.
    pub fn get(&self, name: &str) -> &str {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map_or("", |(_, v)| v.as_str())
    }

    /// The body, when it's whole.
    pub fn bytes(&self) -> &[u8] {
        match &self.body {
            Body::Bytes(b) => b,
            Body::Stream(_) => &[],
        }
    }
}

/// HTTP's words for a status (Go's http.StatusText).
pub fn status_text(code: u16) -> &'static str {
    match code {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        301 => "Moved Permanently",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Request Entity Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        _ => "",
    }
}

/// Answers a request.
pub type Handler = Arc<dyn Fn(&Request) -> Response + Send + Sync>;

/// Serves h on ln until ctx ends: each connection on a thread of its own,
/// its requests one after another. The end stops the accepting at once;
/// a stream running then ends with ctx, as its handler watches it.
pub fn serve(ctx: &Ctx, ln: TcpListener, h: Handler) -> std::io::Result<()> {
    serve_with(ctx, ln, h, Arc::new(|_| BODY_MOST))
}

/// The most connections open at once: each has a thread. A phone's and a
/// few machines' streams are tens.
const CONNS_MOST: usize = 512;

/// How long a body a request may have, by its head.
pub type BodyMost = Arc<dyn Fn(&Request) -> usize + Send + Sync>;

/// One connection counted while it's open.
struct Open(Arc<AtomicUsize>);

impl Drop for Open {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// serve, with what may be sent asked of most before it's read.
pub fn serve_with(ctx: &Ctx, ln: TcpListener, h: Handler, most: BodyMost) -> std::io::Result<()> {
    let addr = ln.local_addr()?;
    {
        // The end wakes the accept by connecting to it.
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("serve-stop".into())
            .spawn(move || {
                ctx.wait();
                let _ = TcpStream::connect(addr);
            })?;
    }
    let writes = Writes::default();
    let open = Arc::new(AtomicUsize::new(0));
    loop {
        let (conn, _) = match ln.accept() {
            Ok(c) => c,
            Err(e) => {
                if ctx.done() {
                    writes.finish();
                    return Ok(());
                }
                if e.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
        };
        if ctx.done() {
            writes.finish();
            return Ok(());
        }
        if open.fetch_add(1, Ordering::Relaxed) >= CONNS_MOST {
            open.fetch_sub(1, Ordering::Relaxed);
            continue; // closed as it's dropped
        }
        let counted = Open(open.clone());
        let (h, ctx, writes) = (h.clone(), ctx.clone(), writes.clone());
        let most = most.clone();
        let _ = std::thread::Builder::new()
            .name("serve-conn".into())
            .spawn(move || {
                let _counted = counted;
                connection(conn, &h, &ctx, &writes, &most);
            });
    }
}

/// The requests under way that change something: serve ending (it moves
/// onto a newer rush by itself) lets each be answered, so a message sent
/// just then isn't left unconfirmed. Rust-only.
#[derive(Clone, Default)]
struct Writes(Arc<(Mutex<usize>, Condvar)>);

struct Write1(Writes);

impl Writes {
    const MOST: Duration = Duration::from_secs(5);

    fn begin(&self) -> Write1 {
        *self.0.0.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        Write1(self.clone())
    }

    fn finish(&self) {
        let n = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = self.0.1.wait_timeout_while(n, Self::MOST, |n| *n > 0);
    }
}

impl Drop for Write1 {
    fn drop(&mut self) {
        *self.0.0.0.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        self.0.0.1.notify_all();
    }
}

/// A connection read until a moment, however little comes at a time: a
/// timeout for each read alone lets one byte every few seconds hold it for
/// good (Rust-only).
struct Timed {
    conn: TcpStream,
    until: Instant,
}

impl Read for Timed {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.conn.set_read_timeout(Some(left))?;
        self.conn.read(b)
    }
}

/// How long a request's head may take, and its body: a minute, and what
/// it takes at 50 KB a second.
const HEAD_FOR: Duration = Duration::from_secs(10);

fn body_for(n: usize) -> Duration {
    Duration::from_secs(60 + n as u64 / 50_000)
}

/// Serves one connection's requests until it closes or a stream ends it.
fn connection(conn: TcpStream, h: &Handler, ctx: &Ctx, writes: &Writes, most: &BodyMost) {
    let Ok(w) = conn.try_clone() else {
        return;
    };
    let mut r = BufReader::new(Timed {
        conn,
        until: Instant::now(),
    });
    let mut w = w;
    loop {
        // ReadHeaderTimeout, and an idle connection is let go after a while.
        r.get_mut().until = Instant::now() + HEAD_FOR;
        let Some(mut req) = read_request(&mut r, most) else {
            return;
        };
        if ctx.done() {
            return;
        }
        let write = (req.method != "GET" && req.method != "HEAD").then(|| writes.begin());
        req.ctx = ctx.child();
        // A request whose body wasn't read leaves it on the connection,
        // where it would be read as the next one: whoever is in front of
        // serve may put somebody else's requests on the same connection.
        let close =
            req.too_big || req.unclear || req.header("connection").eq_ignore_ascii_case("close");
        let resp = if req.unclear {
            Response::new(400, "a body needs one Content-Length\n")
        } else if req.too_big {
            Response::new(413, "request too large\n")
        } else {
            h(&req)
        };
        let keep = write_response(&mut w, &req, resp) && !close;
        drop(write);
        req.ctx.cancel();
        if !keep {
            let _ = w.shutdown(Shutdown::Both);
            return;
        }
    }
}

/// Reads one request; None when the connection ends or isn't HTTP.
fn read_request(r: &mut BufReader<Timed>, most: &BodyMost) -> Option<Request> {
    let mut line = String::new();
    // Blank lines before a request are allowed.
    loop {
        line.clear();
        if head_line(r, &mut line)? == 0 {
            return None;
        }
        if !line.trim().is_empty() {
            break;
        }
    }
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let mut req = Request::new(&method, &target);
    let mut size = line.len();
    loop {
        line.clear();
        if head_line(r, &mut line)? == 0 {
            return None;
        }
        size += line.len();
        if size > 1 << 20 {
            return None;
        }
        let l = line.trim_end_matches(['\r', '\n']);
        if l.is_empty() {
            break;
        }
        let (n, v) = l.split_once(':')?;
        // A name with a space in it (or a line carried on from the one
        // before) is read differently by different servers.
        if n.is_empty() || n.contains(|c: char| c.is_whitespace() || c.is_control()) {
            return None;
        }
        req.headers
            .push((n.to_ascii_lowercase(), v.trim().to_string()));
    }
    let Some(n) = body_len(&req.headers) else {
        req.unclear = true;
        return Some(req);
    };
    if n > 0 && n > most(&req).min(BODY_MOST) {
        req.too_big = true;
        return Some(req);
    }
    r.get_mut().until = Instant::now() + body_for(n);
    // It takes what has come, not what was said would.
    let mut body = Vec::new();
    r.take(n as u64).read_to_end(&mut body).ok()?;
    if body.len() != n {
        return None;
    }
    req.body = body;
    Some(req)
}

/// The longest one line of a request's head.
const LINE_MOST: u64 = 64 << 10;

/// Reads one line of a request's head; None once it's too long.
fn head_line(r: &mut BufReader<Timed>, line: &mut String) -> Option<usize> {
    let n = r.take(LINE_MOST).read_line(line).ok()?;
    (n == 0 || line.ends_with('\n')).then_some(n)
}

/// How long the body is: None when that can't be told for sure. Bodies in
/// pieces (Transfer-Encoding) aren't read here, and nothing of rush's
/// sends one; two lengths, or one that isn't a number, are somebody's try
/// at having a body taken for the next request.
fn body_len(headers: &[(String, String)]) -> Option<usize> {
    let all = |name: &'static str| headers.iter().filter(move |(n, _)| n == name);
    if all("transfer-encoding").next().is_some() || all("host").count() > 1 {
        return None;
    }
    let mut lens = all("content-length").map(|(_, v)| v.as_str());
    let Some(one) = lens.next() else {
        return Some(0);
    };
    if lens.next().is_some() || one.is_empty() || !one.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    one.parse().ok()
}

/// Writes resp; whether the connection may carry another request.
fn write_response(w: &mut TcpStream, req: &Request, mut resp: Response) -> bool {
    let _hold = resp.hold.take();
    let zip = zips(req, &resp);
    if zip {
        resp.set("Content-Encoding", "gzip");
        resp.add("Vary", "Accept-Encoding");
        if let Body::Bytes(b) = &mut resp.body {
            *b = gzip(b);
        }
    }
    let mut head = format!("HTTP/1.1 {} {}\r\n", resp.status, status_text(resp.status));
    let has = |n: &str| resp.headers.iter().any(|(h, _)| h.eq_ignore_ascii_case(n));
    // In order of name, as Go writes them.
    let mut headers: Vec<&(String, String)> = resp.headers.iter().collect();
    headers.sort_by_key(|(n, _)| n.to_ascii_lowercase());
    for (n, v) in headers {
        head.push_str(&format!("{n}: {v}\r\n"));
    }
    if !has("date") {
        head.push_str(&format!("Date: {}\r\n", http_date()));
    }
    match resp.body {
        Body::Bytes(b) => {
            let no_body = resp.status == 204 || resp.status == 304;
            if !no_body {
                if !has("content-type") && !b.is_empty() {
                    head.push_str("Content-Type: text/plain; charset=utf-8\r\n");
                }
                head.push_str(&format!("Content-Length: {}\r\n", b.len()));
            }
            head.push_str("\r\n");
            let mut out = head.into_bytes();
            if req.method != "HEAD" && !no_body {
                out.extend_from_slice(&b);
            }
            w.write_all(&out).is_ok() && w.flush().is_ok()
        }
        Body::Stream(f) => {
            head.push_str("Connection: close\r\n\r\n");
            if w.write_all(head.as_bytes()).is_err() {
                return false;
            }
            let _ = w.flush();
            // The request's end closes the socket under the stream, which
            // may be waiting on something else (a peer's answer) and not
            // look for a while: a device unpaired hears no more at once.
            if let Ok(s) = w.try_clone() {
                let ctx = req.ctx.clone();
                let _ = std::thread::Builder::new()
                    .name("serve-end".into())
                    .spawn(move || {
                        ctx.wait();
                        let _ = s.shutdown(Shutdown::Both);
                    });
            }
            // However f ends, a panic included, its socket is let go.
            struct End(Ctx);
            impl Drop for End {
                fn drop(&mut self) {
                    self.0.cancel();
                }
            }
            let _end = End(req.ctx.clone());
            let mut fw = Flushing(w);
            if zip {
                let mut z = Zipped(GzEncoder::new(fw, Compression::fast()));
                f(&mut z);
                let _ = z.0.finish();
            } else {
                f(&mut fw);
            }
            false
        }
    }
}

/// A writer that flushes each write: a stream's events go out at once.
struct Flushing<'a>(&'a mut TcpStream);

impl Write for Flushing<'_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.write_all(b)?;
        self.0.flush()?;
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// A stream compressed as it goes: each write can be read once it's made.
struct Zipped<'a>(GzEncoder<Flushing<'a>>);

impl Write for Zipped<'_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.write_all(b)?;
        self.0.flush()?;
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

fn gzip(b: &[u8]) -> Vec<u8> {
    let mut z = GzEncoder::new(Vec::with_capacity(b.len() / 4), Compression::fast());
    // Into memory: it can't fail.
    let _ = z.write_all(b);
    z.finish().unwrap_or_default()
}

/// Whether resp goes compressed: words, to one that reads gzip. A stream
/// only to one that asks with ?zip=1, as not everything that reads gzip
/// reads it as it comes.
fn zips(req: &Request, resp: &Response) -> bool {
    let kind = resp.get("Content-Type");
    let kind = kind.split(';').next().unwrap_or_default();
    let words = kind.starts_with("text/")
        || matches!(
            kind,
            "application/json" | "image/svg+xml" | "application/manifest+json"
        );
    words
        && req.method != "HEAD"
        && !matches!(resp.status, 204 | 304)
        && resp.get("Content-Encoding").is_empty()
        && req
            .header("accept-encoding")
            .split(',')
            .any(|e| e.trim().split(';').next() == Some("gzip"))
        && match &resp.body {
            Body::Bytes(b) => b.len() > 1024,
            Body::Stream(_) => req.query_get("zip").as_deref() == Some("1"),
        }
}

/// Now as HTTP's Date header has it.
fn http_date() -> String {
    let t = rush_state::Time::now();
    let secs = t.unix_nanos().div_euclid(1_000_000_000) as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil(days);
    const WD: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MO: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!(
        "{}, {:02} {} {} {:02}:{:02}:{:02} GMT",
        WD[days.rem_euclid(7) as usize],
        d,
        MO[(m - 1) as usize],
        y,
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}

/// Days since 1970-01-01 as a date (Howard Hinnant's civil_from_days).
fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_cookies_and_queries() {
        let r = Request::new("GET", "/api/x?full=1&a=b%20c")
            .with_header("Cookie", "a=1; rush_token=\"tok\"; b=2");
        assert_eq!(r.cookie("rush_token").as_deref(), Some("tok"));
        assert_eq!(r.cookie("none"), None);
        assert_eq!(r.query_get("full").as_deref(), Some("1"));
        assert_eq!(r.query_get("a").as_deref(), Some("b c"));
        assert_eq!(r.path, "/api/x");
    }

    #[test]
    fn dates_are_httpish() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(19_723), (2024, 1, 1));
        assert!(http_date().ends_with(" GMT"));
    }

    /// Words go compressed to one that reads gzip; a stream only to one that
    /// asks, each write readable as it's made.
    #[test]
    fn compresses_words_for_those_who_read_it() {
        use flate2::read::GzDecoder;
        let long = "session ".repeat(500);
        let whole = |kind: &str| {
            let mut r = Response::new(200, long.clone());
            r.set("Content-Type", kind);
            r
        };
        let live = || {
            let mut r = Response::stream(200, Box::new(|_: &mut dyn Write| {}));
            r.set("Content-Type", "text/event-stream");
            r
        };
        let mut done = whole("application/json");
        done.set("Content-Encoding", "gzip");
        for (name, path, reads, resp, want) in [
            ("json", "/x", "gzip, br", whole("application/json"), true),
            (
                "a page",
                "/x",
                "br;q=1, gzip;q=0.8",
                whole("text/html; charset=utf-8"),
                true,
            ),
            (
                "one that reads none",
                "/x",
                "",
                whole("application/json"),
                false,
            ),
            ("a picture", "/x", "gzip", whole("image/png"), false),
            ("compressed already", "/x", "gzip", done, false),
            ("a stream", "/x", "gzip", live(), false),
            ("a stream asked for so", "/x?zip=1", "gzip", live(), true),
        ] {
            let r = Request::new("GET", path).with_header("Accept-Encoding", reads);
            assert_eq!(zips(&r, &resp), want, "{name}");
        }
        let mut back = String::new();
        GzDecoder::new(&gzip(long.as_bytes())[..])
            .read_to_string(&mut back)
            .unwrap();
        assert_eq!(back, long);

        let ln = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut conn = TcpStream::connect(ln.local_addr().unwrap()).unwrap();
        conn.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        let mut served = ln.accept().unwrap().0;
        let mut z = Zipped(GzEncoder::new(Flushing(&mut served), Compression::fast()));
        let mut d = GzDecoder::new(&mut conn);
        for said in ["data: one\n\n", "data: two\n\n"] {
            z.write_all(said.as_bytes()).unwrap();
            let mut got = vec![0; said.len()];
            d.read_exact(&mut got).unwrap();
            assert_eq!(got, said.as_bytes(), "read before the next is written");
        }
    }

    /// Serve ending answers what's being changed first.
    #[test]
    fn a_write_under_way_is_answered_as_serve_ends() {
        use std::sync::mpsc::channel;
        let ln = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = ln.local_addr().unwrap();
        let ctx = Ctx::new();
        let (began, begun) = channel::<()>();
        let (go, gone) = channel::<()>();
        let gone = Mutex::new(gone);
        let h: Handler = Arc::new(move |_: &Request| {
            began.send(()).unwrap();
            gone.lock().unwrap().recv().unwrap();
            Response::new(200, "sent")
        });
        let c = ctx.clone();
        let (over, ended) = channel::<()>();
        std::thread::spawn(move || {
            serve(&c, ln, h).unwrap();
            over.send(()).unwrap();
        });
        let mut conn = TcpStream::connect(addr).unwrap();
        conn.write_all(
            b"POST /x HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
        )
        .unwrap();
        begun.recv().unwrap();
        ctx.cancel();
        assert!(
            ended.recv_timeout(Duration::from_millis(100)).is_err(),
            "it waits for the answer"
        );
        go.send(()).unwrap();
        ended.recv_timeout(Duration::from_secs(4)).unwrap();
        let mut got = String::new();
        conn.read_to_string(&mut got).unwrap();
        assert!(got.ends_with("sent"), "{got}");
    }

    /// A stream that never looks at its request's end is closed by it all
    /// the same, and what the response held is let go once it's over.
    #[test]
    fn a_requests_end_closes_its_stream() {
        use std::sync::mpsc::channel;
        let ln = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = ln.local_addr().unwrap();
        let ctx = Ctx::new();
        let (ctxs, got) = channel::<Ctx>();
        let (held, gone) = channel::<()>();
        let (go, wait) = channel::<()>();
        let wait = Arc::new(std::sync::Mutex::new(Some(wait)));
        let held = std::sync::Mutex::new(Some(held));
        let c = ctx.clone();
        let t = std::thread::spawn(move || {
            let h = move |r: &Request| {
                ctxs.send(r.ctx.clone()).unwrap();
                let wait = wait.lock().unwrap().take().unwrap();
                let mut x = Response::stream(
                    200,
                    Box::new(move |w: &mut dyn Write| {
                        w.write_all(b"one").unwrap();
                        let _ = wait.recv();
                    }),
                );
                x.hold = held
                    .lock()
                    .unwrap()
                    .take()
                    .map(|s| Box::new(s) as Box<dyn std::any::Any + Send>);
                x
            };
            serve(&c, ln, Arc::new(h))
        });
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(b"GET /x HTTP/1.1\r\nHost: h\r\n\r\n").unwrap();
        let end = got.recv().unwrap();
        assert!(gone.try_recv() == Err(std::sync::mpsc::TryRecvError::Empty));
        end.cancel();
        // Read to its close while the handler still waits.
        let _ = s.read_to_end(&mut Vec::new());
        assert!(gone.try_recv() == Err(std::sync::mpsc::TryRecvError::Empty));
        go.send(()).unwrap();
        assert!(gone.recv().is_err(), "held past the stream's end");
        ctx.cancel();
        t.join().unwrap().unwrap();
    }

    /// What's in front of serve may share one connection between people:
    /// a body never becomes a request of its own, however its length is
    /// written, and the connection it came on is closed.
    #[test]
    fn a_body_is_never_the_next_request() {
        let ln = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = ln.local_addr().unwrap();
        let ctx = Ctx::new();
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let (c, s2) = (ctx.clone(), seen.clone());
        let t = std::thread::spawn(move || {
            serve(
                &c,
                ln,
                Arc::new(move |r: &Request| {
                    s2.lock().unwrap().push(r.path.clone());
                    Response::new(200, "ok")
                }),
            )
        });
        let next = "GET /smuggled HTTP/1.1\r\nHost: h\r\n\r\n";
        for (how, head) in [
            ("in pieces", "Transfer-Encoding: chunked".to_string()),
            (
                "both ways",
                "Content-Length: 4\r\nTransfer-Encoding: chunked".into(),
            ),
            (
                "two lengths",
                "Content-Length: 0\r\nContent-Length: 44".into(),
            ),
            ("not a number", "Content-Length: +44".into()),
            ("a list", "Content-Length: 0, 44".into()),
            ("too long", format!("Content-Length: {}", BODY_MOST + 1)),
            (
                "past a number",
                "Content-Length: 99999999999999999999999".into(),
            ),
            ("a space in the name", "Content-Length : 44".into()),
            ("carried on", "X: y\r\n Content-Length: 44".into()),
            ("two hosts", "Host: other".into()),
        ] {
            let mut s = TcpStream::connect(addr).unwrap();
            let _ = s.write_all(
                format!("POST /a HTTP/1.1\r\nHost: h\r\n{head}\r\n\r\n{next}").as_bytes(),
            );
            let mut out = Vec::new();
            let _ = s.read_to_end(&mut out); // to its close
            let out = String::from_utf8_lossy(&out);
            assert!(!out.contains(" 200 "), "{how}: {out}");
        }
        assert_eq!(*seen.lock().unwrap(), Vec::<String>::new());
        ctx.cancel();
        t.join().unwrap().unwrap();
    }

    #[test]
    fn serves_on_loopback_until_the_end() {
        let ln = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = ln.local_addr().unwrap();
        let ctx = Ctx::new();
        let c = ctx.clone();
        let t = std::thread::spawn(move || {
            serve(
                &c,
                ln,
                Arc::new(|r: &Request| {
                    Response::new(200, format!("{} {}", r.method, r.body.len()))
                }),
            )
        });
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(
            b"POST /x HTTP/1.1\r\nHost: h\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc",
        )
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 200 OK\r\n"), "{out}");
        assert!(out.ends_with("\r\n\r\nPOST 3"), "{out}");
        ctx.cancel();
        t.join().unwrap().unwrap();
    }
}
