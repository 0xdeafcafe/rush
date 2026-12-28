//! Stopping a task and moving one to the background, the processes under
//! an opened one, the files a command writes standing for its output, and
//! the chain's command running now: after Go's internal/ui/jobs_test.go
//! (TestJobDock's keys, TestJobUsage, TestOpenedJobEmptyFile,
//! TestJobOutputOnlyLiveFile) and rushmode.go's pick hints (:3800-3813).

use std::sync::Arc;

use rush_core::event::{
    Event, Message, Part, PartKind, TaskDone, TaskKind, TaskStarted, TaskUpdated,
};
use rush_core::tool::{Call, Input, Kind as ToolKind};

use super::host::{Fake, Hosts, Op, set_hosts};
use super::jobprocs::{JobProcs, ProcRow};
use super::tests::flash;
use super::tests_jobs::{background, dump, open, open_as, pick};
use super::tests_subs::NOW;
use super::tests_subview::{KEY, press};
use super::{conn, running};
use crate::model::Model;
use crate::screens::session_cards::ModelCards;

/// A dev server whose own output file is empty, its output in the file
/// its command sends it to, and another it wrote at its start and left,
/// with what its processes use: its rows under its step against Go's
/// background view, at 80, 120 and 200 columns, shut and opened (testdata
/// dumped from Go's jobLines for the same session and process table): the
/// task's block but its own row, which is the step's, and the lead the
/// view drew it with.
#[test]
fn the_files_and_processes_against_gos() {
    let d = tempfile::tempdir().unwrap();
    let mut m = super::tests_subview::model(&d);
    m.session.as_mut().unwrap().sess = rush_convo::Session::new();
    let dir = d.path().to_string_lossy().into_owned();
    m.session.as_mut().unwrap().sess.info.cwd = dir.clone();
    let at = |ms: i64| std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms as u64);
    for (name, body, ago) in [
        ("dev.log", "ready on :3000\nGET / 200\n", 5_000),
        ("boot.txt", "", 50_000),
    ] {
        let p = d.path().join(name);
        std::fs::write(&p, body).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(at(NOW - ago))
            .unwrap();
    }
    bash(
        &mut m,
        "t2",
        "echo go > boot.txt; npm run dev -- --port 3000 > dev.log 2>&1",
        NOW - 60_000,
    );
    task(&mut m, "b2", "t2", "npm run dev", true, NOW - 60_000);
    super::subs::kick(&mut m, KEY);
    running::sync(&mut m, KEY);
    let row = |pid, comm: &str, cpu, mb: u64| ProcRow {
        pid,
        comm: comm.into(),
        cmd: comm.into(),
        cpu,
        footprint: mb << 20,
    };
    conn(&mut m, KEY).runs.procs = JobProcs {
        pids: [("b2".to_string(), 12)].into(),
        usage: [("b2".to_string(), (302 << 20, 25.0))].into(),
        trees: [(
            "b2".to_string(),
            vec![row(12, "zsh", 1.0, 2), row(13, "vite", 24.0, 300)],
        )]
        .into(),
        shells: Vec::new(),
    };
    let mut got = String::new();
    for opened in [false, true] {
        open_as(&mut m, "job:b2", opened);
        for w in [80, 120, 200] {
            got += &format!("== open {opened} width {w}\n");
            got += &dump(&mut m, w);
        }
    }
    // Go's view: its task's rows but the first, without their lead.
    let mut want = String::new();
    let mut first = false;
    for l in include_str!("testdata/go_task_files.txt").lines() {
        if l.starts_with("== ") {
            want += &format!("{l}\n");
            first = true;
            continue;
        }
        let Some(t) = l.strip_prefix("job:b2|") else {
            continue;
        };
        if std::mem::take(&mut first) {
            continue;
        }
        let t = t
            .strip_prefix("│     ")
            .or_else(|| t.strip_prefix("      "))
            .unwrap_or(t);
        want += &format!("job:b2|{t}\n");
    }
    for (g, w) in got.lines().zip(want.lines()) {
        assert_eq!(g, w, "\n{got}");
    }
    assert_eq!(got.lines().count(), want.lines().count(), "\n{got}");
}

/// The background view's session in a session rush runs through fake,
/// its host new enough to move tasks to the background.
fn hosted(d: &tempfile::TempDir, fake: &Arc<Fake>) -> Model {
    let mut m = background(d);
    set_hosts(&mut m, Arc::new(fake.clone()));
    let a = m.agents[0].clone();
    let c = conn(&mut m, KEY);
    c.link = Some(fake.dial(&a).unwrap());
    c.info.proto = 3;
    m
}

/// A Bash call id running cmd, made at.
fn bash(m: &mut Model, id: &str, cmd: &str, at: i64) {
    let call = Call {
        id: id.into(),
        name: "Bash".into(),
        kind: ToolKind::Shell,
        input: Input {
            command: cmd.into(),
            ..Input::default()
        },
        ..Call::default()
    };
    m.session.as_mut().unwrap().sess.apply(
        &Event::Message(Message {
            role: "assistant".into(),
            id: format!("m-{id}"),
            parts: vec![Part {
                kind: PartKind::ToolCall,
                call: Some(Box::new(call)),
                ..Part::default()
            }],
            ..Message::default()
        }),
        at,
    );
}

/// Task id started by call, in the background or with the turn waiting.
fn task(m: &mut Model, id: &str, call: &str, label: &str, bg: bool, at: i64) {
    m.session.as_mut().unwrap().sess.apply(
        &Event::TaskStarted(TaskStarted {
            id: id.into(),
            call_id: call.into(),
            kind: TaskKind::Shell,
            label: label.into(),
            background: bg,
            ..TaskStarted::default()
        }),
        at,
    );
}

/// The keys row under the box, as the dock w wide works it out.
fn hint(m: &mut Model, w: usize) -> String {
    super::dock::dock(m, w);
    crate::sess::state(m)
        .hint
        .as_ref()
        .map(|l| l.plain())
        .unwrap_or_default()
}

fn ops(fake: &Fake) -> Vec<Op> {
    std::mem::take(&mut *fake.ops.lock().unwrap())
}

/// b on a task already in the background says so; x stops it; ctrl+b
/// moves what the turn waits on to the background, the one picked if
/// it's that; once nothing waits, ctrl+b is /btw's again; a finished one
/// has nothing to stop (TestJobDock).
#[test]
fn x_stops_and_b_backgrounds() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake);
    task(&mut m, "b3", "t3", "ls -R /", false, NOW - 1_000);
    pick(&mut m, "job:b2");
    press(&mut m, "b");
    assert_eq!(flash(&m), "that's already in the background");
    press(&mut m, "x");
    assert_eq!(flash(&m), "stopping the shell · the rest carries on");
    assert_eq!(ops(&fake), [Op::StopTask { id: "b2".into() }]);
    // Nothing picked: ctrl+b moves everything the turn waits on.
    pick(&mut m, "");
    press(&mut m, "ctrl+b");
    assert_eq!(
        flash(&m),
        "moved what the turn was waiting on to the background"
    );
    assert_eq!(ops(&fake), [Op::Background { id: String::new() }]);
    // The one picked, by its call.
    pick(&mut m, "job:b3");
    press(&mut m, "b");
    assert_eq!(
        flash(&m),
        "moved the shell to the background · the turn carries on"
    );
    assert_eq!(ops(&fake), [Op::Background { id: "t3".into() }]);
    // x on the one the turn waits on: the agent hears it was stopped.
    press(&mut m, "x");
    assert_eq!(
        flash(&m),
        "stopping the shell · Claude hears it was stopped and carries on"
    );
    assert_eq!(ops(&fake), [Op::StopTask { id: "b3".into() }]);
    // In the background now, nothing waits: ctrl+b isn't the dock's.
    m.session.as_mut().unwrap().sess.apply(
        &Event::TaskUpdated(TaskUpdated {
            id: "b3".into(),
            background: Some(true),
            ..TaskUpdated::default()
        }),
        NOW,
    );
    pick(&mut m, "");
    assert_eq!(
        super::jobkeys::job_key(&mut m, KEY, "ctrl+b", true),
        crate::frame::Out::Pass
    );
    // A finished one.
    pick(&mut m, "job:b1");
    press(&mut m, "x");
    assert_eq!(flash(&m), "that has already finished");
    assert!(ops(&fake).is_empty());
}

/// A host older than protocol 3 can't move a task; a session rush
/// doesn't run can't stop one (backgroundJob, stopJob).
#[test]
fn what_a_host_cant_do() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake);
    task(&mut m, "b3", "t3", "ls -R /", false, NOW - 1_000);
    conn(&mut m, KEY).info.proto = 2;
    pick(&mut m, "job:b3");
    press(&mut m, "b");
    assert_eq!(
        flash(&m),
        "this session's host is older than this rush · /restart it to move tasks to the background"
    );
    conn(&mut m, KEY).link = None;
    pick(&mut m, "job:b2");
    press(&mut m, "x");
    assert_eq!(
        flash(&m),
        "rush can stop a task only in a session it runs; this one is Claude Code's"
    );
    assert!(ops(&fake).is_empty());
}

/// b and x on a running command picked in the conversation do what they
/// do on its task; its hint says so (shellKey, rushmode.go:3800-3806).
#[test]
fn a_running_command_picked_in_the_conversation() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake);
    bash(&mut m, "t9", "make build", NOW - 1_000);
    let r = m
        .session
        .as_ref()
        .unwrap()
        .sess
        .turns
        .iter()
        .enumerate()
        .find_map(|(i, t)| (!t.items.is_empty()).then_some(i))
        .unwrap_or(0);
    pick(&mut m, &format!("{}:s:t9", r + 1));
    let dock = hint(&mut m, 140);
    assert!(dock.contains("x stop this command"), "{dock}");
    // Not a task yet: the call's id will do.
    press(&mut m, "b");
    assert_eq!(
        flash(&m),
        "moved the shell to the background · the turn carries on"
    );
    assert_eq!(ops(&fake), [Op::Background { id: "t9".into() }]);
    press(&mut m, "x");
    assert_eq!(
        flash(&m),
        "Claude Code hasn't said it's a task yet · try again in a moment"
    );
    task(&mut m, "b9", "t9", "make build", false, NOW);
    press(&mut m, "x");
    assert_eq!(ops(&fake), [Op::StopTask { id: "b9".into() }]);
}

/// A run picked in the dock: space watches it and x stops it alone while
/// it works; once done, space reads what it did (rushmode.go:3807-3813,
/// stopSub).
#[test]
fn a_run_picked() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake);
    m.session.as_mut().unwrap().sess.apply(
        &Event::TaskStarted(TaskStarted {
            id: "x".into(),
            call_id: "tx".into(),
            kind: TaskKind::Subagent,
            label: "review the diff".into(),
            background: true,
            ..TaskStarted::default()
        }),
        NOW,
    );
    pick(&mut m, "run:x");
    let h = hint(&mut m, 160);
    assert!(
        h.contains("see it in Subagents") && h.contains("…and say why"),
        "{h}"
    );
    press(&mut m, "x");
    assert_eq!(flash(&m), "stopping Explore · the turn carries on");
    assert_eq!(ops(&fake), [Op::StopTask { id: "x".into() }]);
    m.session.as_mut().unwrap().sess.apply(
        &Event::TaskDone(TaskDone {
            id: "x".into(),
            status: "completed".into(),
            ..TaskDone::default()
        }),
        NOW,
    );
    pick(&mut m, "run:x");
    let h = hint(&mut m, 160);
    assert!(h.contains("read what it did"), "{h}");
    press(&mut m, "x");
    assert_eq!(flash(&m), "that subagent has already finished");
}

/// What a running shell's processes use ends its row in the dock; its
/// step's output opened, the processes under it, busiest first, the MCP
/// server beside it not among them (TestJobUsage).
#[test]
fn processes_under_an_opened_task() {
    let d = tempfile::tempdir().unwrap();
    let mut m = background(&d);
    running::sync(&mut m, KEY);
    let row = |pid, comm: &str, cmd: &str, cpu, mb: u64| ProcRow {
        pid,
        comm: comm.into(),
        cmd: cmd.into(),
        cpu,
        footprint: mb << 20,
    };
    conn(&mut m, KEY).runs.procs = JobProcs {
        pids: [("b2".to_string(), 12)].into(),
        usage: [("b2".to_string(), (302 << 20, 25.0))].into(),
        trees: [(
            "b2".to_string(),
            vec![
                row(12, "zsh", "zsh -c npm run dev", 1.0, 2),
                row(13, "vite", "vite --port 3000", 24.0, 300),
            ],
        )]
        .into(),
        shells: Vec::new(),
    };
    let dock: String = running::blocks(&mut m, KEY, 110, false)
        .into_iter()
        .flat_map(|b| b.rows)
        .map(|l| l.plain())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(dock.contains("25% · 302M"), "{dock}");
    open(&mut m, "job:b2");
    let got = dump(&mut m, 110);
    let want = "job:b2|Processes · busiest first
job:b2|vite                                                                                     24%    300M
job:b2|zsh                                                                                       1%      2M
job:b2|▸ command details · d to show
";
    assert!(got.contains(want), "{got}");
    // Its details shown, each process by its words.
    conn(&mut m, KEY)
        .vs
        .open
        .insert("job-details:b2".into(), true);
    let got = dump(&mut m, 110);
    assert!(got.contains("job:b2|vite --port 3000 "), "{got}");
}

/// A shell whose own output is empty reads the files its command writes:
/// the one still being written stands for its output, named; opened, a
/// file that's there but empty says so; one written at its start and left
/// doesn't stand for it (TestOpenedJobEmptyFile, TestJobOutputOnlyLiveFile).
#[test]
fn the_files_a_command_writes() {
    let d = tempfile::tempdir().unwrap();
    let mut m = background(&d);
    let dir = d.path().to_string_lossy().into_owned();
    m.session.as_mut().unwrap().sess.info.cwd = dir.clone();
    let at = |ms: i64| std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms as u64);
    let write = |name: &str, body: &str, ms: i64| {
        let p = d.path().join(name);
        std::fs::write(&p, body).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(at(ms))
            .unwrap();
    };
    write("r6.out", "", NOW - 2_000);
    write("spec.json", "{\n}\n", NOW - 120_000);
    write("check.log", "checking a\nchecking b\n", NOW - 3_000);
    bash(
        &mut m,
        "t4",
        "git show main:spec.json > spec.json; bash run-all.sh > r6.out 2>&1; python3 check.py | tee check.log",
        NOW - 30_000,
    );
    task(&mut m, "b4", "t4", "check it", true, NOW - 30_000);
    super::subs::kick(&mut m, KEY);
    running::sync(&mut m, KEY);
    let got = dump(&mut m, 110);
    let want = "job:b4|from check.log · updated 3s ago
job:b4|│ checking a
job:b4|│ checking b
";
    assert!(got.contains(want), "{got}");
    open(&mut m, "job:b4");
    super::subs::kick(&mut m, KEY);
    running::sync(&mut m, KEY);
    let got = dump(&mut m, 110);
    assert!(
        got.contains("job:b4|from r6.out · empty so far · updated 2s ago"),
        "{got}"
    );
    // spec.json, left since its start, is named among the other files
    // but doesn't stand for the output.
    assert!(
        got.contains("job:b4|from spec.json · updated 2m ago"),
        "{got}"
    );
    assert!(got.contains("job:b4|1  {"), "a document, numbered:\n{got}");
}

/// A chain seen running says which of its commands runs now
/// (RunningPart in jobLines' facts).
#[test]
fn the_chains_command_running_now() {
    let d = tempfile::tempdir().unwrap();
    let mut m = background(&d);
    let cmd = "go vet ./... && go test ./internal/ui && echo ok";
    bash(&mut m, "t5", cmd, NOW - 10_000);
    task(&mut m, "b5", "t5", "check", true, NOW - 10_000);
    let shell = rush_convo::Shell {
        command: cmd.into(),
        start: NOW - 9_000,
        kids: vec![rush_convo::ShellProc {
            pid: 40,
            args: vec!["go".into(), "test".into(), "./internal/ui".into()],
            start: NOW - 5_000,
            kids: Vec::new(),
        }],
        ..Default::default()
    };
    m.session.as_mut().unwrap().sess.watch_shells(&[shell], NOW);
    let got = dump(&mut m, 110);
    assert!(got.contains("job:b5|▸ 2/3 go test ./internal/ui"), "{got}");
}

/// A finished task's rows are drawn once and kept until what they're
/// drawn from changes (jobRowsKey).
#[test]
fn finished_rows_are_kept() {
    let d = tempfile::tempdir().unwrap();
    let mut m = background(&d);
    let first = dump(&mut m, 120);
    let r = &conn(&mut m, KEY).runs;
    {
        let mut memo = r.job_rows.lock().unwrap();
        assert!(memo.contains_key("b1") && !memo.contains_key("b2"));
        // What's kept is what's drawn.
        for e in memo.values_mut() {
            e.mark_for_test();
        }
    }
    let again = dump(&mut m, 120);
    assert_ne!(first, again, "the kept rows weren't used");
    assert!(again.contains("(kept)"), "{again}");
    // Another width draws them again.
    assert!(!dump(&mut m, 100).contains("(kept)"));
}

/// The agents a command ran, found among the sessions rush hosted for
/// it: each read whole, a row each under the step that ran them; one in
/// another format is read by its own adapter (SetChildren, spawnRun.view,
/// TestFanOutFollowed).
#[test]
fn a_command_that_ran_several_agents() {
    use crate::spawns::SpawnRun;
    let d = tempfile::tempdir().unwrap();
    let mut m = background(&d);
    bash(&mut m, "t7", "run a & run b & wait", NOW - 20_000);
    let lines = super::tests_subview::X_LINES
        .join("\n")
        .replace("\"isSidechain\":true", "\"isSidechain\":false")
        + "\n";
    for (id, kind) in [("s1", "claude"), ("s2", "claude"), ("s3", "codex")] {
        let p = d.path().join(format!("{id}.jsonl"));
        std::fs::write(&p, &lines).unwrap();
        conn(&mut m, KEY).runs.spawns.insert(
            id.into(),
            SpawnRun {
                step: if kind == "codex" { "t8" } else { "t7" }.into(),
                kind: kind.into(),
                name: "Claude Code".into(),
                prompt: format!("review lens {id}"),
                path: p.to_string_lossy().into_owned(),
                born: NOW - 19_000,
                live: id == "s1",
                ..Default::default()
            },
        );
    }
    super::subs::kick(&mut m, KEY);
    super::subs::refresh(&mut m, KEY);
    let v = m.session.as_ref().unwrap();
    let kids = &v.o.kids["t7"];
    assert_eq!(kids.len(), 2);
    assert!(
        kids.iter()
            .all(|k| k.sess.as_ref().is_some_and(|s| !s.steps().is_empty())),
        "a kid's session wasn't read"
    );
    let o = rush_convo::Options {
        width: 110,
        now: NOW,
        ..v.o.clone()
    };
    let out = rush_convo::render::plain(&rush_convo::Renderer::new().render(&v.sess, &o));
    assert_eq!(out.matches("⇉ review lens s").count(), 2, "{out}");
    assert!(out.contains("2 agents"), "{out}");
    // The one in another format was asked of its adapter: none here, so
    // it reads as empty, and isn't asked again until it grows.
    assert!(conn(&mut m, KEY).runs.full.contains_key("spawn:s3"));
}

/// The dock under the box, w wide, and its running blocks, as text.
fn dock_text(m: &mut Model, w: usize) -> String {
    let mut out: String = super::dock::dock(m, w)
        .iter()
        .map(|l| l.plain() + "\n")
        .collect();
    for b in running::blocks(m, KEY, w, false) {
        for l in b.rows {
            out += &(l.plain() + "\n");
        }
    }
    out
}

/// A Bash call the turn waits on, its chain's second command seen
/// running (no such process: nothing real is signalled).
fn chain_running(m: &mut Model, call: &str, job: &str) {
    let cmd = "go vet ./... && go test ./internal/ui && echo ok";
    bash(m, call, cmd, NOW - 10_000);
    task(m, job, call, "check", false, NOW - 10_000);
    let shell = rush_convo::Shell {
        command: cmd.into(),
        start: NOW - 9_000,
        kids: vec![rush_convo::ShellProc {
            pid: 999_999,
            args: vec!["go".into(), "test".into(), "./internal/ui".into()],
            start: NOW - 5_000,
            kids: Vec::new(),
        }],
        ..Default::default()
    };
    m.session.as_mut().unwrap().sess.watch_shells(&[shell], NOW);
    running::sync(m, KEY);
}

/// k on a running Bash call picked in the conversation kills the command
/// of its chain running now alone; p pauses it, its row says so, and p
/// again lets it go on; the keys row says what they do (shells.go
/// shellKey's k and p, killPart, pausePart, pauseWord; rushmode.go:3803;
/// render.go:2347).
#[test]
fn k_kills_and_p_pauses_the_chains_command() {
    use crate::shells::{pause_word, paused_ids};
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake);
    chain_running(&mut m, "tkp", "bkp");
    pick(&mut m, "t1:s:tkp");
    let h = hint(&mut m, 200);
    assert!(
        h.contains("x stop this command")
            && h.contains("k kill go only")
            && h.contains("p pause it")
            && h.contains("shift+x · shift+k …and say why"),
        "{h}"
    );
    press(&mut m, "k");
    assert_eq!(
        flash(&m),
        "killing go test ./internal/ui · the chain stops there (&&) and Claude hears it failed"
    );
    press(&mut m, "p");
    assert_eq!(
        flash(&m),
        "paused go · p lets it go on · the agent's timeout still counts"
    );
    assert!(paused_ids().contains("tkp"));
    assert_eq!(pause_word("tkp"), "let it go on");
    assert!(hint(&mut m, 200).contains("p let it go on"));
    // The conversation's row for the call says it's paused.
    let v = m.session.as_mut().unwrap();
    v.sync(160, NOW, 0);
    let rows = v.r.render(&v.sess, &v.o);
    let text: String = rows.iter().map(|r| r.line.plain() + "\n").collect();
    assert!(text.contains("⏸ paused"), "{text}");
    m.now += 12_400;
    press(&mut m, "p");
    assert_eq!(flash(&m), "resumed go after 12s");
    assert!(!paused_ids().contains("tkp"));
    // Neither goes through the host.
    assert!(ops(&fake).is_empty());
}

/// A running chain in the conversation is a list of its commands, each
/// with how it stands, and under them one row of keys; k skips the
/// command running now, x stops the whole chain through the host.
#[test]
fn a_running_chain_says_where_it_is_and_k_and_x_act() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake);
    chain_running(&mut m, "tck", "bck");
    let convo = |m: &mut Model| {
        let v = m.session.as_mut().unwrap();
        v.sync(160, NOW, 0);
        let rows = v.r.render(&v.sess, &v.o);
        rows.iter()
            .map(|r| r.line.plain() + "\n")
            .collect::<String>()
    };
    let got = convo(&mut m);
    let vet = got
        .lines()
        .find(|l| l.contains("✓ go vet ./..."))
        .expect(&got);
    assert!(!vet.contains('$'), "{vet}");
    assert!(got.contains("go test ./internal/ui"), "{got}");
    assert!(got.contains("○ echo ok"), "{got}");
    assert!(
        got.contains("▸ ↑ pick this step, then  enter opens it · x stops the chain"),
        "{got}"
    );
    pick(&mut m, "t1:s:tck");
    let got = convo(&mut m);
    assert!(
        got.contains("▸ enter opens it · x stops the chain") && !got.contains("pick this step"),
        "{got}"
    );
    press(&mut m, "k");
    assert_eq!(
        flash(&m),
        "killing go test ./internal/ui · the chain stops there (&&) and Claude hears it failed"
    );
    assert!(ops(&fake).is_empty(), "k signals the command, not the host");
    press(&mut m, "x");
    assert_eq!(ops(&fake), [Op::StopTask { id: "bck".into() }]);
}

/// A running command picked says the key you set opens or closes its
/// row, enter when none is (rushmode.go:3803 m.rowKey()).
#[test]
fn a_picked_commands_keys_say_your_row_key() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake);
    chain_running(&mut m, "trk", "brk");
    pick(&mut m, "t1:s:trk");
    assert!(hint(&mut m, 300).contains("enter open or close"));
    m.cfg.row_key = "space".into();
    let h = hint(&mut m, 300);
    assert!(
        h.contains("space open or close") && !h.contains("enter open"),
        "{h}"
    );
}

/// A Bash call rush ran as a script is read as its session draws; p on
/// one held at a breakpoint lets it go on from there instead of pausing
/// it (scripts.go script, goOnFromBreak; shells.go:226).
#[test]
fn p_lets_a_script_held_at_a_breakpoint_go_on() {
    use crate::shells::paused_ids;
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake);
    let cmd = "cd /src/checkout\ngo build ./...\ngo vet ./...\ngo test ./...";
    bash(&mut m, "tsc", cmd, NOW - 10_000);
    // Its files, as the gate's runner leaves them: held at line 3. The
    // shell is this test's own process, so going on signals nothing else.
    let dir = rush_state::dir().join("scripts");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("tsc.sh"), format!("{cmd}\n")).unwrap();
    let pid = std::process::id();
    std::fs::write(
        dir.join("tsc.trace"),
        format!("pid {pid} 1793190880.0\n1 1793190881.0\n2 1793190882.0\nbreak 3\n"),
    )
    .unwrap();
    // A frame reads it, off the UI (at once with no loop).
    dock_text(&mut m, 160);
    let seen = &conn(&mut m, KEY).scripts["tsc"];
    assert!(seen.live && !seen.reading);
    let read = seen.read.as_ref().expect("read as a script");
    assert_eq!((read.key.as_str(), read.run.held_at), ("tsc", 3));
    pick(&mut m, "t1:s:tsc");
    press(&mut m, "p");
    assert_eq!(flash(&m), "going on from line 3");
    assert!(!paused_ids().contains("tsc"), "not paused");
    assert_eq!(conn(&mut m, KEY).scripts["tsc"].at, 0, "read again");
    // A one-liner is never a script: nothing is read for it.
    bash(&mut m, "tone", "go test ./...", NOW - 5_000);
    dock_text(&mut m, 160);
    let one = &conn(&mut m, KEY).scripts["tone"];
    assert!(one.plain && one.read.is_none());
}

/// shift+x on a picked task waits on why; the box's edge says what enter
/// does; enter stops it through the session's host and sends what's
/// typed straight after (stopnote.go, rushmode.go:3733).
#[test]
fn shift_x_stops_and_says_why_through_the_host() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake);
    m.cards().host = Some(super::cards_host::host());
    chain_running(&mut m, "tsx", "bsx");
    pick(&mut m, "job:bsx");
    press(&mut m, "X");
    let h = dock_text(&mut m, 160);
    assert!(
        h.contains("why? told to the agent · enter stops it and sends this · esc cancels"),
        "{h}"
    );
    for c in "wrong folder".chars() {
        press(
            &mut m,
            &if c == ' ' {
                "space".into()
            } else {
                c.to_string()
            },
        );
    }
    press(&mut m, "enter");
    let got = ops(&fake);
    assert_eq!(
        got.first(),
        Some(&Op::StopTask { id: "bsx".into() }),
        "{got:?}"
    );
    assert!(
        got.iter()
            .any(|o| matches!(o, Op::Send { text, .. } if text == "wrong folder")),
        "{got:?}"
    );
}

/// A card's paste goes into the box as one paste: its chip and a space,
/// sent whole (quickask.go:249, pastes.add).
#[test]
fn a_cards_paste_is_a_chip_in_the_box() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake);
    let h = super::cards_host::host();
    (h.act)(
        &mut m,
        KEY,
        crate::screens::session_cards::Act::Paste("one\ntwo\n".into()),
    );
    let input = &conn(&mut m, KEY).input;
    let chip = crate::pastes::chip_for(1, "one\ntwo\n");
    assert_eq!(input.string(), format!("{chip} "));
    assert_eq!(input.sent(false), "one\ntwo\n ");
}

/// An agent a session's shell had rush host, once found, is listed with
/// that session from then on: its row key goes to discovery's loader,
/// which keeps it (followSpawn's LinkSpawn, spawns.go:410).
#[test]
fn a_found_spawn_is_linked_to_its_session() {
    use super::host::Spawned;
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake);
    m.agents[0].rush = true;
    m.agents[0].job.id = "rush-parent".into();
    bash(&mut m, "t9", "claude -p 'review it'", NOW - 20_000);
    let p = d.path().join("s9.jsonl");
    std::fs::write(&p, super::tests_subview::X_LINES.join("\n") + "\n").unwrap();
    *fake.spawned.lock().unwrap() = vec![Spawned {
        id: "h9".into(),
        step: "t9".into(),
        kind: "claude".into(),
        name: "Claude Code".into(),
        prompt: "review it".into(),
        transcript: p.to_string_lossy().into_owned(),
        born: NOW - 19_000,
        session_id: "0123456789abcdef".into(),
        profile: "work".into(),
        ..Spawned::default()
    }];
    let mut loader = rush_fleet::Loader::new(m.reg.clone());
    let kept = d.path().join("spawns.json");
    loader.set_links_path(kept.clone());
    m.kept::<crate::worker::FleetIn>().0 = Some(loader.handle());
    let ready = fake.spawned.lock().unwrap()[0].clone();
    {
        let mut children = fake.spawned.lock().unwrap();
        children[0].session_id.clear();
        children[0].transcript.clear();
        children[0].live = true;
        children[0].detail = "reading inputs".into();
    }
    super::subs::kick(&mut m, KEY);
    super::subs::refresh(&mut m, KEY);
    let runs = &conn(&mut m, KEY).runs;
    assert!(
        runs.subs
            .iter()
            .any(|sa| sa.id == "spawn:h9" && sa.path.is_empty())
    );
    assert_eq!(
        runs.hosted_doing("spawn:h9").as_deref(),
        Some("reading inputs")
    );
    fake.spawned.lock().unwrap()[0] = ready;
    m.now += rush_ui_base::spawns::SPAWN_EVERY;
    super::subs::kick(&mut m, KEY);
    super::subs::refresh(&mut m, KEY);
    assert_eq!(
        conn(&mut m, KEY).runs.spawns["h9"].path,
        p.to_string_lossy()
    );
    assert!(
        conn(&mut m, KEY).runs.spawns.contains_key("h9"),
        "not found"
    );
    loader.load(NOW);
    let links: std::collections::HashMap<String, String> =
        serde_json::from_slice(&std::fs::read(&kept).unwrap()).unwrap();
    assert_eq!(
        links.get("work/i:01234567").map(String::as_str),
        Some(KEY),
        "{links:?}"
    );
}

/// A Codex dynamic tool is a normalized Agent step. An unrelated shell
/// call may be nearer, or the real call may not have arrived yet.
#[test]
fn dynamic_agent_children_follow_their_own_step() {
    use super::host::Spawned;
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake);
    m.agents[0].rush = true;
    m.agents[0].job.id = "rush-parent".into();
    m.agents[0].kind = "codex".into();
    bash(&mut m, "other", "ls", NOW - 1_000);
    let child = Spawned {
        id: "h9".into(),
        step: "exec-child".into(),
        kind: "opencode".into(),
        name: "OpenCode".into(),
        prompt: "review it".into(),
        born: NOW - 1_000,
        live: true,
        ..Spawned::default()
    };
    *fake.spawned.lock().unwrap() = vec![child.clone()];
    super::subs::kick(&mut m, KEY);
    super::subs::refresh(&mut m, KEY);
    assert!(!m.session.as_ref().unwrap().o.kids.contains_key("other"));
    assert!(
        conn(&mut m, KEY)
            .runs
            .subs
            .iter()
            .any(|s| s.id == "spawn:h9")
    );
    let v = m.session.as_mut().unwrap();
    v.sess.apply(
        &Event::Message(Message {
            role: "assistant".into(),
            id: "exec-child".into(),
            parts: vec![Part {
                kind: PartKind::ToolCall,
                call: Some(Box::new(Call {
                    id: "exec-child".into(),
                    name: "run_agent".into(),
                    kind: ToolKind::Subagent,
                    input: Input {
                        agent: "opencode".into(),
                        prompt: "review it".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                })),
                ..Default::default()
            }],
            ..Default::default()
        }),
        NOW - 2_000,
    );
    let mut by_prompt = child;
    by_prompt.step.clear();
    by_prompt.id = "by-prompt".into();
    fake.spawned.lock().unwrap().push(by_prompt);
    m.now += rush_ui_base::spawns::SPAWN_EVERY;
    super::subs::kick(&mut m, KEY);
    super::subs::refresh(&mut m, KEY);
    let v = m.session.as_ref().unwrap();
    let kids = &v.o.kids["exec-child"];
    assert_eq!(kids.len(), 2);
    assert!(kids.iter().all(|c| c.live && c.spawn.prompt == "review it"));
    assert!(!v.o.kids.contains_key("other"));
}

/// Rust-only: what a session started beside this one asks you (start_agent,
/// or `rush session start --meta startedFrom=…` from its shell), and what
/// one rush hosted for it that no step's window holds asks, is a card in
/// this session. Only the latter belongs to its runs. The former is
/// called by its agent and its session's name, answered on its own host
/// and kept away while that's on its way, and opened as its own session.
#[test]
fn a_beside_sessions_ask_is_a_card_here() {
    use super::host::{SpawnAsk, Spawned};
    use crate::screens::session_cards::Act;
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake);
    m.agents[0].rush = true;
    m.agents[0].job.id = "rush-parent".into();
    let mut beside = m.agents[0].clone();
    beside.key = "glm/a:b1".into();
    beside.job.id = "b1".into();
    m.agents.push(beside);
    let p = d.path().join("s9.jsonl");
    std::fs::write(&p, super::tests_subview::X_LINES.join("\n") + "\n").unwrap();
    let ask = SpawnAsk {
        id: "call_1".into(),
        call: "Bash: rg -n Event crates".into(),
        ..SpawnAsk::default()
    };
    let spawned = |id: &str, beside: bool| Spawned {
        id: id.into(),
        kind: "claude".into(),
        name: "GLM Coding Plan in Claude Code".into(),
        title: "Rich remote web app".into(),
        prompt: "make the web app rich".into(),
        transcript: p.to_string_lossy().into_owned(),
        born: NOW - 19_000,
        live: true,
        session_id: format!("{id}-0123456789abcdef"),
        profile: "glm".into(),
        beside,
        needs: "Bash rg -n Event crates".into(),
        asking: vec![ask.clone()],
        ..Spawned::default()
    };
    // One begun an hour before any step ran: no window holds it.
    let mut unclaimed = spawned("u1", false);
    unclaimed.born = NOW - 3_600_000;
    *fake.spawned.lock().unwrap() = vec![spawned("b1", true), unclaimed];
    let look = |m: &mut Model| {
        super::subs::kick(m, KEY);
        super::subs::refresh(m, KEY);
    };
    let cards = |m: &Model| {
        (super::cards_host::host().info)(m, KEY)
            .expect("hosted")
            .sub_asks
    };
    look(&mut m);
    let r = &conn(&mut m, KEY).runs;
    assert_eq!(r.spawns.len(), 1);
    assert!(r.spawns["u1"].step.is_empty());
    assert!(r.subs.iter().any(|s| s.id == "spawn:u1"));
    assert!(!r.subs.iter().any(|s| s.id == "spawn:b1"));
    let got = cards(&m);
    let hosts: Vec<&str> = got.iter().map(|a| a.host.as_str()).collect();
    assert_eq!(hosts, ["u1", "b1"], "{got:?}");
    let a = &got[1];
    assert_eq!(
        a.who,
        "GLM Coding Plan in Claude Code · Rich remote web app"
    );
    assert!(a.answers(), "{a:?}");
    assert_eq!(
        (a.request.as_str(), a.call.as_str()),
        ("call_1", "Bash: rg -n Event crates")
    );

    let act = super::cards_host::host().act;
    act(
        &mut m,
        KEY,
        Act::AnswerSub {
            host: "b1".into(),
            request: "call_1".into(),
            allow: true,
            why: String::new(),
        },
    );
    assert_eq!(
        *fake.spawn_answers.lock().unwrap(),
        vec![("b1".into(), "call_1".into(), true, String::new())]
    );
    // Its host still lists it at the next look: the card stays away.
    m.now += 3_000;
    m.clock = Some(m.now);
    look(&mut m);
    let hosts: Vec<String> = cards(&m).into_iter().map(|a| a.host).collect();
    assert_eq!(hosts, ["u1"]);

    // Open opens its own session, not a run of this one's.
    act(&mut m, KEY, Act::OpenRun("spawn:b1".into()));
    assert_eq!(m.session.as_ref().map(|v| v.key.as_str()), Some("glm/a:b1"));
}

/// A past conversation's agents its shell ran are looked for once it's
/// read, even when the first look came before it was: the search runs
/// on every tick, not only when a reading is due (refreshSpawns,
/// spawns.go:97).
#[test]
fn a_past_conversations_spawns_are_looked_for_once_read() {
    let d = tempfile::tempdir().unwrap();
    let mut m = super::tests_subview::model(&d);
    let v = m.session.as_mut().unwrap();
    v.sess = rush_convo::Session::new();
    v.read = false;
    super::subs::refresh(&mut m, KEY);
    assert!(conn(&mut m, KEY).runs.looked.is_empty());
    // Read now: a claude -p its shell ran an hour ago, long done.
    bash(
        &mut m,
        "t9",
        "claude -p 'review the parser'",
        NOW - 3_600_000,
    );
    m.session.as_mut().unwrap().sess.apply(
        &Event::Message(Message {
            role: "user".into(),
            id: "r-t9".into(),
            parts: vec![Part {
                kind: PartKind::ToolResult,
                output: Some(Box::new(rush_core::tool::Output {
                    call_id: "t9".into(),
                    text: "done".into(),
                    ..Default::default()
                })),
                ..Part::default()
            }],
            ..Message::default()
        }),
        NOW - 3_500_000,
    );
    m.session.as_mut().unwrap().read = true;
    super::subs::refresh(&mut m, KEY);
    let looked = conn(&mut m, KEY).runs.looked.get("t9").copied();
    assert_eq!(looked.map(|l| l.0), Some(NOW), "never looked for");
    // Looked for once past its end, it's given up on after.
    m.now = NOW + 3_000;
    m.clock = Some(m.now);
    super::subs::refresh(&mut m, KEY);
    assert_eq!(
        conn(&mut m, KEY).runs.looked.get("t9").map(|l| l.1),
        Some(true)
    );
}

/// The steps a worker looked at for the agents they ran aren't looked at
/// again when the next step lands: only the new one is. The worker's word
/// is told from a look of our own by being wrong on purpose.
#[test]
fn the_workers_look_at_steps_is_kept() {
    let d = tempfile::tempdir().unwrap();
    let mut m = super::tests_subview::model(&d);
    m.session.as_mut().unwrap().sess = rush_convo::Session::new();
    bash(&mut m, "t1", "claude -p 'one'", NOW - 60_000);
    let s = &m.session.as_ref().unwrap().sess;
    let first = s.step_by_call("t1").unwrap();
    let sp = crate::worker::SpawnSteps {
        of: (s.serial(), s.step_ver()),
        ids: Vec::new(),
        seen: [(first, (s.step(first).input_len(), false))].into(),
    };
    super::subs::prime_spawns(&mut m, KEY, sp);
    bash(&mut m, "t2", "claude -p 'two'", NOW - 50_000);
    super::subs::refresh(&mut m, KEY);
    let second = m.session.as_ref().unwrap().sess.step_by_call("t2").unwrap();
    assert_eq!(conn(&mut m, KEY).runs.spawn_steps.1, vec![second]);
}
