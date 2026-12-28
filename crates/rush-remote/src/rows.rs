//! The session list as the iPhone app draws it: a slim row a session, with
//! what the terminal's list works out for its own (what waits on you, work
//! left in the background, put away), and none it leaves out: agents you
//! hid, and runs another session spawned once they've been over a minute.
//! Every session ever started stays on disk, most of them such runs, and
//! a list of them all is no list.
//!
//! After rush-fleet's loader.rs (hidden, done), spawn.rs (a finished run
//! stays a minute) and predicates.rs (what waits on you). Rust-only.

use std::borrow::Borrow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use rush_host::Info;
use rush_state::Time;
use serde::Serialize;

/// How long a spawned run stays listed once it's over, as the terminal's
/// list keeps it.
const RUN_STAYS_MS: i64 = 60_000;

/// How long after it finished a session you haven't looked at is listed as
/// finished, as the terminal's list has it.
const FINISHED_FOR_MS: i64 = 24 * 3_600_000;

/// Whether background task t is work info's session is at: a shell or a
/// monitor an earlier turn left running half an hour ago isn't, as
/// rush-fleet's HostInfo::left_running has it.
fn counts(info: &Info, t: &rush_host::Task, now_ms: i64) -> bool {
    let left = info.state == "idle"
        && !info.turn_began.is_zero()
        && !t.started_at.is_zero()
        && t.started_at < info.turn_began
        && now_ms - t.started_at.to_ms() >= rush_host::longtask::LONG_TASK_AFTER.as_millis() as i64
        && matches!(t.kind.as_str(), "local_bash" | "monitor_mcp" | "monitor_ws");
    !left
}

/// Whether info's agent was just handed a finished task's notice and is on
/// the turn that takes it up, which its host calls working only once the
/// model's first message is back.
fn waking(info: &Info, now_ms: i64) -> bool {
    info.state == "idle"
        && !info.waking.is_zero()
        && info.waking >= info.idle_since
        && now_ms - info.waking.to_ms() < rush_host::UNANSWERED_FOR.as_millis() as i64
}

/// Whether info's host runs. A saved pid can be another process's by now:
/// one that began after the host did isn't it. A session attached from
/// another machine has its attach's pid, which began when it likes.
pub fn up(info: &Info) -> bool {
    if !info.remote.is_empty() {
        return rush_host::alive(info.host_pid);
    }
    // The tests' hosts are this very process.
    (cfg!(test) && info.host_pid == std::process::id() as i64) || rush_host::running(info)
}

/// What you've set on sessions in the terminal's list, by session id.
#[derive(Debug, Default)]
pub struct Marks {
    hidden: HashSet<String>,
    done: HashSet<String>,
    /// When you last looked at each.
    seen: HashMap<String, i64>,
}

impl Marks {
    /// Whether you hid session id.
    pub fn hid(&self, id: &str) -> bool {
        self.hidden.contains(id)
    }

    fn of(o: &rush_state::Overlay) -> Marks {
        // A rush session's key is "<profile>/a:<id>".
        fn id(k: &str) -> Option<String> {
            Some(k.rsplit_once("/a:")?.1.to_string())
        }
        let ids = |m: &BTreeMap<String, Time>| m.keys().filter_map(|k| id(k)).collect();
        let mut seen = HashMap::new();
        for (k, t) in &o.seen {
            // Moved to another profile, it's under both: the later look.
            if let Some(id) = id(k) {
                let at = seen.entry(id).or_insert(0);
                *at = t.to_ms().max(*at);
            }
        }
        Marks {
            hidden: ids(&o.hidden),
            done: ids(&o.done),
            seen,
        }
    }
}

/// What the phone can change about a session in the list: these change
/// rush's own state.json, not the session, so its host needn't run.
pub const MARK_OPS: [&str; 4] = ["seen", "unseen", "done", "undone"];

/// Marks info's session op, one of MARK_OPS, in state.json: under the key the
/// terminal's list has it by, and taken from any other it was under.
pub fn mark(info: &Info, op: &str) -> std::io::Result<()> {
    let tail = format!("/a:{}", info.id);
    let key = rush_state::key(&info.account, &format!("a:{}", info.id));
    rush_state::store::change_overlay(|o| {
        let m = match op {
            "seen" | "unseen" => &mut o.seen,
            "done" | "undone" => &mut o.done,
            _ => return false,
        };
        let n = m.len();
        m.retain(|k, _| !k.ends_with(&tail));
        let had = m.len() != n;
        if matches!(op, "seen" | "done") {
            m.insert(key, Time::now());
            return true;
        }
        had
    })
}

/// state.json's marks as last read, and the file's time and size then.
type Read = (Option<SystemTime>, u64, Arc<Marks>);
static MARKS: Mutex<Option<Read>> = Mutex::new(None);

/// The marks as they are now, read again only when state.json changed.
pub fn marks() -> Arc<Marks> {
    let p = rush_state::dir().join("state.json");
    let mut last = MARKS.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(st) = std::fs::metadata(&p) else {
        *last = None;
        return Arc::default();
    };
    let (m, n) = (st.modified().ok(), st.len());
    if let Some((lm, ln, marks)) = last.as_ref()
        && *lm == m
        && *ln == n
    {
        return marks.clone();
    }
    let read = std::fs::read(&p)
        .ok()
        .and_then(|b| serde_json::from_slice::<rush_state::Overlay>(&b).ok());
    let marks = match (read, last.as_ref()) {
        (Some(o), _) => Arc::new(Marks::of(&o)),
        // Unreadable, say half written: what it last said.
        (None, Some(l)) => l.2.clone(),
        (None, None) => Arc::default(),
    };
    *last = Some((m, n, marks.clone()));
    marks
}

/// One session in the iPhone app's list.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub id: String,
    pub session_id: String,
    pub name: String,
    pub cwd: String,
    pub kind: String,
    pub account: String,
    pub model: String,
    pub effort: String,
    pub state: String,
    pub detail: String,
    /// What it waits on you for; "" when it doesn't.
    pub needs: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
    pub cost_usd: f64,
    pub updated_at: Time,
    pub alive: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sleeping: bool,
    /// Put away in the terminal's list, or retired: kept with the past.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub done: bool,
    /// It finished within the day, and you haven't looked at it since.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub finished: bool,
    /// How many of the runs below it, however deep, are at work.
    #[serde(skip_serializing_if = "is_zero")]
    pub working_runs: usize,
    /// The run below it that asks you what `needs` says; "" when it's the
    /// session itself.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub asking: String,
    /// The session that spawned it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub parent: String,
    /// The machine it's attached from, whose own list has it too.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub remote: String,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// The session that info is a run of; "" for one of your own, one started
/// from another's shell included, as the terminal has it.
fn parent(info: &Info) -> &str {
    let m = |k: &str| info.meta.get(k).map(String::as_str);
    rush_core::agent::subagent_of(m("spawnedBy"), m("startedFrom")).unwrap_or_default()
}

/// The list: a row each of infos but those it leaves out. A run whose own
/// parent isn't listed is under the nearest one above that is, and one
/// below a session you hid is hidden with it.
pub fn list<I: Borrow<Info>>(
    infos: &[I],
    up: impl Fn(&Info) -> bool,
    marks: &Marks,
    now_ms: i64,
) -> Vec<Row> {
    let over: HashMap<&str, &str> = infos
        .iter()
        .map(|i| (i.borrow().id.as_str(), parent(i.borrow())))
        .collect();
    let mut rows: Vec<Row> = infos
        .iter()
        .filter_map(|i| row(i.borrow(), up(i.borrow()), marks, now_ms))
        .collect();
    let listed: HashSet<String> = rows.iter().map(|r| r.id.clone()).collect();
    rows.retain_mut(|r| {
        let (mut at, mut found) = (over.get(r.id.as_str()).copied().unwrap_or(""), "");
        let mut seen = HashSet::new();
        while !at.is_empty() && seen.insert(at) {
            if marks.hidden.contains(at) {
                return false;
            }
            if found.is_empty() && at != r.id && listed.contains(at) {
                found = at;
            }
            at = over.get(at).copied().unwrap_or("");
        }
        r.parent = found.to_string();
        true
    });
    roll_up(&mut rows);
    rows
}

/// Tells each session what the runs below it, however deep, are doing: one
/// between turns while its runs work is working, not finished, and one
/// whose run asks you something asks it for the run. As the terminal's
/// list has it (rush-fleet's spawn.rs).
fn roll_up(rows: &mut [Row]) {
    let at: HashMap<String, usize> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| (r.id.clone(), i))
        .collect();
    // What each was before any run's was added to it.
    let own: Vec<(bool, bool)> = rows
        .iter()
        .map(|r| (r.state == "blocked", r.at_work()))
        .collect();
    for (i, &(asks, works)) in own.iter().enumerate() {
        if !asks && !works {
            continue;
        }
        let (name, needs, id) = (
            rows[i].name.clone(),
            rows[i].needs.clone(),
            rows[i].id.clone(),
        );
        let mut seen = HashSet::from([i]);
        let mut j = i;
        while let Some(&p) = at.get(&rows[j].parent)
            && seen.insert(p)
        {
            j = p;
            let r = &mut rows[p];
            r.working_runs += 1;
            r.finished = false;
            if asks && r.needs.is_empty() {
                r.state = "blocked".into();
                r.needs = if name.is_empty() {
                    format!("a subagent asks: {needs}")
                } else {
                    format!("{name} asks: {needs}")
                };
                r.asking.clone_from(&id);
            }
        }
    }
    for r in rows.iter_mut().filter(|r| r.working_runs > 0) {
        if r.state != "blocked" && !r.at_work() {
            let n = r.working_runs;
            r.state = "working".into();
            r.detail = format!("{n} subagent{} working", if n == 1 { "" } else { "s" });
        }
    }
}

impl Row {
    fn at_work(&self) -> bool {
        matches!(self.state.as_str(), "working" | "starting")
    }
}

/// The row for info; None when the list leaves it out.
fn row(info: &Info, alive: bool, marks: &Marks, now_ms: i64) -> Option<Row> {
    if marks.hidden.contains(&info.id) {
        return None;
    }
    let at_work =
        alive && (matches!(info.state.as_str(), "working" | "starting") || waking(info, now_ms));
    let done = marks.done.contains(&info.id) || info.emeritus == "retired";
    let failed = !at_work && (info.lost || !info.error.is_empty());
    let parent = parent(info).to_string();
    // Decisions a run ended on are its answer to the session that started
    // it, which has them already: not yours.
    let needs = if done {
        String::new()
    } else if alive && !info.needs.is_empty() {
        info.needs.clone()
    } else if info.decisions.is_some() && parent.is_empty() {
        // At work too: woken by a task's news, its card is still open.
        "a decision".into()
    } else if alive && info.limit.as_ref().is_some_and(|l| l.ask) {
        "continue when the limit resets?".into()
    } else if alive && !info.queue_stuck.is_zero() {
        "its queue is stuck".into()
    } else {
        String::new()
    };
    let background: Vec<_> = info
        .background
        .iter()
        .filter(|t| alive && counts(info, t, now_ms))
        .collect();
    let busy = !background.is_empty();
    // When it finished, not when its host last wrote: a restart while it
    // waits, or its spend counted, isn't news of it.
    let updated_at = if at_work || info.idle_since.is_zero() {
        info.updated_at
    } else {
        info.idle_since
    };
    if !parent.is_empty()
        && !at_work
        && !busy
        && needs.is_empty()
        && now_ms - updated_at.to_ms() > RUN_STAYS_MS
    {
        return None;
    }
    let (state, detail) = if !needs.is_empty() {
        ("blocked", info.detail.clone())
    } else if busy && !at_work {
        let n = background.len();
        let detail = match background.first() {
            Some(t) if n == 1 && !t.label.is_empty() => format!("in the background: {}", t.label),
            _ => format!("{n} running in the background"),
        };
        ("working", detail)
    } else if failed {
        // Why, in its own words: "sign-in ran out" is something to act on.
        let why = info.error.lines().next().unwrap_or_default().trim();
        let why = if why.is_empty() {
            "stopped with an error"
        } else {
            why
        };
        ("idle", why.to_owned())
    } else if at_work && info.state == "idle" {
        ("working", info.detail.clone())
    } else {
        (info.state.as_str(), info.detail.clone())
    };
    let looked = marks.seen.get(&info.id).copied().unwrap_or(0);
    let finished = needs.is_empty()
        && !matches!(state, "working" | "starting" | "stopped")
        && !done
        && parent.is_empty()
        // Before its first turn a new session has finished nothing, and
        // one left to carry on by itself isn't waiting to be read.
        && !info.idle_since.is_zero()
        && !info.away.as_ref().is_some_and(rush_host::Away::on)
        && looked < updated_at.to_ms()
        && now_ms - updated_at.to_ms() < FINISHED_FOR_MS;
    Some(Row {
        finished,
        id: info.id.clone(),
        session_id: info.session_id.clone(),
        name: info.name.clone(),
        cwd: info.cwd.clone(),
        kind: info.kind.clone(),
        account: info.account.clone(),
        model: info.model.clone(),
        effort: info.effort.clone(),
        state: state.into(),
        detail: detail.chars().take(160).collect(),
        needs,
        failed,
        cost_usd: info.cost_usd,
        updated_at,
        alive,
        sleeping: info.sleeping,
        done,
        parent,
        remote: info.remote.clone(),
        ..Row::default()
    })
}

/// What a client has been sent, to send only what's changed since.
#[derive(Default)]
pub struct Sent {
    rows: HashMap<String, Row>,
    begun: bool,
}

impl Sent {
    /// The message that brings a client up to rows: {"rows":[…]} at first,
    /// then {"changed":[…],"gone":[ids]}; None when nothing has changed.
    pub fn next(&mut self, rows: Vec<Row>) -> Option<Vec<u8>> {
        #[derive(Serialize)]
        struct All<'a> {
            rows: &'a [Row],
        }
        #[derive(Serialize)]
        struct Some_<'a> {
            changed: Vec<&'a Row>,
            gone: Vec<String>,
        }
        let out = if self.begun {
            let changed: Vec<&Row> = rows
                .iter()
                .filter(|r| self.rows.get(&r.id) != Some(r))
                .collect();
            let ids: HashSet<&str> = rows.iter().map(|r| r.id.as_str()).collect();
            let gone: Vec<String> = self
                .rows
                .keys()
                .filter(|id| !ids.contains(id.as_str()))
                .cloned()
                .collect();
            if changed.is_empty() && gone.is_empty() {
                return None;
            }
            serde_json::to_vec(&Some_ { changed, gone })
        } else {
            serde_json::to_vec(&All { rows: &rows })
        };
        self.begun = true;
        self.rows = rows.into_iter().map(|r| (r.id.clone(), r)).collect();
        out.ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 10_000_000;

    fn info(id: &str, f: impl FnOnce(&mut Info)) -> Info {
        let mut i = Info {
            id: id.into(),
            state: "idle".into(),
            updated_at: Time::from_ms(NOW),
            ..Info::default()
        };
        f(&mut i);
        i
    }

    #[test]
    fn rows_say_what_a_session_is_doing() {
        let marks = Marks {
            hidden: ["hid".to_string()].into(),
            done: ["away".to_string()].into(),
            ..Marks::default()
        };
        let child = |i: &mut Info| {
            i.meta.insert("spawnedBy".into(), "p".into());
        };
        let old = Time::from_ms(NOW - RUN_STAYS_MS - 1);
        // Its info, alive; its state and needs, None when it's left out.
        type Case = (
            &'static str,
            Info,
            bool,
            Option<(&'static str, &'static str)>,
        );
        let cases: Vec<Case> = vec![
            ("idle", info("a", |_| {}), true, Some(("idle", ""))),
            ("hidden", info("hid", |_| {}), true, None),
            (
                "an old session stays",
                info("a", |i| i.updated_at = old),
                false,
                Some(("idle", "")),
            ),
            (
                "a run just over",
                info("a", child),
                false,
                Some(("idle", "")),
            ),
            (
                "a run long over",
                info("a", |i| {
                    child(i);
                    i.updated_at = old;
                }),
                false,
                None,
            ),
            (
                "a run left at work by a host that died",
                info("a", |i| {
                    child(i);
                    i.state = "working".into();
                    i.updated_at = old;
                }),
                false,
                None,
            ),
            (
                "a run still at work",
                info("a", |i| {
                    child(i);
                    i.state = "working".into();
                    i.updated_at = old;
                }),
                true,
                Some(("working", "")),
            ),
            (
                "a run that waits on you",
                info("a", |i| {
                    child(i);
                    i.state = "blocked".into();
                    i.needs = "approval".into();
                    i.updated_at = old;
                }),
                true,
                Some(("blocked", "approval")),
            ),
            (
                "a run that ended on decisions",
                info("a", |i| {
                    child(i);
                    i.decisions = Some(Default::default());
                }),
                true,
                Some(("idle", "")),
            ),
            (
                "one that ended on decisions a while ago",
                info("a", |i| {
                    child(i);
                    i.decisions = Some(Default::default());
                    i.updated_at = old;
                }),
                true,
                None,
            ),
            (
                "a session of yours started from another",
                info("a", |i| {
                    child(i);
                    i.meta.insert("startedFrom".into(), "p".into());
                    i.updated_at = old;
                }),
                false,
                Some(("idle", "")),
            ),
            (
                "decisions, asleep",
                info("a", |i| i.decisions = Some(Default::default())),
                false,
                Some(("blocked", "a decision")),
            ),
            (
                "decisions, put away",
                info("away", |i| i.decisions = Some(Default::default())),
                false,
                Some(("idle", "")),
            ),
            (
                "work in the background",
                info("a", |i| i.background = vec![Default::default()]),
                true,
                Some(("working", "")),
            ),
            (
                "a stuck queue",
                info("a", |i| {
                    i.state = "working".into();
                    i.queue_stuck = Time::from_ms(1);
                }),
                true,
                Some(("blocked", "its queue is stuck")),
            ),
        ];
        for (name, i, alive, want) in cases {
            let got = row(&i, alive, &marks, NOW);
            assert_eq!(
                got.as_ref().map(|r| (r.state.as_str(), r.needs.as_str())),
                want,
                "{name}"
            );
        }
        assert!(row(&info("away", |_| {}), true, &marks, NOW).unwrap().done);
    }

    /// A command left running: when it began.
    fn shell(at: i64) -> rush_host::Task {
        rush_host::Task {
            kind: "local_bash".into(),
            label: "npm run dev".into(),
            started_at: Time::from_ms(at),
            ..Default::default()
        }
    }

    #[test]
    fn a_finish_is_news_until_you_look_or_a_day_has_passed() {
        const DAY: i64 = 24 * 3_600_000;
        let now = 10 * DAY;
        let ended = |at: i64, f: fn(&mut Info)| {
            info("a", |i| {
                i.idle_since = Time::from_ms(at);
                // Its file is written again long after.
                i.updated_at = Time::from_ms(now);
                f(i);
            })
        };
        let seen = |at: i64| Marks {
            seen: [("a".to_string(), at)].into(),
            ..Marks::default()
        };
        let at = now - 3_600_000;
        let cases = [
            ("just ended", ended(at, |_| {}), Marks::default(), true),
            ("looked at since", ended(at, |_| {}), seen(at + 1), false),
            ("looked at before", ended(at, |_| {}), seen(at - 1), true),
            (
                "yesterday's",
                ended(now - DAY - 1, |_| {}),
                Marks::default(),
                false,
            ),
            (
                "no turn yet",
                ended(0, |i| i.idle_since = Time::default()),
                Marks::default(),
                false,
            ),
            (
                "at work",
                ended(at, |i| i.state = "working".into()),
                Marks::default(),
                false,
            ),
            (
                "asks you",
                ended(at, |i| i.needs = "approval".into()),
                Marks::default(),
                false,
            ),
            (
                "another session's run",
                ended(now - 1, |i| {
                    i.meta.insert("spawnedBy".into(), "p".into());
                }),
                Marks::default(),
                false,
            ),
            (
                "put away",
                ended(at, |_| {}),
                Marks {
                    done: ["a".to_string()].into(),
                    ..Marks::default()
                },
                false,
            ),
            (
                "taking up a finished task's notice",
                ended(at, |i| i.waking = Time::from_ms(10 * 24 * 3_600_000 - 5)),
                Marks::default(),
                false,
            ),
        ];
        for (name, i, marks, want) in cases {
            let r = row(&i, true, &marks, now).unwrap();
            assert_eq!(r.finished, want, "{name}: {r:?}");
            if want {
                assert_eq!(r.updated_at, i.idle_since, "{name}: when it ended");
            }
        }
    }

    #[test]
    fn a_command_an_earlier_turn_left_running_isnt_work() {
        let now = 100 * 60_000;
        let left = |kind: &str, began: i64| {
            info("a", |i| {
                i.turn_began = Time::from_ms(50 * 60_000);
                let mut t = shell(began);
                t.kind = kind.into();
                i.background = vec![t];
            })
        };
        for (name, i, want) in [
            ("a server left up", left("local_bash", 1), "idle"),
            ("a monitor left up", left("monitor_mcp", 1), "idle"),
            ("this turn's", left("local_bash", 60 * 60_000), "working"),
            ("a subagent, however old", left("local_agent", 1), "working"),
        ] {
            assert_eq!(
                row(&i, true, &Marks::default(), now).unwrap().state,
                want,
                "{name}"
            );
        }
    }

    #[test]
    fn a_session_is_doing_what_the_runs_below_it_are() {
        let run = |id: &str, by: &str, state: &str, f: fn(&mut Info)| {
            info(id, |i| {
                i.name = id.into();
                if !by.is_empty() {
                    i.meta.insert("spawnedBy".into(), by.into());
                }
                i.state = state.into();
                i.idle_since = Time::from_ms(NOW - 1);
                f(i);
            })
        };
        let infos = [
            run("top", "", "idle", |_| {}),
            // Between turns, its command still going.
            run("waits", "top", "idle", |i| i.background = vec![shell(1)]),
            run("over", "top", "idle", |_| {}),
            run("deep", "over", "working", |_| {}),
            run("asked", "", "idle", |_| {}),
            run("asks", "asked", "blocked", |i| {
                i.needs = "Bash rm -rf build".into()
            }),
            run("quiet", "", "idle", |_| {}),
            run("done", "quiet", "idle", |_| {}),
        ];
        let rows = list(&infos, |_| true, &Marks::default(), NOW);
        let r = |id: &str| rows.iter().find(|r| r.id == id).unwrap();
        let top = r("top");
        assert_eq!(
            (top.state.as_str(), top.working_runs, top.finished),
            ("working", 2, false)
        );
        assert_eq!(top.detail, "2 subagents working");
        assert_eq!(r("over").state, "working", "its own run works");
        let asked = r("asked");
        assert_eq!(asked.state, "blocked");
        assert_eq!(asked.needs, "asks asks: Bash rm -rf build");
        assert_eq!(asked.asking, "asks");
        let quiet = r("quiet");
        assert_eq!(
            (quiet.state.as_str(), quiet.working_runs, quiet.finished),
            ("idle", 0, true)
        );
    }

    #[test]
    fn one_that_failed_says_why() {
        for (error, want) in [
            ("The sign-in ran out.\nSee the log.", "The sign-in ran out."),
            (" \n", "stopped with an error"),
        ] {
            let i = info("failed", |i| i.error = error.into());
            let rows = list(&[i], |_| true, &Marks::default(), NOW);
            assert!(rows[0].failed);
            assert_eq!(rows[0].detail, want);
        }
    }

    #[test]
    fn marking_a_session_changes_only_its_own_mark() {
        let i = info("mark-test", |i| i.account = "work".into());
        rush_state::store::change_overlay(|o| {
            o.names.insert("work/a:other".into(), "kept".into());
            o.done
                .insert("default/a:mark-test".into(), Time::from_ms(1));
            true
        })
        .unwrap();
        mark(&i, "done").unwrap();
        mark(&i, "seen").unwrap();
        let o = rush_state::Store::load().overlay;
        let done: Vec<_> = o.done.keys().filter(|k| k.contains("mark-test")).collect();
        assert_eq!(done, ["work/a:mark-test"], "one key, the terminal's");
        assert!(o.seen.contains_key("work/a:mark-test"));
        assert_eq!(
            o.names.get("work/a:other").map(String::as_str),
            Some("kept")
        );
        mark(&i, "undone").unwrap();
        mark(&i, "unseen").unwrap();
        let o = rush_state::Store::load().overlay;
        assert!(!o.done.contains_key("work/a:mark-test"));
        assert!(!o.seen.contains_key("work/a:mark-test"));
    }

    #[test]
    fn runs_go_under_the_nearest_session_listed() {
        let run = |id: &str, by: &str, state: &str, at: i64| {
            info(id, |i| {
                i.meta.insert("spawnedBy".into(), by.into());
                i.state = state.into();
                i.updated_at = Time::from_ms(at);
            })
        };
        let marks = Marks {
            hidden: ["hid".to_string()].into(),
            ..Marks::default()
        };
        let old = NOW - RUN_STAYS_MS - 1;
        let infos = [
            info("top", |_| {}),
            run("over", "top", "idle", old),
            run("busy", "over", "working", old),
            info("hid", |_| {}),
            run("under-hid", "hid", "working", NOW),
            run("deep", "under-hid", "working", NOW),
            run("orphan", "gone", "working", NOW),
            run("x", "y", "working", NOW),
            run("y", "x", "working", NOW),
        ];
        let got: Vec<(String, String)> = list(&infos, |_| true, &marks, NOW)
            .into_iter()
            .map(|r| (r.id, r.parent))
            .collect();
        let want = [
            ("top", ""),
            ("busy", "top"),
            ("orphan", ""),
            ("x", "y"),
            ("y", "x"),
        ];
        assert_eq!(got, want.map(|(a, b)| (a.to_string(), b.to_string())));
    }

    #[test]
    fn marks_go_by_session_id() {
        let mut o = rush_state::Overlay::default();
        o.hidden.insert("work/a:one".into(), Time::from_ms(1));
        o.hidden.insert("work/i:two".into(), Time::from_ms(1));
        o.done.insert("work/a:three".into(), Time::from_ms(1));
        let m = Marks::of(&o);
        assert_eq!(m.hidden, ["one".to_string()].into());
        assert_eq!(m.done, ["three".to_string()].into());
    }

    #[test]
    fn only_changes_are_sent() {
        let r = |id: &str, name: &str| Row {
            id: id.into(),
            name: name.into(),
            ..Row::default()
        };
        let mut s = Sent::default();
        let read = |b: Option<Vec<u8>>| -> serde_json::Value {
            serde_json::from_slice(&b.expect("a message")).unwrap()
        };
        let v = read(s.next(vec![r("a", "1"), r("b", "1")]));
        assert_eq!(v["rows"].as_array().unwrap().len(), 2);
        assert!(s.next(vec![r("a", "1"), r("b", "1")]).is_none());
        let v = read(s.next(vec![r("a", "2"), r("c", "1")]));
        assert_eq!(v["changed"].as_array().unwrap().len(), 2, "{v}");
        assert_eq!(v["gone"], serde_json::json!(["b"]));
        // An empty machine still says so.
        assert_eq!(
            read(Sent::default().next(vec![])),
            serde_json::json!({"rows": []})
        );
    }
}
