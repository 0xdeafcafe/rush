//! The list's rows, read from every source: the home agent's background
//! jobs (with the pins, workers and pull requests its daemon keeps), its
//! sessions open in a terminal, the sessions rush runs itself (through
//! the Hosts the host module implements), past conversations, and every
//! other agent's sessions, each with what you've set on it in rush's
//! state (names, groups, put away, seen, hidden), what its transcripts
//! cost and what its processes use. Port of internal/fleet/fleet.go
//! (Loader :260, the inbox :347-470, subagents :494, isPrint :594,
//! NewLoader :621, Load :647-1007, liveOf/isProgram :1011-1033,
//! hostedAgent :1036, transcriptOf :1067, hosted :1138 (StartedBy and
//! Why :1218, the stuck queue :1175), sample :1263,
//! readUsage :1273, gitFor/follows :1312-1333, cmdline :1365, isPrint
//! :1538, jobCwd :1875), fleet/past.go, others.go, idle_rows.go,
//! compact.go, memo.go and scan.go.
//!
//! Nothing here names an agent: each adapter's sessions come through its
//! Discoverer, its daemon's workers through JobKeeper, where its
//! transcripts are through TranscriptLocator and Transcripts, their cost
//! through SpendReader and their subagents through RunFollower.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use rush_core::adapter::{
    AdapterRef, Compaction, Profile, Registry, RunsNow, Session, SpendTarget, SubagentRuns,
};
use rush_core::agent::{Agent, Job, Limited, Spend, State, SubagentStats, SubagentTile, Task};
use rush_core::time::{Ms, now as clock_now};
use rush_core::usage::{Quota, Reading};
use rush_gh::ghpr::Gh;
use rush_state::{Folder, Store};
use rush_sys::proc::{self, Pid, Proc, Table};

use crate::Predicates;
use crate::git::{GitInfo, git_for};
use crate::hosted::{
    HostConfig, HostInfo, Hosts, NoHosts, away_detail, clock, host_root, needs_decisions,
};
use crate::logins::{AccountView, LoginView, freshest, logins, reading_key};
use crate::machine::{Machine, ProgProcs, is_program_pid, machine};
use crate::temp::{TempSizes, temp_dirs};
use crate::watch::Watching;
use crate::worktree::{main_checkout_in, sub_worktrees, transcript_cwd};

const SECOND: Ms = 1000;
const MINUTE: Ms = 60 * SECOND;
const HOUR: Ms = 60 * MINUTE;

/// How often a past conversation's subagents are looked at again, and an
/// idle hosted row made again: none can start.
const PAST_EVERY: Ms = 15 * SECOND;
/// How long an idle host whose agent was handed a finished task's notice
/// reads as working: rush-host's UNANSWERED_FOR.
const WAKING_FOR: Ms = MINUTE;

/// What a host's background task is, in the list's word: agent,
/// monitor, workflow, shell, else task (Agent.job.background's kinds).
pub fn background_kind(kind_word: &str) -> &'static str {
    match kind_word {
        "local_agent" | "remote_agent" | "in_process_teammate" => "agent",
        "monitor_mcp" | "monitor_ws" => "monitor",
        "local_workflow" => "workflow",
        "local_bash" => "shell",
        _ => "task",
    }
}

/// What a session waits on you for when a message sent it waits on a turn
/// that can't take it (host.Info.QueueStuck; fleet.go:1143).
pub const STUCK_NEEDS: &str =
    "a message waits on a turn that can't take it · send now stops the turn";
/// How often other agents' past sessions are listed again: listing reads
/// the head of every one.
const OTHERS_EVERY: Ms = MINUTE;

struct SavedSessions {
    at: Ms,
    live: HashSet<String>,
    sessions: Vec<Session>,
}

/// How long a row's compaction, as last worked out, holds.
const COMPACT_EVERY: Ms = 10 * SECOND;

/// The machine's processes, as the loader reads them: the real ones, or a
/// test's.
pub trait ProcSource: Send {
    /// Every process; memory and CPU are filled only for what's asked.
    fn snapshot(&mut self) -> Table;
    /// A process's arguments.
    fn args(&self, pid: Pid) -> Vec<String>;
    /// A process's environment, as NAME=value.
    fn env(&self, pid: Pid) -> Vec<String>;
}

/// This machine's processes.
pub struct System;

impl ProcSource for System {
    fn snapshot(&mut self) -> Table {
        proc::snapshot()
    }
    fn args(&self, pid: Pid) -> Vec<String> {
        proc::args(pid)
    }
    fn env(&self, pid: Pid) -> Vec<String> {
        proc::env(pid)
    }
}

/// Says the login new sessions run as, by the logins agent's own word.
type UsingLogin = Box<dyn Fn(&rush_state::Config) -> String + Send>;

/// One reading of the list.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub at: Ms,
    /// Newest change first.
    pub agents: Vec<Agent>,
    pub accounts: Vec<AccountView>,
    pub logins: Vec<LoginView>,
    pub machine: Machine,
    /// The process table this reading sampled, when it did.
    pub table: Option<Arc<Table>>,
    /// Every rush session's info as this reading listed it.
    pub hosted: Arc<Vec<HostInfo>>,
    /// Only rush's sessions were read again; every other row is the last
    /// whole reading's (Loader::incremental).
    pub partial: bool,
}

/// What was handed in since the last load began.
#[derive(Default)]
struct Inbox {
    settle: bool,
    stale: bool,
    spend: HashMap<String, Spend>,
    nudged: HashMap<String, Ms>,
    /// In the order they came.
    fetched: Vec<(String, Reading)>,
    links: HashMap<String, (String, &'static str)>,
    unfold: Vec<String>,
}

/// What the UI hands a loader while it reads: never waits for a load.
#[derive(Clone)]
pub struct Handle {
    inbox: Arc<Mutex<Inbox>>,
    skip_past: Arc<AtomicBool>,
}

impl Handle {
    fn with<R>(&self, f: impl FnOnce(&mut Inbox) -> R) -> R {
        f(&mut self.inbox.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Marks an agent the user just sent something to as working until
    /// its own files catch up.
    pub fn nudge(&self, key: &str) {
        self.with(|i| {
            i.nudged.insert(key.to_string(), clock_now());
            i.stale = true;
        });
    }

    /// Cost totals from the background scanner.
    pub fn set_spend(&self, m: HashMap<String, Spend>) {
        if m.is_empty() {
            return;
        }
        self.with(|i| {
            i.spend.extend(m);
            i.stale = true;
        });
    }

    /// A plan reading fetched for an account, kept under key.
    pub fn set_fetched(&self, key: &str, u: Reading) {
        self.with(|i| {
            i.fetched.push((key.to_string(), u));
            i.stale = true;
        });
    }

    /// The session with row key parent ran the agent with row key child
    /// from its shell: child is listed with it from then on.
    pub fn link_spawn(&self, child: &str, parent: &str) {
        self.link(child, parent, "opened");
    }

    /// The rush session id, a spawned agent, is opened as a session of
    /// its own: from the next reading it's a row in the list, not folded
    /// into the session that started it (Rust-only).
    pub fn unfold(&self, id: &str) {
        self.with(|i| {
            i.unfold.push(id.to_string());
            i.stale = true;
        });
    }

    /// What looking for a run's asker found: its session, or "" for none.
    pub(crate) fn link_found(&self, child: &str, parent: &str) {
        self.link(child, parent, "prompt in transcript");
    }

    fn link(&self, child: &str, parent: &str, how: &'static str) {
        self.with(|i| {
            i.links.insert(child.to_string(), (parent.to_string(), how));
            i.stale = true;
        });
    }

    /// Lets the next load reuse the last reading if nothing it reads has
    /// changed since. A refresh on a timer settles; one after something
    /// you did doesn't.
    pub fn settle(&self) {
        self.with(|i| i.settle = true);
    }

    /// Leaves the conversations nothing has open out of each reading, or
    /// puts them back in the next one.
    pub fn skip_past(&self, on: bool) {
        if self.skip_past.swap(on, Ordering::Relaxed) == on || on {
            return;
        }
        self.with(|i| i.stale = true);
    }
}

/// A row's subagents as last counted.
#[derive(Default)]
struct SubsEntry {
    st: SubagentStats,
    at: Ms,
    /// The subagents folder's time, and the transcript's size, when counted.
    dir: Ms,
    main: u64,
    gone: bool,
    /// Its agent's process seen running, as counted under.
    alive: bool,
    /// What its host said runs, as counted under.
    on: Option<Arc<RunsNow>>,
    /// When the session's agent last (re)started, as counted under.
    since: Ms,
    runs: Option<Box<dyn SubagentRuns>>,
    /// The load dir and main were looked at in (see fresh); none, that it
    /// had no subagents folder then, nor no_sess its session's.
    chk: u64,
    none: bool,
    no_sess: bool,
    tiles: Vec<SubagentTile>,
    /// What it counted: a rewind changes it.
    transcript: String,
}

/// A file's read, kept until its size or time changes (memo.go).
struct FileMemo {
    modified: Option<SystemTime>,
    size: i64,
    v: Option<HostConfig>,
    at: u64,
}

/// A row's subagent runs to count, with what they're counted under:
/// a reading counts every row's side by side once its rows are made.
struct PendingSubs {
    key: String,
    e: SubsEntry,
    transcript: String,
    gone: bool,
    alive: bool,
    on: Option<Arc<RunsNow>>,
    since: Ms,
    now: Ms,
    dir: Ms,
    main: u64,
}

/// A past conversation's row as last made, and what it was made from.
#[derive(PartialEq)]
struct PastIn {
    profile: Profile,
    path: String,
    title: String,
    cwd: String,
    modified: Ms,
    started: Ms,
    name: String,
    group: String,
    repo: String,
    branch: String,
    done: bool,
    recent: bool,
    spend: u64,
    subs: SubagentStats,
}

/// A finished hosted row, kept while nothing about it changes.
struct IdleRow {
    /// What it was made from (idle_print): its profile and what its host
    /// said of it, hashed rather than held again beside the row
    /// (Rust-only).
    print: u64,
    at: Ms,
    row: Agent,
}

/// A fingerprint of what an idle hosted row is made from: its profile,
/// and its host's word on when it last changed, its session, folder,
/// state and whether it sleeps.
fn idle_print(p: &Profile, info: &HostInfo) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    p.hash(&mut h);
    info.updated_at.hash(&mut h);
    info.session_id.hash(&mut h);
    info.cwd.hash(&mut h);
    info.state.hash(&mut h);
    info.sleeping.hash(&mut h);
    h.finish()
}

/// Where transcript_of last found a session's transcript, and the load it
/// looked.
#[derive(Clone, PartialEq, Eq, Hash)]
struct FoundKey {
    kind: String,
    name: String,
    dir: String,
    cwd: String,
    sid: String,
}

/// Keeps the cheap caches between readings.
pub struct Loader {
    pub(crate) reg: Registry,
    store: Store,
    hosts: Box<dyn Hosts>,
    procs: Box<dyn ProcSource>,
    gh: Option<Gh>,
    /// The rush session a view shows alone (`alone`).
    alone: Option<String>,
    handle: Handle,
    /// The login new sessions run as, by the logins agent's own word.
    using_login: Option<UsingLogin>,
    spend: HashMap<String, Spend>,
    /// A scan has priced the rows: before one, spend_of takes the cache's.
    priced: bool,
    /// The transcripts of the runs the last reading folded into the
    /// sessions that ran them (fold_spawns), priced with the rows': what
    /// they cost is their session's.
    pub(crate) folded: Vec<(String, SpendTarget)>,
    /// Counts each agent's spend updates, so an unchanged past row is
    /// reused.
    spend_ver: HashMap<String, u64>,
    nudged: HashMap<String, Ms>,
    git: HashMap<String, GitInfo>,
    /// Folder → main checkout.
    roots: HashMap<String, String>,
    prev_tab: Option<Arc<Table>>,
    /// Command lines and whether a process runs print mode, by pid and
    /// its start.
    args: HashMap<Pid, (SystemTime, String)>,
    print: HashMap<Pid, (SystemTime, bool, bool)>,
    subs: HashMap<String, SubsEntry>,
    /// This load leaves out what can wait: see load_quick.
    quick: bool,
    /// While a reading makes its rows, the subagent runs they're to count
    /// (subagents leaves them here; finish_subs counts them).
    pending_subs: Option<Vec<PendingSubs>>,
    fetched: HashMap<String, Reading>,
    /// Each login's last reading a minute or more old.
    burns: HashMap<String, Quota>,
    /// The readings every rush process and session shares, and its time
    /// when last read.
    pub usage_path: PathBuf,
    usage_mod: Option<SystemTime>,
    files: HashMap<PathBuf, FileMemo>,
    compact: HashMap<String, (Ms, Compaction)>,
    compact_folder: HashMap<String, (Ms, Compaction)>,
    /// The files and folders subagents and transcript_of looked at this
    /// load: watched, they needn't be looked at again until they change.
    pub(crate) sub_watch: Vec<PathBuf>,
    /// Transcripts found away from where their session started, by id.
    moved: HashMap<String, String>,
    found: HashMap<FoundKey, (String, u64)>,
    /// Sessions whose transcript wasn't anywhere: when to look again, and
    /// how long was waited before.
    unfound: HashMap<String, (Ms, Ms)>,
    envs: HashMap<Pid, (SystemTime, Vec<String>)>,
    pub temp: Arc<TempSizes>,
    past_rows: HashMap<String, (PastIn, Agent)>,
    /// Boxed: a row is a kilobyte and more, and the map is hundreds of
    /// rows with room for as many again.
    idle_rows: HashMap<String, Box<IdleRow>>,
    past_keys: HashMap<String, String>,
    /// Saved sessions in each provider profile, including the ids live
    /// at that reading. Refresh when a process leaves the live list.
    others: HashMap<Profile, SavedSessions>,
    pub(crate) watching: Option<Watching>,
    /// The sessions that ran agents from their shells: each spawned agent's
    /// row key to its session's, kept across restarts.
    pub(crate) links: HashMap<String, String>,
    pub(crate) links_dirty: bool,
    links_path: Option<PathBuf>,
    /// The spawned agents opened as sessions of their own, by their rush
    /// session's id: rows in the list, not folded (Handle::unfold).
    pub(crate) unfolded: HashSet<String>,
    /// Headless runs looked for in transcripts.
    asked: HashSet<String>,
    /// Look for askers on this thread (tests), not in the background.
    pub(crate) ask_inline: bool,
    /// Each profile read, with its jobs' ids at the last reading.
    read: Vec<(AdapterRef, Profile, Vec<String>)>,
    /// Each transcripts folder's subfolders, as listed when it was last
    /// modified.
    dirs: RefCell<HashMap<PathBuf, (SystemTime, Vec<PathBuf>)>>,
    /// Readings after a whole one read only rush's sessions again while
    /// nothing else changed (see partial.rs).
    incremental: bool,
    /// What the last whole reading left for those.
    whole: Option<Box<partial::Whole>>,
    /// The home profile's past listing the last whole reading saw, by its
    /// number.
    whole_past: Option<(String, u64)>,
    /// The rows whose spend changed since the last reading.
    spend_dirty: HashSet<String>,
    /// What each adapter's live sessions were, as this reading read them.
    live_read: Vec<Vec<partial::LiveSig>>,
}

impl Loader {
    /// A loader reading the registry's agents, with no state of rush's
    /// (no names, nothing put away), no rush sessions, the machine's own
    /// processes, and GitHub never asked. Nothing is read yet.
    pub fn new(reg: Registry) -> Loader {
        Loader {
            reg,
            store: Store::default(),
            hosts: Box::new(NoHosts),
            procs: Box::new(System),
            gh: None,
            alone: None,
            handle: Handle {
                inbox: Arc::default(),
                skip_past: Arc::default(),
            },
            using_login: None,
            spend: HashMap::new(),
            priced: false,
            folded: Vec::new(),
            spend_ver: HashMap::new(),
            nudged: HashMap::new(),
            git: HashMap::new(),
            roots: HashMap::new(),
            prev_tab: None,
            args: HashMap::new(),
            print: HashMap::new(),
            subs: HashMap::new(),
            quick: false,
            pending_subs: None,
            fetched: HashMap::new(),
            burns: HashMap::new(),
            usage_path: PathBuf::new(),
            usage_mod: None,
            files: HashMap::new(),
            compact: HashMap::new(),
            compact_folder: HashMap::new(),
            sub_watch: Vec::new(),
            moved: HashMap::new(),
            found: HashMap::new(),
            unfound: HashMap::new(),
            envs: HashMap::new(),
            temp: Arc::new(TempSizes::new()),
            past_rows: HashMap::new(),
            idle_rows: HashMap::new(),
            past_keys: HashMap::new(),
            others: HashMap::new(),
            watching: None,
            links: HashMap::new(),
            links_dirty: false,
            links_path: None,
            unfolded: HashSet::new(),
            asked: HashSet::new(),
            ask_inline: false,
            read: Vec::new(),
            dirs: RefCell::new(HashMap::new()),
            incremental: false,
            whole: None,
            whole_past: None,
            spend_dirty: HashSet::new(),
            live_read: Vec::new(),
        }
    }

    /// The loader rush runs (NewLoader): rush's state and cache folders,
    /// its sessions through the host module's Hosts (see `use_hosts`;
    /// their info files read as they are until it's given), the spawn
    /// links kept there, GitHub through gh.
    pub fn from_state(reg: Registry) -> Loader {
        let mut l = Loader::new(reg);
        l.store = Store::load();
        l.hosts = crate::hosted::state_hosts();
        l.usage_path = rush_state::dir().join("usage.json");
        l.gh = Some(Gh::shared().clone());
        l.set_links_path(rush_state::cache_path("spawns.json"));
        l
    }

    /// Reads rush's config and overlay from s from now on (LoadFrom).
    pub fn set_store(&mut self, s: Store) {
        self.whole = None;
        self.store = s;
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    /// rush's state as the next load reads it: names, groups, hidden.
    pub fn store_mut(&mut self) -> &mut Store {
        &mut self.store
    }

    /// Lists rush's own sessions through h.
    pub fn set_hosts(&mut self, h: Box<dyn Hosts>) {
        self.hosts = h;
    }

    /// Reads processes through p.
    pub fn set_procs(&mut self, p: Box<dyn ProcSource>) {
        self.procs = p;
    }

    /// Asks GitHub about rows' pull requests through gh.
    pub fn set_gh(&mut self, gh: Option<Gh>) {
        self.gh = gh;
    }

    /// The view shows rush session id alone: past conversations are left
    /// out, and GitHub is asked about its pull request only, until
    /// `Handle::skip_past` is turned off to list every agent.
    pub fn alone(&mut self, id: &str) {
        self.alone = Some(id.to_string());
        self.handle.skip_past(true);
    }

    /// Says the login new sessions run as (the logins agent's UsingLogin).
    pub fn set_using_login(&mut self, f: impl Fn(&rush_state::Config) -> String + Send + 'static) {
        self.using_login = Some(Box::new(f));
    }

    /// Keeps which sessions ran which agents at path, across restarts.
    pub fn set_links_path(&mut self, path: PathBuf) {
        self.links = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        self.links_path = Some(path);
    }

    /// What the UI hands in, from any thread.
    pub fn handle(&self) -> Handle {
        self.handle.clone()
    }

    /// Takes spend priced elsewhere, by row key.
    pub fn set_spend(&mut self, m: HashMap<String, Spend>) {
        self.handle.set_spend(m);
    }

    /// What each row's transcripts should be priced from.
    pub fn targets(agents: &[Agent]) -> Vec<(&Agent, SpendTarget)> {
        agents
            .iter()
            .filter_map(|a| Some((a, Loader::target(a)?)))
            .collect()
    }

    /// What a row's transcripts are priced from, if it has one.
    pub(crate) fn target(a: &Agent) -> Option<SpendTarget> {
        (!a.job.transcript_path.is_empty()).then(|| SpendTarget {
            key: a.key.clone(),
            path: a.job.transcript_path.clone(),
            live: a.job.live() || a.pid != 0,
            past: a.past,
        })
    }

    /// Prices the rows' transcripts, as far as they grew, each through its
    /// adapter's scanner; the next load shows it. Returns how many rows'
    /// spend changed.
    pub fn scan(&mut self, agents: &[Agent]) -> usize {
        self.scan_targets(&Loader::kind_targets(agents))
    }

    /// The rows' transcripts to price, each with its agent's kind: what
    /// scan_targets takes, kept between readings so the next scan needn't
    /// keep the rows.
    pub fn kind_targets(agents: &[Agent]) -> Vec<(String, SpendTarget)> {
        Loader::kind_targets_of(agents.iter())
    }

    /// kind_targets, of some rows.
    pub fn kind_targets_of<'a>(
        agents: impl Iterator<Item = &'a Agent>,
    ) -> Vec<(String, SpendTarget)> {
        agents
            .filter_map(|a| Some((a.acct.kind.as_str().to_string(), Loader::target(a)?)))
            .collect()
    }

    /// scan, of targets kind_targets made, and the runs the last reading
    /// folded into their sessions: their rows are gone from the list, but
    /// what they cost is counted with the session's, priced as any row's
    /// rather than as their hosts saved it. Rust-only: Go never priced a
    /// folded run, taking its host's figure (fleet.go:1058), which a host
    /// before Rust's could have far out (host agent.go:52, :572).
    pub fn scan_targets(&mut self, targets: &[(String, SpendTarget)]) -> usize {
        let mut by_kind: HashMap<&str, Vec<SpendTarget>> = HashMap::new();
        for (k, t) in targets.iter().chain(&self.folded) {
            by_kind.entry(k.as_str()).or_default().push(t.clone());
        }
        let mut got = HashMap::new();
        for (k, targets) in by_kind {
            let Some(sr) = self
                .reg
                .get(k)
                .and_then(|r| r.spend_reader().map(|s| s.spend_scanner()))
            else {
                continue;
            };
            got.extend(sr.run(&targets));
        }
        let n = got.len();
        self.priced = true;
        // Taken in at once: a scan is the loader's own.
        for (k, v) in got {
            self.spend.insert(k.clone(), v);
            self.spend_dirty.insert(k.clone());
            *self.spend_ver.entry(k).or_default() += 1;
        }
        self.changed_since();
        n
    }

    /// A row's spend as priced; before the first pricing, as its
    /// adapter's spend cache last kept it, no transcript read, so the
    /// first list's costs are close rather than nothing, or a rush
    /// session's host's own figure (which can be far out). Rust-only: Go
    /// shows the host's figure until the first scan (fleet.go:1058).
    fn spend_of(&self, key: &str, kind: &str, transcript: &str) -> Spend {
        if let Some(s) = self.spend.get(key) {
            return s.clone();
        }
        if self.priced || transcript.is_empty() {
            return Spend::default();
        }
        self.reg
            .get(kind)
            .and_then(|r| r.spend_reader().map(|s| s.spend_scanner()))
            .and_then(|s| s.kept(transcript))
            .unwrap_or_default()
    }

    /// Saves each adapter's spend cache, unless a scan is under way
    /// (scan.go:34 Flush).
    pub fn flush(&self) {
        for r in self.reg.all().iter() {
            if let Some(s) = r.spend_reader() {
                s.spend_scanner().flush();
            }
        }
    }

    /// A full reading, its processes sampled (Load(true)).
    pub fn load(&mut self, now: Ms) -> Snapshot {
        self.load_with(now, true)
    }

    /// A reading without the process table (Load(false)): no row is taken
    /// as having lost its process, and no machine.
    pub fn load_unsampled(&mut self, now: Ms) -> Snapshot {
        self.load_with(now, false)
    }

    /// A load without reading subagent runs, which means reading every
    /// recent session's whole transcript: rush's first list. The next
    /// load is a whole one.
    pub fn load_quick(&mut self, now: Ms) -> Snapshot {
        self.quick = true;
        let snap = self.load_with(now, true);
        self.quick = false;
        if let Some(w) = &mut self.watching {
            w.stale = true;
        }
        snap
    }

    fn take_in(&mut self) {
        let inb = std::mem::take(&mut *self.handle.inbox.lock().unwrap_or_else(|e| e.into_inner()));
        for (k, v) in inb.spend {
            *self.spend_ver.entry(k.clone()).or_default() += 1;
            self.spend_dirty.insert(k.clone());
            self.spend.insert(k, v);
        }
        if !inb.nudged.is_empty() {
            self.whole = None; // a job row shows it: read them all
        }
        self.nudged.extend(inb.nudged);
        for (k, u) in inb.fetched {
            self.set_fetched(&k, u);
        }
        for (k, (p, how)) in inb.links {
            self.link(&k, &p, how);
        }
        self.unfolded.extend(inb.unfold);
        if inb.stale {
            self.changed_since();
        }
        if inb.settle
            && let Some(w) = &mut self.watching
        {
            w.settle = true;
        }
    }

    /// Lists child with parent ("" for none found); how is how that was
    /// decided, for the log.
    pub(crate) fn link(&mut self, child: &str, parent: &str, how: &str) {
        let old = self.links.get(child);
        if child != parent && old.is_none_or(|o| o != parent) {
            rush_sys::events::log(
                "spawn-linked",
                serde_json::json!({"child": child, "parent": parent, "was": old.cloned().unwrap_or_default(), "how": how}),
            );
            self.links.insert(child.to_string(), parent.to_string());
            self.links_dirty = true;
        }
    }

    /// Lists child with nothing: it's a row of its own again (Rust-only).
    pub(crate) fn unlink(&mut self, child: &str) {
        if let Some(old) = self.links.remove(child) {
            rush_sys::events::log(
                "spawn-unlinked",
                serde_json::json!({"child": child, "was": old}),
            );
            self.links_dirty = true;
        }
    }

    fn set_fetched(&mut self, key: &str, u: Reading) {
        if u.fetched_at == 0
            && let Some(old) = self.fetched.get_mut(key)
        {
            old.problem = u.problem; // keep the last good numbers, note why they're not refreshing
            return;
        }
        self.fetched.insert(key.to_string(), u);
    }

    /// The readings shared through usage_path that are newer than those
    /// it has.
    fn sync_usage(&mut self) {
        if self.usage_path.as_os_str().is_empty() {
            return;
        }
        let Ok(m) = std::fs::metadata(&self.usage_path).and_then(|m| m.modified()) else {
            return;
        };
        if self.usage_mod == Some(m) {
            return;
        }
        self.usage_mod = Some(m);
        let Some(n) = self.native() else { return };
        let Some(pr) = n.plan_reader() else { return };
        let all = pr.readings(&self.usage_path.to_string_lossy());
        for (k, v) in all {
            if self
                .fetched
                .get(&k)
                .is_some_and(|o| v.fetched_at <= o.fetched_at)
            {
                continue;
            }
            self.fetched.insert(k, v);
        }
    }

    fn native(&self) -> Option<AdapterRef> {
        self.reg.native_agent()
    }

    /// The home agent's profile: where every one of its sessions runs, by
    /// the name rush's config gives its folder.
    fn home_profile(&self) -> Option<(AdapterRef, Profile, Folder)> {
        let a = self.native()?;
        // Its active profile: every session runs there (Go's
        // ActiveAccount, ~/.claude for Claude Code).
        let mut p = a.profiles().into_iter().next()?;
        let mut f = Folder {
            name: p.name.clone(),
            config_dir: p.dir.clone(),
        };
        for c in &self.store.config.folders {
            if c.config_dir == p.dir && !c.name.is_empty() {
                p.name.clone_from(&c.name);
                f.name.clone_from(&c.name);
            }
        }
        Some((a, p, f))
    }

    /// p's plan: the agent's own record of it, or rush's reading when
    /// that's newer.
    fn read_usage(&self, a: &AdapterRef, p: &Profile, now: Ms) -> Reading {
        let r = a.plan_reader().map(|pr| pr.plan(p)).unwrap_or_default();
        freshest(&self.fetched, &p.dir, r, now)
    }

    fn load_with(&mut self, now: Ms, sample: bool) -> Snapshot {
        self.temp.load();
        if let Some(w) = &mut self.watching {
            w.start();
        }
        self.take_in();
        self.drain(now);
        if sample && let Some(snap) = self.reuse(now) {
            return snap;
        }
        let whole = self.whole.take();
        if sample
            && let Some(w) = whole.filter(|_| !self.quick)
            && let Some(snap) = self.load_part(now, w)
        {
            return snap;
        }
        self.spend_dirty.clear();
        self.live_read.clear();
        self.began(now);
        let skip_past = self.handle.skip_past.load(Ordering::Relaxed);
        let mut snap = Snapshot {
            at: now,
            ..Snapshot::default()
        };
        let mut tab = sample.then(|| self.procs.snapshot());

        let mut seen: HashSet<String> = HashSet::new();
        self.pending_subs = Some(Vec::new());
        let checked = self.checked();
        let hosted = {
            let w = self.watching.as_ref();
            let quick = self.quick;
            let fresh = |p: &Path, at: u64| crate::watch::fresh(w, quick, p, at);
            self.hosts.list(&fresh, checked)
        };
        for info in hosted.iter().filter(|i| i.lost) {
            self.hosts.revive(info); // its next reading shows it working again
        }
        if !self.idle_rows.is_empty() {
            let present: HashSet<&str> = hosted.iter().map(|i| i.id.as_str()).collect();
            self.idle_rows.retain(|id, _| present.contains(id.as_str()));
        }
        // The agent processes rush's own hosts run: they register as
        // sessions too, but they're the rush agents.
        let ours: HashSet<String> = hosted.iter().map(|i| i.session_id.clone()).collect();
        let ours_pid: HashSet<Pid> = hosted
            .iter()
            .filter(|i| i.claude_pid != 0)
            .map(|i| i.claude_pid)
            .collect();
        // Processes of sessions a row stands for: a print-mode run under
        // one of them is its spawn, counted with its subagents.
        let mut parents: HashSet<Pid> = HashSet::new();
        for i in hosted.iter() {
            parents.insert(i.claude_pid);
            parents.insert(i.host_pid);
        }
        let mut spawned: Vec<(String, Pid)> = Vec::new();
        // Conversations a row already stands for: the rest are past ones.
        let mut claimed: HashSet<String> = ours.clone();
        self.branches(&hosted, &mut claimed);
        let claims = claimed.clone();
        let mut whole = partial::Whole::default();
        self.sync_usage();
        let mut read = Vec::new();
        let home = self.home_profile();
        let home_kind = home
            .as_ref()
            .map(|(_, p, _)| p.kind.clone())
            .unwrap_or_default();
        if let Some((ad, p, folder)) = &home {
            let (workers, pins, prs) = match ad.job_keeper() {
                Some(k) => (k.workers(p), k.pins(p), k.linked_prs(p)),
                None => Default::default(),
            };
            let mut av = AccountView {
                folder: folder.clone(),
                current: true,
                ..AccountView::default()
            };
            if let Some(j) = ad.joiner() {
                av.daemon = j.service_up(p);
            }
            av.usage = self.read_usage(ad, p, now);
            av.quota = av.usage.quota(&reading_key(&p.dir, &av.usage));
            // Its sessions, as its adapter finds them: background jobs,
            // then every session whose process is alive.
            let live = ad.discoverer().map(|d| d.live(p)).unwrap_or_default();
            self.live_read.push(partial::sigs(&live));
            let (jobs, sessions): (Vec<Session>, Vec<Session>) =
                live.into_iter().partition(|s| s.job.is_some());
            for ss in &sessions {
                parents.insert(ss.pid);
                whole.sess_pids.push(ss.pid);
            }
            let mut by_job: HashMap<&str, &Session> = HashMap::new();
            for ss in &sessions {
                claimed.insert(ss.id.clone());
                if !ss.job_id.is_empty() {
                    by_job.insert(&ss.job_id, ss);
                }
            }
            let mut ids = Vec::new();
            for js in &jobs {
                let Some(j) = js.job.as_deref() else { continue };
                ids.push(j.id.clone());
                let key = rush_state::key(&p.name, &j.id);
                seen.insert(key.clone());
                claimed.insert(j.session_id.clone());
                let mut a = Agent {
                    kind: p.kind.clone(),
                    job: j.clone(),
                    key: key.clone(),
                    acct: p.clone(),
                    display_name: j.name.clone(),
                    ..Agent::default()
                };
                let mut st = js.state.as_str();
                if let Some(ss) = by_job.get(j.id.as_str()) {
                    st = apply_status(&mut a, st, ss);
                }
                if st == "running" {
                    st = "done"; // only a busy session makes it work
                }
                a.job.state = State::from_word(st);
                if let Some(&t) = self.nudged.get(&key) {
                    if now - t > 20 * SECOND || j.updated_at > t && js.state == "working" {
                        self.nudged.remove(&key);
                    } else if !a.job.live() {
                        a.job.state = State::Working;
                        a.job.needs.clear();
                        a.checking = false;
                        a.job.detail.clear();
                    }
                }
                overlay(&self.store.overlay, &mut a, j.updated_at, true);
                a.pinned = pins.get(&j.id).is_some_and(|&n| n > 0);
                a.worker = workers.get(&j.id).copied();
                // A job's worktree, not its cwd, is where it actually runs.
                a.job.cwd = job_cwd(&j.cwd, &j.worktree_path).to_string();
                (a.repo, a.branch) = git_for(&mut self.git, &a.job.cwd, now);
                if a.branch.is_empty() && !j.worktree_branch.is_empty() {
                    // The agent's record of the branch it made the
                    // worktree on, for before the checkout exists to read.
                    a.branch.clone_from(&j.worktree_branch);
                }
                a.spend = self.spend_of(&key, p.kind.as_str(), &j.transcript_path);
                if !j.transcript_path.is_empty()
                    && (a.job.live() || a.pid != 0 || now - j.updated_at < 24 * HOUR)
                {
                    // Its process isn't always known, so it's never taken
                    // as gone.
                    (a.subs, a.subagents) = self.subagents(
                        &p.kind,
                        &key,
                        &j.transcript_path,
                        false,
                        false,
                        None,
                        0,
                        now,
                    );
                }
                for u in &a.spend.prs {
                    // Only PRs its agent linked to a session; a URL merely
                    // mentioned in a transcript is not this agent's PR.
                    if let Some(pr) = prs.get(u) {
                        let mut pr = pr.clone();
                        pr.url.clone_from(u);
                        a.prs.push(pr);
                    }
                }
                if let Some(w) = a.worker {
                    a.pid = w;
                    // A roster left behind by a crashed daemon names pids
                    // that are gone or reused; only a live process of the
                    // agent's program counts.
                    if let Some(t) = &tab
                        && !is_program_pid(&self.reg, t, a.pid, p.kind.as_str())
                    {
                        a.pid = 0;
                        a.worker = None;
                    }
                }
                if tab.is_some() && a.job.live() && a.pid == 0 {
                    a.job.state = State::Stopped;
                    a.job.detail = "lost its process".into();
                }
                self.sample(tab.as_mut(), &mut a);
                count(&mut av, &a);
                snap.agents.push(a);
            }
            for ss in &sessions {
                if !ss.interactive
                    || ss.id.len() < 8
                    || !ss.id.is_char_boundary(8)
                    || tab
                        .as_ref()
                        .is_some_and(|t| !is_program_pid(&self.reg, t, ss.pid, p.kind.as_str()))
                    || ours.contains(&ss.id)
                    || ours_pid.contains(&ss.pid)
                {
                    continue;
                }
                let key = rush_state::key(&p.name, &format!("i:{}", &ss.id[..8]));
                seen.insert(key.clone());
                let working = ss.status == "busy" || ss.status == "shell";
                let transcript = self.transcript_of(p, &ss.cwd, &ss.id, now);
                let (headless, unstored) = self.is_print(tab.as_deref_table(), ss.pid);
                if unstored {
                    continue; // a one-shot print run keeps no transcript to open
                }
                if headless && crate::machine::spawn_of(tab.as_deref_table(), ss.pid, &parents) != 0
                {
                    spawned.push((key, ss.pid));
                    continue;
                }
                let mut a = Agent {
                    kind: p.kind.clone(),
                    key: key.clone(),
                    acct: p.clone(),
                    display_name: ss.name.clone(),
                    interactive: true,
                    headless,
                    pid: ss.pid,
                    ..Agent::default()
                };
                let j = &mut a.job;
                j.id = ss.id[..8].to_string();
                j.account.clone_from(&p.name);
                j.name.clone_from(&ss.name);
                j.state = if working { State::Working } else { State::Idle };
                j.cwd.clone_from(&ss.cwd);
                j.session_id.clone_from(&ss.id);
                j.created_at = ss.created_at;
                j.updated_at = ss.updated_at;
                j.transcript_path = transcript;
                if !working {
                    j.detail = if headless {
                        "run by another program"
                    } else {
                        "open in a terminal"
                    }
                    .into();
                }
                if Path::new(&ss.cwd) == rush_state::dir().join("advisor") {
                    // rush's own advisor at work (advisor.Dir), not yours.
                    a.advisor = true;
                    a.display_name = "✦ advisor".into();
                    a.job.detail = "looking over your sessions for savings".into();
                    if let Some(pr) = tab.as_ref().and_then(|t| t.procs.get(&ss.pid))
                        && cmdline_of(self.procs.as_ref(), &mut self.args, pr)
                            .contains("--model opus")
                    {
                        a.job.detail = "checking a saving it found".into();
                    }
                }
                overlay(&self.store.overlay, &mut a, 0, false);
                a.spend = self.spend_of(&key, p.kind.as_str(), &a.job.transcript_path);
                // ss.cwd is only ever where the session started; its own
                // transcript's cwd says where it last actually worked.
                let mut dir = ss.cwd.clone();
                if !a.spend.dir.is_empty() && self.follows(&dir, &a.spend.dir, now) {
                    a.spend.dir.as_str().clone_into(&mut dir);
                }
                (a.repo, a.branch) = git_for(&mut self.git, &dir, now);
                a.job.cwd = dir;
                let tp = a.job.transcript_path.clone();
                (a.subs, a.subagents) =
                    self.subagents(&p.kind, &key, &tp, false, false, None, 0, now); // listed only while its process runs
                self.sample(tab.as_mut(), &mut a);
                count(&mut av, &a);
                snap.agents.push(a);
            }
            if self.idle_rows.is_empty() {
                // The first reading: every row made, none kept yet.
                self.look_ahead(p, &hosted);
            }
            whole.at_hosted = snap.agents.len();
            whole.av = Some(av.clone());
            whole.profile = Some(p.clone());
            for info in hosted.iter().filter(|i| i.kind == p.kind.as_str()) {
                let a = self.hosted_agent(p, info, tab.as_mut(), now);
                count(&mut av, &a);
                snap.agents.push(a);
            }
            read.push((ad.clone(), p.clone(), ids));
            whole.at_past = snap.agents.len();
            if !skip_past {
                // Past rows are kept from one reading to the next.
                for a in self.past_agents(ad, p, &claimed, &mut seen, now) {
                    av.agents += 1;
                    av.spend += a.spend.cost;
                    av.today += a.spend.today;
                    snap.agents.push(a);
                }
                let since = self
                    .whole_past
                    .as_ref()
                    .filter(|(d, _)| *d == p.dir)
                    .map_or(0, |(_, v)| *v);
                whole.past_ver = ad
                    .discoverer()
                    .and_then(|d| d.past_changes(p, since))
                    .map(|(v, _)| v);
                if let Some(v) = whole.past_ver {
                    self.whole_past = Some((p.dir.clone(), v));
                }
            }
            whole.at_after = snap.agents.len();
            snap.accounts.push(av);
        }
        // The host names the row, its own provider profile locates the files.
        for info in hosted.iter().filter(|i| i.kind != home_kind.as_str()) {
            let p = self.host_profile(info);
            let a = self.hosted_agent(&p, info, tab.as_mut(), now);
            snap.agents.push(a);
        }
        let others = self.other_agents(
            home_kind.as_str(),
            &mut claimed,
            &mut seen,
            now,
            skip_past,
            &mut read,
        );
        let at_end = snap.agents.len();
        snap.agents.extend(others);
        self.finish_subs(&mut snap.agents);
        self.read = read;
        if self.incremental && sample && !self.quick && home.is_some() {
            // Kept as they are now, for the readings after that read only
            // rush's sessions again (they're between).
            let a = &snap.agents;
            whole.before = a[..whole.at_hosted].to_vec();
            whole.past = a[whole.at_past..whole.at_after].to_vec();
            whole.others = a[at_end..].to_vec();
            whole.ok = a[..whole.at_hosted]
                .iter()
                .chain(&a[whole.at_past..whole.at_after])
                .chain(&a[at_end..])
                .all(partial::keeps);
            whole.at = now;
            whole.skip_past = skip_past;
            whole.priced = self.priced;
            whole.hosted_ids = hosted.iter().map(|i| i.id.clone()).collect();
            // rush's sessions asleep or stopped, as made: kept while their
            // info holds.
            let home_kind = whole
                .profile
                .as_ref()
                .map(|p| p.kind.as_str())
                .unwrap_or("");
            let ours = hosted.iter().filter(|i| i.kind == home_kind);
            let theirs = hosted.iter().filter(|i| i.kind != home_kind);
            let rows = a[whole.at_hosted..whole.at_past]
                .iter()
                .zip(ours)
                .chain(a[whole.at_after..at_end].iter().zip(theirs));
            whole.idle = rows
                .filter(|(_, i)| partial::idle(i))
                .map(|(r, i)| (i.id.clone(), Box::new((i.clone(), r.clone()))))
                .collect();
            whole.claims = claims;
            whole.claimed = claimed;
            whole.spawned = spawned.clone();
            whole.live = std::mem::take(&mut self.live_read);
            whole.kept = whole
                .before
                .iter()
                .chain(&whole.past)
                .chain(&whole.others)
                .map(|a| a.key.clone())
                .collect();
            self.whole = Some(Box::new(whole));
        }
        self.tail(snap, tab, hosted, spawned, parents, now, sample)
    }

    /// What every reading does with its rows once they're made: those
    /// sessions' shells ran folded into them, those hidden left out, the
    /// logins and machine, each row's scratch, checkout, pull request and
    /// compaction, newest first.
    #[allow(clippy::too_many_arguments)]
    fn tail(
        &mut self,
        mut snap: Snapshot,
        mut tab: Option<Table>,
        hosted: Arc<Vec<HostInfo>>,
        spawned: Vec<(String, Pid)>,
        mut parents: HashSet<Pid>,
        now: Ms,
        sample: bool,
    ) -> Snapshot {
        // What each row's subagents were counted under is kept while the
        // row is read, folded into its parent's or not.
        let listed: HashSet<String> = snap.agents.iter().map(|a| a.key.clone()).collect();
        let spawned = self.hosted_spawns(&hosted, &snap.agents, spawned);
        let agents = std::mem::take(&mut snap.agents);
        snap.agents = self.fold_spawns(tab.as_deref_table(), agents, spawned, &mut parents);
        let agents = std::mem::take(&mut snap.agents);
        snap.agents = self.fold_retired(agents, now);
        let hidden = &self.store.overlay.hidden;
        if !hidden.is_empty() {
            snap.agents.retain(|a| !hidden.contains_key(&a.key));
        }
        if let Some(root) = snap.accounts.first() {
            let using = self
                .using_login
                .as_ref()
                .map(|f| f(&self.store.config))
                .unwrap_or_default();
            snap.logins = logins(
                &self.store.config,
                root,
                &using,
                &self.fetched,
                &mut self.burns,
                now,
            );
        }
        if let Some(mut t) = tab.take() {
            snap.machine = self.machine_of(&mut t, &snap.agents);
            let t = Arc::new(t);
            self.prev_tab = Some(t.clone());
            snap.table = Some(t);
        }
        self.temp.save();
        self.save_links();
        let gh = self.gh.clone();
        let skip_past = self.handle.skip_past.load(Ordering::Relaxed);
        let alone = self.alone.clone().filter(|_| skip_past);
        for a in &mut snap.agents {
            a.temp = self.temp.bytes(&a.key);
            if a.temp > 0 {
                a.scratch = temp_dirs(&self.reg, a);
            }
            if !a.repo.is_empty() {
                let m = main_checkout_in(&a.repo, &mut self.roots);
                a.root = if m.is_empty() { a.repo.clone() } else { m };
            }
            let shown = alone.as_ref().is_none_or(|id| a.rush && a.job.id == *id);
            crate::pr::find_pr(a, gh.as_ref().filter(|_| shown), now);
        }
        self.compactions(&mut snap.agents, &hosted, now);
        self.subs.retain(|k, _| listed.contains(k)); // a row no longer listed: its runs' reader goes
        // Each row's age worked out once, and the rows moved once.
        snap.agents.sort_by_cached_key(|a| a.age(now));
        // Grown a row at a time and held until the next reading: only
        // what it uses.
        snap.agents.shrink_to_fit();
        if sample {
            self.keep(&snap);
        }
        snap.hosted = hosted;
        snap
    }

    /// Forgets the command lines and print modes of processes gone.
    fn forget_gone(&mut self, tab: &Table) {
        self.args.retain(|pid, _| tab.procs.contains_key(pid));
        self.print.retain(|pid, _| tab.procs.contains_key(pid));
    }

    /// An agent with a process: its tree's memory, CPU and process count.
    pub(crate) fn sample(&self, tab: Option<&mut Table>, a: &mut Agent) {
        let Some(tab) = tab else { return };
        if a.pid == 0 {
            return;
        }
        tab.fill(self.prev_tab.as_deref(), &[a.pid]);
        let (mem, cpu, n) = tab.sum(a.pid, &HashSet::<Pid>::new());
        (a.mem, a.cpu, a.procs) = (mem, cpu as f32, n as u32);
    }

    /// Whether pid runs print mode, reading its arguments once a process.
    fn is_print(&mut self, tab: Option<&Table>, pid: Pid) -> (bool, bool) {
        let start = tab.and_then(|t| t.procs.get(&pid)).map(|p| p.start);
        if let Some(s) = start
            && let Some(&(st, p, u)) = self.print.get(&pid)
            && st == s
        {
            return (p, u);
        }
        let r = is_print(&self.procs.args(pid));
        if let Some(s) = start {
            self.print.insert(pid, (s, r.0, r.1));
        }
        r
    }

    /// Whether a row in cwd goes where its transcript last worked, dir: a
    /// checkout, or a folder above its own.
    fn follows(&mut self, cwd: &str, dir: &str, now: Ms) -> bool {
        if !git_for(&mut self.git, dir, now).0.is_empty() {
            return true;
        }
        cwd.is_empty() || (cwd.starts_with(dir) && cwd.as_bytes().get(dir.len()) == Some(&b'/'))
    }

    /// Where a session's conversation is now: under the folder it started
    /// in, or, once entering a worktree has moved it, wherever it was
    /// found, remembered so it's looked for only once.
    fn transcript_of(&mut self, p: &Profile, cwd: &str, sid: &str, _now: Ms) -> String {
        let k = FoundKey {
            kind: p.kind.0.clone(),
            name: p.name.clone(),
            dir: p.dir.clone(),
            cwd: cwd.to_string(),
            sid: sid.to_string(),
        };
        if let Some((path, at)) = self.found.get(&k)
            && self.fresh(Path::new(path), *at)
        {
            let path = path.clone();
            self.sub_watch.push(PathBuf::from(&path));
            return path;
        }
        if let Some(found) = self.moved.get(sid).cloned()
            && Path::new(&found).exists()
        {
            self.found_at(k, &found);
            return found;
        }
        let at = self.reg.transcript_path(p.kind.as_str(), p, cwd, sid);
        if !at.is_empty() && Path::new(&at).exists() {
            self.moved.remove(sid);
            self.unfound.remove(sid);
            self.found_at(k, &at);
            return at;
        }
        self.found.remove(&k);
        let t = clock_now();
        let (next, wait) = self.unfound.get(sid).copied().unwrap_or((0, 0));
        if next != 0 && t < next {
            return at;
        }
        let Some(tr) = self
            .reg
            .session_reader(p.kind.as_str(), |a| a.transcripts().is_some())
        else {
            return at;
        };
        let Some(ts) = tr.transcripts() else {
            return at;
        };
        let found = ts.find_transcript(p, cwd, sid);
        if !found.is_empty() && found != at {
            self.moved.insert(sid.to_string(), found.clone());
            self.unfound.remove(sid);
            return found;
        }
        self.moved.remove(sid);
        // Each look globs every project's folder: one still not found is
        // looked for half as often, down to every ten minutes.
        let wait = (2 * wait).clamp(10 * SECOND, 10 * MINUTE);
        self.unfound.insert(sid.to_string(), (t + wait, wait));
        if found.is_empty() { at } else { found }
    }

    /// Looks for the transcripts transcript_of is about to look for
    /// under every project, for p's rush sessions, all at once, and
    /// leaves what it found where transcript_of takes it: one look at
    /// each project folder for them all, not one per session (a list's
    /// first reading looks for hundreds, those Claude Code has cleared
    /// away). Rust-only: Go looks for each in turn.
    fn look_ahead(&mut self, p: &Profile, hosted: &[HostInfo]) {
        let t = clock_now();
        let want: Vec<(&str, &str)> = hosted
            .iter()
            .filter(|i| i.kind == p.kind.as_str())
            .map(|i| (i.cwd.as_str(), i.session_id.as_str()))
            .filter(|(cwd, sid)| {
                let k = FoundKey {
                    kind: p.kind.0.clone(),
                    name: p.name.clone(),
                    dir: p.dir.clone(),
                    cwd: cwd.to_string(),
                    sid: sid.to_string(),
                };
                !self
                    .found
                    .get(&k)
                    .is_some_and(|(path, at)| self.fresh(Path::new(path), *at))
                    && !self.moved.contains_key(*sid)
                    && self
                        .unfound
                        .get(*sid)
                        .is_none_or(|&(next, _)| next == 0 || t >= next)
            })
            .collect();
        if want.len() < 2 {
            return;
        }
        let Some(tr) = self.reg.get(p.kind.as_str()) else {
            return;
        };
        let Some(ts) = tr.transcripts() else {
            return;
        };
        let found = ts.find_transcripts(p, &want);
        for ((cwd, sid), found) in want.into_iter().zip(found) {
            let at = self.reg.transcript_path(p.kind.as_str(), p, cwd, sid);
            if found.is_empty() {
                // As transcript_of takes one looked for and not found.
                self.moved.remove(sid);
                let (_, wait) = self.unfound.get(sid).copied().unwrap_or((0, 0));
                let wait = (2 * wait).clamp(10 * SECOND, 10 * MINUTE);
                self.unfound.insert(sid.to_string(), (t + wait, wait));
            } else if found != at {
                self.moved.insert(sid.to_string(), found);
                self.unfound.remove(sid);
            }
        }
    }

    /// Keeps path, just seen there, as k's transcript, watched from now.
    fn found_at(&mut self, k: FoundKey, path: &str) {
        let c = self.checked();
        self.found.insert(k, (path.to_string(), c));
        self.sub_watch.push(PathBuf::from(path));
    }

    /// Counts the subagent runs the reading's rows left pending, side by
    /// side, each as subagents would have counted it, and gives each row
    /// (and the finished row kept for it) what it counted. Rust-only: Go
    /// counts each row's as it makes it.
    fn finish_subs(&mut self, agents: &mut [Agent]) {
        let Some(pending) = self.pending_subs.take() else {
            return;
        };
        if pending.is_empty() {
            return;
        }
        let done = rush_core::par::map_with(
            pending,
            || (),
            |_, mut j| {
                if let Some(runs) = &mut j.e.runs {
                    runs.set_gone(j.gone);
                    runs.set_alive(j.alive);
                    runs.set_now(j.on.clone());
                    runs.set_since(j.since);
                    j.e.st = runs.stats(&j.transcript, j.now);
                    j.e.tiles = subagent_tiles(&j.transcript, &runs.running());
                }
                let e = &mut j.e;
                (e.at, e.dir, e.main, e.gone, e.since) = (j.now, j.dir, j.main, j.gone, j.since);
                e.alive = j.alive;
                e.on.clone_from(&j.on);
                j
            },
        );
        let mut got: HashMap<String, (SubagentStats, Vec<SubagentTile>)> = HashMap::new();
        for j in done {
            got.insert(j.key.clone(), (j.e.st, j.e.tiles.clone()));
            self.subs.insert(j.key, j.e);
        }
        for a in agents.iter_mut() {
            if let Some((st, tiles)) = got.get(&a.key) {
                (a.subs, a.subagents) = (*st, tiles.clone());
            }
        }
        for r in self.idle_rows.values_mut() {
            if let Some((st, tiles)) = got.get(&r.row.key) {
                (r.row.subs, r.row.subagents) = (*st, tiles.clone());
            }
        }
    }

    /// Counts an agent's subagent runs, and those still working. Whether
    /// one is working is read from the transcripts: its call without a
    /// result, or a background launch not yet reported done, unless gone
    /// says the session's process is known to have exited, or since that
    /// it started again after a run last wrote (the restart cut it off).
    /// It's counted again when a run started (the folder changed), when
    /// the transcript grew, when some were working, or after 30s.
    #[allow(clippy::too_many_arguments)]
    fn subagents(
        &mut self,
        k: &rush_core::adapter::Kind,
        key: &str,
        transcript: &str,
        gone: bool,
        alive: bool,
        on: Option<Arc<RunsNow>>,
        since: Ms,
        now: Ms,
    ) -> (SubagentStats, Vec<SubagentTile>) {
        let Some(ad) = self
            .reg
            .session_reader(k.as_str(), |a| a.run_follower().is_some())
        else {
            return Default::default();
        };
        let Some(f) = ad.run_follower() else {
            return Default::default();
        };
        if transcript.is_empty() {
            return Default::default();
        }
        let sub = PathBuf::from(f.subagents_dir(transcript));
        let sess = sub.parent().map(Path::to_path_buf).unwrap_or_default();
        let proj = Path::new(transcript)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let mut e = self.subs.remove(key).unwrap_or_default();
        let mut ok = !e.transcript.is_empty();
        if ok && e.transcript != transcript {
            e = SubsEntry::default(); // another conversation: counted afresh
            ok = false;
        }
        // Watched and quiet since they were looked at, the folder and the
        // transcript are as they were.
        if ok && e.none && self.fresh(&proj, e.chk) && (e.no_sess || self.fresh(&sess, e.chk)) {
            self.sub_watch.push(sess);
            self.sub_watch.push(proj);
            self.subs.insert(key.to_string(), e);
            return Default::default();
        }
        let (dir, main);
        if ok && !e.none && self.fresh(&sub, e.chk) && self.fresh(Path::new(transcript), e.chk) {
            (dir, main) = (e.dir, e.main);
        } else {
            let chk = self.checked();
            let Some(d) = mtime(&sub) else {
                let no_sess = !sess.exists();
                self.subs.insert(
                    key.to_string(),
                    SubsEntry {
                        chk,
                        none: true,
                        no_sess,
                        transcript: transcript.to_string(),
                        ..SubsEntry::default()
                    },
                );
                self.sub_watch.push(sess);
                self.sub_watch.push(proj);
                return Default::default();
            };
            dir = d;
            main = std::fs::metadata(transcript).map_or(0, |m| m.len());
            if ok && e.none {
                e = SubsEntry::default(); // a folder now: counted afresh
                ok = false;
            }
            e.chk = chk;
            e.transcript = transcript.to_string();
        }
        self.sub_watch.push(sub);
        self.sub_watch.push(PathBuf::from(transcript));
        if self.quick {
            let r = if !ok || e.runs.is_none() {
                Default::default()
            } else {
                (e.st, e.tiles.clone())
            };
            self.subs.insert(key.to_string(), e);
            return r;
        }
        let working = e.st.direct + e.st.nested > 0;
        if ok
            && e.runs.is_some()
            && e.dir == dir
            && e.main == main
            && e.gone == gone
            && e.alive == alive
            && e.on == on
            && e.since == since
            && now - e.at < 30 * SECOND
            && (!working || now - e.at < 3 * SECOND)
        {
            let r = (e.st, e.tiles.clone());
            self.subs.insert(key.to_string(), e);
            return r;
        }
        if e.runs.is_none() {
            e.runs = f.subagent_runs();
        }
        if e.runs.is_some()
            && let Some(p) = self.pending_subs.as_mut()
        {
            // Counted with the reading's others, side by side (finish_subs).
            p.push(PendingSubs {
                key: key.to_string(),
                e,
                transcript: transcript.to_string(),
                gone,
                alive,
                on,
                since,
                now,
                dir,
                main,
            });
            return Default::default();
        }
        match &mut e.runs {
            Some(runs) => {
                runs.set_gone(gone);
                runs.set_alive(alive);
                runs.set_now(on.clone());
                runs.set_since(since);
                e.st = runs.stats(transcript, now);
                e.tiles = subagent_tiles(transcript, &runs.running());
            }
            None => {
                // An adapter that only counts its subagents.
                e.st = f.count_subagents(transcript, now);
                e.tiles.clear();
            }
        }
        (e.at, e.dir, e.main, e.gone, e.since) = (now, dir, main, gone, since);
        e.alive = alive;
        e.on = on;
        let r = (e.st, e.tiles.clone());
        self.subs.insert(key.to_string(), e);
        r
    }

    /// Keep the host's stable row key, but read its own harness profile.
    /// branches() has already loaded the saved config in this reading.
    fn host_profile(&mut self, info: &HostInfo) -> Profile {
        let mut p = Profile {
            kind: info.kind.as_str().into(),
            name: info.account.clone(),
            ..Profile::default()
        };
        if !info.is_remote() {
            p.dir = self.config(info).map(|c| c.account.dir).unwrap_or_default();
            if p.dir.is_empty()
                && let Some(a) = self.reg.get(&info.kind)
            {
                let profiles = self.reg.profiles_of(&a);
                if let Some(profile) = profiles
                    .iter()
                    .find(|x| x.name == p.name)
                    .or_else(|| (profiles.len() == 1).then(|| &profiles[0]))
                {
                    p.dir.clone_from(&profile.dir);
                }
            }
        }
        p
    }

    /// A rush session's row, with what you've set on it.
    fn hosted_agent(
        &mut self,
        p: &Profile,
        info: &HostInfo,
        tab: Option<&mut Table>,
        now: Ms,
    ) -> Agent {
        let mut a = self.hosted_base(p, info, tab, now);
        // Looked at since it finished, not since its host last wrote: a
        // finished session's file is written again and again (its spend,
        // a restart), and each write had it unread once more (Rust-only).
        let at = a.job.updated_at;
        overlay(&self.store.overlay, &mut a, at, true);
        a.spend = self.spend_of(&a.key, a.kind.as_str(), &a.job.transcript_path);
        // The host follows its agent's own cwd, which a Bash cd never
        // moves; the transcript sees the cd. Whichever moved last wins
        // (fleet.go:1050-1057): a move with no time never does.
        if !a.spend.dir.is_empty() {
            let d = a.spend.dir.to_string();
            let cwd = a.job.cwd.clone();
            if cwd.is_empty()
                || d != cwd && a.spend.dir_at > info.cwd_at && self.follows(&cwd, &d, now)
            {
                a.job.cwd = d;
                (a.repo, a.branch) = git_for(&mut self.git, &a.job.cwd, now);
            }
        }
        // A transcript is priced call by call; the host's own figure is
        // only for agents that leave none, or a row no scan prices (one
        // put away). Rust-only: Go took the host's until the first scan
        // (fleet.go:1058), but a host before Rust's summed its agent's
        // running total again on every restart (host agent.go:52, :572),
        // so its saved figure can be far out ($506,066 of one session):
        // before the first scan, a row it will price waits for it.
        if !a.spend.ready
            && a.spend.cost < info.cost_usd
            && (self.priced || !self.prices(a.kind.as_str(), &a.job.transcript_path))
        {
            a.spend.cost = info.cost_usd;
        }
        a
    }

    /// Whether a row's transcript is priced: it has one, and its agent's
    /// adapter reads spend.
    fn prices(&self, kind: &str, transcript: &str) -> bool {
        !transcript.is_empty()
            && self
                .reg
                .get(kind)
                .is_some_and(|r| r.spend_reader().is_some())
    }

    /// Finished hosted rows are often hundreds: one is made again only
    /// when its host says something new, or after PAST_EVERY.
    fn hosted_base(
        &mut self,
        p: &Profile,
        info: &HostInfo,
        tab: Option<&mut Table>,
        now: Ms,
    ) -> Agent {
        let idle = info.state == "stopped" || info.sleeping;
        if idle
            && !self.quick
            && let Some(e) = self.idle_rows.get(&info.id)
            && e.print == idle_print(p, info)
            && now - e.at < PAST_EVERY
        {
            return e.row.clone();
        }
        let watched = self.sub_watch.len();
        // When its agent last started: its host's start, or its agent's
        // own process's if that started again since (a restart, or the
        // agent alone). A run that last wrote before died with the one
        // before.
        let agent_proc = tab
            .as_deref()
            .filter(|_| info.claude_pid > 0)
            .and_then(|t| t.procs.get(&info.claude_pid));
        // Its agent's process seen running: its runs the transcripts call
        // running are, however long they're quiet (Rust-only).
        let alive = agent_proc.is_some();
        let agent_start = agent_proc
            .and_then(|p| p.start.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as Ms);
        let since = info.started_at.max(agent_start);
        let mut a = self.hosted(p, info, tab, now);
        if !a.job.transcript_path.is_empty() {
            let gone =
                a.pid == 0 || info.proto >= 3 && info.claude_pid == 0 && info.state != "working";
            let (k, key, tp) = (
                a.acct.kind.clone(),
                a.key.clone(),
                a.job.transcript_path.clone(),
            );
            let alive = alive && !gone;
            // Its agent's own list of what runs, when its host keeps one.
            let on = (info.proto >= 3 && self.reg.reads_as_claude(k.as_str()) && !info.is_remote())
                .then(|| {
                    Arc::new(RunsNow {
                        ids: info.background.iter().map(|t| t.id.clone()).collect(),
                        in_turn: matches!(info.state.as_str(), "working" | "blocked"),
                        names: Arc::new(info.sub_names.clone()),
                    })
                });
            (a.subs, a.subagents) =
                self.subagents(&k, &key, &tp, gone, alive, on.clone(), since, now);
            if let Some(on) = on {
                for t in &mut a.subagents {
                    on.rename(&t.id, &mut t.description);
                }
            }
        }
        if idle {
            // Read again on its own clock, an idle row's files aren't
            // watched.
            self.sub_watch.truncate(watched);
        }
        if idle && !self.quick {
            self.idle_rows.insert(
                info.id.clone(),
                Box::new(IdleRow {
                    print: idle_print(p, info),
                    at: now,
                    row: a.clone(),
                }),
            );
        } else {
            self.idle_rows.remove(&info.id);
        }
        a
    }

    /// A rush session's info as a row.
    fn hosted(&mut self, p: &Profile, info: &HostInfo, tab: Option<&mut Table>, now: Ms) -> Agent {
        let mut st = match info.state.as_str() {
            // A finished task's notice reached it idle: the agent is already
            // on the turn that takes it up, which the host calls working
            // only once the model's first message is back, often 20 s on.
            // Without this the row sits in Finished meanwhile. A notice
            // stamped before its last turn ended went into that turn
            // (host.go:267); one nothing comes of is a finish again after
            // the host's own bound (rush-host's UNANSWERED_FOR). Rust-only.
            "idle"
                if info.waking != 0
                    && info.waking >= info.idle_since
                    && now - info.waking < WAKING_FOR =>
            {
                "working"
            }
            "idle" | "starting" => "done",
            "" => "stopped",
            s => s,
        };
        let name = if !info.name.is_empty() {
            info.name.clone()
        } else if !info.detail.is_empty() {
            info.detail.clone()
        } else {
            format!("rush session {}", info.id)
        };
        let mut j = Job {
            id: info.id.clone(),
            account: p.name.clone(),
            name: name.clone(),
            detail: info.detail.clone(),
            needs: info.needs.clone(),
            cwd: info.cwd.clone(),
            session_id: info.session_id.clone(),
            created_at: info.started_at,
            updated_at: info.updated_at,
            host_exe: info.exe_mod,
            ..Job::default()
        };
        if info.idle_since != 0 {
            j.updated_at = info.idle_since; // a restart while it waits isn't a finish
        }
        // What you sent stuck behind a turn says so instead (below).
        let mut at_work = st == "working" && info.queue_stuck == 0 && info.decisions.is_some();
        if let Some(d) = &info.decisions
            && (st == "done" || at_work)
        {
            // Its turn ended asking you to decide: it waits on you, as a
            // question would. Go only asked this of a finished turn, so an
            // agent woken by news left the card open and sat in Working.
            st = "blocked";
            if j.needs.is_empty() {
                j.needs = needs_decisions(d);
            }
        }
        if info.queue_stuck != 0 && info.state == "working" && j.needs.is_empty() {
            // What you sent waits on a turn that won't take it: only you
            // stopping the turn gets it there.
            st = "blocked";
            j.needs = STUCK_NEEDS.into();
        }
        if !info.is_remote() && !p.dir.is_empty() && !info.session_id.is_empty() {
            j.transcript_path = self.transcript_of(p, &info.cwd, &info.session_id, now);
        }
        // What it runs in the background, as the agent's own background
        // sessions record theirs, so the list says so alike.
        for t in &info.background {
            if info.left_running(t, now) {
                continue;
            }
            j.in_flight += 1;
            // A subagent's own command is its work, said with it, not one
            // of the session's tasks: else 3 subagents with a command each
            // read as "3 subagents running, 3 tasks running" (Rust-only).
            if !t.parent.is_empty() {
                continue;
            }
            let kind = background_kind(&t.kind);
            if kind == "agent" {
                j.subagents += 1;
            }
            j.running.push(Task {
                id: t.id.clone(),
                kind: kind.into(),
                label: t.label.clone(),
                started_at: t.started_at,
            });
            j.background.push(format!("{kind}\x00{}", t.label));
        }
        if let Some(l) = &info.limit {
            j.detail = "usage limit".into();
            if l.resets_at != 0 {
                j.detail += &format!(" · resets {}", clock(l.resets_at));
            }
            if l.ask {
                st = "blocked";
                at_work = false;
                j.needs = "continue when the limit resets?".into();
            }
        } else if let Some(r) = info.retry.as_ref().filter(|r| r.gave_up) {
            j.detail = format!("API error · {}", r.why);
        } else if info.retry.as_ref().is_some_and(|r| r.offline) {
            j.detail = "offline · continues when the network is back".into();
        } else if info.retry.as_ref().is_some_and(|r| r.proof) {
            j.detail = "API error · continues once the connection holds".into();
        } else if let Some(r) = &info.retry {
            j.detail = format!("API error · retry {} of {}", r.attempt, r.max);
        } else if let Some(aw) = info.away.as_ref().filter(|_| st == "done") {
            j.detail = away_detail(aw, &info.detail, now);
        } else if !info.error.is_empty() && st == "done" {
            j.detail = "stopped mid-turn · your next message resumes it".into();
        } else if info.lost && info.lost_idle {
            j.detail = "its host went away · bringing it back".into();
        } else if info.lost {
            j.detail = "its host went away mid-turn · bringing it back".into();
        } else if info.stalled != 0 && info.state == "working" {
            j.detail = format!(
                "stalled · nothing from the model for {}m",
                (now - info.stalled) / MINUTE
            );
        }
        crate::emeritus::retired_detail(info, &mut j);
        j.state = State::from_word(st);
        let blocked = j.state == State::Blocked;
        let mut a = Agent {
            key: rush_state::key(&p.name, &format!("a:{}", info.id)),
            acct: Profile {
                kind: rush_core::adapter::Kind::from(info.kind.as_str()),
                name: p.name.clone(),
                dir: p.dir.clone(),
            },
            kind: rush_core::adapter::Kind::from(info.kind.as_str()),
            display_name: name,
            rush: true,
            profile: info.profile.clone(),
            started_by: info.started_by.clone(),
            own_pay: info.own_pay,
            limited: info.limit.as_ref().map(|_| {
                Box::new(Limited {
                    model: info.model.clone(),
                })
            }),
            why: info.meta.get("why").cloned().unwrap_or_default(),
            peer: info.remote.clone(),
            decides: blocked && info.decisions.is_some(),
            at_work,
            lineage: crate::emeritus::lineage_of(info),
            work: info.work,
            job: j,
            ..Agent::default()
        };
        if info.state == "working" {
            a.stalled = info.stalled;
        }
        if a.decides
            && let Some(d) = &info.decisions
        {
            for h in d {
                a.decisions_key += h;
                a.decisions_key.push('\x1f');
            }
        }
        // Idle before its first turn, a new agent hasn't finished anything:
        // not your turn. Nor is one away or looping.
        let done = a.job.state == State::Done;
        a.seen = done && info.idle_since == 0 || done && info.away.as_ref().is_some_and(|w| w.on());
        // A sleeping host has gone; its pid is the one it had. A process
        // table that read nothing (the sysctl failed, as it can on a
        // machine short of memory) says nothing of it: its host answered
        // the list's kill(0) (hostfiles' alive), so it's taken as running,
        // and a session blocked on you stays under Needs you (Rust-only).
        if info.state != "stopped"
            && !info.sleeping
            && info.host_pid > 0
            && tab
                .as_ref()
                .is_none_or(|t| t.procs.is_empty() || t.procs.contains_key(&info.host_pid))
        {
            a.pid = info.host_pid;
        }
        if !info.is_remote() {
            // Another machine's: no folder or process here is its.
            a.workspace = info.workspace.clone().map(Box::new);
            (a.repo, a.branch) = git_for(&mut self.git, &info.cwd, now);
            a.left.clone_from(&info.left);
            self.sample(tab, &mut a);
        }
        a
    }

    /// The conversations rush sessions left behind when rewound: each
    /// session shows them itself.
    fn branches(&mut self, hosted: &[HostInfo], claimed: &mut HashSet<String>) {
        // The first reading reads them all side by side, as `config` would
        // read each; later ones read only those that changed, or are new,
        // one by one.
        if self.files.is_empty() && !hosted.is_empty() {
            let at = self.checked();
            let ids: Vec<String> = hosted.iter().map(|i| i.id.clone()).collect();
            let paths: Vec<PathBuf> = ids
                .iter()
                .map(|id| host_root().join(id).join("config.json"))
                .collect();
            let stats = rush_core::par::map_with(
                paths.clone(),
                || (),
                |_, p| match std::fs::metadata(&p) {
                    Ok(m) => (m.modified().ok(), m.len() as i64),
                    Err(_) => (None, -1),
                },
            );
            let configs = self.hosts.configs(&ids);
            for ((path, (modified, size)), v) in paths.into_iter().zip(stats).zip(configs) {
                self.files.insert(
                    path,
                    FileMemo {
                        modified,
                        size,
                        v,
                        at,
                    },
                );
            }
        }
        for info in hosted {
            if let Some(cfg) = self.config(info) {
                claimed.extend(cfg.branches);
            }
        }
    }

    /// The config a session was started with, read again only when it's
    /// changed.
    fn config(&mut self, info: &HostInfo) -> Option<HostConfig> {
        let path = host_root().join(&info.id).join("config.json");
        if let Some(e) = self.files.get(&path)
            && (info.state == "stopped"
                || self.fresh(path.parent().unwrap_or(Path::new("/")), e.at))
        {
            // Only its running host writes it, by renaming it in, which
            // its watched folder tells.
            return e.v.clone();
        }
        let (modified, size) = match std::fs::metadata(&path) {
            Ok(m) => (m.modified().ok(), m.len() as i64),
            Err(_) => (None, -1),
        };
        let at = self.checked();
        if let Some(e) = self.files.get_mut(&path)
            && e.size == size
            && e.modified == modified
        {
            e.at = at;
            return e.v.clone();
        }
        let v = self.hosts.config(&info.id);
        self.files.insert(
            path,
            FileMemo {
                modified,
                size,
                v: v.clone(),
                at,
            },
        );
        v
    }

    /// An account's conversations nothing has open: a terminal session
    /// that has closed keeps its row, and ones from before rush ran are
    /// there too.
    fn past_agents(
        &mut self,
        ad: &AdapterRef,
        p: &Profile,
        claimed: &HashSet<String>,
        seen: &mut HashSet<String>,
        now: Ms,
    ) -> Vec<Agent> {
        let Some(d) = ad.discoverer() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for s in d.past(p) {
            let sid = &s.id;
            if sid.len() < 8 || !sid.is_char_boundary(8) || claimed.contains(sid) {
                continue;
            }
            let key = self
                .past_keys
                .entry(sid.clone())
                .or_insert_with(|| rush_state::key(&p.name, &format!("i:{}", &sid[..8])))
                .clone();
            if !seen.insert(key.clone()) {
                continue;
            }
            let spend_dir = self
                .spend
                .get(&key)
                .map(|s| s.dir.to_string())
                .unwrap_or_default();
            let dir = if spend_dir.is_empty() {
                s.cwd.clone()
            } else {
                spend_dir
            };
            let (repo, branch) = git_for(&mut self.git, &dir, now);
            let recent = now - s.updated_at < 24 * HOUR;
            let mut inp = PastIn {
                profile: p.clone(),
                path: s.transcript.clone(),
                title: s.name.clone(),
                cwd: s.cwd.clone(),
                modified: s.updated_at,
                started: s.created_at,
                name: self
                    .store
                    .overlay
                    .names
                    .get(&key)
                    .cloned()
                    .unwrap_or_default(),
                group: self
                    .store
                    .overlay
                    .groups
                    .get(&key)
                    .cloned()
                    .unwrap_or_default(),
                repo,
                branch,
                done: self.store.overlay.done.contains_key(&key),
                recent,
                spend: self.spend_ver.get(&key).copied().unwrap_or(0),
                subs: SubagentStats::default(),
            };
            if recent {
                inp.subs = self.past_subagents(ad, &key, &s.transcript, now);
            }
            // Most rows are just as they were a second ago: the same row
            // does.
            if let Some((was, a)) = self.past_rows.get(&key)
                && *was == inp
            {
                out.push(a.clone());
                continue;
            }
            let mut a = Agent {
                kind: p.kind.clone(),
                key: key.clone(),
                acct: p.clone(),
                display_name: if inp.name.is_empty() {
                    s.name.clone()
                } else {
                    inp.name.clone()
                },
                past: true,
                done: inp.done,
                group: inp.group.clone(),
                repo: inp.repo.clone(),
                branch: inp.branch.clone(),
                subs: inp.subs,
                ..Agent::default()
            };
            let j = &mut a.job;
            j.id = sid[..8].to_string();
            j.account.clone_from(&p.name);
            j.name.clone_from(&s.name);
            j.state = State::Stopped;
            j.cwd.clone_from(&s.cwd);
            j.session_id.clone_from(sid);
            j.created_at = s.created_at;
            j.updated_at = s.updated_at;
            j.transcript_path.clone_from(&s.transcript);
            a.spend = self.spend_of(&key, a.kind.as_str(), &a.job.transcript_path);
            self.past_rows.insert(key, (inp, a.clone()));
            out.push(a);
        }
        out
    }

    /// Subagents for a conversation nothing has open: none can start, so
    /// the folder is looked at again only as often as the listing, and its
    /// transcript isn't read for which are working.
    fn past_subagents(
        &mut self,
        ad: &AdapterRef,
        key: &str,
        transcript: &str,
        now: Ms,
    ) -> SubagentStats {
        if let Some(e) = self.subs.get(key)
            && e.st.direct + e.st.nested == 0
            && now - e.at < PAST_EVERY
        {
            return e.st;
        }
        let Some(f) = ad.run_follower() else {
            return SubagentStats::default();
        };
        if transcript.is_empty() {
            return SubagentStats::default();
        }
        let st = f.count_subagents(transcript, now);
        self.subs.insert(
            key.to_string(),
            SubsEntry {
                st,
                at: now,
                ..SubsEntry::default()
            },
        );
        st
    }

    /// Read a rider's private sessions with the harness that wrote them.
    /// Plan riders share the harness's own home, already listed once.
    fn listing_reader(&self, a: &AdapterRef) -> Option<AdapterRef> {
        if a.plan_rider().is_some_and(|p| p.on_plan()) && a.discoverer().is_none() {
            return None;
        }
        self.reg
            .session_reader(a.kind().as_str(), |r| r.discoverer().is_some())
    }

    /// The sessions of every agent that can list them but home's: running
    /// ones (a codex in a terminal), which rush can only show, and past
    /// ones, unless skip_past, which a message resumes in rush mode.
    #[allow(clippy::too_many_arguments)]
    fn other_agents(
        &mut self,
        home: &str,
        claimed: &mut HashSet<String>,
        seen: &mut HashSet<String>,
        now: Ms,
        skip_past: bool,
        read: &mut Vec<(AdapterRef, Profile, Vec<String>)>,
    ) -> Vec<Agent> {
        let mut out = Vec::new();
        for a in self.reg.all().iter() {
            let Some(reader) = self.listing_reader(a) else {
                continue;
            };
            let Some(d) = reader.discoverer() else {
                continue;
            };
            if a.kind().as_str() == home {
                continue;
            }
            for p in a.profiles() {
                if p.dir.is_empty() && reader.kind() != a.kind() {
                    continue;
                }
                let live = d.live(&p);
                self.live_read.push(partial::sigs(&live));
                let ids: HashSet<_> = live.iter().map(|s| s.id.clone()).collect();
                for s in live {
                    if s.id.len() < 8 || !s.id.is_char_boundary(8) || claimed.contains(&s.id) {
                        continue;
                    }
                    claimed.insert(s.id.clone());
                    let key = rush_state::key(&p.name, &format!("i:{}", &s.id[..8]));
                    seen.insert(key.clone());
                    let mut ag = self.other_row(a, &p, &s, &key, now);
                    ag.job.state = match (s.state.as_str(), s.status.as_str()) {
                        ("", "busy" | "shell") => State::Working,
                        ("", _) if s.pid > 0 => State::Idle,
                        _ => State::from_word(&s.state),
                    };
                    ag.interactive = true;
                    out.push(ag);
                }
                read.push((reader.clone(), p.clone(), Vec::new()));
                if skip_past {
                    continue;
                }
                let mut saved = self.others.remove(&p).unwrap_or_else(|| SavedSessions {
                    at: now,
                    live: HashSet::new(),
                    sessions: d.past(&p),
                });
                if now - saved.at >= OTHERS_EVERY || !saved.live.is_subset(&ids) {
                    saved.sessions = d.past(&p);
                    saved.at = now;
                }
                saved.live = ids;
                for s in &saved.sessions {
                    if s.id.len() < 8 || !s.id.is_char_boundary(8) || claimed.contains(&s.id) {
                        continue;
                    }
                    let key = rush_state::key(&p.name, &format!("i:{}", &s.id[..8]));
                    if !seen.insert(key.clone()) {
                        continue;
                    }
                    let mut ag = self.other_row(a, &p, s, &key, now);
                    // One on the agent's servers stays there: rush only
                    // shows it.
                    ag.past = !s.remote;
                    ag.interactive = s.remote;
                    if s.remote {
                        ag.job.state = State::from_word(&s.state);
                    }
                    out.push(ag);
                }
                self.others.insert(p, saved);
            }
        }
        out
    }

    /// Another agent's session as a row, with what you've set on it.
    fn other_row(&mut self, a: &AdapterRef, p: &Profile, s: &Session, key: &str, now: Ms) -> Agent {
        let mut ag = Agent {
            key: key.to_string(),
            acct: p.clone(),
            display_name: s.name.clone(),
            kind: a.kind(),
            history: s.transcript.clone(),
            remote: s.remote,
            prs: s.prs.clone(),
            headless: s.headless,
            ..Agent::default()
        };
        let j = &mut ag.job;
        j.id = s.id[..8].to_string();
        j.account.clone_from(&p.name);
        j.name.clone_from(&s.name);
        j.state = State::Stopped;
        j.cwd.clone_from(&s.cwd);
        j.session_id.clone_from(&s.id);
        j.created_at = s.created_at;
        j.updated_at = s.updated_at;
        j.detail.clone_from(&s.detail);
        j.needs.clone_from(&s.needs);
        if a.claude_transcripts() {
            j.transcript_path = if s.transcript.is_empty() {
                self.transcript_of(p, &s.cwd, &s.id, now)
            } else {
                s.transcript.clone()
            };
            (ag.subs, ag.subagents) = self.subagents(
                &p.kind,
                key,
                &j.transcript_path,
                s.pid == 0,
                s.pid > 0,
                None,
                s.created_at,
                now,
            );
        }
        overlay(&self.store.overlay, &mut ag, 0, false);
        if s.remote {
            ag.repo.clone_from(&s.repo);
        } else {
            (ag.repo, ag.branch) = git_for(&mut self.git, &s.cwd, now);
        }
        ag
    }

    /// Fills in each row's compaction.
    fn compactions(&mut self, agents: &mut [Agent], hosted: &[HostInfo], now: Ms) {
        let by_id: HashMap<&str, &HostInfo> = hosted.iter().map(|i| (i.id.as_str(), i)).collect();
        let mut listed = HashSet::new();
        for a in agents.iter_mut() {
            listed.insert(a.key.clone());
            if let Some(&(at, c)) = self.compact.get(&a.key)
                && now - at < COMPACT_EVERY
            {
                a.compaction = c;
                continue;
            }
            let info = if a.rush {
                by_id.get(a.job.id.as_str()).copied()
            } else {
                None
            };
            // Rows with no process of their own all read rush's
            // environment: those in one folder on one profile compact
            // alike.
            let folder = if info.is_none() && a.pid == 0 {
                format!("{}\x00{}\x00{}", a.kind.as_str(), a.acct.dir, a.job.cwd)
            } else {
                String::new()
            };
            match self.compact_folder.get(&folder) {
                Some(&(at, c)) if !folder.is_empty() && now - at < COMPACT_EVERY => {
                    a.compaction = c;
                }
                _ if self
                    .reg
                    .get(a.kind.as_str())
                    .is_none_or(|x| x.compacter().is_none()) =>
                {
                    a.compaction = Compaction::default();
                }
                _ => {
                    let (p, env) = self.session_env(a, info);
                    a.compaction = self
                        .reg
                        .compaction_of(a.kind.as_str(), &p, &a.job.cwd, &env);
                    if !folder.is_empty() {
                        self.compact_folder.insert(folder, (now, a.compaction));
                    }
                }
            }
            self.compact.insert(a.key.clone(), (now, a.compaction));
        }
        self.compact.retain(|k, _| listed.contains(k));
        if let Some(t) = self.prev_tab.clone() {
            self.envs
                .retain(|pid, (start, _)| t.procs.get(pid).is_some_and(|p| p.start == *start));
        }
        self.compact_folder
            .retain(|_, (at, _)| now - *at < COMPACT_EVERY);
    }

    /// The profile a's session runs on and the environment its agent's
    /// process has: read off the process while it runs; for a rush session
    /// asleep, its host's with what rush starts it with on top; else
    /// rush's own.
    fn session_env(&mut self, a: &Agent, info: Option<&HostInfo>) -> (Profile, Vec<String>) {
        let mut p = a.acct.clone();
        let Some(info) = info else {
            if a.pid != 0
                && let Some(env) = self.env_of(a.pid)
            {
                return (p, env);
            }
            return (p, own_env());
        };
        if info.claude_pid != 0
            && let Some(env) = self.env_of(info.claude_pid)
        {
            return (p, env);
        }
        let mut env = own_env();
        if info.host_pid != 0
            && let Some(e) = self.env_of(info.host_pid)
        {
            env = e;
        }
        if let Some(cfg) = self.config(info) {
            if !cfg.account.dir.is_empty() {
                p = cfg.account;
            }
            env.extend(cfg.env);
        }
        (p, env)
    }

    /// pid's environment, read once while it's the same process.
    fn env_of(&mut self, pid: Pid) -> Option<Vec<String>> {
        let start = self
            .prev_tab
            .as_ref()
            .and_then(|t| t.procs.get(&pid))
            .map(|p| p.start);
        let Some(start) = start.filter(|s| *s != SystemTime::UNIX_EPOCH) else {
            let env = self.procs.env(pid);
            return (!env.is_empty()).then_some(env);
        };
        if let Some((s, env)) = self.envs.get(&pid)
            && *s == start
        {
            return Some(env.clone());
        }
        let env = self.procs.env(pid);
        if env.is_empty() {
            return None;
        }
        self.envs.insert(pid, (start, env.clone()));
        Some(env)
    }

    /// Writes the links if they changed.
    /// ponytail: never pruned; an entry per spawned agent, a few dozen bytes.
    fn save_links(&mut self) {
        if !self.links_dirty {
            return;
        }
        if let Some(path) = &self.links_path
            && let Ok(b) = serde_json::to_vec(&self.links)
        {
            let _ = rush_state::write_bytes(path, &b);
        }
        self.links_dirty = false;
    }

    /// What the list watches changed (None: it can't tell what): each
    /// adapter reads what it kept of those paths again at the next load.
    pub fn changed(&mut self, paths: Option<&[PathBuf]>) {
        // A newly saved session can be absent from the previous listing.
        self.others.retain(|p, _| {
            paths.is_some_and(|paths| {
                p.dir.is_empty() || !paths.iter().any(|path| path.starts_with(&p.dir))
            })
        });
        for (a, p, _) in &self.read {
            if let Some(d) = a.discoverer() {
                d.changed(p, paths);
            }
        }
    }

    /// top's subfolders, listed again only when top was modified since.
    fn subfolders(&self, top: &Path) -> Vec<PathBuf> {
        let Ok(at) = std::fs::metadata(top).and_then(|m| m.modified()) else {
            self.dirs.borrow_mut().remove(top);
            return Vec::new();
        };
        let mut dirs = self.dirs.borrow_mut();
        if let Some((was, subs)) = dirs.get(top)
            && *was == at
        {
            return subs.clone();
        }
        let mut subs = Vec::new();
        if let Ok(rd) = std::fs::read_dir(top) {
            for e in rd.flatten() {
                if e.file_type().is_ok_and(|t| t.is_dir()) {
                    subs.push(e.path());
                }
            }
        }
        dirs.insert(top.to_path_buf(), (at, subs.clone()));
        subs
    }

    /// The folders and files whose changes mean a new reading: what each
    /// agent's JobKeeper names for the jobs last read, each one's
    /// transcripts folder with the project folders in it, rush's state
    /// folder and its sessions'.
    pub fn watched(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for (a, p, ids) in &self.read {
            if let Some(k) = a.job_keeper() {
                out.extend(k.watched(p, ids));
            }
            let Some(t) = a.transcripts() else { continue };
            let top = PathBuf::from(t.transcripts_dir(p));
            if top.as_os_str().is_empty() {
                continue;
            }
            out.extend(self.subfolders(&top));
            out.push(top);
        }
        out.sort();
        out.dedup();
        out
    }
}

/// A process's command line, kept by its pid and start.
fn cmdline_of(
    procs: &dyn ProcSource,
    args: &mut HashMap<Pid, (SystemTime, String)>,
    p: &Proc,
) -> String {
    if let Some((s, c)) = args.get(&p.pid)
        && *s == p.start
    {
        return c.clone();
    }
    let mut c = procs.args(p.pid).join(" ");
    if c.is_empty() {
        c = p.comm.to_string();
    }
    args.insert(p.pid, (p.start, c.clone()));
    c
}

/// rush's own environment, which a session it starts inherits.
fn own_env() -> Vec<String> {
    std::env::vars_os()
        .map(|(k, v)| format!("{}={}", k.to_string_lossy(), v.to_string_lossy()))
        .collect()
}

/// Counts a row into its account's view.
fn count(av: &mut AccountView, a: &Agent) {
    if a.job.live() {
        av.live += 1;
    }
    av.agents += 1;
    av.spend += a.spend.cost;
    av.today += a.spend.today;
}

/// What you've set on a row in rush's state: its name, put away, its
/// group, and (with seen) whether you've seen it since it last changed.
fn overlay(ov: &rush_state::Overlay, a: &mut Agent, updated: Ms, seen: bool) {
    if let Some(n) = ov.names.get(&a.key).filter(|n| !n.is_empty()) {
        a.display_name.clone_from(n);
    }
    a.done = ov.done.contains_key(&a.key);
    a.group = ov.groups.get(&a.key).cloned().unwrap_or_default();
    if seen
        && let Some(t) = ov.seen.get(&a.key)
        && updated <= t.to_ms()
    {
        a.seen = true;
    }
}

/// The runs a SubagentRuns calls still working, as tiles: oldest first,
/// as they began, each with the checkout it worked in when not its
/// session's.
fn subagent_tiles(transcript: &str, runs: &[rush_core::adapter::SubagentRun]) -> Vec<SubagentTile> {
    if runs.is_empty() {
        return Vec::new();
    }
    let paths: Vec<&str> = runs.iter().map(|r| r.path.as_str()).collect();
    let wts = sub_worktrees(&paths, &transcript_cwd(transcript));
    let mut out: Vec<SubagentTile> = runs
        .iter()
        .map(|r| SubagentTile {
            id: r.id.clone(),
            kind: r.kind.clone(),
            description: r.description.clone(),
            path: r.path.clone(),
            worktree: wts.get(&r.path).cloned().unwrap_or_default(),
            tool_use_id: r.tool_use_id.clone(),
            depth: r.depth,
            mod_time: r.mod_time,
            born: r.born,
            born_ns: r.born_ns,
            ..SubagentTile::default()
        })
        .collect();
    // Oldest first, as they began: a new one joins the end. To the
    // nanosecond, as Go's time.Time is: runs begun together (one message's
    // calls) are milliseconds apart at most, and only then their ids.
    out.sort_by(|a, b| {
        born_order(a)
            .cmp(&born_order(b))
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

/// When tile t began, in nanoseconds: to the nanosecond when its adapter
/// knows, else its millisecond.
fn born_order(t: &SubagentTile) -> i128 {
    if t.born_ns != 0 {
        i128::from(t.born_ns)
    } else {
        i128::from(t.born) * 1_000_000
    }
}

fn mtime(p: &Path) -> Option<Ms> {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .map(crate::temp::ms_of)
}

/// A table as an optional reference.
trait AsTable {
    fn as_deref_table(&self) -> Option<&Table>;
}

impl AsTable for Option<Table> {
    fn as_deref_table(&self) -> Option<&Table> {
        self.as_ref()
    }
}

/// Trusts the session's live busy/idle flag over the job file, whose
/// state the agent only re-summarises every 15-40s. Returns the state.
pub(crate) fn apply_status<'a>(a: &mut Agent, st: &'a str, ss: &Session) -> &'a str {
    match (ss.status.as_str(), st) {
        ("busy", "running") => "working",
        ("busy", "blocked") => {
            a.job.needs.clear();
            a.job.detail.clear();
            "working"
        }
        ("busy", "done") if a.job.background.is_empty() => {
            a.job.detail.clear();
            "working"
        }
        ("idle", "working") if ss.status_at != 0 && ss.status_at > a.job.updated_at => {
            a.checking = true;
            a.job.needs.clear();
            "blocked"
        }
        _ => st,
    }
}

/// A job's worktree, not its cwd, is where it runs, unless its cwd is
/// inside it.
pub(crate) fn job_cwd<'a>(cwd: &'a str, worktree: &'a str) -> &'a str {
    if worktree.is_empty() {
        return cwd;
    }
    let wt = worktree.trim_end_matches('/');
    if !cwd.is_empty()
        && (cwd == wt || (cwd.starts_with(wt) && cwd.as_bytes().get(wt.len()) == Some(&b'/')))
    {
        return cwd;
    }
    worktree
}

/// Whether an agent's command line runs it non-interactively, and whether
/// it keeps no session on disk.
pub fn is_print<S: AsRef<str>>(args: &[S]) -> (bool, bool) {
    let (mut print, mut unstored) = (false, false);
    for a in args {
        let a = a.as_ref();
        if a == "-p" || a == "--print" || a.starts_with("--output-format") {
            print = true;
        }
        if a == "--no-session-persistence" {
            unstored = true;
        }
    }
    (print, unstored)
}

/// A process table's procs, sorted: for tests.
#[cfg(test)]
pub(crate) fn table(procs: Vec<Proc>) -> Table {
    let mut t = Table {
        at: std::time::Instant::now(),
        procs: Default::default(),
        children: Default::default(),
    };
    for p in procs {
        if p.ppid != p.pid {
            t.children.entry(p.ppid).or_default().push(p.pid);
        }
        t.procs.insert(p.pid, p);
    }
    t
}

impl Loader {
    pub(crate) fn quick_now(&self) -> bool {
        self.quick
    }

    /// The last reading's agents with their processes sampled again and
    /// nothing else read (Go's Settle on its tick: nothing new on disk,
    /// the last reading, processes sampled again).
    pub fn resample(&mut self, agents: &mut [Agent]) {
        let mut tab = self.snapshot_procs();
        for a in agents.iter_mut() {
            self.sample(Some(&mut tab), a);
        }
        self.set_prev_tab(Arc::new(tab));
    }

    pub(crate) fn snapshot_procs(&mut self) -> Table {
        self.procs.snapshot()
    }

    pub(crate) fn set_prev_tab(&mut self, t: Arc<Table>) {
        self.prev_tab = Some(t);
    }

    /// The machine's processes the view lists, from tab.
    pub(crate) fn machine_of(&mut self, tab: &mut Table, agents: &[Agent]) -> Machine {
        self.forget_gone(tab);
        let home = self.native().map(|a| a.kind()).unwrap_or_default();
        let prev = self.prev_tab.clone();
        let procs = &self.procs;
        let args = &mut self.args;
        let mut cmdline = |p: &Proc| cmdline_of(procs.as_ref(), args, p);
        machine(
            &self.reg,
            home.as_str(),
            tab,
            prev.as_deref(),
            agents,
            &mut cmdline,
        )
    }

    /// Finds the process of an agent's that started nearest a time.
    pub(crate) fn prog_procs<'a>(&'a self, tab: Option<&'a Table>) -> ProgProcs<'a> {
        ProgProcs::new(&self.reg, tab)
    }

    pub(crate) fn asked_before(&self, key: &str) -> bool {
        self.asked.contains(key)
    }

    pub(crate) fn mark_asked(&mut self, key: &str) {
        self.asked.insert(key.to_string());
    }

    pub(crate) fn found_paths(&self) -> Vec<String> {
        self.found.values().map(|(p, _)| p.clone()).collect()
    }

    pub(crate) fn forget_found(&mut self, gone: &[String]) {
        if !gone.is_empty() {
            self.found.retain(|_, (p, _)| !gone.contains(p));
        }
    }
}

mod partial;

#[cfg(test)]
mod tests;
