//! What the session has running, as the dock shows it under (or the
//! column beside) the conversation: its workflows and subagents at work
//! and those just done, then the shells and monitors no subagent runs,
//! each a block of its own. After Go's internal/ui/rushmode.go
//! (runningPreview :1281, keepRunPick :1251, subEffort :1231, paneDock's
//! panels :3488-3494) and jobs.go (jobWho :111, jobsPreview :358); and
//! the background view's session side: whether it's there and its tab
//! (rushmode.go views :49, tabStat :1469), its rows (jobs.go jobLines
//! :416, drawn by list_extras::jobs), its keys (jobKey :676-735: space,
//! → and d, from the dock too; x, b and ctrl+b are jobkeys.rs's) and
//! clicks (clickRef :5102-5122), and spawns.go (spawnJob :584,
//! jobKind :595).

use std::collections::HashMap;

use rush_convo::{Job, Session, Subagent};
use rush_core::adapter::Registry;
use rush_core::text::{Color, Line};
use rush_core::time::Ms;

use super::dock::{picked1, spread};
use super::paint::{dim, faint, plural};
use super::side::side_head;
use super::subname::{sub_mark, sub_name, sub_name_width, sub_tag, sub_word};
use super::subs::{DOCK_RUNS_SHOWN, DoneRun, Runs, jobs_of, loose_jobs};
use super::workflow::{DockFlow, dock_flows, flow_row, round_s, workflow_now, workflow_of};
use super::{conn, core, open_key};
use crate::frame::Out;
use crate::look::spin_of;
use crate::model::Model;
use crate::style::*;
use rush_ui_list_extras::jobs::{Dock, job_row, jobs_preview};

/// What runs, as this frame shows it: worked out once as the dock is
/// drawn, and read by the views panel after.
#[derive(Clone, Debug, Default)]
pub struct Shown {
    /// The session these are of, by its serial.
    pub serial: u64,
    /// Every run working, newest first.
    pub running: Vec<Subagent>,
    /// The running runs the dock shows (in the background).
    pub dock: Vec<Subagent>,
    pub flows: Vec<DockFlow>,
    pub done: Vec<DoneRun>,
    /// The dock's tasks no running run started, by id.
    pub loose: Vec<String>,
}

impl Shown {
    /// Whether there's anything to show.
    pub fn any(&self) -> bool {
        !self.dock.is_empty()
            || !self.done.is_empty()
            || !self.flows.is_empty()
            || !self.loose.is_empty()
    }
    /// Whether there are runs (not only tasks) to show.
    pub fn runs(&self) -> bool {
        !self.dock.is_empty() || !self.done.is_empty() || !self.flows.is_empty()
    }
}

/// Reads session key's runs when due, and works out what this frame
/// shows of them.
pub fn sync(m: &mut Model, key: &str) {
    super::subs::refresh(m, key);
    let now = m.now;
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
    let running = r.running(s, now);
    let dock = r.dock_subs(s, &running, now);
    let jobs = s.subagent_jobs();
    let live_of = |sa: &Subagent| r.state(s, sa, &jobs, now).1;
    let flows = dock_flows(r, s, &running, &live_of);
    let loose = loose_jobs(r, s, &running)
        .iter()
        .map(|j| j.id.clone())
        .collect();
    let done = r.done_shown().to_vec();
    r.shown = Shown {
        serial: s.serial(),
        running,
        dock,
        flows,
        done,
        loose,
    };
}

/// The picked run stays where it was: on the same run while it works,
/// and when it finishes, on whichever run now sits in its place
/// (keepRunPick). Returns the pick as it is now.
pub fn keep_run_pick(sel: &str, r: &mut Runs, run: &[Subagent], flows: &[DockFlow]) -> String {
    let Some(id) = sel.strip_prefix("run:") else {
        return sel.to_string();
    };
    if let Some(i) = run.iter().position(|sa| sa.id == id) {
        r.run_pick = i;
        return sel.to_string();
    }
    if r.done_shown().iter().any(|d| d.sa.id == id) {
        r.run_pick = 0; // the running rows show from the top
        return sel.to_string();
    }
    if flows.iter().any(|f| f.agents.iter().any(|sa| sa.id == id)) {
        return sel.to_string(); // under its workflow
    }
    match run.get(r.run_pick.min(run.len().saturating_sub(1))) {
        Some(sa) => format!("run:{}", sa.id),
        None => String::new(),
    }
}

/// Everything a running block is drawn from.
pub struct Ctx<'a> {
    pub s: &'a Session,
    pub r: &'a Runs,
    pub reg: &'a Registry,
    /// The session's own agent.
    pub kind: &'a str,
    pub sel: &'a str,
    pub focus: bool,
    pub tick: usize,
    pub now: Ms,
    /// Nothing typed and nothing queued: ↑ picks.
    pub idle_box: bool,
    /// How many messages wait for each run, by its id.
    pub queued: &'a dyn Fn(&str) -> usize,
    /// What rush did to keep a subagent's prompt cache, by the call that
    /// started it, as its host says (Info.sub_kept).
    pub cache_kept: &'a dyn Fn(&str) -> Option<String>,
    /// Every run and every one of its tasks drawn, not a few round the
    /// pick: the column beside a wide conversation, which scrolls
    /// (side.rs).
    pub whole: bool,
}

/// How many of a run's tasks the dock draws under it, kept round the one
/// picked; the rest are counted (Rust-only: Go drew them all, and a run
/// with a dozen shells pushed the rest of the dock off the screen).
pub const DOCK_JOBS_SHOWN: usize = 4;

impl Ctx<'_> {
    /// Some harnesses stream task progress before a transcript exists.
    fn progress(&self, sa: &Subagent) -> Option<&Job> {
        if let Some(id) = sa.id.strip_prefix(super::subs::JOB_SUB_PREFIX) {
            return self.s.job(id);
        }
        self.s
            .subagent_job(&sa.id, &sa.tool_use_id)
            .filter(|j| j.running() && (!j.summary.is_empty() || !j.last_tool.is_empty()))
    }

    /// f with how the dock draws its tasks.
    fn with_dock<T>(&self, f: impl FnOnce(&Dock) -> T) -> T {
        let out = |j: &Job| self.r.from_of(self.s, j, self.now).1;
        let who = |j: &Job| self.who(j);
        let flow = |j: &Job, t: usize| workflow_now(&workflow_of(self.r, j), t);
        let usage = |j: &Job| self.r.usage_of(j);
        f(&Dock {
            sel: self.sel,
            focus: self.focus,
            tick: self.tick,
            now: self.now,
            out: &out,
            who: &who,
            flow: &flow,
            usage: &usage,
        })
    }

    /// Whose a task is and where it runs, after its command: "→
    /// Explore(go-ports)" for a subagent's, "⎇ go-ports" for the
    /// session's own in another worktree; nothing for the session's own
    /// at home. Where is the worktree its command cds into, else its
    /// subagent's, when that isn't the session's own (jobWho).
    fn who(&self, j: &Job) -> Line {
        let owner = self.r.job_owner(j);
        let mut wt = rush_convo::text::worktree_in(&self.s.job_command(j)).to_string();
        if let Some(sa) = owner
            && wt.is_empty()
        {
            wt = self
                .r
                .stats
                .get(&sa.id)
                .map(|t| t.worktree.clone())
                .unwrap_or_default();
        }
        let cwd = if self.s.info.cwd.is_empty() {
            &self.s.cwd
        } else {
            &self.s.info.cwd
        };
        if wt == rush_convo::text::worktree_in(&format!("{cwd}/")) {
            wt.clear();
        }
        match owner {
            Some(sa) => {
                let mut l = line([plain("  "), faint("→ "), sp(sa.typ.clone(), BLUE)]);
                if !wt.is_empty() {
                    l.spans.extend([faint("("), dim(wt), faint(")")]);
                }
                l
            }
            None if !wt.is_empty() => line([plain("  "), faint("⎇ "), dim(wt)]),
            None => Line::new(),
        }
    }
}

/// The subagents still working, a heading and then a row each (a few
/// at a time, kept round the one picked): what it was asked, then what
/// it's doing now after what it just did; workflows first, each with its
/// agents under it; those just done ticked off last. With each row's
/// ref (runningPreview).
pub fn running_preview(
    c: &Ctx,
    run: &[Subagent],
    flows: &[DockFlow],
    done: &[DoneRun],
    run_pick: usize,
    w: usize,
) -> (Vec<Line>, Vec<String>) {
    let picked = c.sel.starts_with("run:");
    // The run the pick is on, or whose task it is on: the few runs drawn
    // are kept round it either way. Not Go's, which looked only for a run
    // picked: with a task of a run past the fifth picked the rows went
    // back to the first five, the pick out of sight, and came back at the
    // next ↑ onto its run, so going up through runs with shells of their
    // own the list jumped at every other row.
    let owner = c
        .sel
        .strip_prefix("job:")
        .and_then(|id| c.s.job(id))
        .and_then(|j| c.r.job_owner(j))
        .and_then(|o| run.iter().position(|sa| sa.id == o.id));
    let at = match owner {
        Some(i) => Some(i),
        // The pick can sit on a workflow's agent, not in run, its place
        // counted where run hasn't as many.
        None if picked => Some(run_pick),
        None => None,
    };
    let few = if c.whole { run.len() } else { DOCK_RUNS_SHOWN };
    let start = match at {
        Some(i) if i >= few => (i - few + 1).min(run.len().saturating_sub(few)),
        _ => 0,
    };
    let shown = &run[start.min(run.len())..run.len().min(start + few)];
    let on_run = run.iter().any(|sa| c.sel == format!("run:{}", sa.id));
    let mut hint = if picked && !on_run {
        keys(&[("space", "read what it did")])
    } else if picked {
        keys(&[("space", "see it in Subagents")])
    } else if let Some(j) = c.sel.strip_prefix("job:").and_then(|id| c.s.job(id)) {
        match c.r.job_owner(j) {
            Some(sa) if run.iter().any(|r| r.id == sa.id) => {
                rush_ui_list_extras::jobs::picked_hint(c.s, j)
            }
            _ => Line::new(),
        }
    } else if c.focus && c.idle_box {
        keys(&[("↑", "pick one to watch")])
    } else {
        Line::new()
    };
    let working = run.len() + flows.iter().map(|f| f.agents.len()).sum::<usize>();
    let how = if working == 0 {
        "all done".to_string()
    } else {
        format!("{working} working")
    };
    if c.sel.starts_with("wf:") || flows.iter().any(|f| c.sel == f.g.r#ref()) {
        hint = keys(&[("space", "its agents"), ("x", "stop")]);
    }
    hint.spans.push(plain("  "));
    let mut out = vec![spread(side_head("Subagents", line([dim(how)])), hint, w)];
    let mut refs = vec![String::new()];
    if start > 0 {
        out.push(line([dim(format!("  … {start} newer"))]));
        refs.push(String::new());
    }
    let run_row =
        |out: &mut Vec<Line>, refs: &mut Vec<String>, sa: &Subagent, i: usize, lead: &str| {
            let mut doing = Line::new();
            let mut trail = Line::new();
            let mut facts: Vec<String> = Vec::new();
            if let Some(st) = c.r.stats.get(&sa.id) {
                if !st.doing.is_empty() {
                    doing.spans.push(sp(st.doing.clone(), TEXT));
                    let el = c.now - st.since;
                    if st.since > 0 && el >= 5000 {
                        doing.spans.push(dim(format!(" {}", dur(round_s(el)))));
                    }
                } else {
                    doing.spans.push(dim("thinking…"));
                }
                for d in &st.did {
                    trail.spans.push(dim(format!("  ‹ {d}")));
                }
                if trail.spans.is_empty() && !st.last_words.is_empty() {
                    trail.spans.push(dim(format!("  ‹ {}", st.last_words)));
                }
                if let Some(k) = kept_note(c, sa) {
                    trail.spans.push(dim(format!("  ‹ {k}")));
                }
                if st.steps > 0 {
                    facts.push(plural(st.steps, "step"));
                }
                if st.first > 0 && c.now > st.first {
                    facts.push(dur(round_s(c.now - st.first)));
                }
                if !st.effort.is_empty() {
                    facts.push(format!("{} effort", st.effort));
                }
            } else if let Some(j) = c.progress(sa) {
                let activity = if !j.summary.is_empty() {
                    one_line(&j.summary)
                } else if !j.last_tool.is_empty() {
                    one_line(&j.last_tool)
                } else {
                    "working…".into()
                };
                doing.spans.push(sp(activity, TEXT));
                if j.tool_uses > 0 {
                    facts.push(plural(j.tool_uses as usize, "step"));
                }
                if j.start > 0 && c.now > j.start {
                    facts.push(dur(round_s(c.now - j.start)));
                }
            } else {
                match c.r.hosted_doing(&sa.id) {
                    Some(d) if !d.is_empty() => {
                        doing.spans.push(sp(d, TEXT));
                    }
                    Some(_) => doing.spans.push(dim("working…")),
                    None => doing.spans.push(dim("starting…")),
                }
            }
            let right = line([dim(facts.join(" · ")), plain("  ")]);
            let kind = sub_kind(c, sa);
            let tag = sub_tag(sa, c.r.stats.get(&sa.id), &kind, c.kind);
            let head = line([plain(lead), spin_of(c.reg, &kind, c.tick + i), plain(" ")]);
            let mut rest = Line::new();
            let q = (c.queued)(&sa.id);
            // Your messages waiting for it, said as that (Rust-only: Go
            // drew ✉ and a number).
            if q > 0 {
                rest.spans.push(plain(" "));
                rest.spans.push(sp(format!("✉{q} queued"), QUEUE));
            }
            rest.spans.push(plain("  "));
            rest.spans.push(sp("›", ORANGE));
            rest.spans.push(plain(" "));
            join(&mut rest, doing);
            join(&mut rest, trail);
            let name = |nw: usize| sub_name(sa, &tag, nw, TEXT);
            let queue_w = if q > 0 {
                rush_core::text::width(&format!(" ✉{q} queued"))
            } else {
                0
            };
            let natural = sub_name_width(sa, &tag);
            let mut top = run_line(head, &name, natural, rest, queue_w, right, w);
            if c.sel == format!("run:{}", sa.id) {
                top = picked1(top, w, c.focus);
            }
            out.push(top);
            refs.push(format!("run:{}", sa.id));
            // What it's running itself, hung under it: a few, kept round
            // the one picked, the rest counted.
            let jobs = jobs_of(c.r, c.s, &sa.id);
            let (from, to) = if c.whole || jobs.len() <= DOCK_JOBS_SHOWN {
                (0, jobs.len())
            } else {
                let at = jobs
                    .iter()
                    .position(|j| c.sel == format!("job:{}", j.id))
                    .unwrap_or(0);
                let from = (at + 1).saturating_sub(DOCK_JOBS_SHOWN);
                (from, from + DOCK_JOBS_SHOWN)
            };
            if from > 0 {
                out.push(line([dim(format!("{lead}  … {from} more above"))]));
                refs.push(String::new());
            }
            for (k, j) in jobs.iter().enumerate().take(to).skip(from) {
                out.push(
                    c.with_dock(|d| job_row(c.s, j, i + k, w, &format!("{lead}  "), false, d)),
                );
                refs.push(format!("job:{}", j.id));
            }
            if to < jobs.len() {
                out.push(line([dim(format!("{lead}  + {} more", jobs.len() - to))]));
                refs.push(String::new());
            }
        };
    // Workflows first, each with its agents working under it.
    for (i, f) in flows.iter().enumerate() {
        out.push(flow_row(&f.g, i, w, c.tick, c.now, c.sel, c.focus));
        refs.push(f.g.r#ref());
        for (k, sa) in f.agents.iter().enumerate() {
            run_row(&mut out, &mut refs, sa, i + k, "    ");
        }
    }
    for (i, sa) in shown.iter().enumerate() {
        run_row(&mut out, &mut refs, sa, i, "  ");
    }
    let rest = run.len().saturating_sub(start + shown.len());
    if rest > 0 {
        out.push(line([dim(format!("  + {rest} older"))]));
        refs.push(String::new());
    }
    // Those that finished lately, ticked off under the rest.
    let jobs = c.s.subagent_jobs();
    for d in done {
        let (st, _) = c.r.state(c.s, &d.sa, &jobs, c.now);
        let kind = sub_kind(c, &d.sa);
        let mut facts = Vec::new();
        if let Some(t) = c.r.stats.get(&d.sa.id) {
            if t.steps > 0 {
                facts.push(plural(t.steps, "step"));
            }
            if t.first > 0 && t.last > 0 {
                facts.push(dur(round_s(t.last - t.first)));
            }
        }
        facts.push(format!("{} ago", dur(round_s(c.now - d.at))));
        let tag = sub_tag(&d.sa, c.r.stats.get(&d.sa.id), &kind, c.kind);
        let head = line([
            plain("  "),
            sub_mark(c.reg, &kind, &st, false, 0),
            plain(" "),
        ]);
        let rest = line([plain("  "), sub_word(&st, false)]);
        let right = line([dim(facts.join(" · ")), plain("  ")]);
        let name = |nw: usize| sub_name(&d.sa, &tag, nw, SUB);
        let natural = sub_name_width(&d.sa, &tag);
        let word = rest.width();
        let mut row = run_line(head, &name, natural, rest, word, right, w);
        if c.sel == format!("run:{}", d.sa.id) {
            row = picked1(row, w, c.focus);
        }
        out.push(row);
        refs.push(format!("run:{}", d.sa.id));
    }
    (out, refs)
}

/// A run's row w wide: head (its lead and mark), its name laid out by
/// name in the cells given, natural being all it wants, then rest, and
/// its facts right. The name has the row before the facts: it's whole
/// where it fits, and the facts show only where they fit beside it, else
/// they go rather than both being cut; what's left of rest after the
/// name, keep cells of it kept (its ✉, its word), comes last
/// (runningPreview cut the name to half the row and the facts after;
/// Rust-only, as the column beside the conversation is narrow).
fn run_line(
    head: Line,
    name: &dyn Fn(usize) -> Line,
    natural: usize,
    rest: Line,
    keep: usize,
    right: Line,
    w: usize,
) -> Line {
    let room = w.saturating_sub(head.width() + keep);
    let nw = natural.min(room);
    let rw = right.width();
    let facts = rw > 0 && head.width() + nw + keep + 2 + rw <= w;
    let mut left = head;
    join(&mut left, name(nw));
    join(&mut left, rest);
    if facts {
        spread(rush_draw::truncate_line(&left, w - rw - 2, "…"), right, w)
    } else {
        fit(rush_draw::truncate_line(&left, w, "…"), w)
    }
}

/// The agent run sa is: a spawned one's own, else the session's
/// (subKind).
pub fn sub_kind(c: &Ctx, sa: &Subagent) -> String {
    sa.id
        .strip_prefix(crate::spawns::SPAWN_PREFIX)
        .and_then(|step| c.r.spawns.get(step))
        .map(|r| r.kind.clone())
        .filter(|k| !k.is_empty())
        .unwrap_or_else(|| c.kind.to_string())
}

/// The shells, monitors and other tasks no running subagent started, a
/// heading and a row each, with each row's ref (jobsPreview).
pub fn jobs_block(c: &Ctx, jobs: &[&Job], w: usize) -> (Vec<Line>, Vec<String>) {
    let fg = jobs.iter().any(|j| !j.background);
    let hint = if c.focus && fg {
        keys(&[("ctrl+b", "background"), ("↑", "pick")])
    } else if c.focus && c.idle_box {
        keys(&[("↑", "pick one to stop")])
    } else {
        Line::new()
    };
    c.with_dock(|d| jobs_preview(c.s, jobs, w, d, hint))
}

/// A block of the dock: its edge's colour, its rows w wide (the edge not
/// in them), and each row's ref.
pub struct Block {
    pub edge: Color,
    pub rows: Vec<Line>,
    pub refs: Vec<String>,
}

/// What rush did to keep subagent sa's prompt cache, as its host says.
fn kept_note(c: &Ctx, sa: &Subagent) -> Option<String> {
    if sa.tool_use_id.is_empty() {
        return None;
    }
    (c.cache_kept)(&sa.tool_use_id)
}

/// The dock's running blocks for session key, rows w wide: the
/// subagents' (blue-violet edge) and the loose tasks' (orange), unless
/// they show at the top of the views panel (paneDock :3488-3494).
pub fn blocks(m: &mut Model, key: &str, w: usize, in_panel: bool) -> Vec<Block> {
    blocks_as(m, key, w, in_panel, false)
}

/// blocks, whole for the column beside a wide conversation: every run
/// and every task of each (Ctx::whole).
pub fn blocks_as(m: &mut Model, key: &str, w: usize, in_panel: bool, whole: bool) -> Vec<Block> {
    if in_panel || super::views::view_name(m, key) != "conversation" {
        return Vec::new();
    }
    let (tick, now, focus) = (m.tick, m.now, true);
    let idle_box = conn(m, key).input.is_empty() && super::queue::queue_of(m, key).items.is_empty();
    let kind = super::agent(m, key)
        .map(|a| a.kind.as_str().to_string())
        .unwrap_or_default();
    let reg = m.reg.clone();
    // The pick, kept on the dock's running rows.
    let shown = conn(m, key).runs.shown.clone();
    let sel = m
        .session
        .as_ref()
        .map(|v| v.sel.clone())
        .unwrap_or_default();
    let sel = keep_run_pick(&sel, &mut conn(m, key).runs, &shown.dock, &shown.flows);
    if let Some(v) = m.session.as_mut()
        && v.sel != sel
        && v.sel.starts_with("run:")
    {
        v.sel = sel.clone();
    }
    let qs: std::collections::HashMap<String, usize> = core(m)
        .local_q
        .iter()
        .filter_map(|(k, q)| {
            k.strip_prefix(&format!("{key}\x00"))
                .map(|id| (id.to_string(), q.items.len()))
        })
        .collect();
    let queued = |id: &str| qs.get(id).copied().unwrap_or(0);
    let sub_kept = conn(m, key).info.sub_kept.clone();
    let cache_kept = |call: &str| sub_kept.get(call).cloned();
    let Model { session, kept, .. } = m;
    let Some(v) = session.as_ref().filter(|v| v.key == key) else {
        return Vec::new();
    };
    let r = &kept
        .get::<super::Core>()
        .conns
        .entry(key.to_string())
        .or_default()
        .runs;
    let c = Ctx {
        s: &v.sess,
        r,
        reg: &reg,
        kind: &kind,
        sel: &sel,
        focus,
        tick,
        now,
        idle_box,
        queued: &queued,
        cache_kept: &cache_kept,
        whole,
    };
    let mut out = Vec::new();
    if shown.runs() {
        let (rows, refs) =
            running_preview(&c, &shown.dock, &shown.flows, &shown.done, r.run_pick, w);
        out.push(Block {
            edge: QUEUE,
            rows,
            refs,
        });
    }
    let jobs: Vec<&Job> = shown.loose.iter().filter_map(|id| v.sess.job(id)).collect();
    if !jobs.is_empty() {
        let (rows, refs) = jobs_block(&c, &jobs, w);
        out.push(Block {
            edge: ORANGE,
            rows,
            refs,
        });
    }
    out
}

/// Whether session key has runs or tasks the dock would show.
pub fn any(m: &mut Model, key: &str) -> bool {
    conn(m, key).runs.shown.any()
}

/// The open session's key, when its runs are what's on screen.
pub fn open(m: &Model) -> Option<String> {
    open_key(m)
}

/// Whether task j is a spawned agent's shell, once that agent is found:
/// it's a subagent then (spawnJob, spawns.go:584).
pub fn spawn_job(r: &Runs, j: &Job) -> bool {
    r.spawns
        .values()
        .any(|sp| sp.step == j.tool_use_id && !sp.path.is_empty())
}

/// What task j is as the pane shows it: a found spawned agent's shell is
/// a subagent (jobKind, spawns.go:595).
pub fn job_kind<'a>(r: Option<&Runs>, s: &'a Session, j: &Job) -> &'a str {
    if r.is_some_and(|r| spawn_job(r, j)) {
        return "subagent";
    }
    s.job_kind(j)
}

/// The background tasks of session key but subagents, as job_kind says:
/// with any the background view is there (views, rushmode.go:49), and
/// its tab counts those running (tabStat, rushmode.go:1469).
fn bg_tasks(m: &Model, key: &str) -> Vec<bool> {
    let Some(v) = m.session.as_ref().filter(|v| v.key == key) else {
        return Vec::new();
    };
    let r = super::subview::runs_of(m, key);
    v.sess
        .jobs()
        .iter()
        .filter(|j| j.background && job_kind(r, &v.sess, j) != "subagent")
        .map(|j| j.running())
        .collect()
}

/// Whether session key has run anything in the background but subagents:
/// the background view is there then.
pub fn has_background(m: &Model, key: &str) -> bool {
    !bg_tasks(m, key).is_empty()
}

/// The rows under the step that started each of session key's
/// background commands and monitors, by its call, w wide: the block the
/// background view drew for it (rush_ui_list_extras's task_rows), opened
/// while its step's output is (the step's live fold, which reads the
/// processes under it too, subs.rs's bg_open), its launch script while d
/// has opened that. Rust-only: Go drew it in the background view
/// (jobLines, jobs.go:416-671).
pub fn task_rows(m: &mut Model, key: &str, w: usize) -> HashMap<String, Vec<Line>> {
    let (tick, now) = (m.tick, m.now);
    let kind = super::agent(m, key)
        .map(|a| a.kind.as_str().to_string())
        .unwrap_or_default();
    let reg = m.reg.clone();
    let open = conn(m, key).vs.open.clone();
    let Model { session, kept, .. } = m;
    let Some(v) = session.as_ref().filter(|v| v.key == key) else {
        return HashMap::new();
    };
    let r = &kept
        .get::<super::Core>()
        .conns
        .entry(key.to_string())
        .or_default()
        .runs;
    let s = &v.sess;
    // A step's output opened: its task's whole block.
    let opened: Vec<String> =
        v.o.open
            .iter()
            .filter(|(_, on)| **on)
            .filter_map(|(r, _)| r.strip_suffix(":live"))
            .filter_map(|r| r.split_once(":s:").map(|(_, c)| c.to_string()))
            .collect();
    let no_queue = |_: &str| 0;
    let no_kept = |_: &str| None;
    let ctx = Ctx {
        s,
        r,
        reg: &reg,
        kind: &kind,
        sel: "",
        focus: true,
        tick,
        now,
        idle_box: false,
        queued: &no_queue,
        cache_kept: &no_kept,
        whole: false,
    };
    let is_open = |rf: &str| {
        if let Some(id) = rf.strip_prefix("job:") {
            return s.job(id).is_some_and(|j| opened.contains(&j.tool_use_id));
        }
        open.get(rf).copied().unwrap_or(false)
    };
    let spawned = |j: &Job| spawn_job(r, j);
    let out = |j: &Job| r.from_of(s, j, now);
    let own = |j: &Job| r.job_output(j);
    let tailed = |p: &str| r.outs.get(p);
    let writes = |j: &Job| r.writes_of(j).to_vec();
    let usage = |j: &Job| r.usage_of(j);
    let procs = |j: &Job| r.procs.trees.get(&j.id).map(Vec::as_slice);
    let part = |j: &Job| s.running_part(&j.tool_use_id);
    let cwd = if s.info.cwd.is_empty() {
        s.cwd.clone()
    } else {
        s.info.cwd.clone()
    };
    let shown = |p: &str| shown_path(p, &cwd);
    let who = |j: &Job| ctx.who(j);
    let flow = |_: &Job, _: bool| -> rush_ui_list_extras::jobs::Rows { (Vec::new(), Vec::new()) };
    let mut o = v.o.clone();
    o.width = w;
    let details = |j: &Job| {
        rush_convo::render::job_lines(s, j, &o, 6)
            .into_iter()
            .map(|l| l.line)
            .collect()
    };
    let b = rush_ui_list_extras::jobs::Bg {
        w,
        now,
        tick,
        sel: "",
        focused: false,
        hover: "",
        open: &is_open,
        spawned: &spawned,
        out: &out,
        own: &own,
        tailed: &tailed,
        writes: &writes,
        usage: &usage,
        procs: &procs,
        part: &part,
        shown: &shown,
        cwd: &cwd,
        who: &who,
        flow: &flow,
        details: &details,
        memo: Some(&r.job_rows),
    };
    let mut got = HashMap::new();
    for j in s.jobs() {
        if j.tool_use_id.is_empty() || !is_bg_step(s, j) {
            continue;
        }
        let rows = rush_ui_list_extras::jobs::task_rows(s, &b, j);
        got.insert(j.tool_use_id.clone(), rows);
    }
    got
}

/// Whether task j's rows go under its step: a monitor, which always runs
/// beside the turn, or a command once it's sent to the background (a
/// foreground one's output is its step's own).
pub fn is_bg_step(s: &Session, j: &Job) -> bool {
    match s.job_kind(j) {
        "monitor" => true,
        "shell" => j.background,
        _ => false,
    }
}

/// A path as a task's rows name it: from the agent's folder when it's in
/// it, else with ~ for the home folder (shownPath).
pub fn shown_path(p: &str, cwd: &str) -> String {
    if !cwd.is_empty()
        && let Some(rel) = p.strip_prefix(&format!("{}/", cwd.trim_end_matches('/')))
    {
        return rel.to_string();
    }
    tildify(p)
}

/// The keys on a task picked in the dock or the column, with the box
/// empty, before the box types them (paneKey's jobKey, jobs.go:676).
pub fn bg_key(m: &mut Model, k: &crate::frame::Press) -> Out {
    let Some(key) = open_key(m) else {
        return Out::Pass;
    };
    if m.confirm.is_some() || m.sheet.is_some() || m.on_place() {
        return Out::Pass;
    }
    let empty = conn(m, &key).input.is_empty();
    dock_key(m, &key, &k.s, empty)
}

/// d, space or → on a task picked in the dock: its step in the
/// conversation, opened where it is with the end of what it writes under
/// it; d with its launch script too. A workflow opens beside the
/// conversation (jobKey :707-735; Rust-only: Go showed the task in the
/// background view).
fn dock_key(m: &mut Model, key: &str, s: &str, empty: bool) -> Out {
    let sel = m
        .session
        .as_ref()
        .map(|v| v.sel.clone())
        .unwrap_or_default();
    // d on a background task's step: its launch script under it, the
    // step's output opened with it.
    if s == "d"
        && empty
        && let Some((_, call)) = sel.split_once(":s:")
        && let Some(id) = m.session.as_ref().and_then(|v| {
            v.sess
                .jobs()
                .iter()
                .find(|j| j.tool_use_id == call && is_bg_step(&v.sess, j))
                .map(|j| j.id.clone())
        })
    {
        if !has_details(m, key, &id) {
            m.flash("this task did not report a launch command or process details");
            return Out::Draw;
        }
        let c = conn(m, key);
        let d = format!("job-details:{id}");
        let was = c.vs.open.get(&d).copied().unwrap_or(false);
        c.vs.open.insert(d, !was);
        if let Some(v) = m.session.as_mut() {
            v.o.open.insert(format!("{sel}:live"), true);
        }
        return Out::Draw;
    }
    let Some(id) = sel.strip_prefix("job:").map(str::to_string) else {
        return Out::Pass;
    };
    let Some(kind) = m
        .session
        .as_ref()
        .and_then(|v| v.sess.job(&id).map(|j| v.sess.job_kind(j)))
    else {
        return Out::Pass;
    };
    match s {
        "d" if empty => {
            if !has_details(m, key, &id) {
                m.flash("this task did not report a launch command or process details");
                return Out::Draw;
            }
            let c = conn(m, key);
            let d = format!("job-details:{id}");
            let was = c.vs.open.get(&d).copied().unwrap_or(false);
            c.vs.open.insert(d, !was);
            c.vs.open.insert(sel.clone(), true);
            Out::Draw
        }
        "space" | " " | "right" if kind == "workflow" => {
            super::subview::open_workflow(m, key, &sel);
            Out::Draw
        }
        "space" | " " | "right" => {
            if open_task(m, key, &id) {
                return Out::Draw;
            }
            // A task no step of the conversation started: its rows in the
            // dock open in place.
            let c = conn(m, key);
            let was = c.vs.open.get(&sel).copied().unwrap_or(false);
            c.vs.open.insert(sel, s == "right" || !was);
            Out::Draw
        }
        _ => Out::Pass,
    }
}

/// Task id's step, opened in the conversation where it is (its turn too),
/// in view and picked: the step shows the end of what the task writes
/// while it runs, and all of it when opened (rush_convo's bg_rows).
/// Whether the conversation has the step.
pub fn open_task(m: &mut Model, key: &str, id: &str) -> bool {
    let call = m
        .session
        .as_ref()
        .filter(|v| v.key == key)
        .and_then(|v| v.sess.job(id).map(|j| j.tool_use_id.clone()))
        .filter(|c| !c.is_empty());
    let Some(call) = call else {
        return false;
    };
    if !super::presets::reveal_step(m, &call) {
        return false;
    }
    if let Some(v) = m.session.as_mut() {
        let r = format!("{}:live", v.sel);
        v.o.open.insert(r, true);
    }
    true
}

/// A woken turn's notice r ("t7:woke"), taken: the step whose background
/// task woke it, opened where it is with what the task wrote. Whether r
/// was one with a step to go to.
pub fn open_woke(m: &mut Model, key: &str, r: &str) -> bool {
    let Some(n) = r
        .strip_suffix(":woke")
        .and_then(|t| t.strip_prefix('t'))
        .and_then(|n| n.parse::<u32>().ok())
    else {
        return false;
    };
    let call = m
        .session
        .as_ref()
        .filter(|v| v.key == key)
        .and_then(|v| v.sess.turns.iter().find(|t| t.n == n))
        .map(|t| t.woke_call.clone())
        .filter(|c| !c.is_empty());
    let Some(call) = call else {
        return false;
    };
    if !super::presets::reveal_step(m, &call) {
        return false;
    }
    if let Some(v) = m.session.as_mut() {
        let r = format!("{}:live", v.sel);
        v.o.open.insert(r, true);
    }
    true
}

/// The dock's monitors' row taken: its monitors opened under it, the row
/// picked (Rust-only).
pub fn open_monitors(m: &mut Model, key: &str) {
    use rush_ui_list_extras::jobs::MONITORS_REF;
    let c = conn(m, key);
    let was = c.vs.open.get(MONITORS_REF).copied().unwrap_or(false);
    c.vs.open.insert(MONITORS_REF.into(), !was);
    if let Some(v) = m.session.as_mut() {
        v.sel = MONITORS_REF.into();
    }
}

/// Whether task id has a launch command or a process to show (jobKey's
/// d: JobCommand, jobPID).
fn has_details(m: &mut Model, key: &str, id: &str) -> bool {
    let cmd = m.session.as_ref().is_some_and(|v| {
        v.sess
            .job(id)
            .is_some_and(|j| !v.sess.job_command(j).is_empty())
    });
    cmd || conn(m, key).runs.procs.pids.contains_key(id)
}
