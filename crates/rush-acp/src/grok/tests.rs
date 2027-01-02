//! Grok against a transcript of its CLI, scrubbed and trimmed: each scene
//! of testdata/grok-acp.jsonl is played back by the agent's end of the
//! pipes, and what rush says and sends is checked. "in" lines are Grok's,
//! "out" lines what it was sent.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, PipeReader, PipeWriter, Write};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use rush_core::adapter::{
    Adapter, Chooser, Conn, ContextWindower, Feature, Has, Input, KeyChecker, ModelLister,
    ModelNamer, Pricer, Profile, Said, Tagged,
};
use rush_core::agent::TokenUsage;
use rush_core::event::{Event, PartKind};
use rush_core::usage::SEVEN_DAY;
use serde_json::{Value, json};

use super::account::{quota_of, summary_of};
use super::{Grok, WINDOW, YOLO, live};
use crate::session::{Options, Session};

/// The lines of one scene of the transcript.
fn scene(name: &str) -> Vec<Value> {
    let all = include_str!("../../testdata/grok-acp.jsonl");
    let lines = all
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap());
    let out: Vec<Value> = lines
        .skip_while(|v| v["scene"] != name)
        .skip(1)
        .take_while(|v| v.get("scene").is_none())
        .collect();
    assert!(!out.is_empty(), "no scene {name}");
    out
}

/// An event as a line, or nothing for one that only repeats or streams
/// what another says.
fn line(ev: &Event) -> Option<String> {
    let under = |parent: &str| {
        if parent.is_empty() {
            String::new()
        } else {
            format!(" under {parent}")
        }
    };
    let cut = |s: &str| {
        let s = s.replace('\n', " ");
        let short: String = s.chars().take(50).collect();
        short.trim().to_string()
    };
    Some(match ev {
        Event::Message(m) => {
            let parts: Vec<String> = m
                .parts
                .iter()
                .map(|p| match p.kind {
                    PartKind::ToolCall => {
                        let c = p.call.as_deref().unwrap();
                        format!("calls {} {:?}", c.name, c.kind)
                    }
                    PartKind::ToolResult => {
                        let o = p.output.as_deref().unwrap();
                        format!("{} gives {:?}", o.call_id, cut(&o.text))
                    }
                    PartKind::Thinking => "thinks".into(),
                    _ => format!("{:?}", cut(&p.text)),
                })
                .collect();
            let hidden = if m.injected { " (injected)" } else { "" };
            let under = under(&m.parent);
            format!("{}{under}{hidden}: {}", m.role, parts.join(", "))
        }
        Event::Approval(a) => {
            let options: Vec<&str> = a.options.iter().map(|o| o.id.as_str()).collect();
            format!("asks for {}: {}", a.call.name, options.join(", "))
        }
        Event::Question(q) => {
            let options: Vec<&str> = q.asks[0].options.iter().map(|o| o.label.as_str()).collect();
            format!("asks {:?}: {}", q.asks[0].text, options.join(", "))
        }
        Event::TaskStarted(t) => format!(
            "task {} started: {:?}{}",
            t.id,
            t.label,
            if t.background {
                " in the background"
            } else {
                ""
            }
        ),
        Event::TaskUpdated(t) => format!("task {} background {:?}", t.id, t.background),
        Event::TaskDone(t) => format!("task {} {}", t.id, t.status),
        Event::Background(b) => format!("{} in the background", b.tasks.len()),
        Event::Context(c) => format!("context {} of {}", c.tokens, c.window),
        Event::TurnEnd(t) => format!(
            "turn {}: {} in, {} cached, {} out",
            t.reason, t.tokens.input, t.tokens.cache_read, t.tokens.output
        ),
        Event::Plan(p) => format!("{} to do", p.todos.len()),
        Event::Other(o) => format!("other {}", o.kind),
        _ => return None,
    })
}

struct Play {
    s: Session,
    r: BufReader<PipeReader>,
    w: PipeWriter,
    rx: Receiver<Said<()>>,
    /// Grok's own ids for rush's calls → the ids they came with.
    ids: HashMap<String, Value>,
    said: Vec<String>,
    /// Grok last asked for a tool of rush's own.
    trusted: bool,
}

impl Play {
    /// Opens a session on the scene's handshake, and gives the lines left.
    fn open(lines: Vec<Value>) -> (Play, Vec<Value>) {
        let (cr, aw) = std::io::pipe().unwrap();
        let (ar, cw) = std::io::pipe().unwrap();
        let (tx, rx) = channel();
        let o = Options {
            adapter: super::KIND.into(),
            approves: Grok::new().agent.approves,
            trusted: vec!["mcp__rush__spawn_agent".into()],
            ..Options::default()
        };
        let dialed = std::thread::spawn(move || {
            Session::dial(cr, cw, o, Arc::new(Tagged { key: (), tx })).unwrap()
        });
        let (mut r, mut w) = (BufReader::new(ar), aw);
        let mut lines = lines.into_iter();
        for method in ["initialize", "session/new"] {
            let asked = recv(&mut r);
            assert_eq!(asked["method"], method);
            assert_eq!(lines.next().unwrap()["out"]["method"], method);
            let mut answer = lines.next().unwrap()["in"].take();
            answer["id"] = asked["id"].clone();
            send(&mut w, answer);
        }
        let p = Play {
            s: dialed.join().unwrap(),
            r,
            w,
            rx,
            ids: HashMap::new(),
            said: Vec::new(),
            trusted: false,
        };
        (p, lines.collect())
    }

    /// Hears events up to one that stop takes.
    fn hear(&mut self, stop: impl Fn(&Event) -> bool) -> Event {
        loop {
            match self.rx.recv_timeout(Duration::from_secs(5)) {
                Ok(Said::Event((), ev)) => {
                    self.said.extend(line(&ev));
                    if stop(&ev) {
                        return ev;
                    }
                }
                other => panic!("{other:?} after {:#?}", self.said),
            }
        }
    }

    /// Does what rush did when it sent out, and checks it sends the same.
    fn act(&mut self, out: &Value) {
        let (s, r, w) = (&self.s, &mut self.r, &mut self.w);
        let p = &out["params"];
        let word = |v: &Value| v.as_str().unwrap().to_string();
        match out["method"].as_str() {
            Some("session/prompt") => s
                .send(Input {
                    text: word(&p["prompt"][0]["text"]),
                    ..Input::default()
                })
                .unwrap(),
            Some("session/cancel") => s.interrupt().unwrap(),
            Some(m @ ("session/set_mode" | "session/set_config_option")) => {
                // These wait for their answer.
                std::thread::scope(|t| {
                    let call = t.spawn(|| {
                        if m == "session/set_mode" {
                            s.set_mode(&word(&p["modeId"])).unwrap();
                        } else {
                            s.set_effort(&word(&p["value"])).unwrap();
                        }
                    });
                    let got = recv(r);
                    assert_eq!(got["method"], m);
                    assert_eq!(got["params"], *p);
                    send(w, json!({"id": got["id"], "result": {}}));
                    call.join().unwrap();
                });
                return;
            }
            Some(m) => panic!("{m}?"),
            // rush allows a tool of its own unasked.
            None if self.trusted => {}
            None => {
                let ev = self.hear(|e| matches!(e, Event::Approval(_) | Event::Question(_)));
                let outcome = &out["result"]["outcome"];
                match ev {
                    Event::Approval(a) => {
                        let option = match outcome.as_str() {
                            Some("approved") => live::APPROVE.to_string(),
                            Some(_) => a.options[1].id.clone(),
                            None => word(&outcome["optionId"]),
                        };
                        self.s.answer(&a.id, &option).unwrap();
                    }
                    Event::Question(q) => {
                        let answers = serde_json::from_value(out["result"]["answers"].clone())
                            .unwrap_or_default();
                        let to = self.s.answerer().unwrap();
                        to.answer_question(&q.id, &answers).unwrap();
                    }
                    _ => unreachable!(),
                }
            }
        }
        let got = recv(&mut self.r);
        for k in ["method", "params", "result"] {
            assert_eq!(got.get(k), out.get(k), "{got}");
        }
        if got.get("method").is_some() && got.get("id").is_some() {
            self.ids.insert(out["id"].to_string(), got["id"].clone());
        }
    }
}

fn recv(r: &mut impl BufRead) -> Value {
    let mut l = String::new();
    r.read_line(&mut l).unwrap();
    serde_json::from_str(&l).unwrap_or_else(|e| panic!("rush sent {l:?}: {e}"))
}

fn send(w: &mut PipeWriter, mut v: Value) {
    v["jsonrpc"] = "2.0".into();
    writeln!(w, "{v}").unwrap();
}

/// What rush says of a scene.
fn play(name: &str) -> Vec<String> {
    let (mut p, lines) = Play::open(scene(name));
    let mut settings = Vec::new();
    for l in lines {
        if let Some(out) = l.get("out") {
            if out["method"] == "session/set_mode" || out["method"] == "session/set_config_option" {
                settings.push(out["id"].clone());
            }
            p.act(out);
            continue;
        }
        let mut m = l["in"].clone();
        if m.get("method").is_none() {
            if settings.contains(&m["id"]) {
                continue; // act answered it
            }
            m["id"] = p.ids[&m["id"].to_string()].clone();
        } else if m["method"] == "session/request_permission" {
            let tool = &m["params"]["toolCall"]["rawInput"]["tool_name"];
            p.trusted = *tool == "rush__spawn_agent";
        }
        send(&mut p.w, m);
    }
    // The agent goes: what's left is said, then the session ends.
    drop(p.w);
    while let Ok(Said::Event((), ev)) = p.rx.recv_timeout(Duration::from_secs(5)) {
        p.said.extend(line(&ev));
    }
    p.said
}

#[test]
fn scenes() {
    let want = include_str!("../../testdata/grok-scenes.txt");
    let mut scenes = want.split("== ").skip(1).peekable();
    assert!(scenes.peek().is_some());
    for s in scenes {
        let (name, want) = s.split_once('\n').unwrap();
        assert_eq!(play(name).join("\n"), want.trim_end(), "{name}");
    }
}

// yolo is rush's: the agent stays in its first mode, and its asks are
// allowed once each.
#[test]
fn yolo_allows_every_ask() {
    let lines = scene("asks");
    let ask = lines
        .iter()
        .find(|l| l["in"]["method"] == "session/request_permission")
        .unwrap()["in"]
        .clone();
    let (mut p, _) = Play::open(lines);
    let mode = |p: &mut Play, want: &str| {
        let Event::Init(i) = p.hear(|e| matches!(e, Event::Init(_))) else {
            unreachable!()
        };
        assert_eq!(i.mode_id, want);
        assert_eq!(i.modes.last().unwrap().id, YOLO);
    };
    mode(&mut p, "default");
    p.s.set_mode(YOLO).unwrap();
    mode(&mut p, YOLO);
    send(&mut p.w, ask.clone());
    let got = recv(&mut p.r);
    assert_eq!(
        got["result"]["outcome"],
        json!({"optionId": "allow-once", "outcome": "selected"})
    );
    // Any other mode asks again.
    let plan = json!({"method": "session/set_mode", "params": {"modeId": "plan", "sessionId": ask["params"]["sessionId"]}});
    p.act(&plan);
    mode(&mut p, "plan");
    send(&mut p.w, ask);
    p.hear(|e| matches!(e, Event::Approval(_)));
}

// A plan Grok makes by itself is approved as any other ask is.
#[test]
fn yolo_approves_a_plan() {
    let lines = scene("plan");
    let ask = lines
        .iter()
        .find(|l| l["in"]["method"] == "_x.ai/exit_plan_mode")
        .unwrap()["in"]
        .clone();
    let (mut p, _) = Play::open(lines);
    p.s.set_mode(YOLO).unwrap();
    send(&mut p.w, ask);
    assert_eq!(recv(&mut p.r)["result"], json!({"outcome": "approved"}));
}

// A Grok with no modes of its own hears nothing of rush's.
#[test]
fn yolo_needs_no_mode_of_groks() {
    let mut lines = scene("asks");
    for l in &mut lines {
        if let Some(r) = l["in"]["result"].as_object_mut() {
            r.remove("modes");
        }
    }
    let ask = lines
        .iter()
        .find(|l| l["in"]["method"] == "session/request_permission")
        .unwrap()["in"]
        .clone();
    let (mut p, _) = Play::open(lines);
    p.s.set_mode(YOLO).unwrap();
    send(&mut p.w, ask);
    let got = recv(&mut p.r);
    assert_eq!(got["result"]["outcome"]["optionId"], "allow-once", "{got}");
    assert_eq!(mode_now(&mut p), YOLO);
}

/// The mode rush says the session is in, once it's no longer "".
fn mode_now(p: &mut Play) -> String {
    let Event::Init(i) = p.hear(|e| matches!(e, Event::Init(i) if !i.mode_id.is_empty())) else {
        unreachable!()
    };
    i.mode_id
}

#[test]
fn says_whose_account_it_is() {
    let body = |v: Value| serde_json::to_vec(&v).unwrap();
    let a = summary_of(&body(
        json!({"status": "authenticated", "isAuthenticated": true,
        "userInfo": {"email": "me@example.com", "firstName": "Me"}}),
    ))
    .unwrap();
    assert!(a.signed_in);
    assert_eq!(a.email, "me@example.com");
    let a = summary_of(&body(
        json!({"status": "unauthenticated", "isAuthenticated": false}),
    ))
    .unwrap();
    assert!(!a.signed_in);
    assert!(summary_of(b"no").is_none());
}

#[test]
fn reads_the_plans_allowance() {
    let q = quota_of(
        br#"{"status":"ok","plan":"Premium","period":"weekly","usedPercent":2.5,
            "resetsAt":"2027-01-05T00:00:00Z","payAsYouGo":{"mode":"unlimited","usedCents":150}}"#,
        7,
    )
    .unwrap();
    assert_eq!((q.plan.as_str(), q.fetched_at), ("Premium", 7));
    assert_eq!(q.balance, "$1.50 beyond the plan");
    let w = &q.windows[0];
    assert_eq!((w.id.as_str(), w.percent), (SEVEN_DAY, 2.5));
    assert!(w.resets_at > 0);
    assert!(quota_of(br#"{"status":"error"}"#, 7).is_err());
}

#[test]
fn signed_in_by_a_credential_in_its_home() {
    let d = tempfile::tempdir().unwrap();
    let p = Profile {
        dir: d.path().to_string_lossy().into_owned(),
        ..Profile::default()
    };
    let auth = d.path().join("auth.json");
    for (file, ok) in [
        ("", false),
        ("{}", false),
        (r#"{"a": {"key": "", "refresh_token": ""}}"#, false),
        (r#"{"a": {"key": "k", "expires_at": 1}}"#, true),
    ] {
        std::fs::write(&auth, file).unwrap();
        assert_eq!(Grok::new().check_key(&p).is_ok(), ok, "{file}");
    }
}

#[test]
fn lists_its_own_models() {
    let d = tempfile::tempdir().unwrap();
    let p = Profile {
        dir: d.path().to_string_lossy().into_owned(),
        ..Profile::default()
    };
    let g = Grok::new();
    let ids = |p: &Profile| -> Vec<String> { g.list_models(p).into_iter().map(|m| m.id).collect() };
    assert_eq!(ids(&p), ["grok-4.7", "grok-4.6", "grok-4.5"]);
    let host = d.path().join("agent-host");
    std::fs::create_dir(&host).unwrap();
    let m = |name: &str, agent| json!({"name": name, "supportsAgent": agent, "contextTokenLimit": 300000, "clientDisplayName": "New"});
    let cache = json!({"models": {
        "grok-5": m("grok-5", true), "other-1": m("other-1", true), "grok-eyes": m("grok-eyes", false)}});
    std::fs::write(host.join("models_cache.json"), cache.to_string()).unwrap();
    let got = g.list_models(&p);
    assert_eq!(got.len(), 1);
    assert_eq!(
        (got[0].id.as_str(), got[0].note.as_str(), got[0].context),
        ("grok-5", "New", 300_000)
    );
}

#[test]
fn knows_its_models() {
    let g = Grok::new();
    let million = TokenUsage {
        input: 1_000_000,
        cache_read: 1_000_000,
        output: 1_000_000,
        ..TokenUsage::default()
    };
    for (id, name, cost) in [
        ("grok-4.7", "Grok 4.7", Some(8.5)),
        ("grok-4.7-low", "Grok 4.7-low", Some(8.5)),
        ("grok-4.5", "Grok 4.5", Some(8.3)),
        ("grok-4.70", "Grok 4.70", None),
    ] {
        assert_eq!(g.model_name(id), name);
        assert_eq!(g.cost(id, &million), cost, "{id}");
        assert_eq!(
            g.context_window(id),
            if cost.is_some() { WINDOW } else { 0 }
        );
    }
    assert_eq!(g.choices().modes.last().unwrap().id, YOLO);
    assert_eq!(g.features()[&Feature::History].is, Has::No);
}
