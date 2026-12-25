//! The plugin wire protocol: JSON-RPC 2.0, either side calling the other.
//! rush's own plugins speak it in frames on fd 3 (a 4-byte big-endian
//! length, then that many bytes of JSON); an MCP plugin speaks it one
//! message a line on stdio. Calls run concurrently and replies are matched
//! to calls by id; notifications are taken in order.
//! Ported from internal/plugin/rpc.go.
//!
//! One thread reads every connection made on a descriptor (rpcread.rs,
//! Rust-only): it hands a reply straight to its call and a request to a
//! thread of its own, as Go answers each in a goroutine. A notification,
//! and whatever comes after one before it's been taken, waits in the
//! connection's queue, which a thread of its own works through while it
//! has anything, so notifications are taken in order and a reply or a
//! request never overtakes one. A connection on a reader with no
//! descriptor (Conn::framed, Conn::lines) has a thread of its own reading
//! it that takes each message itself, as before.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;

use crate::ctx::{Ctx, CtxErr};
use crate::rpcread::{self, Framing, Reader, Why};

/// Bounds one message. A tool result bigger than this is a bug, and
/// refusing it keeps a plugin from making rush allocate without limit.
pub const MAX_FRAME: usize = 16 << 20;

/// Bounds the requests one connection has rush answering at once, each on
/// a thread: past it, a request is refused as too often rather than given
/// another thread. Go answers each in a goroutine, which costs far less.
pub const MAX_SERVING: usize = 256;

/// A JSON value as it was written: jsontext.Value.
pub type Raw = Box<RawValue>;

/// A JSON-RPC error.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Error {
    #[serde(default)]
    pub code: i64,
    #[serde(default)]
    pub message: String,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

impl Error {
    pub fn new(code: i64, message: impl Into<String>) -> Error {
        Error {
            code,
            message: message.into(),
        }
    }

    /// Any other error, as a handler's error that isn't an *Error is sent.
    pub fn server(message: impl fmt::Display) -> Error {
        Error::new(CODE_SERVER, message.to_string())
    }
}

// JSON-RPC error codes.
pub const CODE_PARSE: i64 = -32700;
pub const CODE_INVALID_REQUEST: i64 = -32600;
pub const CODE_NO_METHOD: i64 = -32601;
pub const CODE_INVALID_PARAMS: i64 = -32602;
pub const CODE_SERVER: i64 = -32000;
/// the plugin lacks the capability
pub const CODE_DENIED: i64 = -32001;
/// allowed, but not so often: try again later
pub const CODE_LIMITED: i64 = -32002;

/// The error for a call made too often: it may go again later.
pub fn limited(what: &str) -> Error {
    Error::new(CODE_LIMITED, format!("too often: {what}"))
}

/// The error for a call the plugin was not approved to make.
pub fn denied(what: &str) -> Error {
    Error::new(CODE_DENIED, format!("not permitted: {what}"))
}

/// The error for a method nobody answers.
pub fn no_method(method: &str) -> Error {
    Error::new(CODE_NO_METHOD, format!("method not found: {method}"))
}

/// Why a call failed.
#[derive(Clone, Debug, PartialEq)]
pub enum CallError {
    /// The other side answered with an error.
    Rpc(Error),
    /// The connection closed before it was answered: Go's ErrClosed.
    Closed,
    /// Whoever asked gave up, or ran out of time.
    Ctx(CtxErr),
    /// The call couldn't be written or its answer read.
    Other(String),
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CallError::Rpc(e) => f.write_str(&e.message),
            CallError::Closed => f.write_str("connection closed"),
            CallError::Ctx(e) => e.fmt(f),
            CallError::Other(s) => f.write_str(s),
        }
    }
}

impl std::error::Error for CallError {}

impl CallError {
    /// The JSON-RPC error it carries, if the other side sent one.
    pub fn rpc(&self) -> Option<&Error> {
        match self {
            CallError::Rpc(e) => Some(e),
            _ => None,
        }
    }
}

/// Answers a request, or takes a notification (whose answer is dropped):
/// given the connection it came on, its Ctx (done when the connection
/// closes), the method and its params as sent (None when there were none).
/// Ok(None) answers null.
pub type Handler =
    Arc<dyn Fn(&Conn, &Ctx, &str, Option<&RawValue>) -> Result<Option<Raw>, Error> + Send + Sync>;

/// v as an answer: JSON as Go rush writes it.
pub fn to_raw<T: Serialize + ?Sized>(v: &T) -> Result<Raw, Error> {
    let b = rush_state::json::to_vec(v).map_err(Error::server)?;
    let s = String::from_utf8(b).map_err(Error::server)?;
    RawValue::from_string(s).map_err(Error::server)
}

/// Reads params (or a result) as Go's jsonx does: None reads as null, and
/// a member that's null leaves its field as it was (Go writes an empty
/// list as null).
pub fn from_raw<T: DeserializeOwned>(v: Option<&RawValue>) -> Result<T, String> {
    let s = v.map_or("null", |v| v.get());
    match serde_json::from_str(s) {
        Ok(t) => Ok(t),
        Err(e) => {
            if let Ok(t) = rush_state::json::from_slice(s.as_bytes()) {
                return Ok(t);
            }
            let mut v: serde_json::Value =
                serde_json::from_str(s).map_err(|_| format!("json: {e}"))?;
            if !drop_nulls(&mut v) {
                return Err(format!("json: {e}"));
            }
            serde_json::from_value(v).map_err(|e| format!("json: {e}"))
        }
    }
}

/// Takes out every object member that's null; true if there was one.
fn drop_nulls(v: &mut serde_json::Value) -> bool {
    use serde_json::Value;
    match v {
        Value::Object(m) => {
            let before = m.len();
            m.retain(|_, x| !x.is_null());
            let mut changed = m.len() != before;
            for x in m.values_mut() {
                changed |= drop_nulls(x);
            }
            changed
        }
        Value::Array(a) => a.iter_mut().fold(false, |c, x| drop_nulls(x) | c),
        _ => false,
    }
}

/// One message, either way.
#[derive(Serialize, Deserialize, Default)]
pub(crate) struct Message {
    #[serde(default)]
    jsonrpc: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    id: Option<Raw>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    method: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    params: Option<Raw>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    result: Option<Raw>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<Error>,
}

/// A member that's there, even as null, is Some: as a jsontext.Value is.
fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Raw>, D::Error> {
    Raw::deserialize(d).map(Some)
}

/// What a connection is handed, in the order it came.
pub(crate) enum Item {
    /// A message read.
    Msg(Message),
    /// An answer to write: a parse error, or a request refused.
    Send(Message),
    /// It ended, and why.
    Finish(String),
}

/// What b says, or a parse error to answer it with.
pub(crate) fn item_of(b: &[u8]) -> Item {
    match parse_message(b) {
        Some(m) => Item::Msg(m),
        None => Item::Send(Message {
            error: Some(Error::new(CODE_PARSE, "parse error")),
            ..Default::default()
        }),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Request,
    Notification,
    Response,
    Neither,
}

fn kind(m: &Message) -> Kind {
    match (m.method.is_empty(), m.id.is_some()) {
        (false, true) => Kind::Request,
        (false, false) => Kind::Notification,
        (true, true) => Kind::Response,
        (true, false) => Kind::Neither,
    }
}

fn parse_message(b: &[u8]) -> Option<Message> {
    if let Ok(m) = serde_json::from_slice(b) {
        return Some(m);
    }
    // A string cut mid-character still reads, as jsonx allows.
    serde_json::from_str(&String::from_utf8_lossy(b)).ok()
}

trait ReadMsg: Send {
    fn read_msg(&mut self) -> io::Result<Vec<u8>>;
}

trait WriteMsg: Send {
    fn write_msg(&mut self, b: &[u8]) -> io::Result<()>;
}

/// A 4-byte big-endian length, then that many bytes of JSON: a message is
/// read in two reads with no scanning, whatever it holds.
struct FramedReader<R>(BufReader<R>);
struct FramedWriter<W>(W);

impl<R: Read + Send> ReadMsg for FramedReader<R> {
    fn read_msg(&mut self) -> io::Result<Vec<u8>> {
        let mut hdr = [0u8; 4];
        read_full(&mut self.0, &mut hdr, true)?;
        let n = u32::from_be_bytes(hdr) as usize;
        if n > MAX_FRAME {
            return Err(io::Error::other(format!(
                "frame of {n} bytes is over the {MAX_FRAME} limit"
            )));
        }
        let mut b = vec![0u8; n];
        read_full(&mut self.0, &mut b, false)?;
        Ok(b)
    }
}

/// io.ReadFull: "EOF" when nothing came, "unexpected EOF" when part did.
fn read_full(r: &mut impl Read, buf: &mut [u8], first: bool) -> io::Result<()> {
    let mut got = 0;
    while got < buf.len() {
        match r.read(&mut buf[got..]) {
            Ok(0) => {
                let what = if got == 0 && first {
                    "EOF"
                } else {
                    "unexpected EOF"
                };
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, what));
            }
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

impl<W: Write + Send> WriteMsg for FramedWriter<W> {
    fn write_msg(&mut self, b: &[u8]) -> io::Result<()> {
        if b.len() > MAX_FRAME {
            return Err(io::Error::other(format!(
                "frame of {} bytes is over the {MAX_FRAME} limit",
                b.len()
            )));
        }
        let mut buf = Vec::with_capacity(4 + b.len());
        buf.extend_from_slice(&(b.len() as u32).to_be_bytes());
        buf.extend_from_slice(b);
        self.0.write_all(&buf)?;
        self.0.flush()
    }
}

/// One JSON message per line: MCP's stdio transport, so any MCP server
/// can be a plugin as it is.
struct LineReader<R>(BufReader<R>);
struct LineWriter<W>(W);

impl<R: Read + Send> ReadMsg for LineReader<R> {
    fn read_msg(&mut self) -> io::Result<Vec<u8>> {
        let mut line = Vec::new();
        loop {
            let (done, used) = {
                let buf = match self.0.fill_buf() {
                    Ok(b) => b,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                };
                if buf.is_empty() {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "EOF"));
                }
                match buf.iter().position(|&c| c == b'\n') {
                    Some(i) => (true, i + 1),
                    None => (false, buf.len()),
                }
            };
            if line.len() + used > MAX_FRAME {
                return Err(io::Error::other(format!(
                    "line over the {MAX_FRAME} byte limit"
                )));
            }
            line.extend_from_slice(&self.0.buffer()[..used]);
            self.0.consume(used);
            if done {
                if line.iter().any(|c| !c.is_ascii_whitespace()) {
                    return Ok(line);
                }
                line.clear();
            }
        }
    }
}

impl<W: Write + Send> WriteMsg for LineWriter<W> {
    fn write_msg(&mut self, b: &[u8]) -> io::Result<()> {
        let mut buf = Vec::with_capacity(b.len() + 1);
        buf.extend_from_slice(b);
        buf.push(b'\n');
        self.0.write_all(&buf)?;
        self.0.flush()
    }
}

enum Reply {
    Msg(Message),
    Closed,
    Canceled,
}

struct Pending {
    closed: bool, // no more replies will come
    map: HashMap<String, mpsc::Sender<Reply>>,
}

struct Done {
    done: bool,
    err: String,
}

/// What waits to be taken, in order; running while a thread is taking it.
#[derive(Default)]
struct Queue {
    items: VecDeque<Item>,
    running: bool,
}

/// A thread's rush folders (rush_state::thread_dirs).
type Dirs = (Option<PathBuf>, Option<PathBuf>);

struct Inner {
    writer: Mutex<Option<Box<dyn WriteMsg>>>,
    closer: Box<dyn Fn() + Send + Sync>,
    handler: Option<Handler>,
    next: AtomicI64,
    /// Requests being answered now, see MAX_SERVING.
    serving: AtomicUsize,
    pending: Mutex<Pending>,
    done: Mutex<Done>,
    done_cv: Condvar,
    ctx: Ctx,
    cancel: crate::ctx::Cancel,
    queue: Mutex<Queue>,
    /// The rush folders of the thread that made it, which every thread
    /// it runs a handler on takes on.
    dirs: Dirs,
    /// What the shared reader knows it by; None when it has a thread of
    /// its own.
    token: Option<u64>,
}

/// A JSON-RPC 2.0 connection. Either side may call the other; calls run
/// concurrently, and replies are matched to calls by id. Clones are the
/// same connection.
#[derive(Clone)]
pub struct Conn(Arc<Inner>);

impl Conn {
    /// Speaks framed JSON-RPC over a socket: fd 3's socket pair, or the
    /// broker's. h may be None: every request then gets "method not found".
    /// The process's one reader reads it.
    pub fn new(stream: UnixStream, h: Option<Handler>) -> io::Result<Conn> {
        let r = stream.try_clone()?;
        let closer = stream.try_clone()?;
        let Some(reader) = Reader::get() else {
            return Ok(Conn::framed(r, stream, shutdown(closer), h));
        };
        let token = reader.token();
        let conn = Conn::build(
            Box::new(FramedWriter(stream)),
            Box::new(move || {
                let _ = closer.shutdown(std::net::Shutdown::Both);
                rpcread::end(token, Why::Eof);
            }),
            h.clone(),
            Some(token),
        );
        match reader.add(token, OwnedFd::from(r), conn.clone(), Framing::Frames) {
            Ok(()) => Ok(conn),
            Err(fd) => {
                let r = UnixStream::from(fd);
                let closer = r.try_clone()?;
                Ok(Conn::start(
                    Box::new(FramedReader(BufReader::with_capacity(64 << 10, r))),
                    conn.take_writer(),
                    Box::new(shutdown(closer)),
                    h,
                ))
            }
        }
    }

    /// Speaks framed JSON-RPC, reading r and writing w; closer ends both,
    /// and must make a blocked read of r return. A thread of its own reads
    /// r.
    pub fn framed(
        r: impl Read + Send + 'static,
        w: impl Write + Send + 'static,
        closer: impl Fn() + Send + Sync + 'static,
        h: Option<Handler>,
    ) -> Conn {
        Conn::start(
            Box::new(FramedReader(BufReader::with_capacity(64 << 10, r))),
            Box::new(FramedWriter(w)),
            Box::new(closer),
            h,
        )
    }

    /// Speaks newline-delimited JSON-RPC (MCP's stdio transport), reading r
    /// and writing w. closer must make a blocked read of r return (see
    /// sys::wakeable); closing also drops w, which closes it. A thread of
    /// its own reads r: [`Conn::lines_fd`] needs none.
    pub fn lines(
        r: impl Read + Send + 'static,
        w: impl Write + Send + 'static,
        closer: impl Fn() + Send + Sync + 'static,
        h: Option<Handler>,
    ) -> Conn {
        Conn::start(
            Box::new(LineReader(BufReader::with_capacity(64 << 10, r))),
            Box::new(LineWriter(w)),
            Box::new(closer),
            h,
        )
    }

    /// Speaks newline-delimited JSON-RPC reading r, an MCP server's stdout
    /// pipe, and writing w, its stdin; the process's one reader reads r.
    /// Closing it stops the reading ("file already closed", as
    /// sys::wakeable's closer has it) and drops w, which closes it.
    pub fn lines_fd(
        r: OwnedFd,
        w: impl Write + Send + 'static,
        h: Option<Handler>,
    ) -> io::Result<Conn> {
        let mut r = r;
        let mut writer: Box<dyn WriteMsg> = Box::new(LineWriter(w));
        if let Some(reader) = Reader::get() {
            let token = reader.token();
            let conn = Conn::build(
                writer,
                Box::new(move || rpcread::end(token, Why::Closed)),
                h.clone(),
                Some(token),
            );
            match reader.add(token, r, conn.clone(), Framing::Lines) {
                Ok(()) => return Ok(conn),
                Err(fd) => {
                    r = fd;
                    writer = conn.take_writer();
                }
            }
        }
        let (rd, closer) = crate::sys::wakeable(r)?;
        Ok(Conn::start(
            Box::new(LineReader(BufReader::with_capacity(64 << 10, rd))),
            writer,
            Box::new(move || closer.close()),
            h,
        ))
    }

    fn build(
        writer: Box<dyn WriteMsg>,
        closer: Box<dyn Fn() + Send + Sync>,
        h: Option<Handler>,
        token: Option<u64>,
    ) -> Conn {
        let (ctx, cancel) = Ctx::background().with_cancel();
        Conn(Arc::new(Inner {
            writer: Mutex::new(Some(writer)),
            closer,
            handler: h,
            next: AtomicI64::new(0),
            serving: AtomicUsize::new(0),
            pending: Mutex::new(Pending {
                closed: false,
                map: HashMap::new(),
            }),
            done: Mutex::new(Done {
                done: false,
                err: String::new(),
            }),
            done_cv: Condvar::new(),
            ctx,
            cancel,
            queue: Mutex::new(Queue::default()),
            dirs: rush_state::thread_dirs(),
            token,
        }))
    }

    /// The writer of a connection never started, for one started another
    /// way.
    fn take_writer(&self) -> Box<dyn WriteMsg> {
        lock(&self.0.writer)
            .take()
            .expect("a connection never started")
    }

    /// Reads with a thread of its own, which takes each message itself.
    fn start(
        mut reader: Box<dyn ReadMsg>,
        writer: Box<dyn WriteMsg>,
        closer: Box<dyn Fn() + Send + Sync>,
        h: Option<Handler>,
    ) -> Conn {
        let conn = Conn::build(writer, closer, h, None);
        let c = conn.clone();
        let started =
            rush_sys::threads::spawn_sized("plugin-rpc", rush_sys::threads::MEDIUM, move || {
                rush_state::set_thread_dirs(c.0.dirs.clone());
                c.read_loop(&mut *reader)
            });
        if let Err(e) = started {
            // Nothing would read it: closed, and its callers dial again.
            conn.close();
            conn.finish(e.to_string());
        }
        conn
    }

    /// Done when the connection has closed: handlers are given it.
    pub fn ctx(&self) -> &Ctx {
        &self.0.ctx
    }

    /// Whether the connection has closed. True from the moment its Ctx
    /// is done, so whoever is woken by that Ctx sees it closed.
    pub fn is_done(&self) -> bool {
        self.0.ctx.err().is_some() || lock(&self.0.done).done
    }

    /// Blocks until the connection has closed.
    pub fn wait(&self) {
        let mut d = lock(&self.0.done);
        while !d.done {
            d = self.0.done_cv.wait(d).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Why the connection closed, once it has: "EOF" when the other side
    /// went.
    pub fn err(&self) -> String {
        self.wait();
        lock(&self.0.done).err.clone()
    }

    /// Ends the connection; calls waiting on it fail.
    pub fn close(&self) {
        (self.0.closer)();
        lock(&self.0.writer).take();
    }

    fn read_loop(&self, reader: &mut dyn ReadMsg) {
        loop {
            match reader.read_msg() {
                Ok(b) => self.take(item_of(&b)),
                Err(e) => return self.finish(e.to_string()),
            }
        }
    }

    /// Takes what the shared reader read, in order: a reply or a request
    /// at once while nothing waits (neither blocks: a request is answered
    /// on a thread of its own), anything else after what waits, on a
    /// thread that runs only while something does.
    pub(crate) fn deliver(&self, item: Item) {
        let mut q = lock(&self.0.queue);
        let item = match item {
            Item::Msg(m) if !q.running && q.items.is_empty() && kind(&m) != Kind::Notification => {
                drop(q);
                match kind(&m) {
                    Kind::Response => self.reply(m),
                    Kind::Request => {
                        if let Some(no) = self.serve_async(m) {
                            // Writing may block: the queue's thread writes.
                            self.deliver(Item::Send(no));
                        }
                    }
                    Kind::Notification | Kind::Neither => {}
                }
                return;
            }
            item => item,
        };
        q.items.push_back(item);
        if q.running {
            return;
        }
        q.running = true;
        drop(q);
        let c = self.clone();
        let started = rush_sys::threads::spawn_sized(
            "plugin-rpc-queue",
            rush_sys::threads::MEDIUM,
            move || {
                rush_state::set_thread_dirs(c.0.dirs.clone());
                c.drain();
            },
        );
        if started.is_err() {
            // Tried again when the next message comes.
            lock(&self.0.queue).running = false;
        }
    }

    /// Whether its queue has work: the shared reader then stops reading
    /// it until the queue's thread has done it.
    pub(crate) fn queued(&self) -> bool {
        lock(&self.0.queue).running
    }

    /// Takes what waits until nothing does.
    fn drain(&self) {
        loop {
            let item = {
                let mut q = lock(&self.0.queue);
                match q.items.pop_front() {
                    Some(i) => i,
                    None => {
                        q.running = false;
                        drop(q);
                        if let Some(t) = self.0.token {
                            rpcread::resume(t);
                        }
                        return;
                    }
                }
            };
            self.take(item);
        }
    }

    /// Takes one thing it was handed, on a thread that may block.
    fn take(&self, item: Item) {
        match item {
            Item::Msg(m) => match kind(&m) {
                Kind::Request => {
                    if let Some(no) = self.serve_async(m) {
                        let _ = self.send(no);
                    }
                }
                Kind::Notification => {
                    // Notifications are taken in order, so a stream of
                    // events arrives as it was sent.
                    // One that panics ends only itself (Rust-only).
                    if let Some(h) = &self.0.handler {
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            h(self, &self.0.ctx, &m.method, m.params.as_deref())
                        }));
                    }
                }
                Kind::Response => self.reply(m),
                Kind::Neither => {}
            },
            Item::Send(m) => {
                let _ = self.send(m);
            }
            Item::Finish(err) => self.finish(err),
        }
    }

    /// Hands a reply to the call waiting for it.
    fn reply(&self, m: Message) {
        let id =
            m.id.as_ref()
                .map(|i| i.get().to_string())
                .unwrap_or_default();
        let ch = lock(&self.0.pending).map.remove(&id);
        if let Some(ch) = ch {
            let _ = ch.send(Reply::Msg(m));
        }
    }

    /// Ends the connection for err: its Ctx first, then the calls waiting,
    /// then whoever waits for it to close.
    fn finish(&self, err: String) {
        self.close();
        self.0.cancel.cancel();
        let waiting = {
            let mut p = lock(&self.0.pending);
            p.closed = true;
            std::mem::take(&mut p.map)
        };
        for (_, ch) in waiting {
            let _ = ch.send(Reply::Closed);
        }
        let mut d = lock(&self.0.done);
        d.done = true;
        d.err = err;
        self.0.done_cv.notify_all();
    }

    /// Answers m on a thread of its own; when too many are being answered
    /// already or no thread can be had, the refusal to send.
    fn serve_async(&self, m: Message) -> Option<Message> {
        let busy = self
            .0
            .serving
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < MAX_SERVING).then_some(n + 1)
            })
            .is_err();
        if busy {
            return Some(refusal(m.id, limited("requests at once")));
        }
        let c = self.clone();
        let id = m.id.clone();
        let spawned = rush_sys::threads::spawn_sized(
            "plugin-rpc-call",
            rush_sys::threads::MEDIUM,
            move || {
                rush_state::set_thread_dirs(c.0.dirs.clone());
                let out = c.answer(m);
                // Its place is free before its answer goes, so whoever
                // has the answer may ask again.
                c.0.serving.fetch_sub(1, Ordering::SeqCst);
                let _ = c.send(out);
            },
        );
        match spawned {
            Ok(_) => None,
            Err(e) => {
                self.0.serving.fetch_sub(1, Ordering::SeqCst);
                Some(refusal(id, Error::server(e)))
            }
        }
    }

    fn answer(&self, m: Message) -> Message {
        let mut out = Message {
            id: m.id,
            ..Default::default()
        };
        match &self.0.handler {
            None => out.error = Some(no_method(&m.method)),
            // A handler that panics answers with a server error rather than
            // leave the call to its deadline (Rust-only).
            Some(h) => match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                h(self, &self.0.ctx, &m.method, m.params.as_deref())
            })) {
                Ok(Ok(res)) => out.result = Some(res.unwrap_or_else(null)),
                Ok(Err(e)) => out.error = Some(e),
                Err(p) => out.error = Some(Error::server(format!("panicked: {}", panic_text(&*p)))),
            },
        }
        out
    }

    fn send(&self, mut m: Message) -> Result<(), String> {
        m.jsonrpc = "2.0".into();
        let b = rush_state::json::to_vec(&m).map_err(|e| e.to_string())?;
        let mut w = lock(&self.0.writer);
        match w.as_mut() {
            Some(w) => w.write_msg(&b).map_err(|e| e.to_string()),
            None => Err("use of closed network connection".into()),
        }
    }

    /// Calls method with params already encoded (None sends none), and
    /// returns the raw result (None when the answer had none).
    pub fn call_raw(
        &self,
        ctx: &Ctx,
        method: &str,
        params: Option<Raw>,
    ) -> Result<Option<Raw>, CallError> {
        let id = (self.0.next.fetch_add(1, Ordering::Relaxed) + 1).to_string();
        let (tx, rx) = mpsc::channel();
        {
            let mut p = lock(&self.0.pending);
            if p.closed {
                return Err(CallError::Closed);
            }
            p.map.insert(id.clone(), tx.clone());
        }
        let forget = || {
            lock(&self.0.pending).map.remove(&id);
        };
        let _reg = ctx.on_cancel(move || {
            let _ = tx.send(Reply::Canceled);
        });
        let msg = Message {
            id: RawValue::from_string(id.clone()).ok(),
            method: method.to_string(),
            params,
            ..Default::default()
        };
        if let Err(e) = self.send(msg) {
            forget();
            return Err(CallError::Other(e));
        }
        match ctx.recv(&rx) {
            Ok(Reply::Msg(m)) => match m.error {
                Some(e) => Err(CallError::Rpc(e)),
                None => Ok(m.result),
            },
            Ok(Reply::Closed) => Err(CallError::Closed),
            Ok(Reply::Canceled) => {
                forget();
                Err(CallError::Ctx(ctx.err().unwrap_or(CtxErr::Canceled)))
            }
            Err(e) => {
                forget();
                Err(CallError::Ctx(e))
            }
        }
    }

    /// Calls method with params and decodes the result. Params that encode
    /// as null are sent as none, as Go's nil.
    pub fn call<P: Serialize + ?Sized, R: DeserializeOwned>(
        &self,
        ctx: &Ctx,
        method: &str,
        params: &P,
    ) -> Result<R, CallError> {
        let p = encode_params(params)?;
        let res = self.call_raw(ctx, method, p)?;
        from_raw(res.as_deref()).map_err(CallError::Other)
    }

    /// Sends a notification, which has no reply.
    pub fn notify<P: Serialize + ?Sized>(&self, method: &str, params: &P) -> Result<(), String> {
        let p = encode_params(params).map_err(|e| e.to_string())?;
        self.notify_raw(method, p)
    }

    /// Sends a notification with params already encoded.
    pub fn notify_raw(&self, method: &str, params: Option<Raw>) -> Result<(), String> {
        self.send(Message {
            method: method.to_string(),
            params,
            ..Default::default()
        })
    }
}

fn refusal(id: Option<Raw>, e: Error) -> Message {
    Message {
        id,
        error: Some(e),
        ..Default::default()
    }
}

/// A closer that shuts the socket down, which makes a blocked read of it
/// return.
fn shutdown(s: UnixStream) -> impl Fn() + Send + Sync + 'static {
    move || {
        let _ = s.shutdown(std::net::Shutdown::Both);
    }
}

fn encode_params<P: Serialize + ?Sized>(params: &P) -> Result<Option<Raw>, CallError> {
    let raw = to_raw(params).map_err(|e| CallError::Other(e.message))?;
    Ok((raw.get() != "null").then_some(raw))
}

/// What a panic said.
fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "Box<dyn Any>".into())
}

fn null() -> Raw {
    RawValue::from_string("null".into()).expect("null is JSON")
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn pair(a: Option<Handler>, b: Option<Handler>) -> (Conn, Conn) {
        let (x, y) = UnixStream::pair().unwrap();
        (Conn::new(x, a).unwrap(), Conn::new(y, b).unwrap())
    }

    fn echo() -> Handler {
        Arc::new(|_, _, method, params| match method {
            "echo" => Ok(params.map(|p| p.to_owned())),
            "fail" => Err(Error::new(7, "no")),
            "boom" => Err(Error::server("broke")),
            _ => Err(no_method(method)),
        })
    }

    #[test]
    fn a_handler_that_panics_answers_with_an_error() {
        let h: Handler = Arc::new(|_, _, method, _| match method {
            "boom" => panic!("asked to"),
            _ => to_raw(&1).map(Some),
        });
        let (a, _b) = pair(None, Some(h));
        let e = a
            .call::<_, serde_json::Value>(&Ctx::background(), "boom", &())
            .unwrap_err();
        assert_eq!(e.rpc(), Some(&Error::server("panicked: asked to")));
        // Its place is free again, and the connection still answers.
        let n: i64 = a.call(&Ctx::background(), "one", &()).unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn calls_both_ways() {
        let (a, b) = pair(Some(echo()), Some(echo()));
        let ctx = Ctx::background();
        let got: HashMap<String, i64> = a.call(&ctx, "echo", &HashMap::from([("n", 1)])).unwrap();
        assert_eq!(got["n"], 1);
        let got: HashMap<String, i64> = b.call(&ctx, "echo", &HashMap::from([("n", 2)])).unwrap();
        assert_eq!(got["n"], 2);
        let e = a
            .call::<_, serde_json::Value>(&ctx, "fail", &())
            .unwrap_err();
        assert_eq!(e.rpc().map(|e| e.code), Some(7));
        let e = a
            .call::<_, serde_json::Value>(&ctx, "boom", &())
            .unwrap_err();
        assert_eq!(e.rpc(), Some(&Error::new(CODE_SERVER, "broke")));
        let e = a
            .call::<_, serde_json::Value>(&ctx, "nope", &())
            .unwrap_err();
        assert_eq!(e.rpc().map(|e| e.code), Some(CODE_NO_METHOD));
        // Without a handler, every request is "method not found".
        let (c, _d) = pair(None, None);
        let e = c.call::<_, serde_json::Value>(&ctx, "x", &()).unwrap_err();
        assert_eq!(e.to_string(), "method not found: x");
    }

    #[test]
    fn concurrent_calls_match_their_replies() {
        // Each answer waits for the next call's to have gone, so later calls
        // answer first, with no sleeping.
        let gates: Arc<Vec<(Mutex<bool>, Condvar)>> = Arc::new(
            (0..21)
                .map(|_| (Mutex::new(false), Condvar::new()))
                .collect(),
        );
        let g = gates.clone();
        let slow: Handler = Arc::new(move |_, _, _, params| {
            let n: usize = from_raw(params).unwrap();
            let (m, cv) = &g[n + 1];
            let mut open = m.lock().unwrap();
            while !*open && n < 19 {
                open = cv.wait(open).unwrap();
            }
            drop(open);
            let (m, cv) = &g[n];
            *m.lock().unwrap() = true;
            cv.notify_all();
            to_raw(&n).map(Some)
        });
        let (a, _b) = pair(None, Some(slow));
        let ts: Vec<_> = (0..20usize)
            .map(|i| {
                let a = a.clone();
                std::thread::spawn(move || {
                    let got: usize = a.call(&Ctx::background(), "n", &i).unwrap();
                    assert_eq!(got, i);
                })
            })
            .collect();
        for t in ts {
            t.join().unwrap();
        }
    }

    #[test]
    fn notifications_arrive_in_order() {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let h: Handler = Arc::new(move |_, _, _, params| {
            let n: i64 = from_raw(params).unwrap();
            tx.lock().unwrap().send(n).unwrap();
            Ok(None)
        });
        let (a, _b) = pair(None, Some(h));
        for i in 0..100 {
            a.notify("ev", &i).unwrap();
        }
        for i in 0..100 {
            assert_eq!(rx.recv().unwrap(), i);
        }
    }

    #[test]
    fn call_fails_when_the_other_side_goes() {
        let (started_tx, started_rx) = mpsc::channel();
        let started_tx = Mutex::new(started_tx);
        let block: Handler = Arc::new(move |_, ctx, _, _| {
            started_tx.lock().unwrap().send(()).unwrap();
            ctx.wait();
            Ok(None)
        });
        let (a, b) = pair(None, Some(block));
        let a2 = a.clone();
        let t = std::thread::spawn(move || {
            a2.call::<_, serde_json::Value>(&Ctx::background(), "wait", &())
        });
        started_rx.recv().unwrap();
        b.close();
        assert_eq!(t.join().unwrap().unwrap_err(), CallError::Closed);
        a.wait();
        assert!(
            a.call::<_, serde_json::Value>(&Ctx::background(), "again", &())
                .is_err()
        );
    }

    #[test]
    fn a_call_gives_up_with_its_ctx() {
        let block: Handler = Arc::new(|_, ctx, _, _| {
            ctx.wait();
            Ok(None)
        });
        let (a, _b) = pair(None, Some(block));
        let ctx = Ctx::background().with_timeout(Duration::from_millis(20));
        let e = a
            .call::<_, serde_json::Value>(&ctx, "wait", &())
            .unwrap_err();
        assert_eq!(e.to_string(), "context deadline exceeded");
        let (ctx, cancel) = Ctx::background().with_cancel();
        cancel.cancel();
        let e = a
            .call::<_, serde_json::Value>(&ctx, "wait", &())
            .unwrap_err();
        assert_eq!(e.to_string(), "context canceled");
        a.close();
    }

    #[test]
    fn closed_as_soon_as_its_ctx_says_so() {
        // Whoever its Ctx wakes sees it closed: a waiter that looked at
        // is_done when woken went back to sleep on a dead connection.
        let (a, b) = pair(None, None);
        let (tx, rx) = mpsc::channel();
        let a2 = a.clone();
        let _reg = a.ctx().on_cancel(move || {
            let _ = tx.send(a2.is_done());
        });
        b.close();
        assert!(rx.recv().unwrap(), "woken by its Ctx, but not done");
        a.wait();
    }

    #[test]
    fn too_many_requests_at_once_are_refused() {
        // Each answer waits for the gate; once MAX_SERVING are waiting,
        // one more is refused rather than given a thread.
        let gate = Arc::new((Mutex::new((0usize, false)), Condvar::new()));
        let g = gate.clone();
        let block: Handler = Arc::new(move |_, _, _, _| {
            let (m, cv) = &*g;
            let mut s = m.lock().unwrap();
            s.0 += 1;
            cv.notify_all();
            while !s.1 {
                s = cv.wait(s).unwrap();
            }
            Ok(None)
        });
        let (a, _b) = pair(None, Some(block));
        let calls: Vec<_> = (0..MAX_SERVING)
            .map(|_| {
                let a = a.clone();
                std::thread::spawn(move || {
                    a.call::<_, serde_json::Value>(&Ctx::background(), "wait", &())
                })
            })
            .collect();
        {
            let (m, cv) = &*gate;
            let mut s = m.lock().unwrap();
            while s.0 < MAX_SERVING {
                s = cv.wait(s).unwrap();
            }
        }
        let e = a
            .call::<_, serde_json::Value>(&Ctx::background(), "wait", &())
            .unwrap_err();
        assert_eq!(e.rpc().map(|e| e.code), Some(CODE_LIMITED));
        {
            let (m, cv) = &*gate;
            m.lock().unwrap().1 = true;
            cv.notify_all();
        }
        for c in calls {
            c.join().unwrap().unwrap();
        }
        // Answered, their places are free again.
        a.call::<_, serde_json::Value>(&Ctx::background(), "wait", &())
            .unwrap();
    }

    #[test]
    fn oversized_frame_closes_the_connection() {
        let (x, mut y) = UnixStream::pair().unwrap();
        let c = Conn::new(x, None).unwrap();
        y.write_all(&[0xff, 0xff, 0xff, 0xff]).unwrap();
        c.wait();
        assert!(c.err().contains("over"), "{}", c.err());
    }

    #[test]
    fn wire_bytes_are_gos() {
        // What rush writes, byte for byte, and that a reply's id and a
        // request's "params": null are kept as written.
        let (x, y) = UnixStream::pair().unwrap();
        let h: Handler = Arc::new(|_, _, m, p| {
            assert_eq!(p.map(|p| p.get()), Some("null"));
            to_raw(&serde_json::json!({"m": m})).map(Some)
        });
        let _c = Conn::new(x, Some(h)).unwrap();
        let mut y2 = y.try_clone().unwrap();
        let req = br#"{"jsonrpc":"2.0","id":"a-1","method":"tools.list","params":null}"#;
        y2.write_all(&(req.len() as u32).to_be_bytes()).unwrap();
        y2.write_all(req).unwrap();
        let mut r = FramedReader(BufReader::new(y));
        let got = r.read_msg().unwrap();
        assert_eq!(
            String::from_utf8(got).unwrap(),
            r#"{"jsonrpc":"2.0","id":"a-1","result":{"m":"tools.list"}}"#
        );
        // A message that isn't JSON gets a parse error with no id.
        let bad = b"{nope";
        y2.write_all(&(bad.len() as u32).to_be_bytes()).unwrap();
        y2.write_all(bad).unwrap();
        assert_eq!(
            String::from_utf8(r.read_msg().unwrap()).unwrap(),
            r#"{"jsonrpc":"2.0","error":{"code":-32700,"message":"parse error"}}"#
        );
    }

    #[test]
    fn line_conn_speaks_mcp_stdio() {
        let (s_in, c_out) = UnixStream::pair().unwrap();
        let (s_out, c_in) = UnixStream::pair().unwrap();
        let h: Handler = Arc::new(|_, _, m, _| to_raw(&HashMap::from([("method", m)])).map(Some));
        let sc = s_in.try_clone().unwrap();
        let server = Conn::lines(
            s_in,
            s_out,
            move || {
                let _ = sc.shutdown(std::net::Shutdown::Both);
            },
            Some(h),
        );
        let cc = c_in.try_clone().unwrap();
        let client = Conn::lines(
            c_in,
            c_out,
            move || {
                let _ = cc.shutdown(std::net::Shutdown::Both);
            },
            None,
        );
        let got: HashMap<String, String> =
            client.call(&Ctx::background(), "tools/list", &()).unwrap();
        assert_eq!(got["method"], "tools/list");
        // A long line crosses the reader's buffer several times.
        let long = "x".repeat(300 << 10);
        let got: HashMap<String, String> = client.call(&Ctx::background(), &long, &()).unwrap();
        assert_eq!(got["method"], long);
        server.close();
        client.close();
    }

    #[test]
    fn line_conn_reads_a_pipe_with_the_shared_reader() {
        let (s_in, c_out) = std::io::pipe().unwrap();
        let (c_in, s_out) = std::io::pipe().unwrap();
        let h: Handler = Arc::new(|_, _, m, _| to_raw(&HashMap::from([("method", m)])).map(Some));
        let server = Conn::lines_fd(OwnedFd::from(s_in), s_out, Some(h)).unwrap();
        let client = Conn::lines_fd(OwnedFd::from(c_in), c_out, None).unwrap();
        let got: HashMap<String, String> =
            client.call(&Ctx::background(), "tools/list", &()).unwrap();
        assert_eq!(got["method"], "tools/list");
        let long = "x".repeat(300 << 10);
        let got: HashMap<String, String> = client.call(&Ctx::background(), &long, &()).unwrap();
        assert_eq!(got["method"], long);
        // Closed, it stops reading as a closed wakeable reader does, and its
        // stdin closing is the other side's end.
        server.close();
        assert_eq!(server.err(), "file already closed");
        assert_eq!(client.err(), "EOF");
        assert_eq!(
            client.call::<_, serde_json::Value>(&Ctx::background(), "x", &()),
            Err(CallError::Closed)
        );
    }

    /// Each round, b answers a's call only after telling a something, and
    /// a takes a while over what it's told.
    #[test]
    fn a_reply_never_overtakes_a_notification() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let l = log.clone();
        let on_a: Handler = Arc::new(move |_, _, _, _| {
            for _ in 0..200 {
                std::thread::yield_now();
            }
            l.lock().unwrap().push("told");
            Ok(None)
        });
        let on_b: Handler = Arc::new(|conn, _, _, _| {
            conn.notify("told", &()).map_err(Error::server)?;
            Ok(None)
        });
        let (a, _b) = pair(Some(on_a), Some(on_b));
        for _ in 0..50 {
            a.call::<_, serde_json::Value>(&Ctx::background(), "ask", &())
                .unwrap();
            log.lock().unwrap().push("answered");
        }
        assert_eq!(*log.lock().unwrap(), ["told", "answered"].repeat(50));
    }

    /// A request sent after a notification is answered only once the
    /// notification has been taken.
    #[test]
    fn a_request_never_overtakes_a_notification() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let l = log.clone();
        let on_a: Handler = Arc::new(move |_, _, method, _| {
            if method == "told" {
                for _ in 0..200 {
                    std::thread::yield_now();
                }
            }
            l.lock()
                .unwrap()
                .push(if method == "told" { "told" } else { "asked" });
            Ok(None)
        });
        let (a, b) = pair(Some(on_a), None);
        for _ in 0..50 {
            b.notify("told", &()).unwrap();
            b.call::<_, serde_json::Value>(&Ctx::background(), "ask", &())
                .unwrap();
        }
        assert_eq!(*log.lock().unwrap(), ["told", "asked"].repeat(50));
        a.close();
    }

    #[test]
    fn handlers_see_the_rush_folder_of_the_thread_that_made_it() {
        let tmp = tempfile::tempdir().unwrap();
        rush_state::set_thread_dir(Some(tmp.path().to_path_buf()));
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let h: Handler = Arc::new(move |_, _, _, _| {
            let d = rush_state::dir();
            tx.lock().unwrap().send(d.clone()).unwrap();
            to_raw(&d).map(Some)
        });
        let (a, b) = pair(Some(h), None);
        rush_state::set_thread_dir(None);
        let got: std::path::PathBuf = b.call(&Ctx::background(), "ask", &()).unwrap();
        assert_eq!(got, tmp.path(), "a request");
        assert_eq!(rx.recv().unwrap(), tmp.path());
        b.notify("told", &()).unwrap();
        assert_eq!(rx.recv().unwrap(), tmp.path(), "a notification");
        a.close();
    }
}
