//! Every conversation on this machine searched at once, for the app: what
//! rush's own search finds, over the same indexes on disk (rush_convo's
//! Library), sent as it's found, the sessions you used last first.
//! After the terminal's bar (rush-ui-base's search.rs). Rust-only.

use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use rush_convo::search::{Found, Reader, library, words};
use rush_core::adapter::{Registry, read_history};
use rush_host::Info;
use serde_json::{Value, json};

use crate::http::{Request, Response};
use crate::rows;
use crate::server::{Server, fail, history_parts, sse, sse_headers};

/// Conversations read side by side: they're big, and this machine is at
/// other work.
const READERS: usize = 4;
/// The most conversations told of, and the hits of each.
const SESSIONS_MOST: usize = 60;
const HITS_MOST: usize = 4;
/// The hits when it's one conversation that's searched.
const HITS_OF_ONE: usize = 60;
/// A longer query isn't one a person typed.
const QUERY_MOST: usize = 300;

/// Where info's conversation is and how it's read, as the terminal's
/// conversation_of has it; None when there's none on disk.
fn source(reg: &Registry, info: &Info) -> Option<(String, Reader)> {
    let (a, s) = history_parts(reg, info)?;
    if s.transcript.is_empty() {
        return None;
    }
    let path = s.transcript.clone();
    if a.claude_transcripts()
        && let Some(n) = reg.native_agent().filter(|n| n.native().is_some())
    {
        let decode: rush_convo::transcript::Decode = Arc::new(move || match n.native() {
            Some(n) => n.messages(),
            None => unreachable!("the native agent was checked to read messages"),
        });
        return Some((path, Reader::Transcript(decode)));
    }
    a.history_reader()?;
    let read = Mutex::new((a, s));
    Some((
        path,
        Reader::Other(Arc::new(move || {
            let (a, s) = &*read.lock().ok()?;
            let evs = read_history(a.history_reader()?, s, 0).ok()?;
            let mut sess = rush_convo::Session::new();
            for ev in &evs {
                sess.apply(ev, 0);
            }
            Some(sess)
        })),
    ))
}

/// The sessions a search looks in: those you started, the ones used last
/// first, then the runs they started, which the app opens under them.
fn order(infos: &mut Vec<Arc<Info>>, marks: &rows::Marks) {
    infos.retain(|i| !marks.hid(&i.id) && i.remote.is_empty() && !i.session_id.is_empty());
    infos.sort_by_key(|i| {
        let run = i.meta.get("spawnedBy").is_some_and(|s| !s.is_empty());
        (run, std::cmp::Reverse(i.updated_at.to_ms()))
    });
}

fn told(i: &Info, rank: usize, f: &Found) -> Value {
    json!({ "t": "found", "e": {
        "id": i.id, "name": i.name, "rank": rank, "total": f.total,
        "hits": f.hits.iter().map(|h| json!({
            "who": h.who, "snippet": h.snippet, "at": h.at, "ref": h.r#ref,
        })).collect::<Vec<_>>(),
    }})
}

/// How far on from a time what was said then is looked for: a turn that
/// went on for hours.
const TURN_MOST: u64 = 64 << 20;

/// Where a transcript's lines are `after` lines past `at` (ms), or past the
/// first from then with all the words of `near`, and the transcript's
/// length. Found by halves, as its lines are in the order they were said,
/// so one of hundreds of MB takes no longer.
pub(crate) fn line_after(
    path: &str,
    at: i64,
    near: &str,
    after: usize,
) -> std::io::Result<(u64, u64)> {
    let f = std::fs::File::open(path)?;
    let size = f.metadata()?.len();
    let mut r = BufReader::with_capacity(64 << 10, f);
    let (mut lo, mut hi) = (0, size);
    while hi - lo > 64 << 10 {
        let mid = lo + (hi - lo) / 2;
        match stamped(&mut r, mid, hi)? {
            Some((start, t)) if t < at => lo = start,
            _ => hi = mid,
        }
    }
    // Only words written the same in JSON.
    let words: Vec<&[u8]> = near
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() > 2)
        .take(8)
        .map(str::as_bytes)
        .collect();
    if !words.is_empty()
        && let Some(end) = along(&mut r, lo, after, &mut |line| {
            stamp(line).is_some_and(|t| t >= at)
                && words
                    .iter()
                    .all(|w| memchr::memmem::find(line, w).is_some())
        })?
    {
        return Ok((end, size));
    }
    let end = along(&mut r, lo, after, &mut |line| {
        stamp(line).is_some_and(|t| t > at)
    })?;
    Ok((end.unwrap_or(size), size))
}

/// The place `after` lines on from the first that's wanted, from `from`;
/// None when none is.
fn along(
    r: &mut BufReader<std::fs::File>,
    from: u64,
    after: usize,
    wanted: &mut dyn FnMut(&[u8]) -> bool,
) -> std::io::Result<Option<u64>> {
    r.seek(SeekFrom::Start(from))?;
    let (mut pos, mut past, mut line) = (from, 0, Vec::new());
    loop {
        line.clear();
        let n = r.read_until(b'\n', &mut line)?;
        if n == 0 || past > 0 && past >= after {
            return Ok((past > 0).then_some(pos));
        }
        if past > 0 || wanted(&line) {
            past += 1;
        } else if pos - from > TURN_MOST {
            return Ok(None);
        }
        pos += n as u64;
    }
}

/// The first whole line past `from` that says when it was, and where it
/// begins; None when there's none before `end`.
fn stamped(
    r: &mut BufReader<std::fs::File>,
    from: u64,
    end: u64,
) -> std::io::Result<Option<(u64, i64)>> {
    r.seek(SeekFrom::Start(from))?;
    let mut line = Vec::new();
    let mut pos = from + r.read_until(b'\n', &mut line)? as u64;
    while pos < end {
        line.clear();
        let n = r.read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        if let Some(t) = stamp(&line) {
            return Ok(Some((pos, t)));
        }
        pos += n as u64;
    }
    Ok(None)
}

/// When a transcript's line was written, as every agent rush reads by
/// windows puts it.
fn stamp(line: &[u8]) -> Option<i64> {
    let key = b"\"timestamp\":\"";
    let i = memchr::memmem::find(line, key)? + key.len();
    let n = memchr::memchr(b'"', &line[i..])?;
    let t = std::str::from_utf8(&line[i..i + n]).ok()?;
    rush_state::Time::parse(t).map(|t| t.to_ms())
}

impl Server {
    /// GET /api/search?q=…: each conversation that holds it as it's found,
    /// {"t":"found","e":{id, name, rank, total, hits}}, then {"t":"done"}.
    /// It stops when whoever asked goes. ?in= is one session's id: only it's
    /// searched, for more of its hits.
    pub(crate) fn search(&self, r: &Request) -> Response {
        let q = r.query_get("q").unwrap_or_default().trim().to_string();
        if q.len() > QUERY_MOST {
            return fail(400, "that's too long to search for");
        }
        if words(&q).iter().all(|w| w.chars().count() < 2) {
            return fail(400, "search for two letters or more");
        }
        let one = r.query_get("in").filter(|s| !s.is_empty());
        let most = if one.is_some() {
            HITS_OF_ONE
        } else {
            HITS_MOST
        };
        let (ctx, reg) = (r.ctx.clone(), self.reg.clone());
        let mut resp = Response::stream(
            200,
            Box::new(move |w: &mut dyn Write| {
                library().set_dir(Some(rush_state::dir().join("search")));
                let mut infos = rush_host::Lister::default().list_shared().to_vec();
                match &one {
                    Some(id) => infos.retain(|i| i.id == *id),
                    None => order(&mut infos, &rows::marks()),
                }
                let (next, over) = (AtomicUsize::new(0), AtomicBool::new(false));
                let (tx, rx) = mpsc::channel::<(usize, Found)>();
                let (infos, q, next, over, ctx, reg) = (&infos, &q, &next, &over, &ctx, &reg);
                std::thread::scope(|sc| {
                    for _ in 0..READERS {
                        let tx = tx.clone();
                        sc.spawn(move || {
                            while !over.load(Ordering::Relaxed) && !ctx.done() {
                                let n = next.fetch_add(1, Ordering::Relaxed);
                                let Some(i) = infos.get(n) else { return };
                                let Some((path, read)) = source(reg, i) else {
                                    continue;
                                };
                                let f = library().search(&path, q, most, &read).unwrap_or_default();
                                if !f.hits.is_empty() && tx.send((n, f)).is_err() {
                                    return;
                                }
                            }
                        });
                    }
                    drop(tx);
                    let mut n = 0;
                    for (rank, f) in rx {
                        let b = serde_json::to_vec(&told(&infos[rank], rank, &f));
                        n += 1;
                        if !sse(w, Some(&b.unwrap_or_default())) || n >= SESSIONS_MOST {
                            over.store(true, Ordering::Relaxed);
                            break;
                        }
                    }
                });
                let end = json!({ "t": "done", "e": { "looked": next.load(Ordering::Relaxed).min(infos.len()), "of": infos.len() } });
                sse(w, Some(&serde_json::to_vec(&end).unwrap_or_default()));
            }),
        );
        sse_headers(&mut resp);
        resp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The place found by halves is the one reading every line finds.
    #[test]
    fn a_time_is_found_in_a_transcript() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("s.jsonl");
        let pad = "x".repeat(700);
        let mut starts = vec![];
        let mut body = String::new();
        for i in 0..2000 {
            starts.push(body.len() as u64);
            // Some lines say no time, as titles and settings don't.
            if i % 7 == 3 {
                body.push_str("{\"type\":\"title\"}\n");
            } else {
                body.push_str(&format!(
                    "{{\"text\":\"said {i} {pad}\",\"timestamp\":\"2026-01-01T{:02}:{:02}:{:02}.000Z\"}}\n",
                    i / 3600,
                    i / 60 % 60,
                    i % 60
                ));
            }
        }
        std::fs::write(&path, &body).unwrap();
        let p = path.to_str().unwrap();
        let t0 = rush_state::Time::parse("2026-01-01T00:00:00Z")
            .unwrap()
            .to_ms();
        let size = body.len() as u64;
        for (at, after, want) in [
            (0, 5, starts[6]),
            (-10, 5, starts[5]),
            (1000, 1, starts[1002]),
            (1234, 40, starts[1276]),
            (1999, 40, size),
            (9999, 40, size),
        ] {
            assert_eq!(
                line_after(p, t0 + at * 1000, "", after).unwrap(),
                (want, size),
                "{at}"
            );
        }
        // What was said late in a long turn is found by its words, and
        // words that aren't there leave the time.
        for (at, near, want) in [
            (100, "…said 1500", starts[1505]),
            (100, "héllo, said \"1500\"", starts[107]),
            (1600, "said 1500", starts[1606]),
            (100, "nowhere", starts[107]),
        ] {
            assert_eq!(
                line_after(p, t0 + at * 1000, near, 5).unwrap(),
                (want, size),
                "{near}"
            );
        }
    }
}
