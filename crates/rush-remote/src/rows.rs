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
}

impl Marks {
    /// Whether you hid session id.
    pub fn hid(&self, id: &str) -> bool {
        self.hidden.contains(id)
    }

    fn of(o: &rush_state::Overlay) -> Marks {
        // A rush session's key is "<profile>/a:<id>".
        let ids = |m: &BTreeMap<String, Time>| {
            m.keys()
                .filter_map(|k| Some(k.rsplit_once("/a:")?.1.to_string()))
                .collect()
        };
        Marks {
            hidden: ids(&o.hidden),
            done: ids(&o.done),
        }
    }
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
    /// The session that spawned it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub parent: String,
    /// The machine it's attached from, whose own list has it too.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub remote: String,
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
    rows
}

/// The row for info; None when the list leaves it out.
fn row(info: &Info, alive: bool, marks: &Marks, now_ms: i64) -> Option<Row> {
    if marks.hidden.contains(&info.id) {
        return None;
    }
    let at_work = alive && matches!(info.state.as_str(), "working" | "starting");
    let done = marks.done.contains(&info.id) || info.emeritus == "retired";
    let failed = !at_work && (info.lost || !info.error.is_empty());
    let parent = parent(info).to_string();
    // Decisions a run ended on are its answer to the session that started
    // it, which has them already: not yours.
    let needs = if done {
        String::new()
    } else if alive && !info.needs.is_empty() {
        info.needs.clone()
    } else if info.decisions.is_some() && !at_work && parent.is_empty() {
        "a decision".into()
    } else if alive && !info.queue_stuck.is_zero() {
        "its queue is stuck".into()
    } else {
        String::new()
    };
    let busy = alive && !info.background.is_empty();
    if !parent.is_empty()
        && !at_work
        && !busy
        && needs.is_empty()
        && now_ms - info.updated_at.to_ms() > RUN_STAYS_MS
    {
        return None;
    }
    let (state, detail) = if !needs.is_empty() {
        ("blocked", info.detail.clone())
    } else if busy && !at_work {
        let n = info.background.len();
        let detail = match info.background.first() {
            Some(t) if n == 1 && !t.label.is_empty() => format!("in the background: {}", t.label),
            _ => format!("{n} running in the background"),
        };
        ("working", detail)
    } else if failed {
        ("idle", "stopped with an error".into())
    } else {
        (info.state.as_str(), info.detail.clone())
    };
    Some(Row {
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
        updated_at: info.updated_at,
        alive,
        sleeping: info.sleeping,
        done,
        parent,
        remote: info.remote.clone(),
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
