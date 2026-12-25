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
//! Where no call can be moved, and for half an hour after a subagent the
//! main conversation started has ended its turn, its agent refreshes the
//! cache instead, where it can (SubagentKeeper::refresh). A subagent's own
//! next request starts all of this over. One refresh that missed the cache
//! ends them for its subagent, and two for the session's agent.
//!
//! The ended ones are written to the session's folder as they change
//! ([`FILE`]), so an agent started again on the same conversation and
//! login, or a host moved onto a new build, refreshes on what is still
//! warm. The agent isn't stopped for being idle meanwhile.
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
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Host, State};
use crate::events::clip;
use crate::paths::dir;
use crate::timer::TimerId;

/// What the subagent's row says once rush has moved its call.
pub const MOVED_NOTE: &str = "moved to background to keep its cache";

/// The tool of Claude Code's Code Mode that runs a script: each of its
/// shell commands is a task of the subagent's own, under an id no message
/// has named yet (its message comes once it has ended).
const SCRIPT: &str = "REPL";

/// Code Mode's tool that waits on a script. It returns by itself after 4
/// and a half minutes, just before a cache its subagent read as it began
/// lapses; this is that, with the time its answer takes.
const POLL: &str = "Poll";
const POLL_RETURNS: Ms = 280_000;

/// The ended subagents whose caches are kept, in the session's folder.
const FILE: &str = "subcaches.json";

/// How much of its life a cache has left, at least, for a refresh to still
/// be asked for by an agent that has just started.
const IN_TIME: Ms = 15_000;

/// How many refreshes may miss their caches, and fail in a row, before
/// none is asked of this agent process again: what changes a fork's
/// request from its subagent's changes every one's.
const MISSES: u32 = 2;
const FAILS: u32 = 3;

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
    /// When a call of its last returned: its next request goes then.
    fed: Ms,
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
    /// Its task, the model its last request was to, and whether a subagent
    /// started it, or it answers only once: one that isn't sent another
    /// message by the main conversation.
    id: String,
    model: String,
    once: bool,
    /// When it ended its turn; 0 while it works.
    ended: Ms,
    /// When the last refresh since its last request began, how many there
    /// were, whether one is under way, and whether one failed.
    refreshed: Ms,
    refreshes: u32,
    refreshing: bool,
    failed: bool,
}

/// A call a subagent waits on.
#[derive(Clone, Debug, Default)]
struct Open {
    sub: String,
    command: String,
    /// A shell command that runs while the subagent waits.
    shell: bool,
    /// A script, whose shell commands are tasks of their own.
    script: bool,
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

/// What is kept on disk of a subagent that ended: enough to refresh its
/// cache after its agent, or its host, has started again.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Ended {
    call: String,
    id: String,
    model: String,
    last: Ms,
    ttl: Ms,
    context: i64,
    ended: Ms,
    refreshed: Ms,
    refreshes: u32,
}

/// [`FILE`]: whose caches they are. Another login has none of them, and
/// another conversation none of the subagents.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct EndedFile {
    session: String,
    home: String,
    login: String,
    subs: Vec<Ended>,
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
    /// keep the call that started it.
    ids: HashMap<String, String>,
    calls: HashMap<String, Open>,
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
    /// Why no refresh is made for now: the session's queue is held, or its
    /// account is at a limit.
    pub halt: Option<&'static str>,
    /// The subagents a refresh missed the cache of, and how many refreshes
    /// failed in a row.
    missed: HashSet<String>,
    misses: u32,
    fails: u32,
    /// The smallest context a refresh was compacted at instead of reading
    /// it (0: none was): its agent compacts any as big.
    full: i64,
    /// The ended subagents read back from disk, until the agent can refresh
    /// a cache, and what is on disk now.
    back: Vec<Ended>,
    saved: Vec<Ended>,
    /// Why this agent process is asked for none, once said.
    off: Option<String>,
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
                {
                    self.finished(&o.call_id, !o.is_error, now);
                }
            }
            return ended;
        }
        if m.role == "assistant" {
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
                            script: c.name == SCRIPT,
                            poll: c.name == POLL,
                            at: now,
                            n: self.n,
                        },
                    );
                }
            }
            return ended;
        }
        if let Some(f) = self.subs.get_mut(&m.parent) {
            f.fed = now;
        }
        for p in &m.parts {
            if p.kind != PartKind::ToolResult {
                continue;
            }
            let Some(o) = &p.output else { continue };
            if self.calls.contains_key(&o.call_id)
                && let Some(f) = self.subs.get_mut(&m.parent)
            {
                f.turned = now;
            }
            if let Some(c) = self.returned(&o.call_id)
                && c.shell
            {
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
        f.ended = 0;
        f.refreshed = 0;
        f.refreshes = 0;
        f.failed = false;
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
            let f = self.subs.entry(key.clone()).or_default();
            f.id = e.id.clone();
            f.once = e.once || !e.parent.is_empty();
            f.ended = 0; // it works again
            return;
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

    /// A task its agent says ended: a moved call's time, or a subagent's
    /// end.
    pub fn task_done(&mut self, e: &event::TaskDone, now: Ms) -> TaskEnd {
        self.tasks.remove(&e.call_id);
        let sub = self.ids.remove(&e.id).unwrap_or(e.call_id.clone());
        let completed = e.status == "completed";
        TaskEnd {
            sub: self.finished(&sub, completed, now).then_some(sub),
            took: self
                .moved
                .remove(&e.call_id)
                .map(|c| (c.command, now - c.at)),
        }
    }

    /// The subagent call started has ended, with all it waited on: whether
    /// it was one at work. One that completed its turn and may be sent
    /// another message is followed on, for its cache.
    fn finished(&mut self, call: &str, completed: bool, now: Ms) -> bool {
        let kept = self.on
            && self.refresh
            && self.off.is_none()
            && !self.missed.contains(call)
            && completed;
        let least = self.settings.min_context;
        let Some(f) = self.subs.get_mut(call) else {
            return false;
        };
        if f.ended > 0 || f.last == 0 && completed {
            // Said twice, or only launched: its call returns at once.
            return false;
        }
        if f.last > 0 && f.fed > f.last {
            // Its answer: Claude Code sends no message for the last words
            // of a subagent its parent waits on.
            let fed = f.fed;
            self.request(call, "", fed);
        }
        let Some(f) = self.subs.get_mut(call) else {
            return false;
        };
        let was = f.last > 0;
        if kept && !f.once && !f.id.is_empty() && f.ttl == SHORT && f.context >= least {
            f.ended = now;
            f.why = None;
            f.let_said = false;
        } else {
            self.subs.remove(call);
        }
        self.calls.retain(|_, c| c.sub != call);
        self.tasks.retain(|_, t| t.sub != call);
        was
    }

    /// Takes whether the agent can refresh a subagent's cache now. Why it
    /// can't, the first time that costs a subagent its cache.
    pub fn can(&mut self, r: Result<(), String>) -> Option<String> {
        self.refresh = r.is_ok();
        let why = r.err()?;
        let wanted = self.on
            && self.off.is_none()
            && self
                .subs
                .values()
                .any(|f| f.ttl == SHORT && f.context >= self.settings.min_context);
        wanted.then(|| {
            self.off = Some(why.clone());
            why
        })
    }

    /// The conversation is another now: no subagent that ended can be sent
    /// a message.
    pub fn forget_ended(&mut self) {
        self.subs.retain(|_, f| f.ended == 0);
        self.back.clear();
    }

    /// The ended subagents followed, as they're kept on disk.
    fn ended(&self) -> Vec<Ended> {
        let mut v: Vec<Ended> = self
            .subs
            .iter()
            .filter(|(_, f)| f.ended > 0)
            .map(|(k, f)| Ended {
                call: k.clone(),
                id: f.id.clone(),
                model: f.model.clone(),
                last: f.last,
                ttl: f.ttl,
                context: f.context,
                ended: f.ended,
                refreshed: f.refreshed,
                refreshes: f.refreshes,
            })
            .chain(self.back.iter().cloned())
            .collect();
        v.sort_by(|a, b| a.call.cmp(&b.call));
        v
    }

    /// The agent can refresh a cache now: those read back from disk whose
    /// caches are still warm are followed on.
    fn follow_back(&mut self, now: Ms) {
        for e in std::mem::take(&mut self.back) {
            let f = Followed {
                id: e.id,
                model: e.model,
                last: e.last,
                ttl: e.ttl,
                context: e.context,
                ended: e.ended,
                refreshed: e.refreshed,
                refreshes: e.refreshes,
                ..Followed::default()
            };
            if self.on && f.lapses() - now >= IN_TIME {
                self.subs.entry(e.call).or_insert(f);
            }
        }
    }

    /// Whether the agent is needed at now, idle as it is: the cache of a
    /// subagent that ended is being kept.
    pub fn keeps(&self, now: Ms) -> bool {
        self.on
            && self.off.is_none()
            && (self.subs.values().any(|f| f.ended > 0)
                || self
                    .back
                    .iter()
                    .any(|e| e.last.max(e.refreshed) + e.ttl > now))
    }

    /// Whether all sub waits on is a Poll that returns by itself before its
    /// cache lapses. One behind other calls, or begun late in the cache's
    /// life, as in a chain of scripts and Polls, doesn't.
    fn polls(&self, sub: &str, f: &Followed) -> bool {
        let mut open = self.calls.values().filter(|c| c.sub == sub);
        matches!(
            (open.next(), open.next()),
            (Some(c), None) if c.poll && c.at.max(f.turned) + POLL_RETURNS <= f.lapses()
        )
    }

    /// The agent ended: nothing of its is running. What its ended subagents
    /// need to be followed on is on disk.
    pub fn clear(&mut self) {
        self.subs.clear();
        self.ids.clear();
        self.calls.clear();
        self.tasks.clear();
        self.moving.clear();
        self.moved.clear();
        self.refresh = false;
        self.missed.clear();
        self.misses = 0;
        self.fails = 0;
        self.full = 0;
        self.off = None;
        self.back.clear();
    }

    /// What a subagent is doing, by its open calls, and those to move for
    /// it to have its turn back. A shell command its agent hasn't made a
    /// task of is over in a moment or waits its turn behind one that runs
    /// (it's a task, and moved, soon after that one is); any other call
    /// made before the first that can move runs beside it, and holds the
    /// turn whatever moves.
    fn doing(&self, sub: &str) -> (Doing, Vec<String>) {
        if self.subs.get(sub).is_some_and(|f| f.ended > 0) {
            return (Doing::Finished, Vec::new());
        }
        let mut open: Vec<(&String, &Open)> =
            self.calls.iter().filter(|(_, c)| c.sub == sub).collect();
        open.sort_by_key(|(_, c)| c.n);
        let Some((first, _)) = open.first() else {
            return (Doing::Working, Vec::new());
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
    /// subagent waiting on a call, or ended, lapses; once that look found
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
                    && (f.ended > 0 || self.calls.values().any(|c| &c.sub == *k))
            })
            .map(|(_, f)| {
                if f.why.is_some() {
                    f.lapses()
                } else {
                    (f.lapses() - subkeep::lead(f.refreshed)).max(now)
                }
            })
            .min()
    }

    /// Looks at every subagent waiting on a call, or ended, at now: what to do for
    /// each whose cache is about to lapse. A cache let go is said once it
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
            if doing == Doing::Working {
                continue;
            }
            let seen = Sub {
                last_request: f.last,
                ttl: f.ttl,
                context: f.context,
                doing,
                // Another move for the same request is no new step-in.
                steps: f.steps - u32::from(f.moved),
                can_refresh: self.refresh
                    && self.off.is_none()
                    && !f.failed
                    && !f.id.is_empty()
                    && !self.missed.contains(&k)
                    && (self.full == 0 || f.context < self.full)
                    && !self.polls(&k, f),
                refreshed: f.refreshed,
                refreshes: f.refreshes,
                ended: f.ended,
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
            let (task, model) = (f.id.clone(), f.model.clone());
            if f.let_said && f.ended > 0 {
                self.subs.remove(&k); // nothing more to do for it
            }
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

    /// What came of the refresh d asked for: whether it kept the cache. One
    /// that wrote the context again costs as much as the lapse, so the
    /// subagent gets no other. One that wrote far less than the context was
    /// compacted first: that tells how big a context may be, and nothing of
    /// the others' refreshes.
    pub fn refreshed(&mut self, d: &Decided, r: &Result<Refreshed, String>) -> bool {
        let missed = r
            .as_ref()
            .is_ok_and(|t| subkeep::missed(d.seen.context, t.read, t.wrote));
        let kept = r.is_ok() && !missed;
        self.fails = if r.is_ok() { 0 } else { self.fails + 1 };
        if missed {
            self.missed.insert(d.sub.clone());
            if r.as_ref().is_ok_and(|t| compacted(d, t)) {
                self.full = match self.full {
                    0 => d.seen.context,
                    n => n.min(d.seen.context),
                };
            } else {
                self.misses += 1;
            }
        }
        if let Some(f) = self.subs.get_mut(&d.sub) {
            f.refreshing = false;
            if f.last != d.seen.last_request {
                // It has made a request of its own since: a new wait.
            } else if let (true, Ok(t)) = (kept, r) {
                f.refreshed = t.at;
                f.refreshes += 1;
            } else if f.ended > 0 {
                self.subs.remove(&d.sub);
            } else {
                f.failed = true;
            }
        }
        kept
    }

    /// Why no more refreshes are asked for, the first time they went wrong
    /// too often.
    pub fn gave_up(&mut self) -> Option<String> {
        if self.off.is_some() {
            return None;
        }
        if self.misses >= MISSES {
            self.off = Some("its refreshes missed the cache".into());
        } else if self.fails >= FAILS {
            self.off = Some("its refreshes failed".into());
        }
        self.off.clone()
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
        if st.sk.refresh {
            st.sk.follow_back(rush_core::time::now());
        }
    }

    /// Reads back the ended subagents whose caches were kept when the agent
    /// last ran, for the one just started on their conversation: only where
    /// it's on their login.
    pub(super) fn sub_ended_back(&self, st: &mut State) {
        let k: EndedFile = std::fs::read(dir(&st.cfg.id).join(FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        st.sk.saved = k.subs.clone();
        let theirs = k.session == st.cfg.session_id
            && k.home == st.info.home
            && k.login == st.info.login
            && !k.session.is_empty();
        st.sk.back = if theirs { k.subs } else { Vec::new() };
    }

    /// Writes the ended subagents whose caches are kept, once they changed.
    fn note_ended(&self, st: &mut State) {
        if st.conn.is_none() {
            return;
        }
        let subs = st.sk.ended();
        if subs == st.sk.saved {
            return;
        }
        let p = dir(&st.cfg.id).join(FILE);
        if subs.is_empty() {
            let _ = std::fs::remove_file(&p);
        } else {
            let k = EndedFile {
                session: st.cfg.session_id.clone(),
                home: st.info.home.clone(),
                login: st.info.login.clone(),
                subs: subs.clone(),
            };
            let _ = crate::json::write_atomic(&p, &crate::json::line(&k));
        }
        st.sk.saved = subs;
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
        self.note_ended(st);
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
        } else if st.info.queue_held {
            Some("the session's queue is held")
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
                        "ended": d.seen.ended > 0,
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
        let ended = d.seen.ended > 0;
        let r = match c.subagent_keeper() {
            Some(k) => k.refresh(&d.task, ended).map_err(|e| e.to_string()),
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
            "ended": ended,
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
        if let Some(why) = st.sk.gave_up() {
            self.event(&st, "subagent-cache-refresh-off", json!({"why": why}));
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
            [Step::Let("its call can't be moved to the background")]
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
            [(
                5 * MIN,
                Step::Let("its call can't be moved to the background")
            )]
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
                vec![Step::Let(
                    "another call it waits on can't be moved to the background",
                )],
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
                vec![Step::Let("its call can't be moved to the background")],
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
            [(MIN, Step::Let("its call can't be moved to the background"))]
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

    /// A watch whose agent can refresh, with agent-1 at work as task a1.
    fn refreshing(t0: Ms, tokens: Option<TokenUsage>, once: bool, parent: &str) -> SubWatch {
        let mut w = watch();
        assert_eq!(w.can(Ok(())), None);
        w.task_started(&subagent(once, parent), t0 - 2_000);
        w.message(&said("agent-1", tokens, &[]), t0);
        w
    }

    fn subagent(once: bool, parent: &str) -> TaskStarted {
        TaskStarted {
            id: "a1".into(),
            call_id: "agent-1".into(),
            kind: TaskKind::Subagent,
            once,
            parent: parent.into(),
            ..Default::default()
        }
    }

    fn done(status: &str) -> TaskDone {
        TaskDone {
            id: "a1".into(),
            call_id: "agent-1".into(),
            status: status.into(),
            ..Default::default()
        }
    }

    /// A subagent that ended its turn: its cache is refreshed until the
    /// next one would cost more than it can save, and a message to it
    /// starts that over.
    #[test]
    fn an_ended_subagent_is_refreshed_for_a_while() {
        let t0 = 1_000 * MIN;
        let mut w = refreshing(t0, wrote(100_000), false, "");
        let end = w.task_done(&done("completed"), t0 + 10_000);
        assert_eq!(end.sub.as_deref(), Some("agent-1"));
        // Its call's result, said after: it ended once.
        w.message(&result("", "user", "agent-1"), t0 + 11_000);
        let got = looks(&mut w, t0, t0 + 60 * MIN);
        let steps: Vec<&Step> = got.iter().map(|(_, s)| s).collect();
        assert!(
            matches!(steps.as_slice(), [rest @ .., Step::Let(_)]
                if rest.len() == 5 && rest.iter().all(|s| **s == Step::Refresh)),
            "{got:?}"
        );
        assert_eq!(got[0].0, 4 * MIN);
        assert_eq!(got[1].0, 8 * MIN + 30_000, "5 minutes after the first");
        let let_go = got.last().unwrap().0;
        assert!((25 * MIN..=32 * MIN).contains(&let_go), "{got:?}");
        assert!(w.subs.is_empty() && w.due(t0 + 60 * MIN).is_none());

        // Sent a message after 6 minutes, it works again under the call
        // that started it, and its next end is a new one.
        let mut w = refreshing(t0, wrote(100_000), false, "");
        w.task_done(&done("completed"), t0 + 10_000);
        assert_eq!(looks(&mut w, t0, t0 + 6 * MIN).len(), 1);
        let t1 = t0 + 7 * MIN;
        let mut woken = subagent(false, "");
        woken.call_id = "send-1".into();
        woken.subagent = "agent-1".into();
        w.task_started(&woken, t1);
        assert_eq!(w.due(t1), None, "it works: its next request is its own");
        w.message(&said("agent-1", wrote(101_000), &[]), t1 + 2_000);
        w.task_done(&done("completed"), t1 + 3_000);
        let got = looks(&mut w, t1 + 2_000, t1 + 60 * MIN);
        assert_eq!(got.len(), 6, "{got:?}");
    }

    /// The last request of one its parent waited on is never told: it went
    /// as its last call returned.
    #[test]
    fn an_answer_unsaid_is_a_request() {
        let t0 = 1_000 * MIN;
        let mut w = refreshing(t0, wrote(100_000), false, "");
        w.message(&asked("m1", &[("tu-1", "Read", "")]), t0 + 1_000);
        w.message(&result("agent-1", "user", "tu-1"), t0 + 2 * MIN);
        w.task_done(&done("completed"), t0 + 2 * MIN + 5_000);
        assert_eq!(w.subs["agent-1"].last, t0 + 2 * MIN);
        assert_eq!(w.due(t0 + 3 * MIN), Some(t0 + 6 * MIN));
    }

    /// Those that end with nothing to keep, or whose next message can't come.
    #[test]
    fn ended_subagents_not_kept() {
        let t0 = 1_000 * MIN;
        let hour = Some(TokenUsage {
            cache_read: 100_000,
            cache_write_1h: 500,
            ..Default::default()
        });
        let cases = [
            ("kept", wrote(100_000), false, "", "completed", true),
            ("stopped", wrote(100_000), false, "", "killed", false),
            ("failed", wrote(100_000), false, "", "failed", false),
            ("answers once", wrote(100_000), true, "", "completed", false),
            ("another's", wrote(100_000), false, "a0", "completed", false),
            ("small", wrote(5_000), false, "", "completed", false),
            ("an hour's", hour, false, "", "completed", false),
        ];
        for (name, tokens, once, parent, status, kept) in cases {
            let mut w = refreshing(t0, tokens, once, parent);
            w.task_done(&done(status), t0 + 1_000);
            let got = looks(&mut w, t0, t0 + 6 * MIN);
            assert_eq!(got.len(), usize::from(kept), "{name}: {got:?}");
            assert_eq!(w.subs.len(), usize::from(kept), "{name}");
        }
        // The conversation is another now, or its agent can't refresh.
        let mut w = refreshing(t0, wrote(100_000), false, "");
        w.task_done(&done("completed"), t0 + 1_000);
        w.forget_ended();
        assert!(w.subs.is_empty());
        let mut w = refreshing(t0, wrote(100_000), false, "");
        assert_eq!(w.can(Err("no module".into())).as_deref(), Some("no module"));
        assert_eq!(w.can(Err("no module".into())), None, "said once");
        w.task_done(&done("completed"), t0 + 1_000);
        assert!(w.subs.is_empty());
        // Nor is it said where there was no cache to keep.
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
        let cases: [Case; 7] = [
            ("a Poll", &[("Poll", 270 * S)], &[]),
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
                &[240 * S],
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
            let mut w = refreshing(t0, wrote(100_000), false, "");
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

    /// A refresh of a context so big that its agent compacts it: it says
    /// how big one may be, and stops no other subagent's.
    #[test]
    fn a_full_context_is_not_refreshed_again() {
        let t0 = 1_000 * MIN;
        let mut w = refreshing(t0, wrote(365_000), false, "");
        w.task_done(&done("completed"), t0 + 1_000);
        let d = w.look(t0 + 4 * MIN).remove(0);
        let r = Ok(Refreshed {
            at: t0 + 4 * MIN,
            read: 0,
            wrote: 76_684,
            output: 4,
        });
        assert!(!w.refreshed(&d, &r));
        assert_eq!((w.full, w.misses), (365_500, 0));
        for (n, context, want) in [(2, 366_000, false), (3, 200_000, true)] {
            let mut s = subagent(false, "");
            (s.id, s.call_id) = (format!("a{n}"), format!("agent-{n}"));
            w.task_started(&s, t0);
            w.message(&said(&s.call_id, wrote(context), &[]), t0);
            let mut e = done("completed");
            (e.id, e.call_id) = (s.id, s.call_id);
            w.task_done(&e, t0 + 1_000);
            let got = looks(&mut w, t0, t0 + 4 * MIN + 1_000);
            assert_eq!(!got.is_empty(), want, "{context}: {got:?}");
        }
    }

    /// A call that can't be moved: its subagent's cache is refreshed while
    /// it waits.
    #[test]
    fn a_waiting_subagent_is_refreshed_where_nothing_moves() {
        let t0 = 1_000 * MIN;
        // One beside the command that was moved is waited on still.
        let mut w = refreshing(t0, wrote(100_000), false, "");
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
        let mut w = refreshing(t0, wrote(100_000), false, "");
        w.message(&asked("m1", &[("tu-1", "Bash", "make")]), t0 + 1_000);
        w.task_started(&task("tu-1", false), t0 + 4_000);
        let got = looks(&mut w, t0, t0 + 5 * MIN);
        assert!(matches!(got[..], [(_, Step::Move(_))]), "{got:?}");
    }

    /// Refreshes that go wrong: a miss ends them for its subagent, two for
    /// the agent, as do three failures in a row; a held queue or a limit
    /// lets the cache go.
    #[test]
    fn refreshes_stop_where_they_cost_more() {
        let t0 = 1_000 * MIN;
        let at = t0 + 4 * MIN;
        let ended = |w: &mut SubWatch, id: &str| {
            let mut s = subagent(false, "");
            (s.id, s.call_id) = (id.into(), format!("call-{id}"));
            w.task_started(&s, t0 - 1);
            w.message(&said(&s.call_id, wrote(100_000), &[]), t0);
            let mut d = done("completed");
            (d.id, d.call_id) = (s.id, s.call_id);
            w.task_done(&d, t0 + 1_000);
        };
        let miss = Ok(Refreshed {
            at,
            read: 0,
            wrote: 100_500,
            output: 4,
        });
        let fails: Result<Refreshed, String> = Err("overloaded".into());
        for (r, times) in [(&miss, 2), (&fails, 3)] {
            let mut w = watch();
            w.can(Ok(()));
            for id in ["a1", "a2", "a3", "a4"] {
                ended(&mut w, id);
            }
            let ds = w.look(at);
            assert_eq!(ds.len(), 4);
            assert!(w.look(at + 1_000).is_empty(), "each is under way");
            for (i, d) in ds.iter().take(times).enumerate() {
                assert_eq!(w.gave_up(), None, "after {i}");
                assert!(!w.refreshed(d, r));
            }
            assert!(w.gave_up().is_some(), "{r:?}");
            assert_eq!(w.gave_up(), None, "said once");
            ended(&mut w, "a5");
            assert!(!w.subs.contains_key("call-a5"));
        }
        // One subagent's miss is no other's, but it gets none again.
        let mut w = watch();
        w.can(Ok(()));
        ended(&mut w, "a1");
        let d = w.look(at).remove(0);
        w.refreshed(&d, &miss);
        ended(&mut w, "a1");
        ended(&mut w, "a2");
        assert_eq!(w.subs.keys().collect::<Vec<_>>(), ["call-a2"]);
        // Its queue held: the cache lapses, and that's said.
        w.halt = Some("the session's queue is held");
        let got = looks(&mut w, t0, t0 + 6 * MIN);
        assert_eq!(got, [(5 * MIN, Step::Let("the session's queue is held"))]);
    }

    /// A request the subagent made while a refresh ran is a new wait.
    #[test]
    fn a_request_meanwhile_takes_the_refreshs_place() {
        let t0 = 1_000 * MIN;
        let mut w = refreshing(t0, wrote(100_000), false, "");
        w.task_done(&done("completed"), t0 + 1_000);
        let d = w.look(t0 + 4 * MIN).remove(0);
        w.message(&said("agent-1", wrote(100_000), &[]), t0 + 4 * MIN + 1_000);
        assert!(w.refreshed(&d, &Ok(read(t0 + 4 * MIN, 100_000))));
        let f = &w.subs["agent-1"];
        assert_eq!((f.refreshes, f.refreshing, f.ended), (0, false, 0));
    }

    /// A conn whose agent refreshes a subagent's cache.
    #[derive(Default)]
    struct Refreshes {
        kept: crate::server::tests::Kept,
        asked: std::sync::Mutex<Vec<(String, bool)>>,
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
        fn refresh(&self, task: &str, ended: bool) -> rush_core::adapter::Result<Refreshed> {
            self.asked.lock().unwrap().push((task.into(), ended));
            Ok(read(rush_core::time::now(), 100_000))
        }
    }

    /// A session whose subagent ended with its cache warm, its agent able to
    /// refresh it.
    fn ended_on(id: &str) -> Host {
        let h = crate::server::tests::host(crate::Config {
            id: id.into(),
            kind: "fake".into(),
            session_id: "sid".into(),
            ..Default::default()
        });
        crate::server::tests::with_conn(&h, std::sync::Arc::new(Refreshes::default()));
        {
            let mut st = h.lock();
            st.info.state = "idle".into();
            st.info.login = "me".into();
            st.sk.on = true;
            h.sub_task(&mut st, &event::Event::TaskStarted(subagent(false, "")));
            h.sub_message(&mut st, &said("agent-1", wrote(100_000), &[]));
            h.sub_task(&mut st, &event::Event::TaskDone(done("completed")));
        }
        h
    }

    /// Its agent isn't stopped for being idle while the cache of a subagent
    /// that ended is kept, as nothing else can keep it.
    #[test]
    fn an_ended_subagents_cache_holds_the_agents_rest() {
        let _home = crate::testing::Home::new();
        let h = ended_on("sr-rest");
        let rest = |h: &Host| {
            let g = {
                let mut st = h.lock();
                h.arm_idle(&mut st);
                st.w.idle_gen
            };
            h.rest(g);
            h.lock().info.sleeping
        };
        assert!(!rest(&h), "slept with a cache to keep");
        assert!(h.lock().conn.is_some());
        // Let go: it sleeps.
        h.lock().sk.subs.clear();
        assert!(rest(&h));
    }

    /// An agent started again on the same conversation and login, by this
    /// host or another, goes on from where the last left off, with what is
    /// still warm.
    #[test]
    fn an_ended_subagent_is_kept_across_a_restart() {
        let _home = crate::testing::Home::new();
        let again = |id: &str, session: &str, login: &str| {
            let h = crate::server::tests::host(crate::Config {
                id: id.into(),
                kind: "fake".into(),
                session_id: session.into(),
                ..Default::default()
            });
            crate::server::tests::with_conn(&h, std::sync::Arc::new(Refreshes::default()));
            let mut st = h.lock();
            st.info.login = login.into();
            st.sk.on = true;
            h.sub_ended_back(&mut st);
            h.arm_sub_keep(&mut st);
            let got = st.sk.subs.get("agent-1").cloned();
            assert_eq!(st.sk.timer.is_some(), got.is_some());
            assert_eq!(st.sk.keeps(rush_core::time::now()), got.is_some());
            drop(st);
            got
        };
        let kept = |id: &str, ago: Ms| {
            let h = ended_on(id);
            let mut st = h.lock();
            let f = st.sk.subs.get_mut("agent-1").unwrap();
            f.last -= ago + 4 * MIN;
            f.refreshed = f.last + 4 * MIN;
            f.refreshes = 1;
            h.arm_sub_keep(&mut st);
            // Its process ended.
            st.conn = None;
            h.sub_gone(&mut st);
            assert!(st.sk.subs.is_empty() && st.sk.timer.is_none());
            h.arm_sub_keep(&mut st);
        };
        kept("sr-again", MIN);
        assert!(again("sr-again", "sid", "another").is_none());
        kept("sr-again", MIN);
        assert!(again("sr-again", "another", "me").is_none());
        kept("sr-again", MIN);
        let f = again("sr-again", "sid", "me").expect("followed on");
        assert_eq!((f.id.as_str(), f.refreshes, f.context), ("a1", 1, 100_500));
        assert!(f.ended > 0 && f.ttl == SHORT);
        kept("sr-late", 5 * MIN);
        assert!(again("sr-late", "sid", "me").is_none(), "it had lapsed");
        assert!(!dir("sr-late").join(FILE).exists());
    }

    /// The host asks its agent, says what came of it as an event, and the
    /// session stays as idle as it was: no turn, no message, no change to
    /// what's running.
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
            st.info.state = "idle".into();
            st.sk.on = true;
            let ev = event::Event::TaskStarted(subagent(false, ""));
            h.sub_task(&mut st, &ev);
            h.sub_message(&mut st, &said("agent-1", wrote(100_000), &[]));
            h.sub_task(&mut st, &event::Event::TaskDone(done("completed")));
            // Four and a half minutes later.
            let f = st.sk.subs.get_mut("agent-1").unwrap();
            assert!(f.ended > 0);
            f.last -= 4 * MIN + 30_000;
            (st.turn, st.info.to_json())
        };
        h.sub_keep();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while h.lock().sk.subs["agent-1"].refreshing {
            assert!(std::time::Instant::now() < deadline, "never came back");
            std::thread::yield_now();
        }
        assert_eq!(*c.asked.lock().unwrap(), [("a1".to_string(), true)]);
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
        assert_eq!((&v["how"], &v["ended"]), (&json!("fork"), &json!(true)));
        assert_eq!((&v["read"], &v["written"]), (&json!(100_000), &json!(500)));
    }
}
