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
//! It also notes how long each shell command took (took.json), for the
//! PreToolUse hook to run a known-long one in the background from the
//! start (rush-gate's gate_hook, rush_core::subkeep::ahead).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use rush_core::event::{self, PartKind};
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
                    self.finished(&o.call_id);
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
            if let Some(t) = &m.tokens {
                // As the main conversation's: any 5-minute write makes it
                // 5 minutes, the newest part lapsing first.
                if t.cache_write_5m > 0 {
                    f.ttl = subkeep_short();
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
                            at: now,
                            n: self.n,
                        },
                    );
                }
            }
            return ended;
        }
        for p in &m.parts {
            if p.kind == PartKind::ToolResult
                && let Some(o) = &p.output
                && let Some(c) = self.returned(&o.call_id)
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
        f.moved = false;
        f.why = None;
        f.let_said = false;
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
            let key = if e.subagent.is_empty() {
                &e.call_id
            } else {
                &e.subagent
            };
            self.ids.insert(e.id.clone(), key.clone());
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
        TaskEnd {
            sub: self.finished(&sub).then_some(sub),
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

    /// The agent ended: nothing of its is running.
    pub fn clear(&mut self) {
        self.subs.clear();
        self.ids.clear();
        self.calls.clear();
        self.tasks.clear();
        self.moving.clear();
        self.moved.clear();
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

    /// When the next look is due: a minute before the soonest cache of a
    /// subagent waiting on a call lapses; once that look found nothing to
    /// do, as it lapses. None when nothing waits.
    pub fn due(&self, now: Ms) -> Option<Ms> {
        if !self.on {
            return None;
        }
        self.subs
            .iter()
            .filter(|(k, f)| {
                f.ttl > 0 && f.last > 0 && !f.let_said && self.calls.values().any(|c| &c.sub == *k)
            })
            .map(|(_, f)| {
                let lapse = f.last + f.ttl;
                if f.why.is_some() {
                    lapse
                } else {
                    (lapse - rush_core::cachekeep::LEAD).max(now)
                }
            })
            .min()
    }

    /// Looks at every subagent waiting on a call at now: what to do for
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
            if f.let_said || f.last == 0 || f.ttl == 0 {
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
            };
            let mut step = subkeep::decide(&self.settings, &seen, now);
            let f = self.subs.get_mut(&k).expect("its key");
            match step {
                Step::Wait => continue,
                Step::Let(why) if now < f.last + f.ttl => {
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
            out.push(Decided {
                sub: k,
                step,
                calls,
                seen,
            });
        }
        out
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

/// A short cache's life, as rush_core::subcache counts it.
fn subkeep_short() -> Ms {
    rush_core::subcache::SHORT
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

    /// Arms the look at the subagents' caches for when the soonest is due.
    pub(super) fn arm_sub_keep(&self, st: &mut State) {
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
        let decided = st.sk.look(now);
        let conn = st.conn.clone();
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
                    });
                    self.event(&st, "subagent-cache-let", f);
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
}
