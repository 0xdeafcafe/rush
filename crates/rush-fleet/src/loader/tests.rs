//! Port of internal/fleet/fleet_test.go, follows_test.go, location_test.go,
//! idle_rows_test.go, skippast_test.go, spawn_test.go, fresh_test.go,
//! compact_test.go and stuck_test.go: the loader's rows, read through fake
//! adapters, fake hosts and made-up process tables.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rush_claude::{Account, Claude};
use rush_core::adapter::{
    Adapter, Compacter, Compaction, Discoverer, Features, Kind, Level, Profile, Programmer,
    Registry, Session,
};
use rush_core::agent::{Agent, State, SubagentTile};
use rush_core::time::{Ms, now};
use rush_sys::proc::{Pid, Proc};

use super::*;
use crate::hosted::{Away, HostInfo, Hosts, Limit};
use crate::{Predicates, shell_cmd};

const MINUTE: Ms = 60_000;

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn proc_at(pid: Pid, ppid: Pid, comm: &str, start: Ms) -> Proc {
    Proc {
        pid,
        ppid,
        comm: Arc::from(comm),
        start: UNIX_EPOCH + Duration::from_millis(start.max(0) as u64),
        ..Proc::default()
    }
}

/// An agent of kind k whose program is called k, and which lists one past
/// session and one running when it has a folder.
struct Fake {
    kind: &'static str,
    dir: String,
    /// What its compaction reads: a file holding the window, and how many
    /// times it was read.
    window: Option<(PathBuf, Arc<Mutex<u32>>)>,
}

impl Adapter for Fake {
    fn kind(&self) -> Kind {
        Kind::from(self.kind)
    }
    fn name(&self) -> String {
        self.kind.into()
    }
    fn features(&self) -> Features {
        Features::default()
    }
    fn level(&self) -> Level {
        Level::default()
    }
    fn profiles(&self) -> Vec<Profile> {
        if self.dir.is_empty() {
            return Vec::new();
        }
        vec![Profile {
            kind: self.kind(),
            name: "past".into(),
            dir: self.dir.clone(),
        }]
    }
    fn discoverer(&self) -> Option<&dyn Discoverer> {
        (!self.dir.is_empty()).then_some(self as &dyn Discoverer)
    }
    fn compacter(&self) -> Option<&dyn Compacter> {
        self.window.as_ref().map(|_| self as &dyn Compacter)
    }
    rush_core::has!(programmer: Programmer);
}

impl Programmer for Fake {
    fn program(&self) -> (String, Vec<String>) {
        (self.kind.into(), Vec::new())
    }
}

impl Discoverer for Fake {
    fn live(&self, _: &Profile) -> Vec<Session> {
        vec![Session {
            id: "11111111-live".into(),
            cwd: "/repo".into(),
            updated_at: now(),
            ..Session::default()
        }]
    }
    fn past(&self, _: &Profile) -> Vec<Session> {
        vec![Session {
            id: "22222222-past".into(),
            cwd: "/repo".into(),
            updated_at: now() - 60 * MINUTE,
            ..Session::default()
        }]
    }
}

impl Compacter for Fake {
    fn compaction(&self, _: &Profile, cwd: &str, _: &[String]) -> Compaction {
        let (f, n) = self.window.as_ref().unwrap();
        *n.lock().unwrap() += 1;
        let w = std::fs::read_to_string(Path::new(cwd).join(f)).unwrap_or_default();
        Compaction {
            window: w.trim().parse().unwrap_or(0),
            headroom: 0,
        }
    }
}

fn fake(kind: &'static str) -> Fake {
    Fake {
        kind,
        dir: String::new(),
        window: None,
    }
}

/// The hosts a test says there are.
#[derive(Clone, Default)]
struct FakeHosts(Arc<Mutex<Vec<HostInfo>>>);

impl Hosts for FakeHosts {
    fn list(&mut self, _: &dyn Fn(&Path, u64) -> bool, _: u64) -> Arc<Vec<HostInfo>> {
        Arc::new(self.0.lock().unwrap().clone())
    }
    fn config(&self, _: &str) -> Option<crate::HostConfig> {
        None
    }
}

/// A process table a test makes up.
struct FakeProcs(Vec<Proc>);

impl ProcSource for FakeProcs {
    fn snapshot(&mut self) -> Table {
        table(self.0.clone())
    }
    fn args(&self, _: Pid) -> Vec<String> {
        Vec::new()
    }
    fn env(&self, _: Pid) -> Vec<String> {
        Vec::new()
    }
}

fn loader() -> Loader {
    Loader::new(Registry::new())
}

fn info(id: &str, state: &str, cwd: &str, updated: Ms) -> HostInfo {
    HostInfo {
        id: id.into(),
        kind: "unknown-test".into(),
        state: state.into(),
        cwd: cwd.into(),
        updated_at: updated,
        ..HostInfo::default()
    }
}

fn test_profile() -> Profile {
    Profile {
        name: "test".into(),
        ..Profile::default()
    }
}

#[test]
fn session_status_beats_a_stale_job_file() {
    let t = now();
    let sess = |status: &str, at: Ms| Session {
        status: status.into(),
        status_at: at,
        ..Session::default()
    };
    let mut ended = Agent::default();
    ended.job.updated_at = t - 20_000;
    assert_eq!(
        apply_status(&mut ended, "working", &sess("idle", t)),
        "blocked"
    );
    assert!(ended.checking);
    // The summary can be rewritten after the reply; the live flag still
    // wins.
    let mut answered = Agent::default();
    answered.job.needs = "want that?".into();
    answered.job.updated_at = t;
    assert_eq!(
        apply_status(&mut answered, "blocked", &sess("busy", t - MINUTE)),
        "working"
    );
    assert!(answered.job.needs.is_empty());
    let mut tending = Agent::default();
    tending.job.in_flight = 2;
    tending.job.background = vec!["shell\x00pnpm test".into()];
    assert_eq!(apply_status(&mut tending, "done", &sess("busy", t)), "done");
    let mut watching = Agent::default();
    watching.job.in_flight = 1;
    assert_eq!(
        apply_status(&mut watching, "done", &sess("busy", t)),
        "working"
    );
}

#[test]
fn needs_you_only_for_live_unseen_questions() {
    let mut asking = Agent {
        pid: 42,
        ..Agent::default()
    };
    asking.job.state = State::Blocked;
    assert!(asking.needs_you(), "a live unseen question needs you");
    asking.seen = true;
    assert!(
        !asking.needs_you() && asking.waiting(),
        "a seen question waits"
    );
    let mut gone = Agent::default();
    gone.job.state = State::Blocked;
    assert!(!gone.needs_you() && !gone.waiting());
}

#[test]
fn orphan_cmd() {
    for (cmd, want) in [
        (
            r#"/bin/zsh -c source /u/.claude/shell-snapshots/s.sh 2>/dev/null || true && eval 'haven up --agent 2>&1 | tail -8' < /dev/null && pwd -P >| /tmp/claude-781c-cwd"#,
            "haven up --agent 2>&1 | tail -8",
        ),
        (
            r#"/bin/zsh -c source x && eval 'curl -w '"'"'%{http_code}'"'"' u; echo ok' < /dev/null"#,
            "curl -w '%{http_code}' u; echo ok",
        ),
        (
            "/Users/lw/.claude/bin/thing --flag",
            "/Users/lw/.claude/bin/thing --flag",
        ),
    ] {
        assert_eq!(shell_cmd(cmd), want);
    }
    assert_eq!(
        crate::orphan_label("x /Users/u/.claude/jobs/abcdef12/run"),
        "job abcdef12"
    );
    assert_eq!(crate::orphan_label("bash"), "ended session");
}

// A row follows its transcript into a checkout or up a folder, not into
// its memory or rush's own folder.
#[test]
fn follows() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let (repo, mem) = (root.join("repo"), root.join("claude").join("memory"));
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(&mem).unwrap();
    let mut l = loader();
    let t = now();
    for (cwd, dir, want) in [
        (s(&repo), s(&mem), false),           // its memory
        (s(&root.join("x")), s(&repo), true), // into a checkout
        (
            s(&root.join("notes").join("a")),
            s(&root.join("notes")),
            true,
        ), // up
        (String::new(), s(&mem), true),       // nowhere yet
    ] {
        assert_eq!(l.follows(&cwd, &dir, t), want, "follows({cwd:?}, {dir:?})");
    }
}

fn checkout(dir: &Path) {
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    let b = dir.file_name().unwrap().to_string_lossy();
    std::fs::write(
        dir.join(".git").join("HEAD"),
        format!("ref: refs/heads/{b}"),
    )
    .unwrap();
}

#[test]
fn hosted_location_ignores_stale_transcript_cwd() {
    let d = tempfile::tempdir().unwrap();
    let (current, old) = (d.path().join("current"), d.path().join("old"));
    checkout(&current);
    checkout(&old);
    let mut l = loader();
    let p = test_profile();
    let i = HostInfo {
        id: "test".into(),
        cwd: s(&current),
        kind: "test-harness".into(),
        ..HostInfo::default()
    };
    l.spend.insert(
        "test/a:test".into(),
        Spend {
            dir: s(&old).into(),
            ..Spend::default()
        },
    );
    let a = l.hosted_agent(&p, &i, None, now());
    assert_eq!(
        (a.job.cwd.as_str(), a.repo.as_str(), a.branch.as_str()),
        (s(&current).as_str(), s(&current).as_str(), "current")
    );
}

/// A hosted row's cost is its transcripts' once they're priced, whatever
/// the host saved (an older host summed Claude Code's running totals, so
/// its figure can be far out); the host's own figure stands only for a row
/// not priced yet, and only when it's more (fleet.go:1058-1063).
#[test]
fn hosted_cost_is_the_transcripts_once_priced() {
    for (ready, priced, host, want) in [
        (true, 426.47, 5631.93, 426.47), // priced: the host's figure is out
        (true, 0.0, 506_066.56, 0.0),    // priced at nothing: nothing
        (false, 0.0, 912.30, 912.30),    // not priced yet: the host's
        (false, 94.43, 912.30, 912.30),  // not priced yet, less: the host's
        (false, 94.43, 3.0, 94.43),      // not priced yet, more: its own
    ] {
        let mut l = loader();
        let i = HostInfo {
            id: "test".into(),
            kind: "test-harness".into(),
            cost_usd: host,
            ..HostInfo::default()
        };
        l.spend.insert(
            "test/a:test".into(),
            Spend {
                cost: priced,
                ready,
                ..Spend::default()
            },
        );
        let a = l.hosted_agent(&test_profile(), &i, None, now());
        assert_eq!(
            a.spend.cost, want,
            "ready {ready} priced {priced} host {host}"
        );
    }
}

/// Before the first scan, a row whose transcript it prices never shows its
/// host's saved figure: an older host summed Claude Code's running total
/// again on every restart. Rust-only (Go's fleet.go:1058 showed the
/// host's until then). One no scan priced (put away) still takes it.
#[test]
fn hosted_cost_waits_for_a_transcript_that_is_priced() {
    let d = tempfile::tempdir().unwrap();
    let (reg, p) = claude_reg(d.path());
    let tr = reg.transcript_path("claude", &p, "/work/app", "sid1");
    std::fs::create_dir_all(Path::new(&tr).parent().unwrap()).unwrap();
    std::fs::write(&tr, "{}\n").unwrap();
    let mut l = Loader::new(reg);
    let t = now();
    let mut i = info("w", "stopped", "/work/app", t);
    i.kind = "claude".into();
    i.session_id = "sid1".into();
    i.cost_usd = 506_066.56;
    let a = l.hosted_agent(&p, &i, None, t);
    assert_eq!(a.job.transcript_path, tr);
    assert_eq!(a.spend.cost, 0.0, "the host's saved figure");
    l.priced = true; // a scan that didn't price it
    assert_eq!(l.hosted_agent(&p, &i, None, t).spend.cost, 506_066.56);
    let key = a.key.clone();
    l.spend.insert(
        key,
        Spend {
            cost: 2106.0,
            ready: true,
            ..Spend::default()
        },
    );
    assert_eq!(l.hosted_agent(&p, &i, None, t).spend.cost, 2106.0);
    // An agent that leaves no transcript: the host's is all there is
    // (hosted_cost_is_the_transcripts_once_priced).
}

#[test]
fn hosted_location_follows_newer_transcript_cd() {
    let d = tempfile::tempdir().unwrap();
    let (started, moved) = (d.path().join("started"), d.path().join("moved"));
    checkout(&started);
    checkout(&moved);
    let t = now();
    let mut l = loader();
    let p = test_profile();
    // The agent's cwd stays where it started; the transcript saw a cd.
    let i = HostInfo {
        id: "test".into(),
        cwd: s(&started),
        cwd_at: t - 60 * MINUTE,
        kind: "test-harness".into(),
        ..HostInfo::default()
    };
    l.spend.insert(
        "test/a:test".into(),
        Spend {
            dir: s(&moved).into(),
            dir_at: t,
            ..Spend::default()
        },
    );
    let a = l.hosted_agent(&p, &i, None, t);
    assert_eq!(
        (a.job.cwd.as_str(), a.branch.as_str()),
        (s(&moved).as_str(), "moved")
    );
}

/// Whichever moved last wins, by the times on each side (fleet.go:1054):
/// the transcript's folder only when it moved after the host did, and
/// into a checkout or above where the host is. A transcript whose move
/// has no time (one Go priced before it kept the time) never wins over a
/// host that has a folder.
#[test]
fn hosted_location_by_the_times() {
    let d = tempfile::tempdir().unwrap();
    let (started, moved) = (d.path().join("started"), d.path().join("moved"));
    let plain = d.path().join("plain");
    checkout(&started);
    checkout(&moved);
    std::fs::create_dir_all(started.join("docs")).unwrap();
    std::fs::create_dir_all(&plain).unwrap();
    let t = now();
    let (host, tr) = (s(&started), s(&moved));
    let below = s(&started.join("docs"));
    let up = s(&plain);
    // (host cwd, its time, transcript dir, its time, where it is)
    let cases: &[(&str, Ms, &str, Ms, &str)] = &[
        (&host, t - MINUTE, &tr, t, &tr),   // the cd is newer
        (&host, t, &tr, t - MINUTE, &host), // the host moved since
        (&host, t, &tr, t, &host),          // at once: the host's
        (&host, 0, &tr, t, &tr),            // the host never moved
        (&host, 0, &tr, 0, &host),          // neither has a time
        (&host, t - MINUTE, &tr, 0, &host), // the cd has no time
        ("", t, &tr, 0, &tr),               // the host says nowhere
        (&host, 0, &below, t, &below),      // a folder in a checkout
        (&host, 0, &up, t, &host),          // not a checkout, not above
        (&below, 0, &host, t, &host),       // above it: a checkout
        (&host, t - MINUTE, "", t, &host),  // the transcript says nowhere
    ];
    for (i, &(cwd, cwd_at, dir, dir_at, want)) in cases.iter().enumerate() {
        let mut l = loader();
        let info = HostInfo {
            id: "test".into(),
            cwd: cwd.into(),
            cwd_at,
            kind: "test-harness".into(),
            ..HostInfo::default()
        };
        l.spend.insert(
            "test/a:test".into(),
            Spend {
                dir: dir.into(),
                dir_at,
                ..Spend::default()
            },
        );
        let a = l.hosted_agent(&test_profile(), &info, None, t);
        assert_eq!(a.job.cwd, want, "case {i}");
    }
}

#[test]
fn job_cwd_uses_worktree_without_losing_subdirectory() {
    for (cwd, want) in [
        ("/src/main", "/work/fix"),
        ("/work/fix/web", "/work/fix/web"),
        ("/work/fix-other", "/work/fix"),
    ] {
        assert_eq!(job_cwd(cwd, "/work/fix"), want, "{cwd}");
    }
}

#[test]
fn main_checkout_does_not_cache_missing_repository() {
    let d = tempfile::tempdir().unwrap();
    let root = s(d.path());
    let mut seen = HashMap::new();
    assert_eq!(main_checkout_in(&root, &mut seen), "");
    std::fs::create_dir(d.path().join(".git")).unwrap();
    assert_eq!(main_checkout_in(&root, &mut seen), root);
}

#[test]
fn stopped_rows_refresh_host_state_and_overlay() {
    let mut l = loader();
    let p = test_profile();
    let t = now();
    let d = tempfile::tempdir().unwrap();
    let mut i = info("idle", "stopped", &s(d.path()), t);
    i.name = "Original".into();
    let mut a = l.hosted_agent(&p, &i, None, t);
    a.display_name = "caller mutation".into();
    let key = "test/a:idle".to_string();
    l.store_mut()
        .overlay
        .names
        .insert(key.clone(), "Renamed".into());
    assert_eq!(
        l.hosted_agent(&p, &i, None, t + 1000).display_name,
        "Renamed"
    );
    l.store_mut().overlay.names.remove(&key);
    l.spend.insert(
        key.clone(),
        Spend {
            cost: 42.0,
            ready: true,
            ..Spend::default()
        },
    );
    let got = l.hosted_agent(&p, &i, None, t + 2000);
    assert!(
        got.display_name == "Original" && got.spend.cost == 42.0,
        "{got:?}"
    );
    i.updated_at = t + 3000;
    i.name = "Changed by host".into();
    assert_eq!(l.hosted_agent(&p, &i, None, t + 3000).display_name, i.name);
    i.state = "working".into();
    i.detail = "running a task".into();
    let got = l.hosted_agent(&p, &i, None, t + 4000);
    assert!(got.job.state == State::Working && got.job.detail == i.detail);
    assert!(l.idle_rows.is_empty(), "live row retained in idle cache");
}

#[test]
fn stopped_rows_expire_and_quick_load_does_not_fill_cache() {
    let mut l = loader();
    let p = test_profile();
    let t = now();
    let d = tempfile::tempdir().unwrap();
    let mut i = info("idle", "stopped", &s(d.path()), t);
    i.name = "Original".into();
    l.quick = true;
    l.hosted_base(&p, &i, None, t);
    assert!(l.idle_rows.is_empty(), "quick incomplete reading cached");
    l.quick = false;
    l.hosted_base(&p, &i, None, t);
    i.name = "updated external metadata".into();
    assert_eq!(
        l.hosted_base(&p, &i, None, t + PAST_EVERY).display_name,
        i.name
    );
}

// A sleeping host's pid is the one it had: a load that doesn't sample
// processes mustn't take it as running.
#[test]
fn sleeping_row_has_no_process() {
    let mut l = loader();
    let d = tempfile::tempdir().unwrap();
    let mut i = info("zz", "idle", &s(d.path()), now());
    i.sleeping = true;
    i.host_pid = 1;
    assert_eq!(l.hosted(&test_profile(), &i, None, now()).pid, 0);
}

// stuck_row_test.go:14 (TestStuckQueueNeedsYou): a message waiting on a
// turn that can't take it puts the row under Needs you, saying so, until
// the turn is stopped or the queue goes.
#[test]
fn stuck_queue_needs_you() {
    let mut l = loader();
    let t = now();
    let d = tempfile::tempdir().unwrap();
    let mut i = info("kq", "working", &s(d.path()), t);
    i.queue_stuck = t;
    let a = l.hosted(&test_profile(), &i, None, t);
    assert_eq!(
        (a.job.state, a.job.needs.as_str()),
        (State::Blocked, crate::STUCK_NEEDS),
        "stuck"
    );
    i.id = "kr".into();
    i.queue_stuck = 0;
    let a = l.hosted(&test_profile(), &i, None, t);
    assert_eq!(
        (a.job.state, a.job.needs.as_str()),
        (State::Working, ""),
        "not stuck"
    );
}

// A host's background tasks, as the row says them: each kind in the
// list's word, and a subagent's own command left to its subagent (it's
// in flight still), so three subagents with a command each read as three
// subagents, not three tasks besides (Rust-only).
#[test]
fn background_tasks_as_the_row_says_them() {
    use crate::hosted::HostTask;
    let task = |id: &str, kind: &str, parent: &str| HostTask {
        id: id.into(),
        kind: kind.into(),
        label: id.into(),
        parent: parent.into(),
        ..HostTask::default()
    };
    let cases: Vec<(Vec<HostTask>, Vec<&str>, u32, u32)> = vec![
        (vec![], vec![], 0, 0),
        (
            vec![task("a1", "local_agent", ""), task("b1", "local_bash", "")],
            vec!["agent\0a1", "shell\0b1"],
            1,
            2,
        ),
        (
            vec![
                task("a1", "local_agent", ""),
                task("a2", "local_agent", ""),
                task("b1", "local_bash", "a1"),
                task("b2", "local_bash", "a2"),
            ],
            vec!["agent\0a1", "agent\0a2"],
            2,
            4,
        ),
        (
            vec![
                task("w", "local_workflow", ""),
                task("m", "monitor_ws", ""),
                task("x", "dream", ""),
            ],
            vec!["workflow\0w", "monitor\0m", "task\0x"],
            0,
            3,
        ),
    ];
    let t = now();
    for (i, (bg, want, subs, flight)) in cases.into_iter().enumerate() {
        let mut l = loader();
        let d = tempfile::tempdir().unwrap();
        let mut hi = info(&format!("bg{i}"), "idle", &s(d.path()), t);
        hi.background = bg;
        let a = l.hosted(&test_profile(), &hi, None, t);
        assert_eq!(a.job.background, want, "case {i}");
        assert_eq!(
            (a.job.subagents, a.job.in_flight),
            (subs, flight),
            "case {i}"
        );
    }
    assert_eq!(background_kind("in_process_teammate"), "agent");
    assert_eq!(background_kind(""), "task");
}

// A shell or monitor an earlier turn left running, 30 minutes on, doesn't
// make an idle session working: a server it moved on from, or a command
// whose end its harness never told (a Codex exec its interrupted turn
// abandoned, listed for 35 hours). This turn's, a young one, a subagent,
// a task of unknown kind and any task of a working session still count
// (Rust-only).
#[test]
fn tasks_an_earlier_turn_left_running_dont_count() {
    use crate::hosted::HostTask;
    let t = now();
    let began = t - 10 * MINUTE;
    let task = |id: &str, kind: &str, at: Ms| HostTask {
        id: id.into(),
        kind: kind.into(),
        label: id.into(),
        started_at: at,
        ..HostTask::default()
    };
    let old = t - 35 * 60 * MINUTE;
    let cases: Vec<(&str, Ms, HostTask, bool)> = vec![
        ("idle", began, task("left", "local_bash", old), false),
        ("idle", began, task("watch", "monitor_mcp", old), false),
        (
            "idle",
            began,
            task("now", "local_bash", began + MINUTE),
            true,
        ),
        (
            "idle",
            began,
            task("young", "local_bash", t - 20 * MINUTE),
            true,
        ),
        ("idle", began, task("agent", "local_agent", old), true),
        ("idle", began, task("flow", "local_workflow", old), true),
        ("idle", began, task("what", "", old), true),
        ("idle", 0, task("older-host", "local_bash", old), true),
        ("working", began, task("busy", "local_bash", old), true),
    ];
    for (state, turn_began, bg, counts) in cases {
        let mut l = loader();
        let d = tempfile::tempdir().unwrap();
        let mut hi = info(&bg.id, state, &s(d.path()), t);
        hi.turn_began = turn_began;
        let id = bg.id.clone();
        hi.background = vec![bg];
        let a = l.hosted(&test_profile(), &hi, None, t);
        assert_eq!(a.job.in_flight > 0, counts, "{id}");
        assert_eq!(a.job.background.is_empty(), !counts, "{id}");
    }
}

// fleet.go:1218: a session a plugin started says which, and why.
#[test]
fn hosted_says_who_started_it() {
    let mut l = loader();
    let t = now();
    let d = tempfile::tempdir().unwrap();
    let mut i = info("cl", "working", &s(d.path()), t);
    i.started_by = "cleanup".into();
    i.meta.insert("why".into(), "3 worktrees merged".into());
    let a = l.hosted(&test_profile(), &i, None, t);
    assert_eq!(
        (a.started_by.as_str(), a.why.as_str()),
        ("cleanup", "3 worktrees merged")
    );
}

// A new agent idle before its first turn has nothing finished: it isn't
// your turn.
#[test]
fn new_hosted_agent_is_not_your_turn() {
    let mut l = loader();
    let t = now();
    let d = tempfile::tempdir().unwrap();
    let mut i = info("nw", "idle", &s(d.path()), t);
    i.started_at = t;
    assert!(!l.hosted(&test_profile(), &i, None, t).your_turn(t));
    i.idle_since = t;
    assert!(l.hosted(&test_profile(), &i, None, t).your_turn(t));
}

// A finished task's notice wakes it: idle by its host's word until the
// model's first message, it's at work, not your turn. A notice that came
// mid-turn went into that turn, and one nothing came of for a minute is a
// finish again.
#[test]
fn a_task_notice_wakes_it_to_work() {
    let mut l = loader();
    let t = now();
    let d = tempfile::tempdir().unwrap();
    let mut i = info("wk", "idle", &s(d.path()), t);
    i.started_at = t - 30 * MINUTE;
    i.idle_since = t - 20 * SECOND;
    for (waking, working) in [
        (0, false),
        (t - 5 * SECOND, true),
        (t - 20 * SECOND, true),
        (t - 21 * SECOND, false), // mid-turn: the turn took it up
    ] {
        i.waking = waking;
        let a = l.hosted(&test_profile(), &i, None, t);
        assert_eq!(
            (a.job.state == State::Working, a.your_turn(t)),
            (working, !working),
            "waking {}s ago",
            (t - waking) / SECOND
        );
    }
    i.idle_since = t - 11 * MINUTE;
    for (waking, working) in [
        (t - 59 * SECOND, true),
        (t - MINUTE, false), // nothing came of it
    ] {
        i.waking = waking;
        let a = l.hosted(&test_profile(), &i, None, t);
        assert_eq!(
            (a.job.state == State::Working, a.your_turn(t)),
            (working, !working),
            "waking {}s ago",
            (t - waking) / SECOND
        );
    }
}

// A host gone without a word is being brought back: mid-turn it says so,
// and one gone between turns (beyond Go) doesn't say it was cut off.
#[test]
fn a_lost_host_says_it_is_coming_back() {
    let mut l = loader();
    let t = now();
    let d = tempfile::tempdir().unwrap();
    let mut i = info("lost", "stopped", &s(d.path()), t);
    i.lost = true;
    let detail = |l: &mut Loader, i: &HostInfo| l.hosted(&test_profile(), i, None, t).job.detail;
    assert_eq!(
        detail(&mut l, &i),
        "its host went away mid-turn · bringing it back"
    );
    i.lost_idle = true;
    assert_eq!(detail(&mut l, &i), "its host went away · bringing it back");
}

// Idle while you're away, it's told to keep going at its check-in: not
// your turn. Asking something, it still needs you.
#[test]
fn away_is_not_your_turn() {
    let mut l = loader();
    let t = now();
    let d = tempfile::tempdir().unwrap();
    let mut i = info("aw", "idle", &s(d.path()), t);
    i.started_at = t;
    i.idle_since = t;
    i.away = Some(Away {
        until: t + 60 * MINUTE,
        next: t + MINUTE,
        ..Away::default()
    });
    let a = l.hosted(&test_profile(), &i, None, t);
    assert!(
        !a.your_turn(t) && a.job.detail.starts_with("✈ away 1h00m"),
        "{:?}",
        a.job.detail
    );
    i.state = "blocked".into();
    assert!(
        !l.hosted(&test_profile(), &i, None, t).seen,
        "a question while away is seen"
    );
    // Over, it's your turn, and says what's waiting for you.
    i.state = "idle".into();
    i.detail = "All done: shipped".into();
    if let Some(w) = &mut i.away {
        w.ended = t;
        w.held = 1;
    }
    let a = l.hosted(&test_profile(), &i, None, t);
    assert!(a.your_turn(t), "back: not your turn");
    assert_eq!(
        a.job.detail,
        "✈ back from away · 1 saved for you · All done: shipped"
    );
    i.away = Some(Away {
        looping: true,
        next: t,
        ..Away::default()
    });
    let a = l.hosted(&test_profile(), &i, None, t);
    assert!(
        !a.your_turn(t) && a.job.detail.starts_with("⟳ loop · next check-in"),
        "{}",
        a.job.detail
    );
}

// A turn that ended with decisions waits on you, its host asleep or not.
#[test]
fn decisions_need_you() {
    let mut l = loader();
    let t = now();
    let d = tempfile::tempdir().unwrap();
    let mut i = info("dc", "idle", &s(d.path()), t);
    i.sleeping = true;
    i.started_at = t;
    i.idle_since = t;
    i.decisions = Some(vec!["Scope".into(), "Go".into()]);
    let a = l.hosted(&test_profile(), &i, None, t);
    assert!(
        a.needs_you() && a.job.needs == "2 decisions" && a.pid == 0,
        "{a:?}"
    );
    assert_eq!(a.decisions_key, "Scope\x1fGo\x1f");
}

// Woken by something that isn't your answer, a turn leaves its card open:
// it asks you all the same, and is still working. What you sent stuck
// behind that turn, or a limit it asks about, says so instead.
#[test]
fn open_card_on_a_working_agent_needs_you() {
    let t = now();
    let d = tempfile::tempdir().unwrap();
    let ask = Some(Limit {
        resets_at: 0,
        ask: true,
    });
    let table = [
        ("plain", 0, None, true, "decide: Apple TV icon"),
        ("stuck", t, None, false, STUCK_NEEDS),
        ("limit", 0, ask, false, "continue when the limit resets?"),
    ];
    for (name, queue_stuck, limit, at_work, needs) in table {
        let mut l = loader();
        let mut i = info("wc", "working", &s(d.path()), t);
        i.started_at = t;
        i.decisions = Some(vec!["Apple TV icon".into()]);
        i.queue_stuck = queue_stuck;
        i.limit = limit;
        let a = l.hosted(&test_profile(), &i, None, t);
        assert_eq!(a.job.state, State::Blocked, "{name}");
        assert_eq!(a.at_work, at_work, "{name}");
        assert_eq!(a.job.needs, needs, "{name}");
        assert!(a.decides && a.needs_you(), "{name}: {a:?}");
    }

    // No card, or a turn over: not at work behind anything.
    let mut l = loader();
    let i = info("wn", "working", &s(d.path()), t);
    let a = l.hosted(&test_profile(), &i, None, t);
    assert!(!a.at_work && a.job.state == State::Working);
    let mut i = info("wd", "idle", &s(d.path()), t);
    i.decisions = Some(vec!["Go".into()]);
    let a = l.hosted(&test_profile(), &i, None, t);
    assert!(!a.at_work && a.needs_you());

    // Quiet long enough, it's stuck like any agent at work.
    let mut a = Agent {
        at_work: true,
        ..Agent::default()
    };
    a.job.state = State::Blocked;
    a.job.updated_at = t - crate::STUCK_AFTER;
    assert!(a.stuck(t));
    a.at_work = false;
    assert!(!a.stuck(t));
}

fn claude_reg(dir: &Path) -> (Registry, Profile) {
    let reg = Registry::new();
    reg.register_ref(Arc::new(Claude::at(Account::at("test", dir))));
    let p = reg.get("claude").unwrap().profiles().remove(0);
    (reg, p)
}

/// A provider using Claude Code has a separate home. A session in it
/// remains readable before, during and after a host runs it.
#[test]
fn a_riders_session_keeps_its_profile_and_transcript() {
    use rush_core::adapter::Rider;
    struct PrivateHome(Profile);
    impl Adapter for PrivateHome {
        fn kind(&self) -> Kind {
            self.0.kind.clone()
        }
        fn name(&self) -> String {
            self.0.name.clone()
        }
        fn features(&self) -> Features {
            Features::default()
        }
        fn level(&self) -> Level {
            Level::default()
        }
        fn profiles(&self) -> Vec<Profile> {
            vec![self.0.clone()]
        }
        fn claude_transcripts(&self) -> bool {
            true
        }
        rush_core::has!(rider: Rider);
    }
    impl Rider for PrivateHome {
        fn rides(&self) -> Kind {
            "claude".into()
        }
    }
    let d = tempfile::tempdir().unwrap();
    let (reg, _) = claude_reg(&d.path().join("home"));
    let p = Profile {
        kind: "glm-claude".into(),
        name: "GLM".into(),
        dir: s(&d.path().join("glm")),
    };
    reg.register(PrivateHome(p.clone()));
    let sid = "12345678-aaaa-4444-bbbb-123456789012";
    let tr = convo(&reg, &p, sid, "keep this session");
    assert!(reg.follow_runs(p.kind.as_str()).is_some());
    let mut l = Loader::new(reg);
    let hosts = FakeHosts::default();
    l.set_hosts(Box::new(hosts.clone()));
    let t = now();
    for (n, state) in ["", "working", "stopped", ""].into_iter().enumerate() {
        let mut h = info("provider-host", state, "/work/app", t);
        h.kind = p.kind.as_str().into();
        h.account = p.name.clone();
        h.session_id = sid.into();
        *hosts.0.lock().unwrap() = if state.is_empty() { vec![] } else { vec![h] };
        let rows = of_kind(&l.load_unsampled(t + n as Ms), p.kind.as_str());
        assert_eq!(rows.len(), 1, "host state {state:?}");
        assert_eq!(rows[0].past, state.is_empty());
        assert_eq!(rows[0].acct, p);
        assert_eq!(rows[0].job.transcript_path, tr);
    }
}

// An idle row's transcript isn't asked to be watched; a working row's is.
#[test]
fn idle_rows_are_not_watched() {
    let d = tempfile::tempdir().unwrap();
    let (reg, p) = claude_reg(d.path());
    let tr = reg.transcript_path("claude", &p, "/work/app", "sid1");
    std::fs::create_dir_all(Path::new(&tr).parent().unwrap()).unwrap();
    std::fs::write(&tr, "{}\n").unwrap();
    let mut l = Loader::new(reg);
    let t = now();
    let mut i = info("w", "stopped", "/work/app", t);
    i.kind = "claude".into();
    i.session_id = "sid1".into();
    assert_eq!(l.hosted_base(&p, &i, None, t).job.transcript_path, tr);
    assert!(
        !l.sub_watch.contains(&PathBuf::from(&tr)),
        "an idle row's transcript is watched"
    );
    i.state = "working".into();
    l.hosted_base(&p, &i, None, t);
    assert!(
        l.sub_watch.contains(&PathBuf::from(&tr)),
        "a working row's isn't"
    );
}

// Looked for all at once ahead of the rows (look_ahead), each rush
// session's transcript is where transcript_of alone finds it: in the
// folder it started in, in the project it moved to, or, nowhere, where it
// would be, not looked for again until its wait is up.
#[test]
fn transcripts_looked_for_ahead_are_as_found_alone() {
    let d = tempfile::tempdir().unwrap();
    let (reg, p) = claude_reg(d.path());
    let write = |cwd: &str, sid: &str| {
        let tr = reg.transcript_path("claude", &p, cwd, sid);
        std::fs::create_dir_all(Path::new(&tr).parent().unwrap()).unwrap();
        std::fs::write(&tr, "{}\n").unwrap();
        tr
    };
    let home = write("/work/app", "home");
    let moved = write("/work/app/.claude/worktrees/x", "moved");
    let t = now();
    let hosted: Vec<HostInfo> = ["home", "moved", "gone"]
        .into_iter()
        .map(|sid| {
            let mut i = info(sid, "stopped", "/work/app", t);
            i.kind = "claude".into();
            i.session_id = sid.into();
            i
        })
        .collect();
    let rows = |ahead: bool| {
        let mut l = Loader::new(reg.clone());
        if ahead {
            l.look_ahead(&p, &hosted);
        }
        let got: Vec<String> = hosted
            .iter()
            .map(|i| l.hosted_base(&p, i, None, t).job.transcript_path)
            .collect();
        (got, l.unfound.contains_key("gone"))
    };
    let gone = reg.transcript_path("claude", &p, "/work/app", "gone");
    assert_eq!(
        rows(false),
        (vec![home.clone(), moved.clone(), gone.clone()], true)
    );
    assert_eq!(rows(true), (vec![home, moved, gone], true));
}

/// A loader reading one fake agent with a past and a live session, home
/// being Claude Code in a folder of its own.
fn past_loader(d: &Path) -> Loader {
    let (reg, _) = claude_reg(&d.join("claude"));
    reg.register_ref(Arc::new(Fake {
        kind: "pastfake",
        dir: s(&d.join("past")),
        window: None,
    }));
    let mut l = Loader::new(reg);
    l.set_procs(Box::new(FakeProcs(Vec::new())));
    l
}

fn of_kind(snap: &Snapshot, k: &str) -> Vec<Agent> {
    snap.agents
        .iter()
        .filter(|a| a.kind.as_str() == k)
        .cloned()
        .collect()
}

// SkipPast leaves past sessions out of a reading, running ones in, and
// the next reading after it's turned off has them again.
#[test]
fn skip_past_leaves_past_sessions_out() {
    let d = tempfile::tempdir().unwrap();
    let mut l = past_loader(d.path());
    l.watch(3_600_000);
    let count = |l: &mut Loader| {
        let rows = of_kind(&l.load(now()), "pastfake");
        (
            rows.iter().filter(|a| a.past).count(),
            rows.iter().filter(|a| a.interactive).count(),
        )
    };
    l.handle().skip_past(true);
    assert_eq!(count(&mut l), (0, 1));
    l.handle().skip_past(false);
    assert_eq!(count(&mut l), (1, 1));
}

// A view of one session asks GitHub about that session's repository only,
// until it lists every agent.
#[test]
fn a_view_of_one_session_asks_about_its_repository() {
    let d = tempfile::tempdir().unwrap();
    let hosts: Vec<HostInfo> = ["a", "b", "c"]
        .iter()
        .map(|id| {
            let repo = d.path().join(id);
            std::fs::create_dir_all(repo.join(".git")).unwrap();
            std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
            HostInfo {
                workspace: Some(rush_core::agent::Workspace {
                    branch: "work".into(),
                    ..Default::default()
                }),
                ..info(id, "working", &s(&repo), now())
            }
        })
        .collect();
    let asked = Arc::new(Mutex::new(HashSet::new()));
    let (seen, (tx, rx)) = (asked.clone(), std::sync::mpsc::channel());
    let gh = Gh::new(move |dir: &str, args: &[&str]| {
        if args[0] == "pr" {
            let name = Path::new(dir).file_name().unwrap();
            seen.lock()
                .unwrap()
                .insert(name.to_string_lossy().into_owned());
        }
        Ok(b"[]".to_vec())
    });
    gh.on_change(move |_| {
        let _ = tx.send(());
    });
    let mut l = loader();
    l.set_hosts(Box::new(FakeHosts(Arc::new(Mutex::new(hosts)))));
    l.set_gh(Some(gh));
    let load = |l: &mut Loader, answers: usize| {
        assert_eq!(l.load(now()).agents.len(), 3);
        for _ in 0..answers {
            rx.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        let mut got: Vec<String> = asked.lock().unwrap().iter().cloned().collect();
        got.sort();
        got
    };
    l.alone("b");
    assert_eq!(load(&mut l, 1), ["b"]);
    l.handle().skip_past(false);
    assert_eq!(load(&mut l, 2), ["a", "b", "c"]);
}

// An agent hidden in the overlay is in no reading, however it's found.
#[test]
fn hidden_agents_are_in_no_reading() {
    let d = tempfile::tempdir().unwrap();
    let mut l = past_loader(d.path());
    let keys = |l: &mut Loader| -> Vec<String> {
        of_kind(&l.load(now()), "pastfake")
            .into_iter()
            .map(|a| a.key)
            .collect()
    };
    let all = keys(&mut l);
    assert_eq!(all.len(), 2, "{all:?}");
    l.store_mut().hide(&all[0]);
    let got = keys(&mut l);
    assert!(
        got.len() == 1 && got[0] != all[0],
        "hidden {} still listed: {got:?}",
        all[0]
    );
}

// A hidden row is still read, so what counted its subagents is kept from
// one reading to the next.
#[test]
fn hidden_row_keeps_its_subagents() {
    let d = tempfile::tempdir().unwrap();
    let (reg, p) = claude_reg(d.path());
    let tr = reg.transcript_path("claude", &p, "/work/app", "sid1");
    let subs = Path::new(tr.strip_suffix(".jsonl").unwrap()).join("subagents");
    std::fs::create_dir_all(&subs).unwrap();
    std::fs::write(&tr, "{}\n").unwrap();
    std::fs::write(subs.join("agent-a1.meta.json"), r#"{"toolUseId":"t1"}"#).unwrap();
    std::fs::write(subs.join("agent-a1.jsonl"), "{}\n").unwrap();
    let hosts = FakeHosts::default();
    let mut i = info("h1", "working", "/work/app", now());
    i.kind = "claude".into();
    i.session_id = "sid1".into();
    hosts.0.lock().unwrap().push(i);
    let mut l = Loader::new(reg);
    l.set_hosts(Box::new(hosts));
    l.set_procs(Box::new(FakeProcs(Vec::new())));
    let key = format!("{}/a:h1", p.name);
    l.load(now());
    let e = l.subs.get(&key).expect("its runs weren't counted");
    assert!(e.runs.is_some() && e.st.spawned == 1, "{:?}", e.st);
    l.store_mut().hide(&key);
    assert!(
        l.load(now()).agents.iter().all(|a| a.key != key),
        "a hidden row is listed"
    );
    assert!(
        l.subs.get(&key).is_some_and(|e| e.runs.is_some()),
        "a hidden row's counter was dropped"
    );
}

// A print-mode run a session's shell ran is that session's: found through
// the shell between them, and counted with its subagents. One a
// session's process runs itself (a host's agent) isn't.
#[test]
fn spawn_of() {
    let tab = table(vec![
        proc_at(10, 1, "", 0),  // rush host
        proc_at(11, 10, "", 0), // its agent
        proc_at(12, 11, "", 0), // zsh -c
        proc_at(13, 12, "", 0), // claude -p
        proc_at(20, 1, "", 0),  // claude -p from a terminal
    ]);
    let mut parents: HashSet<Pid> = [10, 11, 13, 20].into();
    assert_eq!(crate::machine::spawn_of(Some(&tab), 13, &parents), 11);
    assert_eq!(crate::machine::spawn_of(Some(&tab), 11, &parents), 0);
    assert_eq!(crate::machine::spawn_of(Some(&tab), 20, &parents), 0);
    let host = Agent {
        key: "h".into(),
        pid: 10,
        ..Agent::default()
    };
    let mut l = loader();
    let got = l.fold_spawns(Some(&tab), vec![host], vec![("c".into(), 13)], &mut parents);
    assert_eq!(got[0].subs.direct, 1);
}

fn spawn_reg() -> Registry {
    let reg = Registry::new();
    reg.register(fake("claude"));
    reg.register(fake("codex"));
    reg
}

// A codex exec a session's shell ran is that session's while it runs,
// though Codex says no process: found by when its process started. Once
// finished it stays the session's.
#[test]
fn spawned_codex() {
    let at = now() - MINUTE;
    let tab = table(vec![
        proc_at(11, 1, "claude", at - 60 * MINUTE),
        proc_at(12, 11, "zsh", at),
        proc_at(13, 12, "codex", at + 1000),
        proc_at(20, 1, "codex", at - 60 * MINUTE), // codex in a terminal
    ]);
    let row = |key: &str, kind: &str| Agent {
        key: key.into(),
        kind: Kind::from(kind),
        ..Agent::default()
    };
    let mut parent = row("default/i:parent00", "claude");
    parent.pid = 11;
    parent.interactive = true;
    let mut kid = row("codex/i:kid00000", "codex");
    kid.interactive = true;
    kid.headless = true;
    kid.job.created_at = at;
    let mut term = row("codex/i:term0000", "codex");
    term.interactive = true;
    term.job.created_at = at - 60 * MINUTE;
    let mut l = Loader::new(spawn_reg());
    l.ask_inline = true;
    let got = l.fold_spawns(
        Some(&tab),
        vec![parent, kid, term],
        Vec::new(),
        &mut [11].into(),
    );
    let keys: Vec<&str> = got.iter().map(|a| a.key.as_str()).collect();
    assert_eq!(keys, ["default/i:parent00", "codex/i:term0000"]);
    assert!(
        got[0].subs.direct == 1 && got[0].subs.spawned == 1,
        "{:?}",
        got[0].subs
    );
    assert!(l.links["codex/i:kid00000"] == "default/i:parent00" && l.links_dirty);

    // Finished: no process, a past row, folded by the link.
    let mut parent = row("default/i:parent00", "claude");
    parent.past = true;
    let mut kid = row("codex/i:kid00000", "codex");
    kid.past = true;
    let got = l.fold_spawns(
        Some(&table(Vec::new())),
        vec![parent, kid.clone()],
        Vec::new(),
        &mut HashSet::new(),
    );
    assert!(
        got.len() == 1 && got[0].subs.spawned == 1 && got[0].subs.direct == 0,
        "{got:?}"
    );
    // One whose session isn't listed stays a row of its own.
    assert_eq!(
        l.fold_spawns(None, vec![kid], Vec::new(), &mut HashSet::new())
            .len(),
        1
    );
}

// A session started beside another (Meta startedFrom, with or without the
// spawnedBy `rush session start` from its shell adds) is a row of its own
// asking for itself: its parent doesn't need you for it, and a link an
// older reading made is dropped (Rust-only).
#[test]
fn started_beside_asks_on_its_own_row() {
    let rush_row = |key: &str, id: &str| {
        let mut a = Agent {
            key: key.into(),
            rush: true,
            ..Agent::default()
        };
        a.job.id = id.into();
        a
    };
    let parent = rush_row("default/a:parent00", "parent00");
    let mut kid = rush_row("glm/a:beside00", "beside00");
    kid.job.state = State::Blocked;
    kid.job.needs = "Bash rg -n Event crates".into();
    let metas: [&[(&str, &str)]; 2] = [
        &[("startedFrom", "parent00")],
        &[("startedFrom", "parent00"), ("spawnedBy", "parent00")],
    ];
    for meta in metas {
        let hosted = vec![
            HostInfo {
                id: "parent00".into(),
                ..HostInfo::default()
            },
            HostInfo {
                id: "beside00".into(),
                meta: meta
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
                ..HostInfo::default()
            },
        ];
        let mut l = loader();
        l.ask_inline = true;
        l.link(&kid.key, &parent.key, "spawnedBy"); // an older reading's
        let agents = vec![parent.clone(), kid.clone()];
        let spawned = l.hosted_spawns(&hosted, &agents, Vec::new());
        assert!(!l.links.contains_key(&kid.key), "{meta:?}: still linked");
        let got = l.fold_spawns(None, agents, spawned, &mut HashSet::new());
        let keys: Vec<&str> = got.iter().map(|a| a.key.as_str()).collect();
        assert_eq!(keys, [parent.key.as_str(), kid.key.as_str()], "{meta:?}");
        assert_ne!(
            got[0].job.state,
            State::Blocked,
            "{meta:?}: the parent asks"
        );
        assert!(!got[0].sub_asks(), "{meta:?}");
        assert_eq!(got[1].job.state, State::Blocked, "{meta:?}");
        assert_eq!(got[1].job.needs, "Bash rg -n Event crates", "{meta:?}");
    }
}

// A run an agent's stand-in hosted is listed with the rush session that
// ran it, running or not; one another agent ran is found by its process.
#[test]
fn hosted_spawns() {
    let rush_row = |key: &str, id: &str, pid: Pid| {
        let mut a = Agent {
            key: key.into(),
            rush: true,
            pid,
            ..Agent::default()
        };
        a.job.id = id.into();
        a
    };
    let parent = rush_row("default/a:parent00", "parent00", 0);
    let kid = rush_row("codex/a:kid00000", "kid00000", 0);
    let orphan = rush_row("codex/a:orphan00", "orphan00", 40);
    let meta = |by: &str| HashMap::from([("spawnedBy".to_string(), by.to_string())]);
    let hosted = vec![
        HostInfo {
            id: "parent00".into(),
            ..HostInfo::default()
        },
        HostInfo {
            id: "kid00000".into(),
            meta: meta("parent00"),
            ..HostInfo::default()
        },
        HostInfo {
            id: "orphan00".into(),
            meta: meta("shell"),
            ..HostInfo::default()
        },
    ];
    let mut l = loader();
    l.ask_inline = true;
    let agents = vec![parent.clone(), kid.clone(), orphan.clone()];
    let spawned = l.hosted_spawns(&hosted, &agents, Vec::new());
    assert_eq!(spawned, [(orphan.key.clone(), 40)]);
    let empty = table(Vec::new());
    let got = l.fold_spawns(Some(&empty), agents, spawned, &mut HashSet::new());
    let keys: Vec<&str> = got.iter().map(|a| a.key.as_str()).collect();
    assert_eq!(keys, [parent.key.as_str(), orphan.key.as_str()]);
    assert_eq!(got[0].subs.spawned, 1);
    assert!(!got[0].busy(), "a finished spawn keeps its parent busy");

    // A spawn still working keeps its idle parent out of Your turn.
    let t = now();
    let mut p2 = parent.clone();
    p2.job.state = State::Done;
    p2.job.updated_at = t;
    let mut k2 = kid.clone();
    k2.job.state = State::Working;
    let got = l.fold_spawns(
        Some(&empty),
        vec![p2.clone(), k2.clone()],
        Vec::new(),
        &mut HashSet::new(),
    );
    assert!(
        got[0].busy() && !got[0].your_turn(t),
        "parent with a working spawn"
    );

    // A spawn asking you something folds under its parent too, the
    // parent asking for it (Rust-only): the parent needs you, saying who
    // asks what, until you've looked at it since.
    k2.job.state = State::Blocked;
    k2.job.name = "fix the flaky test".into();
    k2.job.needs = "Bash kill -TERM 79335".into();
    k2.job.updated_at = t;
    k2.pid = 41;
    let mut p3 = p2.clone();
    p3.pid = 40;
    let got = l.fold_spawns(
        Some(&empty),
        vec![p3.clone(), k2.clone()],
        Vec::new(),
        &mut HashSet::new(),
    );
    let keys: Vec<&str> = got.iter().map(|a| a.key.as_str()).collect();
    assert_eq!(keys, [parent.key.as_str()], "the asking spawn is folded");
    assert_eq!(got[0].job.state, State::Blocked);
    assert_eq!(
        got[0].job.needs,
        "subagent fix the flaky test asks: Bash kill -TERM 79335"
    );
    assert!(got[0].needs_you(), "the parent needs you for it");
    assert_eq!(got[0].subagents.len(), 1, "the spawn is a row under it");
    assert_eq!(got[0].sub_asker(), "kid00000", "answered on the kid's host");

    // Its host asleep, a parent whose live spawn asks still needs you
    // (Rust-only): it's the spawn that waits. One whose spawn is done
    // doesn't, and isn't asking: its parent was told how it ended.
    for (kid_pid, needs, asker) in [(41, true, "kid00000"), (0, false, "")] {
        let mut k = k2.clone();
        k.pid = kid_pid;
        let got = l.fold_spawns(
            Some(&empty),
            vec![p2.clone(), k],
            Vec::new(),
            &mut HashSet::new(),
        );
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].pid, 0, "the parent's host is asleep");
        assert_eq!(
            got[0].job.state == State::Blocked,
            needs,
            "kid pid {kid_pid}"
        );
        assert_eq!(got[0].needs_you(), needs, "kid pid {kid_pid}");
        assert_eq!(got[0].sub_asker(), asker, "kid pid {kid_pid}");
    }
    // A live parent whose spawn is done, its last turn ending on a usage
    // limit's "continue?", doesn't need you either (Rust-only).
    let mut k = k2.clone();
    k.pid = 0;
    k.job.needs = "continue when the limit resets?".into();
    let mut live = p2.clone();
    live.pid = 40;
    let got = l.fold_spawns(Some(&empty), vec![live, k], Vec::new(), &mut HashSet::new());
    assert!(
        got[0].job.state != State::Blocked && !got[0].needs_you(),
        "a done spawn's limit: {:?}",
        got[0].job
    );
    let mut asleep = p2.clone();
    asleep.job.state = State::Blocked;
    assert!(
        !asleep.needs_you(),
        "asleep, asking nothing through a spawn"
    );

    // Looked at since it asked: waiting, not needing you.
    l.store
        .overlay
        .seen
        .insert(parent.key.clone(), rush_state::time::Time::from_ms(t + 1));
    let got = l.fold_spawns(
        Some(&empty),
        vec![p3.clone(), k2.clone()],
        Vec::new(),
        &mut HashSet::new(),
    );
    assert!(got[0].waiting() && !got[0].needs_you(), "seen since");

    // Decisions a spawn ended on are its answer to its parent, not a
    // question for you: the parent doesn't need you for them.
    let mut k3 = k2.clone();
    k3.job.needs = "1 decision".into();
    k3.decides = true;
    let got = l.fold_spawns(
        Some(&empty),
        vec![p3.clone(), k3],
        Vec::new(),
        &mut HashSet::new(),
    );
    assert_eq!(got.len(), 1);
    assert_ne!(got[0].job.state, State::Blocked, "{:?}", got[0].job.needs);
    assert!(!got[0].needs_you() && !got[0].waiting());

    // A parent asking something of its own says that.
    let mut p4 = p3;
    p4.job.state = State::Blocked;
    p4.job.needs = "Edit main.rs".into();
    let got = l.fold_spawns(Some(&empty), vec![p4, k2], Vec::new(), &mut HashSet::new());
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].job.needs, "Edit main.rs");
}

// What a spawn's own spawn asks reaches the row on top, whatever order
// the rows are read in, its tile there saying whose host answers it; a
// spawn opened as a session of its own (Handle::unfold) is a row again
// (Rust-only).
#[test]
fn a_spawns_spawn_asks_through_the_row_on_top() {
    let row = |key: &str, id: &str, state: State| {
        let mut a = Agent {
            key: key.into(),
            rush: true,
            pid: 7,
            ..Agent::default()
        };
        a.job.id = id.into();
        a.job.state = state;
        a.job.name = format!("{id}'s task");
        a
    };
    let parent = row("default/a:parent00", "parent00", State::Working);
    let kid = row("codex/a:kid00000", "kid00000", State::Working);
    let mut grand = row("codex/a:grand000", "grand000", State::Blocked);
    grand.job.needs = "Bash rm -rf build".into();
    grand.job.updated_at = now();
    let meta = |by: &str| HashMap::from([("spawnedBy".to_string(), by.to_string())]);
    let hosted = vec![
        HostInfo {
            id: "parent00".into(),
            ..HostInfo::default()
        },
        HostInfo {
            id: "kid00000".into(),
            meta: meta("parent00"),
            ..HostInfo::default()
        },
        HostInfo {
            id: "grand000".into(),
            meta: meta("kid00000"),
            ..HostInfo::default()
        },
    ];
    let orders = [
        vec![parent.clone(), kid.clone(), grand.clone()],
        vec![grand.clone(), kid.clone(), parent.clone()],
        vec![kid.clone(), grand.clone(), parent.clone()],
    ];
    for agents in orders {
        let mut l = loader();
        l.ask_inline = true;
        let spawned = l.hosted_spawns(&hosted, &agents, Vec::new());
        let got = l.fold_spawns(None, agents, spawned, &mut HashSet::new());
        assert_eq!(got.len(), 1, "{got:?}");
        let p = &got[0];
        assert_eq!(p.key, parent.key);
        assert_eq!(p.job.state, State::Blocked);
        assert_eq!(
            p.job.needs,
            "subagent grand000's task asks: Bash rm -rf build"
        );
        assert_eq!(p.sub_asker(), "grand000", "answered on its own host");
        let kid_tile = p.subagents.iter().find(|t| t.id == "kid00000");
        assert!(
            kid_tile.is_some_and(|t| t.waits && !t.asking),
            "the kid's row says it waits on you: {:?}",
            p.subagents
        );
    }

    let mut l = loader();
    l.ask_inline = true;
    l.handle().unfold("kid00000");
    l.take_in();
    let agents = vec![parent.clone(), kid.clone(), grand.clone()];
    let spawned = l.hosted_spawns(&hosted, &agents, Vec::new());
    let got = l.fold_spawns(None, agents, spawned, &mut HashSet::new());
    let keys: Vec<&str> = got.iter().map(|a| a.key.as_str()).collect();
    assert_eq!(keys, [parent.key.as_str(), kid.key.as_str()]);
    assert_eq!(got[1].job.state, State::Blocked, "the kid asks for its own");
}

// A session is at work while any run below it is, however deep and
// whatever it's doing: in a turn, or between turns with work of its own in
// the background. One that has given its answer, on decisions or with its
// host gone, isn't at work any more (Rust-only).
#[test]
fn a_session_is_at_work_while_any_run_below_it_is() {
    let row = |id: &str, state: State| {
        let mut a = Agent {
            key: format!("default/a:{id}"),
            rush: true,
            pid: 7,
            ..Agent::default()
        };
        a.job.id = id.into();
        a.job.state = state;
        a.job.updated_at = now();
        a
    };
    let waits = |id: &str| {
        let mut a = row(id, State::Done);
        a.job.in_flight = 1;
        a.job.background = vec!["shell\x00cargo test".into()];
        a
    };
    let decided = |id: &str, pid: Pid| {
        let mut a = row(id, State::Blocked);
        a.decides = true;
        a.pid = pid;
        a
    };
    // The runs, each with the one that started it; then its direct and
    // nested counts, and the rows under it.
    type Case = (
        &'static str,
        Vec<(Agent, &'static str)>,
        (u32, u32),
        Vec<(&'static str, i64)>,
    );
    let cases: Vec<Case> = vec![
        (
            "one between turns while its command runs",
            vec![(waits("kid"), "top")],
            (1, 0),
            vec![("kid", 1)],
        ),
        (
            "a run's own run",
            vec![
                (row("kid", State::Done), "top"),
                (row("grand", State::Working), "kid"),
            ],
            (1, 1),
            vec![("kid", 1), ("grand", 2)],
        ),
        (
            "three deep",
            vec![
                (row("kid", State::Done), "top"),
                (row("grand", State::Done), "kid"),
                (waits("great"), "grand"),
            ],
            (1, 2),
            vec![("kid", 1), ("grand", 2), ("great", 3)],
        ),
        (
            "one that ended on decisions a while ago",
            vec![(
                {
                    let mut a = decided("kid", 0);
                    a.job.updated_at -= HOUR;
                    a
                },
                "top",
            )],
            (0, 0),
            vec![],
        ),
        (
            "one that ended on decisions, its host still up",
            vec![(
                {
                    let mut a = decided("kid", 7);
                    a.job.updated_at -= HOUR;
                    a
                },
                "top",
            )],
            (0, 0),
            vec![],
        ),
    ];
    for (name, runs, counts, tiles) in cases {
        for back in [false, true] {
            let mut l = loader();
            l.ask_inline = true;
            let mut agents = vec![row("top", State::Done)];
            for (a, by) in &runs {
                l.link(&a.key, &format!("default/a:{by}"), "spawnedBy");
                agents.push(a.clone());
            }
            if back {
                agents.reverse();
            }
            let got = l.fold_spawns(None, agents, Vec::new(), &mut HashSet::new());
            assert_eq!(got.len(), 1, "{name}");
            let p = &got[0];
            assert_eq!((p.subs.direct, p.subs.nested), counts, "{name}");
            assert_eq!(p.busy(), counts != (0, 0), "{name}");
            assert_eq!(p.your_turn(now()), counts == (0, 0), "{name}");
            let mut under: Vec<(&str, i64)> = p
                .subagents
                .iter()
                .map(|t| (t.id.as_str(), t.depth))
                .collect();
            under.sort_by_key(|t| t.1);
            assert_eq!(under, tiles, "{name}");
        }
    }
}

// A run folded into the session that ran it is priced with the rows, its
// transcript's figure counted with its session's rather than its host's
// (Rust-only: Go never priced one).
#[test]
fn folded_runs_are_priced() {
    let d = tempfile::tempdir().unwrap();
    let (reg, p) = claude_reg(d.path());
    let tr = reg.transcript_path("claude", &p, "/work/app", "kid");
    std::fs::create_dir_all(Path::new(&tr).parent().unwrap()).unwrap();
    std::fs::write(&tr, "{}\n").unwrap();
    let mut l = Loader::new(reg);
    let row = |key: &str, id: &str| {
        let mut a = Agent {
            key: key.into(),
            rush: true,
            ..Agent::default()
        };
        a.acct.kind = Kind::from("claude");
        a.job.id = id.into();
        a
    };
    let parent = row("claude/a:parent00", "parent00");
    let mut kid = row("claude/a:kid00000", "kid00000");
    kid.job.transcript_path = tr.clone();
    kid.spend.cost = 506_066.56; // as its host saved it
    let hosted = vec![
        HostInfo {
            id: "parent00".into(),
            ..HostInfo::default()
        },
        HostInfo {
            id: "kid00000".into(),
            meta: HashMap::from([("spawnedBy".to_string(), "parent00".to_string())]),
            ..HostInfo::default()
        },
    ];
    let agents = vec![parent, kid];
    let spawned = l.hosted_spawns(&hosted, &agents, Vec::new());
    let got = l.fold_spawns(None, agents, spawned, &mut HashSet::new());
    assert_eq!(got.len(), 1);
    assert_eq!(l.folded.len(), 1);
    assert_eq!(l.folded[0].1.path, tr);
    assert_eq!(l.scan_targets(&[]), 1, "the folded run wasn't priced");
    let sp = &l.spend["claude/a:kid00000"];
    assert!(sp.ready && sp.cost == 0.0, "{sp:?}");
}

// A session another started (spawn_agent) in another harness, while it
// works, is a row under the one that started it, as that one's own
// subagent runs are; once done it's only counted. Its transcript isn't
// handed to the Wall, which would read it as the parent's agent's.
#[test]
fn spawned_sessions_are_rows_under_their_parent() {
    let d = tempfile::tempdir().unwrap();
    let (reg, _) = claude_reg(d.path());
    let mut l = Loader::new(reg);
    let row = |key: &str, id: &str, kind: &str, state: State| {
        let mut a = Agent {
            key: key.into(),
            kind: Kind::from(kind),
            rush: true,
            ..Agent::default()
        };
        a.acct.kind = Kind::from(kind);
        a.job.id = id.into();
        a.job.name = format!("{id}'s task");
        a.job.state = state;
        a.job.created_at = 1_000;
        a.job.transcript_path = format!("/t/{id}.jsonl");
        a
    };
    let hosted = |kids: &[&str]| {
        let mut v = vec![HostInfo {
            id: "parent00".into(),
            ..HostInfo::default()
        }];
        for k in kids {
            v.push(HostInfo {
                id: (*k).into(),
                meta: HashMap::from([("spawnedBy".to_string(), "parent00".to_string())]),
                ..HostInfo::default()
            });
        }
        v
    };
    let agents = vec![
        row("claude/a:parent00", "parent00", "claude", State::Idle),
        row("codex/a:kid00000", "kid00000", "codex", State::Working),
        row("codex/a:kid00001", "kid00001", "codex", State::Idle),
    ];
    let hs = hosted(&["kid00000", "kid00001"]);
    let spawned = l.hosted_spawns(&hs, &agents, Vec::new());
    let got = l.fold_spawns(None, agents, spawned, &mut HashSet::new());
    assert_eq!(got.len(), 1);
    let p = &got[0];
    assert_eq!((p.subs.spawned, p.subs.direct), (2, 1));
    assert_eq!(
        p.subagents,
        vec![SubagentTile {
            id: "kid00000".into(),
            kind: "codex".into(),
            description: "kid00000's task".into(),
            depth: 1,
            born: 1_000,
            ..SubagentTile::default()
        }]
    );

    // One of the parent's own agent: the Wall may read its transcript.
    let agents = vec![
        row("claude/a:parent00", "parent00", "claude", State::Idle),
        row("claude/a:kid00002", "kid00002", "claude", State::Working),
    ];
    let hs = hosted(&["kid00002"]);
    let spawned = l.hosted_spawns(&hs, &agents, Vec::new());
    let got = l.fold_spawns(None, agents, spawned, &mut HashSet::new());
    assert_eq!(got[0].subagents[0].path, "/t/kid00002.jsonl");
}

// A finished codex exec never seen running is found by its prompt in the
// transcript of the session working when it began, written just before,
// and folded from then on; one no session asked is looked for once.
#[test]
fn spawn_asked_by() {
    let d = tempfile::tempdir().unwrap();
    let at = now() - 60 * MINUTE;
    let prompt = "Make version 2 of the macOS app icon for a developer tool";
    let line = |ts: Ms, text: &str| {
        format!(
            r#"{{"type":"assistant","timestamp":"{}","message":{{"content":[{{"type":"tool_use","name":"Bash","input":{{"command":"codex exec \"{text}\""}}}}]}}}}"#,
            rush_core::time::format_rfc3339(ts)
        ) + "\n"
    };
    let parent = d.path().join("parent.jsonl");
    let later = d.path().join("later.jsonl"); // says it after the run began
    std::fs::write(&parent, line(at - 2000, prompt)).unwrap();
    std::fs::write(&later, line(at + MINUTE, prompt)).unwrap();
    let mk = |key: &str, path: &Path| {
        let mut a = Agent {
            key: key.into(),
            kind: Kind::from("claude"),
            past: true,
            ..Agent::default()
        };
        a.job.transcript_path = s(path);
        a.job.created_at = at - 60 * MINUTE;
        a.job.updated_at = at + 60 * MINUTE;
        a
    };
    let mut kid = Agent {
        key: "codex/i:kid00000".into(),
        kind: Kind::from("codex"),
        past: true,
        headless: true,
        ..Agent::default()
    };
    kid.job.name = format!("{prompt} called RUSH…");
    kid.job.created_at = at;
    kid.job.updated_at = at + MINUTE;
    let mut lone = Agent {
        key: "codex/i:lone0000".into(),
        kind: Kind::from("codex"),
        past: true,
        headless: true,
        ..Agent::default()
    };
    lone.job.name = "Something nobody here ever asked for".into();
    lone.job.created_at = at;
    // Another run of the same prompt holds it too, and ran nothing.
    let mut retry = mk("codex/i:retry000", &parent);
    retry.job.name = format!("{} something else", &kid.job.name[..30]);
    retry.kind = Kind::from("codex");
    retry.headless = true;
    let rows = || {
        vec![
            retry.clone(),
            mk("default/i:later000", &later),
            mk("default/i:parent00", &parent),
            kid.clone(),
            lone.clone(),
        ]
    };
    let mut l = Loader::new(spawn_reg());
    l.ask_inline = true;
    l.fold_spawns(None, rows(), Vec::new(), &mut HashSet::new());
    l.take_in();
    assert_eq!(
        l.links.get(&kid.key).map(String::as_str),
        Some("default/i:parent00"),
        "{:?}",
        l.links
    );
    assert_eq!(l.links.get(&lone.key).map(String::as_str), Some(""));
    let got = l.fold_spawns(None, rows(), Vec::new(), &mut HashSet::new());
    assert!(got.len() == 4 && got[2].subs.spawned == 1, "{got:?}");
}

/// The loader's watcher, started.
fn watched(l: &mut Loader) -> &rush_sys::fswait::Watcher {
    l.watch(3_600_000);
    let w = l.watching.as_mut().unwrap();
    w.start();
    w.w.as_ref().unwrap()
}

fn begin(l: &mut Loader, t: Ms) {
    l.drain(t);
    l.began(t);
}

// A cache that looked at a watched file is trusted until the file
// changes, a sweep is due, or a load can't tell what changed.
#[test]
fn fresh() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("t.jsonl");
    std::fs::write(&f, "a\n").unwrap();
    let mut l = loader();
    watched(&mut l);
    let mut t = now();
    begin(&mut l, t); // the first: can't tell, sweeps
    l.watching
        .as_ref()
        .unwrap()
        .w
        .as_ref()
        .unwrap()
        .watch(&[&f]);
    let at = l.checked();
    assert!(!l.fresh(&f, at), "fresh in a sweep");
    begin(&mut l, t); // told f is newly watched
    assert!(!l.fresh(&f, at), "trusted across being newly watched");
    let at = l.checked();
    begin(&mut l, t);
    assert!(l.fresh(&f, at), "a quiet watched file isn't fresh");
    use std::io::Write;
    std::fs::OpenOptions::new()
        .append(true)
        .open(&f)
        .unwrap()
        .write_all(b"b\n")
        .unwrap();
    // The watcher hears of it before the next load drains it.
    l.watching
        .as_ref()
        .unwrap()
        .w
        .as_ref()
        .unwrap()
        .wait(None, Some(Duration::from_secs(5)));
    begin(&mut l, t);
    assert!(!l.fresh(&f, at), "trusted after a write");
    begin(&mut l, t);
    assert!(
        !l.fresh(&f, at),
        "a write missed by a load that didn't look"
    );
    let at = l.checked();
    begin(&mut l, t);
    assert!(l.fresh(&f, at), "looked at since the write, it isn't fresh");
    l.quick = true;
    assert!(!l.fresh(&f, at), "fresh in a quick load");
    l.quick = false;
    t += 30_000;
    begin(&mut l, t);
    assert!(!l.fresh(&f, at), "fresh in a sweep");
    assert!(!l.fresh(&d.path().join("unwatched"), at));
}

// With its caller's watcher shared, the loader trusts only what the
// caller tells: a path newly watched or told changed is looked at again,
// one quiet since is trusted, and a sweep or a load told "can't tell"
// trusts nothing.
#[test]
fn fresh_shared() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("t.jsonl");
    std::fs::write(&f, "a\n").unwrap();
    let mut l = loader();
    let w = std::sync::Arc::new(rush_sys::fswait::Watcher::new());
    l.watch_shared(w.clone());
    let t = now();
    begin(&mut l, t); // the first sweeps
    let at = l.checked();
    w.watch(&[&f]);
    l.told(Some(std::slice::from_ref(&f))); // newly watched: read before it was
    begin(&mut l, t);
    assert!(!l.fresh(&f, at), "trusted across being newly watched");
    let at = l.checked();
    begin(&mut l, t);
    assert!(l.fresh(&f, at), "a quiet watched file isn't fresh");
    l.told(Some(std::slice::from_ref(&f)));
    begin(&mut l, t);
    assert!(!l.fresh(&f, at), "trusted after being told it changed");
    let at = l.checked();
    begin(&mut l, t);
    assert!(l.fresh(&f, at));
    l.told(None);
    begin(&mut l, t);
    assert!(!l.fresh(&f, at), "trusted when the caller couldn't tell");
    let at = l.checked();
    begin(&mut l, t + 30_000);
    assert!(!l.fresh(&f, at), "fresh in a sweep");
}

// A row with no subagents folder, rewound to a conversation that has one
// in the same quiet project, counts the new one's runs.
#[test]
fn subagents_follow_rewind() {
    let d = tempfile::tempdir().unwrap();
    let proj = d.path();
    let (t1, t2) = (proj.join("s1.jsonl"), proj.join("s2.jsonl"));
    std::fs::write(&t1, "{}\n").unwrap();
    std::fs::write(&t2, "{}\n").unwrap();
    let subs = proj.join("s2").join("subagents");
    std::fs::create_dir_all(&subs).unwrap();
    std::fs::write(subs.join("agent-a1.meta.json"), r#"{"toolUseId":"t1"}"#).unwrap();
    std::fs::write(subs.join("agent-a1.jsonl"), "{}\n").unwrap();
    let (reg, _) = claude_reg(&proj.join("home"));
    let mut l = Loader::new(reg);
    watched(&mut l);
    let t = now();
    let k = Kind::from("claude");
    for _ in 0..3 {
        // looked at, told newly watched, trusted
        begin(&mut l, t);
        l.subagents(&k, "k", &s(&t1), false, false, None, 0, t);
        let paths = l.sub_watch.clone();
        l.watching
            .as_ref()
            .unwrap()
            .w
            .as_ref()
            .unwrap()
            .watch(&paths);
    }
    assert!(
        l.fresh(proj, l.subs["k"].chk),
        "the project folder isn't trusted"
    );
    begin(&mut l, t);
    assert_eq!(
        l.subagents(&k, "k", &s(&t2), false, false, None, 0, t)
            .0
            .spawned,
        1
    );
}

// A transcript found is trusted while it's watched and quiet; removed, it
// isn't found there again.
#[test]
fn transcript_of_trusted() {
    let d = tempfile::tempdir().unwrap();
    let (reg, p) = claude_reg(d.path());
    let at = reg.transcript_path("claude", &p, "/work/app", "sid1");
    std::fs::create_dir_all(Path::new(&at).parent().unwrap()).unwrap();
    std::fs::write(&at, "{}\n").unwrap();
    let mut l = Loader::new(reg);
    watched(&mut l);
    let t = now();
    for _ in 0..3 {
        begin(&mut l, t);
        assert_eq!(l.transcript_of(&p, "/work/app", "sid1", t), at);
        let paths = l.sub_watch.clone();
        l.watching
            .as_ref()
            .unwrap()
            .w
            .as_ref()
            .unwrap()
            .watch(&paths);
    }
    let fk = |p: &Profile| FoundKey {
        kind: p.kind.0.clone(),
        name: p.name.clone(),
        dir: p.dir.clone(),
        cwd: "/work/app".into(),
        sid: "sid1".into(),
    };
    assert!(l.fresh(Path::new(&at), l.found[&fk(&p)].1), "not trusted");
    std::fs::remove_file(&at).unwrap();
    l.watching
        .as_ref()
        .unwrap()
        .w
        .as_ref()
        .unwrap()
        .wait(None, Some(Duration::from_secs(5)));
    l.drain(t);
    if let Some((_, c)) = l.found.get(&fk(&p)) {
        assert!(
            !l.fresh(Path::new(&at), *c),
            "a removed transcript is still trusted"
        );
    }
}

// A row's compaction is kept a while, then read again; a row no longer
// listed keeps nothing.
#[test]
fn compactions() {
    let cwd = tempfile::tempdir().unwrap();
    std::fs::write(cwd.path().join("window"), "400000").unwrap();
    let reads = Arc::new(Mutex::new(0));
    let reg = Registry::new();
    reg.register(Fake {
        kind: "claude",
        dir: String::new(),
        window: Some((PathBuf::from("window"), reads.clone())),
    });
    let mut l = Loader::new(reg);
    let row = || {
        let mut a = Agent {
            key: "k".into(),
            kind: Kind::from("claude"),
            past: true,
            ..Agent::default()
        };
        a.job.cwd = s(cwd.path());
        a
    };
    let t = now();
    let mut a = vec![row()];
    l.compactions(&mut a, &[], t);
    assert_eq!(a[0].compaction.window, 400_000);
    std::fs::write(cwd.path().join("window"), "300000").unwrap();
    let mut b = vec![row()];
    l.compactions(&mut b, &[], t + 1000);
    assert_eq!(b[0].compaction.window, 400_000, "kept for a while");
    l.compactions(&mut b, &[], t + COMPACT_EVERY);
    assert_eq!(b[0].compaction.window, 300_000, "read again");
    assert_eq!(*reads.lock().unwrap(), 2);
    l.compactions(&mut [], &[], t);
    assert!(l.compact.is_empty(), "a row no longer listed keeps nothing");
}

// A process's environment is read once while it's the same process.
#[test]
fn env_of_read_once_per_process() {
    let me = std::process::id() as Pid;
    if rush_sys::proc::env(me).is_empty() {
        return; // no process environments here
    }
    let start = now() - MINUTE;
    let mut l = loader();
    l.prev_tab = Some(Arc::new(table(vec![proc_at(me, 1, "x", start)])));
    assert!(l.env_of(me).is_some(), "not read");
    let st = l.prev_tab.as_ref().unwrap().procs[&me].start;
    l.envs.insert(me, (st, vec!["KEPT=1".into()]));
    assert_eq!(l.env_of(me).unwrap(), ["KEPT=1"]);
    l.prev_tab = Some(Arc::new(table(vec![proc_at(me, 1, "x", start + 1000)])));
    assert_ne!(
        l.env_of(me).unwrap(),
        ["KEPT=1"],
        "another process given the first's environment"
    );
}

#[test]
fn stuck() {
    let t = now();
    let mut a = Agent::default();
    a.job.state = State::Working;
    a.job.updated_at = t - 31 * MINUTE;
    assert!(a.stuck(t), "quiet 31m at work should be stuck");
    a.subagents = vec![SubagentTile {
        id: "s".into(),
        mod_time: t - 6 * MINUTE,
        ..SubagentTile::default()
    }];
    assert!(
        !a.stuck(t),
        "a subagent writing 6m ago means it is not stuck"
    );
    assert_eq!(a.stuck_subs(t).len(), 1, "a subagent quiet 6m is stuck");
    a.subagents.clear();
    a.subs.workflow = t - MINUTE;
    assert!(
        !a.stuck(t),
        "a workflow's agent writing 1m ago means it is not stuck"
    );
    a.subs.workflow = 0;
    a.job.state = State::Done;
    assert!(!a.stuck(t), "a finished agent is never stuck");
}

#[test]
fn stuck_subs_running_a_command() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("agent-s.jsonl");
    let t = now();
    let call = |id: &str| {
        format!(
            r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"{id}","name":"Bash","input":{{}}}}]}}}}"#
        )
    };
    let result = |id: &str| {
        format!(
            r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"{id}","content":"ok"}}]}}}}"#
        )
    };
    let write = |lines: &[String]| std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    // Each quiet time is one of its own: the answer for a mod time is kept.
    let stuck = |quiet: Ms| {
        let a = Agent {
            subagents: vec![SubagentTile {
                id: "s".into(),
                path: s(&path),
                mod_time: t - quiet,
                ..SubagentTile::default()
            }],
            ..Agent::default()
        };
        a.stuck_subs(t).len() == 1
    };
    write(&[call("a")]);
    assert!(
        !stuck(6 * MINUTE),
        "a subagent 6m into a command is not stuck"
    );
    assert!(stuck(31 * MINUTE), "a subagent 31m into a command is stuck");
    write(&[call("a"), call("b"), result("a")]);
    assert!(
        !stuck(7 * MINUTE),
        "one of two commands still running is not stuck"
    );
    write(&[call("a"), result("a")]);
    assert!(
        stuck(8 * MINUTE),
        "a subagent waiting on the model 8m is stuck"
    );
}

// A subagent waiting on a command it moved to the background (its result
// says so, naming a task the session still runs) waits as one running a
// command does: stuck only after STUCK_AFTER. Once the task is gone from
// the session's, it's waiting on the model.
#[test]
fn stuck_subs_waiting_on_its_background_command() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("agent-s.jsonl");
    let lines = [
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"c1","name":"Bash","input":{"command":"cargo test","run_in_background":true}}]}}"#,
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"c1","content":"Command running in background with ID: b7k2q9. Output is being written to: /tmp/b7k2q9.output"}]},"toolUseResult":{"backgroundTaskId":"b7k2q9"}}"#,
    ];
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    let t = now();
    let stuck = |quiet: Ms, task: &str| {
        let mut a = Agent {
            subagents: vec![SubagentTile {
                id: "s".into(),
                path: s(&path),
                mod_time: t - quiet,
                ..SubagentTile::default()
            }],
            ..Agent::default()
        };
        a.job.running = vec![rush_core::agent::Task {
            id: task.into(),
            kind: "shell".into(),
            label: "cargo test".into(),
            started_at: t - quiet,
        }];
        a.stuck_subs(t).len() == 1
    };
    assert!(
        !stuck(6 * MINUTE, "b7k2q9"),
        "a subagent 6m into waiting on its background command is stuck"
    );
    assert!(
        !stuck(29 * MINUTE, "b7k2q9"),
        "a subagent 29m into waiting on its background command is stuck"
    );
    assert!(
        stuck(31 * MINUTE, "b7k2q9"),
        "a subagent 31m into waiting on its background command isn't stuck"
    );
    assert!(
        stuck(7 * MINUTE, "other"),
        "its command no longer runs: waiting on the model 7m is stuck"
    );
}

// A host started again after a run last wrote killed the run: its call
// has no result and never will. It's stopped, not a running tile, so
// nothing is told it went quiet; a run written since the restart runs.
// The tile says how deep the run is.
#[test]
fn a_restart_stops_its_subagents() {
    let d = tempfile::tempdir().unwrap();
    let (reg, p) = claude_reg(d.path());
    let tr = reg.transcript_path("claude", &p, "/work/app", "sid1");
    let sub = Path::new(&tr).with_extension("").join("subagents");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(
        &tr,
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Agent","input":{"description":"cutover"}}]}}"#.to_string() + "\n",
    )
    .unwrap();
    std::fs::write(
        sub.join("agent-a1.meta.json"),
        r#"{"toolUseId":"t1","description":"cutover","spawnDepth":1}"#,
    )
    .unwrap();
    let run = sub.join("agent-a1.jsonl");
    std::fs::write(&run, "{}\n").unwrap();
    let t = now();
    let wrote = t - 5 * MINUTE;
    std::fs::File::options()
        .write(true)
        .open(&run)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_millis(wrote as u64))
        .unwrap();
    let mut i = info("h1", "working", "/work/app", t);
    i.kind = "claude".into();
    i.session_id = "sid1".into();
    i.host_pid = 20;
    i.claude_pid = 21;
    i.proto = 3;
    i.started_at = wrote - MINUTE;
    let mut l = Loader::new(reg.clone());
    let a = l.hosted_agent(&p, &i, None, t);
    assert_eq!(a.subagents.len(), 1, "running before any restart");
    assert_eq!((a.subagents[0].depth, a.subs.direct), (1, 1));
    // Its host started again 13s after the run's last write.
    i.started_at = wrote + 13_000;
    let mut l = Loader::new(reg.clone());
    let a = l.hosted_agent(&p, &i, None, t);
    assert!(a.subagents.is_empty(), "a run the restart killed runs");
    assert_eq!(a.subs.direct, 0);
    assert!(a.stuck_subs(t).is_empty());
    // Its host as before, its agent alone started again since.
    i.started_at = wrote - MINUTE;
    let mut tab = table(vec![
        proc_at(20, 1, "rush", wrote - MINUTE),
        proc_at(21, 20, "claude", wrote + 1_000),
    ]);
    let mut l = Loader::new(reg);
    let a = l.hosted_agent(&p, &i, Some(&mut tab), t);
    assert!(
        a.pid != 0 && a.subagents.is_empty(),
        "an agent restart kept it"
    );
}

// One its host marked stalled is stuck at once.
#[test]
fn stalled_is_stuck() {
    let t = now();
    let mut a = Agent::default();
    a.job.state = State::Working;
    a.job.updated_at = t - 6 * MINUTE;
    assert!(!a.stuck(t), "stuck after 6m without a stall");
    a.stalled = t - 6 * MINUTE;
    assert!(a.stuck(t), "a stalled agent at work isn't stuck");
    a.job.state = State::Done;
    assert!(!a.stuck(t), "a finished agent is stuck");
}

// The machine's processes: the daemon, a spare, an agent's own, one in a
// terminal, an ended session's leftovers; each with what's under it.
#[test]
fn machine_rows() {
    let reg = spawn_reg();
    let mut tab = table(vec![
        proc_at(100, 1, "claude", 0),   // daemon
        proc_at(101, 100, "claude", 0), // spare pty host
        proc_at(102, 101, "claude", 0), // its spare, counted inside it
        proc_at(200, 1, "rush", 0),     // a rush host: an agent's own
        proc_at(201, 200, "claude", 0), // its agent: under it
        proc_at(300, 1, "claude", 0),   // in a terminal
        proc_at(400, 1, "zsh", 0),      // an ended session's shell
        proc_at(401, 400, "node", 0),
        proc_at(500, 1, "zsh", 0), // not an agent's
    ]);
    let args: HashMap<Pid, &str> = HashMap::from([
        (100, "claude daemon run"),
        (101, "claude --bg-pty-host x"),
        (102, "claude --bg-spare"),
        (201, "claude -p --output-format stream-json"),
        (300, "claude"),
        (
            400,
            "/bin/zsh -c source /u/.claude/shell-snapshots/s.sh && eval 'npm run dev' < /dev/null",
        ),
        (500, "zsh"),
    ]);
    let host = Agent {
        key: "default/a:h".into(),
        display_name: "my host".into(),
        pid: 200,
        ..Agent::default()
    };
    let mut cmdline = |p: &Proc| args.get(&p.pid).copied().unwrap_or("").to_string();
    let m = crate::machine::machine(&reg, "claude", &mut tab, None, &[host], &mut cmdline);
    let rows: Vec<(Pid, crate::Role, &str, usize)> = m
        .rows
        .iter()
        .map(|r| (r.pid, r.role, r.label.as_str(), r.procs))
        .collect();
    use crate::Role::*;
    assert_eq!(
        rows,
        [
            (300, Other, "claude (interactive)", 1),
            (100, Daemon, "daemon", 1),
            (200, Worker, "my host", 2),
            (101, Spare, "spare (pre-warmed, unclaimed)", 2),
            (400, Orphan, "ended session", 2),
        ]
    );
    assert_eq!(m.rows[4].cmd, "npm run dev");
    assert_eq!((m.spares, m.orphans), (1, 1));
}

// What the reaper ends: a process an agent's tool started, once the agent
// has exited and launchd adopted it; never one still under an agent.
#[test]
fn reaper() {
    let reg = spawn_reg();
    let t = now() - MINUTE;
    let agent = Agent {
        display_name: "a".into(),
        pid: 10,
        ..Agent::default()
    };
    let mut r = crate::Reaper::new();
    let before = table(vec![
        proc_at(10, 1, "claude", t),
        proc_at(11, 10, "zsh", t),
        proc_at(12, 11, "node", t),
    ]);
    assert!(
        r.scan(&reg, &before, std::slice::from_ref(&agent))
            .is_empty()
    );
    // The agent exited: its shell went with it, the server was adopted.
    let after = table(vec![proc_at(12, 1, "node", t)]);
    let left = r.scan(&reg, &after, std::slice::from_ref(&agent));
    assert_eq!(left.len(), 1);
    assert_eq!((left[0].pid, left[0].agent.as_str()), (12, "a"));
    // Told once.
    assert!(
        r.scan(&reg, &after, std::slice::from_ref(&agent))
            .is_empty()
    );
    // A pid reused by another process isn't the one noted.
    let mut r = crate::Reaper::new();
    r.scan(&reg, &before, std::slice::from_ref(&agent));
    let reused = table(vec![proc_at(12, 1, "node", t + 1000)]);
    assert!(r.scan(&reg, &reused, &[agent]).is_empty());
}

// Something a session deliberately left running under a rush host (a
// daemon its agent started) stays while that agent still runs.
#[test]
fn reaper_leaves_detached_while_running() {
    let reg = spawn_reg();
    let t = now() - MINUTE;
    let host = Agent {
        display_name: "h".into(),
        pid: 20,
        ..Agent::default()
    };
    let mut r = crate::Reaper::new();
    let tab = table(vec![
        proc_at(20, 1, "rush", t),
        proc_at(21, 20, "claude", t),
        proc_at(22, 21, "node", t),
    ]);
    assert!(r.scan(&reg, &tab, std::slice::from_ref(&host)).is_empty());
    // nohup'd: adopted by launchd while its agent still runs.
    let tab = table(vec![
        proc_at(20, 1, "rush", t),
        proc_at(21, 20, "claude", t),
        proc_at(22, 1, "node", t),
    ]);
    assert!(r.scan(&reg, &tab, std::slice::from_ref(&host)).is_empty());
    // Its agent gone: left behind.
    let tab = table(vec![proc_at(20, 1, "rush", t), proc_at(22, 1, "node", t)]);
    assert_eq!(r.scan(&reg, &tab, &[host]).len(), 1);
}

#[allow(dead_code)]
fn unused(_: SystemTime) {}

/// A stopped rush session's folder: its saved info's until its transcript
/// is priced, then the folder its transcript last worked in, inside the
/// same checkout, as Go's live list has it (fleet.go:1054; a saved info
/// with no cwdAt, as a stopped host's is). Go's `--render` said the saved
/// folder only because its one frame never priced that row.
#[test]
fn stopped_session_folder_is_where_it_last_worked() {
    let d = tempfile::tempdir().unwrap();
    let repo = d.path().join("oncure");
    checkout(&repo);
    let sub = repo.join("explorations").join("logos-6");
    std::fs::create_dir_all(&sub).unwrap();
    let t = now();
    let mut l = loader();
    let p = test_profile();
    let mut i = info("test", "stopped", &s(&repo), t);
    i.kind = "test-harness".into();
    let a = l.hosted_agent(&p, &i, None, t);
    assert_eq!(a.job.cwd, s(&repo), "not priced: its saved folder");
    l.spend.insert(
        "test/a:test".into(),
        Spend {
            dir: s(&sub).into(),
            dir_at: t - 9 * 24 * 60 * MINUTE,
            ..Spend::default()
        },
    );
    let a = l.hosted_agent(&p, &i, None, t);
    assert_eq!(
        (a.job.cwd.as_str(), a.repo.as_str(), a.branch.as_str()),
        (s(&sub).as_str(), s(&repo).as_str(), "oncure")
    );
}

/// Runs begun in the same millisecond go in the order they began to the
/// nanosecond, as Go's time.Time Born has them, and only then by id
/// (fleet.go:586 subagentTiles).
#[test]
fn subagent_tiles_order_to_the_nanosecond() {
    let born = 1_793_291_686_720;
    let run = |id: &str, ns: i64| rush_core::adapter::SubagentRun {
        id: id.into(),
        description: id.into(),
        born,
        born_ns: born * 1_000_000 + ns,
        ..Default::default()
    };
    let ids = |runs: &[rush_core::adapter::SubagentRun]| -> Vec<String> {
        subagent_tiles("/nowhere.jsonl", runs)
            .into_iter()
            .map(|t| t.id)
            .collect()
    };
    let runs = [
        run("a3daa9b82a090b4c4", 721_196),
        run("ab2e400a15c5ab68a", 74_804),
        run("a0000000000000000", 900_000),
    ];
    assert_eq!(
        ids(&runs),
        [
            "ab2e400a15c5ab68a",
            "a3daa9b82a090b4c4",
            "a0000000000000000"
        ]
    );
    // Not known to the nanosecond: the millisecond, then the id.
    let runs = [
        rush_core::adapter::SubagentRun {
            born_ns: 0,
            ..run("b", 0)
        },
        rush_core::adapter::SubagentRun {
            born_ns: 0,
            ..run("a", 0)
        },
    ];
    assert_eq!(ids(&runs), ["a", "b"]);
}

/// A Claude Code home with conversations in /work/app, each a line long.
fn convo(reg: &Registry, p: &Profile, sid: &str, text: &str) -> String {
    let tr = reg.transcript_path("claude", p, "/work/app", sid);
    std::fs::create_dir_all(Path::new(&tr).parent().unwrap()).unwrap();
    std::fs::write(
        &tr,
        format!(
            "{{\"type\":\"user\",\"cwd\":\"/work/app\",\"timestamp\":\"2026-09-29T10:00:00Z\",\"uuid\":\"u1\",\"message\":{{\"role\":\"user\",\"content\":\"{text}\"}}}}\n"
        ),
    )
    .unwrap();
    tr
}

// While only rush's sessions change, a reading makes them again and keeps
// every other row as the last whole reading made it: the same rows a
// whole reading makes. A conversation no session has written to, a
// session new, or a minute passing reads everything again.
#[test]
fn readings_keep_what_did_not_change() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().join("rush");
    std::fs::create_dir_all(&home).unwrap();
    rush_state::set_thread_dir(Some(home.canonicalize().unwrap()));
    let (reg, p) = claude_reg(&d.path().join("claude"));
    let past: Vec<String> = ["aaaaaaaa-1", "bbbbbbbb-2", "cccccccc-3"]
        .iter()
        .map(|sid| convo(&reg, &p, sid, &format!("past {sid}")))
        .collect();
    convo(&reg, &p, "dddddddd-live", "the session's");
    let t = now();
    let mut w = info("w1", "working", "/work/app", t);
    w.kind = "claude".into();
    w.session_id = "dddddddd-live".into();
    let hosts = FakeHosts::default();
    hosts.0.lock().unwrap().push(w.clone());
    let mut l = Loader::new(reg.clone());
    l.set_procs(Box::new(FakeProcs(Vec::new())));
    l.set_hosts(Box::new(hosts.clone()));
    l.watch_shared(Arc::new(rush_sys::fswait::Watcher::new()));
    l.incremental(true);
    let whole = l.load(t);
    assert!(!whole.partial, "the first reading is a whole one");
    assert_eq!(whole.agents.iter().filter(|a| a.past).count(), 3);
    let folder = host_root().join("w1");

    // The session's info rewritten: it's made again, the rest kept.
    hosts.0.lock().unwrap()[0].detail = "reading files".into();
    l.told(Some(std::slice::from_ref(&folder)));
    let part = l.load(t + 1_000);
    assert!(part.partial, "only a session changed: kept the rest");
    let alone = {
        let mut m = Loader::new(reg.clone());
        m.set_procs(Box::new(FakeProcs(Vec::new())));
        m.set_hosts(Box::new(hosts.clone()));
        m.load(t + 1_000)
    };
    assert_eq!(
        part.agents, alone.agents,
        "a kept row isn't the whole reading's"
    );
    assert_eq!(part.accounts, alone.accounts);
    let row = part.agents.iter().find(|a| a.rush).unwrap();
    assert_eq!(row.job.detail, "reading files");

    // The session's own conversation written to: still only it.
    let live = reg.transcript_path("claude", &p, "/work/app", "dddddddd-live");
    std::fs::write(&live, "{}\n{}\n").unwrap();
    l.changed(Some(&[PathBuf::from(&live)]));
    l.told(Some(std::slice::from_ref(&folder)));
    assert!(
        l.load(t + 2_000).partial,
        "its own conversation isn't a past one"
    );

    // A past conversation written to: everything is read again.
    std::fs::write(&past[1], "{}\n").unwrap();
    let projects = Path::new(&past[1]).parent().unwrap().to_path_buf();
    l.changed(Some(std::slice::from_ref(&projects)));
    l.told(Some(std::slice::from_ref(&folder)));
    assert!(!l.load(t + 3_000).partial, "a past conversation changed");

    // A session new: everything.
    let mut n = w.clone();
    n.id = "w2".into();
    n.session_id = "eeeeeeee-new".into();
    hosts.0.lock().unwrap().push(n);
    l.told(Some(&[host_root().join("w2")]));
    let snap = l.load(t + 4_000);
    assert!(!snap.partial, "a session new");
    assert_eq!(snap.agents.iter().filter(|a| a.rush).count(), 2);

    // Nothing but a minute: everything.
    assert!(l.load(t + 5_000).partial);
    assert!(
        !l.load(t + 4_000 + partial::WHOLE_EVERY).partial,
        "a minute passed"
    );

    // rush's state changed: everything.
    l.told(Some(&[rush_state::dir()]));
    assert!(!l.load(t + 4_000 + partial::WHOLE_EVERY + 1_000).partial);
    rush_state::set_thread_dir(None);
}

// A whole reading's table of rush sessions asleep or stopped holds a
// pointer for each, not the session: its spare room (987 sessions take
// 2,048 slots) costs 32 bytes a slot, not the info and row's ~2.4 KB
// (DESIGN.md "Background processes' memory").
#[test]
fn whole_reading_boxes_its_idle_rows() {
    use std::mem::size_of;
    assert_eq!(size_of::<(String, partial::IdleEntry)>(), 32);
    let unboxed = size_of::<(String, (HostInfo, Agent))>();
    assert!(unboxed >= 2_000, "an idle entry unboxed is {unboxed} bytes");
}

// A rush session blocked on a permission (its info's state blocked, an
// asking entry) needs you, the cleanup agent's in the home folder too,
// whether the process table has its host, read nothing, or wasn't read.
#[test]
fn a_hosted_session_blocked_on_an_ask_needs_you() {
    let d = tempfile::tempdir().unwrap();
    let pid = std::process::id() as i32;
    for (by, cwd) in [("", "/src/app"), ("cleanup", "/Users/me")] {
        let info = format!(
            r#"{{"id":"7ce941c8","sessionId":"7ce941c8-99bf","cwd":"{cwd}","name":"Cleanup",
            "hostPid":{pid},"claudePid":{pid},"state":"blocked","detail":"measure Xcode",
            "needs":"Bash du -xhd1 /Users/me/Library/Developer/Xcode",
            "asking":[{{"id":"a55e","call":"Bash: du -xhd1 /Users/me/Library/Developer/Xcode","reason":"Contains backslash-escaped whitespace"}}],
            "permissionMode":"default","proto":12,"gen":1,"turn":1,"kind":"claude","profile":"claude",
            "startedBy":"{by}","meta":{{"why":"19.7G free on disk"}},
            "startedAt":"2026-11-09T04:23:25+01:00","updatedAt":"2026-11-09T04:28:24+01:00"}}"#
        );
        std::fs::write(d.path().join("info.json"), info).unwrap();
        let i = crate::hostfiles::read_info(d.path()).expect("its info reads");
        assert_eq!((i.state.as_str(), i.started_by.as_str()), ("blocked", by));
        let mut l = loader();
        let mine = table(vec![Proc {
            pid,
            ..Proc::default()
        }]);
        for (what, mut tab) in [
            ("has its host", Some(mine)),
            ("read nothing", Some(table(Vec::new()))),
            ("wasn't read", None),
        ] {
            let a = l.hosted(&test_profile(), &i, tab.as_mut(), now());
            assert_eq!(a.job.state, State::Blocked, "{by} {what}");
            assert!(a.needs_you(), "{by}: a table that {what}");
            assert_eq!(a.started_by, by);
            assert_eq!(a.job.cwd, cwd);
        }
    }
}

// Emeritus: a session that retired a while ago folds into the row at the
// end of its chain of successors, its cost counted there, and that row
// names the session it took over from; one that just retired, or is open
// as a session of its own, stays a row saying it handed over; one whose
// successor isn't listed stays a row.
#[test]
fn retired_sessions_fold_into_their_successor() {
    let t = now();
    let old = t - 20 * MINUTE;
    let row = |l: &mut Loader, id: &str, name: &str, at: Ms, f: &dyn Fn(&mut HostInfo)| {
        let mut i = info(id, "stopped", "/work/app", at);
        i.name = name.into();
        f(&mut i);
        let mut a = l.hosted(&test_profile(), &i, None, t);
        a.spend.cost = 1.0;
        a
    };
    let retired = |to: &'static str| {
        move |i: &mut HostInfo| {
            i.emeritus = "retired".into();
            i.successor = to.into();
        }
    };
    let took_over = |from: &'static str, n: &'static str| {
        move |i: &mut HostInfo| {
            i.state = "idle".into();
            i.meta.insert("predecessor".into(), from.into());
            i.meta.insert("lineage".into(), n.into());
        }
    };
    let mut l = loader();
    let a = row(&mut l, "aaaa", "fix it", old, &retired("bbbb"));
    let both = |i: &mut HostInfo| {
        took_over("aaaa", "1")(i);
        retired("cccc")(i);
    };
    let b = row(&mut l, "bbbb", "fix it (2)", old, &both);
    let c = row(&mut l, "cccc", "fix it (3)", t, &took_over("bbbb", "2"));
    let lone = row(&mut l, "dddd", "gone on", old, &retired("zzzz"));
    let fresh = row(&mut l, "eeee", "just now", t - MINUTE, &retired("cccc"));
    assert_eq!(a.job.detail, "retired · handed over to its successor");
    assert_eq!(a.successor(), "bbbb");
    let got = l.fold_retired(vec![a, b, c, lone, fresh], t);
    let ids: Vec<&str> = got.iter().map(|a| a.job.id.as_str()).collect();
    assert_eq!(ids, ["cccc", "dddd", "eeee"]);
    let c = &got[0];
    let lin = c.lineage.as_deref().unwrap();
    assert_eq!(
        (
            lin.predecessor.as_str(),
            lin.name.as_str(),
            lin.handovers,
            lin.folded
        ),
        ("bbbb", "fix it (2)", 2, 2)
    );
    assert_eq!(
        c.spend.cost, 3.0,
        "the chain's cost on the row carrying it on"
    );

    // Open as a session of its own, a retired one stays a row.
    let mut l = loader();
    l.handle().unfold("aaaa");
    l.take_in();
    let a = row(&mut l, "aaaa", "fix it", old, &retired("bbbb"));
    let b = row(&mut l, "bbbb", "fix it (2)", t, &took_over("aaaa", "1"));
    let got = l.fold_retired(vec![a, b], t);
    assert_eq!(got.len(), 2);
}
