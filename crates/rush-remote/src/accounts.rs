//! The accounts sessions run on, for the web app: which there are, how
//! full each is, switching between them, signing in to another and
//! forgetting one. What the terminal's Accounts does (rush-ui-accounts
//! logins.rs, keys.rs, signin.rs), over HTTP. Rust-only.
//!
//! No credential ever leaves the machine: a sign-in runs here as the
//! agent's own program, the browser is given only the link it printed, and
//! what's sent back is the code that page shows.

use std::io::{Read, Write};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use rush_core::adapter::{Account, AdapterRef, Profile};
use rush_core::usage::{self, Window};
use rush_state::vault::LoginKeeper;
use rush_state::{Config, SignIn, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::config::{hex, rand_bytes};
use crate::expose::fields;
use crate::http::{Request, Response};
use crate::server::{Server, fail, read_json, write_json};

/// The agent whose logins rush keeps in its vault.
const CLAUDE: &str = "claude";

/// How long a sign-in may take before it's ended.
const SIGN_IN_FOR: Duration = Duration::from_secs(15 * 60);

/// Tells the sessions running on a login that another is in use: how many
/// carry on at once, and how many move once their turn ends.
pub type MovedFn = Arc<dyn Fn(&Config) -> (usize, usize) + Send + Sync>;

#[derive(Serialize)]
struct Limit {
    name: String,
    percent: f64,
    /// Milliseconds since 1970; 0 when the provider doesn't say.
    resets: i64,
}

#[derive(Serialize)]
struct Row {
    id: String,
    name: String,
    email: String,
    plan: String,
    current: bool,
    /// Why it can't be used now, as its last answer had it.
    problem: String,
    limits: Vec<Limit>,
}

fn limits(l: &[Window]) -> Vec<Limit> {
    l.iter()
        .map(|w| Limit {
            name: if w.name.is_empty() {
                w.label.clone()
            } else {
                w.name.clone()
            },
            percent: w.percent,
            resets: w.resets_at,
        })
        .collect()
}

/// Where an account's limits are kept (rush-ui-accounts rows.rs acct_key).
fn acct_key(kind: &str, id: &str) -> String {
    if kind == "copilot" {
        return format!("copilot:gh:{id}");
    }
    format!("{kind}:{id}")
}

fn account(s: &SignIn) -> Account {
    Account {
        kind: s.kind.as_str().into(),
        id: s.id.clone(),
        key: acct_key(&s.kind, &s.id),
        name: s.name.clone(),
        email: s.email.clone(),
        plan: s.plan.clone(),
        ..Account::default()
    }
}

/// Why the account's last answer was a refusal; "" when it wasn't.
fn refused(kind: &str, id: &str) -> String {
    let all = rush_state::health::load();
    all.get(&rush_state::health::key(kind, id))
        .filter(|e| e.state() == rush_state::health::State::Failing)
        .map(|e| e.error.clone())
        .unwrap_or_default()
}

/// A sign-in under way.
pub(crate) struct Run {
    id: String,
    pid: u32,
    stdin: Mutex<Option<ChildStdin>>,
    said: Mutex<Said>,
}

#[derive(Default)]
struct Said {
    out: String,
    /// How it ended: the account's name, or why not.
    done: Option<Result<String, String>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Run {
    /// Stops it and what it started.
    fn kill(&self) {
        if lock(&self.said).done.is_none() {
            // It only signals; a group gone already is fine.
            let _ = rush_sys::proc::kill_group(self.pid as i32, libc::SIGTERM);
        }
    }

    fn show(&self) -> Value {
        let s = lock(&self.said);
        let out = plain(&s.out);
        let (done, err) = match &s.done {
            Some(Ok(n)) => (n.as_str(), ""),
            Some(Err(e)) => ("", e.as_str()),
            None => ("", ""),
        };
        json!({
            "id": self.id,
            "url": first_url(&s.out),
            "asks": out.to_lowercase().contains("paste code"),
            "code": device_code(&out),
            "ended": s.done.is_some(),
            "name": done,
            "error": err,
        })
    }
}

/// Text with a terminal's colours and links taken out.
fn plain(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('[') => {
                for c in it.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(c) = it.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' {
                        it.next();
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// The first https link in out (rush-ui-accounts signin.rs first_url).
fn first_url(out: &str) -> &str {
    let Some(i) = out.find("https://") else {
        return "";
    };
    let u = &out[i..];
    let end = u
        .find(|c: char| c.is_whitespace() || c.is_control() || "\"'<>".contains(c))
        .unwrap_or(u.len());
    &u[..end]
}

/// The one-time code a program asks you to type at its page, as Codex and
/// gh print it: "ABCD-12345". "" when there's none.
fn device_code(out: &str) -> &str {
    out.split_whitespace()
        .find(|w| {
            w.split_once('-').is_some_and(|(a, b)| {
                [a, b].iter().all(|p| {
                    (4..=6).contains(&p.len())
                        && p.bytes()
                            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                })
            })
        })
        .unwrap_or("")
}

/// What's left once a sign-in's program has ended well: whose it is.
type Finish = Box<dyn FnOnce() -> Result<String, String> + Send>;

#[derive(Deserialize, Default)]
#[serde(default)]
struct Pick {
    kind: String,
    id: String,
    name: String,
}

impl Server {
    fn agent(&self, kind: &str) -> Option<AdapterRef> {
        rush_host::kind::installed(&self.reg)
            .into_iter()
            .find(|a| a.kind().as_str() == kind)
    }

    fn home_of(&self, a: &AdapterRef, c: &Config) -> Option<Profile> {
        if a.kind().as_str() == CLAUDE {
            let f = c.active_account();
            return Some(Profile {
                kind: CLAUDE.into(),
                name: f.name,
                dir: f.config_dir,
            });
        }
        self.reg.profiles_of(a).into_iter().next()
    }

    /// The vault's keeper, for the agent whose logins it has.
    fn keeper(&self, kind: &str) -> Option<&Arc<dyn LoginKeeper>> {
        self.logins.as_ref().filter(|_| kind == CLAUDE)
    }

    /// Each agent whose accounts can be switched, with them.
    pub(crate) fn accounts(&self) -> Response {
        let c = Store::load().config;
        let dir = rush_state::dir();
        let quotas = usage::load(&dir.join("quotas.json"));
        let mut out = Vec::new();
        for a in rush_host::kind::installed(&self.reg) {
            let (kind, name) = (a.kind().0, a.name());
            let Some(acc) = a.accounts() else { continue };
            let Some(p) = self.home_of(&a, &c) else {
                continue;
            };
            let now = acc.current(&p).map(|x| x.id).unwrap_or_default();
            let mut rows: Vec<Row> = if self.keeper(&kind).is_some() {
                let read = a
                    .plan_reader()
                    .map(|r| r.readings(&dir.join("usage.json").to_string_lossy()))
                    .unwrap_or_default();
                c.logins
                    .iter()
                    .map(|l| {
                        let u = read.get(&l.usage_key()).cloned().unwrap_or_default();
                        let bad = refused(&kind, &l.id);
                        Row {
                            id: l.id.clone(),
                            name: l.name.clone(),
                            email: l.email.clone(),
                            plan: u.plan,
                            current: l.id == now,
                            problem: if bad.is_empty() { u.problem } else { bad },
                            limits: limits(&u.windows),
                        }
                    })
                    .collect()
            } else {
                c.sign_ins_of(&kind)
                    .iter()
                    .map(|s| {
                        let q = quotas
                            .get(&acct_key(&kind, &s.id))
                            .cloned()
                            .unwrap_or_default();
                        let bad = refused(&kind, &s.id);
                        Row {
                            id: s.id.clone(),
                            name: s.name.clone(),
                            email: s.email.clone(),
                            plan: s.plan.clone(),
                            current: s.id == now,
                            problem: if bad.is_empty() { q.problem } else { bad },
                            limits: limits(&q.windows),
                        }
                    })
                    .collect()
            };
            rows.sort_by_key(|r| !r.current);
            out.push(json!({"kind": kind, "name": name, "accounts": rows}));
        }
        write_json(&out)
    }

    /// Has new sessions run on another account; Claude Code's running ones
    /// move to it too.
    pub(crate) fn use_account(&self, r: &Request) -> Response {
        let q = match read_json::<Pick>(r, 4 << 10) {
            Ok(q) => q,
            Err(e) => return fail(400, &e),
        };
        let mut st = Store::load();
        let Some(a) = self.agent(&q.kind) else {
            return fail(404, "no such agent on this machine");
        };
        if let Some(k) = self.keeper(&q.kind) {
            // The sign-in in use is kept first, so it can be switched back to.
            let found = k.find_logins(&st.config);
            let mut news = false;
            for f in found.found {
                let name = if f.name.is_empty() {
                    f.login.email.clone()
                } else {
                    f.name
                };
                news |= st.config.note_login(f.login, &name);
            }
            if news && let Err(e) = st.save_config() {
                return fail(500, &e.to_string());
            }
            let Some(l) = st.config.logins.iter().find(|l| l.id == q.id).cloned() else {
                return fail(404, "no such account on this machine");
            };
            let mut f = json!({"to": l.name, "why": "picked in the web app", "move": true});
            if let Err(e) = k.use_login(&st.config, &l) {
                f["err"] = json!(e.to_string());
                rush_events::log("login-switch", fields(f));
                return fail(409, &format!("couldn't switch to {}: {e}", l.name));
            }
            // Before any session starts on it, as the terminal does.
            let bad = k.ready_login(&st.config).err();
            if let Some(e) = &bad {
                f["renewErr"] = json!(e);
            }
            let (resumed, waiting) = self.moved.as_ref().map_or((0, 0), |m| m(&st.config));
            f["resumed"] = json!(resumed);
            f["waiting"] = json!(waiting);
            rush_events::log("login-switch", fields(f));
            return write_json(&json!({
                "name": l.name, "resumed": resumed, "waiting": waiting,
                "problem": bad.unwrap_or_default(),
            }));
        }
        let (Some(acc), Some(p)) = (a.accounts(), self.home_of(&a, &st.config)) else {
            return fail(409, &format!("rush can't switch {}'s account", a.name()));
        };
        let kept = st.config.sign_ins_of(&q.kind);
        let Some(s) = kept.iter().find(|s| s.id == q.id) else {
            return fail(404, "no such account on this machine");
        };
        if let Err(e) = acc.switch(&p, &account(s)) {
            return fail(409, &format!("couldn't switch to {}: {e}", s.name));
        }
        if a.known().is_some() {
            // Which of its accounts the agent runs on is rush's to keep.
            st.config.using.insert(q.kind.clone(), q.id.clone());
            if let Err(e) = st.save_config() {
                return fail(500, &e.to_string());
            }
        }
        write_json(&json!({"name": s.name, "resumed": 0, "waiting": 0, "problem": ""}))
    }

    /// Drops an account's saved sign-in, never the one in use.
    pub(crate) fn forget_account(&self, r: &Request) -> Response {
        let q = match read_json::<Pick>(r, 4 << 10) {
            Ok(q) => q,
            Err(e) => return fail(400, &e),
        };
        let mut st = Store::load();
        let Some(a) = self.agent(&q.kind) else {
            return fail(404, "no such agent on this machine");
        };
        let now = self
            .home_of(&a, &st.config)
            .and_then(|p| Some(a.accounts()?.current(&p).ok()?.id));
        if now.as_deref() == Some(&q.id) {
            return fail(409, "switch to another account before removing this one");
        }
        let done = if let Some(k) = self.keeper(&q.kind) {
            if !st.config.logins.iter().any(|l| l.id == q.id) {
                return fail(404, "no such account on this machine");
            }
            st.config.logins.retain(|l| l.id != q.id);
            st.save_config().and_then(|()| k.forget_login(&q.id))
        } else {
            let kept = st.config.sign_ins_of(&q.kind);
            let Some(s) = kept.iter().find(|s| s.id == q.id) else {
                return fail(404, "no such account on this machine");
            };
            st.config.forget_sign_in(&q.kind, &q.id);
            st.save_config().and_then(|()| {
                a.accounts().map_or(Ok(()), |acc| {
                    acc.forget(&account(s))
                        .map_err(|e| std::io::Error::other(e.to_string()))
                })
            })
        };
        match done {
            Ok(()) => write_json(&json!({})),
            Err(e) => fail(500, &e.to_string()),
        }
    }

    /// The program that signs in to an account of kind, and what's done
    /// once it has.
    fn sign_in_with(&self, q: &Pick) -> Result<(Command, Finish), String> {
        let a = self.agent(&q.kind).ok_or("no such agent on this machine")?;
        let c = Store::load().config;
        if let (Some(k), Some(l)) = (self.keeper(&q.kind).cloned(), a.loginer()) {
            let scratch = Profile {
                kind: CLAUDE.into(),
                name: q.name.clone(),
                dir: rush_state::dir()
                    .join(format!("signin-{}", hex(&rand_bytes(4))))
                    .to_string_lossy()
                    .into_owned(),
            };
            let cmd = l.login(&scratch);
            let name = q.name.trim().to_string();
            let done: Finish = Box::new(move || {
                let mut l = k.adopt_login(&scratch).map_err(|e| e.to_string())?;
                rush_state::health::reset(CLAUDE, &l.id);
                let mut st = Store::load();
                let said;
                match st.config.logins.iter_mut().find(|x| x.id == l.id) {
                    Some(old) => {
                        l.name = old.name.clone();
                        l.borrowed = old.borrowed;
                        said = l.name.clone();
                        *old = l;
                    }
                    None => {
                        l.name = if name.is_empty() {
                            l.email.clone()
                        } else {
                            name
                        };
                        said = l.name.clone();
                        st.config.logins.push(l);
                    }
                }
                st.save_config().map_err(|e| e.to_string())?;
                Ok(said)
            });
            return Ok((cmd, done));
        }
        let (Some(acc), Some(p)) = (a.accounts(), self.home_of(&a, &c)) else {
            return Err(format!("{} can't be signed in from here", a.name()));
        };
        let (mut cmd, done) = acc.sign_in(&p).map_err(|e| e.to_string())?;
        if q.kind == "codex" {
            // Its own page answers to the browser of this machine, which
            // isn't the one asking: a code typed at OpenAI's page does.
            cmd.arg("--device-auth");
        }
        let kind = q.kind.clone();
        Ok((
            cmd,
            Box::new(move || {
                let a = done().map_err(|e| e.to_string())?;
                let mut st = Store::load();
                let s = st.config.note_sign_in(
                    SignIn {
                        kind,
                        id: a.id,
                        email: a.email,
                        plan: a.plan,
                        ..SignIn::default()
                    },
                    &a.name,
                );
                st.save_config().map_err(|e| e.to_string())?;
                Ok(s.name)
            }),
        ))
    }

    /// Starts signing in to an account; one at a time.
    pub(crate) fn start_sign_in(&self, r: &Request) -> Response {
        let q = match read_json::<Pick>(r, 4 << 10) {
            Ok(q) => q,
            Err(e) => return fail(400, &e),
        };
        let (cmd, finish) = match self.sign_in_with(&q) {
            Ok(x) => x,
            Err(e) => return fail(409, &e),
        };
        match run(cmd, finish) {
            Ok(run) => {
                let v = run.show();
                if let Some(old) = lock(&self.signing).replace(run) {
                    old.kill();
                }
                write_json(&v)
            }
            Err(e) => fail(500, &format!("couldn't start the sign-in: {e}")),
        }
    }

    /// How the sign-in with id goes; a POST sends it the page's code, or
    /// ends it.
    pub(crate) fn sign_in_step(&self, r: &Request, id: &str) -> Response {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct In {
            code: String,
            cancel: bool,
        }
        let Some(run) = lock(&self.signing).clone().filter(|x| x.id == id) else {
            return fail(404, "that sign-in is over; start it again");
        };
        if r.method == "POST" {
            let q = match read_json::<In>(r, 16 << 10) {
                Ok(q) => q,
                Err(e) => return fail(400, &e),
            };
            if q.cancel {
                run.kill();
            } else {
                let code = q.code.trim();
                if code.is_empty() || code.chars().any(char::is_control) {
                    return fail(400, "paste the code the page showed");
                }
                let sent = lock(&run.stdin)
                    .as_mut()
                    .map(|w| writeln!(w, "{code}").and_then(|()| w.flush()));
                if !matches!(sent, Some(Ok(()))) {
                    return fail(409, "that sign-in is over; start it again");
                }
            }
        }
        write_json(&run.show())
    }
}

/// Runs a sign-in with its output read as it comes; finish runs once it
/// has ended well.
fn run(mut cmd: Command, finish: Finish) -> std::io::Result<Arc<Run>> {
    use std::os::unix::process::CommandExt;
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0); // killed with what it starts
    let mut child = cmd.spawn()?;
    let run = Arc::new(Run {
        id: hex(&rand_bytes(8)),
        pid: child.id(),
        stdin: Mutex::new(child.stdin.take()),
        said: Mutex::default(),
    });
    let pipes: [Option<Box<dyn Read + Send>>; 2] = [
        child.stdout.take().map(|p| Box::new(p) as _),
        child.stderr.take().map(|p| Box::new(p) as _),
    ];
    let readers: Vec<_> = pipes
        .into_iter()
        .flatten()
        .map(|mut p| {
            let run = run.clone();
            std::thread::spawn(move || {
                let mut b = [0u8; 4 << 10];
                while let Ok(n) = p.read(&mut b) {
                    if n == 0 {
                        break;
                    }
                    let mut s = lock(&run.said);
                    if s.out.len() < 64 << 10 {
                        s.out.push_str(&String::from_utf8_lossy(&b[..n]));
                    }
                }
            })
        })
        .collect();
    let (r, dirs) = (run.clone(), rush_state::thread_dirs());
    std::thread::spawn(move || {
        rush_state::set_thread_dirs(dirs);
        let ended = child.wait();
        for t in readers {
            let _ = t.join();
        }
        *lock(&r.stdin) = None;
        let done = match ended {
            Ok(s) if s.success() => finish(),
            _ => {
                let out = plain(&lock(&r.said).out);
                Err(out
                    .lines()
                    .rev()
                    .map(str::trim)
                    .find(|l| !l.is_empty() && !l.contains("http"))
                    .unwrap_or("the sign-in ended before it was done")
                    .to_string())
            }
        };
        let mut f = json!({});
        if let Err(e) = &done {
            f["err"] = json!(e);
        }
        rush_events::log("remote-sign-in", fields(f));
        lock(&r.said).done = Some(done);
    });
    // One left alone ends by itself.
    let late = Arc::downgrade(&run);
    std::thread::spawn(move || {
        std::thread::sleep(SIGN_IN_FOR);
        if let Some(r) = late.upgrade() {
            r.kill();
        }
    });
    Ok(run)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_sign_in_prints() {
        let esc = "\x1b]8;;https://a.test/x?y=1\x07link\x1b]8;;\x07 \x1b[1mPaste code here\x1b[0m";
        for (out, url, code, asks) in [
            (esc, "https://a.test/x?y=1", "", true),
            (
                "Open https://auth.test/device\n and enter \x1b[94mABCD-12345\x1b[0m",
                "https://auth.test/device",
                "ABCD-12345",
                false,
            ),
            ("one-time code: 1A2B-3C4D", "", "1A2B-3C4D", false),
            ("a well-known thing", "", "", false),
        ] {
            let p = plain(out);
            assert_eq!(first_url(out), url);
            assert_eq!(device_code(&p), code);
            assert_eq!(p.to_lowercase().contains("paste code"), asks);
        }
    }
}
