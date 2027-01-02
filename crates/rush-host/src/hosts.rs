//! The host's side of rush_fleet::Hosts: the sessions' infos, as the list
//! reads them, through a Lister that reads again only what changed; their
//! configs; and bringing back a session whose host went away mid-turn, or
//! with its background agents at work.
//! Port of internal/host/revive.go:79-99 (Revive; the rest is revive.rs)
//! and the host.List / ReadConfig calls of internal/fleet/fleet.go:706.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use rush_core::agent::{Left, Workspace};
use rush_core::time::Ms;
use rush_fleet::{Away, HostConfig, HostInfo, HostTask, Hosts, Limit, Retry};

use crate::client::{Lister, ensure_with, read_config};
use crate::events::log_event;
use crate::paths::dir;
pub use crate::revive::REVIVE_NOTE;
use crate::revive::revive_text;
use crate::wire::Info;

/// How recently a lost session must have been heard from to be revived.
const REVIVE_WITHIN: Ms = 24 * 60 * 60 * 1000;

/// How long a lost session is left before it's looked at again for
/// bringing back.
const REVIVE_LOOK: Ms = 30 * 1000;

/// rush's sessions, as the list reads them.
#[derive(Default)]
pub struct Sessions {
    /// Reads the sessions' infos, keeping each as its HostInfo (and as an
    /// Info only while awake): Lister::list_hosts.
    lister: Lister,
    /// Whether the list is a rush's that follows another, asked each time:
    /// it brings back no lost session then, leaving that to the rush that
    /// leads (rush-ui's lead.rs). None: it never follows.
    follows: Option<fn() -> bool>,
}

impl Sessions {
    pub fn new() -> Sessions {
        Sessions::default()
    }

    /// rush's sessions as a rush that follows reads them: a lost one is
    /// shown stopped, never started again from here.
    pub fn following() -> Sessions {
        Sessions {
            follows: Some(|| true),
            ..Sessions::default()
        }
    }

    /// rush's sessions as a rush reads them that follows while follows
    /// says so: one over SSH, which leads only while no other view does.
    pub fn following_while(follows: fn() -> bool) -> Sessions {
        Sessions {
            follows: Some(follows),
            ..Sessions::default()
        }
    }
}

impl Hosts for Sessions {
    fn list(&mut self, fresh: &dyn Fn(&Path, u64) -> bool, at: u64) -> Arc<Vec<HostInfo>> {
        let (awake, hosts) = self.lister.list_hosts(fresh, at, host_info);
        crate::client::listed(&awake);
        hosts
    }

    fn config(&self, id: &str) -> Option<HostConfig> {
        host_config(id)
    }

    fn configs(&self, ids: &[String]) -> Vec<Option<HostConfig>> {
        rush_core::par::map_with(ids.to_vec(), || (), |_, id| host_config(&id))
    }

    fn revive(&self, info: &HostInfo) {
        if self.follows.is_some_and(|f| f()) {
            return;
        }
        // Asked of every lost session at each reading of the list: one too
        // long lost is passed over here, and one looked at in the last
        // half minute too, rather than a thread started for each, each time.
        if rush_core::time::now() - info.updated_at > REVIVE_WITHIN || !revive_due(&info.id) {
            return;
        }
        let info = info.clone();
        rush_core::threads::soon("host-revive", move || {
            let _ = revive(&info);
        });
    }
}

/// Whether session id's revival is to be looked at now: at most once a
/// REVIVE_LOOK.
fn revive_due(id: &str) -> bool {
    static LOOKED: Mutex<Option<HashMap<String, Ms>>> = Mutex::new(None);
    let now = rush_core::time::now();
    let mut looked = LOOKED.lock().unwrap_or_else(|e| e.into_inner());
    let looked = looked.get_or_insert_with(HashMap::new);
    if looked.get(id).is_some_and(|&at| now - at < REVIVE_LOOK) {
        return false;
    }
    looked.insert(id.to_string(), now);
    true
}

/// Starts a lost session's host again on the same conversation and tells
/// it to carry on, so it never sits stopped mid-turn; one lost between
/// turns is started again and told nothing, so it's never left stopped
/// for having been taken down (beyond Go, see revive.rs). At most once
/// every ten minutes per session, so an agent that keeps taking its host
/// down isn't restarted in a loop. Never on the UI thread.
pub fn revive(info: &HostInfo) -> crate::client::Result<()> {
    let Some(text) = to_revive(info)? else {
        return Ok(());
    };
    if cfg!(test) {
        return Ok(()); // a test's records are never started with the test binary
    }
    ensure_with(&info.id, &text, "")
}

/// Whether a lost session is brought back now, and what it's told: its
/// mark set and its revival noted when it is. None for one that isn't
/// lost, was last heard from too long ago, is a stand-in's, was brought
/// back in the last ten minutes, or whose folder is gone (a removed
/// worktree: its host can't start there).
fn to_revive(info: &HostInfo) -> crate::client::Result<Option<String>> {
    if !info.lost || rush_core::time::now() - info.updated_at > REVIVE_WITHIN {
        return Ok(None);
    }
    let cfg = read_config(&info.id)?;
    if cfg.owner > 0 {
        return Ok(None); // a stand-in's run ended with the program that started it
    }
    if !cfg.cwd.is_empty()
        && std::fs::metadata(&cfg.cwd).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        return Ok(None);
    }
    let mark = dir(&info.id).join("revived");
    if let Ok(m) = std::fs::metadata(&mark).and_then(|m| m.modified())
        && SystemTime::now()
            .duration_since(m)
            .is_ok_and(|d| d < Duration::from_secs(600))
    {
        return Ok(None);
    }
    let why = if info.lost_idle {
        "its host was lost between turns: started again, told nothing".to_string()
    } else {
        format!(
            "its host was lost while {}: started again and told to carry on",
            info.state
        )
    };
    if rush_core::dryrun::would("revive-host", &info.id, &why) {
        return Ok(None);
    }
    std::fs::write(&mark, b"")?;
    // The list's info has no background agents left on it (lose cleared
    // them): the reading again names those that went with its host.
    let again = crate::client::read_info(&info.id).unwrap_or_default();
    let agents = if again.cut_agents.is_empty() {
        serde_json::Value::Null // Go's nil slice
    } else {
        serde_json::json!(again.cut_agents)
    };
    let mut f = serde_json::json!({ "lastState": info.state, "agents": agents });
    if info.lost_idle {
        f["betweenTurns"] = true.into();
    }
    log_event(&info.id, "revived", f);
    Ok(Some(revive_text(&Info {
        cut_agents: again.cut_agents,
        cut_idle: info.lost_idle,
        ..Default::default()
    })))
}

fn ms(t: rush_state::Time) -> Ms {
    if t.is_zero() { 0 } else { t.to_ms() }
}

/// The config session id was started with, as the list needs it.
fn host_config(id: &str) -> Option<HostConfig> {
    let c = read_config(id).ok()?;
    Some(HostConfig {
        branches: c.branches.into_iter().map(|b| b.session_id).collect(),
        account: c.account,
        env: c.env,
    })
}

/// info as the list reads it.
pub fn host_info(i: &Info) -> HostInfo {
    HostInfo {
        id: i.id.clone(),
        session_id: i.session_id.clone(),
        account: i.account.clone(),
        cwd: i.cwd.clone(),
        cwd_at: ms(i.cwd_at),
        left: i
            .left
            .iter()
            .map(|l| Left {
                path: l.path.clone(),
                at: ms(l.at),
                shell: l.shell,
            })
            .collect(),
        name: i.name.clone(),
        host_pid: i.host_pid as i32,
        claude_pid: i.claude_pid as i32,
        state: i.state.clone(),
        detail: i.detail.clone(),
        needs: i.needs.clone(),
        cost_usd: i.cost_usd,
        limit: i.limit.as_ref().map(|l| Limit {
            resets_at: ms(l.resets_at),
            ask: l.ask,
        }),
        retry: i.retry.as_ref().map(|r| Retry {
            attempt: r.attempt,
            max: r.max,
            gave_up: r.gave_up,
            why: r.why.clone(),
            offline: r.offline,
            proof: r.proof,
        }),
        error: i.error.clone(),
        started_at: ms(i.started_at),
        updated_at: ms(i.updated_at),
        idle_since: ms(i.idle_since),
        turn_began: ms(i.turn_began),
        stalled: ms(i.stalled),
        waking: ms(i.waking),
        proto: i.proto,
        sleeping: i.sleeping,
        exe_mod: ms(i.exe.mod_),
        remote: i.remote.clone(),
        lost: i.lost,
        lost_idle: i.cut_idle,
        kind: if i.kind.is_empty() {
            "claude".into() // migration: older hosts wrote no kind for Claude Code
        } else {
            i.kind.clone()
        },
        profile: i.profile.clone(),
        started_by: i.started_by.clone(),
        own_pay: i.own_pay,
        model: i.model.clone(),
        emeritus: i.emeritus.clone(),
        successor: i.successor.clone(),
        queue_stuck: ms(i.queue_stuck),
        meta: i.meta.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        sub_names: i.sub_names.clone(),
        background: i
            .background
            .iter()
            .map(|t| HostTask {
                id: t.id.clone(),
                kind: t.kind.clone(),
                label: t.label.clone(),
                started_at: ms(t.started_at),
                parent: t.parent.clone(),
            })
            .collect(),
        away: i.away.as_ref().map(|a| Away {
            until: ms(a.until),
            next: ms(a.next),
            looping: a.r#loop,
            ended: ms(a.ended),
            held: a.held.len(),
        }),
        workspace: i.workspace.as_ref().map(|w| Workspace {
            path: w.path.clone(),
            repo: w.repo.clone(),
            branch: w.branch.clone(),
            base: w.base.clone(),
            target: w.target.clone(),
            own: w.own,
        }),
        decisions: i
            .decisions
            .as_ref()
            .map(|d| d.asks.iter().map(|a| a.header.clone()).collect()),
        work: i.work,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Home;

    #[test]
    fn lists_hosted_sessions() {
        let _h = Home::new();
        let id = "hs1";
        std::fs::create_dir_all(dir(id)).unwrap();
        let mut info = Info {
            id: id.into(),
            kind: "claude".into(),
            state: "idle".into(),
            name: "Fix it".into(),
            started_at: rush_state::Time::now(),
            ..Info::default()
        };
        info.meta.insert("spawnedBy".into(), "parent".into());
        std::fs::write(dir(id).join("info.json"), info.to_json()).unwrap();
        let mut s = Sessions::new();
        let got = s.list(&|_, _| false, 1);
        assert_eq!(got.len(), 1);
        let h = &got[0];
        assert!(h.id == id && h.name == "Fix it" && h.meta["spawnedBy"] == "parent");
        assert!(h.started_at > 0 && h.idle_since == 0);
        // Nothing changed: the same listing, shared.
        let again = s.list(&|_, _| true, 2);
        assert!(Arc::ptr_eq(&got, &again));
        assert!(s.config("gone").is_none());
    }

    // A session not awake is listed from its HostInfo alone once read:
    // listed again, it's as it was; its file changed, it's read again.
    #[test]
    fn keeps_each_session_once() {
        let _h = Home::new();
        let write = |id: &str, state: &str, name: &str, pid: i64, at: i64| {
            std::fs::create_dir_all(dir(id)).unwrap();
            let info = Info {
                id: id.into(),
                kind: "claude".into(),
                state: state.into(),
                name: name.into(),
                host_pid: pid,
                updated_at: rush_state::Time::from_ms(at),
                ..Info::default()
            };
            std::fs::write(dir(id).join("info.json"), info.to_json()).unwrap();
        };
        let me = std::process::id() as i64;
        write("done1", "stopped", "Done", 0, 1_000);
        write("live1", "working", "Live", me, 2_000);
        let mut s = Sessions::new();
        let first = s.list(&|_, _| false, 1);
        let names: Vec<&str> = first.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, ["Live", "Done"]);
        // Looked at again, nothing changed: the same rows.
        let again = s.list(&|_, _| false, 2);
        assert_eq!(*again, *first);
        // Its file changed: read again.
        write("done1", "stopped", "Done again", 0, 3_000);
        let names: Vec<String> = s
            .list(&|_, _| false, 3)
            .iter()
            .map(|h| h.name.clone())
            .collect();
        assert_eq!(names, ["Done again", "Live"]);
    }

    /// A pid no process has: a child that has been waited for.
    fn dead_pid() -> i64 {
        let mut c = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        let pid = c.id() as i64;
        c.wait().unwrap();
        pid
    }

    /// Session id's files, its host gone: info in state, its folder cwd.
    fn gone(id: &str, state: &str, cwd: &std::path::Path) {
        std::fs::create_dir_all(dir(id)).unwrap();
        let cfg = crate::wire::Config {
            id: id.into(),
            kind: "claude".into(),
            cwd: cwd.to_string_lossy().into_owned(),
            ..Default::default()
        };
        std::fs::write(dir(id).join("config.json"), cfg.to_json_indent()).unwrap();
        let info = Info {
            id: id.into(),
            kind: "claude".into(),
            state: state.into(),
            host_pid: dead_pid(),
            started_at: rush_state::Time::now(),
            updated_at: rush_state::Time::now(),
            ..Info::default()
        };
        std::fs::write(dir(id).join("info.json"), info.to_json()).unwrap();
    }

    // b11e2380, 2026-11-01: its host, idle and awake, was taken down with
    // the app rush ran in, said nothing, and was left stopped, as Go
    // leaves it. Now it's brought back, told nothing; once, not again
    // within ten minutes; and never into a folder that's gone.
    #[test]
    fn brings_back_a_host_lost_between_turns() {
        let _h = Home::new();
        let work = tempfile::tempdir().unwrap();
        gone("idle1", "idle", work.path());
        gone("turn1", "working", work.path());
        gone("done1", "stopped", work.path());
        gone("moved", "idle", &work.path().join("removed-worktree"));
        let mut s = Sessions::new();
        let got = s.list(&|_, _| false, 1);
        let by = |id: &str| got.iter().find(|h| h.id == id).unwrap().clone();

        let idle = by("idle1");
        assert!(
            idle.lost && idle.lost_idle && idle.state == "stopped",
            "{idle:?}"
        );
        assert_eq!(
            to_revive(&idle).unwrap(),
            Some(String::new()),
            "started, told nothing"
        );
        assert_eq!(
            to_revive(&idle).unwrap(),
            None,
            "not again within ten minutes"
        );
        crate::events::flush_test();
        let ev = std::fs::read_to_string(dir("idle1").join("events.jsonl")).unwrap();
        assert!(
            ev.contains(r#""kind":"revived""#) && ev.contains(r#""betweenTurns":true"#),
            "{ev}"
        );

        let turn = by("turn1");
        assert!(turn.lost && !turn.lost_idle);
        assert_eq!(to_revive(&turn).unwrap().as_deref(), Some(REVIVE_NOTE));

        let done = by("done1");
        assert!(
            !done.lost && to_revive(&done).unwrap().is_none(),
            "it said it stopped"
        );

        let moved = by("moved");
        assert!(
            moved.lost && to_revive(&moved).unwrap().is_none(),
            "its folder is gone"
        );
    }
}
