//! `rush gate`: what agents and their shims call. Same words, output and
//! exit codes as Go, since agents run it.
//! Ported from cmd/rush/gate.go:1-578.

use std::io::{self, Read, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Map, Value, json};

use crate::gate::{AcquireError, Ask, Cancel, Gate, HELD_ENV, Run, Wait, bin_dir, turn_why};
use crate::godur;
use crate::heavy::{heavy, worker_env_here};
use crate::history::{folder_of, project_of};
use crate::hook;
use crate::host::{Fields, Host};
use crate::node::{base, node_name};
use crate::plugin::{self, Plugin};
use crate::rules::{Rule, size};
use crate::share::{PRESSURE_CRITICAL, PRESSURE_NORMAL, PRESSURE_WARN};
use crate::watch::Watch;

/// rush gate's help.
pub const GATE_USAGE: &str = r#"rush gate — share the machine between intensive programs your agents run (the gate plugin)

  rush gate run [--name N] [--dir D] -- cmd args…
                    run cmd once there's memory for it (a heavy one on a
                    loaded machine takes turns), and watch it
  rush gate shim <name> args…
                    what the gate's shims run: <name> off PATH, gated
  rush gate hold --ready F --pid P [--dir D] -- script args…
                    what the node preload runs: gates node process P
                    running script, saying so in F, and watches it
  rush gate status  what runs and what waits, and why, and the shims and
                    node preload brought up to date
  rush gate hook    Claude Code's PreToolUse hook: a gated Bash call runs
                    under rush gate run, and with search-guard on a
                    wasteful search is refused

Turn it on with "rush plugin on gate"; its settings are in Settings, Plugins.
"#;

/// The folder a session's agent started in, set in its environment by its
/// host: where took.json files its commands' times (rush_state::took).
pub const PROJECT_ENV: &str = "RUSH_PROJECT_DIR";

/// What a subagent is told of its command rush moved to the background
/// from the start: it took `took` last time, past its cache's life `ttl`.
pub fn ahead_note(took: i64, ttl: i64) -> String {
    let mins = |ms: i64| {
        let m = (ms + 30_000) / 60_000;
        if m == 1 {
            "1 minute".to_string()
        } else {
            format!("{m} minutes")
        }
    };
    format!(
        "rush runs this command in the background: it took {} the last time it ran here, longer than your prompt cache lives ({}), and a wait that long makes your next request pay to write your whole context again. It runs on, its output in the file its result names. Check on it at least every {}, waiting in steps shorter than that rather than one long wait, and don't give your final answer until it has finished: a background command stops when you answer.",
        mins(took),
        mins(ttl),
        mins(rush_core::subkeep::check_back(ttl)),
    )
}

/// Everything the gate's commands work with.
pub struct Ctx {
    pub gate: Gate,
    pub plugin: Plugin,
    pub host: Arc<dyn Host>,
    /// The running rush, links resolved (plugin::exe).
    pub exe: String,
    /// Whether this runs inside a gated program (RUSH_GATE_HELD): then
    /// everything goes straight through, so nothing waits on itself.
    pub held: bool,
    /// RUSH_SESSION: the rush session this runs in, "" for none.
    pub session: String,
}

impl Ctx {
    /// The gate as this process sees it, over the sessions' own files.
    pub fn new(host: Arc<dyn Host>) -> Ctx {
        Ctx {
            gate: Gate::new(),
            plugin: Plugin::new(),
            host,
            exe: plugin::exe(),
            held: std::env::var(HELD_ENV).is_ok_and(|v| !v.is_empty()),
            session: std::env::var("RUSH_SESSION").unwrap_or_default(),
        }
    }
}

/// `rush gate …`: its exit code. stdin, stdout and stderr are the
/// process's own: `run` hands them to the program it runs.
pub fn gate_cmd(ctx: &Ctx, args: &[String]) -> i32 {
    let mut out = io::stdout();
    let mut err = io::stderr();
    if args.is_empty() {
        let _ = out.write_all(GATE_USAGE.as_bytes());
        return 0;
    }
    // The real program is found past the shims, so a shim never runs itself.
    let path = without_dir(
        &std::env::var("PATH").unwrap_or_default(),
        &bin_dir(ctx.gate.root()),
    );
    match args[0].as_str() {
        "run" => match gate_run_args(&args[1..]) {
            // memory is the machine's: where it runs doesn't matter
            Ok((name, _, argv)) => gate_run(ctx, &path, &name, &argv),
            Err(e) => {
                let _ = write!(
                    err,
                    "rush gate: {e}\nusage: rush gate run [--name N] [--dir D] -- cmd args…\n"
                );
                2
            }
        },
        "shim" => {
            if args.len() < 2 {
                let _ = writeln!(err, "usage: rush gate shim <name> args…");
                return 2;
            }
            gate_run(ctx, &path, &args[1], &args[1..])
        }
        "hold" => gate_hold(ctx, &args[1..]),
        "status" => {
            // The plugin's own process runs with its data folder for a
            // home, so its shims land there: the ones sessions find are
            // written here, as a session's start writes them.
            ctx.plugin.write_shims(ctx.gate.root());
            gate_status(ctx, &mut out);
            0
        }
        "hook" => {
            if args.get(1).is_some_and(|a| a == CODEX_FLAG) {
                gate_hook_codex(ctx, &mut io::stdin().lock(), &mut out);
            } else {
                gate_hook(ctx, &mut io::stdin().lock(), &mut out);
            }
            0
        }
        _ => {
            let _ = err.write_all(GATE_USAGE.as_bytes());
            2
        }
    }
}

/// rush gate run's flags: its name, folder and command.
pub fn gate_run_args(args: &[String]) -> Result<(String, String, Vec<String>), String> {
    let (mut name, mut dir) = (String::new(), String::new());
    let mut args = args;
    while let Some(a) = args.first() {
        if a == "--" {
            if args.len() < 2 {
                return Err("no command".into());
            }
            return Ok((name, dir, args[1..].to_vec()));
        }
        if (a == "--name" || a == "--dir") && args.len() > 1 {
            if a == "--name" {
                name = args[1].clone();
            } else {
                dir = args[1].clone();
            }
            args = &args[2..];
            continue;
        }
        if a.starts_with('-') {
            return Err(format!("unknown flag {a}"));
        }
        return Ok((name, dir, args.to_vec()));
    }
    Err("no command".into())
}

/// name and its args as the words its time is kept under (heavy::line).
fn line_of(name: &str, args: &[String]) -> Vec<String> {
    crate::heavy::line(name, args)
        .split(' ')
        .map(String::from)
        .collect()
}

/// The rule argv is gated by as name; None when it just runs: inside a
/// gated program, with the gate off, with no rule, or not heavy.
fn gated_rule(ctx: &Ctx, name: &str, argv: &[String]) -> Option<Rule> {
    if ctx.held || ctx.gate.held_for(std::process::id() as i32) {
        return None;
    }
    let rule = ctx.plugin.rules()?.get(name).copied()?;
    // A shim's run is judged by its words; the hook judged a wrapped one.
    if base(&argv[0]) == name && !heavy(name, &argv[1..]) {
        return None;
    }
    Some(rule)
}

/// Runs argv once the gate lets it, and is its exit code. Without a rule
/// for it, with the gate off, or inside a gated program, it just runs.
fn gate_run(ctx: &Ctx, path_env: &str, name: &str, argv: &[String]) -> i32 {
    let mut err = io::stderr();
    let path = match look_path(&argv[0], path_env) {
        Ok(p) => p,
        Err(e) => {
            let _ = writeln!(err, "rush gate: {e}");
            return 127;
        }
    };
    let name = if name.is_empty() {
        base(&argv[0]).to_string()
    } else {
        name.to_string()
    };
    let Some(rule) = gated_rule(ctx, &name, argv) else {
        rush_events::flush();
        let e = std::process::Command::new(&path)
            .arg0(&argv[0])
            .args(&argv[1..])
            .env("PATH", path_env)
            .exec();
        let _ = writeln!(err, "rush gate: {}", go_errno(&e));
        return 126;
    };
    let own = owner(ctx);
    let signals = Signals::new();
    // Rust-only: what it runs, for its history: the words after the
    // program, wrapped (env go test) or not.
    let words = argv
        .iter()
        .position(|a| base(a) == name)
        .map_or(&argv[1..], |i| &argv[i + 1..]);
    let run = own.acquire(
        ctx,
        &signals.cancel,
        Ask {
            name: name.clone(),
            rule,
            session: own.key.clone(),
            reserve: ctx.plugin.reserve(),
            command: crate::heavy::command(&name, words),
            project: std::env::current_dir()
                .map(|d| project_of(&d))
                .unwrap_or_default(),
            line: line_of(&name, words),
            folder: std::env::current_dir()
                .map(|d| folder_of(&d))
                .unwrap_or_default(),
        },
        true,
    );
    let run = match run {
        Ok(r) => r,
        Err(AcquireError::Cancelled) => return 130,
        Err(e) => {
            let _ = writeln!(err, "rush gate: {e}");
            return 1;
        }
    };
    let mut env: Vec<(String, String)> = vec![
        ("PATH".into(), path_env.into()),
        (HELD_ENV.into(), "system".into()),
    ];
    for kv in worker_env_here(&name, argv) {
        if let Some((k, v)) = kv.split_once('=') {
            env.push((k.into(), v.into()));
        }
    }
    let child = std::process::Command::new(&path)
        .arg0(&argv[0])
        .args(&argv[1..])
        .envs(env)
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            // As Go's exec.Cmd.Start words it.
            let _ = writeln!(
                err,
                "rush gate: fork/exec {}: {}",
                path.display(),
                go_errno(&e)
            );
            run.release();
            return 126;
        }
    };
    signals.forward(child.id() as i32, run.clone());
    let watching = Cancel::new();
    let watcher = {
        let run = run.clone();
        let w = own.watch(ctx, child.id() as i32, true);
        let watching = watching.clone();
        std::thread::spawn(move || run.watch(&watching, w))
    };
    let status = child.wait();
    watching.cancel();
    let _ = watcher.join();
    signals.close();
    run.release();
    match status {
        Ok(s) => match s.signal() {
            Some(sig) => 128 + sig,
            None => s.code().unwrap_or(1),
        },
        Err(_) => 1,
    }
}

/// SIGINT and SIGTERM while a run waits or runs: waiting, they stop the
/// wait; running, they go to the program, and wake it if it's paused.
/// Where signals go once the program runs: its pid, and the run to wake.
type Forward = Arc<Mutex<Option<(i32, Arc<Run>)>>>;

struct Signals {
    cancel: Cancel,
    to: Forward,
    handle: Option<signal_hook::iterator::Handle>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Signals {
    fn new() -> Signals {
        let cancel = Cancel::new();
        let to: Forward = Arc::default();
        let Ok(mut sigs) = signal_hook::iterator::Signals::new([libc::SIGINT, libc::SIGTERM])
        else {
            return Signals {
                cancel,
                to,
                handle: None,
                thread: None,
            };
        };
        let handle = sigs.handle();
        let (c, t) = (cancel.clone(), to.clone());
        let thread = std::thread::spawn(move || {
            for sig in sigs.forever() {
                match &*t.lock().unwrap_or_else(|e| e.into_inner()) {
                    Some((pid, run)) => {
                        let _ = rush_sys::proc::kill(*pid, sig);
                        run.wake();
                    }
                    None => c.cancel(),
                }
            }
        });
        Signals {
            cancel,
            to,
            handle: Some(handle),
            thread: Some(thread),
        }
    }

    /// From now on, signals go to pid.
    fn forward(&self, pid: i32, run: Arc<Run>) {
        *self.to.lock().unwrap_or_else(|e| e.into_inner()) = Some((pid, run));
    }

    fn close(mut self) {
        if let Some(h) = self.handle.take() {
            h.close();
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Who a gated run is for: its rush session, if any, and the agent's
/// program above it, if any.
struct Owner {
    session: String,
    agent_pid: i32,
    /// The agent, for the fair order.
    key: String,
    host: Arc<dyn Host>,
}

/// Who the run this process holds is for.
fn owner(ctx: &Ctx) -> Owner {
    let session = ctx.session.clone();
    let tab = rush_sys::proc::snapshot();
    // SAFETY: getppid takes nothing.
    let ppid = unsafe { libc::getppid() };
    let mut agent_pid = 0;
    let mut pid = ppid;
    for _ in 0..64 {
        if pid <= 1 {
            break;
        }
        let Some(p) = tab.procs.get(&pid) else {
            break;
        };
        if ctx.host.is_agent_program(&p.comm) {
            agent_pid = pid;
            break;
        }
        pid = p.ppid;
    }
    let key = if !session.is_empty() {
        session.clone()
    } else if agent_pid > 0 {
        format!("pid {agent_pid}")
    } else {
        format!("pid {ppid}")
    };
    Owner {
        session,
        agent_pid,
        key,
        host: ctx.host.clone(),
    }
}

fn fields(v: Value) -> Fields {
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

impl Owner {
    /// Records an event of the run's: in its session's log, else rush's
    /// with the agent it's for.
    fn log(&self, kind: &str, mut f: Fields) {
        if !self.session.is_empty() {
            self.host.log_event(&self.session, kind, f);
            return;
        }
        f.insert("agent".into(), Value::String(self.key.clone()));
        self.host.log(kind, f);
    }

    /// Gate::acquire, logging each change while it waits, the run let in,
    /// and a failure; tell says why it waits on stderr too.
    fn acquire(
        &self,
        ctx: &Ctx,
        cancel: &Cancel,
        a: Ask,
        tell: bool,
    ) -> Result<Arc<Run>, AcquireError> {
        let start = Instant::now();
        let mut waited = false;
        let name = a.name.clone();
        let mut on_wait = |w: Wait| {
            waited = true;
            let mut f = fields(
                json!({"name": name, "ahead": w.ahead, "running": w.running, "need": w.need, "room": w.room}),
            );
            if w.held {
                f.insert("held".into(), Value::Bool(true)); // Rust-only
            }
            if let Some(t) = &w.turn {
                f.insert("behind".into(), Value::String(t.behind.clone())); // Rust-only
            }
            self.log("gate-waiting", f);
            if tell {
                tell_wait(&mut io::stderr(), &name, &w);
            }
        };
        let r = ctx.gate.acquire(cancel, a, Some(&mut on_wait));
        let took = godur::string(godur::round_secs(start.elapsed()));
        match &r {
            Ok(run) => {
                let mut f = fields(json!({"name": name, "memory": run.memory()}));
                if waited {
                    f.insert("waited".into(), Value::String(took));
                }
                self.log("gate-admitted", f);
            }
            Err(AcquireError::Cancelled) => {
                if waited {
                    self.log(
                        "gate-gave-up",
                        fields(
                            json!({"name": name, "why": "its waiting was stopped", "waited": took}),
                        ),
                    );
                }
            }
            Err(e) => self.log(
                "gate-failed",
                fields(json!({"name": name, "err": e.to_string()})),
            ),
        }
        r
    }

    /// What the watchdog needs to look after root's run: with echo, what
    /// the agent is told goes to stderr too, as well as its inbox.
    fn watch(&self, ctx: &Ctx, root: i32, echo: bool) -> Watch {
        let me = Arc::new(Owner {
            session: self.session.clone(),
            agent_pid: self.agent_pid,
            key: self.key.clone(),
            host: self.host.clone(),
        });
        let mut w = Watch {
            root,
            agent_pid: self.agent_pid,
            floor: ctx.plugin.floor(),
            ..Watch::default()
        };
        let o = me.clone();
        w.log = Some(Box::new(move |kind, f| o.log(kind, f)));
        if !self.session.is_empty() {
            let o = me.clone();
            w.session_alive = Some(Box::new(move || o.host.session_alive(&o.session)));
        }
        let o = me;
        w.tell = Some(Box::new(move |s| {
            if echo {
                let _ = writeln!(io::stderr(), "{s}");
            }
            if !o.session.is_empty() {
                let r = o.host.notice(&o.session, s);
                let mut f = fields(json!({"text": clip_text(s)}));
                if let Err(e) = r {
                    f.insert("err".into(), Value::String(e));
                }
                o.log("gate-told", f);
            }
        }));
        w
    }
}

/// Says on w why name waits.
fn tell_wait(w: &mut dyn Write, name: &str, wait: &Wait) {
    if let Some(t) = &wait.turn {
        // Rust-only: heavy runs take turns on a loaded machine.
        let _ = writeln!(
            w,
            "rush gate: {name} waiting its turn for the CPU: {}; it starts within {} at the latest…",
            turn_why(t),
            godur::string(t.within)
        );
        return;
    }
    if wait.held {
        // Rust-only: it could start ahead of the first, but may not.
        let _ = writeln!(
            w,
            "rush gate: {name} waiting its turn: {} ahead; it would fit (it needs {}, there's {} past what's kept free), \
             but the run first in line has waited over {}, so nothing more starts ahead of it ({} running)…",
            wait.ahead,
            size(wait.need),
            size(wait.room),
            godur::string(crate::share::BACKFILL_FOR),
            wait.running
        );
        return;
    }
    if wait.need > 0 {
        let _ = writeln!(
            w,
            "rush gate: {name} waiting for memory: it needs {}, there's {} past what's kept free ({} running)…",
            size(wait.need),
            size(wait.room),
            wait.running
        );
        return;
    }
    let _ = writeln!(
        w,
        "rush gate: {name} waiting its turn: {} ahead, the agents running least first ({} running)…",
        wait.ahead, wait.running
    );
}

/// The node preload's holder: it says in --ready whether node process
/// --pid, running a script, is gated, then holds and watches its run until
/// that process is gone. It answers "free" when the script isn't gated, or
/// can't be judged; the preload runs it unheld then, as without a gate.
pub fn gate_hold(ctx: &Ctx, args: &[String]) -> i32 {
    let mut ready = String::new();
    let mut pid = 0i32;
    let mut dir = String::new();
    let mut args = args;
    while !args.is_empty() && args[0] != "--" {
        if args.len() < 2 {
            return 2;
        }
        match args[0].as_str() {
            "--ready" => ready = args[1].clone(),
            // Memory is the machine's, so where it runs doesn't decide
            // when; it says whose history the run's is (Rust-only).
            "--dir" => dir = args[1].clone(),
            "--pid" => pid = args[1].parse().unwrap_or(0),
            _ => return 2,
        }
        args = &args[2..];
    }
    if !args.is_empty() {
        args = &args[1..]; // the "--"
    }
    if ready.is_empty() || pid <= 0 || args.len() < 2 {
        if !ready.is_empty() {
            let _ = crate::gate::write_file(Path::new(&ready), b"free\n", 0o600);
        }
        return 2;
    }
    let say = Say::new(ready);
    let rules = ctx.plugin.rules().unwrap_or_default();
    let name = node_name(&args[1], &rules);
    let Some(rule) = rules
        .get(&name)
        .copied()
        .filter(|_| heavy(&name, &args[2..]))
    else {
        say.say(&["free"]);
        return 0; // not gated: nothing done, nothing logged
    };
    // Waiting ends with the node process: Ctrl-C there, or its agent stopping it.
    let cancel = Cancel::new();
    {
        let c = cancel.clone();
        std::thread::spawn(move || {
            crate::exit::wait_gone(pid);
            c.cancel();
        });
    }
    let own = owner(ctx);
    let ask = Ask {
        name: name.clone(),
        rule,
        session: own.key.clone(),
        reserve: ctx.plugin.reserve(),
        command: crate::heavy::command(&name, &args[2..]),
        project: if dir.is_empty() {
            String::new()
        } else {
            project_of(Path::new(&dir))
        },
        line: line_of(&name, &args[2..]),
        folder: if dir.is_empty() {
            String::new()
        } else {
            folder_of(Path::new(&dir))
        },
    };
    let run = match own.acquire(ctx, &cancel, ask, true) {
        Ok(r) => r,
        Err(e) => {
            own.log(
                "gate-hold",
                fields(
                    json!({"name": name, "pid": pid, "script": clip_text(&args[1]), "held": false,
                    "why": format!("its waiting ended: {e}")}),
                ),
            );
            say.say(&["free"]);
            return 0;
        }
    };
    own.log(
        "gate-hold",
        fields(json!({"name": name, "pid": pid, "script": clip_text(&args[1]), "held": true})),
    );
    let mut lines = vec!["held".to_string(), format!("{HELD_ENV}=system")];
    lines.extend(worker_env_here(&name, &args[2..]));
    say.say(&lines.iter().map(String::as_str).collect::<Vec<_>>());
    // The node process's stderr is no longer ours to keep open. It's
    // pointed at /dev/null rather than closed, so the next file opened
    // can't take descriptor 2 and catch what's written to stderr.
    let _ = release_stderr();
    run.watch(&cancel, own.watch(ctx, pid, false));
    run.release();
    0
}

/// Lets go of the stderr this process was given: descriptor 2 becomes
/// /dev/null.
fn release_stderr() -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let null = std::fs::OpenOptions::new().write(true).open("/dev/null")?;
    // SAFETY: dup2 onto our own stderr from a descriptor we hold.
    if unsafe { libc::dup2(null.as_raw_fd(), 2) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The holder's answer in --ready, said once; until it's said, it beats
/// on ready.beat each second so the preload knows it's alive.
struct Say {
    ready: String,
    said: Mutex<bool>,
    beating: Cancel,
    beat: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Say {
    fn new(ready: String) -> Say {
        let beating = Cancel::new();
        let beat_path = format!("{ready}.beat");
        let b = beating.clone();
        let beat = std::thread::spawn(move || {
            loop {
                let now = SystemTime::now();
                let touched = std::fs::File::options()
                    .write(true)
                    .open(&beat_path)
                    .and_then(|f| {
                        f.set_times(
                            std::fs::FileTimes::new()
                                .set_accessed(now)
                                .set_modified(now),
                        )
                    });
                if touched.is_err() {
                    let _ = crate::gate::write_file(Path::new(&beat_path), b"", 0o600);
                }
                if b.wait(Duration::from_secs(1)) {
                    return;
                }
            }
        });
        Say {
            ready,
            said: Mutex::new(false),
            beating,
            beat: Mutex::new(Some(beat)),
        }
    }

    fn say(&self, lines: &[&str]) {
        let mut said = self.said.lock().unwrap_or_else(|e| e.into_inner());
        if *said {
            return;
        }
        *said = true;
        self.beating.cancel();
        if let Some(t) = self.beat.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = t.join();
        }
        let _ = std::fs::remove_file(format!("{}.beat", self.ready));
        let tmp = format!("{}.tmp", self.ready);
        let _ = crate::gate::write_file(
            Path::new(&tmp),
            format!("{}\n", lines.join("\n")).as_bytes(),
            0o600,
        );
        let _ = std::fs::rename(&tmp, &self.ready);
    }
}

impl Drop for Say {
    fn drop(&mut self) {
        self.say(&["free"]);
    }
}

/// Why the runaway guard refuses new subagents and workflows now, for
/// session (a rush id, "" for none), as the leading rush last wrote it in
/// home's guard.json: for every session, or for that one; None when it
/// doesn't, or no rush has looked lately.
pub fn spawns_refused(home: &Path, now: rush_core::time::Ms, session: &str) -> Option<String> {
    #[derive(serde::Deserialize, Default)]
    #[serde(default)]
    struct G {
        refuse: String,
        sessions: std::collections::BTreeMap<String, String>,
        until: i64,
    }
    let b = std::fs::read(home.join("guard.json")).ok()?;
    let g: G = serde_json::from_slice(&b).ok()?;
    if now >= g.until {
        return None;
    }
    if !g.refuse.is_empty() {
        return Some(g.refuse);
    }
    g.sessions
        .get(session)
        .filter(|_| !session.is_empty())
        .cloned()
}

/// Answers Claude Code's PreToolUse hook: a Bash call that runs a gated
/// program comes back with its command under rush gate run, and one of
/// more than a few commands runs as a script rush can follow and stop; the
/// rest of its input as it was. Anything else, or anything it can't read,
/// gets nothing: the call goes ahead as it is.
pub fn gate_hook(ctx: &Ctx, r: &mut dyn Read, w: &mut dyn Write) {
    hook_as(ctx, false, r, w);
}

/// What follows `rush gate hook` in the command Codex runs it by.
pub const CODEX_FLAG: &str = "--codex";

/// gate_hook answering Codex, whose hooks read as Claude Code's (its
/// shell tool is Bash, its command tool_input.command) but which keeps
/// an updatedInput only beside permissionDecision "allow"; an allow there
/// still goes through Codex's own sandbox and approvals. A command is
/// rewritten only in a session rush runs, whose sandbox lets it write
/// rush's folder as rush gate run and a script's trace must; one started
/// outside rush gets the refusals alone. Rush-only.
pub fn gate_hook_codex(ctx: &Ctx, r: &mut dyn Read, w: &mut dyn Write) {
    hook_as(ctx, true, r, w);
}

fn hook_as(ctx: &Ctx, codex: bool, r: &mut dyn Read, w: &mut dyn Write) {
    #[derive(serde::Deserialize, Default)]
    #[serde(default)]
    struct In {
        hook_event_name: String,
        tool_name: String,
        tool_input: Option<std::collections::BTreeMap<String, rush_state::json::RawJson>>,
        cwd: String,
        tool_use_id: String,
        /// Set for a subagent's call.
        agent_id: String,
    }
    let mut b = Vec::new();
    if r.take(4 << 20).read_to_end(&mut b).is_err() {
        return;
    }
    let Ok(mut inp) = rush_state::json::from_slice::<In>(&b) else {
        return;
    };
    // The context guard has its word first: a refused read or command, a
    // command's output squeezed. Its hooks after a call and at a
    // compaction are its alone. After a Bash call it's told the command
    // the agent asked for, not what the gate ran in its place.
    let pre = matches!(inp.hook_event_name.as_str(), "" | "PreToolUse");
    let asked = if !pre && inp.tool_name == "Bash" {
        as_asked(&b).unwrap_or_default()
    } else {
        Vec::new()
    };
    // A new subagent or workflow is the runaway guard's first: the context
    // guard's word on its model never lets one through it refuses.
    if pre
        && matches!(inp.tool_name.as_str(), "Agent" | "Task" | "Workflow")
        && let Some(why) = spawns_refused(&ctx.plugin.home, rush_core::time::now(), &ctx.session)
    {
        let reason = format!(
            "The user's runaway guard is pausing new agents: {why}. Finish your current work without starting any new agents; they're allowed again once that changes."
        );
        let f = fields(
            json!({"why": clip_text(&why), "tool": inp.tool_name, "tool_use_id": inp.tool_use_id}),
        );
        if ctx.session.is_empty() {
            ctx.host.log("guard-refused", f);
        } else {
            ctx.host.log_event(&ctx.session, "guard-refused", f);
        }
        let out = json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": reason}});
        if let Ok(mut b) = rush_state::json::to_vec(&out) {
            b.push(b'\n');
            let _ = w.write_all(&b);
        }
        return;
    }
    let given = if asked.is_empty() { &b } else { &asked };
    if let Some(step) = ctx.host.context_step(given) {
        if !step.kind.is_empty() {
            if ctx.session.is_empty() {
                ctx.host.log(&step.kind, step.fields);
            } else {
                ctx.host.log_event(&ctx.session, &step.kind, step.fields);
            }
        }
        if !step.out.is_null()
            && let Ok(mut b) = rush_state::json::to_vec(&step.out)
        {
            b.push(b'\n');
            let _ = w.write_all(&b);
        }
        return;
    }
    if !pre || inp.tool_name != "Bash" {
        return;
    }
    let Some(input) = inp.tool_input.as_mut() else {
        return;
    };
    let Some(command) = input
        .get("command")
        .and_then(|v| serde_json::from_str::<String>(v.get()).ok())
    else {
        return;
    };
    let exe = ctx.exe.clone();
    let timeout = input
        .get("timeout")
        .and_then(|v| serde_json::from_str::<f64>(v.get()).ok())
        .unwrap_or(0.0);
    let background = input
        .get("run_in_background")
        .and_then(|v| serde_json::from_str::<bool>(v.get()).ok())
        .unwrap_or(false);
    // A wasteful search is refused while search-guard is on. Waiting on a
    // pull request's checks is rush's to do, not the agent's, while the
    // watch plugin is on.
    let mut deny = ctx.host.search_refusal(&hook::unwrap(&command));
    let mut watched = String::new();
    if deny.is_empty() {
        // As Go: the milliseconds made whole first, then a duration.
        let timeout = Duration::from_millis((timeout as i64).max(0) as u64);
        (watched, deny) = ctx.host.watch_redirect(&command, background, timeout, &exe);
    }
    let hook_log = |kind: &str, mut f: Fields| {
        f.insert("tool_use_id".into(), Value::String(inp.tool_use_id.clone()));
        f.insert("command".into(), Value::String(clip_text(&command)));
        if ctx.session.is_empty() {
            ctx.host.log(kind, f);
        } else {
            ctx.host.log_event(&ctx.session, kind, f);
        }
    };
    if !deny.is_empty() {
        hook_log("hook-denied", fields(json!({"why": clip_text(&deny)})));
        let out = json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": deny}});
        if let Ok(mut b) = rush_state::json::to_vec(&out) {
            b.push(b'\n');
            let _ = w.write_all(&b);
        }
        return;
    }
    if codex && ctx.session.is_empty() {
        return;
    }
    let name = hook::gated(&command, ctx.plugin.rules().as_ref());
    let mut held = None;
    if !exe.is_empty() && !rush_gh::pushlater::off() {
        held = rush_gh::pushlater::rewrite(&command, &exe);
    }
    let (mut wrapped, mut why) = (String::new(), String::new());
    if let Some(h) = held {
        wrapped = h;
        why = "a push waits until the branch is quiet, so a burst reaches CI once".into();
    } else if !watched.is_empty() {
        wrapped = watched;
        why = "it waits on a pull request's checks: rush watch pr does that without polling".into();
    } else if !name.is_empty() && !exe.is_empty() {
        if inp.cwd.is_empty() {
            inp.cwd = std::env::current_dir()
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_default();
        }
        wrapped = hook::wrap(&exe, &name, &inp.cwd, &command);
        why = format!("it runs {name}, which the gate shares out");
    } else if rush_sys::script::long(&command) && !command.contains("rush-script") {
        let scripts = rush_sys::script::Scripts::new(rush_state::dir());
        let key = rush_sys::script::key(&inp.tool_use_id, &command);
        wrapped = scripts
            .wrap(&key, &command)
            .ok()
            .flatten()
            .unwrap_or_default();
        why = "it's long: run as a script rush can follow and stop".into();
    }
    // A subagent's command known to outlast its prompt cache runs in the
    // background from the start, and it's told to check back in time.
    let mut note = String::new();
    if !codex
        && !background
        && !inp.agent_id.is_empty()
        && let Some((took, ttl)) = ctx.host.long_ahead(&command)
    {
        note = ahead_note(took, ttl);
        hook_log(
            "subagent-cache-ahead",
            fields(json!({"agent": inp.agent_id, "tookS": took / 1000, "ttl": ttl / 1000})),
        );
    }
    if wrapped.is_empty() && note.is_empty() {
        return;
    }
    let mut input = inp.tool_input.take().unwrap_or_default();
    if !wrapped.is_empty() {
        hook_log(
            "hook-rewrote",
            fields(json!({"to": clip_text(&wrapped), "why": why})),
        );
        let Ok(v) = rush_state::json::RawJson::from_value(&wrapped) else {
            return;
        };
        input.insert("command".into(), v);
    }
    if !note.is_empty() {
        let Ok(t) = rush_state::json::RawJson::from_value(&true) else {
            return;
        };
        input.insert("run_in_background".into(), t);
    }
    #[derive(serde::Serialize)]
    struct Out<'a> {
        #[serde(rename = "hookSpecificOutput")]
        hso: Hso<'a>,
    }
    #[derive(serde::Serialize)]
    struct Hso<'a> {
        #[serde(rename = "hookEventName")]
        event: &'a str,
        #[serde(rename = "permissionDecision", skip_serializing_if = "str::is_empty")]
        decision: &'a str,
        #[serde(rename = "updatedInput")]
        input: &'a std::collections::BTreeMap<String, rush_state::json::RawJson>,
        #[serde(rename = "additionalContext", skip_serializing_if = "str::is_empty")]
        context: &'a str,
    }
    let out = Out {
        hso: Hso {
            event: "PreToolUse",
            decision: if codex { "allow" } else { "" },
            input: &input,
            context: &note,
        },
    };
    if let Ok(mut b) = rush_state::json::to_vec(&out) {
        b.push(b'\n');
        let _ = w.write_all(&b);
    }
}

/// A hook input with its Bash command as the agent asked it
/// (hook::original); None when it has none or it's the same.
fn as_asked(b: &[u8]) -> Option<Vec<u8>> {
    let mut v: Value = serde_json::from_slice(b).ok()?;
    let c = v.get_mut("tool_input")?.get_mut("command")?;
    let ran = c.as_str()?;
    let asked = hook::original(ran);
    if asked == ran {
        return None;
    }
    *c = Value::String(asked);
    serde_json::to_vec(&v).ok()
}

/// Writes the gate's rules, then each run going and each waiter in the
/// order they go, with why.
pub fn gate_status(ctx: &Ctx, w: &mut dyn Write) {
    match ctx.plugin.rules() {
        None => {
            let _ = writeln!(w, r#"The gate is off: "rush plugin on gate" turns it on."#);
        }
        Some(rules) => {
            for (n, r) in &rules {
                let _ = writeln!(
                    w,
                    "{n:<14} expects {}; stopped past {}, or holding {}",
                    size(r.memory),
                    godur::string(r.limit),
                    size(r.cap())
                );
            }
        }
    }
    let reserve = ctx.plugin.reserve();
    let m = ctx.gate.machine();
    let (avail, total) = m.memory();
    if total > 0 {
        let _ = writeln!(
            w,
            "\nMemory: {} available of {}, {} kept free; pressure {}.",
            size(avail),
            size(total),
            size((total as f64 * reserve) as u64),
            pressure_word(m.pressure_level())
        );
    }
    let (running, waiting) = ctx.gate.status(reserve);
    if running.is_empty() && waiting.is_empty() {
        let _ = writeln!(w, "\nNothing running or waiting.");
        return;
    }
    let mut names: std::collections::HashMap<String, String> = Default::default();
    let mut agent_name = |key: &str| -> String {
        names
            .entry(key.to_string())
            .or_insert_with(|| {
                ctx.host
                    .session_name(key)
                    .unwrap_or_else(|| key.to_string())
            })
            .clone()
    };
    let now = SystemTime::now();
    let age = |since: Option<SystemTime>| {
        godur::string(godur::round_secs(
            since
                .and_then(|s| now.duration_since(s).ok())
                .unwrap_or_default(),
        ))
    };
    if !running.is_empty() {
        let _ = writeln!(w, "\nRunning");
    }
    for t in &running {
        let why = if t.paused() {
            format!("  paused: {}", t.state.why)
        } else {
            String::new()
        };
        let _ = writeln!(
            w,
            "  {:<12} {:<24} {:>8}  nice {:<2}  {:>9}{why}",
            t.name,
            short(&agent_name(&t.session), 24),
            age(t.since),
            t.state.nice,
            size(t.state.footprint)
        );
    }
    if !waiting.is_empty() {
        let _ = writeln!(w, "\nWaiting, in the order they go");
    }
    for t in &waiting {
        let _ = writeln!(
            w,
            "  {} {:<12} {:<24} {:>8}  {}",
            t.place,
            t.ticket.name,
            short(&agent_name(&t.ticket.session), 24),
            age(t.ticket.since),
            t.why
        );
    }
}

/// A memory pressure level in words.
pub fn pressure_word(l: i32) -> &'static str {
    match l {
        PRESSURE_NORMAL => "normal",
        PRESSURE_WARN => "raised",
        PRESSURE_CRITICAL => "critical",
        _ => "unknown",
    }
}

/// The start of s, enough to know it by, for the event log.
pub fn clip_text(s: &str) -> String {
    if s.chars().count() > 300 {
        return s.chars().take(300).collect::<String>() + "…";
    }
    s.to_string()
}

/// s in at most n characters.
pub fn short(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        return s.chars().take(n - 1).collect::<String>() + "…";
    }
    s.to_string()
}

/// path without d.
pub fn without_dir(path: &str, d: &Path) -> String {
    let d = clean(&d.to_string_lossy());
    path.split(':')
        .filter(|p| !p.is_empty() && clean(p) != d)
        .collect::<Vec<_>>()
        .join(":")
}

/// p as Go's filepath.Clean has it, as far as comparing folders goes: no
/// trailing slash, no doubled ones, no "." parts.
fn clean(p: &str) -> String {
    let abs = p.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for s in p.split('/') {
        match s {
            "" | "." => {}
            ".." if parts.last().is_some_and(|l| *l != "..") => {
                parts.pop();
            }
            ".." if abs => {}
            s => parts.push(s),
        }
    }
    let j = parts.join("/");
    match (abs, j.is_empty()) {
        (true, _) => format!("/{j}"),
        (false, true) => ".".into(),
        _ => j,
    }
}

/// file looked for as Go's exec.LookPath does, in path: a name with a
/// slash as it is; the error as Go words it.
pub fn look_path(file: &str, path: &str) -> Result<PathBuf, String> {
    if file.contains('/') {
        return match executable(Path::new(file)) {
            Ok(()) => Ok(PathBuf::from(file)),
            Err(e) => Err(format!("exec: {}: {e}", go_quote(file))),
        };
    }
    match find_in(file, path) {
        Some(p) if p.is_absolute() => Ok(p),
        // Go refuses one found by a relative folder on PATH (exec.ErrDot).
        Some(_) => Err(format!(
            "exec: {}: cannot run executable found relative to current directory",
            go_quote(file)
        )),
        None => Err(format!(
            "exec: {}: executable file not found in $PATH",
            go_quote(file)
        )),
    }
}

/// file found in path's folders, as LookPath finds it; None when it isn't,
/// or the folder it's in is relative, which LookPath refuses.
pub fn look_path_in(file: &str, path: &str) -> Option<PathBuf> {
    find_in(file, path).filter(|p| p.is_absolute())
}

/// The first of path's folders that has file to run, joined to it.
fn find_in(file: &str, path: &str) -> Option<PathBuf> {
    for dir in path.split(':') {
        let dir = if dir.is_empty() { "." } else { dir };
        let p = Path::new(dir).join(file);
        if executable(&p).is_ok() {
            return Some(p);
        }
    }
    None
}

/// Whether p is a file this process may run; why not, as Go words it.
fn executable(p: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let m = std::fs::metadata(p).map_err(|e| format!("stat {}: {}", p.display(), go_errno(&e)))?;
    if !m.is_dir() && m.permissions().mode() & 0o111 != 0 {
        return Ok(());
    }
    Err("permission denied".into())
}

/// s quoted as Go's %q.
fn go_quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\""))
}

/// An OS error as Go's syscall.Errno says it: "permission denied".
pub fn go_errno(e: &io::Error) -> String {
    let Some(n) = e.raw_os_error() else {
        return e.to_string();
    };
    // SAFETY: strerror returns a static string for any errno.
    let s = unsafe { std::ffi::CStr::from_ptr(libc::strerror(n)) }
        .to_string_lossy()
        .into_owned();
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().collect::<String>() + c.as_str(),
        None => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::tests::Fake;
    use crate::rules::GIB;

    /// A host that remembers what it was asked.
    #[derive(Default)]
    pub(crate) struct Fake2 {
        pub logged: Mutex<Vec<(String, String, Fields)>>,
        pub refuse: String,
        /// The context guard's answer to every hook, and what it logs.
        pub context: Option<(Value, &'static str)>,
    }

    impl Host for Fake2 {
        fn log_event(&self, id: &str, kind: &str, f: Fields) {
            self.logged
                .lock()
                .unwrap()
                .push((id.into(), kind.into(), f));
        }
        fn log(&self, kind: &str, f: Fields) {
            self.logged
                .lock()
                .unwrap()
                .push((String::new(), kind.into(), f));
        }
        fn notice(&self, _: &str, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn session_alive(&self, _: &str) -> bool {
            true
        }
        fn session_name(&self, id: &str) -> Option<String> {
            (id == "s1").then(|| "Fix the build".into())
        }
        fn is_agent_program(&self, comm: &str) -> bool {
            base(comm) == "claude"
        }
        fn search_refusal(&self, _: &str) -> String {
            self.refuse.clone()
        }
        fn long_ahead(&self, command: &str) -> Option<(i64, i64)> {
            (command == "cargo bench").then_some((7 * 60_000, 5 * 60_000))
        }
        fn context_step(&self, _: &[u8]) -> Option<crate::host::ContextStep> {
            let (out, kind) = self.context.clone()?;
            Some(crate::host::ContextStep {
                out,
                kind: kind.into(),
                fields: fields(json!({"why": "it said so"})),
            })
        }
    }

    // A subagent's command known to outlast its cache runs in the
    // background from the start, with a note; the main conversation's, a
    // quick one, or one already in the background, as it was.
    #[test]
    fn hook_runs_known_long_subagent_calls_in_the_background() {
        let home = tempfile::tempdir().unwrap();
        let host = Arc::new(Fake2::default());
        let c = ctx(home.path(), None, host.clone());
        let out = hook(
            &c,
            r#"{"tool_name":"Bash","tool_use_id":"toolu_1","agent_id":"a1","tool_input":{"command":"cargo bench"}}"#,
        );
        let note = ahead_note(7 * 60_000, 5 * 60_000);
        assert!(note.contains("it took 7 minutes"), "{note}");
        assert!(note.contains("at least every 4 minutes"), "{note}");
        assert!(out.ends_with('\n'), "{out}");
        assert_eq!(
            serde_json::from_str::<Value>(&out).unwrap(),
            json!({"hookSpecificOutput": {"hookEventName": "PreToolUse",
                "updatedInput": {"command": "cargo bench", "run_in_background": true},
                "additionalContext": note}})
        );
        assert_eq!(host.logged.lock().unwrap()[0].1, "subagent-cache-ahead");
        for input in [
            r#"{"tool_name":"Bash","tool_input":{"command":"cargo bench"}}"#,
            r#"{"tool_name":"Bash","agent_id":"a1","tool_input":{"command":"cargo test"}}"#,
            r#"{"tool_name":"Bash","agent_id":"a1","tool_input":{"command":"cargo bench","run_in_background":true}}"#,
        ] {
            assert_eq!(hook(&c, input), "", "{input}");
        }
    }

    #[test]
    fn subagent_ttl_by_env() {
        let cases: &[(&[(&str, &str)], i64)] = &[
            (&[], 5 * 60_000),
            (
                &[("CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL", "1h")],
                3_600_000,
            ),
            (&[("ENABLE_PROMPT_CACHING_1H", "1")], 3_600_000),
            (
                &[
                    ("CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL", "5m"),
                    ("ENABLE_PROMPT_CACHING_1H", "1"),
                ],
                5 * 60_000,
            ),
        ];
        for (env, want) in cases {
            let get = |k: &str| {
                env.iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            };
            assert_eq!(crate::host::subagent_ttl(&get), *want, "{env:?}");
        }
    }

    fn ctx(home: &Path, rules: Option<&str>, host: Arc<Fake2>) -> Ctx {
        Ctx {
            gate: Gate::at(home.join("gate"), Fake::new(64 * GIB)),
            plugin: Plugin {
                home: home.to_path_buf(),
                rules_env: rules.map(String::from),
            },
            host,
            exe: "/opt/rush".into(),
            held: false,
            session: String::new(),
        }
    }

    fn hook(c: &Ctx, input: &str) -> String {
        let mut out = Vec::new();
        gate_hook(c, &mut input.as_bytes(), &mut out);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn run_args() {
        let s = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            gate_run_args(&s(&[
                "--name", "tsc", "--dir", "/x", "--", "bash", "-c", "tsc"
            ])),
            Ok(("tsc".into(), "/x".into(), s(&["bash", "-c", "tsc"])))
        );
        assert_eq!(
            gate_run_args(&s(&["go", "test"])),
            Ok((String::new(), String::new(), s(&["go", "test"])))
        );
        assert_eq!(gate_run_args(&s(&["--"])), Err("no command".into()));
        assert_eq!(gate_run_args(&s(&[])), Err("no command".into()));
        assert_eq!(
            gate_run_args(&s(&["-x", "go"])),
            Err("unknown flag -x".into())
        );
    }

    // A Bash call running a gated program comes back under rush gate run,
    // the rest of its input as it was; others get nothing.
    #[test]
    fn hook_wraps_gated_calls() {
        let home = tempfile::tempdir().unwrap();
        let host = Arc::new(Fake2::default());
        let c = ctx(home.path(), Some("tsc"), host.clone());
        let out = hook(
            &c,
            r#"{"tool_name":"Bash","tool_use_id":"toolu_1","cwd":"/w","tool_input":{"command":"tsc -b","description":"a <b> & c","timeout":120000}}"#,
        );
        assert_eq!(
            out,
            r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","updatedInput":{"command":"'/opt/rush' gate run --name 'tsc' --dir '/w' -- bash -c 'tsc -b'","description":"a <b> & c","timeout":120000}}}"#
                .to_string()
                + "\n"
        );
        let logged = host.logged.lock().unwrap();
        assert_eq!(logged[0].1, "hook-rewrote");
        assert_eq!(logged[0].2["why"], "it runs tsc, which the gate shares out");
        drop(logged);
        for input in [
            r#"{"tool_name":"Bash","tool_input":{"command":"ls"}}"#,
            r#"{"tool_name":"Read","tool_input":{"command":"tsc"}}"#,
            r#"{"tool_name":"Bash"}"#,
            "not json",
            r#"{"tool_name":"Bash","tool_input":{"command":"tsc --watch"}}"#,
        ] {
            assert_eq!(hook(&c, input), "", "{input}");
        }
        let off = ctx(home.path(), None, host.clone());
        assert_eq!(
            hook(
                &off,
                r#"{"tool_name":"Bash","tool_input":{"command":"tsc -b"}}"#
            ),
            ""
        );
    }

    // Codex's hook input, as codex-cli 0.169.0 sends it, read as it is:
    // in a session rush runs, a rewrite says allow beside it (Codex keeps
    // updatedInput only then); outside rush, refusals alone.
    #[test]
    fn hook_answers_codex() {
        let home = tempfile::tempdir().unwrap();
        let host = Arc::new(Fake2::default());
        let input = |command: &str| {
            json!({"session_id": "01a1dbb7", "turn_id": "01a1dbb7-1974", "transcript_path": "/h/sessions/rollout.jsonl",
                "cwd": "/w", "hook_event_name": "PreToolUse", "model": "gpt-6-luna", "permission_mode": "default",
                "tool_name": "Bash", "tool_input": {"command": command}, "tool_use_id": "exec-0510da47"})
            .to_string()
        };
        let codex = |c: &Ctx, input: &str| {
            let mut out = Vec::new();
            gate_hook_codex(c, &mut input.as_bytes(), &mut out);
            String::from_utf8(out).unwrap()
        };
        let deny = r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"search the project, not the disk"}}"#.to_string() + "\n";
        let refusing = Arc::new(Fake2 {
            refuse: "search the project, not the disk".into(),
            ..Fake2::default()
        });
        let at = |host: &Arc<Fake2>, session: &str| {
            let mut c = ctx(home.path(), Some("tsc"), host.clone());
            c.session = session.into();
            c
        };
        let (ours, outside) = (at(&host, "6a"), at(&host, ""));
        let (ours_refusing, outside_refusing) = (at(&refusing, "6a"), at(&refusing, ""));
        for (c, command, want) in [
            (
                &ours,
                "tsc -b",
                r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","updatedInput":{"command":"'/opt/rush' gate run --name 'tsc' --dir '/w' -- bash -c 'tsc -b'"}}}"#.to_string() + "\n",
            ),
            (&ours, "ls", String::new()),
            (&outside, "tsc -b", String::new()),
            (&ours_refusing, "grep -r x /", deny.clone()),
            (&outside_refusing, "grep -r x /", deny.clone()),
        ] {
            assert_eq!(codex(c, &input(command)), want, "{command} in {:?}", c.session);
        }
        // Claude Code's answer stays its own: no allow.
        assert!(!hook(&ours, &input("tsc -b")).contains("permissionDecision"));
    }

    // The runaway guard: a new subagent or workflow is denied with why
    // while guard.json says so and isn't stale; anything else goes on.
    #[test]
    fn hook_denies_spawns_the_guard_refuses() {
        let home = tempfile::tempdir().unwrap();
        let c = ctx(home.path(), None, Arc::new(Fake2::default()));
        let spawn = r#"{"tool_name":"Agent","tool_input":{"description":"x"}}"#;
        assert_eq!(hook(&c, spawn), "", "no guard.json: it goes");
        let now = rush_core::time::now();
        let write = |until: i64| {
            std::fs::write(
                home.path().join("guard.json"),
                format!(r#"{{"refuse":"you're away","until":{until}}}"#),
            )
            .unwrap()
        };
        write(now + 60_000);
        for tool in ["Agent", "Task", "Workflow"] {
            let out = hook(&c, &spawn.replace("Agent", tool));
            assert!(
                out.contains(r#""permissionDecision":"deny""#),
                "{tool}: {out}"
            );
            assert!(
                out.contains("The user's runaway guard is pausing new agents: you're away."),
                "{out}"
            );
        }
        assert_eq!(hook(&c, r#"{"tool_name":"Read","tool_input":{}}"#), "");
        write(now - 1);
        assert_eq!(hook(&c, spawn), "", "stale: it goes");
    }

    // A tripped account refuses only its own sessions' new agents, and
    // says so plainly.
    #[test]
    fn hook_denies_spawns_for_a_session_on_a_tripped_account() {
        let home = tempfile::tempdir().unwrap();
        let mut c = ctx(home.path(), None, Arc::new(Fake2::default()));
        let spawn = r#"{"tool_name":"Agent","tool_input":{"description":"x"}}"#;
        let until = rush_core::time::now() + 60_000;
        std::fs::write(
            home.path().join("guard.json"),
            format!(
                r#"{{"refuse":"","sessions":{{"s1":"the account (alex) is past its pace"}},"until":{until}}}"#
            ),
        )
        .unwrap();
        c.session = "s1".into();
        let out = hook(&c, spawn);
        assert!(out.contains(r#""permissionDecision":"deny""#), "{out}");
        assert!(out.contains("without starting any new agents"), "{out}");
        c.session = "s2".into();
        assert_eq!(hook(&c, spawn), "", "another session goes");
        c.session = String::new();
        assert_eq!(hook(&c, spawn), "", "no session: only a refusal for all");
    }

    // searchguard_test.go: a refused search is denied, with why.
    #[test]
    fn hook_denies_what_search_guard_refuses() {
        let home = tempfile::tempdir().unwrap();
        let host = Arc::new(Fake2 {
            refuse: "search the project, not the disk".into(),
            ..Fake2::default()
        });
        let c = ctx(home.path(), None, host);
        assert_eq!(
            hook(&c, r#"{"tool_name":"Bash","tool_input":{"command":"grep -r x /"}}"#),
            r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"search the project, not the disk"}}"#
                .to_string()
                + "\n"
        );
    }

    // The context guard answers first, and its log says why; a hook after
    // a call is never the gate's to rewrite.
    #[test]
    fn hook_asks_the_context_guard_first() {
        let home = tempfile::tempdir().unwrap();
        let deny = json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "deny",
                          "permissionDecisionReason": "read it already"}});
        let host = Arc::new(Fake2 {
            context: Some((deny, "hook-denied")),
            ..Fake2::default()
        });
        let c = ctx(home.path(), Some("tsc"), host.clone());
        assert_eq!(
            hook(
                &c,
                r#"{"hook_event_name":"PreToolUse","tool_name":"Read","tool_input":{"file_path":"/w/a"}}"#
            ),
            r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"read it already"}}"#
                .to_string()
                + "\n"
        );
        {
            let logged = host.logged.lock().unwrap();
            assert_eq!(logged.len(), 1);
            assert_eq!(logged[0].1, "hook-denied");
            assert_eq!(logged[0].2["why"], json!("it said so"));
        }
        // Saying nothing, it leaves the call to the gate, before the call
        // only.
        let c = ctx(home.path(), Some("tsc"), Arc::new(Fake2::default()));
        let post = r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","tool_input":{"command":"tsc -b"},"tool_response":{"stdout":""}}"#;
        assert_eq!(hook(&c, post), "");
        assert!(
            hook(&c, &post.replace("PostToolUse", "PreToolUse")).contains("gate run --name 'tsc'"),
            "the gate still wraps before the call"
        );
        // An answer with nothing to print or log: nothing.
        let silent = Arc::new(Fake2 {
            context: Some((Value::Null, "")),
            ..Fake2::default()
        });
        let c = ctx(home.path(), Some("tsc"), silent.clone());
        assert_eq!(
            hook(&c, &post.replace("PostToolUse", "PostToolUseFailure")),
            ""
        );
        assert!(silent.logged.lock().unwrap().is_empty());
    }

    // scripthook_test.go TestScriptHook: a Bash call of more than three
    // commands over more than one line comes back as a script run, its
    // command kept as the script; a short one goes as it is.
    #[test]
    fn hook_runs_long_calls_as_scripts() {
        if rush_sys::script::bash().is_none() {
            return; // no bash 4 or later
        }
        let home = tempfile::tempdir().unwrap();
        rush_state::set_thread_dir(Some(home.path().to_path_buf()));
        let c = ctx(home.path(), None, Arc::new(Fake2::default()));
        let out = hook(
            &c,
            r#"{"tool_name":"Bash","tool_use_id":"toolu_1","tool_input":{"command":"a && b\nc && d","description":"x"}}"#,
        );
        assert!(
            out.contains(r#""updatedInput""#)
                && out.contains("rush-script")
                && out.contains(r#""description":"x""#),
            "{out}"
        );
        assert_eq!(
            std::fs::read_to_string(home.path().join("scripts/toolu_1.sh")).unwrap(),
            "a && b\nc && d\n"
        );
        for cmd in ["go test ./...", "a && b && c && d"] {
            let input = format!(
                r#"{{"tool_name":"Bash","tool_use_id":"toolu_2","tool_input":{{"command":"{cmd}"}}}}"#
            );
            assert_eq!(hook(&c, &input), "", "{cmd}");
        }
        rush_state::set_thread_dir(None);
    }

    #[test]
    fn status_says_whats_going() {
        let home = tempfile::tempdir().unwrap();
        let host = Arc::new(Fake2::default());
        let c = ctx(home.path(), None, host.clone());
        let mut out = Vec::new();
        gate_status(&c, &mut out);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "The gate is off: \"rush plugin on gate\" turns it on.\n\n\
             Memory: 64.0 GiB available of 64.0 GiB, 9.6 GiB kept free; pressure unknown.\n\n\
             Nothing running or waiting.\n"
        );
        let c = ctx(home.path(), Some("tsc=6G/45m"), host);
        let run = c
            .gate
            .acquire(
                &Cancel::new(),
                Ask {
                    name: "tsc".into(),
                    rule: crate::rules::Rule {
                        memory: 6 * GIB,
                        limit: Duration::from_secs(2700),
                    },
                    session: "s1".into(),
                    reserve: 0.15,
                    ..Ask::default()
                },
                None,
            )
            .unwrap();
        let mut out = Vec::new();
        gate_status(&c, &mut out);
        let s = String::from_utf8(out).unwrap();
        assert!(
            s.starts_with(
                "tsc            expects 6.0 GiB; stopped past 45m0s, or holding 18.0 GiB\n"
            ),
            "{s}"
        );
        assert!(
            s.contains(
                "\nRunning\n  tsc          Fix the build                  0s  nice 0       0 MiB\n"
            ),
            "{s}"
        );
        run.release();
    }

    // A gated run gets in, runs, and its exit code is rush gate's: 128
    // and the signal for one a signal ended. Its place is freed after.
    #[test]
    fn run_gates_and_gives_the_exit_code() {
        let home = tempfile::tempdir().unwrap();
        let host = Arc::new(Fake2::default());
        let c = ctx(home.path(), Some("sh"), host.clone());
        let path = std::env::var("PATH").unwrap_or_default();
        let argv = |s: &str| vec!["sh".to_string(), "-c".into(), s.to_string()];
        assert_eq!(gate_run(&c, &path, "", &argv("exit 3")), 3);
        assert_eq!(gate_run(&c, &path, "sh", &argv("kill -TERM $$")), 143);
        assert!(c.gate.tickets().is_empty(), "a run kept its place");
        let logged = host.logged.lock().unwrap();
        let kinds: Vec<&str> = logged.iter().map(|(_, k, _)| k.as_str()).collect();
        assert_eq!(kinds, ["gate-admitted", "gate-admitted"]);
        assert!(logged[0].2["agent"].as_str().unwrap().starts_with("pid "));
        assert_eq!(
            gate_run(&c, &path, "", &["no-such-program-here".to_string()]),
            127
        );
    }

    // Rust-only: inside a held run nothing is gated, so nothing waits,
    // however loaded the machine is.
    #[test]
    fn a_run_inside_a_held_one_is_not_gated() {
        let home = tempfile::tempdir().unwrap();
        let mut c = ctx(home.path(), Some("cargo"), Arc::new(Fake2::default()));
        let argv = ["cargo", "build"].map(String::from);
        assert!(gated_rule(&c, "cargo", &argv).is_some());
        c.held = true;
        assert!(gated_rule(&c, "cargo", &argv).is_none());
    }

    // The node preload's holder answers free for a script the gate
    // doesn't queue, and for arguments it can't read.
    #[test]
    fn hold_frees_what_isnt_gated() {
        let home = tempfile::tempdir().unwrap();
        let c = ctx(home.path(), Some("tsc"), Arc::new(Fake2::default()));
        let ready = home.path().join("ready");
        let r = ready.to_string_lossy().into_owned();
        let me = std::process::id().to_string();
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            gate_hold(
                &c,
                &args(&[
                    "--ready",
                    &r,
                    "--pid",
                    &me,
                    "--dir",
                    "/w",
                    "--",
                    "/bin/node",
                    "/r/src/main.js"
                ])
            ),
            0
        );
        assert_eq!(std::fs::read_to_string(&ready).unwrap(), "free\n");
        assert!(!home.path().join("ready.beat").exists());
        std::fs::remove_file(&ready).unwrap();
        assert_eq!(gate_hold(&c, &args(&["--ready", &r, "--pid", "0"])), 2);
        assert_eq!(std::fs::read_to_string(&ready).unwrap(), "free\n");
        assert_eq!(gate_hold(&c, &args(&["--nope", "x"])), 2);
    }

    #[test]
    fn helpers_as_go_has_them() {
        assert_eq!(
            without_dir("/a/bin:/g/bin/:/usr/bin::/g//bin", Path::new("/g/bin")),
            "/a/bin:/usr/bin"
        );
        assert_eq!(short("abcdef", 4), "abc…");
        assert_eq!(short("abc", 4), "abc");
        assert_eq!(clip_text(&"x".repeat(301)).chars().count(), 301);
        assert_eq!(
            look_path("no-such-program-here", "/nonexistent").unwrap_err(),
            r#"exec: "no-such-program-here": executable file not found in $PATH"#
        );
        assert!(look_path("sh", "/nonexistent:/bin").is_ok());
        // A folder on PATH that's relative is refused, as Go's ErrDot.
        let up = "../".repeat(64) + "bin";
        assert_eq!(
            look_path("sh", &up).unwrap_err(),
            r#"exec: "sh": cannot run executable found relative to current directory"#
        );
        assert_eq!(look_path_in("sh", &up), None);
        assert_eq!(
            go_errno(&io::Error::from_raw_os_error(libc::EACCES)),
            "permission denied"
        );
        let mut w = Vec::new();
        tell_wait(
            &mut w,
            "tsc",
            &Wait {
                ahead: 2,
                running: 3,
                need: 0,
                room: 0,
                held: false,
                turn: None,
            },
        );
        tell_wait(
            &mut w,
            "go",
            &Wait {
                ahead: 0,
                running: 1,
                need: 2 * GIB,
                room: GIB,
                held: false,
                turn: None,
            },
        );
        // Rust-only: one that would start ahead of the first but may not.
        tell_wait(
            &mut w,
            "eslint",
            &Wait {
                ahead: 1,
                running: 1,
                need: GIB,
                room: 2 * GIB,
                held: true,
                turn: None,
            },
        );
        // Rust-only: one waiting for the CPU.
        tell_wait(
            &mut w,
            "cargo",
            &Wait {
                turn: Some(crate::gate::Turn {
                    load: 23,
                    cores: 10,
                    behind: "cargo build, tsc".into(),
                    within: Duration::from_secs(80),
                }),
                ..Wait::default()
            },
        );
        assert_eq!(
            String::from_utf8(w).unwrap(),
            "rush gate: tsc waiting its turn: 2 ahead, the agents running least first (3 running)…\n\
             rush gate: go waiting for memory: it needs 2.0 GiB, there's 1.0 GiB past what's kept free (1 running)…\n\
             rush gate: eslint waiting its turn: 1 ahead; it would fit (it needs 1.0 GiB, there's 2.0 GiB past what's kept free), \
             but the run first in line has waited over 2m0s, so nothing more starts ahead of it (1 running)…\n\
             rush gate: cargo waiting its turn for the CPU: load 23 on 10 cores, behind cargo build, tsc; it starts within 1m20s at the latest…\n"
        );
    }
}
