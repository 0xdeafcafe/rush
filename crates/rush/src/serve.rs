//! `rush serve`, `rush remote …` and `rush session --on NAME …`: this
//! machine's sessions to the iPhone app and to rush elsewhere, the other
//! machines this one shows, and the session commands run on one of them.
//! After Go's cmd/rush/serve.go (remoteUsage :23, serveCmd :38,
//! remoteCmd :74, remoteSessionCmd :129, remoteWatch :287) and
//! session.go's startSession (:269) as serve starts sessions with it.

use std::io::{BufRead, BufReader, Read, Write};

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use rush_core::adapter::Registry;
use rush_host::BinStamp;
use rush_remote::others::Other;
use rush_remote::{Ctx, Peer, Server, Session, StartRequest, load_config, token};

use crate::flags::Flags;
use serde_json::{Value, json};

pub const REMOTE_USAGE: &str = "rush serve [--listen ADDR]
        serve this machine's sessions to the iPhone app and to rush elsewhere;
        127.0.0.1:7878 unless remote.json or --listen says. See docs/remote.md.
  rush remote token                    this machine's serve token
  rush remote connect LINK             add another machine by the link its Pair a device shows, and
                                       show its agents here
  rush remote add NAME URL TOKEN       the same with its serve token; - reads the token from stdin,
                                       where ps and the shell's history don't see it
  rush remote attach NAME              keep NAME's sessions in this machine's rush (list, view, send,
                                       answer, stop) until it ends; start them with rush session --on NAME start
  rush remote remove NAME
  rush remote list
  rush remote apns [KEY.p8 TEAM | off]  notify iPhones paired here, with the push key of the Apple
                                       developer account their app is from; nothing about a session
                                       is told to Apple
  rush remote oidc                     your own sign-in provider (OpenID Connect), if you run one, in
                                       place of pairing codes to this machine: ISSUER CLIENT_ID sets it,
                                       allow WHO and deny WHO say who's let in, off ends it
  rush session --on NAME list|info|start|send|interrupt|stop|watch …
        the session commands, run on machine NAME
";

/// Runs rush serve until it's interrupted.
pub fn serve_cmd(reg: &Registry, args: &[String]) -> Result<(), String> {
    let mut installed = Installed::at(rush_sys::selfexe::resolved().unwrap_or_default());
    let mut fs = Flags::new("serve", &["listen"], &[]);
    fs.parse(args)?;
    let mut cfg = load_config()?;
    if !fs.s("listen").is_empty() {
        cfg.listen = fs.s("listen");
    }
    rush_remote::config::keep_tokens();
    let tok = token()?;
    let push = rush_remote::push::Push::load(&cfg.origin)?;
    let mut srv = Server::new(cfg.clone(), tok, reg.clone());
    srv.push = Some(Arc::new(push));
    srv.live_peers = true;
    let r = reg.clone();
    srv.start = Some(Arc::new(move |q: &StartRequest| {
        crate::session::start_requested(&r, q)
    }));
    let ln = std::net::TcpListener::bind(&cfg.listen).map_err(|e| {
        format!(
            "listen tcp {}: bind: {}",
            cfg.listen,
            rush_plugin::gopath::errno_text(&e)
        )
    })?;
    let ctx = Ctx::new();
    rush_host::threads_later();
    rush_watch::stop::on_signals();
    let addr = ln.local_addr().map_err(|e| e.to_string())?;
    eprintln!(
        "rush serve: {} on http://{addr} (rush remote token shows the token)",
        cfg.name
    );
    let log: rush_remote::expose::Log = Arc::new(Mutex::new(std::io::stderr()));
    let srv = Arc::new(srv);
    let onto: Arc<OnceLock<PathBuf>> = Arc::default();
    {
        let (c, srv, onto) = (ctx.clone(), srv.clone(), onto.clone());
        rush_core::threads::spawn("serve-watch", 0, move || {
            while rush_watch::stop::sleep(LOOK_EVERY) {
                if let Some(exe) = installed.newer()
                    && !srv.ssh_in_use()
                {
                    let _ = onto.set(exe);
                    break;
                }
            }
            c.cancel();
        })
        .map_err(|e| e.to_string())?;
    }
    std::thread::spawn(keep_updated);
    std::thread::spawn(move_sessions);
    let sshd: rush_remote::expose::Up = {
        let (s, log) = (srv.clone(), log.clone());
        Arc::new(move |c: &Ctx| s.serve_ssh(c, &log))
    };
    srv.run(&ctx, ln, log, Some(sshd))?;
    match onto.get() {
        Some(exe) => Err(move_onto(exe)),
        None => Ok(()),
    }
}

/// How often serve looks whether a release is out, where it's to install
/// one by itself: GitHub is asked once an hour at most, by whichever rush.
const UPDATE_LOOK: Duration = Duration::from_secs(5 * 60);

/// How long serve leaves an update that failed before it tries again.
const UPDATE_AGAIN: Duration = Duration::from_secs(60 * 60);

/// Installs new releases by itself, where installUpdates is set: a machine
/// left on by itself has nobody to. serve moves onto what's installed as it
/// does whoever put it there. Rust-only.
fn keep_updated() {
    let starts = |exe: &Path| {
        rush_sys::selfexe::wait(exe, rush_sys::selfexe::SETTLE).map_err(|e| e.to_string())?;
        rush_sys::selfexe::starts(exe, STARTS_WITHIN)
    };
    let mut wait = UPDATE_LOOK;
    while rush_watch::stop::sleep(wait) {
        wait = UPDATE_LOOK;
        if !rush_state::Store::load().config.install_updates {
            continue;
        }
        match rush_update::install_by_itself(&crate::install::UpdateHost, &starts) {
            None => {}
            Some(Ok(l)) => {
                eprintln!("rush serve: installed rush {} by itself", l.short());
                return; // the serve that takes over looks for the next
            }
            Some(Err(e)) => {
                eprintln!("rush serve: update failed: {e}");
                wait = UPDATE_AGAIN;
            }
        }
    }
}

/// How often serve asks sessions on an older rush to move, until none is.
const MOVE_EVERY: Duration = Duration::from_secs(60);

/// Moves the sessions still on an older rush onto the installed one while
/// no rush is open to: the open one that leads does otherwise
/// (updates.rs's watch_hosts), and a server may have none for weeks. Each
/// moves in place, its agent running on. Rust-only.
fn move_sessions() {
    if rush_ui::lead::follow_env() {
        return;
    }
    let mut l = rush_host::client::Lister::default();
    while rush_watch::stop::sleep(MOVE_EVERY) {
        let led = rush_state::instances::led();
        if all_moved(led, || l.sweep(BinStamp::exe(), true)) {
            return; // the serve on the next rush looks again
        }
    }
}

/// Whether every session that can move is on the installed rush, having
/// asked those that aren't, unless a rush that's open does (led).
fn all_moved(led: bool, sweep: impl FnOnce() -> (usize, usize, usize, usize)) -> bool {
    if led {
        return false;
    }
    let (stale, _, failed, _) = sweep();
    stale <= failed
}

/// How often serve looks whether another rush was installed over its own.
const LOOK_EVERY: Duration = Duration::from_secs(30);

/// How long another rush has to answer --version: nobody waits on it.
const STARTS_WITHIN: Duration = Duration::from_secs(60);

/// The rush serve runs as, as a file: once another is put there (an
/// update, a build), serve moves onto it by itself, so what it answers is never
/// older than the rush installed. Rust-only: Go's serve ran on until it was
/// restarted.
struct Installed {
    /// Found as serve starts: once replaced, Linux no longer names it.
    exe: PathBuf,
    was: BinStamp,
    /// One that didn't start, said once.
    bad: BinStamp,
}

impl Installed {
    fn at(exe: PathBuf) -> Installed {
        Installed {
            was: BinStamp::of(&exe),
            exe,
            bad: BinStamp::default(),
        }
    }

    /// The rush there now, when it's another one, whole, and starts. One
    /// that doesn't is asked again at the next look.
    fn newer(&mut self) -> Option<PathBuf> {
        let now = BinStamp::of(&self.exe);
        if self.was.is_zero() || now.is_zero() || now == self.was {
            return None;
        }
        rush_sys::selfexe::wait(&self.exe, rush_sys::selfexe::SETTLE).ok()?;
        match rush_sys::selfexe::starts(&self.exe, STARTS_WITHIN) {
            Ok(()) => Some(self.exe.clone()),
            Err(e) => {
                if self.bad != now {
                    eprintln!(
                        "rush serve: the installed rush doesn't start, so this one stays: {e}"
                    );
                    self.bad = now;
                }
                None
            }
        }
    }
}

/// The rush at exe in this one's place, in the same process, started as
/// this one was. It returns only when that couldn't be done, with why; the
/// system then starts serve again (Remote mode).
fn move_onto(exe: &Path) -> String {
    use std::os::unix::process::CommandExt;
    let mut f = serde_json::Map::new();
    f.insert("exe".into(), exe.to_string_lossy().into_owned().into());
    rush_events::log("serve-moving", f);
    rush_events::flush();
    eprintln!("rush serve: another rush was installed; moving onto it");
    let mut args = std::env::args_os();
    let mut cmd = std::process::Command::new(exe);
    if let Some(argv0) = args.next() {
        cmd.arg0(argv0);
    }
    let err = cmd.args(args).exec(); // only returns if it failed
    format!("couldn't start the installed rush: {err}")
}

/// rush remote token|list|connect|add|attach|remove.
pub fn remote_cmd(args: &[String], stdout: &mut dyn Write) -> Result<(), String> {
    let cfg = load_config()?;
    let sub = args.first().map_or("", String::as_str);
    match (sub, args.len()) {
        ("token", n) => {
            let t = if n == 2 && args[1] == "new" {
                rush_remote::config::renew_token()
            } else {
                token()
            };
            let _ = writeln!(stdout, "{}", t.as_deref().unwrap_or(""));
            return t.map(|_| ());
        }
        ("list", _) => {
            for p in &cfg.peers {
                let _ = writeln!(stdout, "{}  {}", p.name, p.url);
            }
            return Ok(());
        }
        ("connect", 2) => {
            let (at, code) = rush_remote::connect::parse_link(&args[1]);
            let (name, left) = if code.is_empty() && rush_remote::oidc::has(&at) {
                by_provider(&at)?
            } else {
                rush_remote::connect::connect(&at, &code)?
            };
            let _ = writeln!(stdout, "connected to {name}");
            if left {
                let _ = writeln!(
                    stdout,
                    "its Devices still list this machine's earlier sign-in: unpair it there"
                );
            }
            return Ok(());
        }
        ("add", 4) => {
            let (name, u, mut tok) = (&args[1], args[2].trim_end_matches('/'), args[3].clone());
            if tok == "-" {
                tok.clear();
                std::io::stdin()
                    .read_line(&mut tok)
                    .map_err(|e| e.to_string())?;
                tok = tok.trim().to_string();
            }
            if let Some(why) = rush_remote::client::unsafe_url(u) {
                return Err(why);
            }
            if name.is_empty() || name.contains(['/', ' ']) {
                return Err("a machine's name has no spaces or slashes".into());
            }
            let mut p = Peer {
                name: name.clone(),
                url: u.into(),
                token: tok,
                ..Peer::default()
            };
            p.keep()?;
            let mut was = Vec::new();
            rush_remote::config::update_config(|c| {
                was.extend(c.peers.extract_if(.., |p| &p.name == name));
                c.peers.push(p);
            })?;
            for p in was {
                p.forget();
            }
            return Ok(());
        }
        ("oidc", _) => return oidc_cmd(&cfg, &args[1..], stdout),
        ("apns", _) => return apns_cmd(&args[1..], stdout),
        ("attach", 2) => {
            let Some(p) = cfg.peer(&args[1]) else {
                return Err(format!(
                    "no machine {:?}: rush remote add it first",
                    args[1]
                ));
            };
            let ctx = Ctx::new();
            rush_watch::stop::on_signals();
            {
                let c = ctx.clone();
                rush_core::threads::spawn("serve-signals", 0, move || {
                    while rush_watch::stop::sleep(Duration::from_secs(86_400)) {}
                    c.cancel();
                })
                .map_err(|e| e.to_string())?;
            }
            eprintln!(
                "rush remote attach: {}'s sessions are in rush here until this ends",
                p.name
            );
            let log: rush_remote::expose::Log = Arc::new(Mutex::new(std::io::stderr()));
            return rush_remote::attach::attach(&ctx, &p, &log);
        }
        ("remove", 2) => {
            if let Some(l) = rush_remote::connect::disconnect(&args[1])? {
                let _ = writeln!(stdout, "{l}");
            }
            return Ok(());
        }
        _ => {}
    }
    let _ = write!(stdout, "{REMOTE_USAGE}");
    Ok(())
}

/// Signs in at url with your own provider, in your browser on this machine.
fn by_provider(url: &str) -> Result<(String, bool), String> {
    let Some(asked) = rush_remote::oidc::start(url)? else {
        return Err("it needs the code Pair a device shows there".into());
    };
    eprintln!("sign in in a browser on this machine:\n{}", asked.page);
    if cfg!(target_os = "macos") {
        let _ = std::process::Command::new("open").arg(&asked.page).status();
    }
    let got = asked.wait(&Ctx::new())?;
    rush_remote::connect::connect_signed(url, got)
}

/// rush remote apns: the key this machine notifies iPhones with, from the
/// Apple developer account the app is published by.
fn apns_cmd(args: &[String], stdout: &mut dyn Write) -> Result<(), String> {
    use rush_remote::apns;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let said = match args[..] {
        [] => match apns::kept() {
            Some(k) => format!(
                "key {} of team {}: iPhones paired here are notified",
                k.id, k.team
            ),
            None => "no key: rush remote apns AuthKey_<ID>.p8 TEAM_ID sets one".into(),
        },
        ["off"] => {
            apns::forget()?;
            "off: this machine no longer notifies iPhones".into()
        }
        [file, team] => {
            let path = rush_state::expand_home(file);
            let text = std::fs::read_to_string(&path).map_err(|e| format!("{file}: {e}"))?;
            let name = std::path::Path::new(&path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let k = apns::key(&name, &text, team)?;
            apns::keep(&k)?;
            format!(
                "kept: iPhones paired here are notified with key {}. {file} isn't needed any more",
                k.id
            )
        }
        _ => return Err("usage: rush remote apns [AuthKey_<ID>.p8 TEAM_ID | off]".into()),
    };
    let _ = writeln!(stdout, "{said}");
    Ok(())
}

/// rush remote oidc: this machine's sign-in provider, and who it lets in.
fn oidc_cmd(
    cfg: &rush_remote::Config,
    args: &[String],
    stdout: &mut dyn Write,
) -> Result<(), String> {
    use rush_remote::config::update_config;
    use rush_remote::oidc::{Oidc, try_provider};
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let none = "no provider is set: rush remote oidc ISSUER CLIENT_ID";
    let now = match args[..] {
        [] => cfg.oidc.clone(),
        ["off"] => {
            update_config(|c| c.oidc = None)?;
            let _ = writeln!(
                stdout,
                "off: devices that signed in with it stay until you unpair them"
            );
            return Ok(());
        }
        ["allow" | "deny", who] => {
            // Made to remote.json as it is then: another's change stays.
            let (mut now, mut was) = (None, false);
            update_config(|c| {
                if let Some(o) = &mut c.oidc {
                    was = o.deny(who);
                    if args[0] == "allow" {
                        o.allow.push(who.into());
                    }
                }
                now.clone_from(&c.oidc);
            })?;
            if now.is_none() {
                return Err(none.into());
            }
            if args[0] == "deny" {
                if !was {
                    return Err(format!("{who} isn't on the list"));
                }
                let _ = writeln!(
                    stdout,
                    "their devices stay until you unpair them: Settings › Remote › Devices"
                );
            }
            now
        }
        [issuer, client] if issuer.contains("://") => {
            let at = rush_remote::expose::reached_at(cfg);
            if rush_remote::client::unsafe_url(&at).is_some() {
                return Err("no other machine can reach this one's rush over https yet: Settings › Remote sets that up, or \"origin\" in remote.json".into());
            }
            try_provider(issuer)?;
            let mut now = Oidc {
                issuer: issuer.into(),
                client_id: client.into(),
                at,
                allow: Vec::new(),
            };
            update_config(|c| {
                // Another provider's names aren't this one's.
                if let Some(o) = c.oidc.take().filter(|o| o.issuer == issuer) {
                    now.allow = o.allow;
                }
                c.oidc = Some(now.clone());
            })?;
            Some(now)
        }
        _ => {
            let _ = write!(stdout, "{REMOTE_USAGE}");
            return Ok(());
        }
    };
    let Some(o) = now else {
        let _ = writeln!(stdout, "{none}");
        return Ok(());
    };
    let _ = writeln!(
        stdout,
        "provider  {}\nclient    {}, a public one with PKCE and no secret\ncallback  {}, to add there\nlets in   {}",
        o.issuer,
        o.client_id,
        o.callback(),
        if o.allow.is_empty() {
            "nobody yet: rush remote oidc allow YOUR@EMAIL".into()
        } else {
            o.allow.join(", ")
        }
    );
    Ok(())
}

/// rush session --on NAME …: the session commands, run through that
/// machine's serve. Its exit status.
pub fn session_on(
    name: &str,
    args: &[String],
    stdin: &mut dyn Read,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
    let as_json = args
        .iter()
        .skip(1)
        .any(|a| a == "--json" || a == "--json=true");
    match remote_session(name, args, stdin, stdout) {
        Ok(()) => 0,
        Err(e) => {
            if as_json {
                let _ = writeln!(stdout, "{}", json!({ "error": e }));
            } else {
                let _ = writeln!(stderr, "rush: {}", rush_core::text::tame(&e));
            }
            1
        }
    }
}

/// A session as the session commands print it.
fn show(s: &Session, as_json: bool, stdout: &mut dyn Write) {
    if as_json {
        let _ = writeln!(stdout, "{}", serde_json::to_string(s).unwrap_or_default());
    } else {
        let l = format!("{}  {:<8} {}", s.info.id, s.info.state, s.info.name);
        let _ = writeln!(stdout, "{}", rush_core::text::tame(&l));
    }
}

fn remote_session(
    name: &str,
    args: &[String],
    stdin: &mut dyn Read,
    stdout: &mut dyn Write,
) -> Result<(), String> {
    let cfg = load_config()?;
    let Some(p) = cfg.peer(name) else {
        return Err(format!("no machine {name:?}: rush remote add it first"));
    };
    let Some(sub) = args.first() else {
        return Err(crate::session::USAGE.into());
    };
    let rest = &args[1..];
    let as_json = rest.iter().any(|a| a == "--json" || a == "--json=true");
    let call = |method: &str, path: &str, body: Option<Value>| -> Result<Vec<u8>, String> {
        let agent: ureq::Agent = rush_remote::client::agent_for(&p)?.build().into();
        let url = format!("{}{path}", p.url);
        let (by, auth) = p.sign()?;
        let res = if method == "POST" {
            let b = serde_json::to_vec(&body.unwrap_or(Value::Null)).unwrap_or_default();
            agent
                .post(&url)
                .header(by, &auth)
                .header("Content-Type", "application/json")
                .send(&b[..])
        } else {
            agent
                .get(&url)
                .header(by, &auth)
                .header("Content-Type", "application/json")
                .call()
        };
        let mut res = res.map_err(|e| e.to_string())?;
        let status = res.status().as_u16();
        let b = res
            .body_mut()
            .with_config()
            .limit(64 << 20)
            .read_to_vec()
            .unwrap_or_default();
        if status >= 300 {
            let e: rush_remote::server::ErrorBody = serde_json::from_slice(&b).unwrap_or_default();
            if !e.error.is_empty() {
                return Err(format!("{name}: {}", e.error));
            }
            return Err(format!(
                "{name}: {}",
                rush_remote::client::status_line(status)
            ));
        }
        Ok(b)
    };
    match sub.as_str() {
        "list" => {
            if rest.iter().any(|a| a == "--others" || a == "--others=true") {
                let b = call("GET", "/api/others", None)?;
                let list: Vec<Other> = serde_json::from_slice::<Option<Vec<Other>>>(&b)
                    .map_err(|e| e.to_string())?
                    .unwrap_or_default();
                if as_json {
                    let _ = writeln!(
                        stdout,
                        "{}",
                        serde_json::to_string(&list).unwrap_or_default()
                    );
                    return Ok(());
                }
                for o in list {
                    let state = if o.live { "running" } else { "past" };
                    let _ = writeln!(
                        stdout,
                        "{}  {:<8} {:<7} {}  {}",
                        o.session_id, o.agent, state, o.name, o.cwd
                    );
                }
                return Ok(());
            }
            let b = call("GET", "/api/sessions", None)?;
            let list: Vec<Session> = serde_json::from_slice::<Option<Vec<Session>>>(&b)
                .map_err(|e| e.to_string())?
                .unwrap_or_default();
            if as_json {
                let _ = writeln!(
                    stdout,
                    "{}",
                    serde_json::to_string(&list).unwrap_or_default()
                );
                return Ok(());
            }
            for s in &list {
                show(s, false, stdout);
            }
            Ok(())
        }
        "info" => {
            let mut fs = Flags::new("info", &[], &["json"]);
            let id = fs.id_and_flags(rest)?;
            let b = call("GET", "/api/sessions", None)?;
            let list: Vec<Session> = serde_json::from_slice::<Option<Vec<Session>>>(&b)
                .map_err(|e| e.to_string())?
                .unwrap_or_default();
            match list.iter().find(|s| s.info.id == id) {
                Some(s) => {
                    show(s, as_json, stdout);
                    Ok(())
                }
                None => Err(format!("session {id} not found")),
            }
        }
        "start" => {
            let mut fs = Flags::new(
                "start",
                &[
                    "cwd",
                    "agent",
                    "profile",
                    "name",
                    "model",
                    "effort",
                    "resume",
                    "prompt-file",
                ],
                &["json"],
            );
            fs.parse(rest)?;
            let mut r = StartRequest {
                cwd: fs.s("cwd"),
                agent: fs.s("agent"),
                profile: fs.s("profile"),
                name: fs.s("name"),
                model: fs.s("model"),
                effort: fs.s("effort"),
                resume: fs.s("resume"),
                ..StartRequest::default()
            };
            let pf = fs.s("prompt-file");
            if !pf.is_empty() {
                let b = if pf == "-" {
                    let mut b = Vec::new();
                    stdin.read_to_end(&mut b).map_err(|e| e.to_string())?;
                    b
                } else {
                    std::fs::read(&pf).map_err(|e| e.to_string())?
                };
                r.prompt = String::from_utf8_lossy(&b)
                    .trim_end_matches('\n')
                    .to_string();
            }
            let b = call(
                "POST",
                "/api/sessions",
                Some(serde_json::to_value(&r).unwrap_or_default()),
            )?;
            let s: Session = serde_json::from_slice(&b).map_err(|e| e.to_string())?;
            show(&s, as_json, stdout);
            Ok(())
        }
        "send" | "interrupt" | "stop" => {
            let mut fs = Flags::new(sub, &[], &["json", "now"]);
            let id = fs.id_and_flags(rest)?;
            let mut op = json!({ "op": sub });
            if sub == "send" {
                let mut b = Vec::new();
                stdin.read_to_end(&mut b).map_err(|e| e.to_string())?;
                op["text"] =
                    json!(String::from_utf8_lossy(&b).trim_end_matches([' ', '\t', '\r', '\n']));
                op["now"] = json!(fs.b("now"));
            }
            call("POST", &format!("/api/sessions/{id}/op"), Some(op)).map(|_| ())
        }
        "watch" => {
            let mut fs = Flags::new("watch", &[], &["json"]);
            let id = fs.id_and_flags(rest)?;
            remote_watch(&p, &id, as_json, stdout)
        }
        other => Err(format!("unknown session command {other:?}")),
    }
}

/// Prints a remote session's events as they come: each as a JSON line
/// with --json, else what's said.
fn remote_watch(p: &Peer, id: &str, as_json: bool, stdout: &mut dyn Write) -> Result<(), String> {
    let agent: ureq::Agent = rush_remote::client::agent_for(p)?.build().into();
    let (by, auth) = p.sign()?;
    let res = agent
        .get(&format!("{}/api/sessions/{id}/events", p.url))
        .header(by, &auth)
        .call()
        .map_err(|e| e.to_string())?;
    let status = res.status().as_u16();
    if status != 200 {
        return Err(format!(
            "{}: {}",
            p.name,
            rush_remote::client::status_line(status)
        ));
    }
    let r = BufReader::new(res.into_body().into_reader());
    for l in r.lines() {
        let l = l.map_err(|e| e.to_string())?;
        let Some(data) = l.strip_prefix("data: ") else {
            continue;
        };
        if as_json {
            let _ = writeln!(stdout, "{data}");
            continue;
        }
        let Ok(ev) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        // Go reads its fields in any case.
        let field = |v: &Value, k: &str| -> Value {
            v.as_object()
                .and_then(|m| {
                    m.iter()
                        .find(|(n, _)| n.eq_ignore_ascii_case(k))
                        .map(|(_, v)| v.clone())
                })
                .unwrap_or(Value::Null)
        };
        let e = field(&ev, "e");
        let text = |v: Value| v.as_str().unwrap_or_default().to_string();
        match text(field(&ev, "t")).as_str() {
            "message" => {
                let role = text(field(&e, "Role"));
                for pt in field(&e, "Parts").as_array().cloned().unwrap_or_default() {
                    let t = text(field(&pt, "Text"));
                    if field(&pt, "Kind").as_i64().unwrap_or(0) == 0 && !t.is_empty() {
                        let _ = writeln!(stdout, "{role}: {t}");
                    }
                }
            }
            "turn_end" => {
                let _ = writeln!(
                    stdout,
                    "— turn {} {}",
                    text(field(&e, "Reason")),
                    text(field(&e, "Err"))
                );
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    /// serve moves sessions only while no open rush does, and until none is
    /// left that can.
    #[test]
    fn sessions_are_moved_while_no_rush_is_open() {
        assert!(!all_moved(true, || panic!("the open rush does it")));
        for (stale, failed, want) in [(2, 0, false), (1, 1, true), (0, 0, true)] {
            assert_eq!(
                all_moved(false, || (stale, 1, failed, 0)),
                want,
                "{stale} {failed}"
            );
        }
    }

    /// Serve moves onto another rush put in its place, once it starts.
    #[test]
    fn a_rush_installed_over_serves_is_seen() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join("rush");
        // Put there whole, by a rename, as an install does; dated, so two
        // are never the same.
        let put = |script: &str, secs: u64| {
            let new = d.path().join("new");
            std::fs::write(&new, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).unwrap();
            let at = std::time::UNIX_EPOCH + Duration::from_secs(1_790_000_000 + secs);
            let f = std::fs::File::options().write(true).open(&new).unwrap();
            f.set_modified(at).unwrap();
            drop(f);
            std::fs::rename(&new, &exe).unwrap();
        };
        put("exit 0", 0);
        let mut i = Installed::at(exe.clone());
        assert_eq!(i.newer(), None, "its own");
        put("exit 3", 10);
        assert_eq!(i.newer(), None, "one that doesn't start");
        std::fs::remove_file(&exe).unwrap();
        assert_eq!(i.newer(), None, "gone for a moment");
        put("exit 0", 20);
        assert_eq!(i.newer(), Some(exe));
    }

    #[test]
    fn remote_list_add_remove() {
        let mut out = Vec::new();
        remote_cmd(&s(&["add", "box", "https://box:7878/", "tok"]), &mut out).unwrap();
        remote_cmd(&s(&["list"]), &mut out).unwrap();
        assert_eq!(String::from_utf8_lossy(&out), "box  https://box:7878\n");
        assert!(remote_cmd(&s(&["add", "b x", "http://x", "t"]), &mut out).is_err());
        for url in ["ftp://x", "http://box:7878"] {
            assert!(remote_cmd(&s(&["add", "x", url, "t"]), &mut out).is_err());
        }
        remote_cmd(&s(&["remove", "box"]), &mut out).unwrap();
        out.clear();
        remote_cmd(&s(&["list"]), &mut out).unwrap();
        assert!(out.is_empty());
        remote_cmd(&s(&[]), &mut out).unwrap();
        assert_eq!(String::from_utf8_lossy(&out), REMOTE_USAGE);
        // The token is made once and kept.
        let mut a = Vec::new();
        remote_cmd(&s(&["token"]), &mut a).unwrap();
        let mut b = Vec::new();
        remote_cmd(&s(&["token"]), &mut b).unwrap();
        assert_eq!(a, b);
        assert_eq!(String::from_utf8_lossy(&a).trim().len(), 64);
    }
}
