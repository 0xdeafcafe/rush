//! How the Session follows the runs its session started: its subagents
//! (listed beside its transcript), a workflow's agents, the subagents an
//! agent only says it started (a task with no transcript), and what its
//! background tasks write. All of it is read off the UI thread, a read at
//! a time, and taken in whole; a frame draws what was last read. After
//! Go's internal/ui/rushmode.go (refreshSubs :68, onPane :232,
//! followedSubs :277, readUnread :291, subStateIn :512, newRuns :597,
//! runningSubs :717, dockSubs :620, noteDone :646, doneShown :663,
//! keepRunPick :1251, cycleSub :745, openSub :789, watchRun :809,
//! closeSub :825), jobsubs.go (jobSubs :22, withJobSubs :45, jobSubState
//! :51), jobs.go (jobOwner :74, madeBy :100, looseJobs :134, jobsOf :146,
//! jobOutput :1187, jobTailFrom :817, jobWrites :999) and spawns.go
//! (refreshSpawns :97, followSpawn :399, spawnState :647, stepState
//! :656). The processes under a running task
//! (jobprocs.rs) are read with them while one is opened.
//!
//! Each run's numbers (what it's doing, did, said last, how long, how
//! many steps) are read from its transcript into a [`RunStat`]; the
//! transcripts stay with the reader, never the UI. Reading happens as the
//! dock is drawn, at most once a second and only while something runs,
//! and on each reading of the list: an idle session reads nothing.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rush_claude::headless::workflow::{Workflow, read_workflow, workflow_dir};
use rush_convo::{Decode, Job, Session, Status, Subagent, Subagents, Tail};
use rush_core::adapter::{RunState, RunsNow, SubagentRun, SubagentRuns};
use rush_core::time::Ms;

use super::{agent, conn, open_key};
use crate::frame::Out;
use crate::model::Model;
use crate::spawns::{
    SPAWN_EVERY, SPAWN_GRACE, SPAWN_PREFIX, SpawnRun, Want, claim, find_spawn, spawn_dir,
    spawn_subs, step_spawn, windows,
};
use rush_ui_list_extras::jobs::{Tailed, dock_jobs, read_tail};

/// The agent each shell step ran, once found, for the conversation to
/// draw the step as that agent's row: what its host says of it, filled
/// in from what the command says (SetChildren, spawn.go:574-583). A step
/// that ran several isn't one agent's row.
/// The agents each step ran, found, each with its own session as last
/// read: one is the step's own row, several a row each under it
/// (children, SetChildren).
pub fn kids_of(
    r: &Runs,
    s: &Session,
    reg: &rush_core::adapter::Registry,
) -> HashMap<String, Vec<rush_convo::render::Child>> {
    let mut out: HashMap<String, Vec<rush_convo::render::Child>> = HashMap::new();
    let mut found: Vec<(&String, &SpawnRun)> = r
        .spawns
        .iter()
        .filter(|(_, sp)| !sp.path.is_empty() || !sp.hosted.is_empty())
        .collect();
    found.sort_by(|a, b| a.1.born.cmp(&b.1.born).then(a.0.cmp(b.0)));
    for (id, sp) in found {
        if s.step_by_call(&sp.step).is_none() {
            continue;
        }
        let mut spawn = rush_convo::render::Spawn {
            kind: sp.kind.clone(),
            name: sp.name.clone(),
            prompt: sp.prompt.clone(),
            model: sp.model.clone(),
            ..Default::default()
        };
        if spawn.name.is_empty() {
            spawn.name = crate::look::harness_name(reg, &sp.kind);
        }
        out.entry(sp.step.clone())
            .or_default()
            .push(rush_convo::render::Child {
                id: id.clone(),
                spawn,
                sess: r.full.get(&format!("{SPAWN_PREFIX}{id}")).cloned(),
                live: if sp.hosted.is_empty() {
                    step_state(s, &sp.step).1
                } else {
                    sp.live
                },
                start: sp.born,
            });
    }
    out
}

/// Whether two steps' agents draw the same: the same agents, their
/// sessions the same reads.
fn same_kids(
    a: &HashMap<String, Vec<rush_convo::render::Child>>,
    b: &HashMap<String, Vec<rush_convo::render::Child>>,
) -> bool {
    let same = |x: &rush_convo::render::Child, y: &rush_convo::render::Child| {
        x.id == y.id
            && x.live == y.live
            && x.start == y.start
            && x.spawn == y.spawn
            && match (&x.sess, &y.sess) {
                (Some(p), Some(q)) => Arc::ptr_eq(p, q),
                (None, None) => true,
                _ => false,
            }
    };
    a.len() == b.len()
        && a.iter().all(|(k, xs)| {
            b.get(k).is_some_and(|ys| {
                xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| same(x, y))
            })
        })
}

pub fn ran_of(
    r: &Runs,
    s: &Session,
    reg: &rush_core::adapter::Registry,
) -> HashMap<String, rush_convo::render::Spawn> {
    let mut by: HashMap<&str, Vec<&SpawnRun>> = HashMap::new();
    for sp in r
        .spawns
        .values()
        .filter(|sp| !sp.path.is_empty() || !sp.hosted.is_empty())
    {
        by.entry(sp.step.as_str()).or_default().push(sp);
    }
    let mut out = HashMap::new();
    for (step, runs) in by {
        let [k] = runs[..] else {
            continue; // several: a row each under it, not yet drawn
        };
        let Some(id) = s.step_by_call(step) else {
            continue;
        };
        let st = s.step(id);
        let mut sp = rush_convo::render::Spawn {
            kind: k.kind.clone(),
            name: k.name.clone(),
            prompt: k.prompt.clone(),
            model: k.model.clone(),
            ..Default::default()
        };
        let hint = if st.kind == rush_core::tool::Kind::Shell {
            rush_convo::render::spawn_of(reg, &st.call().input.command)
        } else {
            None
        };
        if let Some(h) = hint {
            if sp.name.is_empty() {
                sp.kind = h.kind;
                sp.name = h.name;
            }
            let first = |a: String, b: String| if a.is_empty() { b } else { a };
            sp.prompt = first(sp.prompt, h.prompt);
            sp.from = first(sp.from, h.from);
            sp.model = first(sp.model, h.model);
            sp.dir = first(sp.dir, h.dir);
        }
        out.insert(step.to_string(), sp);
    }
    out
}

/// Marks a subagent known only by its task (jobSubPrefix).
pub const JOB_SUB_PREFIX: &str = "job:";
/// How long a run that left the dock stays in it, ticked off (doneFor).
pub const DONE_FOR: Ms = 2 * 60 * 1000;
/// How many finished runs the dock shows.
pub const DONE_SHOWN: usize = 3;
/// How many running subagents the dock shows at once (dockRunsShown).
pub const DOCK_RUNS_SHOWN: usize = 5;
/// How often what runs is read again while something does.
const READ_EVERY: Ms = 1000;
/// How often a workflow's files are read while it runs.
const FLOW_EVERY: Ms = 2000;
/// How often a run read whole (an agent rush hosted for the session, or
/// every run while Changes is open) is read again as it grows.
const FULL_EVERY: Ms = 1000;

/// What a run's transcript says, for its row (Go's light SubagentStats
/// session): what it's doing and since when, what it did last, its last
/// words, when it began and last wrote, its steps, model and effort, and
/// which of the tasks asked about it started.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunStat {
    pub doing: String,
    pub since: Ms,
    /// A call of its waits on an answer (an approval, a question): it
    /// isn't working, whatever its task says.
    pub waiting: bool,
    pub did: Vec<String>,
    pub last_words: String,
    pub first: Ms,
    pub last: Ms,
    pub steps: usize,
    pub model: String,
    pub effort: String,
    /// The tool calls among those asked about that this run made.
    pub made: Vec<String>,
    /// Its model calls, the tokens they read (input and cache) and
    /// wrote, and what they cost (Totals, Cost).
    pub requests: usize,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub cost: f64,
    /// The worktree its calls reached into most, by name: where it
    /// worked, whatever folder it was started in.
    pub worktree: String,
}

impl RunStat {
    pub fn of(s: &Session, calls: &[String]) -> RunStat {
        let (doing, since) = s.doing();
        let model = s
            .requests
            .last()
            .map(|r| r.model.to_string())
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| s.model.clone());
        RunStat {
            doing,
            since,
            waiting: s.steps().iter().any(|st| st.status == Status::Waiting),
            did: s.did(),
            last_words: s.last_words(),
            first: s.first,
            last: s.last,
            steps: s.tool_calls(),
            model,
            // The last turn's that said, else what its session runs at
            // (rushmode.go:1231, subEffort).
            effort: s
                .turns
                .iter()
                .rev()
                .find(|t| !t.effort.is_empty())
                .map(|t| t.effort.to_string())
                .unwrap_or_else(|| s.info.effort.clone()),
            made: calls.iter().filter(|c| s.made_call(c)).cloned().collect(),
            requests: s.requests.len(),
            tokens_in: s
                .requests
                .iter()
                .map(|r| {
                    let u = &r.usage;
                    u.input + u.cache_read + u.cache_write_5m + u.cache_write_1h
                })
                .sum(),
            tokens_out: s.requests.iter().map(|r| r.usage.output).sum(),
            cost: 0.0,
            worktree: s.worktree_most().to_string(),
        }
    }

    /// Its numbers with what its model calls cost, at the prices of agent
    /// kind (Session.Cost).
    pub fn priced(mut self, s: &Session, ag: &super::overview::Agentry) -> RunStat {
        self.cost = s.requests.iter().map(|r| ag.cost(&r.model, &r.usage)).sum();
        self
    }
}

/// A run that left the dock, and when (doneRun).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DoneRun {
    pub sa: Subagent,
    pub at: Ms,
}

/// What a workflow's files last said, and when they were read (and when
/// last asked of while live) (workflowSeen).
#[derive(Clone, Debug, Default)]
pub struct FlowSeen {
    pub at: Ms,
    pub live: Ms,
    pub w: Workflow,
}

/// A run's transcript read on: its tail, and the session it's read into.
type ReadOn = (Tail, Arc<Session>);

/// How long after its transcript was last written a run's conversation is
/// kept read on for its numbers (Rust-only). Past it, with no call of its
/// out, only its numbers are kept: a finished run is a whole conversation
/// for a few words, and a session can have hundreds.
const KEEP_READ: Ms = 90_000;

/// A run's numbers as the reader follows them (Rust-only).
enum Followed {
    /// Its conversation, read on as its transcript grows: it works, or did
    /// lately.
    Read(Tail, Box<Session>),
    /// Read whole and let go: how big its transcript was then, its numbers
    /// as they were (made filled in again when the tasks asked about
    /// change), and its calls' ids, hashed and in order, for that.
    Let {
        size: u64,
        stat: Box<RunStat>,
        calls: Box<[u64]>,
    },
}

/// How follow_run reads: with what, whether every run's numbers are due
/// again (the tasks asked about changed), when, and those tasks' calls;
/// and what, once set, stops a read part way (Runs::hurry).
#[derive(Clone, Copy)]
struct Follow<'a> {
    decode: &'a Decode,
    again: bool,
    now: Ms,
    calls: &'a [String],
    stop: Option<&'a Arc<AtomicBool>>,
}

/// A call id hashed, for Followed::Let's calls.
fn call_hash(id: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    id.hash(&mut h);
    h.finish()
}

/// Run id's numbers, from its transcript at path: read on from where it
/// got to while it works, else read whole only when it has grown since,
/// and let go once it's quiet. Its numbers when they're new or changed
/// (or again is set: the tasks asked about changed).
fn follow_run(
    f: Option<Followed>,
    path: &str,
    whole: bool,
    how: &Follow,
    ag: &super::overview::Agentry,
) -> (Option<Followed>, Option<RunStat>) {
    let Follow {
        decode,
        again,
        now,
        calls,
        stop,
    } = *how;
    let meta = std::fs::metadata(path).ok();
    let size = meta.as_ref().map_or(0, |m| m.len());
    // What it was, should a read from the start be stopped part way.
    let before = match &f {
        Some(Followed::Let { size, stat, calls }) => Some(Followed::Let {
            size: *size,
            stat: stat.clone(),
            calls: calls.clone(),
        }),
        _ => None,
    };
    let (mut t, mut s, new) = match f {
        Some(Followed::Read(t, s)) => (t, s, false),
        Some(Followed::Let {
            size: was,
            mut stat,
            calls: ids,
        }) if was == size => {
            if !again {
                return (
                    Some(Followed::Let {
                        size,
                        stat,
                        calls: ids,
                    }),
                    None,
                );
            }
            stat.made = calls
                .iter()
                .filter(|c| ids.binary_search(&call_hash(c)).is_ok())
                .cloned()
                .collect();
            let st = (*stat).clone();
            return (
                Some(Followed::Let {
                    size,
                    stat,
                    calls: ids,
                }),
                Some(st),
            );
        }
        // Not read yet, or grown since it was let go: read whole.
        _ => {
            let t = if whole {
                Tail::new(path, decode.clone())
            } else {
                Tail::subagent(path, decode.clone())
            };
            (t, Box::default(), true)
        }
    };
    t.stop = stop.cloned();
    let grew = t.read(&mut s).unwrap_or(false);
    t.stop = None;
    if stop.is_some_and(|x| x.load(Ordering::Relaxed)) {
        // Stopped for the run picked (Rust-only): one read on keeps where
        // it got to, its numbers as they were; one read from its start is
        // as it was, read again next time.
        return (
            if new {
                before
            } else {
                Some(Followed::Read(t, s))
            },
            None,
        );
    }
    let stat = (new || grew || again).then(|| RunStat::of(&s, calls).priced(&s, ag));
    let quiet = meta
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .is_none_or(|d| now - d.as_millis() as Ms >= KEEP_READ);
    let out = s
        .steps()
        .iter()
        .any(|st| matches!(st.status, Status::Running | Status::Waiting));
    if !quiet || out {
        return (Some(Followed::Read(t, s)), stat);
    }
    let stat = stat.unwrap_or_else(|| RunStat::of(&s, calls).priced(&s, ag));
    let mut ids: Vec<u64> = s.steps().iter().map(|st| call_hash(&st.id)).collect();
    ids.sort_unstable();
    ids.dedup();
    let held = Followed::Let {
        size: t.size(),
        stat: Box::new(stat.clone()),
        calls: ids.into(),
    };
    (Some(held), Some(stat))
}

/// The reader's side: what stays with the transcripts, never the UI's.
#[derive(Default)]
pub struct Reader {
    list: Subagents,
    /// A replay is shared by the inline row and the detail pane. Read
    /// again only when the child changes, until a transcript is available.
    replays: HashMap<String, (Ms, bool, Arc<Session>)>,
    follow: Option<Box<dyn SubagentRuns>>,
    tails: HashMap<String, Followed>,
    /// The tasks' calls the numbers were last worked out for.
    calls: Vec<String>,
    /// The run shown whole, and its tail.
    detail: Option<(String, Tail)>,
    /// The run shown whole is long: its tail began this many bytes from
    /// its end, 0 when it holds the whole of it. More is read only once
    /// its pane is scrolled to the top of what it has (Ask::detail's more).
    detail_win: u64,
    /// Each run read whole for Changes, by id: how big its transcript
    /// was when read (fullSubs), and, one in Claude Code's format, its
    /// tail and the session it's read on into, shared with the UI.
    /// When it was last read, too (FULL_EVERY).
    full: HashMap<String, (u64, Ms, Option<ReadOn>)>,
    /// The process table last read, for CPU; let go when nothing's open.
    table: Option<rush_sys::proc::Table>,
    /// The run shown whole that its adapter reads back: its id, and how
    /// many events and bytes its history had when last built.
    hist: Option<(String, usize, u64)>,
}

/// Where the run shown whole is read from (subTail, subPeek; a spawned
/// agent's spawnRun.view).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DetailSrc {
    /// A transcript in Claude Code's format: a subagent's own (its lines
    /// all sidechain), or, whole, a spawned agent's session.
    Transcript { path: String, whole: bool },
    /// Another agent's session, read back by its adapter.
    History { kind: String, path: String },
    /// A hosted session whose adapter has no transcript.
    Hosted,
}

/// The run shown whole: opened in the subagents view, or beside its list
/// when that's wide. Its conversation is drawn as any is.
pub struct Detail {
    pub id: String,
    pub src: DetailSrc,
    pub view: crate::session::SessionView,
    /// Its edits, worked out again only once a step of it changed: the
    /// run's screen asks for them several times a frame (its tabs, the
    /// Changes tab), and each walk copies every patch (Rust-only).
    pub edits:
        std::cell::RefCell<Option<(super::changes::Ver, Arc<Vec<super::changes::FileChange>>)>>,
    /// More was just read above what showed: the pane's top goes back to
    /// this many rows above the end when it's next drawn (Rust-only).
    pub keep_below: Option<usize>,
}

impl Detail {
    pub fn new(id: String, src: DetailSrc, view: crate::session::SessionView) -> Detail {
        Detail {
            id,
            src,
            view,
            edits: Default::default(),
            keep_below: None,
        }
    }

    /// Its edits by file (changes), as last worked out while its steps
    /// stand as they were.
    pub fn changes(&self) -> Arc<Vec<super::changes::FileChange>> {
        let s = &self.view.sess;
        let at = super::changes::memo_key_of(s, &Default::default());
        if let Some((k, c)) = &*self.edits.borrow()
            && *k == at
        {
            return c.clone();
        }
        let c = Arc::new(super::changes::changes(s));
        *self.edits.borrow_mut() = Some((at, c.clone()));
        c
    }
}

/// Laid out off the UI thread as the pane last drew the run (worker::warm):
/// the frame that shows it finds its turns drawn.
type Warm = Option<Box<crate::worker::Warm>>;

/// What a read of the run shown whole brought. Its first reading, and the
/// whole of a long one, are built and laid out on the reader, never on
/// the UI thread: a run is one turn, thousands of steps long, laid out
/// whole (Rust-only: the UI thread applied its lines and laid it out).
enum DetailGot {
    /// What it gained since: a few lines, as it works.
    Fresh(rush_convo::Fresh),
    /// The whole of it, its first reading: as its numbers were read
    /// (Reader::tails) with what was written since, or read here.
    Seeded(Box<Session>, Warm),
    /// A long run's end, read first so it opens at once at its end (as
    /// a long session opens): more is read as its pane scrolls up to it.
    End(Box<Session>, Warm),
    /// More of a long run whose end showed first, or the whole of it.
    Whole(Box<Session>, Warm),
    /// Another agent's run read back by its adapter, built here off the
    /// UI thread (Rust-only: its events were applied on the UI thread,
    /// all of them, each second it worked); None when it reads as the
    /// last reading did.
    History(Option<Box<Session>>),
    Failed(String),
}

/// One session's runs, as last read (Go's hostConn: subs, subTails,
/// subRuns, dockWas, dockDone, workflows, workflowDirs, tails).
#[derive(Default)]
pub struct Runs {
    /// Its runs: those listed beside its transcript, the agents rush
    /// hosted for it, then those only a task says.
    pub subs: Vec<Subagent>,
    /// Those listed beside its transcript, as last read.
    pub listed: Vec<Subagent>,
    /// When hosted children were last looked for.
    pub hosted_at: Ms,
    /// Each run's numbers, by its id.
    pub stats: HashMap<String, RunStat>,
    /// How the transcripts say each run stands; None until read, or for an
    /// agent that can't say.
    pub follow: Option<Box<dyn SubagentRuns>>,
    pub dock_was: HashSet<String>,
    pub dock_done: Vec<DoneRun>,
    pub dock_serial: u64,
    /// Each workflow run's files, by its folder; and each workflow task's
    /// folder, by its id.
    pub flows: HashMap<String, FlowSeen>,
    pub flow_dirs: HashMap<String, String>,
    /// What each task's output file last held, by its path.
    pub outs: HashMap<String, Tailed>,
    /// The files each task's command writes, by its call, worked out once
    /// (c.writes).
    pub writes: HashMap<String, Vec<String>>,
    /// The processes under its running tasks, as last read (jobprocs.rs).
    pub procs: super::jobprocs::JobProcs,
    /// Finished tasks' rows in the background view as last drawn.
    pub job_rows: Mutex<HashMap<String, rush_ui_list_extras::jobs::RowsMemo>>,
    /// The session's tasks folder, found under its host's scratch.
    pub task_dir: String,
    pub task_dir_for: String,
    pub task_dir_at: Ms,
    /// Where the pick on the dock's running rows was (runPick).
    pub run_pick: usize,
    /// The agents rush hosted for the session's shell or its spawn_agent
    /// calls, by the step that ran each (spawns.go's c.spawns).
    pub spawns: HashMap<String, SpawnRun>,
    /// The sessions rush hosted for it that aren't among its runs, by
    /// their rush session: those started beside it (start_agent, or
    /// `rush session start --meta startedFrom=…`), and those no step's
    /// window holds. Each is kept only for what it asks you, which is a
    /// card in this session as its runs' asks are (Rust-only).
    pub askers: HashMap<String, SpawnRun>,
    /// The steps whose agent is looked for by its session, not found yet:
    /// when each was last looked for, and whether it's given up on, looked
    /// for past its command's end (spawnRun.looked, lost).
    pub looked: HashMap<String, (Ms, bool)>,
    /// The steps that ran an agent, and the session (its serial) and
    /// version of its steps they were worked out at.
    pub spawn_steps: ((u64, u64), Vec<rush_convo::StepId>),
    /// Whether each step ran an agent, by the session (its serial) and the
    /// step, as of its call's input: a step is read for it once, not
    /// again each time another lands.
    pub spawn_seen: (u64, HashMap<rush_convo::StepId, (usize, bool)>),
    /// What this frame shows of them all (running.rs).
    pub shown: super::running::Shown,
    pub reading: bool,
    pub read_at: Ms,
    pub kick: bool,
    pub asked: HashSet<String>,
    pub reader: Arc<Mutex<Reader>>,
    pub path: String,
    /// The worktree each run worked in, when not the session's, by its id
    /// (subWT).
    pub wt: HashMap<String, String>,
    /// Every run's numbers are followed, not only those working: the
    /// subagents view is on screen (followedSubs).
    pub follow_all: bool,
    /// The run shown whole, when one is.
    pub detail: Option<Detail>,
    /// The run shown whole is long and shows only its end, and its pane
    /// is scrolled to the top of that: more of what came before is read
    /// (Rust-only).
    pub detail_more: bool,
    /// Set once a run is picked to show whole, or asks for more, till
    /// that's read: a reading under way stops reading the runs' numbers
    /// (each a whole transcript, hundreds of them) and reads it first; the
    /// rest is read next (Rust-only: it waited behind them all).
    pub hurry: Arc<AtomicBool>,
    /// The running run picked in the Subagents tab, its transcript
    /// waited on so each write is read at once (subfollow).
    pub live: Option<super::subfollow::Follow>,
    /// Changes is open: every run's conversation is read whole, for its
    /// edits (rushmode.go:99-118).
    pub full_want: bool,
    /// Each run's conversation read whole, by id, while Changes was open
    /// (fullSubs); handed to the session as its helpers (setHelpers).
    pub full: HashMap<String, Arc<Session>>,
    /// Every run was read whole for Changes before [`Runs::evict`] let
    /// them go: they're read whole again when the session next shows, so
    /// its Changes (and the header's count of them) are as they were
    /// (Rust-only; Go never lets fullSubs go).
    pub full_again: bool,
}

impl Runs {
    /// Lets go of what's held of its runs' conversations, read whole or
    /// read on (Rust-only, evict.rs): the agents rush hosted for it, every
    /// run read for Changes, the runs read on for their numbers, the
    /// process table. Their numbers, rows, picks and the run shown whole
    /// stay; what's let go is read again from the transcripts once the
    /// session shows (refresh: a run due whole and not held is due at
    /// once). Not while a read is out, which would bring them back: None
    /// then, else what was let go, to drop off the UI thread.
    pub fn evict(&mut self) -> Option<Evicted> {
        if self.reading {
            return None;
        }
        let Ok(mut r) = self.reader.try_lock() else {
            return None;
        };
        self.full_again |= self.full.keys().any(|id| !id.starts_with(SPAWN_PREFIX));
        let on: Vec<String> = r
            .tails
            .iter()
            .filter(|(_, f)| matches!(f, Followed::Read(..)))
            .map(|(id, _)| id.clone())
            .collect();
        let read_on: Vec<Followed> = on.iter().filter_map(|id| r.tails.remove(id)).collect();
        Some(Evicted {
            full: std::mem::take(&mut self.full),
            reader_full: std::mem::take(&mut r.full),
            read_on,
            table: r.table.take(),
        })
    }

    /// Whether [`Runs::evict`] would let anything go.
    pub fn holds(&self) -> bool {
        !self.full.is_empty()
            || self.reader.try_lock().is_ok_and(|r| {
                !r.full.is_empty()
                    || r.table.is_some()
                    || r.tails.values().any(|f| matches!(f, Followed::Read(..)))
            })
    }
}

/// What [`Runs::evict`] let go: dropped where it's handed (a long
/// conversation is thousands of frees).
pub struct Evicted {
    full: HashMap<String, Arc<Session>>,
    read_on: Vec<Followed>,
    // Held only to be dropped where it's handed.
    #[allow(dead_code)]
    reader_full: HashMap<String, (u64, Ms, Option<ReadOn>)>,
    #[allow(dead_code)]
    table: Option<rush_sys::proc::Table>,
}

impl Evicted {
    /// How many conversations it holds (each a run's).
    pub fn conversations(&self) -> usize {
        self.full.len() + self.read_on.len()
    }
}

/// What a read is asked for.
struct Ask {
    now: Ms,
    pub path: String,
    kind: String,
    decode: Option<Decode>,
    gone: bool,
    /// When a rush session's host started, and its agent's process, 0
    /// unknown: a run last written before the later was cut off by it.
    host_start: Ms,
    agent_pid: i32,
    /// What its host says runs now, when it keeps its agent's list.
    on: Option<Arc<RunsNow>>,
    stats: Vec<(String, String)>,
    calls: Vec<String>,
    outs: Vec<(String, Option<Tailed>)>,
    flows: Vec<String>,
    task_dir: Option<(String, String)>,
    /// The processes to read, while a running task is opened.
    procs: Option<super::jobprocs::ProcAsk>,
    /// The hosts to ask for the agents rush hosted for this session, and
    /// its rush id.
    spawned: Option<(Arc<dyn super::host::Hosts>, String)>,
    /// The agents its steps ran to look for by their sessions; the
    /// session's own profile, its id, its transcript, and the transcripts
    /// already someone's (refreshSpawns' want, findSpawn).
    want: Vec<Want>,
    mine: Vec<rush_core::adapter::Profile>,
    parent: String,
    taken: HashSet<String>,
    /// Spawned agents' own sessions to read, Claude Code's format.
    whole: HashSet<String>,
    /// The kind each run is, for its prices.
    kinds: HashMap<String, String>,
    /// The runs whose worktree isn't known yet, and the session's folder.
    wt_for: Vec<(String, String)>,
    cwd: String,
    /// The run shown whole, whether its view has a reading yet, how its
    /// view last drew (to lay out what's read the same way), and whether
    /// it asks for more of what came before its end (scrolled to its top).
    detail: Option<(String, DetailSrc, bool, crate::worker::Drawn, bool)>,
    /// Set while the run shown whole waits for its reading (Runs::hurry):
    /// the runs' numbers and the rest stop where they are for it.
    hurry: Arc<AtomicBool>,
    /// The runs to read whole: id, path, whether it's a spawned agent's
    /// own session rather than a subagent's sidechain, and the kind of
    /// agent that reads it back when it isn't in Claude Code's format.
    full: Vec<(String, String, bool, String)>,
}

/// What a read brought.
struct Got {
    now: Ms,
    pub path: String,
    subs: Option<Vec<Subagent>>,
    follow: Option<Box<dyn SubagentRuns>>,
    stats: HashMap<String, RunStat>,
    outs: HashMap<String, Tailed>,
    flows: HashMap<String, Workflow>,
    task_dir: Option<(String, String)>,
    procs: Option<super::jobprocs::JobProcs>,
    spawned: Option<Vec<super::host::Spawned>>,
    /// The sessions found for the agents looked for, by their step.
    found: HashMap<String, rush_core::adapter::Session>,
    wt: HashMap<String, String>,
    detail: Option<(String, DetailGot)>,
    /// The runs read whole again, as they now are.
    full: HashMap<String, Arc<Session>>,
    /// Stopped short for the run shown whole: the rest is read next.
    cut_short: bool,
}

impl Got {
    /// A read that brought nothing yet.
    fn empty(now: Ms, path: String) -> Got {
        Got {
            now,
            path,
            subs: None,
            follow: None,
            stats: HashMap::new(),
            outs: HashMap::new(),
            flows: HashMap::new(),
            task_dir: None,
            procs: None,
            spawned: None,
            found: HashMap::new(),
            wt: HashMap::new(),
            detail: None,
            full: HashMap::new(),
            cut_short: false,
        }
    }
}

/// Rush-only: reads what's asked, and should the reading panic, comes
/// back all the same, saying so for the run shown whole: a reading that
/// never came back left `reading` set, and nothing was read again (every
/// run stayed "reading its conversation…"). What the reader held may be
/// half-written: it starts afresh.
fn read_guarded(ask: Ask, reader: &Mutex<Reader>, reg: &rush_core::adapter::Registry) -> Got {
    let (now, path) = (ask.now, ask.path.clone());
    let shown = ask.detail.as_ref().map(|(id, ..)| id.clone());
    let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ask.read(reader, reg)));
    let p = match read {
        Ok(got) => return got,
        Err(p) => p,
    };
    *reader.lock().unwrap_or_else(|e| e.into_inner()) = Reader::default();
    let why = p
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_default();
    let mut got = Got::empty(now, path);
    got.detail = shown.map(|id| (id, DetailGot::Failed(format!("rush panicked: {why}"))));
    got
}

impl Ask {
    /// When the session's agent last (re)started: its host's start, or its
    /// agent's process's if later; 0 unknown.
    fn since(&self) -> Ms {
        let agent = (self.host_start != 0 && self.agent_pid > 0)
            .then(|| rush_sys::proc::started(self.agent_pid))
            .flatten()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as Ms);
        self.host_start.max(agent)
    }

    /// Reads what's asked; blocks on the disk.
    fn read(self, reader: &Mutex<Reader>, reg: &rush_core::adapter::Registry) -> Got {
        let mut r = reader.lock().unwrap_or_else(|e| e.into_inner());
        let mut got = Got::empty(self.now, self.path.clone());
        if let Some((h, parent)) = &self.spawned {
            let children = h.spawned(parent);
            for child in &children {
                let id = format!("{SPAWN_PREFIX}{}", child.id);
                if child.beside || !child.transcript.is_empty() {
                    r.replays.remove(&id);
                    continue;
                }
                if r.replays
                    .get(&id)
                    .is_some_and(|(at, live, _)| (*at, *live) == (child.updated, child.live))
                {
                    continue;
                }
                if let Some(session) = h.replay_child(&child.id, &child.kind) {
                    let session = Arc::new(session);
                    let ag = super::overview::Agentry {
                        reg,
                        kind: &child.kind,
                    };
                    got.stats.insert(
                        id.clone(),
                        RunStat::of(&session, &self.calls).priced(&session, &ag),
                    );
                    got.full.insert(id.clone(), session.clone());
                    r.replays.insert(id, (child.updated, child.live, session));
                }
            }
            got.spawned = Some(children);
        }
        let hurry = |got: &mut Got| {
            let h = self.hurry.load(Ordering::Relaxed);
            got.cut_short |= h;
            h
        };
        let mut taken = self.taken.clone();
        for w in &self.want {
            if hurry(&mut got) {
                break;
            }
            if let Some(s) = find_spawn(
                reg,
                w,
                &self.mine,
                &self.parent,
                &self.path,
                &taken,
                self.now,
            ) {
                taken.insert(s.transcript.clone());
                got.found.insert(w.step.clone(), s);
            }
        }
        if !self.path.is_empty() {
            let mut subs = r.list.list(&self.path);
            if let Some(on) = &self.on {
                for sa in &mut subs {
                    on.rename(&sa.id, &mut sa.description);
                }
            }
            if !subs.is_empty() {
                if r.follow.is_none() {
                    r.follow = reg.follow_runs(&self.kind);
                }
                if let Some(f) = r.follow.as_mut() {
                    f.set_gone(self.gone);
                    // Its session's process still holds it: a quiet run
                    // is working, not done (only a real end ends it).
                    f.set_alive(!self.gone);
                    f.set_since(self.since());
                    f.set_now(self.on.clone());
                    f.update_runs(&self.path, &sub_runs(&subs));
                    got.follow = Some(f.clone_runs());
                }
            }
            got.subs = Some(subs);
        }
        if let Some(decode) = &self.decode {
            // Every run's numbers again when the tasks asked about change;
            // else only those whose transcripts grew.
            let again = r.calls != self.calls;
            if again {
                r.calls.clone_from(&self.calls);
            }
            // Rust-only: a run whose numbers are no longer followed (the
            // subagents view closed, a finished run off the dock) isn't
            // kept read: each is a whole conversation, and a session can
            // have hundreds. Its numbers stay; it's read again if asked.
            let before = r.tails.len();
            r.tails
                .retain(|id, _| self.stats.iter().any(|(want, _)| want == id));
            let mut let_go = r.tails.len() != before;
            for (id, path) in &self.stats {
                if hurry(&mut got) {
                    break;
                }
                let kind = self
                    .kinds
                    .get(id)
                    .map_or(self.kind.as_str(), String::as_str);
                let ag = super::overview::Agentry { reg, kind };
                let how = Follow {
                    decode,
                    again,
                    now: self.now,
                    calls: &self.calls,
                    stop: Some(&self.hurry),
                };
                let was = r.tails.remove(id);
                let was_let = match &was {
                    Some(Followed::Let { size, .. }) => Some(*size),
                    _ => None,
                };
                let (f, st) = follow_run(was, path, self.whole.contains(id), &how, &ag);
                // A conversation read whole, or read on, and let go.
                let_go |= matches!(&f, Some(Followed::Let { size, .. }) if Some(*size) != was_let);
                if let Some(f) = f {
                    r.tails.insert(id.clone(), f);
                }
                if let Some(st) = st {
                    got.stats.insert(id.clone(), st);
                }
            }
            if let_go {
                // What those held goes back to the system, not kept by the
                // allocator for the next (Rust-only).
                rush_sys::mem::give_back();
            }
        }
        // The runs read whole, again only once each grew: one in Claude
        // Code's format read on from where it got to (the UI's copy is
        // copied first while it still holds it), a spawned agent's in
        // another format by its own adapter (spawnRun.view).
        // A run no longer read whole isn't kept read on.
        r.full
            .retain(|id, _| self.full.iter().any(|(want, ..)| want == id));
        for (id, path, whole, kind) in &self.full {
            if hurry(&mut got) {
                break;
            }
            let size = std::fs::metadata(path).map_or(0, |m| m.len());
            // Rust-only: one that grew is read again FULL_EVERY at most,
            // not on every write: the UI holds what it read, so each
            // reading copies it whole first.
            if r.full
                .get(id)
                .is_some_and(|(at, when, _)| *at == size || self.now - *when < FULL_EVERY)
            {
                continue;
            }
            let kept = r.full.remove(id).and_then(|(_, _, k)| k);
            let mut tailed = None;
            let s = if !kind.is_empty() {
                read_history(reg, kind, path).map(Arc::new)
            } else if let Some(decode) = &self.decode {
                let (mut t, mut s) = kept.unwrap_or_else(|| {
                    let t = if *whole {
                        Tail::new(path, decode.clone())
                    } else {
                        Tail::subagent(path, decode.clone())
                    };
                    (t, Arc::new(Session::new()))
                });
                match t.read(Arc::make_mut(&mut s)) {
                    Ok(_) => {
                        tailed = Some((t, s.clone()));
                        Some(s)
                    }
                    Err(_) => None,
                }
            } else {
                None
            };
            // A history-backed run already has a full reading here. Use
            // that same reading for the dock, without a second file read.
            if !kind.is_empty()
                && let Some(session) = &s
                && !session.turns.is_empty()
            {
                let ag = super::overview::Agentry { reg, kind };
                got.stats.insert(
                    id.clone(),
                    RunStat::of(session, &self.calls).priced(session, &ag),
                );
            }
            r.full.insert(id.clone(), (size, self.now, tailed));
            // One that can't be read isn't asked again until it grows.
            got.full.insert(id.clone(), s.unwrap_or_default());
        }
        match &self.detail {
            Some((id, src, shown, drawn, more)) => {
                if !shown {
                    // A view afresh: built whole for it, never topped up
                    // from a tail it didn't take.
                    r.hist = None;
                    r.detail = None;
                }
                got.detail = Some((
                    id.clone(),
                    read_detail(&mut r, id, src, self.decode.as_ref(), reg, drawn, *more),
                ));
                // What it waited for is read: the next reading isn't
                // stopped short.
                if !shown || *more {
                    self.hurry.store(false, Ordering::Relaxed);
                }
            }
            // Rust-only: nothing's shown whole: its tail goes too.
            None => {
                r.detail = None;
                r.hist = None;
            }
        }
        match &self.procs {
            Some(a) => got.procs = Some(super::jobprocs::read(&mut r.table, a)),
            None => r.table = None,
        }
        drop(r);
        if !self.wt_for.is_empty() {
            let paths: Vec<&str> = self.wt_for.iter().map(|(_, p)| p.as_str()).collect();
            let wts = rush_fleet::sub_worktrees(&paths, &self.cwd);
            for (id, p) in &self.wt_for {
                if let Some(wt) = wts.get(p) {
                    got.wt.insert(id.clone(), wt.clone());
                }
            }
        }
        for (p, was) in self.outs {
            if let Some(t) = read_tail(&p, was.as_ref()) {
                got.outs.insert(p, t);
            }
        }
        for d in self.flows {
            got.flows.insert(d.clone(), read_workflow(Path::new(&d)));
        }
        if let Some((tmp, sid)) = self.task_dir {
            got.task_dir = Some((sid.clone(), find_task_dir(&tmp, &sid)));
        }
        got
    }
}

/// Another agent's session read back by its adapter, whole (spawnRun.view's
/// Sess for an agent not in Claude Code's format).
fn read_history(reg: &rush_core::adapter::Registry, kind: &str, path: &str) -> Option<Session> {
    let ad = reg.session_reader(rush_core::adapter::migrated(kind).as_str(), |a| {
        a.history_reader().is_some()
    })?;
    let h = ad.history_reader()?;
    let src = rush_core::adapter::Session {
        kind: rush_core::adapter::Kind::from(kind),
        transcript: path.to_string(),
        ..rush_core::adapter::Session::default()
    };
    let evs = rush_core::adapter::read_history(h, &src, 0).ok()?;
    let mut s = Session::new();
    kind.clone_into(&mut s.info.kind);
    for e in &evs {
        s.apply(e, 0);
    }
    Some(s)
}

/// Reads what the run shown whole has gained: a transcript's new lines,
/// or another agent's session read again.
fn read_detail(
    r: &mut Reader,
    id: &str,
    src: &DetailSrc,
    decode: Option<&Decode>,
    reg: &rush_core::adapter::Registry,
    drawn: &crate::worker::Drawn,
    more: bool,
) -> DetailGot {
    let warm = |s: &mut Session| crate::worker::warm(s, drawn, None, false);
    match src {
        DetailSrc::Transcript { path, whole } => {
            let Some(decode) = decode else {
                return DetailGot::Failed("rush can't read this agent's transcripts".into());
            };
            let end = crate::worker::TAIL_END;
            let size = std::fs::metadata(path).map_or(0, |m| m.len());
            let long = size > end;
            if r.detail.as_ref().is_none_or(|(at, _)| at != id) {
                // Rust-only: its numbers' reading has the whole of it
                // already (every run's while the subagents view shows):
                // taken over, topped up, rather than read again from the
                // start. Its numbers read it afresh next time. Not a long
                // one's: it's one turn, laid out whole, so only its end.
                if !long
                    && matches!(r.tails.get(id), Some(Followed::Read(..)))
                    && let Some(Followed::Read(mut t, mut s)) = r.tails.remove(id)
                    && t.path.to_string_lossy() == path.as_str()
                    && t.read(&mut s).is_ok()
                {
                    r.detail = Some((id.to_string(), t));
                    r.detail_win = 0;
                    let w = warm(&mut s);
                    return DetailGot::Seeded(s, w);
                }
                // Rust-only: a long one's end first, at once, as a long
                // session opens; more of it as its pane scrolls up to it.
                // Read from its start a slice a time, a long run opened at
                // its first turn.
                let mut t = match (*whole, long) {
                    (true, false) => Tail::new(path, decode.clone()),
                    (false, false) => Tail::subagent(path, decode.clone()),
                    (true, true) => Tail::from_end(path, end, decode.clone()),
                    (false, true) => Tail::subagent_from_end(path, end, decode.clone()),
                };
                let mut s = Session::new();
                let read = if long {
                    // Its end, built here: it shows at once.
                    t.fetch_most(end as usize).map(|f| {
                        f.apply(&mut s);
                    })
                } else {
                    // A short one whole, at once, rather than a slice a
                    // reading applied on the UI thread.
                    t.read(&mut s).map(|_| ())
                };
                if let Err(e) = read {
                    return DetailGot::Failed(e.to_string());
                }
                r.detail = Some((id.to_string(), t));
                r.detail_win = if long { end } else { 0 };
                let w = warm(&mut s);
                return if long {
                    DetailGot::End(Box::new(s), w)
                } else {
                    DetailGot::Seeded(Box::new(s), w)
                };
            } else if r.detail_win > 0 && more {
                // Scrolled to the top of what it has: four times as much of
                // its end, or the whole of it once that's most of it, read
                // on from there as it grows. A step at a time back, each
                // read costs what all those before it did together.
                let win = r.detail_win.saturating_mul(4);
                let all = size <= win;
                let mut t = match (*whole, all) {
                    (true, true) => Tail::new(path, decode.clone()),
                    (false, true) => Tail::subagent(path, decode.clone()),
                    (true, false) => Tail::from_end(path, win, decode.clone()),
                    (false, false) => Tail::subagent_from_end(path, win, decode.clone()),
                };
                let mut s = Session::new();
                return match t.read(&mut s) {
                    Ok(_) => {
                        r.detail = Some((id.to_string(), t));
                        r.detail_win = if all { 0 } else { win };
                        let w = warm(&mut s);
                        DetailGot::Whole(Box::new(s), w)
                    }
                    Err(e) => DetailGot::Failed(e.to_string()),
                };
            }
            let Some((_, t)) = r.detail.as_mut() else {
                unreachable!("the tail was just set")
            };
            match t.fetch_most(crate::worker::TAIL_SLICE) {
                Ok(f) => DetailGot::Fresh(f),
                Err(e) => DetailGot::Failed(e.to_string()),
            }
        }
        DetailSrc::Hosted => {
            r.detail = None;
            let Some((at, live, session)) = r.replays.get(id) else {
                return DetailGot::Failed("no conversation available yet".into());
            };
            let seen = (id.to_string(), usize::from(*live), *at as u64);
            if r.hist.as_ref() == Some(&seen) {
                return DetailGot::History(None);
            }
            r.hist = Some(seen);
            DetailGot::History(Some(Box::new((**session).clone())))
        }
        DetailSrc::History { kind, path } => {
            r.detail = None;
            if r.hist.as_ref().is_some_and(|(at, ..)| at != id) {
                r.hist = None;
            }
            let Some(ad) = reg.session_reader(rush_core::adapter::migrated(kind).as_str(), |a| {
                a.history_reader().is_some()
            }) else {
                return DetailGot::Failed(format!("rush can't read {kind}'s sessions"));
            };
            let Some(h) = ad.history_reader() else {
                return DetailGot::Failed(format!("rush can't read {kind}'s sessions"));
            };
            let s = rush_core::adapter::Session {
                kind: rush_core::adapter::Kind::from(kind.as_str()),
                transcript: path.clone(),
                ..rush_core::adapter::Session::default()
            };
            match rush_core::adapter::read_history(h, &s, 0) {
                Ok(evs) => {
                    let size = std::fs::metadata(path).map_or(0, |m| m.len());
                    let seen = (id.to_string(), evs.len(), size);
                    if r.hist.as_ref() == Some(&seen) {
                        return DetailGot::History(None);
                    }
                    r.hist = Some(seen);
                    let mut sess = Session::new();
                    rush_convo::reading::apply_events(&mut sess, &evs, false);
                    DetailGot::History(Some(Box::new(sess)))
                }
                Err(e) => DetailGot::Failed(e.to_string()),
            }
        }
    }
}

/// The session's tasks folder under its host's scratch:
/// claude-*/*/<sid>/tasks (jobOutput's glob).
fn find_task_dir(tmp: &str, sid: &str) -> String {
    let dirs = |p: &Path, pre: &str| -> Vec<std::path::PathBuf> {
        let mut v: Vec<_> = std::fs::read_dir(p)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(pre))
            .map(|e| e.path())
            .collect();
        v.sort();
        v
    };
    for c in dirs(Path::new(tmp), "claude-") {
        for d in dirs(&c, "") {
            let t = d.join(sid).join("tasks");
            if t.is_dir() {
                return t.to_string_lossy().into_owned();
            }
        }
    }
    String::new()
}

/// What the call that ran step's agent says it's for, its title
/// (spawnTitle).
fn spawn_title(s: &Session, step: &str) -> String {
    let Some(i) = s.step_by_call(step) else {
        return String::new();
    };
    let c = s.step(i).call();
    let d = crate::style::one_line(&c.input.description);
    if d.is_empty() {
        crate::style::one_line(&c.title)
    } else {
        d
    }
}

/// The runs as the adapter's follower takes them (twopass.go subRuns).
/// The list's row key of the session id a spawned agent wrote, under
/// profile: what links it to the session that ran it (followSpawn's
/// state.Key(Profile.Name, "i:"+ID[:8])). None when either is unknown.
fn spawn_row(profile: &str, id: &str) -> Option<String> {
    let short = id.get(..8).filter(|_| !profile.is_empty())?;
    Some(rush_state::key(profile, &format!("i:{short}")))
}

fn sub_runs(subs: &[Subagent]) -> Vec<SubagentRun> {
    subs.iter()
        .map(|sa| SubagentRun {
            id: sa.id.clone(),
            tool_use_id: sa.tool_use_id.clone(),
            depth: sa.depth,
            mod_time: sa.modified,
            born: sa.born,
            born_ns: sa.born_ns,
            kind: sa.typ.clone(),
            description: sa.description.clone(),
            path: sa.path.clone(),
            finished: false,
        })
        .collect()
}

/// Session key's runs.
pub fn runs<'a>(m: &'a mut Model, key: &str) -> &'a mut Runs {
    &mut conn(m, key).runs
}

/// Takes the steps that ran an agent as the worker that read the whole
/// conversation worked them out, when they're of the session open now:
/// the first refresh after it needn't look at every step, nor the one
/// after the next step lands.
pub fn prime_spawns(m: &mut Model, key: &str, sp: crate::worker::SpawnSteps) {
    let Some(v) = m.session.as_ref().filter(|v| v.key == key) else {
        return;
    };
    if (v.sess.serial(), v.sess.step_ver()) != sp.of {
        return;
    }
    let Some(c) = m.kept.get::<super::Core>().conns.get_mut(key) else {
        return;
    };
    c.runs.spawn_seen = (sp.of.0, sp.seen);
    c.runs.spawn_steps = (sp.of, sp.ids);
}

/// The subagent tasks have that no listed run has (jobSubs): an agent
/// that keeps no transcript for its subagents, or Claude Code's run not
/// listed yet.
pub fn job_subs(s: &Session, have: &[Subagent], claude: bool) -> Vec<Subagent> {
    let mut out = Vec::new();
    // Looked up, not scanned for each task: the dock asks every frame,
    // and a session of hundreds of runs and tasks made it tasks × runs
    // string compares (Rust-only).
    let mut calls: Option<HashSet<&str>> = None;
    let mut ids: Option<HashSet<&str>> = None;
    for j in s.jobs() {
        if s.job_kind(j) != "subagent" || claude && !j.running() {
            continue;
        }
        let calls = calls.get_or_insert_with(|| {
            have.iter()
                .map(|sa| sa.tool_use_id.as_str())
                .filter(|c| !c.is_empty())
                .collect()
        });
        // Claude Code's task id is its run's agent id.
        if !j.tool_use_id.is_empty() && calls.contains(j.tool_use_id.as_str())
            || claude
                && ids
                    .get_or_insert_with(|| have.iter().map(|sa| sa.id.as_str()).collect())
                    .contains(j.id.as_str())
        {
            continue;
        }
        out.push(Subagent {
            id: format!("{JOB_SUB_PREFIX}{}", j.id),
            typ: if j.agent.is_empty() {
                "subagent".into()
            } else {
                j.agent.clone()
            },
            description: j.label.clone(),
            tool_use_id: j.tool_use_id.clone(),
            depth: 1,
            born: j.start,
            ..Subagent::default()
        });
    }
    out
}

/// subs with the subagent tasks they lack (withJobSubs).
pub fn with_job_subs(s: &Session, mut subs: Vec<Subagent>, claude: bool) -> Vec<Subagent> {
    subs.retain(|sa| !sa.id.starts_with(JOB_SUB_PREFIX));
    let more = job_subs(s, &subs, claude);
    subs.extend(more);
    subs
}

/// How a subagent known by its task stands: as the task (jobSubState).
fn job_sub_state(s: &Session, sa: &Subagent) -> (String, bool) {
    let id = sa.id.trim_start_matches(JOB_SUB_PREFIX);
    match s.job(id) {
        Some(j) if j.running() => (String::new(), true),
        Some(j) => (j.status.clone(), false),
        None => (String::new(), false),
    }
}

/// How the command step id ran stands: still running, or its background
/// shell; else how it ended (stepState).
pub fn step_state(s: &Session, id: &str) -> (String, bool) {
    for j in s.jobs() {
        if j.tool_use_id == id {
            if j.running() {
                return (String::new(), true);
            }
            if j.status == "failed" || j.status == "stopped" {
                return (j.status.clone(), false);
            }
        }
    }
    match s.step_by_call(id).map(|i| s.step(i).status) {
        Some(Status::Running) => (String::new(), true),
        Some(Status::Failed) => ("failed".into(), false),
        Some(Status::Lost) => ("stopped".into(), false),
        _ => (String::new(), false),
    }
}

impl Runs {
    /// What a spawned agent rush hosts does now, as its host says, for
    /// run id: Some("") while it works without saying what; None for any
    /// other run, or one that has stopped without detail.
    pub fn hosted_doing(&self, id: &str) -> Option<String> {
        let r = self.spawns.get(id.strip_prefix(SPAWN_PREFIX)?)?;
        (!r.hosted.is_empty() && (r.live || !r.detail.is_empty()))
            .then(|| crate::style::one_line(&r.detail))
    }

    /// Its runs again: those listed, the spawned agents found, and those
    /// only a task says.
    pub fn rebuild(&mut self, s: &Session, claude: bool) {
        let title = |step: &str| spawn_title(s, step);
        let spawned = spawn_subs(&self.spawns, &title);
        // A call of its own another model answered (rush-claude's
        // others.rs): the model's run, rush hosts, is the call's run, not
        // Claude Code's stand-in for it (Rust-only).
        let calls: HashSet<String> = spawned
            .iter()
            .map(|sa| sa.tool_use_id.clone())
            .filter(|c| !c.is_empty())
            .collect();
        let mut subs: Vec<Subagent> = self
            .listed
            .iter()
            .filter(|sa| sa.tool_use_id.is_empty() || !calls.contains(&sa.tool_use_id))
            .cloned()
            .collect();
        subs.extend(spawned);
        self.subs = with_job_subs(s, subs, claude);
    }

    /// Takes in the sessions rush hosted for this one: each known one's
    /// state, and a new one under the step that started it, its harness
    /// said which, else the step whose window holds it (onSpawnFound).
    /// One started beside it (start_agent) is a session of its own, never
    /// a run of this one's. One missing from MISSED_GONE lookings in a row
    /// is taken for gone, asking nothing, so it's no longer looked for
    /// every two seconds (Rust-only).
    fn take_spawned(
        &mut self,
        s: &Session,
        found: Vec<super::host::Spawned>,
        now: Ms,
    ) -> Vec<String> {
        let mut links = Vec::new();
        let mut wins = None;
        let seen: HashSet<String> = found.iter().map(|h| h.id.clone()).collect();
        for (id, r) in &mut self.spawns {
            if r.hosted.is_empty() || seen.contains(id) {
                continue;
            }
            r.missed = r.missed.saturating_add(1);
            if r.missed >= crate::spawns::MISSED_GONE {
                if r.live && r.ended.is_empty() {
                    r.ended = "stopped".into();
                }
                r.live = false;
                r.needs.clear();
                r.asking.clear();
                r.answered.clear();
            }
        }
        self.askers.retain(|id, r| {
            if !seen.contains(id) {
                r.missed = r.missed.saturating_add(1);
            }
            r.missed < crate::spawns::MISSED_GONE
        });
        for h in found {
            if h.beside {
                self.ask_only(h);
                continue;
            }
            // spawnedBy establishes membership even before the launcher
            // appears, and even for harnesses that never record the call.
            // Prefer a stable call id to a time match, including on replay.
            let step = if !h.step.is_empty() {
                // A background child's call can arrive after it finished.
                // Keep the id so a later rebuild can attach it directly.
                h.step.clone()
            } else if let Some(r) = self
                .spawns
                .get(&h.id)
                .filter(|r| !r.step.is_empty() && s.step_by_call(&r.step).is_some())
            {
                r.step.clone()
            } else {
                let wins = wins.get_or_insert_with(|| windows(s, now, SPAWN_GRACE));
                claim(wins, &h.kind, &h.prompt, h.born, false).to_string()
            };
            if let Some(r) = self.spawns.get_mut(&h.id) {
                r.step = step;
                r.missed = 0;
                if r.path.is_empty() {
                    r.path = h.transcript;
                }
                if r.row.is_empty()
                    && let Some(row) = spawn_row(&h.profile, &h.session_id)
                {
                    links.push(row.clone());
                    r.row = row;
                }
                if !h.model.is_empty() {
                    r.model = h.model;
                }
                r.live = h.live;
                r.ended = h.ended;
                r.title = h.title;
                r.detail = h.detail;
                r.take_asks(h.needs, h.asking);
                continue;
            }
            let row = spawn_row(&h.profile, &h.session_id);
            links.extend(row.clone());
            let mut r = SpawnRun {
                step,
                kind: h.kind,
                name: h.name,
                prompt: h.prompt,
                model: h.model,
                path: h.transcript,
                born: h.born,
                hosted: h.id.clone(),
                live: h.live,
                title: h.title,
                detail: h.detail,
                ended: h.ended,
                row: row.unwrap_or_default(),
                ..SpawnRun::default()
            };
            r.take_asks(h.needs, h.asking);
            self.spawns.insert(h.id, r);
        }
        links
    }

    /// Keeps what hosted session h, not one of this session's runs, asks
    /// you, to be its card here: what it's called is its own session's
    /// name, as its row in the list says, when it has one (Rust-only).
    fn ask_only(&mut self, h: super::host::Spawned) {
        let r = self.askers.entry(h.id.clone()).or_default();
        r.hosted = h.id;
        r.kind = h.kind;
        r.name = h.name;
        r.prompt = if h.title.trim().is_empty() {
            h.prompt
        } else {
            h.title.clone()
        };
        r.title = h.title;
        r.detail = h.detail;
        r.model = h.model;
        r.born = h.born;
        r.live = h.live;
        r.ended = h.ended;
        r.missed = 0;
        r.take_asks(h.needs, h.asking);
    }

    /// Takes in the sessions found for the agents its steps ran, each
    /// under the step that ran it, read from now on (onSpawnFound's found,
    /// followSpawn).
    fn take_found(
        &mut self,
        s: &Session,
        found: HashMap<String, rush_core::adapter::Session>,
        reg: &rush_core::adapter::Registry,
    ) -> Vec<String> {
        let mut links = Vec::new();
        for (id, f) in found {
            let Some(si) = s.step_by_call(&id) else {
                continue;
            };
            let taken = self
                .spawns
                .values()
                .any(|x| x.path == f.transcript || !x.hosted.is_empty() && x.step == id);
            if taken || self.spawns.get(&id).is_some_and(|x| !x.path.is_empty()) {
                continue;
            }
            let kind = if f.kind.as_str().is_empty() {
                String::new()
            } else {
                f.kind.as_str().to_string()
            };
            let Some(sp) = step_spawn(reg, s.step(si), &kind) else {
                continue;
            };
            self.looked.remove(&id);
            links.extend(spawn_row(&f.profile.name, &f.id));
            self.spawns.insert(
                id.clone(),
                SpawnRun {
                    step: id,
                    kind: if kind.is_empty() { sp.kind } else { kind },
                    name: sp.name,
                    prompt: sp.prompt,
                    model: if sp.model.is_empty() {
                        f.model
                    } else {
                        sp.model
                    },
                    path: f.transcript,
                    born: f.created_at,
                    ..SpawnRun::default()
                },
            );
            self.kick = true; // read it now
        }
        links
    }

    /// The rush session of spawned run id (a "spawn:" run), when rush
    /// hosts it (watchedHost's spawnRunFor).
    pub fn hosted_of(&self, id: &str) -> Option<&SpawnRun> {
        let h = id.strip_prefix(SPAWN_PREFIX)?;
        self.spawns.get(h).filter(|r| !r.hosted.is_empty())
    }

    /// The follower of the session's runs, as last read.
    pub fn follow(&self) -> Option<&dyn SubagentRuns> {
        self.follow.as_deref()
    }

    /// The folder of workflow task j's run, as its step's output says;
    /// "" until it has (workflowDir).
    pub fn flow_dir(&self, j: &Job) -> &str {
        self.flow_dirs.get(&j.id).map_or("", String::as_str)
    }

    /// What the files of the run in dir last said (workflowFiles; read by
    /// refresh).
    pub fn flow_files(&self, dir: &str) -> Option<&Workflow> {
        self.flows.get(dir).map(|f| &f.w)
    }

    /// How a subagent run stands: the status its task-finished notice
    /// gave (or failed), and whether it's still working (subStateIn).
    /// jobs is the session's subagent_jobs.
    pub fn state(
        &self,
        s: &Session,
        sa: &Subagent,
        jobs: &HashMap<String, &Job>,
        now: Ms,
    ) -> (String, bool) {
        if let Some(step) = sa.id.strip_prefix(SPAWN_PREFIX) {
            // A hosted one as its host says; else as the command that ran
            // it, or its background shell (spawnState).
            return match self.spawns.get(step) {
                Some(r) if !r.hosted.is_empty() => (r.ended.clone(), r.live),
                _ => step_state(s, &sa.tool_use_id),
            };
        }
        if sa.id.starts_with(JOB_SUB_PREFIX) {
            return job_sub_state(s, sa);
        }
        if !sa.workflow.is_empty()
            && let Some((a, running)) = super::workflow::agent_of(self, s, sa)
        {
            // A workflow's agent: as its workflow last said.
            return match a.state.as_str() {
                "running" | "queued" if running => (String::new(), true),
                "running" | "queued" => ("stopped".into(), false),
                "failed" | "stopped" => (a.state.clone(), false),
                _ => (String::new(), false),
            };
        }
        // When its transcript last grew: known without reading it.
        let last = sa.modified;
        // Its agent's own list says it runs, whatever was said before.
        let on = self.follow().and_then(|f| f.runs_now());
        if on.is_some_and(|n| n.ids.contains(&sa.id)) {
            return (String::new(), true);
        }
        let mut status = s
            .task_status
            .get(sa.id.as_str())
            .map(|s| s.to_string())
            .unwrap_or_default();
        let st = s.step_by_call(&sa.tool_use_id).map(|i| s.step(i));
        if st.is_some_and(|st| st.status == Status::Failed) && status.is_empty() {
            status = "failed".into();
        }
        // Claude Code says, in a session rush runs: its task runs until it
        // hears otherwise, however long the run goes quiet.
        let j = jobs.get(&sa.id).copied().or_else(|| {
            (!sa.tool_use_id.is_empty())
                .then(|| jobs.get(&format!("call:{}", sa.tool_use_id)).copied())
                .flatten()
        });
        if let Some(j) = j {
            if !j.running() && status.is_empty() && j.status != "ended" {
                status = j.status.clone();
            }
            // One its session stopped as it restarted, and the resumed
            // parent woke with a message, runs again with no new task.
            if !j.running()
                && let Some(f) = self.follow()
                && f.state(&sa.id, &sa.tool_use_id).0 == RunState::Running
                && f.going(&sa.id, &sa.tool_use_id, last, now).0
            {
                return (String::new(), true);
            }
            return (status, j.running());
        }
        // Otherwise the transcripts say.
        let Some(f) = self.follow() else {
            return (status, false);
        };
        let (rs, _, _) = f.state(&sa.id, &sa.tool_use_id);
        if !status.is_empty() && rs != RunState::Running {
            return (status, false); // said how it ended, and nothing woke it since
        }
        let (mut live, ended) = f.going(&sa.id, &sa.tool_use_id, last, now);
        // Its call still open says nothing once its session's agent has
        // gone, or started again since the run last wrote.
        if st.is_some_and(|st| st.status == Status::Running)
            && !f.gone()
            && !f.cut(last)
            && on.is_none_or(|n| n.in_turn)
        {
            live = true;
        }
        if live {
            return (String::new(), true);
        }
        (if status.is_empty() { ended } else { status }, false)
    }

    /// The runs still working, the latest started first: one writing
    /// doesn't move it, so the dock's rows stay put (runningSubs).
    pub fn running(&self, s: &Session, now: Ms) -> Vec<Subagent> {
        let jobs = s.subagent_jobs();
        let mut out: Vec<Subagent> = self
            .subs
            .iter()
            .rev()
            .filter(|sa| self.state(s, sa, &jobs, now).1)
            .cloned()
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.born_order()));
        out
    }

    /// The running subagents the dock shows: those in the background. One
    /// the turn waits on shows in the conversation, under its call; a
    /// workflow's, under its workflow's row (dockSubs). Notes those that
    /// left it as done.
    pub fn dock_subs(&mut self, s: &Session, running: &[Subagent], now: Ms) -> Vec<Subagent> {
        let out: Vec<Subagent> = running
            .iter()
            .filter(|sa| sa.workflow.is_empty())
            .filter(|sa| {
                !s.step_by_call(&sa.tool_use_id)
                    .is_some_and(|i| matches!(s.step(i).status, Status::Running | Status::Waiting))
            })
            .cloned()
            .collect();
        self.note_done(s, &out, now);
        out
    }

    /// Keeps the runs that were in the dock and now aren't, newest first,
    /// as finished at now, for DONE_FOR (noteDone).
    fn note_done(&mut self, s: &Session, run: &[Subagent], now: Ms) {
        if self.dock_serial != s.serial() {
            self.dock_serial = s.serial();
            self.dock_was.clear();
            self.dock_done.clear();
        }
        let is: HashSet<String> = run.iter().map(|sa| sa.id.clone()).collect();
        self.dock_done
            .retain(|d| !is.contains(&d.sa.id) && now - d.at <= DONE_FOR);
        for sa in &self.subs {
            if self.dock_was.contains(&sa.id) && !is.contains(&sa.id) {
                self.dock_done.insert(
                    0,
                    DoneRun {
                        sa: sa.clone(),
                        at: now,
                    },
                );
            }
        }
        self.dock_was = is;
    }

    /// The finished runs the dock shows (doneShown).
    pub fn done_shown(&self) -> &[DoneRun] {
        &self.dock_done[..self.dock_done.len().min(DONE_SHOWN)]
    }

    /// Whether subagent id started task j (madeBy).
    pub fn made_by(&self, j: &Job, id: &str) -> bool {
        self.stats
            .get(id)
            .is_some_and(|st| st.made.contains(&j.tool_use_id))
    }

    /// The run that started task j, if one did (jobOwner).
    pub fn job_owner(&self, j: &Job) -> Option<&Subagent> {
        self.subs.iter().find(|sa| self.made_by(j, &sa.id))
    }

    /// Task j's output file: the agent's own, else under the session's
    /// tasks folder once found (jobOutput).
    pub fn job_output(&self, j: &Job) -> String {
        if !j.output_file.is_empty() {
            return j.output_file.clone();
        }
        if self.task_dir.is_empty() {
            return String::new();
        }
        Path::new(&self.task_dir)
            .join(format!("{}.output", j.id))
            .to_string_lossy()
            .into_owned()
    }

    /// Task j's output as last read, when it has some.
    pub fn out_of(&self, j: &Job) -> Option<&Tailed> {
        self.outs.get(&self.job_output(j))
    }

    /// The files task j's command writes, as last worked out (jobWrites).
    pub fn writes_of(&self, j: &Job) -> &[String] {
        self.writes
            .get(&j.tool_use_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Task j's output and the file it's from: its own, else one its
    /// command writes (jobTailFrom).
    pub fn from_of(&self, s: &Session, j: &Job, now: Ms) -> (String, Option<&Tailed>) {
        let tailed = |p: &str| self.outs.get(p);
        rush_ui_list_extras::jobs::tail_from(
            s,
            j,
            &self.job_output(j),
            self.writes_of(j),
            &tailed,
            now,
        )
    }

    /// What task j's processes use, while they're read.
    pub fn usage_of(&self, j: &Job) -> Option<(u64, f64)> {
        self.procs.usage.get(&j.id).copied()
    }
}

/// The dock's tasks no running subagent started: those show under their
/// subagent instead (looseJobs).
pub fn loose_jobs<'a>(r: &Runs, s: &'a Session, running: &[Subagent]) -> Vec<&'a Job> {
    dock_jobs(s)
        .into_iter()
        .filter(|j| !running.iter().any(|sa| r.made_by(j, &sa.id)))
        .collect()
}

/// The dock's tasks subagent id started (jobsOf).
pub fn jobs_of<'a>(r: &Runs, s: &'a Session, id: &str) -> Vec<&'a Job> {
    dock_jobs(s)
        .into_iter()
        .filter(|j| r.made_by(j, id))
        .collect()
}

/// Whether the session's agent is known to have exited (sessionGone): a
/// past conversation, or a terminal one with no process.
fn gone(m: &Model, key: &str) -> bool {
    agent(m, key).is_some_and(|a| a.job.state == rush_core::agent::State::Done || a.pid == 0)
}

/// Asks to read session key's runs again at once, whatever the time.
pub fn kick(m: &mut Model, key: &str) {
    runs(m, key).kick = true;
}

/// Reads what session key's runs have gained, off the UI thread, when
/// it's due: once its list is first wanted, kicked, or a second on while
/// anything runs (refreshSubs). With no loop it's read here and now.
pub fn refresh(m: &mut Model, key: &str) {
    let now = m.now;
    let Some(a) = agent(m, key).cloned() else {
        return;
    };
    super::subfollow::sync(m, key);
    let kind = a.kind.as_str().to_string();
    let reg = m.reg.clone();
    let claude = reg.reads_as_claude(&kind);
    // A hosted child can write native transcripts even when its parent
    // uses a different history format.
    let decode = if claude {
        crate::session::decoder(&reg, &kind)
    } else {
        reg.native_agent()
            .and_then(|a| crate::session::decoder(&reg, a.kind().as_str()))
    };
    let path = a.job.transcript_path.clone();
    let gone = gone(m, key);
    let host_id = a.job.id.clone();
    let sid = a.job.session_id.clone();
    let rush = a.rush;
    let hosts = super::host::hosts_of(m);
    // The tasks whose steps are opened whole in the conversation (their
    // output's fold, "t3:s:toolu_1:live"): their processes and every file
    // they write are read.
    let bg_open: Vec<String> = m
        .session
        .as_ref()
        .filter(|v| v.key == key)
        .map(|v| {
            v.o.open
                .iter()
                .filter(|(_, on)| **on)
                .filter_map(|(r, _)| r.strip_suffix(":live")?.split_once(":s:").map(|x| x.1))
                .flat_map(|call| {
                    v.sess
                        .jobs()
                        .iter()
                        .filter(move |j| j.tool_use_id.as_str() == call)
                        .map(|j| j.id.clone())
                })
                .collect()
        })
        .unwrap_or_default();
    let agent_pid = match conn(m, key).info.agent_pid {
        // Another machine's has no process here: its row's pid is rush's own.
        _ if !a.peer.is_empty() => 0,
        0 => a.pid,
        p => p as i32,
    };
    let (host_start, host_agent) = if rush {
        let i = &conn(m, key).info;
        (i.began.started_at, i.agent_pid as i32)
    } else {
        (0, 0)
    };
    let i = &conn(m, key).info;
    let on = (rush && claude && i.proto >= 3).then(|| {
        Arc::new(RunsNow {
            ids: i.background.iter().cloned().collect(),
            in_turn: matches!(i.state.as_str(), "working" | "blocked"),
            names: i.sub_names.clone(),
        })
    });
    let Model { session, kept, .. } = m;
    let Some(v) = session.as_ref().filter(|v| v.key == key) else {
        return;
    };
    let s = &v.sess;
    let r = &mut kept
        .get::<super::Core>()
        .conns
        .entry(key.to_string())
        .or_default()
        .runs;
    if r.path != path {
        // Another transcript: nothing of the last one's is this one's.
        *r = Runs {
            path: path.clone(),
            ..Runs::default()
        };
    }
    // Its host's word at once, not with the next reading.
    if let Some(f) = r.follow.as_mut() {
        f.set_now(on.clone());
    }
    // What's known without the disk: the runs only tasks say.
    r.rebuild(s, claude);
    let running = r.running(s, now);
    let busy = !running.is_empty()
        || !r.dock_done.is_empty()
        || s.running_jobs().next().is_some()
        || s.live().is_some()
        || r.detail
            .as_ref()
            .is_some_and(|d| d.view.sess.live().is_some());
    // The agents rush hosted for it, whole: their steps and reply go under
    // the step that ran them (SetChildren). Changes is open: every run's
    // conversation too, for its edits (rushmode.go:99-118). A run not read
    // yet is due at once.
    let mut full = Vec::new();
    for sa in &r.subs {
        let spawn = sa.id.strip_prefix(SPAWN_PREFIX);
        if sa.path.is_empty() || spawn.is_none() && !r.full_want && !r.full_again {
            continue;
        }
        // Another agent's own session is read back by its adapter.
        let kind = spawn
            .and_then(|h| r.spawns.get(h))
            .map(|r| r.kind.clone())
            .filter(|k| !reg.reads_as_claude(k))
            .unwrap_or_default();
        full.push((sa.id.clone(), sa.path.clone(), spawn.is_some(), kind));
    }
    // The agents its steps ran that rush didn't host, looked for by the
    // sessions they wrote: on every tick, each every two seconds while one
    // may yet write it, a past conversation's at least once once it's read
    // (refreshSpawns, spawns.go:97). Not while the last look is out
    // (spawnLooking).
    let mut taken = HashSet::new();
    let mut spawn_want = Vec::new();
    if !r.reading {
        let mut has = HashSet::new();
        for x in r
            .spawns
            .values()
            .filter(|x| !x.path.is_empty() || !x.hosted.is_empty())
        {
            if !x.path.is_empty() {
                taken.insert(x.path.clone());
            }
            has.insert(x.step.clone());
        }
        let base = if s.info.cwd.is_empty() {
            &s.cwd
        } else {
            &s.info.cwd
        };
        // The steps that ran an agent, worked out again only when a step
        // changed (Session.Spawns, its Step.Spawn kept).
        let ver = (s.serial(), s.step_ver());
        if r.spawn_steps.0 != ver {
            let mut ids = Vec::new();
            if r.spawn_seen.0 != s.serial() {
                r.spawn_seen = (s.serial(), HashMap::new());
            }
            let seen = &mut r.spawn_seen.1;
            for t in &s.turns {
                for it in &t.items {
                    let rush_convo::Item::Step(id) = it else {
                        continue;
                    };
                    let st = s.step(*id);
                    let sig = st.input_len();
                    let ran = match seen.get(id) {
                        Some(&(was, ran)) if was == sig => ran,
                        _ => {
                            let ran = step_spawn(&reg, st, &kind).is_some();
                            seen.insert(*id, (sig, ran));
                            ran
                        }
                    };
                    if ran {
                        ids.push(*id);
                    }
                }
            }
            r.spawn_steps = (ver, ids);
        }
        for id in &r.spawn_steps.1 {
            let st = s.step(*id);
            if has.contains(&*st.id) {
                continue;
            }
            let look = r.looked.entry(st.id.to_string()).or_default();
            if look.1 || look.0 != 0 && now - look.0 < SPAWN_EVERY {
                continue;
            }
            let Some(sp) = step_spawn(&reg, st, &kind) else {
                continue;
            };
            // One whose command has ended is looked for until a while
            // after, and at least once; one sent to the background runs
            // on, and may write its session well after.
            let mut end = st.end;
            if st.status == Status::Running || end == 0 || s.job_running(&st.id) {
                end = now;
            } else if look.0 != 0 && look.0 > end + SPAWN_GRACE {
                look.1 = true;
                continue;
            }
            look.0 = now;
            spawn_want.push(Want {
                step: st.id.to_string(),
                dir: spawn_dir(base, &sp.dir),
                sp,
                start: st.start,
                end,
            });
        }
    }
    let unread = full.iter().any(|(id, ..)| !r.full.contains_key(id));
    // Rust-only: the run shown whole with no reading yet is due however
    // its ask went (its kick taken by a read that didn't carry it, its
    // answer for a view since put back): else it stayed "reading its
    // conversation…" for good in a session gone quiet.
    let shown_unread = r.detail.as_ref().is_some_and(|d| !d.view.read);
    let due = !r.reading
        && (r.kick
            || r.read_at == 0
            || unread
            || shown_unread
            || !spawn_want.is_empty()
            || busy && now - r.read_at >= READ_EVERY);
    if !due {
        return;
    }
    r.reading = true;
    r.kick = false;
    r.read_at = now;
    // The numbers of the runs working and those just done, or of every
    // run while the subagents view is on screen (followedSubs).
    let mut want: Vec<(String, String)> = Vec::new();
    let mut whole = HashSet::new();
    let mut kinds = HashMap::new();
    let followed: Vec<&Subagent> = if r.follow_all {
        r.subs.iter().collect()
    } else {
        running
            .iter()
            .chain(r.dock_done.iter().map(|d| &d.sa))
            .collect()
    };
    for sa in followed {
        if sa.path.is_empty() || want.iter().any(|(id, _)| *id == sa.id) {
            continue;
        }
        r.asked.insert(sa.id.clone());
        if let Some(h) = sa.id.strip_prefix(SPAWN_PREFIX) {
            // Another agent's session is read by its own adapter: not here.
            let k = r.spawns.get(h).map(|r| r.kind.clone()).unwrap_or_default();
            if !reg.reads_as_claude(&k) {
                continue;
            }
            whole.insert(sa.id.clone());
            kinds.insert(sa.id.clone(), k);
        }
        want.push((sa.id.clone(), sa.path.clone()));
    }
    // Which checkout each agent rush hosted runs in, for those not known
    // yet: its own session's folder. A subagent's transcript only says
    // the folder its parent was in when it started it, so it isn't asked.
    let wt_for: Vec<(String, String)> = r
        .subs
        .iter()
        .filter(|sa| {
            sa.id.starts_with(SPAWN_PREFIX) && !sa.path.is_empty() && !r.wt.contains_key(&sa.id)
        })
        .map(|sa| (sa.id.clone(), sa.path.clone()))
        .collect();
    for (id, _) in &wt_for {
        r.wt.insert(id.clone(), String::new()); // asked once
    }
    let cwd = if s.info.cwd.is_empty() {
        s.cwd.clone()
    } else {
        s.info.cwd.clone()
    };
    // The run shown whole.
    let detail = r.detail.as_ref().map(|d| {
        (
            d.id.clone(),
            d.src.clone(),
            d.view.read,
            d.view.drawn.clone(),
            r.detail_more,
        )
    });
    if detail.is_none() {
        // Nothing waits to be shown: nothing's stopped short for it.
        r.detail_more = false;
        r.hurry.store(false, Ordering::Relaxed);
    } else if shown_unread || r.detail_more {
        // Rust-only: read first, whatever an earlier reading did with
        // its hurry (it lets it go once its own run's read, though
        // another was picked meanwhile and waited behind every run's
        // numbers).
        r.hurry.store(true, Ordering::Relaxed);
    }
    // The background tasks' calls, to know which run started each.
    let calls: Vec<String> = dock_jobs(s)
        .iter()
        .map(|j| j.tool_use_id.clone())
        .filter(|c| !c.is_empty())
        .collect();
    // Each running task's output, and a workflow's files.
    let mut outs: Vec<(String, Option<Tailed>)> = Vec::new();
    let out_want = |p: &str, r: &Runs, outs: &mut Vec<(String, Option<Tailed>)>| {
        if !p.is_empty() && !outs.iter().any(|(q, _)| q == p) {
            outs.push((p.to_string(), r.outs.get(p).cloned()));
        }
    };
    for j in s.jobs().iter().filter(|j| j.running() || j.background) {
        let p = r.job_output(j);
        out_want(&p, r, &mut outs);
        if s.job_kind(j) != "shell" {
            continue;
        }
        // The files its command writes, worked out once its call is read.
        if !r.writes.contains_key(&j.tool_use_id) && !s.job_command(j).is_empty() {
            r.writes.insert(j.tool_use_id.clone(), s.job_writes(j));
        }
        let open = bg_open.contains(&j.id);
        // Its own file has nothing (or it's opened): what it writes.
        if open || r.outs.get(&p).is_none_or(|t| t.lines.is_empty()) {
            for w in r.writes_of(j).to_vec() {
                out_want(&w, r, &mut outs);
            }
        }
        // Opened, the files what it runs follows too.
        if open {
            let cwd = if s.info.cwd.is_empty() {
                &s.cwd
            } else {
                &s.info.cwd
            };
            let follows: Vec<String> = r
                .procs
                .trees
                .get(&j.id)
                .into_iter()
                .flatten()
                .flat_map(|n| rush_ui_list_extras::jobs::tail_follows(&n.cmd, cwd))
                .collect();
            for f in follows {
                out_want(&f, r, &mut outs);
            }
        }
    }
    // The processes under the running shells, while one is opened.
    let shells: Vec<(String, Ms)> = s
        .running_jobs()
        .filter(|j| s.job_kind(j) == "shell")
        .map(|j| (j.id.clone(), j.start))
        .collect();
    let open: Vec<String> = shells
        .iter()
        .filter(|(id, _)| bg_open.contains(id))
        .map(|(id, _)| id.clone())
        .collect();
    // While a Bash call runs, the agent's shells are read too: which
    // command of a chain runs now, and how long each took (watchShells,
    // read on every look at the fleet in Go: snapload.go:60).
    let watch = !open.is_empty() || s.shell_running();
    let procs = (watch && agent_pid != 0).then_some(super::jobprocs::ProcAsk {
        agent: agent_pid,
        shells,
        open,
    });
    if procs.is_none() {
        r.procs = Default::default();
    }
    for j in s.jobs() {
        if s.job_kind(j) == "workflow" && !r.flow_dirs.contains_key(&j.id) {
            let d = s
                .step_by_call(&j.tool_use_id)
                .map(|i| workflow_dir(&s.step(i).output))
                .unwrap_or_default();
            if !d.is_empty() {
                r.flow_dirs.insert(j.id.clone(), d);
            }
        }
    }
    let mut flows = Vec::new();
    let mut flow_want = |d: &str, live: bool, r: &mut Runs| {
        if d.is_empty() {
            return;
        }
        let f = r.flows.entry(d.to_string()).or_default();
        if live {
            f.live = now;
        }
        if !f.w.done && now - f.at >= FLOW_EVERY && (f.at == 0 || now - f.live < 30_000) {
            f.at = now;
            if !flows.iter().any(|x: &String| x == d) {
                flows.push(d.to_string());
            }
        }
    };
    let flow_jobs: Vec<(String, bool)> = s
        .jobs()
        .iter()
        .filter(|j| s.job_kind(j) == "workflow")
        .map(|j| (r.flow_dir(j).to_string(), j.running()))
        .collect();
    for (d, live) in flow_jobs {
        flow_want(&d, live, r);
    }
    let run_dirs: Vec<String> = r
        .subs
        .iter()
        .filter(|sa| !sa.workflow.is_empty())
        .filter_map(|sa| {
            Path::new(&sa.path)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
        })
        .collect();
    for d in run_dirs {
        flow_want(&d, false, r);
    }
    // The session's tasks folder, while a task has no file of its own.
    let mut task_dir = None;
    if rush && !sid.is_empty() && r.task_dir_for != sid {
        r.task_dir.clear();
        r.task_dir_at = 0;
        r.task_dir_for = sid.clone();
    }
    if rush
        && !sid.is_empty()
        && r.task_dir.is_empty()
        && now - r.task_dir_at >= 2000
        && s.jobs().iter().any(|j| j.output_file.is_empty())
    {
        r.task_dir_at = now;
        task_dir = Some((rush_fleet::temp_dir(&host_id), sid));
    }
    // The agents rush hosted for it, every two seconds while it works.
    let mut spawned = None;
    // An agent it hosted still at work may come to ask you something
    // with the session idle: its ask is the session's card (Rust-only).
    // So may one started beside it, its ask a card here too.
    let spawn_live = r
        .spawns
        .values()
        .chain(r.askers.values())
        .any(|x| x.live && !x.hosted.is_empty());
    if rush
        && !host_id.is_empty()
        && (r.hosted_at == 0 || (busy || spawn_live) && now - r.hosted_at >= SPAWN_EVERY)
    {
        r.hosted_at = now;
        spawned = hosts.map(|h| (h, host_id.clone()));
    }
    let ask = Ask {
        now,
        spawned,
        want: spawn_want,
        mine: vec![a.acct.clone()],
        parent: a.job.session_id.clone(),
        taken,
        whole,
        kinds,
        wt_for,
        cwd,
        detail,
        hurry: r.hurry.clone(),
        full,
        path: if claude { path } else { String::new() },
        kind,
        decode,
        gone,
        host_start,
        agent_pid: host_agent,
        on,
        stats: want,
        calls,
        outs,
        flows,
        task_dir,
        procs,
    };
    let reader = r.reader.clone();
    let key = key.to_string();
    m.later(
        move || read_guarded(ask, &reader, &reg),
        move |m, got| took(m, &key, got),
    );
}

/// Closes the last turn of the run shown whole once its step has
/// finished: a run in the background returned its call at once, and is
/// done when its task is (readSub).
fn end_detail_turn(s: &Session, subs: &[Subagent], d: &mut Detail, now: Ms) {
    if d.view.sess.live().is_none() {
        return;
    }
    let call = subs
        .iter()
        .find(|sa| sa.id == d.id)
        .map(|sa| sa.tool_use_id.as_str())
        .unwrap_or("");
    if call.is_empty() || s.subagent_job(&d.id, call).is_some_and(Job::running) {
        return;
    }
    if s.step_by_call(call)
        .is_some_and(|i| s.step(i).status != Status::Running)
    {
        let end = rush_core::event::TurnEnd {
            reason: "done".into(),
            ..Default::default()
        };
        d.view
            .sess
            .apply(&rush_core::event::Event::TurnEnd(end), now);
    }
}

/// Takes in what a read brought (onPane, onSubStats).
fn took(m: &mut Model, key: &str, got: Got) -> Out {
    let claude = agent(m, key).is_some_and(|a| m.reg.reads_as_claude(a.kind.as_str()));
    let reg = m.reg.clone();
    let Model { session, kept, .. } = m;
    let r = &mut kept
        .get::<super::Core>()
        .conns
        .entry(key.to_string())
        .or_default()
        .runs;
    r.reading = false;
    if got.path != r.path && !got.path.is_empty() {
        return Out::Idle; // read for a transcript it no longer is
    }
    if let Some(p) = got.procs {
        // Which command of each running chain runs now (onShells).
        if let Some(v) = session.as_mut().filter(|v| v.key == key) {
            v.sess.watch_shells(&p.shells, got.now);
        }
        // A subagent shown whole runs in the same process: its own calls
        // are shown theirs the same way.
        if let Some(d) = r.detail.as_mut() {
            d.view.sess.watch_shells(&p.shells, got.now);
        }
        r.procs = p;
    }
    let s = session.as_ref().filter(|v| v.key == key).map(|v| &v.sess);
    if let Some(subs) = got.subs {
        r.listed = subs;
    }
    let mut ran = None;
    // Each found is listed with this session from now on (followSpawn).
    let mut links = Vec::new();
    if let (Some(found), Some(s)) = (got.spawned, s) {
        links.extend(r.take_spawned(s, found, got.now));
        ran = Some(ran_of(r, s, &reg));
    }
    let found_new = !got.found.is_empty();
    if let Some(s) = s.filter(|_| found_new) {
        links.extend(r.take_found(s, got.found, &reg));
        ran = Some(ran_of(r, s, &reg));
    }
    if let Some(s) = s {
        r.rebuild(s, claude);
    }
    if got.follow.is_some() {
        r.follow = got.follow;
    }
    // Runs found working that were never asked about: their numbers now,
    // once each (readUnread).
    let fresh = s.is_some_and(|s| {
        r.running(s, got.now)
            .iter()
            .any(|sa| !sa.path.is_empty() && !r.asked.contains(&sa.id))
    });
    let fresh = fresh
        || r.follow_all
            && r.subs
                .iter()
                .any(|sa| !sa.path.is_empty() && !r.asked.contains(&sa.id));
    r.stats.extend(got.stats);
    r.outs.extend(got.outs);
    for (id, wt) in got.wt {
        r.wt.insert(id, wt);
    }
    r.full.extend(got.full);
    let mut more = false;
    let mut got_more = false;
    let mut answered = false;
    if let (Some((id, d)), Some(det)) = (got.detail, r.detail.as_mut())
        && det.id == id
        // Rust-only: what a run's read since gained, more of it, or that
        // it's as it was, asked for a view put back unread meanwhile
        // (closed and opened again): never taken as its first reading
        // (Fresh is only its last lines, Whole leaves it unread, an
        // unchanged History left it empty); it's read whole next (due).
        && (det.view.read
            || !matches!(
                d,
                DetailGot::Fresh(_) | DetailGot::Whole(..) | DetailGot::History(None)
            ))
    {
        answered = !det.view.read;
        // Whatever it asked for is answered: asked again, should its pane
        // still show the top of what it has.
        got_more = true;
        match d {
            DetailGot::Fresh(f) => {
                more = f.more;
                det.view.take(rush_convo::reading::Slice {
                    got: rush_convo::reading::Got::Lines(f),
                    more,
                });
            }
            // Swapped in whole, laid out already: nothing's applied or
            // drawn here but what changed since.
            DetailGot::Seeded(s, w) => {
                det.view.seed(*s);
                if let Some(w) = w {
                    let old = std::mem::replace(&mut det.view.r, w.r);
                    rush_sys::mem::let_go(old);
                }
            }
            DetailGot::End(s, w) => {
                // Its end in view; more of it as its pane scrolls up.
                det.view.take_end(*s, w.map(|w| (w.r, w.exchanges)));
            }
            DetailGot::Whole(s, w) => {
                // More of what came before, read above what shows: the
                // pane stays where it was (Detail::keep_below).
                let below = det.view.rows_below_top();
                det.view.take_whole_drawn(*s, w.map(|w| (w.r, w.exchanges)));
                det.keep_below = Some(below);
            }
            DetailGot::History(None) => det.view.read = true,
            DetailGot::History(Some(s)) => {
                // As take_events' reset: what its host saved stays.
                let mut s = *s;
                s.info = std::mem::take(&mut det.view.sess.info);
                det.view.read = true;
                rush_sys::mem::let_go(std::mem::replace(&mut det.view.sess, s));
            }
            DetailGot::Failed(e) => {
                det.view.read = true;
                det.view.err = e;
            }
        }
        // A hosted background launch returns long before its agent.
        if let Some(s) = s
            && !det
                .id
                .strip_prefix(SPAWN_PREFIX)
                .and_then(|id| r.spawns.get(id))
                .is_some_and(|run| !run.hosted.is_empty() && run.live)
        {
            end_detail_turn(s, &r.subs, det, got.now);
        }
    }
    if got_more {
        // Asked again should it still show the top of what it has.
        r.detail_more = false;
    }
    // Kicked while it read (its picked run's transcript grew), stopped
    // short for the run shown whole, or that run still unread (this read
    // was for another, or not for it at all): read again.
    let unread = r.detail.as_ref().is_some_and(|d| !d.view.read);
    let fresh = fresh || more || found_new || r.kick || got.cut_short || unread; // a run found is read at once
    // The conversation draws the steps that ran them as the agents, with
    // their steps and replies under them.
    if let Some(ran) = ran
        && let Some(v) = session.as_mut().filter(|v| v.key == key)
        && v.o.ran != ran
    {
        v.o.ran = ran;
    }
    if let Some(v) = session.as_mut().filter(|v| v.key == key) {
        let kids = kids_of(r, &v.sess, &reg);
        if !same_kids(&v.o.kids, &kids) {
            v.o.kids = kids;
        }
    }
    for (d, w) in got.flows {
        r.flows.entry(d).or_default().w = w;
    }
    if let Some((sid, dir)) = got.task_dir
        && sid == r.task_dir_for
    {
        r.task_dir = dir;
    }
    if fresh {
        r.kick = true;
        if open_key(m).as_deref() == Some(key) {
            refresh(m, key);
        }
    }
    for child in &links {
        m.kept::<crate::worker::FleetIn>().link_spawn(child, key);
    }
    set_helpers(m, key);
    // What waits for a run goes once it has taken a step.
    if open_key(m).as_deref() == Some(key) {
        super::relay::flush(m, key);
    }
    if answered {
        m.answered(); // "reading its conversation…" goes now
    }
    Out::Draw
}

/// Hands session key the conversations of its subagents read whole, and
/// of the agents its shell ran, so its Changes has their edits; a run
/// whose calls came in the session's own conversation is left out
/// (ownfiles.go:65-90 setHelpers).
pub fn set_helpers(m: &mut Model, key: &str) {
    let Model { session, kept, .. } = m;
    let Some(v) = session.as_mut().filter(|v| v.key == key) else {
        return;
    };
    let Some(c) = kept.get::<super::Core>().conns.get(key) else {
        return;
    };
    let r = &c.runs;
    let s = &v.sess;
    let mut hs = Vec::new();
    let mut spawns = Vec::new();
    for sa in &r.subs {
        let Some(full) = r.full.get(&sa.id) else {
            continue;
        };
        if sa.id.starts_with(SPAWN_PREFIX) {
            spawns.push((sa, full));
            continue;
        }
        if s.step_by_call(&sa.tool_use_id)
            .is_some_and(|i| !s.step(i).children.is_empty())
        {
            continue; // its calls came in the session's own conversation
        }
        let name = if sa.description.is_empty() {
            &sa.typ
        } else {
            &sa.description
        };
        hs.push(rush_convo::Helper {
            name: helper_name(name),
            sess: full.clone(),
        });
    }
    spawns.sort_by(|a, b| a.0.id.cmp(&b.0.id));
    for (sa, full) in spawns {
        let h = sa.id.trim_start_matches(SPAWN_PREFIX);
        let name = r
            .spawns
            .get(h)
            .map(|r| if r.name.is_empty() { &r.kind } else { &r.name })
            .unwrap_or(&sa.typ);
        hs.push(rush_convo::Helper {
            name: helper_name(name),
            sess: full.clone(),
        });
    }
    let same = hs.len() == v.sess.helpers.len()
        && hs
            .iter()
            .zip(&v.sess.helpers)
            .all(|(a, b)| a.name == b.name && Arc::ptr_eq(&a.sess, &b.sess));
    if !same {
        v.sess.helpers = hs;
    }
}

/// A run's name as a Changes row says it, short (helperName).
pub fn helper_name(s: &str) -> String {
    rush_draw::truncate(&crate::style::one_line(s), 24, "…").into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINES: [&str; 3] = [
        r#"{"type":"user","isSidechain":true,"timestamp":"2026-09-23T20:00:00Z","message":{"role":"user","content":"merge main"}}"#,
        r#"{"type":"assistant","isSidechain":true,"timestamp":"2026-09-23T20:00:01Z","message":{"id":"m1","role":"assistant","content":[{"type":"tool_use","id":"t9","name":"Bash","input":{"command":"ls -la"}}]}}"#,
        r#"{"type":"user","isSidechain":true,"timestamp":"2026-09-23T20:00:02Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t9","content":"total 0"}]}}"#,
    ];

    fn aged(p: &Path, ago: std::time::Duration) {
        std::fs::File::options()
            .write(true)
            .open(p)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - ago)
            .unwrap();
    }

    /// A quiet run's conversation is let go once its numbers are read; they
    /// are what it read whole, its calls still say which tasks it made, and
    /// it's read again whole once it grows.
    #[test]
    fn a_quiet_run_keeps_its_numbers_only() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("agent-a1.jsonl");
        std::fs::write(&p, LINES.join("\n") + "\n").unwrap();
        aged(&p, std::time::Duration::from_secs(3600));
        let path = p.to_string_lossy();
        let decode = rush_convo::decode(rush_claude::messages);
        let reg = rush_core::adapter::Registry::new();
        let ag = super::super::overview::Agentry {
            reg: &reg,
            kind: "claude",
        };
        let now = rush_core::time::now();
        let mut s = Session::new();
        Tail::subagent(&*p, decode.clone()).read(&mut s).unwrap();
        let whole = RunStat::of(&s, &[]).priced(&s, &ag);

        let how = |again, calls| Follow {
            decode: &decode,
            again,
            now,
            calls,
            stop: None,
        };
        let (f, st) = follow_run(None, &path, false, &how(false, &[]), &ag);
        assert_eq!(st.as_ref(), Some(&whole));
        assert!(
            matches!(f, Some(Followed::Let { .. })),
            "a quiet run kept read"
        );
        let (f, st) = follow_run(f, &path, false, &how(false, &[]), &ag);
        assert_eq!(st, None, "unchanged, its numbers again");
        let calls = ["t1".to_string(), "t9".to_string()];
        let (f, st) = follow_run(f, &path, false, &how(true, &calls), &ag);
        assert_eq!(st.map(|st| st.made), Some(vec!["t9".to_string()]));
        assert!(matches!(f, Some(Followed::Let { .. })));

        // It writes again: read whole, and kept read on while it works.
        let more = r#"{"type":"assistant","isSidechain":true,"timestamp":"2026-09-23T20:00:03Z","message":{"id":"m2","role":"assistant","content":[{"type":"text","text":"done"}]}}"#;
        std::fs::write(&p, LINES.join("\n") + "\n" + more + "\n").unwrap();
        let (f, st) = follow_run(f, &path, false, &how(false, &[]), &ag);
        assert_eq!(st.map(|st| st.last_words), Some("done".to_string()));
        assert!(
            matches!(f, Some(Followed::Read(..))),
            "a run written lately let go"
        );
    }
}
