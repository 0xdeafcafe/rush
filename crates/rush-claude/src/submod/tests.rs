use super::*;

const STARTED: &str = r#"{"type":"system","subtype":"task_started","task_id":"f1","tool_use_id":"toolu_plugin_1","parent_task_id":"a1","description":"rush cache refresh","subagent_type":"fork","task_type":"local_agent"}"#;
const SAID: &str = r#"{"type":"assistant","message":{"model":"claude-haiku-4-5","usage":{"cache_read_input_tokens":31558,"cache_creation_input_tokens":501,"output_tokens":4}},"parent_tool_use_id":"toolu_plugin_1"}"#;
const DONE: &str =
    r#"{"type":"system","subtype":"task_updated","task_id":"f1","patch":{"status":"completed"}}"#;
const NOTICE: &str = r#"{"type":"system","subtype":"task_notification","task_id":"f1","tool_use_id":"toolu_plugin_1","status":"completed"}"#;
const READY: &str =
    r#"{"type":"system","subtype":"ui_log","plugin":"rush-subagents","text":"ready"}"#;
const MINE: &str = r#"{"id":"b1","description":"cargo test"}"#;
const ITS: &str = r#"{"id":"f1","description":"rush cache refresh","subagent_type":"fork"}"#;

fn list(tasks: &[&str]) -> String {
    format!(
        r#"{{"type":"system","subtype":"background_tasks_changed","tasks":[{}],"uuid":"u1","session_id":"s1"}}"#,
        tasks.join(",")
    )
}

fn take(r: &Refresher, l: &str) -> Sifted {
    r.take(l.as_bytes())
}

/// A refresher whose module is loaded, its asks in dir.
fn ready(dir: &Path) -> Refresher {
    let r = Refresher::new(dir.join("asks.json"));
    assert!(r.can().is_err(), "nothing has loaded yet");
    assert_eq!(take(&r, READY), Sifted::Drop);
    r.can().unwrap();
    r
}

/// Asks r for a refresh of a1 on a thread, has say answer once the ask is
/// written, and returns what came of it with the ask's text.
fn asked(r: &Refresher, say: impl FnOnce(&serde_json::Value)) -> Result<Refreshed, String> {
    std::thread::scope(|s| {
        let t = s.spawn(|| r.refresh("a1", Ms::MAX));
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let ask = loop {
            assert!(std::time::Instant::now() < deadline, "no ask was written");
            if let Ok(b) = std::fs::read(&r.path)
                && let Ok(v) = serde_json::from_slice::<serde_json::Value>(&b)
            {
                break v[0].clone();
            }
            std::thread::yield_now();
        };
        say(&ask);
        t.join().unwrap()
    })
}

/// One refresh as Claude Code tells of it: what it read and wrote comes
/// back, and none of its lines go on.
#[test]
fn a_refresh_is_read_and_goes_no_further() {
    let nameless = STARTED.replace(r#""parent_task_id":"a1","#, "");
    for started in [STARTED, &nameless] {
        let dir = tempfile::tempdir().unwrap();
        let r = ready(dir.path());
        assert_eq!(take(&r, &list(&[MINE])), Sifted::Pass);
        let got = asked(&r, |ask| {
            assert_eq!(ask["agent"], "a1");
            assert_eq!(ask["before"], Ms::MAX, "as long as its cache lives");
            for l in [
                &list(&[MINE, ITS]),
                started,
                SAID,
                r#"{"type":"user","message":{"content":[]},"parent_tool_use_id":"toolu_plugin_1"}"#,
            ] {
                assert_eq!(take(&r, l), Sifted::Drop, "{l}");
            }
            assert_eq!(r.busy(), ["f1"]);
            for l in [DONE, NOTICE, &list(&[MINE])] {
                assert_eq!(take(&r, l), Sifted::Drop, "{l}");
            }
        })
        .unwrap();
        assert_eq!((got.read, got.wrote, got.output), (31_558, 501, 4));
        assert!(got.at > 0);
        assert!(r.busy().is_empty());
        assert!(!r.path.exists(), "an ask is left");
    }
}

/// What else can come of an ask.
#[test]
fn a_refresh_that_went_wrong_says_why() {
    type Say = fn(&Refresher, i64);
    let cases: [(Say, &str); 5] = [
        (
            |r, n| {
                let l = READY.replace("ready", &format!("no {n} it is gone"));
                assert_eq!(take(r, &l), Sifted::Drop);
            },
            "it is gone",
        ),
        (
            |r, _| {
                take(r, STARTED);
                take(r, DONE);
            },
            "it made no request",
        ),
        (
            |r, _| {
                take(r, STARTED);
                take(
                    r,
                    &DONE.replace(
                        r#""status":"completed""#,
                        r#""status":"failed","error":"overloaded""#,
                    ),
                );
            },
            "it failed: overloaded",
        ),
        (|r, _| r.end(), "the session ended"),
        (
            |r, _| {
                assert_eq!(
                    r.refresh("a1", Ms::MAX).unwrap_err(),
                    "one is under way for it"
                );
                r.end();
            },
            "the session ended",
        ),
    ];
    for (say, want) in cases {
        let dir = tempfile::tempdir().unwrap();
        let r = ready(dir.path());
        let got = asked(&r, |ask| say(&r, ask["n"].as_i64().unwrap()));
        assert_eq!(got.unwrap_err(), want);
        assert!(!r.path.exists(), "{want}: an ask is left");
    }
}

/// The session's own lines go on as they are, whatever they say; a list
/// that did change goes on without the refresh.
#[test]
fn the_sessions_own_lines_go_on() {
    let dir = tempfile::tempdir().unwrap();
    let r = ready(dir.path());
    take(&r, STARTED);
    for l in [
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"\"description\":\"rush cache refresh\" toolu_plugin_1"}]},"parent_tool_use_id":null}"#,
        r#"{"type":"assistant","message":{},"parent_tool_use_id":"toolu_plugin_2"}"#,
        r#"{"type":"system","subtype":"task_started","task_id":"a2","description":"look","subagent_type":"fork"}"#,
        r#"{"type":"system","subtype":"task_started","task_id":"a3","description":"rush cache refresh","subagent_type":"general-purpose"}"#,
        r#"{"type":"system","subtype":"task_updated","task_id":"a2","patch":{"status":"completed"}}"#,
        r#"{"type":"system","subtype":"ui_log","plugin":"another","text":"ready"}"#,
        r#"{"type":"stream_event","event":{}}"#,
        r#"{"type":"result","subtype":"success"}"#,
        "not json",
    ] {
        assert_eq!(take(&r, l), Sifted::Pass, "{l}");
    }
    // The command's own start, with a refresh beside it.
    let Sifted::Instead(b) = take(&r, &list(&[ITS, MINE])) else {
        panic!("the list went on whole, or not at all")
    };
    assert_eq!(String::from_utf8(b).unwrap(), list(&[MINE]));
    assert_eq!(take(&r, &list(&[])), Sifted::Pass, "the command ended");
}

/// A session that keeps no caches, or whose Claude Code has no modules.
#[test]
fn none_can_be_asked_without_the_module() {
    let r = Refresher::default();
    assert!(r.can().unwrap_err().contains("without rush's module"));
    assert!(r.refresh("a1", Ms::MAX).is_err());
    let dir = tempfile::tempdir().unwrap();
    let r = Refresher::new(dir.path().join("asks.json"));
    assert!(r.can().unwrap_err().contains("didn't load"));
}

/// Across an upgrade of rush the module needs no word of its own again,
/// and a refresh that was under way stays hidden.
#[test]
fn an_upgrade_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let r = ready(dir.path());
    take(&r, STARTED);
    let b = serde_json::to_string(&r.kept()).unwrap();
    let r = Refresher::taken(serde_json::from_str(&b).unwrap());
    r.can().unwrap();
    assert_eq!(take(&r, NOTICE), Sifted::Drop);
    // One a build that had none passes on.
    let r = Refresher::taken(serde_json::from_str("{}").unwrap());
    assert!(r.can().is_err());
}

/// The plugin is written once by what it says, and mended.
#[test]
fn the_module_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let root = install(dir.path()).unwrap();
    let main = root.join("hooks/register.ts");
    let text = std::fs::read_to_string(&main).unwrap();
    assert!(
        text.contains(&format!("MARK = '{MARK}'")),
        "the two marks differ"
    );
    assert!(text.contains(ENV));
    let v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join(".claude-plugin/plugin.json")).unwrap())
            .unwrap();
    assert_eq!(format!(r#""plugin":{}"#, v["name"]).as_bytes(), NAMED);
    std::fs::write(&main, "half").unwrap();
    assert_eq!(install(dir.path()).unwrap(), root);
    assert_eq!(std::fs::read_to_string(&main).unwrap(), text);
}

/// A fork's transcript is cut down to its own request, one under way and
/// every other subagent's let be.
#[test]
fn a_refreshs_transcript_keeps_only_its_cost() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let copy = concat!(
        r#"{"type":"user","message":{"content":"look"}}"#,
        "\n",
        r#"{"type":"assistant","message":{"id":"m1","usage":{"input_tokens":5}}}"#,
        "\n",
    );
    let begins = r#"{"type":"assistant","message":{"model":"<synthetic>","content":[{"type":"tool_use","id":"x","name":"Agent","input":{"description":"rush cache refresh"}}]}}"#;
    let own =
        r#"{"type":"assistant","message":{"id":"m9","usage":{"cache_read_input_tokens":31558}}}"#;
    let fork = format!("{copy}{begins}\n{{\"type\":\"user\"}}\n{own}\n");
    let write = |id: &str, desc: &str, text: &str| {
        std::fs::write(d.join(format!("agent-{id}.jsonl")), text).unwrap();
        std::fs::write(
            d.join(format!("agent-{id}.meta.json")),
            format!(r#"{{"agentType":"fork","description":"{desc}"}}"#),
        )
        .unwrap();
    };
    write("a1", "look", copy);
    write("f1", MARK, &fork);
    write("f2", MARK, &fork);
    write("f3", MARK, copy);
    tidy(d, &["f2".to_string()]);
    let read = |id: &str| std::fs::read_to_string(d.join(format!("agent-{id}.jsonl"))).unwrap();
    let listed = |id: &str| d.join(format!("agent-{id}.meta.json")).exists();
    assert_eq!((read("a1").as_str(), listed("a1")), (copy, true));
    assert_eq!((read("f1"), listed("f1")), (format!("{own}\n"), false));
    assert_eq!((read("f2"), listed("f2")), (fork.clone(), true));
    assert_eq!(
        (read("f3").as_str(), listed("f3")),
        (copy, true),
        "where it begins isn't known"
    );
}

/// What a fork is told of instruction files that changed since its subagent
/// was started is left out, and nothing else is: run as Claude Code would,
/// by Node, where there is one that reads TypeScript.
#[test]
fn a_refresh_leaves_out_changed_instruction_files() {
    const RUN: &str = r#"
const { register } = await import(process.argv[1])
const on = {}
register((name, a, b) => { on[name] = b ?? a })
const agents = [{ id: 'a1', taskStatus: 'running' }, { id: 'a2', taskStatus: 'completed' }]
const got = {}
let tick, asks
const $ = {
  env: { get: async () => 'asks' },
  fs: { read: async () => JSON.stringify(asks) },
  ui: { log: (t) => { got.log = t } },
  clock: { now: async () => 0, every: (_, f) => { tick = f; return { cancel() {} } } },
  agent: {
    list: async () => agents,
    spawn: async (s) => {
      const id = 'f' + agents.length
      agents.push({ id, description: s.description })
      got['spawning ' + id] = await told(id, CHANGED)
      return { agentId: id }
    },
  },
}
const told = async (agentId, text) =>
  (await on['prompt.attachment']($, { type: 'instructions', agentId, text }, async (e) => ({ text: e.text }))).text
const CHANGED = 'Instruction files were re-read after compaction; these differ'
const FIRST = 'Codebase and user instructions are shown below.'
await on['turn.complete']($, { agentId: 'a1' }, async () => {})
asks = [{ n: 1, agent: 'a1', before: 1 }]
await tick()
got.fork = await told('f2', CHANGED)
got.gone = await told('f2', 'Instructions no longer present: /a/CLAUDE.md')
got.agent = await told('a1', CHANGED)
got.main = await told(undefined, CHANGED)
asks = [{ n: 2, agent: 'a2', before: 1 }]
$.agent.spawn = async () => ({ agentId: 'f9' })
await tick()
got.copied = await Promise.all([told('f9', FIRST), told('f9', CHANGED)])
console.log(JSON.stringify(got))
"#;
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/submod/register.ts");
    let node = |args: &[&str]| std::process::Command::new("node").args(args).output();
    if !node(&["--input-type=module-typescript", "-e", "let x: number = 1"])
        .is_ok_and(|o| o.status.success())
    {
        eprintln!("no Node that reads TypeScript: not run");
        return;
    }
    let out = node(&["--input-type=module", "-e", RUN, path.to_str().unwrap()]).unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    let got: serde_json::Value = serde_json::from_slice(&out.stdout).expect(&err);
    let changed = "Instruction files were re-read after compaction; these differ";
    assert_eq!(
        got,
        json!({
            "spawning f2": null,
            "fork": null,
            "gone": null,
            "agent": changed,
            "main": changed,
            // Its subagent's own, which this process had not sent yet.
            "copied": ["Codebase and user instructions are shown below.", changed],
        })
    );
}
