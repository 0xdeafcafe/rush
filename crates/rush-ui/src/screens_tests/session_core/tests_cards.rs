//! What the cards ask of a hosted session, done on its host: the host's
//! info as the cards read it, a decisions card set aside, #slim's
//! without, a control request and its answer, a rewind and its message
//! put back, a compaction by another model, a fork, a hand-off, a reply
//! to another agent, images into the box, enter's first answer, and a
//! stop with a message as one ordered job. After Go's
//! internal/ui/rewind_test.go (TestRewindPutsMessageBack), asksheets.go
//! (askClaude, onReply), compactsheet.go (compactBy), forksheet.go
//! (start), handoff.go (handoffTo), keys.go (replyTo), clipimage.go
//! (attachImages), entersheet.go, slimsheet.go and convo/slim.go
//! (Unused), compactby.go and handoff.go (the conversation told).

use std::sync::{Arc, Mutex};

use rush_core::event::{Event, Message, Part, PartKind, Question, TurnEnd};
use rush_core::tool::{Call, Input, Kind as ToolKind};
use rush_core::usage::{Context, ContextAgent, ContextMcpTool, ContextSkill};

use super::host::{Fake, Hosts, Op, Said, set_hosts};
use super::tests::flash;
use super::tests_subs::NOW;
use super::tests_subview::KEY;
use super::{conn, core};
use crate::frame::Out;
use crate::host::Branch;
use crate::host::Fork;
use crate::host::Mode;
use crate::model::Model;
use crate::screens::session_cards::Act;
use crate::screens::session_cards::ModelCards;
use crate::screens::session_cards::compact::Summ;
use crate::screens::session_cards::rewind::Rewound;

/// The session KEY, hosted by fake and linked, its host speaking proto.
fn hosted(d: &tempfile::TempDir, fake: &Arc<Fake>, proto: i64) -> Model {
    let mut m = super::tests_subview::model(d);
    m.agents[0].job.id = "h1".into();
    m.agents[0].pid = 4242;
    set_hosts(&mut m, Arc::new(fake.clone()));
    fake.host(KEY);
    let a = m.agents[0].clone();
    let c = conn(&mut m, KEY);
    c.link = Some(fake.dial(&a).unwrap());
    c.info.proto = proto;
    m
}

fn act(m: &mut Model, a: Act) -> Out {
    (super::cards_host::host().act)(m, KEY, a)
}

fn info(m: &Model) -> crate::screens::session_cards::HostInfo {
    (super::cards_host::host().info)(m, KEY).expect("hosted")
}

fn ops(fake: &Fake) -> Vec<Op> {
    std::mem::take(&mut *fake.ops.lock().unwrap())
}

/// A conversation of n turns, each your message, a Bash call and an
/// answer.
fn turns(m: &mut Model, n: usize) {
    let s = &mut m.session.as_mut().unwrap().sess;
    *s = rush_convo::Session::new();
    for t in 1..=n {
        let at = NOW - 100_000 + t as i64 * 1_000;
        s.sent(format!("ask {t}"), Vec::new(), at);
        let call = Call {
            id: format!("c{t}"),
            name: "Bash".into(),
            kind: ToolKind::Shell,
            input: Input {
                command: format!("make step{t}"),
                ..Input::default()
            },
            ..Call::default()
        };
        let parts = vec![
            Part {
                kind: PartKind::ToolCall,
                call: Some(Box::new(call)),
                ..Part::default()
            },
            Part {
                kind: PartKind::Text,
                text: format!("did {t}"),
                ..Part::default()
            },
        ];
        s.apply(
            &Event::Message(Message {
                role: "assistant".into(),
                id: format!("m{t}"),
                parts,
                ..Message::default()
            }),
            at + 10,
        );
        s.apply(
            &Event::TurnEnd(TurnEnd {
                reason: "done".into(),
                ..TurnEnd::default()
            }),
            at + 20,
        );
    }
}

/// The host's info is what the cards read: its effort, what it goes
/// without, its modes, its open decisions, its cache, the paths its
/// rewinds left, its subagents, and its context's count with what it
/// never used.
#[test]
fn the_cards_read_the_hosts_info() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake, 9);
    let c = conn(&mut m, KEY);
    c.info.now.effort = "high".into();
    c.info.now.without = vec!["mcp__linear".into()];
    c.info.now.permission_modes = vec![Mode {
        id: "plan".into(),
        name: "Plan".into(),
        description: "looks first".into(),
    }];
    c.info.now.decisions = Some(Question {
        id: "d1".into(),
        ..Question::default()
    });
    c.info.cache_warm = NOW + 60_000;
    c.branches = vec![Branch {
        session_id: "s0".into(),
        turns: 2,
        ..Branch::default()
    }];
    let i = info(&m);
    assert_eq!(i.effort, "high");
    assert_eq!(i.without, ["mcp__linear"]);
    assert_eq!(i.permission_modes[0].id, "plan");
    assert_eq!(i.decisions.map(|q| q.id).as_deref(), Some("d1"));
    assert_eq!(i.cache_warm, NOW + 60_000);
    assert_eq!(i.branches[0].session_id, "s0");
    assert!(!i.subs.is_empty(), "the workflow's runs are its subagents");
    assert_eq!(i.unused, None);
    assert_eq!(i.conv_tokens, None);
    // A count of its context comes at a turn's end.
    let mut u = Context::default();
    u.messages.tool_results = 300;
    u.messages.assistant = 200;
    u.messages.user = 100;
    u.agents = vec![ContextAgent {
        kind: "Explore".into(),
        tokens: 900,
        ..ContextAgent::default()
    }];
    super::live::take(&mut m, KEY, 0, vec![Said::Context(Box::new(u))], false);
    let i = info(&m);
    assert_eq!(i.conv_tokens, Some((600, 300)));
    let unused = i.unused.expect("counted");
    assert_eq!(unused[0].name, "Explore");
    assert_eq!(unused[0].rules, ["Task(Explore)", "Agent(Explore)"]);
}

/// What a session never used: its MCP servers by what their loaded
/// tools cost (rush's own staying), subagents and skills, costliest
/// first; one it called isn't offered (convo/slim.go Unused).
#[test]
fn unused_is_what_it_never_called() {
    let mut s = rush_convo::Session::new();
    let call = |id: &str, name: &str, input: &str| Call {
        id: id.into(),
        name: name.into(),
        raw: rush_core::wire::RawJson::new(input).ok(),
        ..Call::default()
    };
    let parts = [
        call("x1", "mcp__github__search", "{}"),
        call("x2", "Skill", r#"{"skill":"pdf"}"#),
    ]
    .into_iter()
    .map(|c| Part {
        kind: PartKind::ToolCall,
        call: Some(Box::new(c)),
        ..Part::default()
    })
    .collect();
    s.sent("go".into(), Vec::new(), NOW);
    s.apply(
        &Event::Message(Message {
            role: "assistant".into(),
            id: "m".into(),
            parts,
            ..Message::default()
        }),
        NOW,
    );
    let tool = |name: &str, server: &str, tokens, is_loaded| ContextMcpTool {
        name: name.into(),
        server: server.into(),
        tokens,
        is_loaded,
    };
    let mut u = Context {
        mcp_tools: vec![
            tool("search", "github", 500, true),
            tool("issues", "linear.app", 300, true),
            tool("more", "linear.app", 400, false),
            tool("draw", "rush", 900, true),
        ],
        ..Context::default()
    };
    u.skills.each = vec![
        ContextSkill {
            name: "pdf".into(),
            tokens: 50,
            ..ContextSkill::default()
        },
        ContextSkill {
            name: "xlsx".into(),
            tokens: 80,
            ..ContextSkill::default()
        },
    ];
    let got: Vec<(String, String, i64, Vec<String>)> = super::unused::unused(&s, &u)
        .into_iter()
        .map(|x| (x.what, x.name, x.tokens, x.rules))
        .collect();
    assert_eq!(
        got,
        [
            (
                "MCP server".to_string(),
                "linear.app".to_string(),
                300,
                vec!["mcp__linear_app".to_string()]
            ),
            (
                "skill".into(),
                "xlsx".into(),
                80,
                vec!["Skill(xlsx)".to_string()]
            ),
        ]
    );
}

/// A decisions card set aside and #slim's choices go to the host as its
/// ops (client.go DismissDecisions, SetWithout).
#[test]
fn decisions_and_without_go_to_the_host() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake, 9);
    act(&mut m, Act::DismissDecisions("d1".into()));
    act(&mut m, Act::Without(Some(vec!["Skill(pdf)".into()])));
    act(&mut m, Act::Without(None));
    assert_eq!(
        ops(&fake),
        [
            Op::DismissDecisions("d1".into()),
            Op::Without(vec!["Skill(pdf)".into()]),
            Op::Without(Vec::new()),
        ]
    );
}

/// A control request goes to the host with an id of the UI's, and its
/// answer to whoever asked; another's answer is left be; a host older
/// than protocol 2 can't be asked (askClaude, onReply).
#[test]
fn a_control_request_and_its_answer() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake, 1);
    let h = super::cards_host::host();
    let got: Arc<Mutex<Vec<Result<serde_json::Value, String>>>> = Arc::default();
    let done = |got: &Arc<Mutex<Vec<_>>>| -> crate::screens::session_cards::Reply {
        let got = got.clone();
        Box::new(move |_m: &mut Model, r| {
            got.lock().unwrap().push(r);
            Out::Draw
        })
    };
    let req = serde_json::json!({"subtype": "export"});
    assert!(!(h.ask)(&mut m, KEY, req.clone(), done(&got)));
    assert_eq!(
        flash(&m),
        "this agent's host is older than that: it can once the host restarts (it does after resting idle)"
    );
    conn(&mut m, KEY).info.proto = 2;
    assert!((h.ask)(&mut m, KEY, req.clone(), done(&got)));
    assert_eq!(
        ops(&fake),
        [Op::Ask {
            id: "ui-1".into(),
            req: r#"{"subtype":"export"}"#.into(),
        }]
    );
    let reply = |id: &str, body| Said::Reply {
        id: id.into(),
        body,
    };
    super::live::take(
        &mut m,
        KEY,
        0,
        vec![
            reply("other-1", Ok(serde_json::json!(1))),
            reply("ui-1", Ok(serde_json::json!({"text": "hi"}))),
        ],
        false,
    );
    assert_eq!(
        *got.lock().unwrap(),
        [Ok(serde_json::json!({"text": "hi"}))]
    );
    assert!(conn(&mut m, KEY).asks.is_empty());
    // Not hosted: it says how to make it so.
    conn(&mut m, KEY).link = None;
    assert!(!(h.ask)(&mut m, KEY, req, done(&got)));
    assert_eq!(
        flash(&m),
        "that works in rush-mode sessions · /rush moves this one over"
    );
}

/// A rewind has the host carry on from the copy, says so (and that an
/// older host restarted), lets the link go, and the message goes back in
/// the box once the host is reached again (TestRewindPutsMessageBack).
#[test]
fn a_rewind_puts_the_message_back() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake, 9);
    *fake.old_host.lock().unwrap() = true;
    let left = Branch {
        from: 3,
        turns: 4,
        last: "the last".into(),
        ..Branch::default()
    };
    act(
        &mut m,
        Act::Rewind(Box::new(Rewound {
            session_id: "s2".into(),
            resume: true,
            left: left.clone(),
            draft: "try it another way".into(),
            text: "rewound to before turn 3 · the path you left is kept (/rewind)".into(),
        })),
    );
    assert_eq!(
        *fake.rewound.lock().unwrap(),
        [("h1".to_string(), "s2".to_string(), true, left)]
    );
    assert_eq!(
        flash(&m),
        "rewound to before turn 3 · the path you left is kept (/rewind) · its host was from an older rush, so it restarted on this one"
    );
    // Let go and reached again: the message is in the box.
    assert!(core(&mut m).rewound.is_empty());
    assert_eq!(conn(&mut m, KEY).input.string(), "try it another way");
    assert!(conn(&mut m, KEY).hosted());
}

/// A rewind of the session beside the list gives its box the keys once
/// the message is back in it (onHostOpen's paneFocus = true): it's
/// opened.
#[test]
fn a_rewind_beside_the_list_gives_the_box_the_keys() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake, 9);
    m.pane = m.session.take();
    act(
        &mut m,
        Act::Rewind(Box::new(Rewound {
            session_id: "s2".into(),
            resume: true,
            left: Branch::default(),
            draft: "try it another way".into(),
            text: "rewound".into(),
        })),
    );
    assert_eq!(conn(&mut m, KEY).input.string(), "try it another way");
    assert_eq!(m.session.as_ref().map(|v| v.key.as_str()), Some(KEY));
    assert!(m.pane.is_none());
}

/// A failed rewind says why and leaves the box be.
#[test]
fn a_failed_rewind_says_why() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake, 9);
    *fake.fail.lock().unwrap() = Some("the agent's host didn't answer the rewind".into());
    act(
        &mut m,
        Act::Rewind(Box::new(Rewound {
            session_id: "s2".into(),
            draft: "kept?".into(),
            ..Rewound::default()
        })),
    );
    assert_eq!(flash(&m), "the agent's host didn't answer the rewind");
    assert_eq!(conn(&mut m, KEY).input.string(), "");
}

/// Pruning keeps the steps the decision model says the work needs, cuts
/// the rest to their calls, and carries on from that; nothing to prune
/// says so; every step kept leaves it unchanged (compactBy's prune).
#[test]
fn a_prune_carries_on_from_whats_kept() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake, 9);
    let by = Summ {
        kind: "ollama".into(),
        label: "Ollama prune".into(),
        model: "tev1".into(),
        prune: true,
    };
    turns(&mut m, 2);
    act(
        &mut m,
        Act::Compact {
            by: by.clone(),
            draft: String::new(),
        },
    );
    assert_eq!(
        flash(&m),
        "nothing to prune yet: only the latest turns have tool steps"
    );
    turns(&mut m, 4);
    *fake.scores.lock().unwrap() = vec![0.9, 0.9];
    act(
        &mut m,
        Act::Compact {
            by: by.clone(),
            draft: String::new(),
        },
    );
    assert_eq!(
        flash(&m),
        "Ollama prune tev1 judged all 2 steps still needed; conversation left unchanged"
    );
    *fake.scores.lock().unwrap() = vec![0.9, 0.1];
    act(
        &mut m,
        Act::Compact {
            by,
            draft: "next".into(),
        },
    );
    let c = fake.compacted.lock().unwrap().clone();
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].0, "h1");
    let p = &c[0].2;
    assert!(
        p.starts_with(
            "This conversation was pruned by Ollama prune tev1 (kept 1 of 2 steps) to make room"
        ),
        "{p}"
    );
    assert!(p.contains("make step1"), "{p}");
    assert!(p.contains("(output dropped)"), "{p}");
    assert_eq!(
        flash(&m),
        "compacted by Ollama prune tev1 (kept 1 of 2 steps) · the conversation it had is kept (/rewind)"
    );
    assert_eq!(conn(&mut m, KEY).input.string(), "next");
    assert_eq!(m.session.as_ref().unwrap().sess.compacting(), None);
}

/// A model that can't summarise says so, and the dock stops saying it's
/// compacting.
#[test]
fn a_summary_needs_a_summariser() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake, 9);
    turns(&mut m, 1);
    m.session.as_mut().unwrap().sess.mark_compacting(NOW);
    act(
        &mut m,
        Act::Compact {
            by: Summ {
                kind: "nosuch".into(),
                label: "Nobody".into(),
                model: "x".into(),
                prune: false,
            },
            draft: String::new(),
        },
    );
    assert_eq!(flash(&m), "Nobody can't summarise");
    assert_eq!(m.session.as_ref().unwrap().sess.compacting(), None);
    assert!(fake.compacted.lock().unwrap().is_empty());
}

/// A fork and a hand-off start through the host and are picked once the
/// list has them; the hand-off opens with the conversation told.
#[test]
fn a_fork_and_a_handoff_start_sessions() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake, 9);
    turns(&mut m, 2);
    act(
        &mut m,
        Act::Fork(Box::new(Fork {
            name: "port it (fork)".into(),
            session_id: "s1".into(),
            fork: true,
            from: "s1".into(),
            ..Fork::default()
        })),
    );
    assert_eq!(fake.forks.lock().unwrap()[0].1.name, "port it (fork)");
    assert_eq!(flash(&m), "started port it (fork)");
    act(
        &mut m,
        Act::Handoff {
            to: "codex".into(),
            name: "port it · on Codex".into(),
        },
    );
    let h = fake.handoffs.lock().unwrap().clone();
    assert_eq!(h[0].0, "codex");
    assert_eq!(h[0].2, "port it · on Codex");
    assert!(
        h[0].3.starts_with("You're taking over a conversation"),
        "{}",
        h[0].3
    );
    assert!(h[0].3.contains("ask 1"), "{}", h[0].3);
    assert!(h[0].3.contains("did 2"), "{}", h[0].3);
    assert_eq!(flash(&m), "started port it · on Codex");
}

/// A reply goes to a rush session through its host; to a busy one rush
/// doesn't run, into its queue (replyTo).
#[test]
fn a_reply_to_another_agent() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake, 9);
    let mut other = m.agents[0].clone();
    other.key = "other".into();
    other.display_name = "the other".into();
    other.rush = true;
    other.job.id = "h2".into();
    m.agents.push(other.clone());
    act(
        &mut m,
        Act::ReplyTo {
            to: "other".into(),
            text: "look at this".into(),
            tagged: "look at <paste>this</paste>".into(),
        },
    );
    assert_eq!(
        *fake.sent_to.lock().unwrap(),
        [(
            "h2".to_string(),
            "look at <paste>this</paste>".to_string(),
            false
        )]
    );
    assert_eq!(flash(&m), "sent to the other");
    let o = m.agents.iter_mut().find(|a| a.key == "other").unwrap();
    o.rush = false;
    o.job.state = rush_core::agent::State::Working;
    act(
        &mut m,
        Act::ReplyTo {
            to: "other".into(),
            text: "and this".into(),
            tagged: "and this".into(),
        },
    );
    assert_eq!(flash(&m), "queued for the other · goes within 15s");
    assert_eq!(core(&mut m).local_q["other"].items, ["and this"]);
}

/// Images go into the box at the cursor as [Image #N], and go with the
/// message (attachImages, resolve).
#[test]
fn images_go_into_the_box() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake, 9);
    conn(&mut m, KEY).input.set("look");
    act(
        &mut m,
        Act::AttachImages(vec![
            "/nonexistent/a.png".into(),
            "/nonexistent/b.png".into(),
        ]),
    );
    assert_eq!(
        conn(&mut m, KEY).input.string(),
        "look [Image #1] [Image #2]"
    );
    super::keys::send(&mut m, KEY, false);
    let got = ops(&fake);
    assert!(
        got.iter().any(|o| matches!(o, Op::Send { text, images, .. }
            if text == "look [Image #1] [Image #2]" && images == &["/nonexistent/a.png", "/nonexistent/b.png"])),
        "{got:?}"
    );
}

/// enter's first answer, open, opens the agent now; rename puts its
/// name in the list's box to change (enterSheet's startRename).
#[test]
fn enter_on_opens_it_now() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake, 9);
    m.session = None;
    act(&mut m, Act::EnterOn(true));
    assert_eq!(m.session.as_ref().map(|v| v.key.as_str()), Some(KEY));
    m.session = None;
    act(&mut m, Act::EnterOn(false));
    let name = m.agents[0].display_name.clone();
    assert_eq!(m.input.string(), name);
    assert_eq!(crate::screens::list_extras::rename::renaming(&m), Some(KEY));
}

/// What's started in order runs as one job, in that order, its results
/// taken in that order after (tea.Sequence).
#[test]
fn in_order_runs_as_one_job() {
    let d = tempfile::tempdir().unwrap();
    let mut m = super::tests_subview::model(&d);
    let ran: Arc<Mutex<Vec<&str>>> = Arc::default();
    let r = ran.clone();
    super::in_order(&mut m, |m| {
        for w in ["stop", "send"] {
            let (r1, r2) = (r.clone(), r.clone());
            super::later(
                m,
                move || r1.lock().unwrap().push(w),
                move |_, ()| {
                    r2.lock().unwrap().push("taken");
                    Out::Idle
                },
            );
        }
        // Held until it's all started.
        assert!(r.lock().unwrap().is_empty());
        Out::Draw
    });
    assert_eq!(*ran.lock().unwrap(), ["stop", "send", "taken", "taken"]);
    assert!(core(&mut m).seq.is_none());
}

/// The conversation as another model reads it, and its first message
/// after (compactby.go PlainText, CompactedPrompt, PrunedPrompt).
#[test]
fn the_conversation_told_for_a_summary() {
    let d = tempfile::tempdir().unwrap();
    let mut m = super::tests_subview::model(&d);
    turns(&mut m, 3);
    let s = &m.session.as_ref().unwrap().sess;
    let t = super::told::plain_text(s);
    assert!(t.starts_with("## User\nask 1\n- Bash"), "{t}");
    assert!(t.contains("## Assistant\ndid 3"), "{t}");
    let (goal, steps) = super::told::prune_steps(s);
    assert!(
        goal.starts_with("User:\nask 3\n\nAssistant, latest:\ndid 3"),
        "{goal}"
    );
    assert_eq!(steps.len(), 1);
    assert_eq!(
        super::told::compacted_prompt("Claude haiku", "did X, doing Y"),
        "This conversation was compacted by Claude haiku to make room. Here is the summary of everything before this point:\n\ndid X, doing Y\n\nTake this as what you know of the work so far. Reply only \"ready\" and wait for my next message."
    );
    let c = super::switch::conversation(s, &rush_core::adapter::Kind::from("claude"));
    assert_eq!(c.first, "ask 1");
    assert_eq!(c.steps.len(), 3);
    assert_eq!(c.history.first().map(|l| l.role.as_str()), Some("user"));
    assert_eq!(c.recent.len(), 6);
}

/// A decisions card works from the keyboard alone, through the session's
/// own keys: ↑ from the box onto the card, ↑↓ through the options, enter
/// picks each and enter on the last page sends the answers to the host as
/// your next message (decisions_test.go TestDecisionsCardWaitsForUp,
/// question.go cardKey, rushmode.go:5582 decisionsCard).
#[test]
fn the_decisions_card_from_the_keyboard() {
    use super::tests::{press, screen};
    let (mut m, fake) = super::tests::hosted("steer", Vec::new());
    m.cards().host = Some(super::cards_host::host());
    let msg = "Decisions:\n\
1. **Scope:** (a) the full recommendation; (b) the easier alternative.\n\
2. **Answer format:** (a) `1a. Topic: label` lines; (b) keep `Q:/A:`.\n\
My picks: 1a 2b.";
    conn(&mut m, KEY).info.now.decisions =
        crate::screens::session_cards::question::decisions_of(msg, "d1");
    let s = screen(&mut m).join("\n");
    assert!(s.contains("? decide"), "the card is up:\n{s}");
    let cards = |m: &mut Model| m.cards().conns[KEY].clone();
    // No box under it: the card has the keys as it comes (Rust-only).
    assert!(!s.contains("a message for this agent"), "{s}");
    assert!(cards(&mut m).card_focus, "the card has the keys");
    assert_eq!(cards(&mut m).q_cursor, 0, "on its pick");
    press(&mut m, "down");
    assert_eq!(cards(&mut m).q_cursor, 1);
    press(&mut m, "enter");
    let c = cards(&mut m);
    assert_eq!((c.q_idx, c.q_cursor), (1, 1), "on to the next, at its pick");
    assert!(ops(&fake).is_empty(), "nothing sent before the last pick");
    press(&mut m, "up");
    press(&mut m, "enter");
    let sent: Vec<String> = ops(&fake)
        .into_iter()
        .filter_map(|o| match o {
            Op::Send { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(
        sent,
        ["1b. Scope: the easier alternative\n\n2a. Answer format: 1a. Topic: label lines"]
    );
}

pub(super) const FAKE_DECIDE: &str = "I need two things settled before I carry on.\n\nDecisions:\n\
1. **Colour scheme:** Which colours the fake app's screen should use. (a) dark: easy on the eyes at night; (b) light: matches the docs.\n   (a) dark:\n   ```\n   ████ dark grey background, white text\n   ```\n   (b) light:\n   ```\n   ░░░░ white background, black text\n   ```\n\
2. **Ship it:** Whether to ship the fake app today. (a) yes; (b) no.\nMy picks: 1a 2b.";

/// At 100x30 a decisions card keeps to three fifths of the Session's
/// rows, not the screen's, and in a conversation it's the conversation's
/// last part, scrolling with it: no box under it (Rust-only) and what
/// you asked stays above it, pinned once the card's top has scrolled
/// off, with or without the keys on the card
/// (rushmode.go:3418 cardRows(…, h*3/5), h the pane's; :2327-2335 the
/// dock's panels on the transcript's end).
#[test]
fn a_decisions_card_on_a_small_screen() {
    use super::tests::{press, screen, sess};
    let (mut m, _fake) = super::tests::hosted("steer", Vec::new());
    m.cards().host = Some(super::cards_host::host());
    m.w = 100;
    m.h = 30;
    let now = m.now;
    // The first prompt is what the session is for: only a later one pins
    // (promptpins.go:37).
    sess(&mut m).sent("hello".into(), Vec::new(), now);
    let end = rush_core::event::Event::TurnEnd(rush_core::event::TurnEnd::default());
    sess(&mut m).apply(&end, now);
    sess(&mut m).sent("please decide".into(), Vec::new(), now);
    m.session.as_mut().unwrap().read = true;
    conn(&mut m, KEY).info.now.decisions =
        crate::screens::session_cards::question::decisions_of(FAKE_DECIDE, "d1");
    for k in ["", "up"] {
        if !k.is_empty() {
            press(&mut m, k);
        }
        let s = screen(&mut m);
        let at = |t: &str| s.iter().position(|l| l.contains(t));
        let all = s.join("\n");
        assert!(all.contains("a  dark"), "{k}: {all}");
        // Taller than the rows left, the card's top scrolls off under the
        // latest prompt, pinned (promptpins.go).
        let (asked, card) = (at("latest  please decide"), at("a  dark"));
        assert!(
            asked.is_some() && asked < card,
            "{k}: what you asked, the card\n{all}"
        );
        assert!(
            at("a message for this agent").is_none(),
            "{k}: no box\n{all}"
        );
    }
    assert!(
        m.cards().conns[KEY].card_in_panels,
        "it scrolls with the conversation"
    );
}

/// A click on a decisions card's option, with the message box under the
/// card, puts the pick bar there and gives the card the keys; a second
/// click picks it and moves to the next decision (question.go:556
/// clickQuestion).
#[test]
fn clicks_on_the_decisions_card() {
    // In the dock while the conversation is read, then on its end: with
    // no turns yet (under "nothing yet"), and after some.
    for (read, turns) in [(false, 0), (true, 0), (true, 30)] {
        clicks_on_the_decisions_card_when(read, turns);
    }
}

fn clicks_on_the_decisions_card_when(read: bool, turns: usize) {
    use super::tests::{screen, sess};
    let (mut m, _fake) = super::tests::hosted("steer", Vec::new());
    m.cards().host = Some(super::cards_host::host());
    if read {
        let now = m.now;
        for i in 0..turns {
            sess(&mut m).sent(format!("message {i}"), Vec::new(), now);
        }
        m.session.as_mut().unwrap().read = true;
    }
    conn(&mut m, KEY).info.now.decisions =
        crate::screens::session_cards::question::decisions_of(FAKE_DECIDE, "d1");
    let f = screen(&mut m);
    let y = f
        .iter()
        .position(|r| r.contains("b  light"))
        .unwrap_or_else(|| panic!("no option\n{}", f.join("\n")));
    let x = f[y].find("light").unwrap();
    // The card's first row is where clicks reckon it is.
    let head = f.iter().position(|r| r.contains("? decide")).unwrap();
    let (top, _, _) = crate::screens::session_cards::card_top(&m, KEY);
    assert_eq!(top, head as isize, "read {read}, {turns} turns");
    let click = |m: &mut Model| {
        m.mouse_event(&crate::frame::Mouse {
            kind: rush_draw::MouseKind::Down(rush_draw::Button::Left),
            x: x as u16,
            y: y as u16,
            mods: Default::default(),
        });
        screen(m);
    };
    click(&mut m);
    let c = m.cards().conns[KEY].clone();
    assert!(c.card_focus, "the card has the keys");
    assert_eq!((c.q_idx, c.q_cursor), (0, 1), "the bar on light");
    click(&mut m);
    let c = m.cards().conns[KEY].clone();
    assert_eq!(c.q_idx, 1, "light picked, on to the next");
    assert_eq!(c.card_in_panels, read);
}

/// A session whose turn is over with a pull request open shows the
/// finishing card above its box: what stands between it and merged, and
/// its keys once ↑ gives it them; f has the agent fix the failing checks,
/// w sets it aside (finish.go:51 finishFor, :432 finishKey; rushmode.go
/// cardRows' finish).
#[test]
fn the_finishing_card() {
    use super::tests::{agent, open, press, screen};
    use rush_core::agent::State;
    let fake = super::host::Fake::new();
    fake.host(KEY);
    let mut a = agent("steer", State::Idle);
    a.prs = vec![rush_core::adapter::Pr {
        url: "https://github.com/o/r/pull/118".into(),
        title: "fix the flaky tax rounding test".into(),
        number: 118,
        state: "OPEN".into(),
        checks: rush_core::adapter::Checks {
            passed: 4,
            failed: 1,
            pending: 0,
        },
        ..Default::default()
    }];
    let mut m = open(a, &fake, 120, 40);
    super::live::sync(&mut m);
    m.cards().host = Some(super::cards_host::host());
    let f = screen(&mut m).join("\n");
    assert!(f.contains("PR #118 can't merge yet"), "{f}");
    assert!(
        f.contains("a message for this agent"),
        "the box under it\n{f}"
    );
    press(&mut m, "f");
    assert!(ops(&fake).is_empty(), "f types into the box till ↑");
    super::tests::press(&mut m, "backspace");
    press(&mut m, "up");
    assert!(m.cards().conns[KEY].card_focus, "↑ gives it the keys");
    press(&mut m, "f");
    let sent: Vec<String> = ops(&fake)
        .into_iter()
        .filter_map(|o| match o {
            Op::Send { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(sent.len(), 1, "f asks the agent to fix it");
    assert!(
        sent[0].starts_with("PR #118 can't merge yet."),
        "{}",
        sent[0]
    );
    press(&mut m, "up");
    press(&mut m, "w");
    let f = screen(&mut m).join("\n");
    assert!(!f.contains("can't merge yet"), "set aside\n{f}");
}

/// A session stopped because its sign-in ran out waits on the signed-out
/// card; y carries it on: its agent restarted with "continue", signed in
/// as whoever its home is now, and the card goes (signedout.go:16
/// signedOut, :150 signinKey, :178 continueSignedIn).
#[test]
fn the_signed_out_card() {
    use super::tests::{agent, open, press, screen};
    use rush_core::agent::State;
    let fake = super::host::Fake::new();
    fake.host(KEY);
    let mut m = open(agent("steer", State::Idle), &fake, 120, 40);
    super::live::sync(&mut m);
    m.cards().host = Some(super::cards_host::host());
    let c = conn(&mut m, KEY);
    c.info.state = "idle".into();
    c.info.agent_pid = 4321;
    c.info.error = format!("{}OAuth token has expired", rush_host::server::AUTH_STOPPED);
    let f = screen(&mut m).join("\n");
    assert!(f.contains("✗ Signed out"), "{f}");
    assert!(f.contains("OAuth token has expired"), "{f}");
    press(&mut m, "y");
    assert_eq!(
        ops(&fake),
        [Op::RestartAgent {
            id: "k1".into(),
            text: "continue".into()
        }]
    );
    assert_eq!(
        flash(&m),
        "carrying on as the login in use",
        "said once it ran"
    );
    let f = screen(&mut m).join("\n");
    assert!(!f.contains("Signed out"), "a continue went\n{f}");
}

/// While the side question (/btw) has the keys, the box says so
/// (rushmode.go:3705).
#[test]
fn the_box_under_a_side_question() {
    use super::tests::screen;
    let (mut m, _fake) = super::tests::hosted("steer", Vec::new());
    crate::screens::session_cards::btw::open_btw(&mut m, KEY, "");
    let s = screen(&mut m).join("\n");
    assert!(
        s.contains("asking on the side, above · esc returns here"),
        "{s}"
    );
}

/// m on the finishing card, once ↑ gives it the keys, asks how to merge
/// the pull request GitHub knows; nothing is merging till a key says how
/// (finish.go:451 finishKey's m, prs.go askMerge).
#[test]
fn m_on_the_finishing_card_asks_how_to_merge() {
    use super::tests::{agent, open, press, screen};
    use crate::screens::projects_machine::data::Data;
    use rush_core::agent::State;
    let fake = super::host::Fake::new();
    fake.host(KEY);
    let mut a = agent("steer", State::Idle);
    a.prs = vec![rush_core::adapter::Pr {
        number: 118,
        state: "OPEN".into(),
        ..Default::default()
    }];
    let root = a.job.cwd.clone();
    let mut m = open(a, &fake, 120, 40);
    super::live::sync(&mut m);
    m.cards().host = Some(super::cards_host::host());
    let d = m.kept::<Data>();
    d.frozen = true;
    let mut repo = rush_gh::ghpr::Repo::default();
    repo.root = root.clone();
    repo.prs = vec![rush_gh::ghpr::PR {
        number: 118,
        title: "fix the flaky test".into(),
        state: "OPEN".into(),
        head: "fix-flaky".into(),
        base: "main".into(),
        ..Default::default()
    }];
    d.prs.insert(root, repo);
    let f = screen(&mut m).join("\n");
    assert!(f.contains("PR #118"), "{f}");
    press(&mut m, "up");
    press(&mut m, "m");
    let c = m.confirm.as_ref().expect("asks how to merge");
    assert_eq!(c.question, "Merge #118 on GitHub?");
    assert!(m.kept::<Data>().merging.is_empty(), "nothing merging yet");
    press(&mut m, "esc");
    assert!(m.confirm.is_none() && m.kept::<Data>().merging.is_empty());
}

/// A card scrolled with the conversation takes clicks only where it's in
/// sight: not below the view once scrolled away under it, nor on the
/// pinned prompt over its top (panelClip, rushmode.go:2765).
#[test]
fn clicks_miss_a_card_out_of_sight() {
    use super::tests::{press, screen, sess};
    let (mut m, _fake) = super::tests::hosted("steer", Vec::new());
    m.cards().host = Some(super::cards_host::host());
    m.w = 100;
    m.h = 30;
    let now = m.now;
    let end = rush_core::event::Event::TurnEnd(rush_core::event::TurnEnd::default());
    for i in 0..30 {
        sess(&mut m).sent(format!("message {i}"), Vec::new(), now);
        sess(&mut m).apply(&end, now);
    }
    m.session.as_mut().unwrap().read = true;
    conn(&mut m, KEY).info.now.decisions =
        crate::screens::session_cards::question::decisions_of(FAKE_DECIDE, "d1");
    let click = |m: &mut Model, y: usize| {
        m.mouse_event(&crate::frame::Mouse {
            kind: rush_draw::MouseKind::Down(rush_draw::Button::Left),
            x: 10,
            y: y as u16,
            mods: Default::default(),
        });
        screen(m);
    };
    // The pin over the card's top.
    let s = screen(&mut m);
    let pin = s
        .iter()
        .position(|l| l.contains("latest  message 29"))
        .unwrap_or_else(|| panic!("no pin\n{}", s.join("\n")));
    let (top, _, _) = crate::screens::session_cards::card_top(&m, KEY);
    assert!(top < pin as isize, "the card's top is under the pin");
    let (_, floor, _) = crate::screens::session_cards::card_top(&m, KEY);
    assert_eq!(floor, pin + 1, "clicks on the card start under the pin");
    click(&mut m, pin);
    assert_eq!(m.cards().conns[KEY].q_click, 0, "the pin isn't the card");
    // Scrolled up, the card is below the view: clicks on it stop at the
    // view's foot.
    press(&mut m, "pgup");
    screen(&mut m);
    let (_, _, ceil) = crate::screens::session_cards::card_top(&m, KEY);
    click(&mut m, ceil);
    let c = &m.cards().conns[KEY];
    assert_eq!(c.q_click, 0, "below the view isn't the card");
}

/// Rust-only: a subagent rush hosts waiting on you is the session's card,
/// each permission it asks whole; one rush doesn't host asks only to be
/// opened. Answered, it goes to the subagent's host and the card goes at
/// once; open picks it in the subagents view.
#[test]
fn a_subagents_ask_is_answered_on_its_host() {
    use crate::host::SpawnAsk;
    use crate::screens::session_cards::SubAsk;
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake, 9);
    let run = |hosted: &str, live: bool, asking: Vec<SpawnAsk>| crate::spawns::SpawnRun {
        step: "t9".into(),
        kind: "codex".into(),
        name: "Codex".into(),
        hosted: hosted.into(),
        live,
        needs: "Bash kill -TERM 79335".into(),
        asking,
        born: NOW - 10_000,
        ..Default::default()
    };
    let ask = SpawnAsk {
        id: "call_1".into(),
        call: "Bash: kill -TERM 79335".into(),
        reason: "stop the helper".into(),
        ..SpawnAsk::default()
    };
    let spawns = &mut conn(&mut m, KEY).runs.spawns;
    spawns.insert("h9".into(), run("h9", true, vec![ask.clone()]));
    // Done, or asking nothing: no card.
    spawns.insert("h8".into(), run("h8", false, vec![ask.clone()]));
    let mut quiet = run("h7", true, Vec::new());
    quiet.needs.clear();
    spawns.insert("h7".into(), quiet);
    assert_eq!(
        info(&m).sub_asks,
        vec![SubAsk {
            run: "spawn:h9".into(),
            host: "h9".into(),
            who: "Codex".into(),
            request: "call_1".into(),
            call: "Bash: kill -TERM 79335".into(),
            reason: "stop the helper".into(),
            needs: "Bash kill -TERM 79335".into(),
            ..SubAsk::default()
        }]
    );

    act(
        &mut m,
        Act::AnswerSub {
            host: "h9".into(),
            request: "call_1".into(),
            allow: true,
            why: String::new(),
        },
    );
    assert_eq!(
        *fake.spawn_answers.lock().unwrap(),
        vec![("h9".into(), "call_1".into(), true, String::new())]
    );
    assert_eq!(info(&m).sub_asks, Vec::new(), "the answered card is gone");

    act(&mut m, Act::OpenRun("spawn:h9".into()));
    assert_eq!(super::views::view_name(&m, KEY), "conversation");
    assert_eq!(
        super::openrun::open_id(&m, KEY).as_deref(),
        Some("spawn:h9")
    );
    super::openrun::close(&mut m, KEY);

    // A question it asks comes whole, and its answers go to its host.
    let q = rush_core::event::Question {
        id: "q_1".into(),
        asks: vec![rush_core::event::Ask {
            text: "Which branch?".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let asks = SpawnAsk {
        id: "q_1".into(),
        question: Some(q.clone()),
        ..SpawnAsk::default()
    };
    let spawns = &mut conn(&mut m, KEY).runs.spawns;
    spawns.insert("h9".into(), run("h9", true, vec![asks]));
    let got = info(&m).sub_asks;
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].request, "q_1");
    assert_eq!(got[0].question.as_ref(), Some(&q));
    assert_eq!(got[0].asks(), Some(&q), "rush answers it");
    act(
        &mut m,
        Act::AnswerSubQuestion {
            host: "h9".into(),
            request: "q_1".into(),
            input: r#"{"answers":{"Which branch?":"main"}}"#.into(),
        },
    );
    assert_eq!(
        *fake.spawn_questions.lock().unwrap(),
        vec![(
            "h9".into(),
            "q_1".into(),
            r#"{"answers":{"Which branch?":"main"}}"#.into()
        )]
    );
    assert_eq!(info(&m).sub_asks, Vec::new(), "the answered card is gone");

    // Answered, an ask stays away while its host still lists it, and
    // what it needs with it; once the host has moved past it, the same
    // id asked again is asked (Rust-only).
    let mut r = run("h9", true, Vec::new());
    r.mark_answered("h9", "call_1");
    r.take_asks("Bash kill -TERM 79335".into(), vec![ask.clone()]);
    assert!(
        r.asking.is_empty() && r.needs.is_empty(),
        "came back: {r:?}"
    );
    r.take_asks(String::new(), Vec::new());
    assert!(r.answered.is_empty(), "its host no longer asks it");
    r.take_asks("Bash kill -TERM 79335".into(), vec![ask.clone()]);
    assert_eq!(r.asking.len(), 1, "asked afresh");
}

/// Rust-only: what an agent a subagent started asks in turn is a card in
/// the session on top, saying whose, answered on that agent's own host;
/// a subagent's decisions block is a card too, done or not, its answers
/// sent it as a message; and one waiting on what only its own session
/// answers is opened there.
#[test]
fn a_subagents_own_agents_and_decisions_ask_here() {
    use crate::host::SpawnAsk;
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake, 9);
    let run = |live: bool, needs: &str, asking: Vec<SpawnAsk>| crate::spawns::SpawnRun {
        step: "t9".into(),
        kind: "codex".into(),
        name: "Codex".into(),
        prompt: "fix the flaky test".into(),
        hosted: "h9".into(),
        live,
        needs: needs.into(),
        asking,
        born: NOW - 10_000,
        ..Default::default()
    };
    let nested = SpawnAsk {
        id: "call_7".into(),
        call: "Bash: make".into(),
        host: "g1".into(),
        who: "Kimi · build it".into(),
        needs: "Bash make".into(),
        ..SpawnAsk::default()
    };
    conn(&mut m, KEY)
        .runs
        .spawns
        .insert("h9".into(), run(true, "", vec![nested]));
    let got = info(&m).sub_asks;
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(
        (got[0].host.as_str(), got[0].request.as_str()),
        ("g1", "call_7")
    );
    assert_eq!(got[0].who, "Codex · fix the flaky test ⇉ Kimi · build it");
    assert_eq!(got[0].needs, "Bash make");
    act(
        &mut m,
        Act::AnswerSub {
            host: "g1".into(),
            request: "call_7".into(),
            allow: true,
            why: String::new(),
        },
    );
    assert_eq!(
        *fake.spawn_answers.lock().unwrap(),
        vec![("g1".into(), "call_7".into(), true, String::new())]
    );
    assert_eq!(info(&m).sub_asks, Vec::new(), "the answered card is gone");

    // Its decisions block, its turn done: a card whose answers go to it.
    let dec = Question {
        id: "dec1".into(),
        asks: vec![rush_core::event::Ask {
            text: "Which branch?".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let decides = SpawnAsk {
        id: "dec1".into(),
        question: Some(dec.clone()),
        decisions: true,
        ..SpawnAsk::default()
    };
    conn(&mut m, KEY)
        .runs
        .spawns
        .insert("h9".into(), run(false, "", vec![decides.clone()]));
    let got = info(&m).sub_asks;
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].decisions && got[0].asks() == Some(&dec), "{got:?}");
    act(
        &mut m,
        Act::AnswerSubDecisions {
            host: "h9".into(),
            request: "dec1".into(),
            text: "Which branch? main".into(),
        },
    );
    assert_eq!(
        fake.sent_to.lock().unwrap().clone(),
        [("h9".to_string(), "Which branch? main".to_string(), false)]
    );
    assert_eq!(info(&m).sub_asks, Vec::new(), "the answered card is gone");
    // Set aside, nothing goes.
    conn(&mut m, KEY)
        .runs
        .spawns
        .insert("h9".into(), run(false, "", vec![decides]));
    act(
        &mut m,
        Act::AnswerSubDecisions {
            host: "h9".into(),
            request: "dec1".into(),
            text: String::new(),
        },
    );
    assert_eq!(fake.sent_to.lock().unwrap().len(), 1, "set aside, sent");
    assert_eq!(info(&m).sub_asks, Vec::new(), "set aside, still shown");

    // Waiting on what only its own session answers: open opens that,
    // made a row of its own first.
    let loader = rush_fleet::Loader::new(m.reg.clone());
    m.kept::<crate::worker::FleetIn>().0 = Some(loader.handle());
    conn(&mut m, KEY)
        .runs
        .spawns
        .insert("h9".into(), run(true, "Approve the plan?", Vec::new()));
    assert_eq!(info(&m).sub_asks.len(), 1);
    act(&mut m, Act::OpenRun("spawn:h9".into()));
    assert_eq!(core(&mut m).open_on_load, "h9");
    assert!(!super::openrun::is_open(&m, KEY), "not its run");
}

/// The same answers to the same decisions card go once, however often
/// they're sent (a card shown again with its answers kept, a second
/// place answering it): the second time sends nothing and says so; other
/// answers, or another card, go as ever.
#[test]
fn the_same_decisions_answers_go_once() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake, 1);
    let sends = |fake: &Fake| -> Vec<String> {
        ops(fake)
            .into_iter()
            .filter_map(|o| match o {
                Op::Send { text, .. } => Some(text),
                _ => None,
            })
            .collect()
    };
    let answer = |id: &str, text: &str| Act::Answer {
        id: id.into(),
        text: text.into(),
    };
    let grid = "1a. Gate: AI beat grid";
    let none = "1b. Gate: none";
    for (a, want, said) in [
        (answer("q1", grid), vec![grid], None),
        (answer("q1", grid), vec![], Some("already sent")),
        (answer("q1", none), vec![none], None),
        (answer("q2", none), vec![none], None),
    ] {
        act(&mut m, a);
        assert_eq!(sends(&fake), want);
        if let Some(s) = said {
            assert_eq!(flash(&m), s);
        }
    }
}

/// Answering a card says how many more agents wait and what the next one
/// asks, on a row of its own; ctrl+n (or a click on it) opens that one.
/// It's gone once you type, in another conversation, and with nobody
/// waiting.
#[test]
fn an_answer_says_who_waits_next() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut m = hosted(&d, &fake, 1);
    (m.w, m.h) = (110, 40);
    turns(&mut m, 2);
    let row = |m: &mut Model| {
        let all = m.frame();
        all.iter()
            .map(|l| l.plain())
            .position(|l| l.contains("more waiting"))
            .map(|y| (y, all[y].plain().trim().to_string()))
    };
    let answer = |id: &str| Act::Answer {
        id: id.into(),
        text: format!("1a. Gate: {id}"),
    };
    act(&mut m, answer("q0"));
    assert_eq!(row(&mut m), None, "nobody else waits");

    for (key, name, at, needs, topics) in [
        ("default/new", "login fix", 1_000, "run: cargo test", ""),
        (
            "default/old",
            "tax rounding",
            60_000,
            "1 decision",
            "Merge to main",
        ),
    ] {
        let mut a = m.agents[0].clone();
        a.key = key.into();
        a.job.id = key.into();
        a.display_name = name.into();
        a.job.state = rush_core::agent::State::Blocked;
        a.job.updated_at = m.now - at;
        a.job.needs = needs.into();
        a.seen = false;
        a.decides = !topics.is_empty();
        a.decisions_key = topics.into();
        m.agents.push(a);
    }
    m.roots.resize(m.agents.len(), String::new());
    m.rebuild();
    core(&mut m).answered = None;
    assert_eq!(row(&mut m), None, "nothing answered here yet");

    act(&mut m, answer("q1"));
    let (_, said) = row(&mut m).expect("the next one");
    assert!(
        said.contains("2 more waiting · ctrl+n tax rounding: \"Merge to main\""),
        "{said}"
    );

    super::tests::press(&mut m, "h");
    assert_eq!(row(&mut m), None, "typing puts it away");
    super::tests::press(&mut m, "backspace");
    assert_eq!(row(&mut m), None);

    act(&mut m, answer("q2"));
    let (y, _) = row(&mut m).expect("answered again");
    let x = rush_core::text::width(said_before(&m.frame()[y].plain(), "tax"));
    for kind in [
        rush_draw::MouseKind::Down(rush_draw::Button::Left),
        rush_draw::MouseKind::Up(rush_draw::Button::Left),
    ] {
        m.mouse_event(&crate::frame::Mouse {
            kind,
            x: x as u16,
            y: y as u16,
            mods: Default::default(),
        });
    }
    assert_eq!(m.session.as_ref().unwrap().key, "default/old");
    assert_eq!(row(&mut m), None, "it was the other conversation's");
}

fn said_before<'a>(s: &'a str, what: &str) -> &'a str {
    &s[..s.find(what).unwrap()]
}
