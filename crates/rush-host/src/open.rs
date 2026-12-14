//! Opening a session's host for the UI: a socket that refuses, or isn't
//! there, is read against the host's info before it's called a failure.
//! A host that has gone (stopped, asleep, or ended without a word and its
//! socket left behind) is a stopped session, to be shown from its
//! transcript as any other: its leftover socket is removed. A host still
//! starting is waited for, its folder and its exit watched (no polling),
//! up to a few seconds. Only a host that runs and still doesn't answer,
//! or a dial that fails some other way, is a failure, and the UI logs it
//! as session-open-failed with the raw error (note_failed).
//!
//! Rust-only: Go's openHost (rushmode.go:1866) said "couldn't open the
//! session: <error>" for any of these.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::client::{Client, ClientError, read_info, running};
use crate::events::log_event;
use crate::paths::{dir, sock_path};
use crate::wire::Info;

/// Why a session's host couldn't be opened.
#[derive(Debug)]
pub enum Unreached {
    /// Its host has gone: the session is a stopped one, its info as it was
    /// left (stopped, or lost when it went without a word).
    Stopped(Option<Box<Info>>),
    /// Its host runs but didn't answer within the wait.
    Silent(ClientError),
    /// The dial failed some other way.
    Failed(ClientError),
}

impl Unreached {
    /// How the event names it (session-open-failed's reason).
    pub fn reason(&self) -> &'static str {
        match self {
            Unreached::Stopped(_) => "stopped",
            Unreached::Silent(_) => "not-answering",
            Unreached::Failed(_) => "failed",
        }
    }
}

/// Connects to session id's host, waiting up to wait for one still
/// starting. Waits: never on the UI thread.
pub fn open(id: &str, wait: Duration) -> Result<Client, Unreached> {
    let deadline = Instant::now() + wait;
    let mut watch: Option<Watch> = None;
    let mut cut_once = false;
    loop {
        let err = match Client::dial(id) {
            Ok(c) => return Ok(c),
            Err(e) => e,
        };
        use std::io::ErrorKind as K;
        let (refused, cut) = match &err {
            ClientError::Io(e) => match e.kind() {
                K::ConnectionRefused => (true, false),
                K::NotFound => (false, false),
                // Taken, then let go before its hello: a host coming up
                // or going.
                K::BrokenPipe | K::ConnectionReset => (false, true),
                _ => return Err(Unreached::Failed(err)),
            },
            _ => return Err(Unreached::Failed(err)),
        };
        let info = read_info(id).ok();
        let Some(pid) = info.as_ref().filter(|i| up(i)).map(|i| i.host_pid) else {
            if refused {
                remove_left(id, &err);
            }
            return Err(Unreached::Stopped(info.map(gone)));
        };
        // A host that's up and cut the hello off is dialled again once at
        // once: its folder may not change again to wake a wait.
        if cut && !cut_once {
            cut_once = true;
            continue;
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(Unreached::Silent(err));
        }
        let w = watch.get_or_insert_with(|| Watch::new(id, pid, deadline - now));
        w.wait(deadline - now);
    }
}

/// Logs that opening session id failed, reason and the raw error, so
/// `rush why` shows it.
pub fn note_failed(id: &str, reason: &str, err: &str) {
    log_event(
        id,
        "session-open-failed",
        json!({"reason": reason, "error": err}),
    );
}

/// Whether info's host is up or coming up: neither stopped nor asleep,
/// its process running.
fn up(i: &Info) -> bool {
    i.state != "stopped" && !i.sleeping && running(i)
}

/// A gone host's info as a listing reads it (Lister: revive::lose).
fn gone(mut i: Info) -> Box<Info> {
    if !i.sleeping && i.state != "stopped" {
        crate::revive::lose(&mut i);
    }
    Box::new(i)
}

/// Removes the socket a gone host left, refusing every dial: unless a
/// host is being started for it (its wake lock held), or one came up
/// since its info was read.
fn remove_left(id: &str, err: &ClientError) {
    use std::os::fd::AsRawFd;
    let Ok(lock) = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir(id).join("wake.lock"))
    else {
        return;
    };
    // SAFETY: lock's descriptor is open; LOCK_NB never waits.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return; // a host is being started: its own start removes it
    }
    if read_info(id).is_ok_and(|i| up(&i)) {
        return;
    }
    if std::fs::remove_file(sock_path(id)).is_ok() {
        log_event(
            id,
            "host-socket-removed",
            json!({"why": "its host had gone", "error": err.to_string()}),
        );
    }
}

/// What wakes a wait for a host coming up: its folder changing (its
/// socket bound, its info written) or its process ending.
struct Watch {
    w: rush_sys::fswait::Watcher,
    stop: Option<Arc<rush_sys::fswait::Stop>>,
}

impl Watch {
    fn new(id: &str, pid: i64, most: Duration) -> Watch {
        let w = rush_sys::fswait::Watcher::new();
        w.watch(&[dir(id)]);
        let stop = rush_sys::fswait::Stop::new().ok().map(Arc::new);
        if let Some(s) = stop.clone() {
            std::thread::spawn(move || {
                crate::sys::wait_exit(pid, most);
                s.close();
            });
        }
        Watch { w, stop }
    }

    fn wait(&self, most: Duration) {
        self.w.wait(self.stop.as_deref(), Some(most));
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;
    use std::process::{Child, Command, Stdio};

    use super::*;
    use crate::testing::Home;

    fn write_info(id: &str, state: &str, host_pid: i64) {
        std::fs::create_dir_all(dir(id)).unwrap();
        let info = Info {
            id: id.into(),
            state: state.into(),
            host_pid,
            ..Default::default()
        };
        std::fs::write(
            dir(id).join("info.json"),
            serde_json::to_vec(&info).unwrap(),
        )
        .unwrap();
    }

    /// A socket file with nothing listening: what a host that ended
    /// without tidying leaves.
    /// Bound but never listened on: a listener bound and dropped here
    /// can live on for a moment in a process another test forks (before
    /// its exec closes it), and take a dial meant to be refused.
    fn left_socket(id: &str) {
        use std::os::unix::ffi::OsStrExt;
        let path = sock_path(id);
        // SAFETY: a new socket of ours, bound to a path that fits
        // sun_path (checked), then closed.
        unsafe {
            let fd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
            assert!(fd >= 0, "{}", std::io::Error::last_os_error());
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            let mut addr: libc::sockaddr_un = std::mem::zeroed();
            addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
            let b = path.as_os_str().as_bytes();
            assert!(b.len() < addr.sun_path.len(), "{}", path.display());
            for (d, s) in addr.sun_path.iter_mut().zip(b) {
                *d = *s as libc::c_char;
            }
            let len = std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t;
            let r = libc::bind(fd, (&raw const addr).cast(), len);
            let e = std::io::Error::last_os_error();
            libc::close(fd);
            assert_eq!(r, 0, "{e}");
        }
        assert!(path.exists());
    }

    /// A process of this test's that runs until killed: a host's pid. It
    /// runs as rush, as only a rush process stands for a host
    /// (rush_sys::proc::rush_alive): cat, copied under that name.
    fn live() -> Child {
        static RUSH: std::sync::OnceLock<(tempfile::TempDir, std::path::PathBuf)> =
            std::sync::OnceLock::new();
        let (_, exe) = RUSH.get_or_init(|| {
            let d = tempfile::tempdir().unwrap();
            let exe = d.path().join("rush");
            std::fs::copy("/bin/cat", &exe).unwrap();
            (d, exe)
        });
        Command::new(exe)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap()
    }

    fn events(id: &str) -> String {
        crate::events::flush_test();
        std::fs::read_to_string(crate::paths::events_path(id)).unwrap_or_default()
    }

    // A refused or missing socket whose host has gone is a stopped
    // session, read as a listing reads it, its leftover socket removed:
    // no failure.
    #[test]
    fn a_gone_hosts_socket_is_a_stopped_session() {
        let _h = Home::new();
        let cases: [(&str, &str, bool, &str); 4] = [
            ("gone-idle", "idle", true, "stopped"),
            ("gone-working", "working", true, "stopped"),
            ("said-stopped", "stopped", true, "stopped"),
            ("no-socket", "idle", false, "stopped"),
        ];
        for (id, state, sock, want) in cases {
            write_info(id, state, 0);
            if sock {
                left_socket(id);
            }
            let i = match open(id, Duration::from_secs(5)) {
                Err(Unreached::Stopped(Some(i))) => i,
                r => panic!("{id}: {:?}", r.err()),
            };
            assert_eq!(i.state, want, "{id}");
            assert!(!sock_path(id).exists(), "{id}: its socket stayed");
        }
        assert!(events("gone-idle").contains("\"host-socket-removed\""));
        // No info at all: stopped too, with nothing to show of it.
        std::fs::create_dir_all(dir("bare")).unwrap();
        left_socket("bare");
        assert!(matches!(
            open("bare", Duration::ZERO),
            Err(Unreached::Stopped(None))
        ));
    }

    // A host that runs but doesn't answer is a failure, its raw error
    // kept; the failure's event says why. Once its process has ended it's
    // a stopped one.
    #[test]
    fn a_running_host_that_doesnt_answer_fails() {
        let _h = Home::new();
        let mut p = live();
        write_info("silent", "idle", p.id() as i64);
        left_socket("silent");
        let e = match open("silent", Duration::ZERO) {
            Err(e) => e,
            Ok(_) => panic!("reached a host that isn't listening"),
        };
        let Unreached::Silent(ClientError::Io(io)) = &e else {
            panic!("{e:?}");
        };
        assert_eq!(io.kind(), std::io::ErrorKind::ConnectionRefused);
        assert!(sock_path("silent").exists(), "a live host's socket stays");
        note_failed("silent", e.reason(), &io.to_string());
        let ev = events("silent");
        assert!(ev.contains("\"session-open-failed\""), "{ev}");
        assert!(ev.contains("\"not-answering\""), "{ev}");
        assert!(ev.contains(&io.to_string()), "{ev}");
        p.kill().unwrap();
        p.wait().unwrap();
        assert!(matches!(
            open("silent", Duration::from_secs(5)),
            Err(Unreached::Stopped(_))
        ));
        assert!(!sock_path("silent").exists());
    }

    // A host still starting is waited for: reached once it listens.
    #[test]
    fn a_starting_host_is_waited_for() {
        let h = Home::new();
        let mut p = live();
        write_info("starting", "starting", p.id() as i64);
        left_socket("starting");
        let home = h.path();
        // The host holds the connection until the open is done, so the
        // open's hello never meets a closed pipe.
        let (done, held) = std::sync::mpsc::channel::<()>();
        let t = std::thread::spawn(move || {
            Home::enter(&home);
            let _ = std::fs::remove_file(sock_path("starting"));
            let ln = UnixListener::bind(sock_path("starting")).unwrap();
            let (_conn, _) = ln.accept().unwrap();
            let _ = held.recv();
        });
        let r = open("starting", Duration::from_secs(10));
        let _ = done.send(());
        assert!(r.is_ok(), "{:?}", r.err());
        t.join().unwrap();
        p.kill().unwrap();
        p.wait().unwrap();
    }
}
