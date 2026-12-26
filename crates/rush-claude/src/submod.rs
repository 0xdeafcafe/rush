//! Refreshing a subagent's prompt cache, through a plugin module rush gives
//! Claude Code (2.1.328; Rust-only, Go has none). No control request reads
//! a subagent's context outside its turn, but a module (Claude Code's mods)
//! may fork one: `$.agent.spawn` with `subagentType: "fork"` starts a copy
//! that has its conversation, prompt, tools and model, so its one small
//! request reads the whole cached context, and nothing is added to the
//! subagent's conversation or its parent's.
//!
//! The module (submod/register.ts) is written to rush's folder by what it
//! says ([`install`]) and loaded with `--plugin-dir`. rush decides which
//! and when (rush_core::subkeep, rush-host's server/subkeep.rs) and writes
//! what it asks to a file of the session's ([`ENV`]), which the module
//! reads every 5 seconds. What came of an ask is read from the session's
//! own output: the fork's task and its request, or the module's word that
//! it couldn't.
//!
//! Those lines go no further ([`Refresher::take`]): a refresh is no work
//! of the session's, so nothing that counts, lists or waits on subagents
//! hears of it. On disk a fork's transcript starts with a copy of its
//! subagent's, and [`tidy`] cuts it down to its own request, which keeps
//! its cost in what the session spent.
//!
//! An older Claude Code passes over the module: it never says it's ready,
//! and [`Refresher::can`] says so.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use rush_core::adapter::Refreshed;
use rush_core::time::{Ms, now};
use serde::{Deserialize, Serialize};
use serde_json::json;
use serde_json::value::RawValue;

use crate::headless::Sifted;
use crate::json::{contains, nd};

/// The environment variable that names the asks' file to the module.
pub(crate) const ENV: &str = "RUSH_SUBAGENT_KEEP";

/// The description every refresh's fork has, the module's MARK: what tells
/// one from a subagent of the session's own.
pub const MARK: &str = "rush cache refresh";

/// A line, or a task of one, with that description.
const MARKED: &[u8] = br#""description":"rush cache refresh""#;

/// The module's plugin, and its files.
const NAMED: &[u8] = br#""plugin":"rush-subagents""#;
const FILES: [(&str, &str); 3] = [
    (
        ".claude-plugin/plugin.json",
        include_str!("submod/plugin.json"),
    ),
    ("hooks/hooks.json", include_str!("submod/hooks.json")),
    ("hooks/register.ts", include_str!("submod/register.ts")),
];

/// The module begins a refresh until the time its ask names, and says when
/// that has passed: how long after it the word is waited for (it looks every
/// 5 seconds, and a loaded computer takes many to start a fork). A wait
/// given up before would leave a fork that starts unheard, beside another
/// one asked for. Then how long the refresh has to end.
const START_GRACE: Duration = Duration::from_secs(30);
const END_WITHIN: Duration = Duration::from_secs(120);

/// How many of the last forks are known, for a line of one that comes late.
const KNOWN: usize = 8;

/// Writes the module's plugin under dir, in a folder named for what it
/// says, so a session that runs keeps the one it loaded: the folder.
pub(crate) fn install(dir: &Path) -> std::io::Result<PathBuf> {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for (name, text) in FILES {
        h.update(name);
        h.update(text);
    }
    let v: String = h.finalize()[..6]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let root = dir.join("claude-module").join(v);
    for (name, text) in FILES {
        let p = root.join(name);
        if std::fs::read(&p).is_ok_and(|b| b == text.as_bytes()) {
            continue;
        }
        if let Some(d) = p.parent() {
            crate::files::mkdir_private(d)?;
        }
        crate::files::write_file_atomic(&p, text.as_bytes(), 0o600)?;
    }
    Ok(root)
}

/// A fork the module started: its task, the call its messages name as
/// their parent, and the subagent it's of.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Fork {
    id: String,
    call: String,
    agent: String,
    #[serde(skip)]
    tokens: Refreshed,
    #[serde(skip)]
    ended: bool,
}

struct Ask {
    n: Ms,
    agent: String,
    before: Ms,
    started: bool,
    tx: Sender<Result<Refreshed, String>>,
}

#[derive(Default)]
struct State {
    /// The module has said it's loaded.
    ready: bool,
    /// The session has ended.
    over: bool,
    forks: Vec<Fork>,
    asks: Vec<Ask>,
    n: Ms,
    /// The background tasks last passed on; None until a list came.
    tasks: Option<String>,
}

/// A session's refreshes: the asks to its module, and what its output says
/// of them.
#[derive(Default)]
pub(crate) struct Refresher {
    /// Where the asks are written; empty for a session started without the
    /// module.
    path: PathBuf,
    st: Mutex<State>,
}

/// What a Refresher keeps across an upgrade.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Kept {
    path: PathBuf,
    ready: bool,
    forks: Vec<Fork>,
}

impl Refresher {
    pub fn new(path: PathBuf) -> Refresher {
        let _ = std::fs::remove_file(&path); // one a session before left
        Refresher {
            path,
            ..Refresher::default()
        }
    }

    /// The one a build before kept.
    pub fn taken(k: Kept) -> Refresher {
        let r = Refresher::new(k.path);
        {
            let mut st = r.lock();
            st.ready = k.ready;
            st.forks = k.forks;
        }
        r
    }

    pub fn kept(&self) -> Kept {
        let st = self.lock();
        Kept {
            path: self.path.clone(),
            ready: st.ready,
            forks: st.forks.clone(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether a refresh can be asked for, and why not.
    pub fn can(&self) -> Result<(), String> {
        if self.path.as_os_str().is_empty() {
            return Err("Claude Code was started without rush's module".into());
        }
        if !self.lock().ready {
            return Err("this Claude Code didn't load rush's module".into());
        }
        Ok(())
    }

    /// Asks for a refresh of the cache of agent, which waits on a call or a
    /// job, to begin before then, and waits for it.
    pub fn refresh(&self, agent: &str, before: Ms) -> Result<Refreshed, String> {
        self.can()?;
        let (tx, rx) = channel();
        let n = {
            let mut st = self.lock();
            if st.over {
                return Err("the session ended".into());
            }
            if st.asks.iter().any(|a| a.agent == agent) {
                return Err("one is under way for it".into());
            }
            let at = now();
            st.n = at.max(st.n + 1);
            let n = st.n;
            st.asks.push(Ask {
                n,
                agent: agent.into(),
                before,
                started: false,
                tx,
            });
            self.write(&st).map_err(|e| e.to_string())?;
            n
        };
        let left = u64::try_from(before.saturating_sub(now())).unwrap_or(0);
        let mut r = rx.recv_timeout(Duration::from_millis(left).saturating_add(START_GRACE));
        if r.is_err() && self.lock().asks.iter().any(|a| a.n == n && a.started) {
            r = rx.recv_timeout(END_WITHIN);
        }
        let mut st = self.lock();
        let started = st.asks.iter().any(|a| a.n == n && a.started);
        st.asks.retain(|a| a.n != n);
        let _ = self.write(&st);
        match r {
            Ok(r) => r,
            Err(RecvTimeoutError::Disconnected) => Err("the session ended".into()),
            Err(RecvTimeoutError::Timeout) if started => Err("it didn't end in time".into()),
            Err(RecvTimeoutError::Timeout) => Err("rush's module started none".into()),
        }
    }

    /// The asks not yet started, for the module to read; no file with none.
    fn write(&self, st: &State) -> std::io::Result<()> {
        let asks: Vec<_> = st
            .asks
            .iter()
            .filter(|a| !a.started)
            .map(|a| json!({"n": a.n, "agent": a.agent, "before": a.before}))
            .collect();
        if asks.is_empty() {
            return match std::fs::remove_file(&self.path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        let b = serde_json::to_vec(&asks)?;
        crate::files::write_file_atomic(&self.path, &b, 0o600)
    }

    /// The refreshes that run now, by their tasks.
    pub fn busy(&self) -> Vec<String> {
        let st = self.lock();
        st.forks
            .iter()
            .filter(|f| !f.ended)
            .map(|f| f.id.clone())
            .collect()
    }

    /// The session has ended: whoever waits on a refresh hears so.
    pub fn end(&self) {
        let mut st = self.lock();
        st.over = true;
        st.asks.clear();
        if !self.path.as_os_str().is_empty() {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    /// Reads a line of the session's output for a refresh's, before anyone
    /// else has it.
    pub fn take(&self, l: &[u8]) -> Sifted {
        let Some(rest) = l.strip_prefix(br#"{"type":""#) else {
            return Sifted::Pass;
        };
        if rest.starts_with(b"stream_event") {
            return Sifted::Pass; // a subagent's requests aren't streamed
        }
        let Some(rest) = rest.strip_prefix(br#"system","subtype":""#) else {
            return self.message(l);
        };
        if rest.starts_with(b"ui_log") && contains(l, NAMED) {
            self.said(l);
            return Sifted::Drop;
        }
        if rest.starts_with(b"background_tasks_changed") {
            return self.background(l);
        }
        if rest.starts_with(b"task_started") && contains(l, MARKED) && self.started(l) {
            return Sifted::Drop;
        }
        self.task(l)
    }

    /// The module's own word: ready, or why it did not as asked.
    fn said(&self, l: &[u8]) {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct R {
            #[serde(deserialize_with = "nd")]
            text: String,
        }
        let text = serde_json::from_slice::<R>(l).unwrap_or_default().text;
        let mut st = self.lock();
        if text == "ready" {
            st.ready = true;
            return;
        }
        let Some((n, why)) = text.strip_prefix("no ").and_then(|t| t.split_once(' ')) else {
            return;
        };
        if let Some(a) = st.asks.iter().find(|a| n.parse() == Ok(a.n)) {
            let _ = a.tx.send(Err(why.into()));
        }
    }

    fn started(&self, l: &[u8]) -> bool {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct R {
            #[serde(deserialize_with = "nd")]
            task_id: String,
            #[serde(deserialize_with = "nd")]
            tool_use_id: String,
            #[serde(deserialize_with = "nd")]
            subagent_type: String,
            #[serde(deserialize_with = "nd")]
            parent_task_id: String,
        }
        let r: R = serde_json::from_slice(l).unwrap_or_default();
        if r.subagent_type != "fork" || r.task_id.is_empty() {
            return false;
        }
        let mut st = self.lock();
        // One that names no subagent is the first ask's: the module takes
        // them one at a time, in order.
        let mut agent = r.parent_task_id;
        let waits = |a: &&mut Ask| !a.started && (agent.is_empty() || a.agent == agent);
        if let Some(a) = st.asks.iter_mut().find(waits) {
            a.started = true;
            agent = a.agent.clone();
        }
        st.forks.push(Fork {
            id: r.task_id,
            call: r.tool_use_id,
            agent,
            tokens: Refreshed {
                at: now(),
                ..Refreshed::default()
            },
            ended: false,
        });
        if st.forks.len() > KNOWN {
            st.forks.remove(0);
        }
        true
    }

    /// The list of what runs in the background, without the refreshes; not
    /// at all when nothing else in it changed.
    fn background(&self, l: &[u8]) -> Sifted {
        #[derive(Deserialize)]
        struct R<'a> {
            #[serde(borrow, default)]
            tasks: Vec<&'a RawValue>,
            #[serde(borrow)]
            uuid: Option<&'a RawValue>,
            #[serde(borrow)]
            session_id: Option<&'a RawValue>,
        }
        let Ok(r) = serde_json::from_slice::<R>(l) else {
            return Sifted::Pass;
        };
        let own: Vec<&str> = r
            .tasks
            .iter()
            .map(|t| t.get())
            .filter(|t| !contains(t.as_bytes(), MARKED))
            .collect();
        let hid = own.len() < r.tasks.len();
        let own = own.join(",");
        let mut st = self.lock();
        let same = *st.tasks.get_or_insert_default() == own;
        if same && (hid || !st.forks.is_empty()) {
            return Sifted::Drop;
        }
        let mut out = Sifted::Pass;
        if hid {
            let raw = |v: Option<&RawValue>| v.map_or("null", RawValue::get).to_string();
            out = Sifted::Instead(
                format!(
                    r#"{{"type":"system","subtype":"background_tasks_changed","tasks":[{own}],"uuid":{},"session_id":{}}}"#,
                    raw(r.uuid),
                    raw(r.session_id)
                )
                .into_bytes(),
            );
        }
        st.tasks = Some(own);
        out
    }

    /// A line about a task: a fork's, and what it says of its end.
    fn task(&self, l: &[u8]) -> Sifted {
        let mut st = self.lock();
        let Some(f) = st.forks.iter_mut().find(|f| names(l, "task_id", &f.id)) else {
            return Sifted::Pass;
        };
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct R {
            #[serde(deserialize_with = "nd")]
            status: String,
            #[serde(deserialize_with = "nd")]
            patch: Patch,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Patch {
            #[serde(deserialize_with = "nd")]
            status: String,
            #[serde(deserialize_with = "nd")]
            error: String,
        }
        let r: R = serde_json::from_slice(l).unwrap_or_default();
        let status = if r.status.is_empty() {
            r.patch.status
        } else {
            r.status
        };
        let (agent, tokens) = (f.agent.clone(), f.tokens);
        let said = match status.as_str() {
            "completed" if tokens.read + tokens.wrote > 0 => Ok(tokens),
            "completed" => Err("it made no request".to_string()),
            "failed" | "killed" | "stopped" => Err(format!("it {status}: {}", r.patch.error)),
            _ => return Sifted::Drop,
        };
        f.ended = true;
        if let Some(a) = st.asks.iter_mut().find(|a| a.agent == agent && a.started) {
            let _ = a.tx.send(said);
        }
        Sifted::Drop
    }

    /// A message: a fork's own says what its request read and wrote.
    fn message(&self, l: &[u8]) -> Sifted {
        // The calls a module makes, which only its subagents' messages name
        // as their parent.
        if !contains(l, br#""parent_tool_use_id":"toolu_plugin_"#) {
            return Sifted::Pass;
        }
        let mut st = self.lock();
        let Some(f) = st
            .forks
            .iter_mut()
            .find(|f| names(l, "parent_tool_use_id", &f.call))
        else {
            return Sifted::Pass;
        };
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct R {
            #[serde(deserialize_with = "nd")]
            message: M,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct M {
            #[serde(deserialize_with = "nd")]
            usage: U,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct U {
            #[serde(deserialize_with = "nd")]
            cache_read_input_tokens: i64,
            #[serde(deserialize_with = "nd")]
            cache_creation_input_tokens: i64,
            #[serde(deserialize_with = "nd")]
            output_tokens: i64,
        }
        let u = serde_json::from_slice::<R>(l)
            .unwrap_or_default()
            .message
            .usage;
        if u.cache_read_input_tokens + u.cache_creation_input_tokens > 0 {
            f.tokens.read = u.cache_read_input_tokens;
            f.tokens.wrote = u.cache_creation_input_tokens;
            f.tokens.output = u.output_tokens;
        }
        Sifted::Drop
    }
}

/// Whether line l has id under key. A string's quotes are escaped, so no
/// text reads as this.
fn names(l: &[u8], key: &str, id: &str) -> bool {
    !id.is_empty() && contains(l, format!(r#""{key}":"{id}""#).as_bytes())
}

/// Whether a transcript's line is where a fork begins: past it the lines
/// are the fork's, before it its subagent's, copied.
pub(crate) fn begins(l: &[u8]) -> bool {
    contains(l, MARKED) && contains(l, br#""name":"Agent""#)
}

/// Cuts the transcripts of the refreshes in dir, a session's subagents
/// folder, down to their own requests, and takes their meta files away, so
/// they're no runs of the session's and only their cost is left. One of
/// busy is let be.
pub(crate) fn tidy(dir: &Path, busy: &[String]) {
    for meta in crate::subruns::meta_files(dir) {
        let id = crate::subruns::meta_id(&meta);
        if busy.contains(&id) || !std::fs::read(&meta).is_ok_and(|b| contains(&b, MARKED)) {
            continue;
        }
        let p = dir.join(format!("agent-{id}.jsonl"));
        if let Ok(b) = std::fs::read(&p) {
            let Some(own) = own_lines(&b) else {
                continue;
            };
            if crate::files::write_file_atomic(&p, &own, 0o600).is_err() {
                continue;
            }
        }
        let _ = std::fs::remove_file(&meta);
    }
}

/// The requests of a fork's transcript that are its own; None when where
/// it begins isn't found.
fn own_lines(b: &[u8]) -> Option<Vec<u8>> {
    let lines: Vec<&[u8]> = b.split_inclusive(|&c| c == b'\n').collect();
    let from = lines.iter().rposition(|l| begins(l))?;
    Some(
        lines[from + 1..]
            .iter()
            .filter(|l| contains(l, br#""type":"assistant""#))
            .flat_map(|l| l.iter().copied())
            .collect(),
    )
}

#[cfg(test)]
mod tests;
