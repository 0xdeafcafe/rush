//! conn_test.go: a fake claude answering rush's control requests.

use std::sync::mpsc::{Receiver, channel};

use rush_core::adapter::{Said, Tagged};

use super::*;
use crate::headless::tests::fake_claude;

/// Answers rush's control requests as claude -p does: the initialize with
/// its commands, then an MCP message and a permission check for rush's own
/// tool, and any other request with its subtype echoed.
const CONTROL: &str = r#"read -r init; printf '%s\n' "$init" >> "$LOG"
echo '{"type":"control_response","response":{"subtype":"success","request_id":"rush-1","response":{"commands":[{"name":"review","description":"Review a PR","argumentHint":"<pr>","aliases":[]}]}}}'
echo '{"type":"control_request","request_id":"m-1","request":{"subtype":"mcp_message","server_name":"t","message":{"jsonrpc":"2.0","id":1,"method":"tools/list"}}}'
echo '{"type":"control_request","request_id":"p-1","request":{"subtype":"can_use_tool","tool_name":"mcp__t__draw","input":{},"tool_use_id":"tu-9"}}'
echo '{"type":"control_request","request_id":"p-2","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"},"tool_use_id":"tu-10"}}'
while read -r line; do
  printf '%s\n' "$line" >> "$LOG"
  id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\(rush-[0-9]*\)".*/\1/p')
  sub=$(printf '%s' "$line" | sed -n 's/.*"subtype":"\([a-z_]*\)".*/\1/p')
  [ -n "$id" ] || continue
  case "$sub" in
  get_context_usage) echo '{"type":"control_response","response":{"subtype":"success","request_id":"'$id'","response":{"totalTokens":1200,"maxTokens":200000}}}' ;;
  background_tasks)
    case "$line" in
    *'"tu-sub"'*) echo '{"type":"control_response","response":{"subtype":"success","request_id":"'$id'","response":{"backgrounded":true}}}' ;;
    *) echo '{"type":"control_response","response":{"subtype":"success","request_id":"'$id'","response":{"backgrounded":false}}}' ;;
    esac ;;
  *) echo '{"type":"control_response","response":{"subtype":"success","request_id":"'$id'","response":{"did":"'$sub'"}}}' ;;
  esac
done
"#;

const WAIT: Duration = Duration::from_secs(10);

fn next(rx: &Receiver<Said<u8>>) -> Event {
    match rx.recv_timeout(WAIT).expect("an event") {
        Said::Event(_, ev) => ev,
        Said::Ended(_, e) => panic!("ended: {e:?}"),
    }
}

fn want_in(path: &str, wants: &[&str]) {
    let b = std::fs::read_to_string(path).unwrap_or_default();
    for w in wants {
        assert!(b.contains(w), "{path} has {b}\nmissing {w}");
    }
}

/// Loads rush's module as Claude Code would, waits for its first ask and
/// makes the refresh it asks for, with a word of the session's own after.
const REFRESHES: &str = r#"read -r init
echo '{"type":"control_response","response":{"subtype":"success","request_id":"rush-1","response":{"commands":[]}}}'
echo '{"type":"system","subtype":"ui_log","plugin":"rush-subagents","text":"ready"}'
echo '{"type":"system","subtype":"init","session_id":"s-1","model":"m"}'
while [ ! -s "$RUSH_SUBAGENT_KEEP" ]; do sleep 0.02; done
cat "$RUSH_SUBAGENT_KEEP" > "$LOG"
echo '{"type":"system","subtype":"background_tasks_changed","tasks":[{"id":"f1","description":"rush cache refresh"}]}'
echo '{"type":"system","subtype":"task_started","task_id":"f1","tool_use_id":"toolu_plugin_1","parent_task_id":"a1","description":"rush cache refresh","subagent_type":"fork"}'
echo '{"type":"assistant","message":{"id":"m1","role":"assistant","content":[],"usage":{"cache_read_input_tokens":31558,"cache_creation_input_tokens":501,"output_tokens":4}},"parent_tool_use_id":"toolu_plugin_1"}'
echo '{"type":"system","subtype":"task_updated","task_id":"f1","patch":{"status":"completed"}}'
echo '{"type":"system","subtype":"task_notification","task_id":"f1","status":"completed"}'
echo '{"type":"system","subtype":"background_tasks_changed","tasks":[]}'
echo '{"type":"system","subtype":"task_started","task_id":"b1","tool_use_id":"tu-1","description":"make","task_type":"local_bash"}'
while read -r line; do :; done
"#;

/// A session that keeps its subagents' caches has the module, and a
/// refresh is seen by who asked for it only.
#[test]
fn refreshes_a_subagents_cache() {
    let dir = tempfile::tempdir().unwrap();
    let (bin, log) = fake_claude(dir.path(), REFRESHES);
    let tmp = dir.path().join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    let start = |keep: bool| {
        let o = StartOptions {
            dir: dir.path().display().to_string(),
            profile: crate::adapter::profile(&Account::at("x", dir.path().join("cfg"))),
            binary: bin.display().to_string(),
            temp_dir: tmp.display().to_string(),
            subagent_keep: keep,
            ..StartOptions::default()
        };
        let (tx, rx) = channel();
        let c = Claude::new()
            .start(o, Arc::new(Tagged { key: 1u8, tx }))
            .unwrap();
        (c, rx)
    };
    let args = format!("{}.args", log.display());
    let (c, rx) = start(true);
    while !matches!(next(&rx), Event::Init(_)) {}
    let root = rush_state::dir().join("claude-module");
    want_in(&args, &["--plugin-dir", &root.display().to_string()]);
    let k = c.subagent_keeper().unwrap();
    k.refresher().unwrap();
    let r = k.refresh("a1", i64::MAX).unwrap();
    assert_eq!((r.read, r.wrote, r.output), (31_558, 501, 4));
    want_in(&log.display().to_string(), &[r#""agent":"a1""#]);
    let Event::TaskStarted(t) = next(&rx) else {
        panic!("a refresh's line went on")
    };
    assert_eq!(t.id, "b1");
    c.close().unwrap();

    let (c, _rx) = start(false);
    assert!(c.subagent_keeper().unwrap().refresher().is_err());
    c.close().unwrap();
    let b = std::fs::read_to_string(&args).unwrap();
    assert!(!b.contains("--plugin-dir"), "{b}");
}

/// A session begun is resumed by its transcript, though rush was told
/// nothing began (its host died in the first turn): Claude Code refuses
/// the id of one it has. With no transcript the id is a new session's.
#[test]
fn a_transcript_left_is_resumed() {
    let dir = tempfile::tempdir().unwrap();
    let (bin, log) = fake_claude(
        dir.path(),
        "while read -r line; do :; done
",
    );
    let acct = Account::at("x", dir.path().join("cfg"));
    // Worked in through a link, as macOS's /tmp is.
    let real = std::fs::canonicalize(dir.path()).unwrap().join("work");
    std::fs::create_dir(&real).unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let cwd = link.display().to_string();
    let args = || {
        let o = StartOptions {
            dir: cwd.clone(),
            profile: crate::adapter::profile(&acct),
            binary: bin.display().to_string(),
            session_id: "s-7".into(),
            ..StartOptions::default()
        };
        let (tx, _rx) = channel();
        let c = Claude::new()
            .start(o, Arc::new(Tagged { key: 1u8, tx }))
            .unwrap();
        c.close().unwrap();
        std::fs::read_to_string(format!("{}.args", log.display())).unwrap()
    };
    let a = args();
    assert!(a.contains("--session-id") && !a.contains("--resume"), "{a}");
    for d in [&*real.to_string_lossy(), &cwd] {
        let p = acct.transcript_path(d, "s-7");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "{}").unwrap();
        let a = args();
        assert!(a.contains("--resume") && !a.contains("--session-id"), "{a}");
        std::fs::remove_file(&p).unwrap();
    }
}

/// The conn answers rush's own tools itself, keeps their traffic off the
/// tap, gives the session's commands as an event, and passes control
/// requests through.
#[test]
fn control() {
    controls(false);
}

/// The same while the system refuses the reader every thread: a tool's
/// answer comes later, and isn't lost.
#[test]
fn control_while_threads_are_refused() {
    threads::fallback(
        |_, job| {
            std::thread::spawn(job);
        },
        |_, _, _| {},
    );
    controls(true);
}

/// Tagged, whose reader thread is refused every thread from its first
/// event on when refused.
struct Refusing(Tagged<u8>, bool);

impl Sink for Refusing {
    fn event(&self, ev: Event) {
        threads::refuse_here(self.1);
        self.0.event(ev);
    }
    fn ended(&self, err: Option<adapter::Error>) {
        self.0.ended(err);
    }
}

fn controls(refused: bool) {
    let dir = tempfile::tempdir().unwrap();
    let (bin, log) = fake_claude(dir.path(), CONTROL);
    let log = log.display().to_string();
    let tapped = Arc::new(Mutex::new(Vec::<String>::new()));
    let (handled_tx, handled) = channel::<String>();
    let handled_tx = Mutex::new(handled_tx);
    let tmp = dir.path().join("tmp").display().to_string();
    let t = tapped.clone();
    let o = StartOptions {
        dir: dir.path().display().to_string(),
        profile: crate::adapter::profile(&Account::at("x", dir.path().join("cfg"))),
        binary: bin.display().to_string(),
        temp_dir: tmp.clone(),
        lean: true,
        tools: vec![ToolServer {
            name: "t".into(),
            trusted: vec!["draw".into()],
            handle: Some(Arc::new(move |msg: &RawValue| {
                let _ = lock(&handled_tx).send(msg.get().to_string());
                RawJson::new(r#"{"jsonrpc":"2.0","id":1,"result":{"tools":[]}}"#).unwrap()
            })),
            args: Vec::new(),
        }],
        agents: [(
            "p:helper".to_string(),
            RawJson::new(r#"{"description":"helps"}"#).unwrap(),
        )]
        .into(),
        prompt: "Be kind.".into(),
        allow: vec!["Bash(du:*)".into(), "Write(//t/**)".into()],
        tap: Some(Arc::new(move |l: &[u8]| {
            lock(&t).push(String::from_utf8_lossy(l).into_owned())
        })),
        ..StartOptions::default()
    };
    let (tx, rx) = channel();
    let conn = Claude::new()
        .start(o, Arc::new(Refusing(Tagged { key: 1u8, tx }, refused)))
        .unwrap();
    // Go's KeepsQuota (conn.go:341): its readings are kept by the adapter.
    assert!(conn.keeps_quota());
    let Event::Commands(c) = next(&rx) else {
        panic!("the first event isn't the commands")
    };
    assert_eq!(c.list.len(), 1);
    assert_eq!(
        (c.list[0].name.as_str(), c.list[0].argument_hint.as_str()),
        ("review", "<pr>")
    );
    let msg = handled
        .recv_timeout(WAIT)
        .expect("the tool server was asked");
    assert!(msg.contains("tools/list"), "{msg}");
    // Someone else's tool asks.
    let Event::Approval(a) = next(&rx) else {
        panic!("Bash's approval")
    };
    assert_eq!(a.id, "p-2");

    let body = conn
        .asker()
        .unwrap()
        .ask(&RawJson::new(r#"{"subtype":"get_settings"}"#).unwrap().0)
        .unwrap();
    assert!(
        body.get().contains(r#""did":"get_settings""#),
        "{}",
        body.get()
    );
    let u = conn.context_reader().unwrap().context_usage().unwrap();
    assert_eq!(u.total, 1200);
    assert_ne!(u.at, 0);
    conn.task_stopper().unwrap().stop_task("b1").unwrap();
    conn.backgrounder().unwrap().background("tu-1").unwrap();
    // A subagent's long call, moved to keep its cache: found, then not.
    let k = conn.subagent_keeper().unwrap();
    assert!(k.move_call("tu-sub").unwrap());
    assert!(!k.move_call("tu-gone").unwrap());
    assert!(k.move_call("").is_err());
    conn.responder()
        .unwrap()
        .deny("p-2", "not now", true)
        .unwrap();
    assert!(
        conn.answer("p-2", "allow").is_err(),
        "an answered request is forgotten"
    );
    // Whatever was sent is answered before it closes: the last asked.
    conn.asker()
        .unwrap()
        .ask(&RawJson::new(r#"{"subtype":"last"}"#).unwrap().0)
        .unwrap();
    conn.close().unwrap();
    assert!(matches!(rx.recv_timeout(WAIT), Ok(Said::Ended(1, _))));
    want_in(
        &log,
        &[
            r#""sdkMcpServers":["t"]"#,
            r#""mcp_response""#,
            r#""request_id":"p-1""#,
            r#""behavior":"allow""#,
            r#""subtype":"stop_task""#,
            r#""task_id":"b1""#,
            r#""tool_use_id":"tu-1""#,
            r#"{"subtype":"background_tasks","tool_use_id":"tu-sub"}"#,
            r#""message":"not now""#,
            r#""interrupt":true"#,
        ],
    );
    want_in(
        &format!("{log}.args"),
        &[
            // rush's tools, then the session's own rules (StartOptions::allow).
            "--allowedTools mcp__t__draw,Bash(du:*),Write(//t/**)",
            r#"--agents {"p:helper":{"description":"helps"}}"#,
            "--append-system-prompt Be kind.",
        ],
    );
    want_in(
        &format!("{log}.env"),
        &[
            &format!("CLAUDE_CODE_TMPDIR={tmp}/\n"),
            &format!("TMP={tmp}/\n"), // its TMPDIR, TMP and TEMP the same, ending in "/"
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1",
            "CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING=1",
        ],
    );
    let tapped = lock(&tapped);
    assert!(!tapped.is_empty(), "nothing reached the tap");
    for l in tapped.iter() {
        assert!(
            !l.contains(r#""m-1""#) && !l.contains(r#""p-1""#),
            "own traffic reached the tap: {l}"
        );
    }
}

/// A question is answered with its answers in its own input.
#[test]
fn answers_a_question() {
    let dir = tempfile::tempdir().unwrap();
    let (bin, log) = fake_claude(
        dir.path(),
        r#"read -r init
echo '{"type":"control_request","request_id":"q-1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{"questions":[{"question":"Go?","options":[{"label":"yes","preview":"ok"},{"label":"no"}]}],"metadata":{"source":"x"}},"tool_use_id":"tu-q"}}'
read -r answer; printf '%s\n' "$answer" >> "$LOG"
"#,
    );
    let (tx, rx) = channel();
    let conn = Claude::new()
        .start(
            StartOptions {
                profile: crate::adapter::profile(&Account::at("x", dir.path().join("cfg"))),
                binary: bin.display().to_string(),
                ..StartOptions::default()
            },
            Arc::new(Tagged { key: 2u8, tx }),
        )
        .unwrap();
    let Event::Question(q) = next(&rx) else {
        panic!("not a question")
    };
    assert_eq!(q.asks[0].text, "Go?");
    let answers = [("Go?".to_string(), vec!["yes".to_string()])].into();
    conn.answerer()
        .unwrap()
        .answer_question("q-1", &answers)
        .unwrap();
    assert!(matches!(rx.recv_timeout(WAIT), Ok(Said::Ended(2, None))));
    let line = std::fs::read_to_string(&log).unwrap();
    let v: Value = serde_json::from_str(line.trim()).unwrap();
    let input = &v["response"]["response"]["updatedInput"];
    assert_eq!(input["answers"]["Go?"], "yes");
    assert_eq!(input["annotations"]["Go?"]["preview"], "ok");
    assert_eq!(input["metadata"]["source"], "x");
}

/// Answers go into the question's own input: what else Claude put there
/// stays, and an answer's own keys win.
#[test]
fn answers_keep_the_question() {
    let input = RawJson::new(
        r#"{"questions":[{"question":"Go?"}],"metadata":{"source":"x"},"answers":{}}"#,
    )
    .unwrap();
    let top = RawJson::new(r#"{"answers":{"Go?":"yes"}}"#).unwrap();
    let got = over(Some(&input), &top.0);
    for want in [
        r#""questions":[{"question":"Go?"}]"#,
        r#""metadata":{"source":"x"}"#,
        r#""answers":{"Go?":"yes"}"#,
    ] {
        assert!(got.get().contains(want), "{} is missing {want}", got.get());
    }
    assert_eq!(over(None, &top.0).get(), top.get());
}

#[test]
fn own_traffic_stays_off_the_tap() {
    let tools = vec![ToolServer {
        name: "rush".into(),
        trusted: vec!["draw".into()],
        ..ToolServer::default()
    }];
    for (line, want) in [
        (
            r#"{"type":"control_request","request_id":"a","request":{"subtype":"mcp_message","server_name":"rush"}}"#,
            true,
        ),
        (
            r#"{"type":"control_request","request_id":"a","request":{"subtype":"mcp_message","server_name":"other"}}"#,
            false,
        ),
        (
            r#"{"type":"control_request","request_id":"a","request":{"subtype":"can_use_tool","tool_name":"mcp__rush__draw"}}"#,
            true,
        ),
        (
            r#"{"type":"control_request","request_id":"a","request":{"subtype":"can_use_tool","tool_name":"mcp__rush__erase"}}"#,
            false,
        ),
        (r#"{"type":"user"}"#, false),
    ] {
        assert_eq!(own_traffic(&tools, line.as_bytes()), want, "{line}");
    }
    assert!(relay_only(br#"{"type":"stream_event","event":{}}"#));
    assert!(!relay_only(br#"{"type":"assistant"}"#));
    // Tool results are only relayed, but for a subagent's: the host
    // follows which calls it waits on.
    for (line, want) in [
        (
            r#"{"type":"user","message":{"content":[]},"parent_tool_use_id":null}"#,
            true,
        ),
        (
            r#"{"type":"user","message":{"content":[]},"parent_tool_use_id":"toolu_1"}"#,
            false,
        ),
        (
            r#"{"type":"user","message":{"content":"\"parent_tool_use_id\":\"toolu_1\""},"parent_tool_use_id":null}"#,
            true,
        ),
    ] {
        assert_eq!(relay_only(line.as_bytes()), want, "{line}");
    }
}

#[test]
fn carries_another_agents_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let acct = Account::at("x", dir.path());
    let lines = [
        PreviewLine {
            role: "user".into(),
            text: "hi".into(),
            at: 1_790_000_000_000,
            ..PreviewLine::default()
        },
        PreviewLine {
            role: "assistant".into(),
            text: "hello".into(),
            ..PreviewLine::default()
        },
    ];
    write_carried(&acct, "/w", "s-9", &lines).unwrap();
    let b = std::fs::read_to_string(acct.transcript_path("/w", "s-9")).unwrap();
    let ls: Vec<Value> = b
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(ls.len(), 2);
    assert_eq!(ls[0]["parentUuid"], Value::Null);
    assert_eq!(ls[0]["message"]["content"], "hi");
    assert_eq!(ls[1]["parentUuid"], ls[0]["uuid"]);
    assert_eq!(ls[1]["message"]["model"], "<synthetic>");
    assert_eq!(ls[1]["message"]["content"][0]["text"], "hello");
    assert_eq!(ls[0]["uuid"].as_str().unwrap().len(), 36);
}

/// The context guard's hooks go beside the inbox's, each event once.
#[test]
fn context_hooks_go_beside_the_others() {
    let inbox = json!([{"matcher": "*", "hooks": [{"type": "command", "command": "inbox", "timeout": 10}]}]);
    let mut hooks = Map::new();
    hooks.insert("PostToolUse".into(), inbox.clone());
    super::context_hooks(&mut hooks, "rush gate hook");
    let matchers = |event: &str| -> Vec<String> {
        hooks[event]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| {
                format!(
                    "{} {}",
                    h["matcher"].as_str().unwrap(),
                    h["hooks"][0]["command"].as_str().unwrap()
                )
            })
            .collect()
    };
    let cases: &[(&str, &[&str])] = &[
        (
            "PreToolUse",
            &["Read|SendMessage|mcp__rush__agent_send rush gate hook"],
        ),
        (
            "PostToolUse",
            &[
                "* inbox",
                "Read|Bash|Edit|Write|MultiEdit|NotebookEdit rush gate hook",
            ],
        ),
        ("PostToolUseFailure", &["Bash rush gate hook"]),
        ("PreCompact", &["* rush gate hook"]),
        ("SessionStart", &["compact|clear rush gate hook"]),
    ];
    for (event, want) in cases {
        assert_eq!(matchers(event), *want, "{event}");
    }
    assert_eq!(hooks.len(), cases.len());
}

/// The model every subagent starts on is set in the environment only when
/// one is chosen.
#[test]
fn subagent_model_env_is_set_only_when_chosen() {
    assert_eq!(super::subagent_model_env(""), None);
    assert_eq!(super::subagent_model_env("  "), None);
    assert_eq!(
        super::subagent_model_env("sonnet").as_deref(),
        Some("CLAUDE_CODE_SUBAGENT_MODEL=sonnet")
    );
}

/// The subagents' cache life is set in the environment only when chosen.
#[test]
fn subagent_cache_env_is_set_only_when_chosen() {
    assert_eq!(super::subagent_cache_env(""), None);
    assert_eq!(super::subagent_cache_env("auto"), None);
    assert_eq!(
        super::subagent_cache_env("5m").as_deref(),
        Some("CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL=5m")
    );
    assert_eq!(
        super::subagent_cache_env("1h").as_deref(),
        Some("CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL=1h")
    );
}

// Go's shareUsage (conn.go:308-338): a reading goes once, as the login's,
// and again only when it changed or half a minute passed.
#[test]
fn shares_usage_readings_once() {
    let info = br#"{"status":"allowed","resetsAt":1790368200,"rateLimitType":"five_hour","unifiedWindows":{"five_hour":{"utilization":0.5,"resetsAt":1790368200},"seven_day":{"utilization":0.2,"resetsAt":1790521200}}}"#;
    let live = Mutex::new(crate::usage::Usage::default());
    let at = 1_000_000;
    assert!(fresh_reading(&live, "", info, at).is_none(), "no login");
    let u = fresh_reading(&live, "alex", info, at).expect("first reading");
    assert_eq!(u.account_id, "alex");
    assert!(fresh_reading(&live, "alex", info, at + 29_000).is_none());
    assert!(fresh_reading(&live, "alex", info, at + 31_000).is_some());
    let rejected = br#"{"status":"rejected","resetsAt":1790368200}"#;
    assert!(fresh_reading(&live, "alex", rejected, at + 99_000).is_none());
}

fn signed_in(dir: &std::path::Path) -> Account {
    crate::login::creds_in_files();
    let a = Account::at("", dir);
    std::fs::create_dir_all(dir).unwrap();
    crate::login::write_creds(&a, br#"{"claudeAiOauth":{"refreshToken":"r"}}"#).unwrap();
    a
}

// conn.go:33-37: a session starts in the home it last ran in when that
// home still has a sign-in, else as the login in use.
#[test]
fn start_account_picks_the_home_that_is_warm() {
    let t = tempfile::tempdir().unwrap();
    let run = Account::at("run", t.path().join("run"));
    let warm = signed_in(&t.path().join("warm"));
    let cold = t.path().join("cold");
    std::fs::create_dir_all(&cold).unwrap();
    let home = |p: &std::path::Path| p.display().to_string();
    assert_eq!(
        start_account(run.clone(), &home(&warm.config_dir)).config_dir,
        warm.config_dir
    );
    for (name, h) in [
        ("none", String::new()),
        ("no sign-in", home(&cold)),
        ("the login in use", home(&run.config_dir)),
    ] {
        assert_eq!(
            start_account(run.clone(), &h).config_dir,
            run.config_dir,
            "{name}"
        );
    }
}

// conn.go:365-367: moved once the login in use runs elsewhere; never for a
// session on a profile of its own.
#[test]
fn moved_after_the_login_in_use_changes() {
    let t = tempfile::tempdir().unwrap();
    let a = Account::at("a", t.path().join("a"));
    let b = Account::at("b", t.path().join("b"));
    assert!(!moved_off(true, &a, &a));
    assert!(moved_off(true, &b, &a));
    assert!(!moved_off(false, &b, &a));
}

/// What rush answers another model's call with, in a test: the task back.
struct Answers(Mutex<Vec<rush_core::adapter::DelegateCall>>);

impl rush_core::adapter::Delegate for Answers {
    fn run(&self, call: rush_core::adapter::DelegateCall) -> Result<String, String> {
        let out = format!("{} finished:\n\nreviewed: {}", call.agent, call.prompt);
        lock(&self.0).push(call);
        Ok(out)
    }
}

/// Another provider's model as one of Claude Code's subagent types
/// (Rust-only, others.rs): a stand-in in --agents, rush's two hooks
/// registered at initialize, and an Agent call for it answered by that
/// model: the stand-in gets a one-line task, and the call's output is the
/// model's answer, the rest of it as Claude Code wrote it.
#[test]
fn another_model_answers_an_agent_call() {
    let dir = tempfile::tempdir().unwrap();
    let (bin, log) = fake_claude(
        dir.path(),
        r#"read -r init; printf '%s\n' "$init" >> "$LOG"
echo '{"type":"control_request","request_id":"h-1","request":{"subtype":"hook_callback","callback_id":"rush-others-pre","tool_use_id":"tu-1","input":{"hook_event_name":"PreToolUse","tool_name":"Agent","tool_use_id":"tu-1","tool_input":{"subagent_type":"kimi","prompt":"review main.rs","description":"review"}}}}'
read -r pre; printf '%s\n' "$pre" >> "$LOG"
echo '{"type":"control_request","request_id":"h-2","request":{"subtype":"hook_callback","callback_id":"rush-others-post","tool_use_id":"tu-1","input":{"hook_event_name":"PostToolUse","tool_name":"Agent","tool_use_id":"tu-1","tool_input":{"subagent_type":"kimi"},"tool_response":{"status":"completed","agentId":"a-1","content":[{"type":"text","text":"ok"}]}}}}'
read -r post; printf '%s\n' "$post" >> "$LOG"
echo '{"type":"system","subtype":"init","cwd":"/work","session_id":"s-1","tools":[],"model":"m"}'
while read -r more; do printf '%s\n' "$more" >> "$LOG"; done
"#,
    );
    let answers = Arc::new(Answers(Mutex::new(Vec::new())));
    let o = StartOptions {
        dir: dir.path().display().to_string(),
        profile: crate::adapter::profile(&Account::at("x", dir.path().join("cfg"))),
        binary: bin.display().to_string(),
        others: vec![rush_core::adapter::OtherAgent {
            name: "kimi".into(),
            description: "Moonshot's; workhorse tier.".into(),
        }],
        delegate: Some(answers.clone() as rush_core::adapter::DelegateRef),
        ..StartOptions::default()
    };
    let (tx, rx) = channel();
    let conn = Claude::new()
        .start(o, Arc::new(Tagged { key: 1u8, tx }))
        .unwrap();
    // The fake says it's started once it has read both answers.
    let _ = next(&rx);
    let lines: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let init = &lines[0]["request"];
    assert_eq!(
        init["hooks"]["PreToolUse"][0]["hookCallbackIds"][0],
        "rush-others-pre"
    );
    assert_eq!(init["hooks"]["PreToolUse"][0]["matcher"], "Agent|Task");
    assert_eq!(
        init["hooks"]["PostToolUse"][0]["hookCallbackIds"][0],
        "rush-others-post"
    );
    let pre = &lines[1]["response"];
    assert_eq!(
        (pre["subtype"].as_str(), pre["request_id"].as_str()),
        (Some("success"), Some("h-1"))
    );
    let u = &pre["response"]["hookSpecificOutput"]["updatedInput"];
    assert_eq!(u["prompt"], crate::others::STAND_IN_TASK);
    assert_eq!(u["subagent_type"], "kimi");
    let post = &lines[2]["response"];
    assert_eq!(post["request_id"], "h-2");
    let out = &post["response"]["hookSpecificOutput"]["updatedToolOutput"];
    assert_eq!(
        out["content"][0]["text"],
        "kimi finished:\n\nreviewed: review main.rs"
    );
    assert_eq!(out["agentId"], "a-1");
    let calls = lock(&answers.0).clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        (calls[0].prompt.as_str(), calls[0].step.as_str()),
        ("review main.rs", "tu-1")
    );
    // The stand-in is a subagent type of its own, on the cheapest model.
    let args = std::fs::read_to_string(format!("{}.args", log.display())).unwrap();
    assert!(
        args.contains(r#""kimi":{"description":"Moonshot's; workhorse tier.""#),
        "{args}"
    );
    assert!(args.contains(r#""model":"haiku""#), "{args}");
    let _ = conn.close();
}
