//! rush asking this machine's own serve for a pairing code and the paired
//! devices, over a socket in rush's folder that only you can open. The
//! token it used to send is in the keychain on macOS, which gives it to
//! serve, started at login, and to nothing in an SSH session: rush there
//! couldn't pair a device. Being able to open the socket is what the
//! token's file was before the keychain (0600), with no secret written
//! down. It answers only what [`Server::own`] lists. The sign-in of a
//! machine connected over SSH goes to the keychain the same way: serve
//! puts it there, and never says one. Rust-only.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::ctx::Ctx;
use crate::http::Response;
use crate::server::Server;

/// The most a question may be: a method and a path, with a device's id or
/// a machine's sign-in.
const ASK_MOST: u64 = 1024;
/// How long one that connects has to ask.
const ASK_WITHIN: Duration = Duration::from_secs(5);
/// The most an answer may be, and how long it may take.
const ANSWER_MOST: u64 = 4 << 20;
const ANSWER_WITHIN: Duration = Duration::from_secs(10);

pub(crate) fn path() -> PathBuf {
    crate::config::dir().join("serve.sock")
}

/// Answers on the socket at p until ctx ends. It's bound under another
/// name and put in place once only you can open it: one a serve left
/// behind is replaced.
pub(crate) fn listen(s: Arc<Server>, ctx: &Ctx, p: &Path) -> std::io::Result<()> {
    let tmp = p.with_extension(format!("{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let ln = UnixListener::bind(&tmp)?;
    let placed = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))
        .and_then(|()| std::fs::metadata(&tmp))
        .and_then(|m| std::fs::rename(&tmp, p).map(|()| m.ino()));
    let ino = match placed {
        Ok(i) => i,
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    };
    let (ctx, p) = (ctx.clone(), p.to_path_buf());
    // The end wakes the accept by connecting to it, unless another serve's
    // socket is there by now: then it's left to end with the process.
    {
        let (ctx, p) = (ctx.clone(), p.clone());
        std::thread::Builder::new()
            .name("serve-own-stop".into())
            .spawn(move || {
                ctx.wait();
                if std::fs::metadata(&p).is_ok_and(|m| m.ino() == ino) {
                    let _ = UnixStream::connect(&p);
                    let _ = std::fs::remove_file(&p);
                }
            })?;
    }
    std::thread::Builder::new()
        .name("serve-own".into())
        .spawn(move || {
            while let Ok((c, _)) = ln.accept() {
                if ctx.done() {
                    return;
                }
                let _ = answer(&s, c);
            }
        })?;
    Ok(())
}

fn answer(s: &Server, c: UnixStream) -> std::io::Result<()> {
    c.set_read_timeout(Some(ASK_WITHIN))?;
    c.set_write_timeout(Some(ASK_WITHIN))?;
    let mut line = String::new();
    BufReader::new((&c).take(ASK_MOST)).read_line(&mut line)?;
    let r: Response = match line.trim_end().split_once(' ') {
        Some((m, p)) if line.ends_with('\n') => s.own(m, p),
        _ => return Ok(()),
    };
    let mut w = &c;
    writeln!(w, "{}", r.status)?;
    w.write_all(r.bytes())
}

/// What the serve at p answers to method and path: its status and body.
/// None when none answers there: it's off, or from before this.
pub(crate) fn ask(p: &Path, method: &str, path: &str) -> Option<(u16, Vec<u8>)> {
    let c = UnixStream::connect(p).ok()?;
    c.set_read_timeout(Some(ANSWER_WITHIN)).ok()?;
    c.set_write_timeout(Some(ANSWER_WITHIN)).ok()?;
    (&c).write_all(format!("{method} {path}\n").as_bytes())
        .ok()?;
    let mut r = BufReader::new((&c).take(ANSWER_MOST));
    let mut status = String::new();
    r.read_line(&mut status).ok()?;
    let mut body = Vec::new();
    r.read_to_end(&mut body).ok()?;
    Some((status.trim().parse().ok()?, body))
}

/// Has this machine's serve put a machine's sign-in in the keychain as
/// key; whether it did.
pub(crate) fn keep(key: &str, token: &str) -> bool {
    // One word of a path: a sign-in that isn't is no serve's of ours.
    let word = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
    !token.is_empty()
        && token.bytes().all(word)
        && ask(&path(), "POST", &format!("/api/keep/{key}/{token}")).is_some_and(|(s, _)| s == 200)
}
