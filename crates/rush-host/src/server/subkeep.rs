//! Keeping a working subagent's prompt cache from lapsing while it waits
//! on a long call (Rust-only; Go has none). The host follows each
//! subagent from its agent's own events (its messages carry the call that
//! started it as their parent): when it last made a request, how long its
//! cache lives, how big its context is, and the calls it waits on. Just
//! before its cache would lapse, rush_core::subkeep decides, and a long
//! call is moved to the background through the agent's SubagentKeeper,
//! off the host's lock. Each step-in, and each time rush lets a cache go
//! where it could have stepped in, is a session event; the subagent's row
//! says so through the info's `subKept`.
//!
//! Where no call can be moved, its agent refreshes the cache instead, where
//! it can (SubagentKeeper::refresh), as often as the wait needs and the rule
//! allows. The subagent's own next request starts all of this over. A
//! refresh that missed the cache ends them for that wait, and a second one
//! in a row for its subagent, until it has compacted; misses of two
//! subagents in a row end them for the session's agent. One that failed is
//! tried again while there is time.
//!
//! A subagent that ended with a job of its own running (a command or a
//! subagent in the background, a Monitor) is woken as that ends, so it's
//! followed as one that waits on a call; not for a Monitor with no end. Any
//! other that ended is followed no further. Its session's agent rests as
//! any does: while a subagent or a job runs, it isn't idle.
//!
//! It also notes how long each shell command took (took.json), for the
//! PreToolUse hook to run a known-long one in the background from the
//! start (rush-gate's gate_hook, rush_core::subkeep::ahead).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use rush_core::adapter::{Conn, Refreshed};
use rush_core::event::{self, PartKind};
use rush_core::subcache::SHORT;
use rush_core::subkeep::{self, Doing, Step, Sub};
use rush_core::time::Ms;
use rush_core::tool;
use serde_json::json;

use super::{Host, State};
use crate::events::clip;
use crate::timer::TimerId;

/// What the subagent's row says once rush has moved its call.
pub const MOVED_NOTE: &str = "moved to background to keep its cache";

/// The tool of Claude Code's Code Mode that runs a script: each of its
/// shell commands is a task of the subagent's own, under an id no message
/// has named yet (its message comes once it has ended).
const SCRIPT: &str = "REPL";

/// Code Mode's tool that waits on a script. It returns by itself after 4
/// and a half minutes, just before a cache its subagent read as it began
/// lapses; POLL_RETURNS is that, with the time its answer takes. One that
/// hasn't by POLL_LEAD before the lapse is waited on as any call.
const POLL: &str = "Poll";
const POLL_RETURNS: Ms = 280_000;
const POLL_LEAD: Ms = 20_000;

/// How many refreshes in a row may miss their caches before none is asked
/// again: one subagent's, for it, and as many subagents', for this agent
/// process, as what changes a fork's request from its subagent's changes
/// every one's. And how many may fail for one request of a subagent's
/// before its cache is let go.
const MISSES: u32 = 2;
const FAILS: u32 = 2;

/// The time a refresh needs to begin: with less left of the cache's life it
/// might write the context again.
const IN_TIME: Ms = 3_000;

/// The tool that wakes its caller at each line a command prints, and how
/// long one that doesn't say runs.
const MONITOR: &str = "Monitor";
const MONITOR_RUNS: Ms = 300_000;

/// The model of a message Claude Code wrote itself, without a request: a
/// script's calls, told once each has ended.
const SYNTHETIC: &str = "<synthetic>";

/// Why a cache lapsed though a call was moved to keep it.
const STILL_WAITS: &str = "its call was moved, but it still waits on another";

/// A subagent followed: the call that started it is its key.
#[derive(Clone, Debug, Default)]
struct Followed {
    /// The request it's on (its message's id), and when that was (its
    /// first message came), how long its cache lives (0 until a request
    /// wrote it), and the tokens it sent.
    request: String,
    last: Ms,
    /// When a call its request made returned, 0 with none yet: the next in
    /// a chain of Code Mode's, which run one after another, began then.
    turned: Ms,
    ttl: Ms,
    context: i64,
    /// Step-ins in a row: one for each of the requests before this one, back
    /// to one that needed none.
    steps: u32,
    /// Whether a call was moved since its last request: more moves before
    /// the next one are the same step-in.
    moved: bool,
    /// Why nothing can be done for its cache, by the last look; said if
    /// the cache does lapse with the subagent still waiting.
    why: Option<&'static str>,
    /// The lapse has been said, once a request.
    let_said: bool,
    /// The model its last request was to.
    model: String,
    /// When the last refresh since its last request began, how many there
    /// were, how many failed, and whether one is under way.
    refreshed: Ms,
    refreshes: u32,
    fails: u32,
    refreshing: bool,
    /// What those cost since that request, and the last of them.
    spent: i64,
    last_cost: i64,
    /// Its task, once it ended with jobs of its own running.
    ended: Option<String>,
}

/// A job a subagent runs beside its turn, by its task.
#[derive(Clone, Debug, Default)]
struct Job {
    /// The subagent's task.
    of: String,
    call: String,
    /// What it runs, for a shell command.
    command: String,
    at: Ms,
    /// How long a Monitor watches; None for one with no end.
    watch: Option<Option<Ms>>,
}

/// A call a subagent waits on.
#[derive(Clone, Debug, Default)]
struct Open {
    sub: String,
    command: String,
    /// A shell command that runs while the subagent waits.
    shell: bool,
    watch: Option<Option<Ms>>,
    /// A script, whose shell commands are tasks of their own. Its call
    /// returns once it's sent off, and the subagent waits on: for the
    /// calls after it, or, with none, for the script.
    script: bool,
    sent: bool,
    /// Code Mode's Poll.
    poll: bool,
    at: Ms,
    /// Its place among the calls: the order they were made in.
    n: u64,
}

/// A shell command its agent runs in the foreground, and can move.
#[derive(Clone, Debug)]
struct Task {
    sub: String,
    command: String,
    at: Ms,
}

/// What a look decided for one subagent.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Decided {
    pub sub: String,
    pub step: Step,
    /// Its calls to move, for a Move.
    pub calls: Vec<String>,
    pub seen: Sub,
    /// Its task and model, for a Refresh.
    pub task: String,
    pub model: String,
}

/// Every subagent of the session's being followed. Pure: the host hands
/// in its events and the time.
#[derive(Debug, Default)]
pub(crate) struct SubWatch {
    /// Whether the session keeps its subagents' caches: Settings ›
    /// Usage › Prompt cache, read as its agent starts, and its agent can.
    pub on: bool,
    /// The smallest context worth it and the most step-ins, as set.
    pub settings: rush_core::cachekeep::Settings,
    /// Where its commands' times are noted: the session's folder as its
    /// agent started.
    pub project: String,
    subs: HashMap<String, Followed>,
    /// The running subagents' tasks, to their keys. A subagent woken by a
    /// message runs as a task under that message's call, but its messages
    /// keep the call that started it, and name its task: they say whose
    /// it is where it began before its agent's process did.
    ids: HashMap<String, String>,
    calls: HashMap<String, Open>,
    /// What the subagents run beside their turns, by its task.
    jobs: HashMap<String, Job>,
    /// How long a command took the last time it ran in this project, where
    /// that's noted.
    pub took: Option<fn(&str, &str) -> Option<Ms>>,
    /// How many calls it has seen.
    n: u64,
    /// What its agent can move now, by the call.
    tasks: HashMap<String, Task>,
    /// The calls being moved, whose results may come before the move's
    /// answer does.
    moving: HashSet<String>,
    /// The calls moved, for their time once they end.
    moved: HashMap<String, Open>,
    pub timer: Option<TimerId>,
    pub busy: bool,
    /// Whether the session's agent can refresh a subagent's cache now.
    refresh: bool,
    /// Why no refresh is made for now: the session's account is at a limit.
    pub halt: Option<&'static str>,
    /// The subagents whose last refresh missed the cache, and how many
    /// subagents' did in a row.
    missed: HashMap<String, Missed>,
    misses: u32,
    /// The contexts a refresh was compacted at instead of reading them, one
    /// for each size of window: one as full is compacted too.
    full: Vec<i64>,
    /// Whether why it can't was said, and whether it is asked for no more.
    told: bool,
    off: bool,
}

/// A subagent's refreshes that missed its cache, the last ones.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Missed {
    /// How many in a row.
    n: u32,
    /// Its context at the last, and when it had made its last request.
    context: i64,
    request: Ms,
}

impl Missed {
    /// Whether a subagent of this context is past it: it has compacted
    /// since, so its requests begin otherwise now.
    fn over(&self, context: i64) -> bool {
        context < self.context / 2
    }
}

/// A shell command that ended, and how long it took.
pub(crate) type Took = (String, Ms);

/// What a task's end meant.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct TaskEnd {
    /// A moved call's time.
    pub took: Option<Took>,
    /// The subagent that ended.
    pub sub: Option<String>,
}

impl SubWatch {
    /// Takes one of its agent's messages at now: says the shell commands
    /// it shows ending.
    pub fn message(&mut self, m: &event::Message, now: Ms) -> Vec<Took> {
        let mut ended = Vec::new();
        if m.parent.is_empty() {
            // The main conversation: an Agent call that returned ends its
            // subagent.
            for p in &m.parts {
                if p.kind == PartKind::ToolResult
                    && let Some(o) = &p.output
                    // One whose task still runs was only started, or was
                    // moved to the background.
                    && !self.ids.values().any(|k| *k == o.call_id)
                {
                    self.finished(&o.call_id);
                }
            }
            return ended;
        }
        if m.role == "assistant" {
            for c in m.parts.iter().filter_map(|p| p.call.as_deref()) {
                if !c.by.is_empty() && self.ids.get(&c.by) != Some(&m.parent) {
                    self.ids.insert(c.by.clone(), m.parent.clone());
                }
                // A script's calls are told once they have ended, or gone
                // to the background.
                if let Some(j) = self.jobs.values_mut().find(|j| j.call == c.id) {
                    j.is(&c.input.command, watch(c));
                }
            }
            if m.model == SYNTHETIC {
                return ended; // no request: its cache is as it was
            }
            self.request(&m.parent, &m.id, now);
            let f = self.subs.entry(m.parent.clone()).or_default();
            if !m.model.is_empty() {
                f.model = m.model.clone();
            }
            if let Some(t) = &m.tokens {
                // As the main conversation's: any 5-minute write makes it
                // 5 minutes, the newest part lapsing first.
                if t.cache_write_5m > 0 {
                    f.ttl = SHORT;
                } else if t.cache_write_1h > 0 {
                    f.ttl = rush_core::subcache::LONG;
                }
                f.context = t.input + t.cache_read + t.cache_write_5m + t.cache_write_1h;
            }
            for p in &m.parts {
                if p.kind == PartKind::ToolCall
                    && let Some(c) = &p.call
                {
                    let shell = c.kind == tool::Kind::Shell && !c.input.background;
                    self.n += 1;
                    self.calls.insert(
                        c.id.clone(),
                        Open {
                            sub: m.parent.clone(),
                            command: c.input.command.clone(),
                            shell,
                            watch: watch(c),
                            script: c.name == SCRIPT,
                            sent: false,
                            poll: c.name == POLL,
                            at: now,
                            n: self.n,
                        },
                    );
                }
            }
            return ended;
        }
        for p in &m.parts {
            if p.kind != PartKind::ToolResult {
                continue;
            }
            let Some(o) = &p.output else { continue };
            if let Some(c) = self.calls.get_mut(&o.call_id) {
                if let Some(f) = self.subs.get_mut(&m.parent) {
                    f.turned = now;
                }
                if c.script {
                    c.sent = true;
                    continue;
                }
            }
            let Some(c) = self.returned(&o.call_id) else {
                continue;
            };
            if c.poll {
                // It brought what the scripts said: their wait is over.
                self.calls.retain(|_, c| c.sub != m.parent || !c.sent);
            }
            if c.shell {
                ended.push((c.command, now - c.at));
            }
        }
        ended
    }

    /// Takes a message of sub's as its request id's. Its agent sends each
    /// block of a request as a message of its own; the first of a new one
    /// starts its cache's life over, and says every call before it has
    /// returned: a request is made only then.
    fn request(&mut self, sub: &str, id: &str, now: Ms) {
        let f = self.subs.entry(sub.to_string()).or_default();
        if f.last > 0 && !id.is_empty() && f.request == id {
            return;
        }
        if !f.moved {
            f.steps = 0; // the last came back without one: a new wait
        }
        f.request = id.to_string();
        f.last = now;
        f.turned = 0;
        f.moved = false;
        f.why = None;
        f.let_said = false;
        f.refreshed = 0;
        f.refreshes = 0;
        f.fails = 0;
        f.spent = 0;
        f.last_cost = 0;
        f.ended = None;
        let old: Vec<String> = self
            .calls
            .iter()
            .filter(|(_, c)| c.sub == sub)
            .map(|(id, _)| id.clone())
            .collect();
        for id in old {
            self.returned(&id);
        }
    }

    /// A call the subagent no longer waits on: the call, unless it was
    /// moved, whose time comes at its end.
    fn returned(&mut self, id: &str) -> Option<Open> {
        self.tasks.remove(id);
        let c = self.calls.remove(id)?;
        if self.moving.contains(id) {
            self.moved.insert(id.to_string(), c);
            return None;
        }
        Some(c)
    }

    /// A task its agent started: a shell command a subagent waits on, its
    /// own call or its script's, can be moved.
    pub fn task_started(&mut self, e: &event::TaskStarted, now: Ms) {
        if e.kind == event::TaskKind::Subagent {
            // One a subagent starts names that subagent, until its own
            // messages tie it to its call.
            let its_parents = self.ids.get(&e.parent) == Some(&e.subagent);
            let key = if e.subagent.is_empty() || its_parents {
                &e.call_id
            } else {
                &e.subagent
            };
            self.ids.insert(e.id.clone(), key.clone());
            return;
        }
        if let Some(j) = self.jobs.get_mut(&e.id) {
            j.call = e.call_id.clone();
            if let Some(c) = self.calls.get(&e.call_id) {
                j.is(&c.command, c.watch);
            }
        }
        if e.background || e.kind != event::TaskKind::Shell {
            return;
        }
        let (sub, command) = match self.calls.get(&e.call_id) {
            Some(c) if c.shell => (c.sub.clone(), c.command.clone()),
            Some(_) => return,
            None => (e.subagent.clone(), e.label.clone()),
        };
        let Some(f) = self.subs.get_mut(&sub) else {
            return;
        };
        f.why = None; // there's something to do now
        self.tasks.insert(
            e.call_id.clone(),
            Task {
                sub,
                command,
                at: now,
            },
        );
    }

    /// Takes the list of what runs in the background now: the subagents'
    /// jobs are those that name one's task. One that ended is followed until
    /// the last of its own does.
    pub fn background(&mut self, tasks: &[event::BackgroundTask], now: Ms) {
        self.jobs.retain(|id, _| tasks.iter().any(|t| t.id == *id));
        for t in tasks.iter().filter(|t| !t.parent.is_empty()) {
            self.jobs.entry(t.id.clone()).or_insert_with(|| Job {
                of: t.parent.clone(),
                command: match t.kind {
                    event::TaskKind::Shell => t.label.clone(),
                    _ => String::new(),
                },
                at: now,
                ..Job::default()
            });
        }
        let over: Vec<String> = self
            .subs
            .iter()
            .filter(|(_, f)| f.ended.as_ref().is_some_and(|t| !self.woken(t)))
            .map(|(k, _)| k.clone())
            .collect();
        for k in over {
            self.finished(&k);
        }
    }

    /// Whether a job of the subagent with this task wakes it as it ends.
    fn woken(&self, task: &str) -> bool {
        self.jobs
            .values()
            .any(|j| j.of == task && j.watch != Some(None))
    }

    /// When what sub waits on ends, as far as that's known: the last of
    /// its calls to return, or the first of its jobs to end. 0 when it
    /// isn't.
    fn until(&self, sub: &str, f: &Followed) -> Ms {
        let ends = |at: Ms, command: &str, watch: Option<Option<Ms>>| {
            let runs = watch.flatten().unwrap_or_else(|| {
                let took = self.took.and_then(|t| t(&self.project, command));
                subkeep::sleeps(command).max(took.unwrap_or(0))
            });
            (runs > 0).then_some(at + runs)
        };
        let Some(task) = &f.ended else {
            let open = self.calls.values().filter(|c| c.sub == sub && c.shell);
            return open
                .filter_map(|c| ends(c.at, &c.command, None))
                .max()
                .unwrap_or(0);
        };
        self.jobs
            .values()
            .filter(|j| j.of == *task && j.watch != Some(None))
            .map(|j| ends(j.at, &j.command, j.watch).unwrap_or(0))
            .min()
            .unwrap_or(0)
    }

    /// A task its agent says ended: a moved call's time, or a subagent's
    /// end.
    pub fn task_done(&mut self, e: &event::TaskDone, now: Ms) -> TaskEnd {
        self.tasks.remove(&e.call_id);
        let sub = self.ids.remove(&e.id).unwrap_or(e.call_id.clone());
        let waits = self.woken(&e.id);
        let ended = match self.subs.get_mut(&sub) {
            Some(f) if waits => {
                f.ended = Some(e.id.clone());
                f.why = None;
                self.calls.retain(|_, c| c.sub != sub);
                self.tasks.retain(|_, t| t.sub != sub);
                true
            }
            _ => self.finished(&sub),
        };
        TaskEnd {
            sub: ended.then_some(sub),
            took: self
                .moved
                .remove(&e.call_id)
                .map(|c| (c.command, now - c.at)),
        }
    }

    /// The subagent call started has ended, with all it waited on: whether
    /// it was one.
    fn finished(&mut self, call: &str) -> bool {
        if self.subs.remove(call).is_none() {
            return false;
        }
        self.calls.retain(|_, c| c.sub != call);
        self.tasks.retain(|_, t| t.sub != call);
        true
    }

    /// Takes whether the agent can refresh a subagent's cache now. Why it
    /// can't, the first time that costs a subagent its cache.
    pub fn can(&mut self, r: Result<(), String>) -> Option<String> {
        if r.is_ok() && !self.refresh {
            for f in self.subs.values_mut() {
                f.why = None; // there's something to do now
            }
        }
        self.refresh = r.is_ok();
        let why = r.err()?;
        let wanted = self.on
            && !self.told
            && self
                .subs
                .values()
                .any(|f| f.ttl == SHORT && f.context >= self.settings.min_context);
        self.told |= wanted;
        wanted.then_some(why)
    }

    /// How long before sub's cache lapses to look at it.
    fn lead(&self, sub: &str, f: &Followed) -> Ms {
        if self.polls(sub, f) {
            POLL_LEAD
        } else {
            subkeep::lead(f.refreshed)
        }
    }

    /// Whether all sub waits on is a Poll that returns by itself before its
    /// cache lapses. One behind other calls, or begun late in the cache's
    /// life, as in a chain of scripts and Polls, doesn't.
    fn polls(&self, sub: &str, f: &Followed) -> bool {
        let mut open = self.calls.values().filter(|c| c.sub == sub && !c.sent);
        matches!(
            (open.next(), open.next()),
            (Some(c), None) if c.poll && c.at.max(f.turned) + POLL_RETURNS <= f.lapses()
        )
    }

    /// The agent ended: nothing of its is running.
    pub fn clear(&mut self) {
        self.subs.clear();
        self.ids.clear();
        self.calls.clear();
        self.jobs.clear();
        self.tasks.clear();
        self.moving.clear();
        self.moved.clear();
        self.refresh = false;
        self.missed.clear();
        self.misses = 0;
        self.full.clear();
        self.told = false;
        self.off = false;
    }

    /// What a subagent is doing, by its open calls, and those to move for
    /// it to have its turn back. A shell command its agent hasn't made a
    /// task of is over in a moment or waits its turn behind one that runs
    /// (it's a task, and moved, soon after that one is); any other call
    /// made before the first that can move runs beside it, and holds the
    /// turn whatever moves.
    fn doing(&self, sub: &str) -> (Doing, Vec<String>) {
        let mut open: Vec<(&String, &Open)> =
            self.calls.iter().filter(|(_, c)| c.sub == sub).collect();
        open.sort_by_key(|(_, c)| (c.sent, c.n));
        if let Some((call, Open { sent: true, .. })) = open.first() {
            let call = call.to_string();
            let doing = Doing::Calling {
                call,
                movable: false,
            };
            return (doing, Vec::new());
        }
        open.retain(|(_, c)| !c.sent);
        let Some((first, _)) = open.first() else {
            let ended = self.subs.get(sub).is_some_and(|f| f.ended.is_some());
            let doing = if ended { Doing::Job } else { Doing::Working };
            return (doing, Vec::new());
        };
        let mut moves: Vec<String> = Vec::new();
        let mut held = false;
        let mut script = false;
        for (id, c) in &open {
            if self.tasks.contains_key(*id) {
                moves.push((*id).clone());
                continue;
            }
            if c.script && !script {
                // Scripts run one at a time: the first is the one it
                // waits on. What an earlier one left running isn't its.
                script = true;
                let mut its: Vec<(&String, &Task)> = self
                    .tasks
                    .iter()
                    .filter(|(id, t)| t.sub == sub && t.at >= c.at && !self.calls.contains_key(*id))
                    .collect();
                if !its.is_empty() {
                    its.sort_by(|a, b| a.1.at.cmp(&b.1.at).then(a.0.cmp(b.0)));
                    moves.extend(its.into_iter().map(|(id, _)| id.clone()));
                    continue;
                }
            }
            held |= !c.shell && moves.is_empty();
        }
        if held && !moves.is_empty() {
            return (Doing::Blocked, Vec::new());
        }
        (
            Doing::Calling {
                call: moves.first().unwrap_or(first).clone(),
                movable: !moves.is_empty(),
            },
            moves,
        )
    }

    /// The command a call or a task runs.
    fn command(&self, id: &str) -> String {
        self.tasks
            .get(id)
            .map(|t| t.command.clone())
            .unwrap_or_default()
    }

    /// When the next look is due: shortly before the soonest cache of a
    /// subagent waiting on a call or a job lapses; once that look found
    /// nothing to do, as it lapses. None when nothing waits.
    pub fn due(&self, now: Ms) -> Option<Ms> {
        if !self.on {
            return None;
        }
        self.subs
            .iter()
            .filter(|(k, f)| {
                f.ttl > 0
                    && f.last > 0
                    && !f.let_said
                    && !f.refreshing
                    && (f.ended.is_some() || self.calls.values().any(|c| &c.sub == *k))
            })
            .map(|(k, f)| {
                if f.why.is_some() {
                    f.lapses()
                } else {
                    (f.lapses() - self.lead(k, f)).max(now)
                }
            })
            .min()
    }

    /// Looks at every subagent that waits at now: what to do for each
    /// whose cache is about to lapse. A cache let go is said once it
    /// has lapsed with the subagent still waiting, once a request: a call
    /// that returns in time (Code Mode's Poll does by itself, its own
    /// timeout just short of the cache's life) loses nothing.
    pub fn look(&mut self, now: Ms) -> Vec<Decided> {
        if !self.on {
            return Vec::new();
        }
        let mut keys: Vec<String> = self.subs.keys().cloned().collect();
        keys.sort();
        let mut out = Vec::new();
        for k in keys {
            let f = &self.subs[&k];
            if f.let_said || f.last == 0 || f.ttl == 0 || f.refreshing {
                continue;
            }
            let (doing, calls) = self.doing(&k);
            if doing == Doing::Working || f.lapses() - now > self.lead(&k, f) {
                continue;
            }
            let running = self.ids.iter().find(|(_, s)| **s == k);
            let task = f.ended.clone().or(running.map(|(id, _)| id.clone()));
            let task = task.unwrap_or_default();
            let no_refresh = self.no_refresh(&k, f, &task, now);
            let seen = Sub {
                last_request: f.last,
                ttl: f.ttl,
                context: f.context,
                doing,
                // Another move for the same request is no new step-in.
                steps: f.steps - u32::from(f.moved),
                can_refresh: no_refresh.is_empty(),
                no_refresh,
                refreshed: f.refreshed,
                refreshes: f.refreshes,
                spent: f.spent,
                last_cost: f.last_cost,
                until: self.until(&k, f),
            };
            let mut step = subkeep::decide(&self.settings, &seen, now);
            if let (Step::Refresh, Some(why)) = (&step, self.halt) {
                step = Step::Let(why);
            }
            let f = self.subs.get_mut(&k).expect("its key");
            match step {
                Step::Wait => continue,
                Step::Refresh => f.refreshing = true,
                Step::Let(why) if now < f.lapses() => {
                    f.why = Some(why);
                    continue;
                }
                Step::Let(why) => {
                    f.let_said = true;
                    step = Step::Let(if f.moved {
                        STILL_WAITS
                    } else {
                        f.why.unwrap_or(why)
                    });
                }
                Step::Move(_) => {}
            }
            let model = f.model.clone();
            out.push(Decided {
                sub: k,
                step,
                calls,
                seen,
                task,
                model,
            });
        }
        out
    }

    /// Why sub, running as task, can't be refreshed now; empty when it can.
    fn no_refresh(&self, sub: &str, f: &Followed, task: &str, now: Ms) -> &'static str {
        if self.off {
            "its agent's refreshes missed their caches"
        } else if !self.refresh {
            "its agent can't refresh a cache now: rush's module isn't ready"
        } else if task.is_empty() {
            "its task isn't known"
        } else if self
            .missed
            .get(sub)
            .is_some_and(|m| !m.over(f.context) && (m.n >= MISSES || m.request == f.last))
        {
            "a refresh before missed its cache"
        } else if self.full.iter().any(|&n| full(n, f.context)) {
            "its context is so full a refresh would be compacted"
        } else if f.fails >= FAILS {
            "its refreshes failed"
        } else if f.lapses() - now <= IN_TIME {
            "it's too late to refresh it"
        } else {
            ""
        }
    }

    /// What came of the refresh d asked for: whether it kept the cache. One
    /// that wrote the context again costs as much as the lapse, so this wait
    /// gets no other, and a second in a row ends them for the subagent. One
    /// that wrote far less than the context was compacted first: that tells
    /// how big a context may be, and nothing of any other refresh.
    pub fn refreshed(&mut self, d: &Decided, r: &Result<Refreshed, String>) -> bool {
        let missed = r
            .as_ref()
            .is_ok_and(|t| subkeep::missed(d.seen.context, t.read, t.wrote));
        let kept = r.is_ok() && !missed;
        if kept {
            self.misses = 0;
            self.missed.remove(&d.sub);
        }
        if missed && r.as_ref().is_ok_and(|t| compacted(d, t)) {
            self.full.retain(|&n| !full(d.seen.context, n));
            self.full.push(d.seen.context);
        } else if missed {
            let before = self.missed.get(&d.sub);
            let n = before
                .filter(|m| !m.over(d.seen.context))
                .map_or(0, |m| m.n);
            self.misses += u32::from(n == 0);
            let m = Missed {
                n: n + 1,
                context: d.seen.context,
                request: d.seen.last_request,
            };
            self.missed.insert(d.sub.clone(), m);
        }
        if let Some(f) = self.subs.get_mut(&d.sub) {
            f.refreshing = false;
            if f.last != d.seen.last_request {
                // It has made a request of its own since: a new wait.
            } else if let (true, Ok(t)) = (kept, r) {
                f.refreshed = t.at;
                f.refreshes += 1;
                f.fails = 0;
                f.last_cost = subkeep::cost(t.read, t.wrote, t.output);
                f.spent += f.last_cost;
            } else {
                f.fails += 1;
            }
        }
        kept
    }

    /// Whether its refreshes missed the cache too often now for another to
    /// be asked for: said once.
    pub fn gave_up(&mut self) -> bool {
        let now = !self.off && self.misses >= MISSES;
        self.off |= now;
        now
    }

    /// The calls d asks for are being moved.
    fn moving(&mut self, d: &Decided) {
        self.moving.extend(d.calls.iter().cloned());
    }

    /// The step-in d went, these of its calls moved: whether it's the
    /// first for its request. One that didn't move isn't asked for again.
    pub fn stepped(&mut self, d: &Decided, moved: &[String]) -> bool {
        for id in &d.calls {
            self.moving.remove(id);
            self.tasks.remove(id);
            if moved.contains(id) {
                if let Some(c) = self.calls.remove(id) {
                    self.moved.insert(id.clone(), c);
                }
            } else {
                self.moved.remove(id);
            }
        }
        let Some(f) = self.subs.get_mut(&d.sub).filter(|_| !moved.is_empty()) else {
            return false;
        };
        let first = f.last != d.seen.last_request || !f.moved;
        if first {
            f.steps += 1;
        }
        // It may have made its next request already.
        f.moved = f.last == d.seen.last_request;
        first
    }
}

impl Job {
    /// What it runs, told by its call.
    fn is(&mut self, command: &str, watch: Option<Option<Ms>>) {
        self.command = command.to_string();
        self.watch = watch;
    }
}

/// How long a Monitor call watches, None for one with no end; None for any
/// other call.
fn watch(c: &tool::Call) -> Option<Option<Ms>> {
    #[derive(serde::Deserialize, Default)]
    #[serde(default)]
    struct In {
        persistent: bool,
        timeout_ms: Option<f64>,
    }
    if c.name != MONITOR {
        return None;
    }
    let i: In = c
        .raw
        .as_ref()
        .and_then(|r| serde_json::from_str(r.0.get()).ok())
        .unwrap_or_default();
    Some((!i.persistent).then(|| i.timeout_ms.map_or(MONITOR_RUNS, |t| t as Ms)))
}

/// Whether a context is as full as one compacted at size. Subagents'
/// models have windows of different sizes, so a context well past size
/// lives in a bigger one and has room.
fn full(size: i64, context: i64) -> bool {
    (size..size + size / 20).contains(&context)
}

/// Whether the refresh d asked for was compacted rather than read its
/// cache: it wrote less than half the context.
fn compacted(d: &Decided, r: &Refreshed) -> bool {
    r.wrote < d.seen.context / 2
}

impl Followed {
    /// When its cache lapses, left alone.
    fn lapses(&self) -> Ms {
        self.last.max(self.refreshed) + self.ttl
    }
}

impl Host {
    /// Follows a message for the subagents' caches, and notes how long its
    /// shell commands took.
    pub(super) fn sub_message(&self, st: &mut State, m: &event::Message) {
        let now = rush_core::time::now();
        let ended = st.sk.message(m, now);
        if m.parent.is_empty() {
            for p in &m.parts {
                if p.kind == PartKind::ToolResult
                    && let Some(o) = &p.output
                {
                    st.info.sub_kept.remove(&o.call_id);
                }
            }
        }
        self.note_took(st, ended);
        self.arm_sub_keep(st);
    }

    pub(super) fn sub_task(&self, st: &mut State, ev: &event::Event) {
        let now = rush_core::time::now();
        match ev {
            event::Event::TaskStarted(e) => st.sk.task_started(e, now),
            event::Event::Background(b) => st.sk.background(&b.tasks, now),
            event::Event::TaskDone(e) => {
                self.sub_can(st);
                let end = st.sk.task_done(e, now);
                st.info
                    .sub_kept
                    .remove(end.sub.as_ref().unwrap_or(&e.call_id));
                self.note_took(st, end.took.into_iter().collect());
            }
            _ => return,
        }
        self.arm_sub_keep(st);
    }

    fn note_took(&self, st: &State, ended: Vec<Took>) {
        if ended.is_empty() || st.sk.project.is_empty() {
            return;
        }
        let project = st.sk.project.clone();
        let now = rush_core::time::now();
        self.go("took", move |_| {
            let p = rush_state::took::path();
            for (cmd, took) in ended {
                rush_state::took::record(&p, &project, &cmd, took, now);
            }
        });
    }

    /// Notes whether the agent can refresh a subagent's cache now, and says
    /// once why it can't.
    fn sub_can(&self, st: &mut State) {
        if !st.sk.on {
            return;
        }
        let can = st
            .conn
            .as_ref()
            .and_then(|c| c.subagent_keeper().map(|k| k.refresher()));
        if let Some(why) = st
            .sk
            .can(can.unwrap_or(Err("its agent isn't running".into())))
        {
            self.event(st, "subagent-cache-refresh-off", json!({"why": why}));
        }
    }

    /// The agent's process is gone, or is let go: nothing of its subagents
    /// is followed.
    pub(super) fn sub_gone(&self, st: &mut State) {
        st.sk.clear();
        if let Some(t) = st.sk.timer.take() {
            self.timers.cancel(t);
        }
    }

    /// Arms the look at the subagents' caches for when the soonest is due.
    pub(super) fn arm_sub_keep(&self, st: &mut State) {
        self.sub_can(st);
        if st.sk.busy || st.quit {
            return;
        }
        if let Some(t) = st.sk.timer.take() {
            self.timers.cancel(t);
        }
        let now = rush_core::time::now();
        let Some(at) = st.sk.due(now) else {
            return;
        };
        let wait = Duration::from_millis((at - now).max(1_000) as u64);
        let h = self.clone();
        st.sk.timer = Some(self.timers.after(wait, move || {
            let h2 = h.clone();
            h.go("sub-keep", move |_| h2.sub_keep());
        }));
    }

    /// Looks at the subagents' caches, and steps in where the rule says.
    fn sub_keep(&self) {
        let mut st = self.lock();
        st.sk.timer = None;
        let now = rush_core::time::now();
        st.sk.halt = if st.info.limit.is_some() || st.limited.is_some() {
            Some("its account is at a usage limit")
        } else {
            None
        };
        let decided = st.sk.look(now);
        let conn = st.conn.clone();
        let key = st.conn_key;
        let kind = st.cfg.kind.clone();
        let model = st.info.model.clone();
        let mut moves = Vec::new();
        for d in decided {
            match &d.step {
                Step::Let(why) => {
                    let f = json!({
                        "agent": d.sub,
                        "why": why,
                        "context": d.seen.context,
                        "ttl": d.seen.ttl / 1000,
                        "steps": d.seen.steps,
                        "refreshes": d.seen.refreshes,
                    });
                    self.event(&st, "subagent-cache-let", f);
                }
                Step::Refresh => {
                    if let Some(c) = conn.clone() {
                        let h = self.clone();
                        self.go("sub-refresh", move |_| h.sub_refresh(&*c, key, &d));
                    }
                }
                Step::Move(_) => moves.push(d),
                Step::Wait => {}
            }
        }
        let Some(c) = conn.filter(|_| !moves.is_empty()) else {
            self.arm_sub_keep(&mut st);
            return;
        };
        st.sk.busy = true;
        let cmds: HashMap<String, String> = moves
            .iter()
            .flat_map(|d| d.calls.iter())
            .map(|id| (id.clone(), st.sk.command(id)))
            .collect();
        for d in &moves {
            st.sk.moving(d);
        }
        drop(st);
        let mut done = Vec::new();
        for d in moves {
            let mut moved = Vec::new();
            let mut err = String::new();
            for id in &d.calls {
                match c.subagent_keeper().map(|k| k.move_call(id)) {
                    Some(Ok(true)) => moved.push(id.clone()),
                    Some(Ok(false)) => {}
                    Some(Err(e)) => err = e.to_string(),
                    None => err = "its agent can't move a call".into(),
                }
            }
            done.push((d, moved, err));
        }
        let mut st = self.lock();
        st.sk.busy = false;
        for (d, moved, err) in done {
            let (step_tokens, lapse_tokens) = subkeep::worth(d.seen.ttl, d.seen.context);
            // Both in the context's input tokens' worth.
            let price = |input: f64| {
                self.reg
                    .price(
                        &kind,
                        &model,
                        &rush_core::agent::TokenUsage {
                            input: input as i64,
                            ..Default::default()
                        },
                    )
                    .unwrap_or(0.0)
            };
            let mut f = json!({
                "agent": d.sub,
                "how": "moved",
                "calls": d.calls,
                "command": clip(d.calls.first().and_then(|id| cmds.get(id)).map_or("", String::as_str)),
                "context": d.seen.context,
                "ttl": d.seen.ttl / 1000,
                "sinceRequest": (now - d.seen.last_request) / 1000,
                "steps": d.seen.steps + 1,
                "costUsd": price(step_tokens),
                "savesUsd": price(lapse_tokens),
            });
            let first = st.sk.stepped(&d, &moved);
            if moved.is_empty() {
                f["err"] = if err.is_empty() {
                    "its call had ended or wasn't found".into()
                } else {
                    err.into()
                };
                self.event(&st, "subagent-cache-keep-failed", f);
                continue;
            }
            if !first {
                // The same request's: its cost and saving are counted.
                f["costUsd"] = json!(0.0);
                f["savesUsd"] = json!(0.0);
            }
            st.info.sub_kept.insert(d.sub.clone(), MOVED_NOTE.into());
            self.event(&st, "subagent-cache-kept", f);
        }
        self.publish(&mut st);
        self.arm_sub_keep(&mut st);
    }

    /// Has the agent refresh the cache d is about, waits for it, and says
    /// what it read, wrote and cost. No turn, message or notice comes of
    /// it, and the session can move to a new build meanwhile.
    fn sub_refresh(&self, c: &dyn Conn, key: u64, d: &Decided) {
        let r = match c.subagent_keeper() {
            Some(k) => k
                .refresh(
                    &d.task,
                    d.seen.last_request.max(d.seen.refreshed) + d.seen.ttl - IN_TIME,
                )
                .map_err(|e| e.to_string()),
            None => Err("its agent can't refresh a cache".into()),
        };
        let mut st = self.lock();
        if st.conn_key != key || st.conn.is_none() {
            return; // its agent has gone, and its subagents with it
        }
        let now = rush_core::time::now();
        let kind = st.cfg.kind.clone();
        let price =
            |u: rush_core::agent::TokenUsage| self.reg.price(&kind, &d.model, &u).unwrap_or(0.0);
        let mut f = json!({
            "agent": d.sub,
            "how": "fork",
            "context": d.seen.context,
            "ttl": d.seen.ttl / 1000,
            "sinceRequest": (now - d.seen.last_request) / 1000,
            "refreshes": d.seen.refreshes + 1,
        });
        if let Ok(t) = &r {
            f["read"] = t.read.into();
            f["written"] = t.wrote.into();
            f["costUsd"] = json!(price(rush_core::agent::TokenUsage {
                output: t.output,
                cache_read: t.read,
                cache_write_5m: t.wrote,
                ..Default::default()
            }));
        }
        let kept = st.sk.refreshed(d, &r);
        if kept {
            let (_, lapse) = subkeep::worth(d.seen.ttl, d.seen.context);
            f["savesUsd"] = json!(price(rush_core::agent::TokenUsage {
                input: lapse as i64,
                ..Default::default()
            }));
            self.event(&st, "subagent-cache-kept", f);
        } else {
            f["err"] = match r {
                Ok(t) if compacted(d, &t) => "it was compacted, its context full".into(),
                Ok(_) => "it missed the cache".into(),
                Err(e) => e.into(),
            };
            self.event(&st, "subagent-cache-keep-failed", f);
        }
        if st.sk.gave_up() {
            let f = json!({"why": "its refreshes missed the cache"});
            self.event(&st, "subagent-cache-refresh-off", f);
        }
        self.arm_sub_keep(&mut st);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rush_core::agent::TokenUsage;
    use rush_core::event::{Message, Part, TaskDone, TaskKind, TaskStarted};

    const MIN: Ms = 60_000;
    const NOT_READY: &str = "its agent can't refresh a cache now: rush's module isn't ready";

    fn said(parent: &str, tokens: Option<TokenUsage>, calls: &[(&str, &str)]) -> Message {
        Message {
            role: "assistant".into(),
            parent: parent.into(),
            tokens,
            parts: calls
                .iter()
                .map(|(id, cmd)| Part {
                    kind: PartKind::ToolCall,
                    call: Some(Box::new(tool::Call {
                        id: (*id).into(),
                        name: "Bash".into(),
                        kind: tool::Kind::Shell,
                        input: tool::Input {
                            command: (*cmd).into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    })),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    fn result(parent: &str, role: &str, call: &str) -> Message {
        Message {
            role: role.into(),
            parent: parent.into(),
            parts: vec![Part {
                kind: PartKind::ToolResult,
                output: Some(Box::new(tool::Output {
                    call_id: call.into(),
                    ..Default::default()
                })),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn wrote(n: i64) -> Option<TokenUsage> {
        Some(TokenUsage {
            cache_read: n,
            cache_write_5m: 500,
            ..Default::default()
        })
    }

    /// One request's message, as Claude Code sends it: under its id.
    fn asked(id: &str, calls: &[(&str, &str, &str)]) -> Message {
        let mut m = said("agent-1", wrote(100_000), &[]);
        m.id = id.into();
        m.parts = calls
            .iter()
            .map(|(id, name, cmd)| Part {
                kind: PartKind::ToolCall,
                call: Some(Box::new(tool::Call {
                    id: (*id).into(),
                    name: (*name).into(),
                    kind: if *name == "Bash" {
                        tool::Kind::Shell
                    } else {
                        tool::Kind::Other
                    },
                    input: tool::Input {
                        command: (*cmd).into(),
                        ..Default::default()
                    },
                    ..Default::default()
                })),
                ..Default::default()
            })
            .collect();
        m
    }

    /// A script's shell command, a task of its subagent's.
    fn script_task(call: &str) -> TaskStarted {
        TaskStarted {
            label: "cargo test".into(),
            subagent: "agent-1".into(),
            ..task(call, false)
        }
    }

    /// Goes through the looks as the host's timer would, up to at: what
    /// they said.
    fn looks(w: &mut SubWatch, from: Ms, at: Ms) -> Vec<(Ms, Step)> {
        let mut out = Vec::new();
        let mut now = from;
        while let Some(due) = w.due(now).filter(|&d| d <= at) {
            now = due.max(now + 1);
            for d in w.look(now) {
                if matches!(d.step, Step::Move(_)) {
                    let calls = d.calls.clone();
                    w.moving(&d);
                    w.stepped(&d, &calls);
                }
                if d.step == Step::Refresh {
                    assert!(w.refreshed(&d, &Ok(read(now, d.seen.context))));
                }
                out.push((now - from, d.step));
            }
        }
        out
    }

    fn task(call: &str, background: bool) -> TaskStarted {
        TaskStarted {
            id: format!("b-{call}"),
            call_id: call.into(),
            kind: TaskKind::Shell,
            background,
            ..Default::default()
        }
    }

    fn watch() -> SubWatch {
        SubWatch {
            on: true,
            ..Default::default()
        }
    }

    /// A subagent's long test run: due a minute before its cache lapses,
    /// moved then, noted, and its time taken when it ends.
    #[test]
    fn a_long_call_is_moved_before_the_cache_lapses() {
        let mut w = watch();
        let t0 = 1_000 * MIN;
        w.message(
            &said("agent-1", wrote(100_000), &[("tu-1", "cargo test")]),
            t0,
        );
        assert_eq!(w.due(t0), Some(t0 + 4 * MIN));
        // Not a task its agent can move: nothing to do, so the next look
        // is as the cache lapses, and that's said once.
        assert!(w.look(t0 + 4 * MIN + 10_000).is_empty(), "not lapsed yet");
        assert_eq!(w.due(t0 + 4 * MIN + 10_000), Some(t0 + 5 * MIN));
        let d = w.look(t0 + 5 * MIN);
        assert_eq!(
            d.iter().map(|d| d.step.clone()).collect::<Vec<_>>(),
            [Step::Let(NOT_READY)]
        );
        assert!(w.look(t0 + 5 * MIN).is_empty(), "said once a request");
        assert_eq!(w.due(t0 + 5 * MIN), None);
        // It returns, a fresh request, and the next call is a foreground
        // task now.
        let t1 = t0 + 6 * MIN;
        assert_eq!(
            w.message(&result("agent-1", "user", "tu-1"), t1 - 1_000),
            [("cargo test".to_string(), 6 * MIN - 1_000)]
        );
        w.message(
            &said("agent-1", wrote(100_000), &[("tu-2", "cargo bench")]),
            t1,
        );
        w.task_started(&task("tu-2", false), t1 + 3_000);
        assert!(w.look(t1 + MIN).is_empty(), "not about to lapse");
        let d = w.look(t1 + 4 * MIN + 10_000);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].step, Step::Move("tu-2".into()));
        assert_eq!(d[0].calls, ["tu-2"]);
        // Its result says it moved, here before the move's own answer: no
        // time yet; its end gives it.
        w.moving(&d[0]);
        assert!(
            w.message(&result("agent-1", "user", "tu-2"), t1 + 4 * MIN + 10_100)
                .is_empty()
        );
        assert!(w.stepped(&d[0], &d[0].calls));
        assert_eq!(w.subs["agent-1"].steps, 1);
        let took = w.task_done(
            &TaskDone {
                call_id: "tu-2".into(),
                ..Default::default()
            },
            t1 + 12 * MIN,
        );
        assert_eq!(took.took, Some(("cargo bench".to_string(), 12 * MIN)));
    }

    /// A subagent's request comes a block at a time, each a message under
    /// the request's id: its calls add up. The next request says they have
    /// all returned, whether or not a result was seen (one dropped with a
    /// reply its agent asked for again has none).
    #[test]
    fn a_new_request_closes_the_calls_before_it() {
        let mut w = watch();
        let t0 = 1_000 * MIN;
        w.message(&asked("m1", &[("tu-1", "Bash", "ls")]), t0);
        w.task_started(&task("tu-1", false), t0 + 2_000);
        w.message(&asked("m1", &[("tu-2", "Read", "")]), t0 + 2_500);
        assert_eq!(w.calls.len(), 2, "one request's");
        assert_eq!(w.subs["agent-1"].last, t0, "its cache's life began once");
        w.message(&asked("m2", &[("tu-3", "Bash", "cargo test")]), t0 + MIN);
        assert_eq!(w.calls.keys().collect::<Vec<_>>(), ["tu-3"]);
        assert!(w.tasks.is_empty());
        w.task_started(&task("tu-3", false), t0 + MIN + 2_000);
        assert_eq!(
            looks(&mut w, t0 + MIN, t0 + 9 * MIN),
            [(4 * MIN, Step::Move("tu-3".into()))]
        );
        assert_eq!(w.subs["agent-1"].steps, 1);
        // One that answers with words waits on nothing. The step-ins in a
        // row are counted, so it still has one behind it.
        w.message(&asked("m3", &[]), t0 + 10 * MIN);
        assert_eq!(w.due(t0 + 10 * MIN), None);
        assert!(w.look(t0 + 15 * MIN).is_empty());
        assert_eq!(w.subs["agent-1"].steps, 1);
        w.message(&asked("m4", &[]), t0 + 16 * MIN);
        assert_eq!(w.subs["agent-1"].steps, 0, "m3 needed none");
    }

    /// Code Mode: the subagent waits on its script, whose shell command is
    /// known by its task alone, which names the subagent. The command's
    /// own message comes once it has ended, and is no request.
    #[test]
    fn a_scripts_command_is_moved() {
        let mut w = watch();
        let t0 = 1_000 * MIN;
        w.message(&asked("m1", &[("tu-1", "REPL", "")]), t0);
        w.task_started(&script_task("repl_1"), t0 + 3_000);
        w.task_started(
            &TaskStarted {
                subagent: "agent-2".into(),
                ..task("repl_other", false)
            },
            t0 + 3_000,
        );
        let mut late = asked("late", &[("repl_0", "Bash", "ls")]);
        late.model = SYNTHETIC.into();
        late.tokens = Some(TokenUsage::default());
        w.message(&late, t0 + MIN);
        w.message(&result("agent-1", "user", "repl_0"), t0 + MIN);
        let f = &w.subs["agent-1"];
        assert_eq!((f.last, f.context), (t0, 100_500), "no request");
        assert_eq!(w.due(t0 + MIN), Some(t0 + 4 * MIN));
        let d = w.look(t0 + 4 * MIN);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].step, Step::Move("repl_1".into()));
        assert_eq!(d[0].calls, ["repl_1"]);
        assert_eq!(w.command("repl_1"), "cargo test");
        w.moving(&d[0]);
        assert!(w.stepped(&d[0], &d[0].calls));
        // The script goes on, and waits on another before it returns: the
        // same step-in.
        w.task_started(&script_task("repl_2"), t0 + 4 * MIN + 5_000);
        let d = w.look(w.due(t0 + 4 * MIN + 5_000).unwrap());
        assert_eq!(d[0].calls, ["repl_2"]);
        w.moving(&d[0]);
        assert!(!w.stepped(&d[0], &d[0].calls));
        assert_eq!(w.subs["agent-1"].steps, 1);
        // What a script before this one left running isn't what it waits
        // on.
        let t1 = t0 + 10 * MIN;
        w.message(&asked("m2", &[("tu-2", "REPL", "")]), t1);
        w.task_started(&script_task("repl_3"), t1 + 3_000);
        w.message(&asked("m3", &[("tu-3", "REPL", "")]), t1 + MIN);
        assert_eq!(
            looks(&mut w, t1 + MIN, t1 + 7 * MIN),
            [(5 * MIN, Step::Let(NOT_READY))]
        );
    }

    /// Code Mode's Poll returns by itself just before the cache lapses:
    /// nothing is lost, so nothing is said. One that doesn't is a lapse.
    #[test]
    fn a_call_back_in_time_is_no_lapse() {
        for (name, back, want) in [
            ("back after 4m30s", Some(4 * MIN + 30_000), 0),
            ("not back", None, 1),
        ] {
            let mut w = watch();
            let t0 = 1_000 * MIN;
            w.message(&asked("m1", &[("tu-1", "Poll", "")]), t0);
            let mut said = looks(&mut w, t0, t0 + 4 * MIN + 20_000);
            if let Some(back) = back {
                w.message(&result("agent-1", "user", "tu-1"), t0 + back);
            }
            said.extend(looks(&mut w, t0 + 4 * MIN + 40_000, t0 + 9 * MIN));
            assert_eq!(said.len(), want, "{name}: {said:?}");
        }
    }

    /// Two commands at once, the second waiting its turn: the first is
    /// moved, and the second as soon as it runs. One step-in.
    #[test]
    fn a_queued_call_doesnt_hold_the_one_that_runs() {
        let mut w = watch();
        let t0 = 1_000 * MIN;
        w.message(
            &asked("m1", &[("tu-1", "Bash", "a"), ("tu-2", "Bash", "b")]),
            t0,
        );
        w.task_started(&task("tu-1", false), t0 + 3_000);
        let now = t0 + 4 * MIN;
        let d = w.look(now);
        assert_eq!(d[0].calls, ["tu-1"]);
        w.moving(&d[0]);
        assert!(w.stepped(&d[0], &d[0].calls));
        assert!(w.look(now + 1_000).is_empty(), "nothing to move yet");
        assert_eq!(w.due(now + 1_000), Some(t0 + 5 * MIN));
        w.task_started(&task("tu-2", false), now + 3_000);
        assert_eq!(w.due(now + 3_000), Some(now + 3_000));
        let d = w.look(now + 3_000);
        assert_eq!(d[0].calls, ["tu-2"]);
        w.moving(&d[0]);
        assert!(!w.stepped(&d[0], &d[0].calls));
        assert_eq!(w.subs["agent-1"].steps, 1);
        assert_eq!(w.due(now + 4_000), None, "it waits on nothing");
    }

    #[test]
    fn why_a_cache_lapses() {
        // Its calls, which of them run as tasks, and what's said.
        type Case<'a> = (
            &'a str,
            &'a [(&'a str, &'a str, &'a str)],
            &'a str,
            Vec<Step>,
        );
        let cases: [Case; 3] = [
            (
                "a fetch before the command",
                &[("tu-1", "WebFetch", ""), ("tu-2", "Bash", "make")],
                "tu-2",
                vec![Step::Let(NOT_READY)],
            ),
            (
                "one after it, which may only be queued",
                &[("tu-1", "Bash", "make"), ("tu-2", "WebFetch", "")],
                "tu-1",
                vec![Step::Move("tu-1".into()), Step::Let(STILL_WAITS)],
            ),
            (
                "nothing that can move",
                &[("tu-1", "WebFetch", "")],
                "",
                vec![Step::Let(NOT_READY)],
            ),
        ];
        for (name, calls, runs, want) in cases {
            let mut w = watch();
            let t0 = 1_000 * MIN;
            w.message(&asked("m1", calls), t0);
            if !runs.is_empty() {
                w.task_started(&task(runs, false), t0 + 3_000);
            }
            let said: Vec<Step> = looks(&mut w, t0, t0 + 20 * MIN)
                .into_iter()
                .map(|(_, s)| s)
                .collect();
            assert_eq!(said, want, "{name}");
        }
    }

    /// A move that finds no such call isn't tried again and again.
    #[test]
    fn a_failed_move_is_tried_once() {
        let mut w = watch();
        let t0 = 1_000 * MIN;
        w.message(&asked("m1", &[("tu-1", "Bash", "make")]), t0);
        w.task_started(&task("tu-1", false), t0 + 3_000);
        let d = w.look(t0 + 4 * MIN);
        w.moving(&d[0]);
        assert!(!w.stepped(&d[0], &[]));
        assert_eq!(w.subs["agent-1"].steps, 0);
        assert_eq!(
            looks(&mut w, t0 + 4 * MIN, t0 + 9 * MIN),
            [(MIN, Step::Let(NOT_READY))]
        );
    }

    /// A subagent woken by a message: its task is under that message's
    /// call, its messages still under the one that began it.
    #[test]
    fn a_woken_subagent_ends_by_its_own_id() {
        let mut w = watch();
        let t0 = 1_000 * MIN;
        w.task_started(
            &TaskStarted {
                id: "a1".into(),
                call_id: "send-message-1".into(),
                kind: TaskKind::Subagent,
                background: true,
                subagent: "agent-1".into(),
                ..Default::default()
            },
            t0,
        );
        w.message(&asked("m1", &[("tu-1", "Bash", "make")]), t0);
        w.task_started(&task("tu-1", false), t0 + 3_000);
        let end = w.task_done(
            &TaskDone {
                id: "a1".into(),
                call_id: "send-message-1".into(),
                ..Default::default()
            },
            t0 + MIN,
        );
        assert_eq!(end.sub.as_deref(), Some("agent-1"));
        assert_eq!(w.due(t0 + MIN), None);
        assert!(w.calls.is_empty() && w.tasks.is_empty() && w.ids.is_empty());
    }

    #[test]
    fn what_ends_a_subagent_and_what_isnt_watched() {
        let cases: &[(&str, bool, i64)] = &[
            ("its Agent call returns", true, 100_000),
            ("off", false, 100_000),
        ];
        for &(name, on, ctx) in cases {
            let mut w = watch();
            w.on = on;
            let t0 = 1_000 * MIN;
            w.message(&said("agent-1", wrote(ctx), &[("tu-1", "make")]), t0);
            w.task_started(&task("tu-1", false), t0 + 3_000);
            if on {
                assert!(w.due(t0).is_some(), "{name}");
                w.message(&result("", "user", "agent-1"), t0 + MIN);
            }
            assert_eq!(w.due(t0), None, "{name}");
            assert!(w.look(t0 + 4 * MIN + 10_000).is_empty(), "{name}");
        }
        // A quick shell call is timed as it ends; a background one never
        // is a task to move.
        let mut w = watch();
        w.message(&said("a", wrote(100_000), &[("tu-1", "ls")]), 0);
        w.task_started(&task("tu-1", true), 0);
        assert!(w.tasks.is_empty());
        assert_eq!(
            w.message(&result("a", "user", "tu-1"), 2_000),
            [("ls".to_string(), 2_000)]
        );
    }

    /// What a refresh begun at says that read n of the cache.
    fn read(at: Ms, n: i64) -> Refreshed {
        Refreshed {
            at,
            read: n,
            wrote: 500,
            output: 4,
        }
    }

    /// A watch whose agent can refresh, with agent-1 as task a1, which waits
    /// since t0 on a call that can't be moved.
    fn waiting(t0: Ms, tokens: i64) -> SubWatch {
        let mut w = watch();
        assert_eq!(w.can(Ok(())), None);
        starts(&mut w, "agent-1", "a1", tokens, t0);
        w
    }

    /// The subagent call started begins, as this task, and waits on a call.
    fn starts(w: &mut SubWatch, call: &str, id: &str, tokens: i64, t0: Ms) {
        w.task_started(&subagent(call, id), t0 - 2_000);
        let mut m = asked(&format!("m-{id}"), &[(&format!("tu-{id}"), "Fetch", "")]);
        m.parent = call.into();
        m.tokens = wrote(tokens);
        w.message(&m, t0);
    }

    fn subagent(call: &str, id: &str) -> TaskStarted {
        TaskStarted {
            id: id.into(),
            call_id: call.into(),
            kind: TaskKind::Subagent,
            ..Default::default()
        }
    }

    fn done(call: &str, id: &str) -> TaskDone {
        TaskDone {
            id: id.into(),
            call_id: call.into(),
            status: "completed".into(),
            ..Default::default()
        }
    }

    /// The times and steps looks gave, those of refreshes alone.
    fn refreshes(got: &[(Ms, Step)]) -> Vec<Ms> {
        got.iter()
            .filter(|(_, s)| *s == Step::Refresh)
            .map(|(at, _)| *at)
            .collect()
    }

    /// Every kind of wait on an open call that can't be moved is refreshed
    /// alike: what the call is, and whose the subagent is, doesn't matter.
    #[test]
    fn whatever_it_waits_on_is_refreshed() {
        let t0 = 1_000 * MIN;
        // The calls of its one request, those with a shell task, and the
        // refreshes in the first 10 minutes.
        type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [Ms]);
        let twice: &[Ms] = &[4 * MIN, 8 * MIN + 30_000];
        let cases: [Case; 7] = [
            ("an MCP tool", &[("tu-1", "mcp__web__render")], twice),
            ("an agent of its own", &[("tu-1", "Agent")], twice),
            ("a question to you", &[("tu-1", "AskUserQuestion")], twice),
            // A shell command that waits for your permission has no task
            // yet, so nothing can move it.
            ("a permission", &[("tu-1", "Bash")], twice),
            (
                "several at once",
                &[("tu-1", "Agent"), ("tu-2", "Agent"), ("tu-3", "WebFetch")],
                twice,
            ),
            ("a script alone", &[("tu-1", "REPL")], twice),
            ("none", &[], &[]),
        ];
        for (name, calls, want) in cases {
            let mut w = watch();
            w.can(Ok(()));
            w.task_started(&subagent("agent-1", "a1"), t0 - 2_000);
            let made: Vec<_> = calls.iter().map(|(id, tool)| (*id, *tool, "")).collect();
            w.message(&asked("m1", &made), t0);
            let got = looks(&mut w, t0, t0 + 10 * MIN);
            assert_eq!(refreshes(&got), want, "{name}");
        }
        // One of several that returns leaves the others waited on.
        let mut w = watch();
        w.can(Ok(()));
        w.task_started(&subagent("agent-1", "a1"), t0 - 2_000);
        let two = [("tu-1", "Agent", ""), ("tu-2", "Agent", "")];
        w.message(&asked("m1", &two), t0);
        w.message(&result("agent-1", "user", "tu-1"), t0 + MIN);
        assert_eq!(refreshes(&looks(&mut w, t0, t0 + 5 * MIN)), [4 * MIN]);
        // All back: its next request is its own.
        w.message(&result("agent-1", "user", "tu-2"), t0 + 6 * MIN);
        assert_eq!(w.due(t0 + 6 * MIN), None);
    }

    /// A subagent another started, and the one that waits on it: each keeps
    /// its own cache.
    #[test]
    fn nested_subagents_are_each_refreshed() {
        let t0 = 1_000 * MIN;
        let mut w = watch();
        w.can(Ok(()));
        w.task_started(&subagent("agent-1", "a1"), t0 - 2_000);
        w.message(&asked("m1", &[("agent-2", "Agent", "")]), t0);
        let mut inner = subagent("agent-2", "a2");
        inner.parent = "a1".into();
        inner.subagent = "agent-1".into();
        w.task_started(&inner, t0 + 1_000);
        let mut m = asked("m2", &[("tu-2", "Fetch", "")]);
        m.parent = "agent-2".into();
        w.message(&m, t0 + 5_000);
        let mut asks = Vec::new();
        for at in [t0 + 4 * MIN, t0 + 4 * MIN + 5_000] {
            for d in w.look(at) {
                assert_eq!(d.step, Step::Refresh);
                asks.push((d.sub.clone(), d.task.clone()));
            }
        }
        let want = [("agent-1", "a1"), ("agent-2", "a2")];
        assert_eq!(asks, want.map(|(s, t)| (s.to_string(), t.to_string())));
        // The inner one ends: the outer waits no more, and is still there.
        w.task_done(&done("agent-2", "a2"), t0 + 5 * MIN);
        w.message(&result("agent-1", "user", "agent-2"), t0 + 5 * MIN);
        assert_eq!(w.subs.keys().collect::<Vec<_>>(), ["agent-1"]);
    }

    /// An Agent call that returns while its subagent works on (started in
    /// the background, or moved there) ends nothing: what the subagent waits
    /// on is still known.
    #[test]
    fn a_subagent_moved_to_the_background_waits_on() {
        let t0 = 1_000 * MIN;
        let mut w = waiting(t0, 100_000);
        w.message(&result("", "user", "agent-1"), t0 + MIN);
        assert_eq!(refreshes(&looks(&mut w, t0, t0 + 5 * MIN)), [4 * MIN]);
        w.task_done(&done("agent-1", "a1"), t0 + 6 * MIN);
        assert!(w.subs.is_empty() && w.ids.is_empty());
    }

    /// A subagent that ended is followed no more, however warm its cache;
    /// sent a message, it is again, by its own task.
    #[test]
    fn an_ended_subagent_is_left_alone() {
        let t0 = 1_000 * MIN;
        let mut w = waiting(t0, 100_000);
        w.message(&result("agent-1", "user", "tu-a1"), t0 + MIN);
        let end = w.task_done(&done("agent-1", "a1"), t0 + 2 * MIN);
        assert_eq!(end.sub.as_deref(), Some("agent-1"));
        assert!(w.subs.is_empty() && w.due(t0 + 2 * MIN).is_none());
        let mut woken = subagent("send-1", "a1");
        woken.subagent = "agent-1".into();
        let t1 = t0 + 20 * MIN;
        w.task_started(&woken, t1);
        w.message(&asked("m2", &[("tu-2", "Fetch", "")]), t1);
        assert_eq!(refreshes(&looks(&mut w, t1, t1 + 5 * MIN)), [4 * MIN]);
    }

    /// A job in the background, as the list of them says it: its task, whose
    /// it is, and what it runs.
    fn job(id: &str, of: &str, kind: TaskKind, label: &str) -> event::BackgroundTask {
        event::BackgroundTask {
            id: id.into(),
            kind,
            label: label.into(),
            parent: of.into(),
            ..Default::default()
        }
    }

    /// The call that started a job, told once it has: a script's.
    fn told(call: &str, name: &str, command: &str, raw: &str) -> Message {
        let mut m = asked("", &[(call, name, command)]);
        m.model = SYNTHETIC.into();
        m.tokens = None;
        m.parts[0].call.as_mut().unwrap().raw = event_raw(raw);
        m
    }

    fn event_raw(s: &str) -> Option<rush_core::wire::RawJson> {
        rush_core::wire::RawJson::new(s).ok()
    }

    /// One that ended with a job of its own running is woken as that ends:
    /// it's refreshed as one that waits on a call, until the job ends, and
    /// never where the job is known to outlast that.
    #[test]
    fn one_that_waits_on_a_job_is_refreshed() {
        const HALF: Ms = 30_000;
        let t0 = 1_000 * MIN;
        let five = vec![4 * MIN, 8 * MIN + HALF, 13 * MIN, 17 * MIN + HALF, 22 * MIN];
        let shell = |label| vec![job("b1", "a1", TaskKind::Shell, label)];
        let monitor = |raw| Some(told("repl_1", "Monitor", "tail -f log", raw));
        struct Case {
            name: &'static str,
            jobs: Vec<event::BackgroundTask>,
            told: Option<Message>,
            ends: Ms,
            want: Vec<Ms>,
        }
        let case = |name, jobs, told, ends, want| Case {
            name,
            jobs,
            told,
            ends,
            want,
        };
        let cases = [
            case(
                "a command",
                shell("cargo test"),
                None,
                60 * MIN,
                five.clone(),
            ),
            case(
                "one that ends, or is stopped",
                shell("cargo test"),
                None,
                9 * MIN,
                five[..2].to_vec(),
            ),
            case(
                "a subagent of its own",
                vec![job("a2", "a1", TaskKind::Subagent, "sleep 3600")],
                None,
                10 * MIN,
                five[..2].to_vec(),
            ),
            case(
                "the session's",
                vec![job("b1", "", TaskKind::Shell, "x")],
                None,
                60 * MIN,
                vec![],
            ),
            case(
                "another subagent's",
                vec![job("b1", "a9", TaskKind::Shell, "x")],
                None,
                60 * MIN,
                vec![],
            ),
            case(
                "a sleep that fits",
                shell("sleep 1500; echo"),
                None,
                25 * MIN,
                five.clone(),
            ),
            case(
                "a sleep too long",
                shell("sleep 3600"),
                None,
                60 * MIN,
                vec![],
            ),
            case(
                "known to fit",
                shell("took 10"),
                None,
                9 * MIN,
                five[..2].to_vec(),
            ),
            case(
                "known to be too long",
                shell("took 40"),
                None,
                40 * MIN,
                vec![],
            ),
            case(
                "one too long beside one that may not be",
                [
                    shell("sleep 3600"),
                    vec![job("b2", "a1", TaskKind::Shell, "make")],
                ]
                .concat(),
                None,
                9 * MIN,
                five[..2].to_vec(),
            ),
            case(
                "a Monitor of 20 minutes",
                shell("the log"),
                monitor(r#"{"timeout_ms":1200000}"#),
                20 * MIN,
                five[..4].to_vec(),
            ),
            case(
                "a Monitor of 30 minutes",
                shell("the log"),
                monitor(r#"{"timeout_ms":1800000}"#),
                30 * MIN,
                vec![],
            ),
            case(
                "a Monitor with no end",
                shell("the log"),
                monitor(r#"{"persistent":true,"timeout_ms":600000}"#),
                60 * MIN,
                vec![],
            ),
        ];
        for c in cases {
            let mut w = watch();
            w.took = Some(|_, cmd| cmd.strip_prefix("took ")?.parse().ok().map(|n: Ms| n * MIN));
            w.can(Ok(()));
            w.task_started(&subagent("agent-1", "a1"), t0 - 9_000);
            w.message(&asked("m0", &[("tu-1", "REPL", "")]), t0 - 8_000);
            // As Claude Code says them: the list, the task, then, for a
            // script's, the call; the subagent's last words, and its end.
            w.background(&c.jobs, t0);
            for j in &c.jobs {
                let mut t = task("repl_1", true);
                t.id = j.id.clone();
                w.task_started(&t, t0);
            }
            if let Some(m) = &c.told {
                w.message(m, t0);
            }
            w.message(&asked("m1", &[]), t0);
            let end = w.task_done(&done("agent-1", "a1"), t0 + 1_000);
            assert_eq!(end.sub.as_deref(), Some("agent-1"), "{}", c.name);
            w.background(&c.jobs, t0 + 1_000);
            let got = looks(&mut w, t0, t0 + c.ends);
            assert_eq!(refreshes(&got), c.want, "{}", c.name);
            w.background(&[], t0 + c.ends);
            assert!(w.subs.is_empty(), "{}: it's followed no further", c.name);
        }
    }

    /// The jobs a subagent left end: it's woken, and what it does then is
    /// followed as before. What the main conversation started since wakes
    /// it no more.
    #[test]
    fn one_woken_by_its_job_is_followed_again() {
        let t0 = 1_000 * MIN;
        let mut w = waiting(t0, 100_000);
        let its = job("b1", "a1", TaskKind::Shell, "make");
        w.background(std::slice::from_ref(&its), t0);
        w.task_done(&done("agent-1", "a1"), t0 + MIN);
        let d = w.look(t0 + 4 * MIN).remove(0);
        assert_eq!((&d.step, d.task.as_str()), (&Step::Refresh, "a1"));
        assert!(w.refreshed(&d, &Ok(read(t0 + 4 * MIN, 100_000))));
        let t1 = t0 + 6 * MIN;
        w.background(&[job("b2", "", TaskKind::Shell, "make")], t1);
        assert_eq!(w.due(t1), None);
        w.task_started(&subagent("agent-1", "a1"), t1);
        w.message(&asked("m2", &[("tu-2", "Fetch", "")]), t1);
        assert_eq!(refreshes(&looks(&mut w, t1, t1 + 5 * MIN)), [4 * MIN]);
        w.task_done(&done("agent-1", "a1"), t1 + 6 * MIN);
        assert!(w.subs.is_empty(), "with no job, it's left alone");
    }

    /// A call known to outlast the refreshes gets none.
    #[test]
    fn a_call_known_to_be_too_long_gets_none() {
        let t0 = 1_000 * MIN;
        for (cmd, want) in [
            ("sleep 3600", vec![]),
            ("sleep 600", vec![4 * MIN]),
            ("make", vec![4 * MIN]),
        ] {
            let mut w = waiting(t0, 100_000);
            w.message(&asked("m2", &[("tu-1", "Bash", cmd)]), t0);
            let got = looks(&mut w, t0, t0 + 5 * MIN);
            assert_eq!(refreshes(&got), want, "{cmd}");
        }
    }

    /// A subagent its agent's process didn't start, as the session was
    /// resumed since: its task names only the message that woke it, and its
    /// own messages say whose task it is.
    #[test]
    fn one_woken_after_a_restart_is_refreshed() {
        let t0 = 1_000 * MIN;
        let mut w = watch();
        w.can(Ok(()));
        w.task_started(&subagent("send-1", "a1"), t0 - 2_000);
        w.message(&result("", "user", "send-1"), t0 - 1_000);
        let mut m = asked("m1", &[("tu-1", "Fetch", "")]);
        m.parts[0].call.as_mut().unwrap().by = "a1".into();
        w.message(&m, t0);
        let d = w.look(t0 + 4 * MIN).remove(0);
        assert_eq!((&d.step, d.task.as_str()), (&Step::Refresh, "a1"));
        let end = w.task_done(&done("send-1", "a1"), t0 + 5 * MIN);
        assert_eq!(end.sub.as_deref(), Some("agent-1"));
    }

    /// Refreshes go on through a long wait until the next would cost more
    /// than half the rewrite, and start over with its next request.
    #[test]
    fn a_long_wait_is_refreshed_five_times() {
        let t0 = 1_000 * MIN;
        let mut w = waiting(t0, 100_000);
        let got = looks(&mut w, t0, t0 + 60 * MIN);
        let half = 30_000;
        let want = [4 * MIN, 8 * MIN + half, 13 * MIN, 17 * MIN + half, 22 * MIN];
        assert_eq!(refreshes(&got), want);
        let why = Step::Let("its refreshes would cost more than half the rewrite");
        assert_eq!(got.last().unwrap(), &(27 * MIN, why));
        assert_eq!(got.len(), 6, "said once");
        let t1 = t0 + 61 * MIN;
        w.message(&asked("m2", &[("tu-2", "Fetch", "")]), t1);
        assert_eq!(refreshes(&looks(&mut w, t1, t1 + 5 * MIN)), [4 * MIN]);
    }

    /// Whether its agent can refresh: why not is said once, and only where
    /// there was a cache to keep.
    #[test]
    fn why_none_is_asked_for() {
        let mut w = waiting(1_000 * MIN, 100_000);
        assert_eq!(w.can(Err("no module".into())).as_deref(), Some("no module"));
        assert_eq!(w.can(Err("no module".into())), None, "said once");
        assert_eq!(w.can(Ok(())), None);
        assert!(w.refresh, "it can again");
        let mut w = watch();
        assert_eq!(w.can(Err("no module".into())), None);
    }

    /// Code Mode's scripts and Polls, which one request makes many of and
    /// which run one after another. A Poll returns by itself before a cache
    /// read as it began lapses, so one alone needs no refresh; one of
    /// several, or begun late, doesn't give the subagent its turn back in
    /// time.
    #[test]
    fn a_chain_of_scripts_and_polls_is_refreshed() {
        const S: Ms = 1_000;
        // Its calls, how long each runs, and when a refresh is made, all
        // from the request.
        type Case<'a> = (&'a str, &'a [(&'a str, Ms)], &'a [Ms]);
        let cases: [Case; 9] = [
            ("a Poll", &[("Poll", 270 * S)], &[]),
            // Its answer is late: it's refreshed with 20 seconds left.
            ("a Poll that overruns", &[("Poll", 400 * S)], &[280 * S]),
            (
                "a script and its Poll, overrun",
                &[("REPL", 2 * S), ("Poll", 700 * S)],
                &[280 * S, 560 * S],
            ),
            (
                "a script and its Poll",
                &[("REPL", 2 * S), ("Poll", 270 * S)],
                &[],
            ),
            (
                "a Poll begun late",
                &[("REPL", 60 * S), ("Poll", 270 * S)],
                &[240 * S],
            ),
            (
                "two of each",
                &[
                    ("REPL", 2 * S),
                    ("Poll", 230 * S),
                    ("REPL", S),
                    ("Poll", 157 * S),
                ],
                &[240 * S],
            ),
            (
                "two of each, the first Poll its whole time",
                &[
                    ("REPL", 2 * S),
                    ("Poll", 250 * S),
                    ("REPL", S),
                    ("Poll", 270 * S),
                ],
                &[240 * S, 520 * S],
            ),
            (
                "three, sixteen minutes",
                &[
                    ("REPL", 2 * S),
                    ("Poll", 250 * S),
                    ("REPL", S),
                    ("Poll", 240 * S),
                    ("REPL", S),
                    ("Poll", 240 * S),
                    ("Poll", 240 * S),
                ],
                &[240 * S, 510 * S, 780 * S],
            ),
            ("another tool", &[("mcp__web__render", 270 * S)], &[240 * S]),
        ];
        let t0 = 1_000 * MIN;
        for (name, calls, want) in cases {
            let mut w = watch();
            w.can(Ok(()));
            w.task_started(&subagent("agent-1", "a1"), t0 - 2_000);
            let ids: Vec<String> = (0..calls.len()).map(|i| format!("tu-{i}")).collect();
            let made: Vec<(&str, &str, &str)> = ids
                .iter()
                .zip(calls)
                .map(|(id, (tool, _))| (id.as_str(), *tool, ""))
                .collect();
            w.message(&asked("m1", &made), t0);
            let (mut now, mut got) = (t0, Vec::new());
            for (id, (_, took)) in ids.iter().zip(calls) {
                for (at, s) in looks(&mut w, now, now + took - 1) {
                    assert_eq!(s, Step::Refresh, "{name}");
                    got.push(now + at - t0);
                }
                now += took;
                w.message(&result("agent-1", "user", id), now);
                // What its scripts ran is told late, and is no call of its.
                w.message(&result("agent-1", "user", "repl_0"), now);
            }
            assert_eq!(got, want, "{name}");
        }
    }

    /// Code Mode: a script's call returns once it's sent off, and its
    /// subagent makes its next request once the script has ended, with no
    /// call open meanwhile.
    #[test]
    fn a_script_sent_off_is_waited_on() {
        let t0 = 1_000 * MIN;
        for (tool, want) in [("REPL", vec![4 * MIN, 8 * MIN + 30_000]), ("Fetch", vec![])] {
            let mut w = watch();
            w.can(Ok(()));
            w.task_started(&subagent("agent-1", "a1"), t0 - 2_000);
            w.message(&asked("m1", &[("tu-1", tool, "")]), t0);
            w.message(&result("agent-1", "user", "tu-1"), t0 + 1_000);
            w.task_started(&script_task("repl_1"), t0 + 2_000);
            let got = looks(&mut w, t0, t0 + 10 * MIN);
            assert_eq!(refreshes(&got), want, "{tool}");
            w.message(&asked("m2", &[]), t0 + 11 * MIN);
            assert_eq!(w.due(t0 + 11 * MIN), None, "{tool}");
        }
        // Once a Poll came back it's making its request.
        let mut w = watch();
        w.can(Ok(()));
        w.task_started(&subagent("agent-1", "a1"), t0 - 2_000);
        let calls = [("tu-1", "REPL", ""), ("tu-2", "Poll", "")];
        w.message(&asked("m1", &calls), t0);
        w.message(&result("agent-1", "user", "tu-1"), t0 + 1_000);
        assert_eq!(w.due(t0 + MIN), Some(t0 + 5 * MIN - POLL_LEAD));
        w.message(&result("agent-1", "user", "tu-2"), t0 + 4 * MIN + 30_000);
        assert_eq!(w.due(t0 + 4 * MIN + 35_000), None);
    }

    /// A refresh of a context so big that its agent compacts it: it says
    /// how big one may be, and stops no refresh of a smaller one, its own
    /// subagent's after it compacts included.
    #[test]
    fn a_full_context_is_not_refreshed_again() {
        let t0 = 1_000 * MIN;
        let mut w = waiting(t0, 365_000);
        let d = w.look(t0 + 4 * MIN).remove(0);
        let r = Ok(Refreshed {
            at: t0 + 4 * MIN,
            read: 0,
            wrote: 76_684,
            output: 4,
        });
        assert!(!w.refreshed(&d, &r));
        assert_eq!((&w.full[..], w.misses), (&[365_500][..], 0));
        for (n, tokens, want) in [(1, 366_000, false), (2, 90_000, true)] {
            let from = t0 + n * 10 * MIN;
            let mut m = asked(&format!("n{n}"), &[(&format!("tn-{n}"), "Fetch", "")]);
            m.tokens = wrote(tokens);
            w.message(&m, from);
            let got = refreshes(&looks(&mut w, from, from + 4 * MIN + 1_000));
            assert_eq!(!got.is_empty(), want, "{tokens}: {got:?}");
        }
        for (n, context, want) in [(2, 366_000, false), (3, 200_000, true)] {
            starts(&mut w, &format!("agent-{n}"), &format!("a{n}"), context, t0);
            let got = refreshes(&looks(&mut w, t0, t0 + 4 * MIN + 1_000));
            assert_eq!(!got.is_empty(), want, "{context}: {got:?}");
        }
    }

    /// A context compacted in a small window says nothing of a bigger one in
    /// a bigger window, whose refreshes go on.
    #[test]
    fn a_small_windows_limit_is_not_a_bigger_ones() {
        let t0 = 1_000 * MIN;
        let mut w = waiting(t0, 190_000);
        let d = w.look(t0 + 4 * MIN).remove(0);
        let r = Ok(Refreshed {
            at: t0 + 4 * MIN,
            read: 10_297,
            wrote: 94_299,
            output: 4,
        });
        assert!(!w.refreshed(&d, &r));
        for (n, context, want) in [(2, 192_000, false), (3, 330_000, true), (4, 180_000, true)] {
            starts(&mut w, &format!("agent-{n}"), &format!("a{n}"), context, t0);
            let got = refreshes(&looks(&mut w, t0, t0 + 4 * MIN + 1_000));
            assert_eq!(!got.is_empty(), want, "{context}: {got:?}");
        }
    }

    /// A call that can't be moved: its subagent's cache is refreshed while
    /// it waits.
    #[test]
    fn a_waiting_subagent_is_refreshed_where_nothing_moves() {
        let t0 = 1_000 * MIN;
        // One beside the command that was moved is waited on still.
        let mut w = watch();
        w.can(Ok(()));
        w.task_started(&subagent("agent-1", "a1"), t0 - 2_000);
        let calls = [("tu-1", "Bash", "make"), ("tu-2", "WebFetch", "")];
        w.message(&asked("m1", &calls), t0);
        w.task_started(&task("tu-1", false), t0 + 4_000);
        let got = looks(&mut w, t0, t0 + 6 * MIN);
        assert!(
            matches!(got[..], [(_, Step::Move(_)), (_, Step::Refresh)]),
            "{got:?}"
        );
        // A shell command is moved, as it costs less and gives the
        // subagent its turn back.
        let mut w = watch();
        w.can(Ok(()));
        w.task_started(&subagent("agent-1", "a1"), t0 - 2_000);
        w.message(&asked("m1", &[("tu-1", "Bash", "make")]), t0 + 1_000);
        w.task_started(&task("tu-1", false), t0 + 4_000);
        let got = looks(&mut w, t0, t0 + 5 * MIN);
        assert!(matches!(got[..], [(_, Step::Move(_))]), "{got:?}");
    }

    /// Refreshes that go wrong: a miss ends them for its subagent, and two
    /// in a row for the agent; a limit lets the cache go.
    #[test]
    fn refreshes_stop_where_they_cost_more() {
        let t0 = 1_000 * MIN;
        let at = t0 + 4 * MIN;
        let miss = Ok(Refreshed {
            at,
            read: 0,
            wrote: 100_500,
            output: 4,
        });
        let hit = Ok(read(at, 100_000));
        // What came of each in turn, and whether another may be asked for.
        for (came, goes_on) in [
            (vec![&miss, &miss], false),
            (vec![&miss, &hit, &miss], true),
        ] {
            let mut w = watch();
            w.can(Ok(()));
            for n in 1..=3 {
                starts(&mut w, &format!("agent-{n}"), &format!("a{n}"), 100_000, t0);
            }
            let ds = w.look(at);
            assert_eq!(ds.len(), 3);
            assert!(w.look(at + 1_000).is_empty(), "each is under way");
            let mut off = false;
            for (d, r) in ds.iter().zip(&came) {
                assert_eq!(w.refreshed(d, r), std::ptr::eq(*r, &hit));
                off |= w.gave_up();
            }
            assert_eq!(!off, goes_on);
            assert!(!w.gave_up(), "said once");
            starts(&mut w, "agent-9", "a9", 100_000, t0);
            let asks = w.look(at + 2_000);
            assert_eq!(asks.iter().any(|d| d.sub == "agent-9"), goes_on);
        }
        // One subagent's miss ends its refreshes for that wait. The next
        // tries again, and a second miss in a row ends them until it has
        // compacted. None of it is another subagent's.
        let mut w = waiting(t0, 100_000);
        let ask = |w: &mut SubWatch, n: i64, tokens: i64| {
            let from = t0 + n * 10 * MIN;
            let mut m = asked(&format!("m{n}"), &[(&format!("tu-{n}"), "Fetch", "")]);
            m.tokens = wrote(tokens);
            w.message(&m, from);
            w.look(from + 4 * MIN)
        };
        for n in 1..=2 {
            let d = ask(&mut w, n, 100_000).remove(0);
            assert_eq!(d.step, Step::Refresh, "wait {n}");
            w.refreshed(&d, &miss);
            let from = t0 + n * 10 * MIN;
            let got = looks(&mut w, from + 4 * MIN + 1, from + 9 * MIN);
            assert!(refreshes(&got).is_empty(), "wait {n}: {got:?}");
        }
        assert!(ask(&mut w, 3, 100_000).is_empty());
        assert!(!w.gave_up(), "one subagent's misses end no other's");
        assert_eq!(ask(&mut w, 4, 40_000)[0].step, Step::Refresh);
        // At a limit the cache lapses, and that's said.
        let mut w = waiting(t0, 100_000);
        w.halt = Some("its account is at a usage limit");
        let got = looks(&mut w, t0, t0 + 6 * MIN);
        let why = Step::Let("its account is at a usage limit");
        assert_eq!(got, [(5 * MIN, why)]);
    }

    /// A cache let go says what kept it from a refresh.
    #[test]
    fn why_it_wasnt_refreshed() {
        let t0 = 1_000 * MIN;
        type Set = fn(&mut SubWatch);
        let cases: [(Set, &str); 7] = [
            (|w| drop(w.can(Err("not loaded".into()))), NOT_READY),
            (|w| w.ids.clear(), "its task isn't known"),
            (
                |w| {
                    let m = Missed {
                        n: MISSES,
                        context: 100_500,
                        request: 0,
                    };
                    w.missed.insert("agent-1".into(), m);
                },
                "a refresh before missed its cache",
            ),
            (
                |w| w.off = true,
                "its agent's refreshes missed their caches",
            ),
            (
                |w| w.full.push(99_000),
                "its context is so full a refresh would be compacted",
            ),
            (
                |w| w.subs.get_mut("agent-1").unwrap().fails = FAILS,
                "its refreshes failed",
            ),
            (
                |w| w.subs.get_mut("agent-1").unwrap().ttl = 60 * MIN,
                "its call can't be moved to the background",
            ),
        ];
        for (set, want) in cases {
            let mut w = waiting(t0, 100_000);
            set(&mut w);
            let got: Vec<Step> = looks(&mut w, t0, t0 + 61 * MIN)
                .into_iter()
                .map(|(_, s)| s)
                .collect();
            assert_eq!(got, [Step::Let(want)]);
        }
        // Its agent can after all, in time.
        let mut w = waiting(t0, 100_000);
        w.can(Err("not loaded".into()));
        assert!(w.look(t0 + 4 * MIN).is_empty());
        w.can(Ok(()));
        let got = looks(&mut w, t0 + 4 * MIN + 10_000, t0 + 5 * MIN);
        assert_eq!(refreshes(&got).len(), 1, "{got:?}");
    }

    /// Refreshes that write much each time stop by what they cost.
    #[test]
    fn costly_refreshes_stop() {
        let t0 = 1_000 * MIN;
        let mut w = waiting(t0, 160_000);
        let at = t0 + 4 * MIN;
        let d = w.look(at).remove(0);
        let r = Refreshed {
            wrote: 50_000,
            ..read(at, 160_000)
        };
        assert!(w.refreshed(&d, &Ok(r)));
        let got = looks(&mut w, at, t0 + 20 * MIN);
        let why = "its refreshes cost more than half the rewrite";
        assert_eq!(got, [(5 * MIN, Step::Let(why))]);
        // Its next request starts over.
        let t1 = t0 + 20 * MIN;
        w.message(&asked("m2", &[("tu-2", "Fetch", "")]), t1);
        assert_eq!(refreshes(&looks(&mut w, t1, t1 + 5 * MIN)), [4 * MIN]);
    }

    /// One that failed (the API was overloaded, the module was slow) is
    /// tried again at once, while there's time.
    #[test]
    fn a_failed_refresh_is_tried_again() {
        let t0 = 1_000 * MIN;
        let fail: Result<Refreshed, String> = Err("overloaded".into());
        let mut w = waiting(t0, 100_000);
        for at in [t0 + 4 * MIN, t0 + 4 * MIN + 25_000] {
            assert_eq!(w.due(at), Some(at));
            let d = w.look(at).remove(0);
            assert_eq!(d.step, Step::Refresh);
            assert!(!w.refreshed(&d, &fail));
            assert!(!w.gave_up(), "it cost nothing");
        }
        let got = looks(&mut w, t0 + 4 * MIN + 30_000, t0 + 9 * MIN);
        assert!(matches!(got[..], [(30_000, Step::Let(_))]), "{got:?}");
        // One that kept it makes the next failure a first again.
        let mut w = waiting(t0, 100_000);
        let d = w.look(t0 + 4 * MIN).remove(0);
        w.refreshed(&d, &fail);
        let d = w.look(t0 + 4 * MIN + 1_000).remove(0);
        assert!(w.refreshed(&d, &Ok(read(t0 + 4 * MIN + 1_000, 100_000))));
        assert_eq!(w.subs["agent-1"].fails, 0);
        // Too late for one: it might write the context again.
        let mut w = waiting(t0, 100_000);
        assert!(w.look(t0 + 5 * MIN - 2_000).is_empty());
    }

    /// A request the subagent made while a refresh ran is a new wait.
    #[test]
    fn a_request_meanwhile_takes_the_refreshs_place() {
        let t0 = 1_000 * MIN;
        let mut w = waiting(t0, 100_000);
        let d = w.look(t0 + 4 * MIN).remove(0);
        w.message(&asked("m2", &[]), t0 + 4 * MIN + 1_000);
        assert!(w.refreshed(&d, &Ok(read(t0 + 4 * MIN, 100_000))));
        let f = &w.subs["agent-1"];
        assert_eq!((f.refreshes, f.refreshing), (0, false));
    }

    /// A conn whose agent refreshes a subagent's cache.
    #[derive(Default)]
    struct Refreshes {
        kept: crate::server::tests::Kept,
        asked: std::sync::Mutex<Vec<(String, Ms)>>,
    }

    impl Conn for Refreshes {
        fn send(&self, input: rush_core::adapter::Input) -> rush_core::adapter::Result<()> {
            self.kept.send(input)
        }
        fn answer(&self, _: &str, _: &str) -> rush_core::adapter::Result<()> {
            Ok(())
        }
        fn interrupt(&self) -> rush_core::adapter::Result<()> {
            Ok(())
        }
        fn set_model(&self, _: &str) -> rush_core::adapter::Result<()> {
            Ok(())
        }
        fn set_mode(&self, _: &str) -> rush_core::adapter::Result<()> {
            Ok(())
        }
        fn close(&self) -> rush_core::adapter::Result<()> {
            Ok(())
        }
        fn subagent_keeper(&self) -> Option<&dyn rush_core::adapter::SubagentKeeper> {
            Some(self)
        }
    }

    impl rush_core::adapter::SubagentKeeper for Refreshes {
        fn move_call(&self, _: &str) -> rush_core::adapter::Result<bool> {
            Ok(false)
        }
        fn refresher(&self) -> Result<(), String> {
            Ok(())
        }
        fn refresh(&self, task: &str, before: Ms) -> rush_core::adapter::Result<Refreshed> {
            self.asked.lock().unwrap().push((task.into(), before));
            Ok(read(rush_core::time::now(), 100_000))
        }
    }

    /// The host asks its agent, says what came of it as an event, and the
    /// session stays as it was: no turn, no message, no change to what's
    /// running. A held queue doesn't matter: the subagent works on.
    #[test]
    fn the_host_refreshes_and_only_says_so() {
        let _home = crate::testing::Home::new();
        let h = crate::server::tests::host(crate::Config {
            id: "sr".into(),
            kind: "fake".into(),
            ..Default::default()
        });
        let c = std::sync::Arc::new(Refreshes::default());
        crate::server::tests::with_conn(&h, c.clone());
        let before = {
            let mut st = h.lock();
            st.info.queue_held = true;
            st.sk.on = true;
            let ev = event::Event::TaskStarted(subagent("agent-1", "a1"));
            h.sub_task(&mut st, &ev);
            h.sub_message(&mut st, &asked("m1", &[("tu-1", "Fetch", "")]));
            // Four and a half minutes later.
            st.sk.subs.get_mut("agent-1").unwrap().last -= 4 * MIN + 30_000;
            (st.turn, st.info.to_json())
        };
        h.sub_keep();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while h.lock().sk.subs["agent-1"].refreshing {
            assert!(std::time::Instant::now() < deadline, "never came back");
            std::thread::yield_now();
        }
        let asks = c.asked.lock().unwrap().clone();
        let left = asks[0].1 - rush_core::time::now();
        assert!(asks.len() == 1 && asks[0].0 == "a1");
        assert!(
            (10_000..=27_000).contains(&left),
            "before it lapses: {left}"
        );
        {
            let st = h.lock();
            assert_eq!(st.sk.subs["agent-1"].refreshes, 1);
            assert!(st.sk.timer.is_some(), "the next look is armed");
            assert_eq!((st.turn, st.info.to_json()), before);
        }
        assert!(c.kept.got.lock().unwrap().is_empty(), "a message was sent");
        crate::events::flush();
        let b = std::fs::read_to_string(crate::paths::events_path("sr")).unwrap();
        let said: Vec<serde_json::Value> = b
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter(|v| v["kind"] == "subagent-cache-kept")
            .collect();
        assert_eq!(said.len(), 1, "{b}");
        let v = &said[0];
        assert_eq!(v["how"], "fork");
        assert_eq!((&v["read"], &v["written"]), (&json!(100_000), &json!(500)));
    }
}
