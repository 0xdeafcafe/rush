//! The host moving onto a newer rush in place, its agent running on: the
//! upgrade op, the exec, and the new build taking up where the old left
//! off (see crate::upgrade for the whole of it). Rust-only.

use std::os::fd::{FromRawFd, RawFd};
use std::time::UNIX_EPOCH;

use rush_core::adapter::{Profile, StartOptions, Upgrade};

use super::*;
use crate::upgrade::{Kept, Mid, dec, enc, state_path};

/// Stands in for the exec (exe, args) that moves the host: what it
/// returns is why it didn't happen.
pub type Exec = Arc<dyn Fn(&Path, &[String]) -> std::io::Error + Send + Sync>;

/// How long a move waits to try again when its agent was busy a moment
/// (adapter::Busy), and after UPGRADE_TRIES of those, as when one of
/// rush's own tools works for minutes. It never gives up on a busy agent.
/// Rust-only: one busy moment once left a host on its old rush for good.
pub const UPGRADE_AGAIN: Duration = Duration::from_secs(2);
pub const UPGRADE_TRIES: u32 = 30;
const UPGRADE_LATER: Duration = Duration::from_secs(30);

impl Host {
    /// Asked to move onto the rush at exe, or the one in its own folder
    /// for "": at once, a turn under way or not, unless it waits on you.
    /// Asked again, it tries again.
    pub(super) fn want_upgrade(&self, st: &mut State, exe: &str) {
        st.upgrade_due = true;
        st.upgrade_to = exe.into();
        st.upgrade_tries = 0;
        st.upgrade_after = None;
        st.info.upgrade = "due".into();
        self.event(st, "upgrade-asked", json!({"state": st.info.state}));
        self.publish(st); // which moves it
    }

    /// A turn has ended: with a newer rush installed and no view open to
    /// ask (one that leads does, client::Lister::sweep), it asks itself to
    /// move onto it. A move that failed is tried again at a turn's end
    /// RETRY_FAILED later. Nothing is watched and no timer runs.
    pub(super) fn follow_install(&self, st: &mut State) {
        if st.upgrade_due
            || !st.info.upgrades
            || st.cfg.owner > 0
            || !st.info.stale((self.hooks.installed)())
            || st
                .upgrade_own
                .is_some_and(|t| t.elapsed() < crate::client::RETRY_FAILED)
            || rush_state::instances::led()
            || rush_core::dryrun::would(
                "upgrade-host",
                &st.cfg.id,
                "a newer rush is installed than the one it runs",
            )
        {
            return;
        }
        st.upgrade_own = Some(Instant::now());
        self.want_upgrade(st, "");
    }

    /// Whether a move would lose nothing now. A turn under way, a queue
    /// and what runs in the background all go with it (Mid); what's asked
    /// of you, a retry or a limit waiting, an answer of rush's being
    /// written, or a start, stop or handover under way don't, so it waits
    /// for those.
    fn may_move(&self, st: &State) -> bool {
        let i = &st.info;
        matches!(i.state.as_str(), "idle" | "working")
            && !i.sleeping
            && i.needs.is_empty()
            && i.limit.is_none()
            && i.retry.is_none()
            && st.pending.is_empty()
            && st.asking == 0
            && st.limited.is_none()
            && !st.keeping
            && st.w.reporting == 0
            && st.w.unheard.is_none()
            && st.em.due.is_none()
            && !st.em.handing
            && !st.sk.busy
            && !st.quiet_wait
            && !st.stopping
            && !st.quit
    }

    /// Moves the host, on a thread of its own, once a move is due and
    /// nothing would be lost: what publish asks after each change. An
    /// agent that was busy is tried again on the clock, or as its turn
    /// ends.
    pub(super) fn upgrade_when_due(&self, st: &mut State) {
        if !st.upgrade_due || st.upgrading || !self.may_move(st) {
            return;
        }
        if st.info.state != "idle" && st.upgrade_after.is_some_and(|t| Instant::now() < t) {
            return;
        }
        st.upgrading = true;
        let h = self.clone();
        self.go("upgrade", move |_| h.upgrade());
    }

    /// Asks the installed rush whether it can take the agent up, then
    /// passes everything to it and execs it. Returns only when it didn't.
    fn upgrade(&self) {
        let (id, to, conn) = {
            let st = self.lock();
            (
                st.cfg.id.clone(),
                PathBuf::from(&st.upgrade_to),
                st.conn.clone(),
            )
        };
        // Asked first, as it costs nothing: the installed rush is run only
        // to move an agent that can be passed.
        if let Some(u) = conn.as_ref().and_then(|c| c.upgrader())
            && let Err(b) = u.ready()
        {
            let mut st = self.lock();
            st.upgrading = false;
            return self.upgrade_again(&mut st, &b.0);
        }
        let exe = if to.as_os_str().is_empty() {
            crate::reload::installed_exe()
        } else {
            rush_sys::selfexe::wait(&to, rush_sys::selfexe::SETTLE).map(|()| to)
        }
        .map_err(|e| e.to_string());
        let checked = match (&exe, &self.hooks.exec) {
            (Err(e), _) => Err(e.clone()),
            (Ok(_), Some(_)) => Ok(()),
            (Ok(exe), None) => crate::upgrade::can_adopt(exe, &id),
        };
        let mut st = self.lock();
        st.upgrading = false;
        if let Err(e) = checked {
            return self.upgrade_failed(&mut st, &e);
        }
        let exe = exe.unwrap_or_default();
        if !st.upgrade_due || !self.may_move(&st) {
            return; // it asked something meanwhile: the next publish tries again
        }
        let conn = st.conn.clone();
        let agent = match &conn {
            None => None,
            Some(c) => {
                let Some(u) = c.upgrader() else {
                    let e = "its agent can't be handed on while it runs".to_string();
                    return self.upgrade_failed(&mut st, &e);
                };
                match u.pass() {
                    Ok(a) => Some(a),
                    Err(e) if e.downcast_ref::<rush_core::adapter::Busy>().is_some() => {
                        return self.upgrade_again(&mut st, &e.to_string());
                    }
                    Err(e) => return self.upgrade_failed(&mut st, &e.to_string()),
                }
            }
        };
        let keep = |st: &mut State| {
            if let Some(c) = &conn
                && let Some(u) = c.upgrader()
            {
                u.keep();
            }
            st.upgrade_due = false;
        };
        let k = Kept {
            from: st.info.exe,
            listen: st.listen_fd,
            agent: agent.clone(),
            info: st.info.clone(),
            began: st.began,
            turn: st.turn,
            untold: st.untold.clone(),
            start_cwd: st.start_cwd.clone(),
            ring: st.ring.iter().map(|l| enc(l)).collect(),
            commands: st.commands.as_deref().map(enc).unwrap_or_default(),
            context: st.context.as_deref().map(enc).unwrap_or_default(),
            mid: mid_of(&st),
        };
        let path = state_path(&id);
        if let Err(e) = k.write(&path) {
            keep(&mut st);
            return self.upgrade_failed(&mut st, &format!("writing its state: {e}"));
        }
        let mut fds: Vec<RawFd> = vec![st.listen_fd];
        if let Some(a) = &agent {
            fds.extend(a.fds.values().copied());
        }
        let mut kept_open = Ok(());
        for &fd in &fds {
            if let Err(e) = rush_sys::reexec::keep_open(fd) {
                kept_open = Err(format!("keeping file {fd} open: {e}"));
                break;
            }
        }
        let args: Vec<String> = vec![
            exe.to_string_lossy().into_owned(),
            "host".into(),
            "adopt".into(),
            id.clone(),
            path.to_string_lossy().into_owned(),
        ];
        let why = match kept_open {
            Err(e) => e,
            Ok(()) => {
                self.flush_info(&mut st);
                self.event(
                    &st,
                    "host-upgrading",
                    json!({"exe": args[0], "from": st.info.exe, "agentPid": agent.as_ref().map_or(0, |a| a.pid)}),
                );
                crate::events::flush();
                // With the lock held: nothing changes while it goes.
                let e = match &self.hooks.exec {
                    Some(f) => f(&exe, &args),
                    None => rush_sys::reexec::exec(&exe, &args),
                };
                format!("exec {}: {}", args[0], crate::reload::os_err(&e))
            }
        };
        // Still here: it didn't happen. All as it was.
        for &fd in &fds {
            let _ = rush_sys::reexec::close_on_exec(fd);
        }
        let _ = std::fs::remove_file(&path);
        keep(&mut st);
        self.upgrade_failed(&mut st, &why);
    }

    /// Its agent can't be passed this moment, why: the move stays due, and
    /// is tried again shortly, then less often.
    fn upgrade_again(&self, st: &mut State, why: &str) {
        st.upgrade_tries += 1;
        let wait = if st.upgrade_tries <= UPGRADE_TRIES {
            self.event(
                st,
                "upgrade-busy",
                json!({"why": why, "try": st.upgrade_tries}),
            );
            UPGRADE_AGAIN
        } else {
            UPGRADE_LATER
        };
        st.upgrade_after = Some(Instant::now() + wait);
        let h = self.clone();
        self.timers.after(wait, move || {
            let mut st = h.lock();
            st.upgrade_after = None;
            h.upgrade_when_due(&mut st);
        });
    }

    /// The move couldn't be done: the host stays on the rush it runs, its
    /// agent as it was, and says why.
    fn upgrade_failed(&self, st: &mut State, why: &str) {
        st.upgrade_due = false;
        st.upgrade_tries = 0;
        st.info.upgrade = format!("failed: {why}");
        self.event(st, "upgrade-failed", json!({"err": why}));
        self.publish(st);
    }

    /// Takes up the agent the build before passed on, as start would have
    /// started it: the same tools, tap and sink.
    fn adopt_agent(&self, st: &mut State, u: Upgrade) -> Result<(), String> {
        let Some(a) = self.reg.get(&st.cfg.kind) else {
            return Err("rush doesn't know its agent".into());
        };
        let Some(ad) = a.adopter() else {
            return Err(format!("rush can't take {} up as it runs", a.name()));
        };
        let c = st.cfg.clone();
        let mut o = StartOptions {
            profile: Profile {
                kind: a.kind(),
                name: c.account.name.clone(),
                dir: c.account.dir.clone(),
            },
            dir: if st.start_cwd.is_empty() {
                c.cwd.clone()
            } else {
                st.start_cwd.clone()
            },
            session_id: c.session_id.clone(),
            env: c.env.clone(),
            resume: true,
            model: c.model.clone(),
            effort: c.effort.clone(),
            mode: c.permission_mode.clone(),
            lightly: true,
            tools: vec![crate::agtools::tool_server(self.reg.clone(), &c.id)],
            // The other models it registered as its own subagent types are
            // still answered here (native.rs).
            others: if crate::native::native(&self.reg, a.kind().as_str()) {
                crate::native::others_of(&crate::native::offers(&self.reg, a.kind().as_str()))
            } else {
                Vec::new()
            },
            delegate: Some(crate::native::delegate(self.reg.clone(), &c.id)),
            ..StartOptions::default()
        };
        let pid = u.pid;
        let (key, sink) = self.agent_sink(st, &mut o);
        let conn: Arc<dyn Conn> = Arc::from(ad.adopt(o, u, sink).map_err(|e| e.to_string())?);
        st.conn = Some(conn.clone());
        st.conn_key = key;
        st.options.clear();
        let keep = rush_state::Store::load().config.cache_keep;
        self.set_sub_keep(st, &keep, a.kind().as_str());
        if let Some(m) = conn.homed() {
            st.info.login = m.login();
            st.info.own_pay = m.own_pay();
        }
        st.info.claude_pid = conn.pid().unwrap_or(pid) as i64;
        Ok(())
    }
}

fn ms_of(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// What st remembers of its turn under way, and of what runs beside it.
fn mid_of(st: &State) -> Mid {
    Mid {
        turn_ev: st.turn_ev.clone(),
        turn_began: st.turn_began,
        woke: st.woke,
        waiting: st.waiting.is_some(),
        in_turn: st.turn_from.is_some(),
        last_said: st.last_said.clone(),
        last_step: st.last_step.clone(),
        healed: st.healed,
        after_ask: st.after_ask,
        go_now: st.go_now,
        pics: st.pics.clone(),
        task_start: st.task_start.clone(),
        not_asked: st.not_asked.clone(),
        open: st.w.open.clone(),
        waits_on: st
            .w
            .waits_on
            .iter()
            .map(|(id, w)| (id.clone(), (w.cmd.clone(), ms_of(w.at))))
            .collect(),
        nudged: st.w.nudged.clone(),
        owed: st.w.owed.clone(),
        check_in_held: st.w.check_in_held.clone(),
        edited: st.w.edited.clone(),
    }
}

/// Puts m back in st.
fn take_mid(st: &mut State, m: Mid) {
    let now = Instant::now();
    st.turn_ev = m.turn_ev;
    st.turn_began = m.turn_began;
    st.woke = m.woke;
    st.waiting = m.waiting.then_some(now);
    st.turn_from = m.in_turn.then_some(now);
    st.last_said = m.last_said;
    st.last_step = m.last_step;
    st.healed = m.healed;
    st.after_ask = m.after_ask;
    st.go_now = m.go_now;
    st.pics = m.pics;
    st.task_start = m.task_start;
    st.not_asked = m.not_asked;
    st.w.open = m.open;
    st.w.waits_on = m
        .waits_on
        .into_iter()
        .map(|(id, (cmd, at))| {
            let at = UNIX_EPOCH + Duration::from_millis(at.max(0) as u64);
            (id, crate::stuck::Waited { cmd, at })
        })
        .collect();
    st.w.nudged = m.nudged;
    st.w.owed = m.owed;
    st.w.check_in_held = m.check_in_held;
    st.w.edited = m.edited;
}

/// `rush host adopt <id> <state>`: what a host execs into to move onto
/// this rush. It takes up where the build before left off.
pub fn adopt(id: &str, state: &Path) -> Result<(), String> {
    rush_events::set_process("host");
    let r = adopt_with(adapter::global().clone(), Hooks::real(), id, state);
    crate::events::flush();
    r
}

/// adopt, with the agents reg knows and hooks: tests take a host up in
/// their own process.
pub fn adopt_with(reg: Registry, hooks: Hooks, id: &str, state: &Path) -> Result<(), String> {
    let k = Kept::take(state)?;
    // The listener is this process's from here, whatever else fails: it
    // closes on the next exec as every other file does.
    let _ = rush_sys::reexec::close_on_exec(k.listen);
    // SAFETY: the listener the build before kept open across the exec,
    // owned by nothing else here.
    let ln = unsafe { UnixListener::from_raw_fd(k.listen) };
    let p = dir(id).join("config.json");
    let b = std::fs::read(&p)
        .map_err(|e| format!("open {}: {}", p.display(), crate::reload::os_err(&e)))?;
    let cfg = Config::parse(&b).map_err(|e| e.to_string())?;
    rush_events::set_cause("");
    let (h, rx) = build(reg, hooks, cfg);
    let sh = h.0.clone();
    sh.threads_later();
    {
        let mut st = sh.lock();
        let mut info = k.info.clone();
        info.host_pid = std::process::id() as i64;
        info.exe = st.info.exe;
        info.upgrades = st.info.upgrades;
        info.upgrades_to = st.info.upgrades_to;
        info.proto = st.info.proto;
        info.upgrade.clear();
        info.claude_pid = 0;
        st.info = info;
        // Its task list and the files it changed count on (work.rs,
        // Rust-only).
        (st.task_watch, st.work_files) = crate::work::load(id);
        st.began = k.began;
        st.turn = k.turn;
        st.untold = k.untold.clone();
        st.start_cwd = k.start_cwd.clone();
        st.ring = k.ring.iter().map(|l| dec(l).into()).collect();
        st.ring_n = st.ring.iter().map(|l| line_len(l)).sum();
        st.commands = (!k.commands.is_empty()).then(|| dec(&k.commands).into());
        st.context = (!k.context.is_empty()).then(|| dec(&k.context).into());
        st.listen_fd = k.listen;
        take_mid(&mut st, k.mid.clone());
        let away = st.info.away.clone();
        h.set_away(&mut st, away);
        let pid = k.agent.as_ref().map_or(0, |a| a.pid);
        let f = json!({"from": k.from, "exe": st.info.exe, "agentPid": pid});
        log_event(id, "host-upgraded", f);
        if let Some(a) = k.agent.clone()
            && let Err(e) = h.adopt_agent(&mut st, a)
        {
            // Its files closed with the failure: an agent of Claude Code's
            // kind finishes what it writes and ends; the next message
            // starts it again on its conversation.
            h.event(&st, "adopt-failed", json!({"err": e, "agentPid": pid}));
            if st.info.state == "working" {
                // Its turn went with it: said, not left as working.
                st.info.state = "idle".into();
                st.info.error =
                    format!("this turn was cut off moving onto the new rush: {e} · say continue");
            }
            st.info.background.clear();
            st.info.tasks = 0;
            take_mid(&mut st, Mid::default());
        }
        if st.info.state == "idle" {
            h.arm_idle(&mut st);
        } else {
            h.arm_turn(&mut st);
        }
        h.arm_long_tasks(&mut st);
        h.publish(&mut st);
    }
    {
        let h2 = h.clone();
        sh.go("agents", move |_| h2.take_agents(rx));
    }
    serve_on(&h, ln, sock_path(id))
}

#[cfg(test)]
mod tests {
    use std::os::fd::IntoRawFd;
    use std::sync::mpsc;
    use std::time::Duration;

    use rush_core::adapter::Kind;

    use super::*;
    use crate::client::Client;
    use crate::lines::Line;
    use crate::server::tests::{in_state, next, registry};
    use crate::testing::Home;

    fn cfg(home: &Home, id: &str) -> Config {
        let hp = home.path().to_string_lossy().into_owned();
        Config {
            id: id.into(),
            session_id: "fake-0000".into(),
            kind: "fake".into(),
            cwd: hp.clone(),
            account: Profile {
                kind: Kind::from("fake"),
                name: "fake".into(),
                dir: hp,
            },
            prompt: "hi".into(),
            ..Config::default()
        }
    }

    fn dial(id: &str) -> Client {
        let w = rush_sys::fswait::Watcher::new();
        w.watch(&[dir(id)]);
        loop {
            if let Ok(c) = Client::dial(id) {
                return c;
            }
            assert!(
                w.wait(None, Some(Duration::from_secs(10))),
                "the host never listened"
            );
        }
    }

    // Asked while it waits on you, the host waits for your answer; then,
    // still in the turn or just past it, it passes its agent, its info and the replay on, keeps its socket open, and
    // execs the installed rush. An exec that fails leaves it as it was,
    // its agent kept, saying why.
    #[test]
    fn a_move_waits_for_your_answer_then_passes_everything() {
        let home = Home::new();
        let id = "up1";
        std::fs::create_dir_all(dir(id)).unwrap();
        std::fs::write(dir(id).join("config.json"), cfg(&home, id).to_json_indent()).unwrap();
        let (tx, execs) = mpsc::channel::<(Vec<String>, Kept)>();
        let tx = Mutex::new(tx);
        let mut hooks = Hooks::quiet();
        hooks.exec = Some(Arc::new(move |_exe: &Path, args: &[String]| {
            let b = std::fs::read(&args[4]).unwrap();
            let k: Kept = serde_json::from_slice(&b).unwrap();
            // What it keeps open is open, and kept so.
            // SAFETY: reads the flags of the host's listener.
            let fl = unsafe { libc::fcntl(k.listen, libc::F_GETFD) };
            assert!(
                fl >= 0 && fl & libc::FD_CLOEXEC == 0,
                "the socket closes on exec"
            );
            tx.lock().unwrap().send((args.to_vec(), k)).unwrap();
            std::io::Error::from(std::io::ErrorKind::NotFound)
        }));
        let hp = home.path();
        let server = std::thread::spawn(move || {
            Home::enter(&hp);
            run_with(registry(), hooks, id)
        });
        let c = dial(id);
        let Line::Event(Event::Approval(ap)) =
            next(&c, |l| matches!(l, Line::Event(Event::Approval(_))))
        else {
            unreachable!()
        };
        let Line::Info(i) = next(&c, in_state("blocked")) else {
            unreachable!()
        };
        assert!(i.upgrades, "a fake host moves in place");
        c.send_op(Op::named("upgrade")).unwrap();
        let Line::Info(i) = next(&c, |l| matches!(l, Line::Info(i) if i.upgrade == "due")) else {
            unreachable!()
        };
        assert_eq!(i.state, "blocked");
        assert!(execs.try_recv().is_err(), "moved while it asked");
        c.allow(&ap.id, None, false).unwrap();
        let (args, k) = execs
            .recv_timeout(Duration::from_secs(10))
            .expect("never moved once it was answered");
        assert_eq!(&args[1..4], ["host", "adopt", id]);
        assert_eq!(args[4], state_path(id).to_string_lossy());
        // Whichever came first, the move or the turn's end.
        assert!(
            matches!(k.info.state.as_str(), "working" | "idle"),
            "{}",
            k.info.state
        );
        assert_eq!(k.info.session_id, "fake-session");
        assert!(k.began || k.info.turn > 0);
        let a = k.agent.expect("its agent passed on");
        assert_eq!(a.unread, b"half a line");
        let ring: Vec<String> = k
            .ring
            .iter()
            .map(|l| {
                let mut b = Vec::new();
                crate::pack::unpack(&dec(l), &mut b).unwrap();
                String::from_utf8(b).unwrap()
            })
            .collect();
        assert!(ring.iter().any(|l| l.contains(&ap.id)), "{ring:?}");
        // Failed, it stays and says so; the state file is gone.
        let Line::Info(i) = next(
            &c,
            |l| matches!(l, Line::Info(i) if i.upgrade.starts_with("failed")),
        ) else {
            unreachable!()
        };
        assert!(i.upgrade.contains("exec"), "{}", i.upgrade);
        assert!(!state_path(id).exists());
        // SAFETY: as above.
        let fl = unsafe { libc::fcntl(k.listen, libc::F_GETFD) };
        assert!(fl & libc::FD_CLOEXEC != 0, "left open for the next exec");
        // Its agent carries on.
        c.send("again").unwrap();
        next(&c, |l| matches!(l, Line::Event(Event::Approval(_))));
        c.stop().unwrap();
        server.join().unwrap().unwrap();
    }

    // In the middle of a turn, with messages queued and work in the
    // background, it moves at once: nothing is waited for, and all of it is
    // passed on (Rust-only).
    #[test]
    fn it_moves_in_the_middle_of_a_turn() {
        let home = Home::new();
        let id = "up4";
        std::fs::create_dir_all(dir(id)).unwrap();
        let (tx, execs) = mpsc::channel::<Kept>();
        let tx = Mutex::new(tx);
        let mut hooks = Hooks::quiet();
        hooks.exec = Some(Arc::new(move |_exe: &Path, args: &[String]| {
            let b = std::fs::read(&args[4]).unwrap();
            tx.lock()
                .unwrap()
                .send(serde_json::from_slice(&b).unwrap())
                .unwrap();
            std::io::Error::from(std::io::ErrorKind::NotFound)
        }));
        let (h, _rx) = build(registry(), hooks, cfg(&home, id));
        let began = Time::from_unix(1_700_000_000, 0);
        {
            let mut st = h.lock();
            st.listen_fd = std::os::unix::net::UnixListener::bind(sock_path(id))
                .unwrap()
                .into_raw_fd();
            st.info.state = "working".into();
            st.info.queue = vec!["next".into()];
            st.info.tasks = 1;
            st.info.background = vec![crate::wire::Task {
                id: "a1".into(),
                kind: "local_agent".into(),
                label: "Look around".into(),
                started_at: began,
                parent: String::new(),
            }];
            st.turn_ev = "ev-1".into();
            st.turn_began = began;
            st.waiting = Some(Instant::now());
            st.turn_from = st.waiting;
            st.task_start.insert("a1".into(), began);
            st.w.open.insert("call-1".into(), "m1".into());
            st.w.waits_on.insert(
                "call-1".into(),
                crate::stuck::Waited {
                    cmd: "cargo test".into(),
                    at: UNIX_EPOCH + Duration::from_secs(1_700_000_005),
                },
            );
            h.want_upgrade(&mut st, "");
        }
        let k = execs
            .recv_timeout(Duration::from_secs(10))
            .expect("it waited for the turn");
        assert_eq!(k.info.state, "working");
        assert_eq!((k.info.queue.len(), k.info.background.len()), (1, 1));
        // The next build remembers the turn as this one did.
        let (h2, _rx) = build(registry(), Hooks::quiet(), cfg(&home, id));
        let mut st = h2.lock();
        take_mid(&mut st, k.mid.clone());
        assert_eq!((st.turn_ev.as_str(), st.turn_began), ("ev-1", began));
        assert!(st.waiting.is_some() && st.turn_from.is_some());
        assert_eq!(st.task_start.get("a1"), Some(&began));
        assert_eq!(st.w.waits_on["call-1"].cmd, "cargo test");
        assert_eq!(mid_of(&st), k.mid, "nothing lost on the way");
    }

    // What waits on you, or would be lost, keeps it where it is.
    #[test]
    fn it_waits_for_what_a_move_would_lose() {
        let home = Home::new();
        let id = "up5";
        let (h, _rx) = build(registry(), Hooks::quiet(), cfg(&home, id));
        type Set = fn(&mut State);
        let cases: &[(&str, Set, bool)] = &[
            ("at rest", |st| st.info.state = "idle".into(), true),
            ("in a turn", |_| {}, true),
            ("asking you", |st| st.info.state = "blocked".into(), false),
            ("needing you", |st| st.info.needs = "a yes".into(), false),
            ("answering rush", |st| st.asking = 1, false),
            (
                "retrying",
                |st| st.info.retry = Some(Default::default()),
                false,
            ),
            (
                "at its limit",
                |st| st.info.limit = Some(Default::default()),
                false,
            ),
            ("handing over", |st| st.em.handing = true, false),
            ("stopping", |st| st.stopping = true, false),
        ];
        for (what, set, want) in cases {
            let (h1, _rx) = build(registry(), Hooks::quiet(), cfg(&home, id));
            let mut st = h1.lock();
            st.info.state = "working".into();
            set(&mut st);
            assert_eq!(h.may_move(&st), *want, "{what}");
        }
    }

    // A sweep by a newer rush in another folder names that rush to the
    // host, counts the host moved only once it runs it, and says why one
    // that couldn't stays; a sweep by an older one leaves it alone.
    #[test]
    fn a_sweep_moves_a_host_onto_the_rush_that_asks() {
        let home = Home::new();
        let id = "up6";
        std::fs::create_dir_all(dir(id)).unwrap();
        std::fs::write(dir(id).join("config.json"), cfg(&home, id).to_json_indent()).unwrap();
        let (tx, execs) = mpsc::channel::<PathBuf>();
        let tx = Mutex::new(tx);
        let mut hooks = Hooks::quiet();
        hooks.exec = Some(Arc::new(move |exe: &Path, _: &[String]| {
            tx.lock().unwrap().send(exe.into()).unwrap();
            std::io::Error::from(std::io::ErrorKind::NotFound)
        }));
        let hp = home.path();
        let server = std::thread::spawn(move || {
            Home::enter(&hp);
            run_with(registry(), hooks, id)
        });
        let c = dial(id);
        let Line::Event(Event::Approval(ap)) =
            next(&c, |l| matches!(l, Line::Event(Event::Approval(_))))
        else {
            unreachable!()
        };
        c.allow(&ap.id, None, false).unwrap();
        next(&c, in_state("idle"));

        let exe = home.path().join("elsewhere");
        std::fs::write(&exe, "a newer rush").unwrap();
        crate::reload::set_installed_exe(Some(exe.clone()));
        let mut newer = BinStamp::of(&exe);
        let mut l = crate::client::Lister::default();
        assert_eq!(l.sweep(newer, true), (1, 0, 1, 0), "counted as moved");
        assert_eq!(execs.try_recv().unwrap(), exe, "the rush in its own folder");
        assert!(l.left[0].1.starts_with("exec"), "{:?}", l.left);
        let r = crate::upgrade::ask_tree(id, "a test").unwrap();
        assert!(r.asked.is_empty() && r.now == 0, "{r:?}");
        assert_eq!(execs.try_recv().unwrap(), exe);

        // Failed, it's left for a while, then asked again; at once for a
        // newer rush, or by a view that hasn't asked yet.
        let same = |l: &mut crate::client::Lister| l.sweep(newer, true);
        assert_eq!(same(&mut l), (1, 0, 1, 0));
        assert!(execs.try_recv().is_err(), "asked again at once");
        let ago = Instant::now().checked_sub(crate::client::RETRY_FAILED);
        l.asked.get_mut(id).unwrap().1 = ago.unwrap();
        same(&mut l);
        assert_eq!(execs.try_recv().unwrap(), exe, "never asked again");
        same(&mut l);
        assert!(execs.try_recv().is_err());
        l.asked.get_mut(id).unwrap().0 = BinStamp::default();
        same(&mut l);
        assert_eq!(execs.try_recv().unwrap(), exe, "not asked for a newer one");

        newer.mod_ = Time::from_unix(1_000_000_000, 0);
        assert_eq!(l.sweep(newer, true), (0, 0, 0, 0));
        assert_eq!(
            l.left,
            [(id.to_string(), crate::upgrade::NEWER.to_string())]
        );
        assert!(execs.try_recv().is_err(), "moved back");
        crate::reload::set_installed_exe(None);
        c.stop().unwrap();
        server.join().unwrap().unwrap();
    }

    // With no view open to ask, a host moves onto a newer rush by itself as
    // a turn ends; not onto the one it runs, and one that failed isn't
    // tried at every turn.
    #[test]
    fn with_no_view_a_host_asks_itself() {
        for newer in [true, false] {
            let home = Home::new();
            let id = "up5";
            std::fs::create_dir_all(dir(id)).unwrap();
            std::fs::write(dir(id).join("config.json"), cfg(&home, id).to_json_indent()).unwrap();
            let (tx, execs) = mpsc::channel::<Vec<String>>();
            let tx = Mutex::new(tx);
            let mut hooks = Hooks::quiet();
            hooks.exec = Some(Arc::new(move |_: &Path, args: &[String]| {
                tx.lock().unwrap().send(args.to_vec()).unwrap();
                std::io::Error::from(std::io::ErrorKind::NotFound)
            }));
            let mut stamp = BinStamp::exe();
            if newer {
                stamp.mod_ = Time::from_unix(4_000_000_000, 0);
            }
            hooks.installed = Arc::new(move || stamp);
            let hp = home.path();
            let server = std::thread::spawn(move || {
                Home::enter(&hp);
                run_with(registry(), hooks, id)
            });
            let c = dial(id);
            let turn = || {
                let Line::Event(Event::Approval(ap)) =
                    next(&c, |l| matches!(l, Line::Event(Event::Approval(_))))
                else {
                    unreachable!()
                };
                c.allow(&ap.id, None, false).unwrap();
            };
            turn();
            if newer {
                let args = execs.recv_timeout(Duration::from_secs(10)).expect("stayed");
                assert_eq!(&args[1..4], ["host", "adopt", id]);
                next(
                    &c,
                    |l| matches!(l, Line::Info(i) if i.upgrade.starts_with("failed")),
                );
            } else {
                next(&c, in_state("idle"));
            }
            c.send("again").unwrap();
            turn();
            next(&c, in_state("idle"));
            c.stop().unwrap();
            server.join().unwrap().unwrap();
            assert!(execs.try_recv().is_err(), "newer {newer}: asked again");
        }
    }

    // An agent busy a moment as the move comes (Busy: Claude's waiting on
    // a reply to rush) is tried again shortly, still due, rather than the
    // move failing for good (Rust-only).
    #[test]
    fn a_busy_moment_is_tried_again() {
        let home = Home::new();
        let id = "up3";
        std::fs::create_dir_all(dir(id)).unwrap();
        let mut c0 = cfg(&home, id);
        c0.model = "busy-twice".into();
        std::fs::write(dir(id).join("config.json"), c0.to_json_indent()).unwrap();
        let (tx, execs) = mpsc::channel::<Vec<String>>();
        let tx = Mutex::new(tx);
        let mut hooks = Hooks::quiet();
        hooks.exec = Some(Arc::new(move |_exe: &Path, args: &[String]| {
            tx.lock().unwrap().send(args.to_vec()).unwrap();
            std::io::Error::from(std::io::ErrorKind::NotFound)
        }));
        let hp = home.path();
        let server = std::thread::spawn(move || {
            Home::enter(&hp);
            run_with(registry(), hooks, id)
        });
        let c = dial(id);
        let Line::Event(Event::Approval(ap)) =
            next(&c, |l| matches!(l, Line::Event(Event::Approval(_))))
        else {
            unreachable!()
        };
        c.allow(&ap.id, None, false).unwrap();
        next(&c, in_state("idle"));
        c.send_op(Op::named("upgrade")).unwrap();
        let args = execs
            .recv_timeout(Duration::from_secs(20))
            .expect("a busy moment failed the move for good");
        assert_eq!(&args[1..4], ["host", "adopt", id]);
        c.stop().unwrap();
        server.join().unwrap().unwrap();
    }

    // The new build takes up where the old left off: the same socket
    // (open across the exec), a client dialling again replayed what the
    // old one had, the agent taken up through its adapter with what it
    // hadn't read, and messages after the move answered.
    #[test]
    fn the_new_build_takes_up_where_the_old_left_off() {
        let home = Home::new();
        let id = "up2";
        std::fs::create_dir_all(dir(id)).unwrap();
        let mut c0 = cfg(&home, id);
        c0.prompt.clear();
        std::fs::write(dir(id).join("config.json"), c0.to_json_indent()).unwrap();
        let sock = sock_path(id);
        let ln = UnixListener::bind(&sock).unwrap();
        // A client dials as the old build execs: it's answered once the
        // new one listens.
        let early = std::os::unix::net::UnixStream::connect(&sock).unwrap();
        let said = crate::lines::event_line(&Event::Status(event::Status {
            busy: false,
            text: "before the move".into(),
        }))
        .unwrap();
        let k = Kept {
            from: BinStamp {
                mod_: rush_state::Time::from_unix(1_700_000_000, 0),
                size: 1,
            },
            listen: ln.into_raw_fd(),
            agent: Some(Upgrade {
                pid: 0,
                unread: b"partial".to_vec(),
                state: json!({"fake": true}),
                ..Upgrade::default()
            }),
            info: Info {
                id: id.into(),
                kind: "fake".into(),
                session_id: "fake-session".into(),
                state: "idle".into(),
                turn: 4,
                generation: 2,
                cost_usd: 0.5,
                ..Info::default()
            },
            began: true,
            turn: 4,
            ring: vec![enc(&crate::pack::pack(&said))],
            ..Kept::default()
        };
        let p = state_path(id);
        k.write(&p).unwrap();
        let hp = home.path();
        let p2 = p.clone();
        let server = std::thread::spawn(move || {
            Home::enter(&hp);
            adopt_with(registry(), Hooks::quiet(), id, &p2)
        });
        drop(early);
        let c = dial(id);
        let mut replay = Vec::new();
        let i = loop {
            let l = c.lines.recv_timeout(Duration::from_secs(10)).unwrap();
            if let Ok(Line::Info(i)) = crate::lines::decode(&l) {
                break i;
            }
            replay.push(String::from_utf8(l).unwrap());
        };
        assert_eq!(i.proto, crate::wire::PROTO, "it says what it now knows");
        assert!(
            replay.iter().any(|l| l.contains("before the move")),
            "{replay:?}"
        );
        assert_eq!(i.host_pid, std::process::id() as i64);
        assert_eq!((i.turn, i.generation, i.cost_usd), (4, 2, 0.5));
        assert!(i.upgrade.is_empty() && i.upgrades);
        assert!(!p.exists(), "its state read once");
        let starts = std::fs::read_to_string(home.path().join("starts.log")).unwrap();
        assert_eq!(starts, "adopt partial\n", "taken up, not started");
        c.send("after").unwrap();
        let Line::Event(Event::Approval(ap)) =
            next(&c, |l| matches!(l, Line::Event(Event::Approval(_))))
        else {
            unreachable!()
        };
        assert_eq!(ap.call.input.command, "echo after");
        c.stop().unwrap();
        server.join().unwrap().unwrap();
    }
}
