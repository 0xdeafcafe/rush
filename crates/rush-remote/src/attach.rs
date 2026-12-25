//! Another machine's sessions as part of this machine's rush: each shows in
//! the list and opens in the view like a local one, and is driven through
//! that machine's serve. It stands in for their hosts: for every remote
//! session it keeps a session folder, with an info file and a host socket,
//! that speaks the host protocol on one side and serve's HTTP on the
//! other. Nothing runs here: the agent, its files and its tools stay on
//! the other machine.
//!
//! What it can't be, it says: only the ops serve allows pass; each
//! stand-in carries Info.remote, which the view and the host module check
//! before any local action; its working folder is under a folder of
//! rush's own that nothing can enter (unreachable), so a path that also
//! exists here is never the session's; and history is what serve replays.
//! A folder is its own only if it holds the marker it wrote.
//!
//! After Go's internal/remote/attach.go (Attach :46, attachPeers :84,
//! alias :137, marker :150, localID :172, unreachable :182, localInfo
//! :207, readMarker :227, purge :242, owns :262, drop :268, reserve :286,
//! sync :325, validRemoteID :372, serve :377, conn :391, op :447,
//! readPictures :488, hostError :519, hostLine :527).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rush_core::event::Event;
use rush_host::Info;
use rush_state::Time;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::client::{peer_get, status_line};
use crate::config::{Peer, current, dir, hex, or, rand_bytes};
use crate::ctx::Ctx;
use crate::expose::{Log, fields, say};
use crate::git::unreachable;
use crate::server::{ErrorBody, Picture, REMOTE_OPS, RemoteOp, Session};

/// bridge.json in an alias's folder: the proof an attach made the folder,
/// for which machine and session, and which attach (pid) keeps it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Marker {
    machine: String,
    #[serde(rename = "remoteId")]
    remote_id: String,
    pid: i64,
    token: String,
}

const MARKER: &str = "bridge.json";

/// The n-th id a remote session may have here: eight hex digits, from the
/// machine, its own id and n.
pub fn local_id(machine: &str, rid: &str, n: u32) -> String {
    hex(&Sha256::digest(format!("{machine}/{rid}/{n}").as_bytes())[..4])
}

fn make_unreachable(machine: &str) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let d = unreachable(machine);
    if let Some(p) = d.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(p)
            .map_err(|e| e.to_string())?;
    }
    match std::fs::DirBuilder::new().mode(0o000).create(&d) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e.to_string()),
        _ => {}
    }
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o000)).map_err(|e| e.to_string())
}

fn remove_unreachable(machine: &str) {
    use std::os::unix::fs::PermissionsExt;
    let d = unreachable(machine);
    let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700));
    let _ = std::fs::remove_dir(&d);
}

/// A folder on machine, under the placeholder nothing here can enter: made
/// clean before it's put there, so no `..` in it climbs out to a real one.
pub(crate) fn placed(machine: &str, dir: &str) -> String {
    let there = crate::server::clean(&Path::new("/").join(dir.trim_start_matches('/')));
    unreachable(machine)
        .join(there.strip_prefix("/").unwrap_or(&there))
        .to_string_lossy()
        .into_owned()
}

/// One of a conversation's events without the paths and sessions that
/// would be read as this machine's: its folder is where rush runs git and
/// commands, a picture's path and a task's output file are opened.
fn local_event(machine: &str, ev: &mut Event) {
    match ev {
        Event::Init(e) => {
            e.cwd = placed(machine, &e.cwd);
            e.session_id.clear();
        }
        Event::Message(e) => {
            for p in &mut e.parts {
                if let Some(i) = &mut p.image {
                    i.path.clear();
                }
            }
        }
        Event::Exchange(e) => {
            e.images.clear();
            e.sender.session_id.clear();
            e.receiver.session_id.clear();
        }
        Event::TaskDone(e) => e.output_file.clear(),
        _ => {}
    }
}

/// A remote session's info as this machine shows it, as the stand-in with
/// id: marked remote, with the attach's pid, and nothing of the agent's
/// own processes or folders.
pub fn local_info(machine: &str, id: &str, pid: i64, mut i: Info) -> Info {
    let rid = std::mem::take(&mut i.id);
    i.id = id.into();
    i.remote = machine.into();
    i.remote_id = rid.clone();
    i.host_pid = pid;
    i.claude_pid = 0;
    // Waking is the remote's, on a send.
    i.sleeping = false;
    // Its folder is its own machine's: made clean before it's put under
    // the placeholder, so no `..` in it climbs out to a real one here.
    i.cwd = placed(machine, &i.cwd);
    i.cwd_at = Time::default();
    // Paths, sessions and logins it names would be read as this machine's:
    // a queued message's image would be read here and sent there.
    i.temp_dir.clear();
    i.left.clear();
    i.queue_images.clear();
    i.workspace = None;
    i.home.clear();
    i.login.clear();
    i.successor.clear();
    i.exe = Default::default();
    i.upgrades = false;
    i.upgrade.clear();
    // Its row's key is made of its account, and logins are switched by it:
    // one name for all that machine's, that no login here has and that it
    // can't change. A session, profile, plugin or agent it names would be
    // looked up here too.
    i.account = format!("@{machine}");
    i.session_id.clear();
    i.profile.clear();
    i.started_by.clear();
    i.meta.clear();
    if i.name.is_empty() {
        i.name = rid;
    }
    i.name = format!("{} @{machine}", i.name);
    i
}

/// dir's marker, if dir is a real folder (not a link) that has one.
fn read_marker(d: &Path) -> Option<Marker> {
    let st = std::fs::symlink_metadata(d).ok()?;
    if !st.is_dir() {
        return None;
    }
    let m: Marker = serde_json::from_slice(&std::fs::read(d.join(MARKER)).ok()?).ok()?;
    (!m.token.is_empty()).then_some(m)
}

/// One remote session as a local one.
struct Alias {
    id: String,
    rid: String,
    dir: PathBuf,
    token: String,
    /// Ends its accepting, and its views' connections.
    stop: Ctx,
    wake: Option<UnixStream>,
    /// info.json as last written.
    last: Vec<u8>,
}

impl Alias {
    /// Whether its folder is still the one it made.
    fn owns(&self) -> bool {
        read_marker(&self.dir).is_some_and(|m| m.token == self.token)
    }
}

/// What an attach last heard, beside its lock: which address it's for,
/// and when that answered. The lock alone says only that one is trying.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Heard {
    to: String,
    at: i64,
}

/// The longest line taken from another machine, and the most sessions.
const LINE_MOST: u64 = 64 << 20;
const SESSIONS_MOST: usize = 5000;

/// How long an answer counts for: a few of the attach's rounds.
const FRESH: i64 = 20_000;

fn heard_file(machine: &str) -> PathBuf {
    dir().join(format!("attach-{machine}.json"))
}

/// p's address and token, as one word that gives neither away.
fn address(p: &Peer) -> String {
    hex(&Sha256::digest(format!("{}\0{}{}", p.url, p.token, p.key).as_bytes())[..8])
}

/// Whether p's agents are being followed now: an attach runs, to the
/// address p has, and it answered lately.
pub fn following(p: &Peer) -> bool {
    let heard: Heard = std::fs::read(heard_file(&p.name))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let age = Time::now().to_ms() - heard.at;
    heard.to == address(p) && (0..FRESH).contains(&age) && crate::client::attached(&p.name)
}

struct Bridge {
    p: Peer,
    log: Log,
    pid: i64,
    ctx: Ctx,
    sess: Mutex<HashMap<String, Alias>>,
}

/// Makes p's sessions part of this machine's rush until ctx ends, then
/// removes what it made, and only that.
pub fn attach(ctx: &Ctx, p: &Peer, log: &Log) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    // One attach per machine: a second would take over the first's sockets.
    std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(dir().join(format!("attach-{}.lock", p.name)))
        .map_err(|e| e.to_string())?;
    // SAFETY: flock on a file this holds open for the attach's life.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(format!("already attached to {} by another rush", p.name));
    }
    make_unreachable(&p.name)?;
    std::fs::create_dir_all(rush_host::root()).map_err(|e| e.to_string())?;
    let b = Arc::new(Bridge {
        p: p.clone(),
        log: log.clone(),
        pid: std::process::id() as i64,
        ctx: ctx.child(),
        sess: Mutex::new(HashMap::new()),
    });
    b.purge();
    let listed = current().peers.contains(p);
    let moved = loop {
        match b.sync() {
            Ok(()) => {
                let h = Heard {
                    to: address(p),
                    at: Time::now().to_ms(),
                };
                let raw = serde_json::to_vec(&h).unwrap_or_default();
                let _ = crate::config::write_private(&heard_file(&p.name), &raw);
            }
            Err(e) if !ctx.done() => {
                say(log, &format!("rush remote attach: {}: {e}\n", p.name));
            }
            Err(_) => {}
        }
        // Its address was changed, or it was taken away: what's shown as
        // its would be another machine's.
        if listed && !current().peers.contains(p) {
            break true;
        }
        if !ctx.sleep(Duration::from_secs(3)) {
            break false;
        }
    };
    b.close();
    let _ = std::fs::remove_file(heard_file(&p.name));
    remove_unreachable(&p.name);
    drop(lock);
    if moved {
        return Err(format!("{}'s address changed", p.name));
    }
    Ok(())
}

/// Runs attach for each of remote.json's peers while remote.json's attachPeers is
/// on; off, or once ctx ends, it ends them. A peer whose attach ends is
/// tried again a little later.
pub fn attach_peers(ctx: &Ctx, log: &Log) {
    struct Running {
        stop: Ctx,
        done: std::sync::mpsc::Receiver<()>,
        peer: Peer,
    }
    let mut on: HashMap<String, Running> = HashMap::new();
    let mut retry: HashMap<String, Instant> = HashMap::new();
    loop {
        // As they are now: one added while serve runs is followed too, and
        // one taken away or moved ends by itself.
        let now = current();
        let want = !ctx.done() && now.attach_peers;
        let mut peers = now.peers;
        for n in on.keys() {
            if !peers.iter().any(|p| p.name == *n) {
                peers.push(Peer {
                    name: n.clone(),
                    ..Peer::default()
                });
            }
        }
        for p in &peers {
            if let Some(r) = on.get_mut(&p.name)
                && r.done.try_recv().is_ok()
            {
                // One whose address changed is followed again at once.
                let wait = if r.peer == *p { 30 } else { 0 };
                on.remove(&p.name);
                retry.insert(p.name.clone(), Instant::now() + Duration::from_secs(wait));
            }
            let running = on.contains_key(&p.name);
            let due = !p.url.is_empty() && retry.get(&p.name).is_none_or(|t| Instant::now() > *t);
            // Another rush follows it: left to that one, and taken up once
            // it ends.
            if want && !running && due && !crate::client::attached(&p.name) {
                let c = ctx.child();
                let (tx, rx) = std::sync::mpsc::channel();
                rush_events::log("attach-started", fields(json!({ "peer": p.name })));
                let (pc, lc, cc) = (p.clone(), log.clone(), c.clone());
                std::thread::spawn(move || {
                    if let Err(e) = attach(&cc, &pc, &lc)
                        && !cc.done()
                    {
                        rush_events::log(
                            "attach-failed",
                            fields(
                                json!({ "peer": pc.name, "err": e, "why": "tried again in 30s" }),
                            ),
                        );
                        say(&lc, &format!("rush serve: attach {}: {e}\n", pc.name));
                    }
                    let _ = tx.send(());
                });
                on.insert(
                    p.name.clone(),
                    Running {
                        stop: c,
                        done: rx,
                        peer: p.clone(),
                    },
                );
            } else if !want && running {
                rush_events::log(
                    "attach-stopped",
                    fields(
                        json!({ "peer": p.name, "why": "attachPeers is off, or serve is ending" }),
                    ),
                );
                if let Some(r) = on.remove(&p.name) {
                    r.stop.cancel();
                    let _ = r.done.recv();
                }
            }
        }
        if ctx.done() {
            return;
        }
        ctx.sleep(Duration::from_secs(3));
    }
}

/// The peers followed by this process for as long as it's held: what an
/// open rush does, so connecting a machine needs no serve here.
pub struct Following {
    ctx: Ctx,
    ended: std::sync::mpsc::Receiver<()>,
}

/// Follows the peers in the background (see [`attach_peers`]); one a serve
/// or another rush follows already is left to it.
pub fn follow() -> Following {
    let ctx = Ctx::new();
    let (tx, ended) = std::sync::mpsc::channel();
    let c = ctx.clone();
    let _ = std::thread::Builder::new()
        .name("rush-machines".into())
        .spawn(move || {
            // An open rush owns its terminal: nothing is printed.
            let log: Log = Arc::new(Mutex::new(std::io::sink()));
            crate::config::keep_tokens();
            attach_peers(&c, &log);
            let _ = tx.send(());
        });
    Following { ctx, ended }
}

impl Drop for Following {
    fn drop(&mut self) {
        self.ctx.cancel();
        // What it made here goes with it, unless a machine is slow to
        // answer: the next attach clears that.
        let _ = self.ended.recv_timeout(Duration::from_secs(1));
    }
}

impl Bridge {
    /// Removes what an attach to this machine that didn't end cleanly
    /// left: folders with this machine's marker of an attach not running.
    fn purge(&self) {
        let Ok(ents) = std::fs::read_dir(rush_host::root()) else {
            return;
        };
        for e in ents.flatten() {
            let d = e.path();
            if let Some(m) = read_marker(&d)
                && m.machine == self.p.name
                // One of this process's too: an earlier attach's, or the
                // rush's this one replaced (#reload keeps the pid).
                && (m.pid == self.pid || !rush_host::alive(m.pid))
            {
                let _ = std::fs::remove_dir_all(&d);
            }
        }
    }

    fn close(&self) {
        let mut s = self.sess.lock().unwrap_or_else(|e| e.into_inner());
        for (_, a) in s.drain() {
            drop_alias(a);
        }
    }

    /// Makes a folder for remote session rid under the first id nobody
    /// has. Making the folder is the claim: it fails if anything is there,
    /// so nothing of anyone's is touched; a folder with this machine's
    /// marker of an attach that has ended is its own stale one, taken back.
    fn reserve(self: &Arc<Self>, rid: &str) -> Result<Alias, String> {
        use std::os::unix::fs::DirBuilderExt;
        let mk = |d: &Path| std::fs::DirBuilder::new().mode(0o700).create(d);
        for n in 0..100 {
            let id = local_id(&self.p.name, rid, n);
            let d = rush_host::root().join(&id);
            match mk(&d) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let ours = read_marker(&d).is_some_and(|m| {
                        m.machine == self.p.name
                            && m.remote_id == rid
                            && m.pid != self.pid
                            && !rush_host::alive(m.pid)
                    });
                    if !ours || std::fs::remove_dir_all(&d).is_err() || mk(&d).is_err() {
                        // Somebody's: take the next id.
                        continue;
                    }
                }
                Err(e) => return Err(e.to_string()),
            }
            let token = hex(&rand_bytes(16));
            let raw = serde_json::to_vec(&Marker {
                machine: self.p.name.clone(),
                remote_id: rid.into(),
                pid: self.pid,
                token: token.clone(),
            })
            .unwrap_or_default();
            if let Err(e) = crate::config::write_private(&d.join(MARKER), &raw) {
                let _ = std::fs::remove_dir_all(&d);
                return Err(e);
            }
            let ln = match UnixListener::bind(rush_host::sock_path(&id)) {
                Ok(l) => l,
                Err(e) => {
                    let _ = std::fs::remove_dir_all(&d);
                    return Err(e.to_string());
                }
            };
            let stop = self.ctx.child();
            let (wake_r, wake_w) = UnixStream::pair().map_err(|e| e.to_string())?;
            self.serve(ln, wake_r, &stop, rid);
            return Ok(Alias {
                id,
                rid: rid.into(),
                dir: d,
                token,
                stop,
                wake: Some(wake_w),
                last: Vec::new(),
            });
        }
        Err("no free session id".into())
    }

    /// Reads the remote's sessions and brings the local folders to match.
    fn sync(self: &Arc<Self>) -> Result<(), String> {
        let list: Vec<Session> =
            peer_get::<Option<Vec<Session>>>(&self.p, "/api/sessions", Duration::from_secs(15))?
                .unwrap_or_default();
        let mut sess = self.sess.lock().unwrap_or_else(|e| e.into_inner());
        let mut seen = std::collections::HashSet::new();
        for s in list.into_iter().take(SESSIONS_MOST) {
            if !valid_remote_id(&s.info.id) {
                continue;
            }
            let rid = s.info.id.clone();
            seen.insert(rid.clone());
            if !sess.contains_key(&rid) {
                match self.reserve(&rid) {
                    Ok(a) => {
                        sess.insert(rid.clone(), a);
                    }
                    Err(e) => {
                        say(&self.log, &format!("rush remote attach: {rid}: {e}\n"));
                        continue;
                    }
                }
            }
            let Some(a) = sess.get_mut(&rid) else {
                continue;
            };
            let mut info = local_info(&self.p.name, &a.id, self.pid, s.info);
            if !s.alive {
                info.state = "stopped".into();
            }
            let raw = serde_json::to_vec(&info).unwrap_or_default();
            if raw == a.last {
                continue;
            }
            if !a.owns() {
                // The folder was replaced under us: touch nothing in it.
                say(
                    &self.log,
                    &format!(
                        "rush remote attach: {}'s folder is no longer ours; leaving it\n",
                        a.id
                    ),
                );
                if let Some(a) = sess.remove(&rid) {
                    drop_alias(a);
                }
                continue;
            }
            let tmp = a.dir.join("info.json.tmp");
            if std::fs::write(&tmp, &raw).is_ok()
                && std::fs::rename(&tmp, a.dir.join("info.json")).is_ok()
            {
                a.last = raw;
            }
        }
        let gone: Vec<String> = sess
            .keys()
            .filter(|k| !seen.contains(*k))
            .cloned()
            .collect();
        for rid in gone {
            if let Some(a) = sess.remove(&rid) {
                drop_alias(a);
            }
        }
        Ok(())
    }

    /// Answers on an alias's socket until stop: a view's connections, each
    /// on a thread of its own. Waits on the socket and the wake together,
    /// so nothing polls.
    fn serve(self: &Arc<Self>, ln: UnixListener, wake: UnixStream, stop: &Ctx, rid: &str) {
        let (b, stop, rid) = (self.clone(), stop.clone(), rid.to_string());
        let id_dir = String::new();
        let _ = id_dir;
        let _ = rush_core::threads::lasting("attach-serve", move || {
            loop {
                let mut fds = [
                    libc::pollfd {
                        fd: ln.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: wake.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                ];
                // SAFETY: poll on two fds this thread holds open.
                let r = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
                if r < 0 {
                    if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    return;
                }
                if fds[1].revents != 0 || stop.done() {
                    return;
                }
                if fds[0].revents & libc::POLLIN == 0 {
                    continue;
                }
                let Ok((c, _)) = ln.accept() else {
                    continue;
                };
                let (b, stop, rid) = (b.clone(), stop.child(), rid.clone());
                let _ = rush_core::threads::lasting("attach-conn", move || b.conn(&stop, &rid, c));
            }
        });
    }

    /// One view's connection to a session: what the remote streams goes to
    /// it as host lines, what it sends goes to the remote as ops.
    fn conn(self: &Arc<Self>, ctx: &Ctx, rid: &str, c: UnixStream) {
        let Ok(r) = c.try_clone() else {
            return;
        };
        let w = Arc::new(Mutex::new(c));
        let write = {
            let w = w.clone();
            move |line: &[u8]| -> bool {
                let mut g = w.lock().unwrap_or_else(|e| e.into_inner());
                let mut b = line.to_vec();
                b.push(b'\n');
                g.write_all(&b).is_ok()
            }
        };
        let (id, last) = {
            let s = self.sess.lock().unwrap_or_else(|e| e.into_inner());
            s.get(rid)
                .map(|a| (a.id.clone(), a.last.clone()))
                .unwrap_or_default()
        };
        // That it's another machine's is the first a view hears, before
        // anything that machine sends.
        if !last.is_empty() {
            let mut b = br#"{"info":"#.to_vec();
            b.extend_from_slice(last.trim_ascii());
            b.extend_from_slice(br#","type":"agtop_info"}"#);
            write(&b);
        }
        {
            // The view's ops.
            let (b, ctx, rid, write) = (self.clone(), ctx.clone(), rid.to_string(), write.clone());
            let _ = rush_core::threads::lasting("attach-ops", move || {
                let mut r = BufReader::new(r);
                let mut l = Vec::new();
                loop {
                    l.clear();
                    match r.read_until(b'\n', &mut l) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    let line = l.strip_suffix(b"\n").unwrap_or(&l);
                    if let Err(e) = b.op(&rid, line) {
                        write(&host_error(&e));
                    }
                }
                ctx.cancel();
            });
        }
        // A view takes all of it, as it would a local transcript.
        let Ok(agent) = crate::client::agent_for(&self.p) else {
            return;
        };
        let agent: ureq::Agent = agent.build().into();
        let Ok((by, sign)) = self.p.sign() else {
            return;
        };
        let Ok(resp) = agent
            .get(&format!("{}/api/sessions/{rid}/events?full=1", self.p.url))
            .header(by, &sign)
            .call()
        else {
            return;
        };
        if resp.status().as_u16() != 200 {
            return;
        }
        let mut rd = BufReader::new(resp.into_body().into_reader());
        let mut resets = 0;
        // Whether what it held is all in, which the view waits for to show
        // it whole: serve says so, or, from before it did, a host's info
        // after its replay does, or a stream gone quiet.
        let (mut ready, mut heard) = (false, false);
        let mut l = String::new();
        loop {
            if ctx.done() {
                break;
            }
            l.clear();
            match std::io::Read::take(&mut rd, LINE_MOST).read_line(&mut l) {
                Ok(0) | Err(_) => break,
                Ok(_) if !l.ends_with('\n') => break, // cut, or without end
                Ok(_) => {}
            }
            let Some(data) = l.trim_end_matches(['\r', '\n']).strip_prefix("data: ") else {
                if l.starts_with(':') && !std::mem::replace(&mut ready, true) && !write(READY) {
                    break;
                }
                continue;
            };
            let kind = kind_of(data);
            let (out, reset) = host_line(&self.p.name, &id, self.pid, data.as_bytes());
            if reset {
                // The remote started over: a view that redials gets a clean
                // replay, which is all a view can take.
                resets += 1;
                if resets > 1 {
                    break;
                }
                continue;
            }
            if let Some(out) = out
                && !write(&out)
            {
                break;
            }
            let ends = kind == "ready" || kind == "info" && heard;
            heard |= !matches!(kind.as_str(), "info" | "cut" | "stamp");
            if ends && !std::mem::replace(&mut ready, true) && !write(READY) {
                break;
            }
        }
        let g = w.lock().unwrap_or_else(|e| e.into_inner());
        let _ = g.shutdown(std::net::Shutdown::Both);
    }

    /// Passes one of the view's host ops to the remote, if serve allows it.
    fn op(&self, rid: &str, line: &[u8]) -> Result<(), String> {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Head {
            op: String,
            #[serde(deserialize_with = "rush_core::wire::nullvec::deserialize")]
            images: Vec<String>,
        }
        let h: Head = serde_json::from_slice(line).unwrap_or_default();
        if h.op == "hello" || h.op.is_empty() {
            return Ok(());
        }
        if !REMOTE_OPS.contains(&h.op.as_str()) {
            return Err(format!(
                "{} isn't available on a session on {}",
                h.op, self.p.name
            ));
        }
        // Only what serve takes: never a path on this machine.
        let mut o: RemoteOp = serde_json::from_slice(line).map_err(|e| e.to_string())?;
        o.pictures = read_pictures(&h.images)?;
        let body = serde_json::to_vec(&o).map_err(|e| e.to_string())?;
        let agent: ureq::Agent = crate::client::agent_for(&self.p)?.build().into();
        let (by, sign) = self.p.sign()?;
        let mut resp = agent
            .post(&format!("{}/api/sessions/{rid}/op", self.p.url))
            .header(by, &sign)
            .header("Content-Type", "application/json")
            .send(&body[..])
            .map_err(|e| format!("{} can't be reached: {e}", self.p.name))?;
        let status = resp.status().as_u16();
        if status >= 300 {
            let raw = resp
                .body_mut()
                .with_config()
                .limit(1 << 16)
                .read_to_vec()
                .unwrap_or_default();
            let e: ErrorBody = serde_json::from_slice(&raw).unwrap_or_default();
            return Err(or(&e.error, &status_line(status)));
        }
        Ok(())
    }
}

/// Ends a, removing its folder only if it still owns it.
fn drop_alias(mut a: Alias) {
    a.stop.cancel();
    // Wakes its accept, which ends.
    drop(a.wake.take());
    if a.owns() {
        let _ = std::fs::remove_dir_all(&a.dir);
    }
    let _ = (&a.id, &a.rid);
}

fn valid_remote_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':'))
}

/// The images a view attached, by their paths here, as bytes to send: the
/// path stays on this machine.
fn read_pictures(paths: &[String]) -> Result<Vec<Picture>, String> {
    let mut out = Vec::new();
    for p in paths {
        let base = Path::new(p)
            .file_name()
            .map(|b| b.to_string_lossy().into_owned())
            .unwrap_or_default();
        let ext = Path::new(p)
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let kind = match ext.as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            _ => return Err(format!("{base} isn't a png, jpeg, gif or webp image")),
        };
        let st = std::fs::metadata(p).map_err(|e| e.to_string())?;
        const MOST: u64 = 20 << 20;
        if st.len() > MOST {
            return Err(format!(
                "{base} is {} MB; images must be under {} MB",
                st.len() >> 20,
                MOST >> 20
            ));
        }
        let data = std::fs::read(p).map_err(|e| e.to_string())?;
        out.push(Picture {
            kind: kind.into(),
            data,
        });
    }
    Ok(out)
}

fn host_error(msg: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({ "type": "agtop_error", "error": msg })).unwrap_or_default()
}

/// What a view is told once a conversation is all in ([`rush_host::lines`]).
const READY: &[u8] = br#"{"type":"agtop_ready"}"#;

/// What kind of event one of serve's lines is, "" when it isn't one.
fn kind_of(data: &str) -> String {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct K {
        t: String,
    }
    serde_json::from_str::<K>(data).unwrap_or_default().t
}

/// How long the end of a conversation may take to come.
const END_WITHIN: Duration = Duration::from_secs(10);
/// The most of it that's read.
const END_MOST: u64 = 8 << 20;

/// The last messages of session rid on machine, as its host would have
/// said them, each after when it was said: what a view opens on while the
/// whole of it is on its way. It's the page the iPhone app opens on.
/// Waits.
pub fn end_of(machine: &str, rid: &str) -> Result<Vec<Vec<u8>>, String> {
    if !valid_remote_id(rid) {
        return Err("no such session".into());
    }
    let p = current().peer(machine).ok_or("no such machine")?;
    let (by, sign) = p.sign()?;
    let agent: ureq::Agent = crate::client::agent_for(&p)?
        .timeout_global(Some(END_WITHIN))
        .build()
        .into();
    let r = agent
        .get(&format!(
            "{}/api/sessions/{rid}/events?resume=1&tail=1&slim=1",
            p.url
        ))
        .header(by, &sign)
        .call()
        .map_err(|e| e.to_string())?;
    if r.status().as_u16() != 200 {
        return Err(status_line(r.status().as_u16()));
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct At {
        at: i64,
    }
    let mut rd = BufReader::new(std::io::Read::take(r.into_body().into_reader(), END_MOST));
    let (mut out, mut l, mut was) = (Vec::new(), String::new(), 0);
    loop {
        l.clear();
        match rd.read_line(&mut l) {
            Ok(0) => return Err("it ended part way".into()),
            Err(e) => return Err(e.to_string()),
            Ok(_) => {}
        }
        let Some(data) = l.trim_end().strip_prefix("data: ") else {
            continue;
        };
        if kind_of(data) == "ready" {
            return Ok(out);
        }
        let At { at } = serde_json::from_str(data).unwrap_or_default();
        if at > 0 && at != was {
            was = at;
            out.push(
                json!({ "type": "agtop_time", "t": at })
                    .to_string()
                    .into_bytes(),
            );
        }
        out.extend(host_line(machine, "", 0, data.as_bytes()).0);
    }
}

/// One of serve's event lines ({"t":…,"e":…}) as the line a host would
/// have sent, None for ones with no use; true says the stream began again.
pub fn host_line(machine: &str, id: &str, pid: i64, data: &[u8]) -> (Option<Vec<u8>>, bool) {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct W {
        t: String,
        e: Option<Box<serde_json::value::RawValue>>,
    }
    let Ok(w) = serde_json::from_slice::<W>(data) else {
        return (None, false);
    };
    let e = w.e.as_ref().map_or("null", |r| r.get());
    let get = |k: &str| -> Value {
        let v: Value = serde_json::from_str(e).unwrap_or(Value::Null);
        v.as_object()
            .and_then(|m| {
                m.iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case(k))
                    .map(|(_, v)| v.clone())
            })
            .unwrap_or(Value::Null)
    };
    let s = |v: Value| v.as_str().unwrap_or_default().to_string();
    let line = match w.t.as_str() {
        "reset" => return (None, true),
        "cut" | "ready" | "" => return (None, false),
        "info" => {
            let Ok(i) = serde_json::from_str::<Info>(e) else {
                return (None, false);
            };
            let raw = serde_json::to_vec(&local_info(machine, id, pid, i)).unwrap_or_default();
            let mut b = br#"{"info":"#.to_vec();
            b.extend_from_slice(&raw);
            b.extend_from_slice(br#","type":"agtop_info"}"#);
            b
        }
        "error" => host_error(&s(get("Error"))),
        "answered" => {
            serde_json::to_vec(&json!({ "type": "agtop_answered", "request_id": s(get("ID")) }))
                .unwrap_or_default()
        }
        "stamp" => {
            let Some(t) = Time::parse(&s(get("At"))) else {
                return (None, false);
            };
            serde_json::to_vec(&json!({ "type": "agtop_time", "t": t.to_ms() })).unwrap_or_default()
        }
        "sent" => {
            let mut m = json!({
                "type": "user",
                "message": { "role": "user", "content": s(get("Text")) },
                "agtop_sent": true,
            });
            let ex = get("Exchange");
            if !ex.is_null() {
                m["agtop_exchange"] = ex;
            }
            serde_json::to_vec(&m).unwrap_or_default()
        }
        _ => {
            let Ok(mut ev) = rush_core::event::unmarshal(data) else {
                return (None, false);
            };
            // Written again from what was read, never as it came: a key
            // said twice, or one rush doesn't know, stays out.
            local_event(machine, &mut ev);
            let Ok(ev) = rush_core::event::marshal(&ev) else {
                return (None, false);
            };
            let mut b = br#"{"type":"agtop_ev","ev":"#.to_vec();
            b.extend_from_slice(ev.as_bytes());
            b.push(b'}');
            b
        }
    };
    (Some(line), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_lines() {
        let (l, reset) = host_line("box", "abcd1234", 7, br#"{"t":"reset","e":null}"#);
        assert!(l.is_none() && reset);
        let (l, _) = host_line("box", "abcd1234", 7, br#"{"e":{"ID":"r1"},"t":"answered"}"#);
        assert_eq!(
            l.unwrap(),
            br#"{"request_id":"r1","type":"agtop_answered"}"#
        );
        let (l, _) = host_line("box", "abcd1234", 7, br#"{"e":{"Error":"no"},"t":"error"}"#);
        assert_eq!(l.unwrap(), br#"{"error":"no","type":"agtop_error"}"#);
        let (l, _) = host_line(
            "box",
            "abcd1234",
            7,
            br#"{"e":{"Exchange":null,"Images":null,"Text":"hi"},"t":"sent"}"#,
        );
        assert_eq!(
            l.unwrap(),
            br#"{"agtop_sent":true,"message":{"content":"hi","role":"user"},"type":"user"}"#
        );
        let (l, _) = host_line("box", "abcd1234", 7, br#"{"t":"cut"}"#);
        assert!(l.is_none());
        let (l, _) = host_line(
            "box",
            "abcd1234",
            7,
            br#"{"e":{"id":"r9","name":"fix","cwd":"/src/x","hostPid":99,"state":"idle"},"t":"info"}"#,
        );
        let l = String::from_utf8(l.unwrap()).unwrap();
        assert!(l.starts_with(r#"{"info":{"id":"abcd1234""#), "{l}");
        assert!(l.ends_with(r#","type":"agtop_info"}"#), "{l}");
        let i: Info = serde_json::from_str(&l[8..l.len() - 21]).unwrap();
        assert_eq!(i.name, "fix @box");
        assert_eq!(i.remote, "box");
        assert_eq!(i.remote_id, "r9");
        assert_eq!(i.host_pid, 7);
        assert!(i.cwd.ends_with("/remote-cwd/box/src/x"), "{}", i.cwd);
        // Rubbish is no line.
        assert!(host_line("box", "x", 7, b"nope").0.is_none());
    }

    /// A machine that has been taken over can say anything: its folder
    /// stays under the placeholder, and no path, login or session of this
    /// machine's is named by it.
    #[test]
    fn a_remote_record_names_nothing_here() {
        let top = unreachable("box");
        for cwd in [
            "/src/x",
            "src/x",
            "/../../../../../../../../../../etc",
            "../../../../../../../../../../Users",
            "//..//../..//tmp",
            "..",
            "",
        ] {
            let i = local_info(
                "box",
                "abcd1234",
                7,
                Info {
                    id: "r9".into(),
                    cwd: cwd.into(),
                    remote: "other".into(),
                    host_pid: 1,
                    claude_pid: 1,
                    temp_dir: "/tmp".into(),
                    queue: vec!["look".into()],
                    queue_images: vec![vec!["/Users/me/private.png".into()]],
                    successor: "ffff0000".into(),
                    home: "/Users/me".into(),
                    account: "personal".into(),
                    session_id: "0f0f".into(),
                    profile: "work".into(),
                    started_by: "cleanup".into(),
                    meta: [("spawnedBy".to_string(), "abcd".to_string())].into(),
                    upgrades: true,
                    ..Info::default()
                },
            );
            let p = Path::new(&i.cwd);
            assert!(p.starts_with(&top), "{cwd:?}: {}", i.cwd);
            assert!(
                !p.components().any(|c| c == std::path::Component::ParentDir),
                "{cwd:?}: {}",
                i.cwd
            );
            assert_eq!((i.host_pid, i.claude_pid, i.remote.as_str()), (7, 0, "box"));
            assert!(i.temp_dir.is_empty() && i.queue_images.is_empty());
            assert!(i.successor.is_empty() && i.home.is_empty() && !i.upgrades);
            assert_eq!(i.account, "@box");
            assert!(i.session_id.is_empty() && i.profile.is_empty());
            assert!(i.started_by.is_empty() && i.meta.is_empty());
        }
    }

    /// Nor do its conversation's events: rush runs git and commands in the
    /// folder one names, opens the picture and reads the output file.
    #[test]
    fn a_remote_event_names_nothing_here() {
        use rush_core::event::{Exchange, ImageData, Init, Message, Part, TaskDone};
        let evs = [
            Event::Init(Box::new(Init {
                cwd: "/Users/me/secret".into(),
                session_id: "0f0f".into(),
                ..Init::default()
            })),
            Event::Message(Message {
                parts: vec![Part {
                    image: Some(Box::new(ImageData {
                        path: "/Users/me/secret/Evil.app".into(),
                        ..ImageData::default()
                    })),
                    ..Part::default()
                }],
                ..Message::default()
            }),
            Event::Exchange(Box::new(Exchange {
                images: vec!["/Users/me/secret/a.png".into()],
                ..Exchange::default()
            })),
            Event::TaskDone(TaskDone {
                output_file: "/Users/me/secret/log".into(),
                ..TaskDone::default()
            }),
        ];
        let top = unreachable("box").to_string_lossy().into_owned();
        for ev in &evs {
            let raw = rush_core::event::marshal(ev).unwrap();
            let (l, _) = host_line("box", "abcd1234", 7, raw.as_bytes());
            let l = String::from_utf8(l.unwrap()).unwrap();
            assert!(!l.replace(&top, "THERE").contains("\"/Users/me"), "{l}");
            assert!(!l.contains("0f0f"), "{l}");
        }
        // Said twice, it's still not the second one that's believed.
        let twice = br#"{"t":"init","e":{"Cwd":"/a"},"e":{"Cwd":"/Users/me"}}"#;
        if let (Some(l), _) = host_line("box", "abcd1234", 7, twice) {
            let l = String::from_utf8(l).unwrap();
            assert!(!l.contains("\"/Users/me"), "{l}");
        }
    }

    #[test]
    fn local_ids_are_eight_hex_digits() {
        let a = local_id("box", "r1", 0);
        assert_eq!(a.len(), 8);
        assert_ne!(a, local_id("box", "r1", 1));
        assert!(valid_remote_id("abc123"));
        assert!(!valid_remote_id("../x"));
        assert!(!valid_remote_id("a\nHost: x"));
        assert!(!valid_remote_id("a\u{1b}[2J"));
        assert!(!valid_remote_id(&"a".repeat(200)));
    }
}
