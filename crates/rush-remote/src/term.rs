//! The terminal app in the browser: rush itself on a pty of its own, its
//! screen streamed as it's written and drawn cell for cell (web/term.js),
//! keys and the mouse sent back. The same program as in a terminal and
//! over SSH (sshd.rs), so nothing is said or done differently. Rust-only.
//!
//! Whoever has it can do all the owner can in rush, a shell included. A
//! remote client may start an agent that never asks in any folder already,
//! so that's no more than it had; where remote.json's workspaces hold it to
//! some folders it isn't given.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::json;

use crate::config::{hex, rand_bytes};
use crate::http::{Request, Response};
use crate::server::{Server, fail, read_json, sse, sse_headers, valid_id, write_json};
use crate::sshd::{set_size, spawn};

/// How long one nobody looks at is kept: a page that reconnects has it as
/// it was.
const KEEP: Duration = Duration::from_secs(60);

/// The most at once; the one longest unseen makes way for another.
const MOST: usize = 8;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The browsers' terminals, by id.
#[derive(Default)]
pub(crate) struct Terms {
    by: Mutex<HashMap<String, Arc<Term>>>,
}

struct Term {
    pid: i32,
    master: File,
    st: Mutex<State>,
}

struct State {
    on: Option<SyncSender<Vec<u8>>>,
    /// Which stream has it: an older one that ends leaves it be.
    turn: u64,
    /// When it was last looked at.
    seen: Instant,
    ended: bool,
}

impl Term {
    fn stop(&self) {
        if !lock(&self.st).ended {
            // SAFETY: a signal to rush's own process, not reaped yet.
            unsafe { libc::kill(self.pid, libc::SIGHUP) };
        }
    }

    fn resize(&self, cols: u16, rows: u16) {
        set_size(self.master.as_raw_fd(), cols, rows);
        if !lock(&self.st).ended {
            // The same size again draws it all, as over SSH.
            // SAFETY: a signal to rush's own process, not reaped yet.
            unsafe { libc::kill(self.pid, libc::SIGWINCH) };
        }
    }

    /// Reads rush's screen to its end. Between streams it's dropped: the
    /// next gets a whole frame.
    fn pump(&self, mut from: File, colours: &str) {
        let mut buf = vec![0u8; 32 << 10];
        let mut asked: Vec<u8> = Vec::new();
        let mut told = false;
        loop {
            let n = match from.read(&mut buf) {
                Ok(0) => return,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return,
            };
            if !told {
                // As it starts it asks for the colours it's on, and waits.
                asked.extend_from_slice(&buf[..n]);
                if asked.windows(3).any(|w| w == b"\x1b[c") {
                    let _ = (&self.master).write_all(colours.as_bytes());
                    told = true;
                    asked = Vec::new();
                }
            }
            let on = lock(&self.st).on.clone();
            if let Some(on) = on {
                // A browser that's slow holds rush up, as a slow terminal does.
                let _ = on.send(buf[..n].to_vec());
            }
        }
    }
}

#[derive(Deserialize)]
struct Size {
    cols: u16,
    rows: u16,
}

impl Size {
    fn ok(&self) -> (u16, u16) {
        (self.cols.clamp(20, 600), self.rows.clamp(8, 300))
    }
}

/// `rgb:RRRR/GGGG/BBBB` of a page's "#rrggbb".
fn osc_colour(c: &str) -> Option<String> {
    let c = c.strip_prefix('#')?;
    if c.len() != 6 || !c.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let p: Vec<String> = [0, 2, 4].iter().map(|&i| c[i..i + 2].repeat(2)).collect();
    Some(format!("rgb:{}", p.join("/")))
}

impl Server {
    /// Starts one of the page's size, on a session when it names one.
    pub(crate) fn term_new(&self, r: &Request) -> Response {
        #[derive(Deserialize)]
        struct In {
            #[serde(flatten)]
            size: Size,
            #[serde(default)]
            open: String,
            #[serde(default)]
            text: String,
            #[serde(default)]
            ground: String,
        }
        if !self.config.workspaces.is_empty() {
            return fail(403, "this machine keeps remote devices to its workspaces");
        }
        let q = match read_json::<In>(r, 4 << 10) {
            Ok(q) => q,
            Err(e) => return fail(400, &e),
        };
        let args: &[&str] = match q.open.as_str() {
            "" => &[],
            id if valid_id(id) => &["open", id],
            _ => return fail(404, "no such session"),
        };
        let mut colours = String::new();
        for (n, c) in [(10, &q.text), (11, &q.ground)] {
            if let Some(c) = osc_colour(c) {
                colours.push_str(&format!("\x1b]{n};{c}\x1b\\"));
            }
        }
        colours.push_str("\x1b[?62;22c");
        let (mut child, master) = match spawn("xterm-256color", q.size.ok(), args) {
            Ok(x) => x,
            Err(e) => return fail(500, &format!("couldn't start rush: {e}")),
        };
        let from = match master.try_clone() {
            Ok(f) => f,
            Err(e) => return fail(500, &e.to_string()),
        };
        let id = hex(&rand_bytes(16));
        let t = Arc::new(Term {
            pid: child.id() as i32,
            master,
            st: Mutex::new(State {
                on: None,
                turn: 0,
                seen: Instant::now(),
                ended: false,
            }),
        });
        let old = {
            let mut by = lock(&self.terms.by);
            by.retain(|_, t| !lock(&t.st).ended);
            let old = (by.len() >= MOST)
                .then(|| {
                    by.iter()
                        .min_by_key(|(_, t)| {
                            let s = lock(&t.st);
                            (s.on.is_some(), s.seen)
                        })
                        .map(|(k, _)| k.clone())
                })
                .flatten()
                .and_then(|k| by.remove(&k));
            by.insert(id.clone(), t.clone());
            old
        };
        if let Some(old) = old {
            old.stop();
        }
        keep(Arc::downgrade(&t), 0);
        std::thread::spawn(move || {
            t.pump(from, &colours);
            // Its screen has closed. Marked before it's reaped, so no
            // signal goes to another process with its number.
            {
                let mut st = lock(&t.st);
                st.ended = true;
                st.on = None;
            }
            let _ = child.wait();
        });
        write_json(&json!({ "id": id }))
    }

    /// The terminal's screen as it's written: {"o": text}, then
    /// {"end": true} once rush was closed. A POST has its keys or its size.
    pub(crate) fn term(&self, r: &Request, id: &str) -> Response {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct In {
            keys: String,
            size: Option<Size>,
        }
        let Some(t) = lock(&self.terms.by).get(id).cloned() else {
            return fail(404, "that terminal has closed");
        };
        if r.method == "POST" {
            let q = match read_json::<In>(r, 4 << 20) {
                Ok(q) => q,
                Err(e) => return fail(400, &e),
            };
            if lock(&t.st).ended {
                return fail(410, "that terminal has closed");
            }
            if let Some(s) = q.size {
                let (c, n) = s.ok();
                t.resize(c, n);
            }
            if !q.keys.is_empty()
                && let Err(e) = (&t.master).write_all(q.keys.as_bytes())
            {
                return fail(410, &e.to_string());
            }
            return Response::new(204, Vec::new());
        }
        let (tx, rx) = sync_channel(64);
        let turn = {
            let mut st = lock(&t.st);
            if st.ended {
                return fail(410, "that terminal has closed");
            }
            st.on = Some(tx);
            st.turn += 1;
            st.seen = Instant::now();
            st.turn
        };
        // SAFETY: a signal to rush's own process: it draws a whole frame.
        unsafe { libc::kill(t.pid, libc::SIGWINCH) };
        let ctx = r.ctx.clone();
        let mut resp = Response::stream(
            200,
            Box::new(move |w: &mut dyn Write| {
                let ended = show(&rx, w, &|| ctx.done());
                let left = {
                    let mut st = lock(&t.st);
                    st.seen = Instant::now();
                    let mine = st.turn == turn;
                    if mine {
                        st.on = None;
                    }
                    mine
                };
                if ended && left && lock(&t.st).ended {
                    let _ = sse(w, Some(br#"{"end":true}"#));
                } else if ctx.done() {
                    // Unpaired, or serve is ending.
                    t.stop();
                } else if left {
                    keep(Arc::downgrade(&t), turn);
                }
            }),
        );
        sse_headers(&mut resp);
        resp
    }

    /// Ends every browser's terminal.
    pub(crate) fn end_terms(&self) {
        for t in lock(&self.terms.by).values() {
            t.stop();
        }
    }
}

/// Stops t unless another stream has it within KEEP of turn's end.
fn keep(t: Weak<Term>, turn: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(KEEP);
        if let Some(t) = t.upgrade() {
            let alone = {
                let st = lock(&t.st);
                st.turn == turn && st.on.is_none()
            };
            if alone {
                t.stop();
            }
        }
    });
}

/// Writes what comes on rx till its sender goes (true) or the browser does.
/// What's waiting goes as one, never cut inside a character.
fn show(rx: &Receiver<Vec<u8>>, w: &mut dyn Write, done: &dyn Fn() -> bool) -> bool {
    let mut part: Vec<u8> = Vec::new();
    let mut quiet = 0;
    loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(b) => part.extend_from_slice(&b),
            Err(RecvTimeoutError::Disconnected) => return true,
            Err(RecvTimeoutError::Timeout) => {
                quiet += 1;
                if done() || (quiet % 10 == 0 && !sse(w, None)) {
                    return false;
                }
                continue;
            }
        }
        while part.len() < 256 << 10
            && let Ok(b) = rx.try_recv()
        {
            part.extend_from_slice(&b);
        }
        quiet = 0;
        let whole = whole(&part);
        let text = String::from_utf8_lossy(&part[..whole]).into_owned();
        part.drain(..whole);
        if done() || !sse(w, Some(json!({ "o": text }).to_string().as_bytes())) {
            return false;
        }
    }
}

/// How much of b ends between characters.
fn whole(b: &[u8]) -> usize {
    match std::str::from_utf8(b) {
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        _ => b.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_cut_between_characters() {
        let (tx, rx) = sync_channel(4);
        let b = "a─✻".as_bytes();
        for p in [&b[..2], &b[2..5], &b[5..]] {
            tx.send(p.to_vec()).unwrap();
        }
        drop(tx);
        let mut out = Vec::new();
        assert!(show(&rx, &mut out, &|| false));
        assert_eq!(String::from_utf8(out).unwrap(), "data: {\"o\":\"a─✻\"}\n\n");
        assert_eq!(whole(&b[..2]), 1);
        assert_eq!(whole(b), b.len());
    }

    #[test]
    fn a_page_says_its_colours() {
        for (c, want) in [
            ("#16181c", Some("rgb:1616/1818/1c1c")),
            ("#16181", None),
            ("16181cc", None),
            ("#\x1b[c000", None),
        ] {
            assert_eq!(osc_colour(c).as_deref(), want, "{c:?}");
        }
    }
}
