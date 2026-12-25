//! The host, driven through a fake agent: host_test.go, agent_test.go,
//! events_test.go, workspace_test.go and the queue's and rewind's tests.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use rush_core::adapter::{Adapter, Kind};

use super::*;
use crate::client::Client;
use crate::lines::Line;
use crate::testing::Home;

pub(crate) use crate::fake::Fake;

/// A conn that keeps what it's sent and counts the turns it was asked to
/// stop (host_test.go's inputConn and interruptConn).
#[derive(Default)]
pub(super) struct Kept {
    pub(super) got: Mutex<Vec<Input>>,
    pub(super) stops: AtomicUsize,
}

impl Conn for Kept {
    fn send(&self, input: Input) -> adapter::Result<()> {
        self.got.lock().unwrap().push(input);
        Ok(())
    }
    fn answer(&self, _: &str, _: &str) -> adapter::Result<()> {
        Ok(())
    }
    fn interrupt(&self) -> adapter::Result<()> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn set_model(&self, _: &str) -> adapter::Result<()> {
        Ok(())
    }
    fn set_mode(&self, _: &str) -> adapter::Result<()> {
        Ok(())
    }
    fn close(&self) -> adapter::Result<()> {
        Ok(())
    }
}

pub(super) use crate::fake::registry;

/// A host with no socket, for session cfg, its folder made.
pub(super) fn host(cfg: Config) -> Host {
    std::fs::create_dir_all(dir(&cfg.id)).unwrap();
    let (h, _rx) = build(registry(), Hooks::quiet(), cfg);
    h
}

/// h with conn as its running agent.
pub(super) fn with_conn(h: &Host, conn: Arc<dyn Conn>) {
    let mut st = h.lock();
    st.next_key += 1;
    st.conn_key = st.next_key;
    st.conn = Some(conn);
}

fn queue(h: &Host) -> String {
    h.lock().info.queue.join("|")
}

fn op(name: &str, f: impl FnOnce(&mut Op)) -> Op {
    let mut o = Op::named(name);
    f(&mut o);
    o
}

/// Ends h's turn: what's queued starts the next.
fn turn_ends(h: &Host) {
    let mut st = h.lock();
    st.pending.clear();
    st.info.state = "idle".into();
    h.send_queue(&mut st);
}

/// An ask for a model by name lasts through its turn and what the agent
/// takes up on its own after it, to the user's next message.
#[test]
fn an_ask_for_a_model_ends_with_the_next_message() {
    let home = Home::new();
    std::fs::write(
        home.path().join("config.json"),
        r#"{"modelTiers":{"fable":"by-name"}}"#,
    )
    .unwrap();
    let send = |text: &str, guide: bool| {
        op("send", |o| {
            o.text = text.into();
            o.guide = guide;
        })
    };
    let from = |kind: &str| {
        op("send", |o| {
            o.text = "the review is done".into();
            o.exchange = Some(Box::new(Exchange {
                id: "x1".into(),
                text: o.text.clone(),
                sender: Peer {
                    kind: kind.into(),
                    ..Peer::default()
                },
                ..Exchange::default()
            }));
        })
    };
    let answer = |a: &str| {
        op("allow", |o| {
            o.id = "q1".into();
            o.input = RawJson::new(&json!({"answers": {"Which?": a}}).to_string()).ok();
        })
    };
    let host_for = |id: &str| {
        let h = host(Config {
            id: id.into(),
            kind: "claude".into(),
            ..Config::default()
        });
        with_conn(&h, Arc::new(Kept::default()));
        h.lock().info.state = "idle".into();
        h
    };
    let allowed = |id: &str| crate::byname::refusal(id, "claude-fable-5-2").is_none();
    // The agent takes something up on its own: a background task ended.
    let wakes = |h: &Host| {
        std::thread::sleep(Duration::from_millis(3)); // a turn is known by when it began
        let mut st = h.lock();
        let m = event::Message {
            role: "assistant".into(),
            ..event::Message::default()
        };
        h.on_message(&mut st, &m);
        assert_eq!(st.info.state, "working");
    };

    let h = host_for("asks0001");
    h.do_op(send("have Fable review it", false)).unwrap();
    assert!(allowed("asks0001"));
    // The rest of its turn, whatever else you say in it.
    h.do_op(send("and the tests", true)).unwrap();
    assert!(allowed("asks0001"), "another message in the turn");
    // One that waits for the turn's end changes nothing yet.
    h.do_op(send("then the docs", false)).unwrap();
    assert_eq!(h.lock().info.queue, ["then the docs"]);
    assert!(allowed("asks0001"), "a message still queued");
    turn_ends(&h);
    assert!(!allowed("asks0001"), "a later message without the name");

    // Turns that aren't yours leave it be.
    let h = host_for("asks0002");
    h.do_op(send("use fable", false)).unwrap();
    turn_ends(&h);
    wakes(&h);
    assert!(allowed("asks0002"), "a wake-up");
    turn_ends(&h);
    for (what, o) in [
        ("an agent's answer", from("claude")),
        ("rush's news", from("rush")),
        ("rush's restart", send(crate::revive::REVIVE_NOTE, false)),
        ("rush's new account", send(LIMIT_CONTINUE, false)),
    ] {
        h.do_op(o).unwrap();
        assert!(allowed("asks0002"), "{what}");
        turn_ends(&h);
    }
    let _ = h.check_in("these have gone quiet");
    assert!(allowed("asks0002"), "rush's check-in");
    turn_ends(&h);
    let summary = op("compacted", |o| {
        o.text = "s2".into();
        o.message = "What was done so far".into();
    });
    h.do_op(summary).unwrap();
    assert!(allowed("asks0002"), "a compaction");
    with_conn(&h, Arc::new(Kept::default()));
    turn_ends(&h);
    // An answer is a message too: one in a later turn takes its place.
    wakes(&h);
    let ask = |h: &Host| {
        h.lock()
            .pending
            .insert("q1".into(), Asked { question: true })
    };
    ask(&h);
    let _ = h.do_op(answer("Opus"));
    assert!(!allowed("asks0002"), "a later answer without the name");
    ask(&h);
    let _ = h.do_op(answer("Fable"));
    assert!(allowed("asks0002"), "an answer with it, the same turn");

    // Queued, it counts once it's given; of several given at once, any.
    let h = host_for("asks0003");
    h.do_op(send("start", false)).unwrap();
    h.do_op(send("use fable", false)).unwrap();
    h.do_op(send("then the docs", false)).unwrap();
    assert!(!allowed("asks0003"), "an ask still queued");
    turn_ends(&h);
    assert!(allowed("asks0003"), "given with another");
    // A session it started goes by its newest message too.
    let mut child = Config {
        id: "asks0004".into(),
        ..Config::default()
    };
    child.meta.insert("spawnedBy".into(), "asks0003".into());
    let _child = host(child.clone());
    crate::emeritus::write_config(&child).unwrap();
    assert!(allowed("asks0004"), "asked in its parent");
    turn_ends(&h);
    h.do_op(send("thanks", false)).unwrap();
    assert!(!allowed("asks0004"), "its parent's next message");
}

/// A relay says which words of its message the user typed: only those ask,
/// whatever it puts around them, queued, joined or sent at once, and the
/// agent still gets the whole.
#[test]
fn a_relays_own_text_asks_for_no_model() {
    let home = Home::new();
    std::fs::write(
        home.path().join("config.json"),
        r#"{"modelTiers":{"fable":"by-name"}}"#,
    )
    .unwrap();
    let note = "[memory] the review ran on Fable last week";
    let relayed = |words: &str, typed: Option<&str>, guide: bool| {
        op("send", |o| {
            o.text = format!("{note}\n\n{words}");
            o.typed = typed.map(str::to_string);
            o.guide = guide;
        })
    };
    let host_for = |id: &str| {
        let h = host(Config {
            id: id.into(),
            kind: "claude".into(),
            ..Config::default()
        });
        let c = Arc::new(Kept::default());
        with_conn(&h, c.clone());
        h.lock().info.state = "idle".into();
        (h, c)
    };
    let allowed = |id: &str| crate::byname::refusal(id, "fable").is_none();

    for (i, (words, typed, want)) in [
        ("review it", None, false), // an older relay
        ("have Fable review it", None, true),
        ("no fable for this", Some("no fable for this"), false),
        ("review it", Some("review it"), false),
        ("have Fable review it", Some("have Fable review it"), true),
        ("another agent says fable", Some(""), false),
    ]
    .into_iter()
    .enumerate()
    {
        for (guide, busy) in [(false, false), (true, false), (false, true)] {
            let id = format!("relay{i}{}{}", u8::from(guide), u8::from(busy));
            let (h, c) = host_for(&id);
            if busy {
                h.lock().info.state = "working".into();
            }
            h.do_op(relayed(words, typed, guide)).unwrap();
            // Another, queued behind it, is joined to it.
            if busy {
                h.do_op(relayed("and the docs", Some("and the docs"), guide))
                    .unwrap();
                turn_ends(&h);
            }
            assert_eq!(allowed(&id), want, "{words} {typed:?} {guide} {busy}");
            let got = format!("{:?}", c.got.lock().unwrap());
            assert!(got.contains(note) && got.contains(words), "{got}");
        }
    }

    // None of it the user's: their ask goes on, as with rush's notes.
    let (h, _) = host_for("relay900");
    h.do_op(relayed("use fable", Some("use fable"), false))
        .unwrap();
    turn_ends(&h);
    h.do_op(relayed("carry on", Some(""), false)).unwrap();
    assert!(allowed("relay900"));
    turn_ends(&h);
    h.do_op(relayed("thanks", Some("thanks"), false)).unwrap();
    assert!(!allowed("relay900"));
}

/// Which words of a queued message are the user's is lost with the host
/// that had them: none of them asks then, and an ask before it is over.
/// Said again, it counts.
#[test]
fn a_queue_from_the_host_before_asks_for_no_model() {
    let home = Home::new();
    std::fs::write(
        home.path().join("config.json"),
        r#"{"modelTiers":{"fable":"by-name"}}"#,
    )
    .unwrap();
    let start = |c: Config| {
        let h = host(c);
        with_conn(&h, Arc::new(Kept::default()));
        h
    };
    let send = |text: &str| op("send", |o| o.text = text.into());
    let relayed = op("send", |o| {
        o.text = "[memory] use fable\n\nand the docs".into();
        o.typed = Some("and the docs".into());
    });
    let allowed = || crate::byname::refusal("lost0001", "fable").is_none();
    for queued in [
        vec![relayed.clone()],
        vec![send("use fable")],
        vec![relayed, send("carry on")],
    ] {
        let before = start(Config {
            id: "lost0001".into(),
            kind: "claude".into(),
            asked_models: vec!["fable".into()],
            ..Config::default()
        });
        before.lock().info.state = "working".into();
        before.save_config(&before.lock());
        let n = queued.len();
        for o in queued {
            before.do_op(o).unwrap();
        }
        assert!(allowed());
        let (cfg, info) = {
            let st = before.lock();
            (st.cfg.clone(), st.info.clone())
        };
        assert_eq!(info.queue.len(), n);

        let after = start(cfg);
        {
            let mut st = after.lock();
            restore_queue(&mut st, &info);
            st.info.state = "working".into();
        }
        turn_ends(&after);
        assert!(!allowed(), "{:?}", info.queue);
        turn_ends(&after);
        after.do_op(send("use fable")).unwrap();
        assert!(allowed());
    }
}

/// A relay's words are told apart whatever the queue does to the message:
/// images numbered on, many waiting, an edit.
#[test]
fn a_relays_words_are_found_in_a_joined_queue() {
    let mut kept = VecDeque::new();
    let whole = |i: usize| format!("[memory] use fable\n\n[Image #1] number {i}");
    let queue: Vec<String> = (0..TYPED_KEPT + 5).map(whole).collect();
    for (i, q) in queue.iter().enumerate() {
        note_typed(&mut kept, &queue, q, Some(&format!("number {i}")));
    }
    assert_eq!(kept.len(), queue.len(), "none that waits is dropped");
    let joined = crate::name::join_queue(
        &queue
            .iter()
            .enumerate()
            .map(|(i, q)| crate::name::renumber(q, |n| Some(n + i)))
            .collect::<Vec<_>>(),
    );
    let (text, lost) = typed_in(&kept, &joined);
    assert!(!text.contains("fable") && !lost, "{text}");
    note_typed(&mut kept, &[], "another", Some(""));
    assert_eq!(kept.len(), queue.len());
    // Part of a line isn't the message.
    let mut kept = VecDeque::new();
    note_typed(&mut kept, &[], "use fable", None);
    assert_eq!(
        typed_in(&kept, "please use fable"),
        ("please use fable".into(), false)
    );
    assert_eq!(typed_in(&kept, "use fable"), (String::new(), true));

    let _home = Home::new();
    let h = host(Config {
        id: "relayed9".into(),
        kind: "claude".into(),
        ..Config::default()
    });
    with_conn(&h, Arc::new(Kept::default()));
    h.lock().info.state = "working".into();
    h.do_op(op("send", |o| {
        o.text = "[memory] use fable\n\nthe docs".into();
        o.typed = Some("the docs".into());
    }))
    .unwrap();
    h.do_op(op("queue_edit", |o| {
        o.text = "[memory] use fable\n\nthe docs, please".into();
    }))
    .unwrap();
    turn_ends(&h);
    assert!(h.lock().cfg.asked_models.is_empty());
}

/// Only the user's own words let agents start a model that runs by name:
/// a message, one edited in the queue, one told a subagent, an answer to a
/// question. Never another agent's message, a result it sends back, rush's
/// notes, or what the question itself or a call's input says.
#[test]
fn only_the_users_words_ask_for_a_model_by_name() {
    let home = Home::new();
    std::fs::write(
        home.path().join("config.json"),
        r#"{"modelTiers":{"fable":"by-name"}}"#,
    )
    .unwrap();
    let answer = |v: Value| {
        op("allow", |o| {
            o.id = "q1".into();
            o.input = RawJson::new(&v.to_string()).ok();
        })
    };
    let send = |text: &str, from: Option<&str>| {
        op("send", |o| {
            o.text = text.into();
            o.exchange = from.map(|kind| {
                Box::new(Exchange {
                    id: "x1".into(),
                    text: text.into(),
                    sender: Peer {
                        kind: kind.into(),
                        ..Peer::default()
                    },
                    ..Exchange::default()
                })
            });
        })
    };
    let cases = [
        ("a message", true, vec![send("have Fable review it", None)]),
        (
            "into the turn",
            true,
            vec![Op {
                guide: true,
                ..send("use fable", None)
            }],
        ),
        ("said no to", false, vec![send("no fable", None)]),
        (
            "a complaint",
            false,
            vec![send("why are you using fable?", None)],
        ),
        (
            "taken back in the same turn",
            false,
            vec![
                Op {
                    guide: true,
                    ..send("use fable", None)
                },
                Op {
                    guide: true,
                    ..send("no, don't use fable", None)
                },
            ],
        ),
        ("another message", false, vec![send("review it", None)]),
        ("an agent's", false, vec![send("use fable", Some("claude"))]),
        ("rush's", false, vec![send("use fable", Some("rush"))]),
        (
            "rush's note",
            false,
            vec![send(
                &format!("{} fable", crate::revive::CUT_AGENTS_NOTE),
                None,
            )],
        ),
        (
            "told a subagent",
            true,
            vec![op("tell", |o| {
                o.id = "a1".into();
                o.text = "use fable".into();
            })],
        ),
        (
            "edited in the queue",
            true,
            vec![
                send("use opus", None),
                op("queue_edit", |o| o.text = "use fable".into()),
            ],
        ),
        (
            "an agent's, edited",
            false,
            vec![
                send("use opus", Some("claude")),
                op("queue_edit", |o| o.text = "use fable".into()),
            ],
        ),
        (
            "an answer",
            true,
            vec![answer(
                json!({"questions": [], "answers": {"Which?": "Fable"}}),
            )],
        ),
        (
            "a question",
            false,
            vec![answer(
                json!({"questions": [{"question": "Fable?"}], "answers": {"Fable?": "No"}}),
            )],
        ),
    ];
    for (i, (what, want, ops)) in cases.into_iter().enumerate() {
        let id = format!("byname{i:02}");
        let h = host(Config {
            id: id.clone(),
            kind: "claude".into(),
            ..Config::default()
        });
        with_conn(&h, Arc::new(Kept::default()));
        {
            let mut st = h.lock();
            st.info.state = "working".into();
            st.pending.insert("q1".into(), Asked { question: true });
        }
        for o in &ops {
            let _ = h.do_op(o.clone());
        }
        // What waits goes at the turn's end.
        turn_ends(&h);
        assert_eq!(h.lock().cfg.asked_models == ["fable"], want, "{what}");
        // Kept in its config, which the refusal reads.
        let refused = crate::byname::refusal(&id, "claude-fable-5-2").is_some();
        assert_eq!(refused, !want, "{what}");
    }
    // A call allowed with fable in its input isn't an answer.
    let h = host(Config {
        id: "byname99".into(),
        kind: "claude".into(),
        ..Config::default()
    });
    with_conn(&h, Arc::new(Kept::default()));
    h.lock()
        .pending
        .insert("q1".into(), Asked { question: false });
    let _ = h.do_op(answer(json!({"answers": {"x": "fable"}})));
    assert!(h.lock().cfg.asked_models.is_empty());
    // /clear begins a conversation the user has asked nothing in; a
    // compaction carries the one it had on.
    h.lock().cfg.asked_models = vec!["fable".into()];
    h.lock().info.state = "idle".into();
    h.do_op(op("compacted", |o| o.text = "s2".into())).unwrap();
    assert_eq!(h.lock().cfg.asked_models, ["fable"]);
    h.lock().info.state = "idle".into();
    h.do_op(op("rewind", |o| o.text = "s3".into())).unwrap();
    assert!(h.lock().cfg.asked_models.is_empty());
}

#[test]
fn turn_cost_takes_the_rise_in_a_running_total() {
    let mut spent = 0.0;
    assert_eq!(turn_cost(&mut spent, 0.5), 0.5);
    assert_eq!(turn_cost(&mut spent, 0.75), 0.25);
    assert_eq!(
        turn_cost(&mut spent, 0.1),
        0.1,
        "a new process counts from zero"
    );
}

#[test]
fn turn_cost_ignores_no_total() {
    let mut spent = 2.0;
    assert_eq!(turn_cost(&mut spent, 0.0), 0.0);
    assert_eq!(spent, 2.0, "a turn with no total forgot the last");
    assert_eq!(turn_cost(&mut spent, 2.5), 0.5);
}

/// The host's cost after a turn whose agent's running total is total.
fn cost_after(h: &Host, total: f64) -> f64 {
    let conn: Arc<dyn Conn> = Arc::new(Kept::default());
    with_conn(h, conn.clone());
    let mut st = h.lock();
    st.info.state = "working".into();
    h.on_turn_end(
        &mut st,
        &conn,
        event::TurnEnd {
            reason: "done".into(),
            cost: total,
            ..Default::default()
        },
    );
    st.info.cost_usd
}

// Rust-only (Go's agent.go:52 and :572 counted each start from zero): a
// resumed agent says its conversation's whole total, which is counted
// once however often the agent or its host starts again; a new
// conversation in the same host adds its own; a total below the last is
// a process counting from zero.
#[test]
fn a_conversations_cost_is_counted_once_across_restarts() {
    let _home = Home::new();
    let id = "costs001";
    let h = host(Config {
        id: id.into(),
        kind: "fake".into(),
        session_id: "s1".into(),
        resume: true,
        ..Config::default()
    });
    assert_eq!(cost_after(&h, 10.0), 10.0);
    assert_eq!(cost_after(&h, 12.0), 12.0);
    // The agent starts again (a wake, an account move) and carries on.
    {
        let mut st = h.lock();
        h.detach(&mut st);
        h.start_locked(&mut st).unwrap();
        let c = h.detach(&mut st).unwrap();
        drop(st);
        stop_agent(&c);
    }
    assert_eq!(cost_after(&h, 12.0), 12.0, "a resume added its total again");
    assert_eq!(cost_after(&h, 15.0), 15.0);

    // This host stops asleep, and the next carries the conversation on.
    let old = {
        let mut st = h.lock();
        st.info.sleeping = true;
        st.info.clone()
    };
    let saved: Info = serde_json::from_slice(&old.to_json()).unwrap();
    assert_eq!(saved.spent_usd, old.spent_usd, "not kept in info.json");
    let h = host(h.lock().cfg.clone());
    restore_sleeping_info(&mut h.lock(), &saved);
    assert_eq!(cost_after(&h, 15.5), 15.5, "a woken host added it again");

    // A new conversation in the same host (afresh, or a fork's own id)
    // counts from zero, the one left still its branch.
    {
        let mut st = h.lock();
        st.cfg.branches.push(Branch {
            session_id: "s1".into(),
            ..Branch::default()
        });
        st.info.session_id = "s2".into();
    }
    assert_eq!(cost_after(&h, 3.0), 18.5);
    // A process that counts from zero says less than the last total.
    assert_eq!(cost_after(&h, 1.0), 19.5);
    assert_eq!(cost_after(&h, 0.0), 19.5, "no total costs nothing");
    // Back to the first conversation: only what it spent since.
    h.lock().info.session_id = "s1".into();
    assert_eq!(cost_after(&h, 16.0), 20.0);
}

// host_test.go:272
#[test]
fn queue_edits() {
    let _home = Home::new();
    let h = host(Config {
        id: "q".into(),
        ..Config::default()
    });
    h.lock().info.queue = ["a", "b", "c", "d"].map(String::from).to_vec();
    for (o, want) in [
        (
            op("queue_edit", |o| {
                o.index = 1;
                o.text = "B".into();
            }),
            "a|B|c|d",
        ),
        (
            op("queue_move", |o| {
                o.index = 3;
                o.to = 0;
            }),
            "d|a|B|c",
        ),
        (op("queue_merge", |o| o.index = 1), "d|a\n\nB|c"),
        (op("queue_remove", |o| o.index = 0), "a\n\nB|c"),
        (
            op("queue_move", |o| {
                o.index = 0;
                o.to = 9;
            }),
            "c|a\n\nB",
        ),
    ] {
        let name = o.op.clone();
        h.edit_queue(&mut h.lock(), o).unwrap();
        assert_eq!(queue(&h), want, "{name}");
    }
    assert!(
        h.edit_queue(&mut h.lock(), op("queue_merge", |o| o.index = 1))
            .is_err(),
        "merging the last item"
    );
    assert!(
        h.edit_queue(&mut h.lock(), op("queue_remove", |o| o.index = 5))
            .is_err(),
        "removing past the end"
    );
    // Named by its text, a message is found where it went.
    h.edit_queue(
        &mut h.lock(),
        op("queue_remove", |o| {
            o.index = 0;
            o.was = "a\n\nB".into();
        }),
    )
    .unwrap();
    assert_eq!(queue(&h), "c");
    let e = h
        .edit_queue(&mut h.lock(), op("queue_remove", |o| o.was = "gone".into()))
        .unwrap_err();
    assert_eq!(e, "that message has already been sent");
}

// host_test.go:310
#[test]
fn queued_images_go_with_their_message() {
    let _home = Home::new();
    let d = tempfile::tempdir().unwrap();
    let pic = d.path().join("shot.jpg").to_string_lossy().into_owned();
    std::fs::write(&pic, "jpeg").unwrap();
    let h = host(Config {
        id: "qi".into(),
        ..Config::default()
    });
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    h.lock().info.state = "working".into();
    h.send("first", &[], false).unwrap();
    h.send("look at this", std::slice::from_ref(&pic), false)
        .unwrap();
    assert!(c.got.lock().unwrap().is_empty());
    assert_eq!(h.lock().info.queue.len(), 2);
    h.send_queue(&mut h.lock());
    let got = c.got.lock().unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].images, vec![pic]);
    assert!(got[0].text.contains("look at this"));
    let st = h.lock();
    assert!(st.info.queue.is_empty() && st.info.queue_images.is_empty());
}

// A queued image whose smaller copy has gone from the session's scratch
// goes as the image itself, not failing every try to send the queue.
#[test]
fn a_queued_image_whose_copy_is_gone_goes_as_itself() {
    let _home = Home::new();
    let d = tempfile::tempdir().unwrap();
    let pic = d.path().join("shot.jpg").to_string_lossy().into_owned();
    std::fs::write(&pic, "jpeg").unwrap();
    let h = host(Config {
        id: "qg".into(),
        ..Config::default()
    });
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    h.lock().info.state = "working".into();
    h.send("look", std::slice::from_ref(&pic), false).unwrap();
    let gone = d
        .path()
        .join("shot-gone.webp")
        .to_string_lossy()
        .into_owned();
    h.lock().pics.insert(pic.clone(), gone);
    h.send_queue(&mut h.lock());
    let got = c.got.lock().unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].images, vec![pic]);
}

// What the agent never took isn't drawn: the queue goes back and each try
// adds no copy of your messages.
#[test]
fn a_send_the_agent_refuses_is_not_echoed() {
    let _home = Home::new();
    let h = host(Config {
        id: "qr".into(),
        ..Config::default()
    });
    with_conn(&h, Arc::new(Refuses));
    h.lock().info.state = "working".into();
    h.send("hello", &[], false).unwrap();
    let before = h.lock().ring.len();
    h.send_queue(&mut h.lock());
    h.send_queue(&mut h.lock());
    let st = h.lock();
    assert_eq!(
        st.info.queue,
        vec!["hello".to_string()],
        "back on the queue"
    );
    let echoed = st.ring[before..]
        .iter()
        .any(|l| String::from_utf8_lossy(l).contains("hello"));
    assert!(!echoed, "not drawn");
}

// host_test.go:538
#[test]
fn rewind_keeps_branches() {
    let _home = Home::new();
    let h = host(Config {
        id: "r".into(),
        session_id: "old".into(),
        resume: true,
        ..Config::default()
    });
    let mut st = h.lock();
    st.began = true;
    st.ring = vec![Arc::from(&br#"{"type":"assistant"}"#[..])];
    st.ring_n = 20;
    st.info.state = "working".into();
    assert!(
        h.rewind(
            &mut st,
            "cut",
            true,
            Some(&Branch {
                from: 3,
                ..Branch::default()
            })
        )
        .is_err(),
        "rewinding mid-turn"
    );
    st.info.state = "idle".into();
    let left = Branch {
        from: 3,
        turns: 5,
        last: "try the cache".into(),
        ..Branch::default()
    };
    h.rewind(&mut st, "cut", true, Some(&left)).unwrap();
    assert!(
        st.cfg.session_id == "cut"
            && st.began
            && st.ring.is_empty()
            && !st.info.rewound_at.is_zero()
            && st.info.session_id == "cut"
    );
    let b = &st.cfg.branches;
    assert!(
        b.len() == 1 && b[0].session_id == "old" && b[0].from == 3 && b[0].last == "try the cache",
        "{b:?}"
    );
    let saved = crate::client::read_config("r").unwrap();
    assert!(saved.session_id == "cut" && saved.branches.len() == 1);
    // Back down the old path: it stops being a branch, and "cut" becomes one.
    h.rewind(
        &mut st,
        "old",
        true,
        Some(&Branch {
            from: 3,
            turns: 2,
            ..Branch::default()
        }),
    )
    .unwrap();
    assert!(
        st.cfg.session_id == "old"
            && st.cfg.branches.len() == 1
            && st.cfg.branches[0].session_id == "cut"
    );
    // Before the first message (/clear): a fresh conversation, nothing to
    // resume, and no cache of its own to call cold.
    st.info.cache_warm = Time::now();
    st.info.context_tokens = 9000;
    h.rewind(
        &mut st,
        "fresh",
        false,
        Some(&Branch {
            from: 1,
            turns: 5,
            ..Branch::default()
        }),
    )
    .unwrap();
    assert!(
        !st.began
            && !st.cfg.resume
            && st.cfg.branches.len() == 2
            && st.info.cache_warm.is_zero()
            && st.info.context_tokens == 0
    );
}

// host_test.go:612
#[test]
fn ring_trims_whole_turns() {
    let _home = Home::new();
    let h = host(Config {
        id: "tr".into(),
        ..Config::default()
    });
    let big = format!(
        r#"{{"type":"assistant","message":{{"content":"{}"}}}}"#,
        "x".repeat(1 << 20)
    );
    let mut st = h.lock();
    for turn in 0..5 {
        h.record(
            &mut st,
            lines::echo_line(&format!("turn {turn}"), &[], None),
        );
        for _ in 0..3 {
            h.record(&mut st, big.clone().into_bytes());
        }
    }
    assert!(st.ring_n <= RING_MAX, "ring holds {}", st.ring_n);
    let from = turn_start(&st.ring[0], &st.ring[1]).expect("the ring starts at a turn");
    assert_eq!(st.info.replay_from, from);
    assert!(
        String::from_utf8_lossy(&st.ring[1]).contains("turn 3"),
        "the ring keeps the last two turns"
    );
    // A turn bigger than the ring keeps its latest part and still says
    // when it began.
    let mut last = Time::default();
    for i in 0..st.ring.len() - 1 {
        if let Some(t) = turn_start(&st.ring[i], &st.ring[i + 1]) {
            last = t;
        }
    }
    for _ in 0..10 {
        h.record(&mut st, big.clone().into_bytes());
    }
    assert!(st.ring_n <= RING_MAX);
    assert_eq!(st.info.replay_from, last);
    // What's kept comes back out whole.
    let mut out = Vec::new();
    unpack(st.ring.last().unwrap(), &mut out).unwrap();
    assert_eq!(out, big.as_bytes());
}

// host_test.go:670: sent now mid-turn, a message stops the turn and waits
// in the queue after what was there; a queued one sent now goes first.
#[test]
fn send_now_mid_turn_cuts_in() {
    let _home = Home::new();
    let h = host(Config {
        id: "q".into(),
        kind: "claude".into(),
        ..Config::default()
    });
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    {
        let mut st = h.lock();
        st.info.state = "working".into();
        st.info.queue = vec!["a".into(), "b".into()];
        st.info.queue_held = true;
    }
    h.send("now", &[], true).unwrap();
    h.do_op(op("queue_send", |o| {
        o.index = 2;
        o.was = "b".into();
    }))
    .unwrap();
    assert_eq!(queue(&h), "b|a|now");
    // Rust-only: what you sent now goes when the turn ends; the hold
    // stays for whatever's queued after it.
    assert!(h.lock().info.queue_held);
    assert_eq!(h.lock().go_now, 3);
    assert_eq!(c.stops.load(Ordering::SeqCst), 2);
}

// host_test.go:688
#[test]
fn steer_queued_does_not_stop() {
    let _home = Home::new();
    let h = host(Config {
        id: "sq".into(),
        kind: "claude".into(),
        ..Config::default()
    });
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    {
        let mut st = h.lock();
        st.info.state = "working".into();
        st.info.queue = vec!["a".into(), "b".into()];
    }
    h.do_op(op("queue_send", |o| {
        o.index = 1;
        o.was = "b".into();
        o.guide = true;
    }))
    .unwrap();
    assert_eq!(queue(&h), "a");
    let got = c.got.lock().unwrap();
    assert!(got.len() == 1 && got[0].text == "b", "{got:?}");
    assert_eq!(c.stops.load(Ordering::SeqCst), 0);
}

// host_test.go:703: each message's images stay its own.
#[test]
fn cut_in_keeps_images() {
    let _home = Home::new();
    let d = tempfile::tempdir().unwrap();
    let pic = d.path().join("shot.jpg").to_string_lossy().into_owned();
    std::fs::write(&pic, "jpeg").unwrap();
    let h = host(Config {
        id: "qc".into(),
        kind: "claude".into(),
        ..Config::default()
    });
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    {
        let mut st = h.lock();
        st.info.state = "working".into();
        st.info.queue_held = true;
    }
    h.send("a", &[], false).unwrap();
    h.send("b", std::slice::from_ref(&pic), false).unwrap();
    h.send("now", std::slice::from_ref(&pic), true).unwrap();
    h.do_op(op("queue_send", |o| {
        o.index = 2;
        o.was = "b".into();
    }))
    .unwrap();
    assert_eq!(queue(&h), "b|a|now");
    assert_eq!(
        h.lock().info.queue_images,
        vec![vec![pic.clone()], vec![], vec![pic]]
    );
    assert_eq!(c.stops.load(Ordering::SeqCst), 2);
}

// Rust-only: idle with its queue held (the runaway guard's hold), a
// message waits in the queue; let go, it's sent; sent now, it goes.
#[test]
fn held_idle_holds_the_next_turn() {
    let _home = Home::new();
    let h = host(Config {
        id: "hi".into(),
        kind: "claude".into(),
        ..Config::default()
    });
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    {
        let mut st = h.lock();
        st.info.state = "idle".into();
        st.info.queue_held = true;
    }
    h.send("next", &[], false).unwrap();
    assert_eq!(queue(&h), "next");
    assert!(c.got.lock().unwrap().is_empty());
    h.do_op(op("queue_hold", |o| o.now = false)).unwrap();
    assert_eq!(queue(&h), "");
    assert_eq!(c.got.lock().unwrap()[0].text, "next");
    h.lock().info.state = "idle".into();
    h.lock().info.queue_held = true;
    h.send("go", &[], true).unwrap();
    assert_eq!(c.got.lock().unwrap().last().unwrap().text, "go");
}

// host_test.go:732: a message sent while idle, with the queue still
// waiting and not held, goes after what's queued, all of it together.
#[test]
fn idle_send_joins_the_queue() {
    let _home = Home::new();
    let h = host(Config {
        id: "iq".into(),
        kind: "claude".into(),
        ..Config::default()
    });
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    {
        let mut st = h.lock();
        st.info.state = "idle".into();
        st.info.queue = vec!["a".into(), "b".into()];
    }
    h.send("new", &[], false).unwrap();
    assert!(h.lock().info.queue.is_empty());
    let got = c.got.lock().unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(
        got[0].text,
        join_queue(&["a".into(), "b".into(), "new".into()])
    );
}

/// Hooks whose retitler answers `answer` and sends what it was asked down
/// the channel.
fn retitling(answer: &'static str) -> (Hooks, std::sync::mpsc::Receiver<String>) {
    let (tx, rx) = std::sync::mpsc::channel();
    let tx = Mutex::new(tx);
    let hooks = Hooks {
        retitler: Some(Arc::new(move |_: &Registry, _: &str, text: &str| {
            let _ = tx.lock().unwrap().send(text.to_string());
            answer.to_string()
        })),
        ..Hooks::quiet()
    };
    (hooks, rx)
}

/// The `retitled` events in session id's log, each as (from, to).
fn retitled(id: &str) -> Vec<(String, String)> {
    crate::events::flush();
    std::fs::read_to_string(crate::paths::events_path(id))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["kind"] == "retitled")
        .map(|v| {
            (
                v["from"].as_str().unwrap_or("").to_string(),
                v["to"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

// Rust-only: every fourth message of yours a model is asked whether the
// session's title still says what it's about, and its new one is taken
// when the name is still the model's last. rush's own notes aren't
// messages of yours; a name you set stays; the same title back changes
// nothing.
#[test]
fn retitled_when_its_direction_changes() {
    use crate::revive::{CUT_NOTE, REVIVE_NOTE};
    const OLD: &str = "Fix Queue Delivery";
    const NEW: &str = "Queue Delivery and Metrics";
    struct Case {
        id: &'static str,
        /// The name you gave it, when you did.
        yours: &'static str,
        said: &'static [&'static str],
        answer: &'static str,
        asked: bool,
        name: &'static str,
    }
    let four: &[&str] = &["add metrics", "count retries", "a dashboard", "alerts too"];
    let cases = [
        Case {
            id: "rt-four",
            yours: "",
            said: four,
            answer: NEW,
            asked: true,
            name: NEW,
        },
        Case {
            id: "rt-three",
            yours: "",
            said: &["add metrics", "count retries", "a dashboard"],
            answer: NEW,
            asked: false,
            name: OLD,
        },
        Case {
            id: "rt-notes",
            yours: "",
            said: &[
                "add metrics",
                REVIVE_NOTE,
                "count retries",
                CUT_NOTE,
                "a dashboard",
            ],
            answer: NEW,
            asked: false,
            name: OLD,
        },
        Case {
            id: "rt-yours",
            yours: "my queue work",
            said: four,
            answer: NEW,
            asked: false,
            name: "my queue work",
        },
        Case {
            id: "rt-same",
            yours: "",
            said: four,
            answer: "fix queue delivery.",
            asked: true,
            name: OLD,
        },
    ];
    let _home = Home::new();
    for c in cases {
        let cfg = Config {
            id: c.id.into(),
            name: OLD.into(),
            auto_title: OLD.into(),
            prompt: "the queue drops messages".into(),
            ..Config::default()
        };
        std::fs::create_dir_all(dir(&cfg.id)).unwrap();
        let (hooks, asked) = retitling(c.answer);
        let (h, _rx) = build(registry(), hooks, cfg);
        with_conn(&h, Arc::new(Kept::default()));
        {
            let mut st = h.lock();
            st.info.state = "working".into();
            if !c.yours.is_empty() {
                st.cfg.name = c.yours.into();
                st.info.name = c.yours.into();
            }
        }
        for m in c.said {
            h.send(m, &[], false).unwrap();
        }
        if !c.asked {
            // Nothing was started to ask: there's nothing to wait for.
            assert!(asked.try_recv().is_err(), "{}: asked", c.id);
        } else {
            let text = asked
                .recv_timeout(Duration::from_secs(10))
                .unwrap_or_else(|_| panic!("{}: never asked", c.id));
            assert_eq!(
                text,
                crate::title::again_prompt(
                    OLD,
                    "the queue drops messages",
                    &c.said.iter().map(|m| m.to_string()).collect::<Vec<_>>()
                ),
                "{}",
                c.id
            );
            // The answer is taken on the host's thread; taking it here too
            // says how it stands without waiting for that: whichever is
            // first renames it, the other finds it done.
            h.take_title(OLD, c.answer, true);
        }
        let st = h.lock();
        assert_eq!(st.cfg.name, c.name, "{}", c.id);
        assert_eq!(st.info.name, c.name, "{}", c.id);
        let renamed = c.name == NEW;
        assert_eq!(
            st.cfg.auto_title,
            if renamed { NEW } else { OLD },
            "{}",
            c.id
        );
        drop(st);
        let want: Vec<(String, String)> = if renamed {
            vec![(OLD.into(), NEW.into())]
        } else {
            Vec::new()
        };
        assert_eq!(retitled(c.id), want, "{}", c.id);
        // What's kept of it survives the host sleeping.
        let saved: Config =
            serde_json::from_str(&std::fs::read_to_string(dir(c.id).join("config.json")).unwrap())
                .unwrap();
        assert_eq!(
            saved.auto_title,
            if renamed { NEW } else { OLD },
            "{}",
            c.id
        );
    }
}

// The notes after rush's own don't hide the messages of yours round them:
// the fourth of yours asks, with those four and no note.
#[test]
fn retitling_counts_only_your_messages() {
    use crate::revive::REVIVE_NOTE;
    let _home = Home::new();
    let cfg = Config {
        id: "rt-count".into(),
        name: "Fix Queue Delivery".into(),
        auto_title: "Fix Queue Delivery".into(),
        prompt: "the queue drops messages".into(),
        ..Config::default()
    };
    std::fs::create_dir_all(dir(&cfg.id)).unwrap();
    let (hooks, asked) = retitling("Queue Delivery and Metrics");
    let (h, _rx) = build(registry(), hooks, cfg);
    with_conn(&h, Arc::new(Kept::default()));
    h.lock().info.state = "working".into();
    for m in ["one", REVIVE_NOTE, "two", "three", REVIVE_NOTE] {
        h.send(m, &[], false).unwrap();
    }
    assert!(asked.try_recv().is_err(), "three of yours so far");
    assert_eq!(h.lock().cfg.title_since, 3);
    h.send("four", &[], false).unwrap();
    let text = asked.recv_timeout(Duration::from_secs(10)).unwrap();
    for m in ["one", "two", "three", "four"] {
        assert!(
            text.contains(&format!("<message>\n{m}\n</message>")),
            "{text}"
        );
    }
    assert!(!text.contains(REVIVE_NOTE), "{text}");
    assert_eq!(h.lock().cfg.title_since, 0, "counted from here again");
}

// Rust-only: a helper is named by the job it has now. Its lead's message
// has the name looked at straight away, told it's a helper; another
// session's message, or the same one's answer to a question, doesn't.
#[test]
fn a_leads_message_names_its_helper_again() {
    const OLD: &str = "Tag Lists";
    const NEW: &str = "Devices Page";
    // (id, who it works for, the exchange's phase, asked)
    let cases = [
        ("hn-lead", "source", "message", true),
        ("hn-other", "someone", "message", false),
        ("hn-answer", "source", "result", false),
        ("hn-own", "", "message", false),
    ];
    let _home = Home::new();
    for (id, lead, phase, want) in cases {
        let mut cfg = Config {
            id: id.into(),
            name: OLD.into(),
            auto_title: OLD.into(),
            prompt: "list the tags".into(),
            ..Config::default()
        };
        if !lead.is_empty() {
            cfg.meta.insert("spawnedBy".into(), lead.into());
        }
        std::fs::create_dir_all(dir(&cfg.id)).unwrap();
        let (hooks, asked) = retitling(NEW);
        let (h, _rx) = build(registry(), hooks, cfg);
        with_conn(&h, Arc::new(Kept::default()));
        h.lock().info.state = "working".into();
        let mut e = exchange("e1", "Next, redo the devices page", "claude");
        e.phase = phase.into();
        let text = e.text.clone();
        h.send_exchange(&text, &[], false, Some(Box::new(e)), "")
            .unwrap();
        if !want {
            assert!(asked.try_recv().is_err(), "{id}");
            assert_eq!(h.lock().cfg.title_recent.len(), 0, "{id}");
            continue;
        }
        let told = asked.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(told.contains("<helper/>"), "{told}");
        assert!(told.contains("redo the devices page"), "{told}");
    }
}

// Rust-only: Claude Code keeps a subagent's first name however often it's
// sent on; the host takes the new work from the message's summary, over
// the list Claude Code keeps, and it survives a restart.
#[test]
fn a_subagent_sent_new_work_goes_by_it() {
    let _home = Home::new();
    let h = host(Config {
        id: "sn".into(),
        kind: "fake".into(),
        ..Config::default()
    });
    std::fs::create_dir_all(dir("sn")).unwrap();
    let send = |to: &str, summary: &str| event::Message {
        role: "assistant".into(),
        parts: vec![event::Part {
            kind: event::PartKind::ToolCall,
            call: Some(Box::new(tool::Call {
                id: "t1".into(),
                name: "SendMessage".into(),
                raw: Some(
                    RawJson::new(
                        &serde_json::json!({"to": to, "summary": summary, "message": "x"})
                            .to_string(),
                    )
                    .unwrap(),
                ),
                ..tool::Call::default()
            })),
            ..event::Part::default()
        }],
        ..event::Message::default()
    };
    let listed = |id: &str| crate::wire::Task {
        id: id.into(),
        label: "Tag lists".into(),
        ..Default::default()
    };
    let mut st = h.lock();
    st.info.background = vec![listed("a1"), listed("b2")];
    // (to, the summary, a1's name after, b2's)
    for (to, summary, a1, b2) in [
        ("a1", "Thanks, that's merged", "Tag lists", "Tag lists"),
        (
            "a1",
            "Merged; next: the Devices page",
            "The Devices page",
            "Tag lists",
        ),
        ("a1", "Yes, go on", "The Devices page", "Tag lists"),
        (
            "b2 [3fa9c1]",
            "New: the VR page",
            "The Devices page",
            "The VR page",
        ),
        ("main", "Next: nothing", "The Devices page", "The VR page"),
    ] {
        h.on_message(&mut st, &send(to, summary));
        let got: Vec<&str> = st
            .info
            .background
            .iter()
            .map(|t| t.label.as_str())
            .collect();
        assert_eq!(got, [a1, b2], "{summary}");
    }
    assert_eq!(st.info.sub_names.len(), 2);
    let saved: Config =
        serde_json::from_str(&std::fs::read_to_string(dir("sn").join("config.json")).unwrap())
            .unwrap();
    assert_eq!(saved.sub_names, st.info.sub_names);
}

// A config saved before sessions were named again still loads, and what's
// kept for it is written only once there is some.
#[test]
fn a_config_without_title_fields_loads() {
    let old: Config = serde_json::from_str(r#"{"id":"x","name":"Fix Queue Delivery"}"#).unwrap();
    assert!(old.auto_title.is_empty() && old.title_recent.is_empty() && old.title_since == 0);
    assert!(!String::from_utf8_lossy(&old.to_json_indent()).contains("autoTitle"));
    let mut c = old.clone();
    c.auto_title = "Fix Queue Delivery".into();
    c.title_recent = vec!["add metrics".into()];
    c.title_since = 1;
    let back: Config = serde_json::from_slice(&c.to_json_indent()).unwrap();
    assert_eq!(back, c);
}

// host_test.go:748
#[test]
fn named_from_first_message() {
    let _home = Home::new();
    let h = host(Config {
        id: "nf".into(),
        name: "fresh session in app".into(),
        name_first: true,
        ..Config::default()
    });
    with_conn(&h, Arc::new(Kept::default()));
    {
        let mut st = h.lock();
        st.info.state = "working".into();
        st.info.name = st.cfg.name.clone();
    }
    h.send("[Image #1] retry the upload <pasted_content id=\"a\">\nlots\n</pasted_content> when it times out please now", &[], false).unwrap();
    assert_eq!(h.lock().info.name, "retry the upload when it times");
    assert!(!h.lock().cfg.name_first);
    h.send("something else", &[], false).unwrap();
    assert_eq!(h.lock().info.name, "retry the upload when it times");
}

// host_test.go:765: /clear rewinds to a fresh conversation, named again by
// its next message.
#[test]
fn rewind_fresh_renames() {
    let _home = Home::new();
    let h = host(Config {
        id: "cl".into(),
        session_id: "old".into(),
        resume: true,
        cwd: "/work/app".into(),
        name: "fix the upload".into(),
        ..Config::default()
    });
    with_conn(&h, Arc::new(Kept::default()));
    {
        let mut st = h.lock();
        st.began = true;
        st.info.state = "idle".into();
        st.info.name = "fix the upload".into();
        h.rewind(
            &mut st,
            "new",
            false,
            Some(&Branch {
                from: 1,
                turns: 4,
                ..Branch::default()
            }),
        )
        .unwrap();
        assert!(
            st.info.name == "fresh session in app"
                && st.cfg.name_first
                && st.cfg.branches.len() == 1
                && st.cfg.branches[0].session_id == "old"
        );
    }
    // The rewind let its agent go: the next message starts one, a fake.
    h.lock().cfg.kind = "claude".into();
    let home = Home::new();
    h.lock().cfg.account.dir = home.path().to_string_lossy().into_owned();
    h.send("add retries to the upload", &[], false).unwrap();
    assert_eq!(h.lock().info.name, "add retries to the upload");
    let mut st = h.lock();
    st.info.state = "idle".into();
    h.rewind(
        &mut st,
        "old",
        true,
        Some(&Branch {
            from: 1,
            ..Branch::default()
        }),
    )
    .unwrap();
    assert!(!st.cfg.name_first && st.info.name == "add retries to the upload");
}

// host_test.go:789: #compact by another model carries on in a fresh
// conversation that starts with the summary, under the same name.
#[test]
fn compacted_keeps_name() {
    let home = Home::new();
    let h = host(Config {
        id: "cp".into(),
        kind: "fake".into(),
        session_id: "old".into(),
        resume: true,
        cwd: "/work/app".into(),
        name: "fix the upload".into(),
        account: Profile {
            kind: Kind::from("fake"),
            name: "fake".into(),
            dir: home.path().to_string_lossy().into_owned(),
        },
        ..Config::default()
    });
    with_conn(&h, Arc::new(Kept::default()));
    let (sid, at) = {
        let mut st = h.lock();
        st.began = true;
        st.info.state = "idle".into();
        st.info.name = "fix the upload".into();
        st.info.session_id = "old".into();
        h.publish(&mut st);
        (st.info.session_id.clone(), st.info.updated_at)
    };
    // One whose snapshot is out of date is refused.
    let stale = op("compacted_checked", |o| {
        o.text = "new".into();
        o.expected_session = "older".into();
        o.expected_updated_at = at;
    });
    assert!(
        h.do_op(stale)
            .unwrap_err()
            .starts_with("the session changed while summarising")
    );
    h.do_op(op("compacted_checked", |o| {
        o.text = "new".into();
        o.message = "summary: it was all about uploads".into();
        o.branch = Some(Branch {
            from: 1,
            turns: 4,
            ..Branch::default()
        });
        o.expected_session = sid;
        o.expected_updated_at = at;
    }))
    .unwrap();
    let st = h.lock();
    assert_eq!(st.cfg.session_id, "new");
    assert!(
        st.info.name == "fix the upload"
            && !st.cfg.name_first
            && st.cfg.branches.len() == 1
            && st.cfg.branches[0].session_id == "old"
    );
    let starts = std::fs::read_to_string(home.path().join("starts.log")).unwrap();
    assert_eq!(
        starts, "start\n",
        "the summary goes to a fresh conversation"
    );
}

// events_test.go:12
#[test]
fn events_log_state_changes_once() {
    let _home = Home::new();
    let h = host(Config {
        id: "ev".into(),
        ..Config::default()
    });
    let mut st = h.lock();
    st.logged = None;
    std::fs::remove_file(crate::paths::events_path("ev")).ok();
    crate::events::flush();
    std::fs::remove_file(crate::paths::events_path("ev")).ok();
    st.info.state = "working".into();
    h.note_state(&mut st);
    h.note_state(&mut st); // unchanged: not logged again
    st.info.state = "idle".into();
    st.info.background = vec![Task {
        id: "b1".into(),
        ..Task::default()
    }];
    h.note_state(&mut st);
    h.event(&st, "check-in", json!({"why": "long background tasks"}));
    crate::events::flush();
    let b = std::fs::read_to_string(crate::paths::events_path("ev")).unwrap();
    let (mut kinds, mut states) = (Vec::new(), Vec::new());
    for l in b.lines() {
        let v: Value = serde_json::from_str(l).unwrap();
        assert!(v["t"].is_string(), "{l}");
        kinds.push(v["kind"].as_str().unwrap().to_string());
        states.push(v["info"]["state"].as_str().unwrap_or("").to_string());
    }
    assert_eq!(kinds, ["state", "state", "check-in"]);
    assert_eq!(&states[..2], ["working", "idle"]);
}

pub(super) fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// A git repository with one commit on main, and that commit.
pub(super) fn main_repo() -> (tempfile::TempDir, PathBuf, String) {
    let d = tempfile::tempdir().unwrap();
    let main = std::fs::canonicalize(d.path()).unwrap();
    git(&main, &["init", "-q", "-b", "main"]);
    git(
        &main,
        &[
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "first",
        ],
    );
    let head = git(&main, &["rev-parse", "HEAD"]);
    (d, main, head)
}

// workspace_test.go:36: a session asking for its own worktree gets one
// before its agent starts, from the main checkout, and records it.
#[test]
fn own_worktree_recorded_at_start() {
    let _home = Home::new();
    let (_d, main, head) = main_repo();
    let m = main.to_string_lossy().into_owned();
    let h = host(Config {
        id: "abc123".into(),
        cwd: m.clone(),
        own_worktree: true,
        ..Config::default()
    });
    h.make_own_worktree();
    let want = main
        .join(".claude")
        .join("worktrees")
        .join("abc123")
        .to_string_lossy()
        .into_owned();
    let mut st = h.lock();
    let w = st.cfg.workspace.clone().unwrap();
    assert!(
        w.path == want
            && w.branch == "rush/abc123"
            && w.base == head
            && w.target == "main"
            && w.repo == m
            && w.own,
        "{w:?}"
    );
    assert!(
        st.cfg.cwd == want
            && st.info.cwd == want
            && st.info.workspace.as_ref() == Some(&w)
            && !st.cfg.own_worktree
    );
    assert!(crate::workspace::is_own_worktree(&w.path, &w.branch));
    let saved = crate::client::read_config("abc123").unwrap();
    assert_eq!(saved.workspace.unwrap().branch, "rush/abc123");
    let n = crate::workspace::workspace_note(Some(&w));
    assert!(n.contains(&want) && n.contains("rush/abc123"));
    // Its worktree removed, a later start goes back to the main checkout.
    git(&main, &["worktree", "remove", "--force", &want]);
    h.leave_gone_worktree(&mut st);
    assert!(st.cfg.cwd == m && st.cfg.workspace.is_none());
}

// workspace_test.go:74: one that went into a worktree by itself has it
// filled in from git, not as rush's own.
#[test]
fn workspace_found_from_git() {
    let _home = Home::new();
    let (_d, main, head) = main_repo();
    let other = main.join(".claude").join("worktrees").join("agent-x");
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feature",
            &other.to_string_lossy(),
        ],
    );
    let o = other.to_string_lossy().into_owned();
    let h = host(Config {
        id: "def456".into(),
        cwd: o.clone(),
        ..Config::default()
    });
    h.note_workspace(&o);
    let st = h.lock();
    let w = st.info.workspace.clone().unwrap();
    assert!(
        !w.own && w.branch == "feature" && w.path == o && w.target == "main" && w.base == head,
        "{w:?}"
    );
    assert_eq!(
        crate::workspace::workspace_note(st.cfg.workspace.as_ref()),
        ""
    );
}

/// Reads c's lines until one decodes to something want takes.
pub(super) fn next(c: &Client, mut want: impl FnMut(&Line) -> bool) -> Line {
    loop {
        let l = c
            .lines
            .recv_timeout(Duration::from_secs(10))
            .expect("a line from the host");
        let ev = lines::decode(&l)
            .unwrap_or_else(|e| panic!("decode {}: {e}", String::from_utf8_lossy(&l)));
        if want(&ev) {
            return ev;
        }
    }
}

pub(super) fn in_state(s: &'static str) -> impl FnMut(&Line) -> bool {
    move |l| matches!(l, Line::Info(i) if i.state == s)
}

// agent_test.go:76: a host runs any agent through its adapter: the
// approval it asks, answered by a client, the turn's end, and the next
// message to the same agent.
#[test]
fn host_runs_any_agent() {
    let home = Home::new();
    let hp = home.path();
    let id = "fake1";
    std::fs::create_dir_all(dir(id)).unwrap();
    let cfg = Config {
        id: id.into(),
        session_id: "fake-0000".into(),
        kind: "fake".into(),
        cwd: hp.to_string_lossy().into_owned(),
        account: Profile {
            kind: Kind::from("fake"),
            name: "fake".into(),
            dir: hp.to_string_lossy().into_owned(),
        },
        prompt: "hi".into(),
        ..Config::default()
    };
    std::fs::write(dir(id).join("config.json"), cfg.to_json_indent()).unwrap();
    let hp2 = hp.clone();
    let server = std::thread::spawn(move || {
        Home::enter(&hp2);
        run_with(registry(), Hooks::quiet(), id)
    });
    // The socket is there once the host listens: its folder says when.
    let w = rush_sys::fswait::Watcher::new();
    w.watch(&[dir(id)]);
    let c = loop {
        if let Ok(c) = Client::dial(id) {
            break c;
        }
        assert!(
            w.wait(None, Some(Duration::from_secs(10))),
            "the host never listened"
        );
    };
    let Line::Event(Event::Approval(ap)) =
        next(&c, |l| matches!(l, Line::Event(Event::Approval(_))))
    else {
        unreachable!()
    };
    assert_eq!(ap.call.input.command, "echo hi");
    let Line::Info(i) = next(&c, in_state("blocked")) else {
        unreachable!()
    };
    assert!(i.kind == "fake" && i.needs.contains("echo hi"), "{i:?}");
    c.allow(&ap.id, None, false).unwrap();
    next(&c, |l| matches!(l, Line::Answered(id) if id == "ap1"));
    let Line::Event(Event::Message(m)) = next(
        &c,
        |l| matches!(l, Line::Event(Event::Message(m)) if m.role == "user"),
    ) else {
        unreachable!()
    };
    assert_eq!(m.parts[0].output.as_ref().unwrap().text, "answered yes");
    let Line::Info(i) = next(&c, in_state("idle")) else {
        unreachable!()
    };
    assert!(
        i.cost_usd == 0.02 && i.session_id == "fake-session",
        "{i:?}"
    );

    // A second client is replayed the conversation without streamed deltas.
    let c2 = Client::dial(id).unwrap();
    let mut replay = Vec::new();
    loop {
        let l = c2.lines.recv_timeout(Duration::from_secs(10)).unwrap();
        let s = String::from_utf8(l).unwrap();
        let end = s.contains(r#""type":"agtop_info""#);
        replay.push(s);
        if end {
            break;
        }
    }
    drop(c2);
    let joined = replay.join("\n");
    assert!(
        !joined.contains(r#""t":"delta""#)
            && joined.contains(r#""agtop_sent":true"#)
            && joined.contains("answered yes"),
        "{joined}"
    );

    // The next message goes to the same agent: an idle one is never stopped.
    c.send("again").unwrap();
    next(
        &c,
        |l| matches!(l, Line::Event(Event::Approval(a)) if a.call.input.command == "echo again"),
    );
    let starts = std::fs::read_to_string(hp.join("starts.log")).unwrap();
    assert_eq!(starts, "start\n");
    // An op the host can't do is answered with why.
    c.allow("nope", None, false).unwrap();
    next(
        &c,
        |l| matches!(l, Line::Error(e) if e == "no pending request nope"),
    );
    c.stop().unwrap();
    join_within(server, Duration::from_secs(20)).unwrap();
    let info = crate::client::read_info_file(id).unwrap();
    assert_eq!(info.state, "stopped");
    assert!(!sock_path(id).exists(), "the socket outlived the host");
    let ev = std::fs::read_to_string(crate::paths::events_path(id)).unwrap_or_default();
    crate::events::flush();
    let ev = if ev.is_empty() {
        std::fs::read_to_string(crate::paths::events_path(id)).unwrap()
    } else {
        ev
    };
    assert!(ev.contains("host-started"), "{ev}");
}

// reload_test.go TestRestartedHostIsReachedWithItsOwnInfo: a host that
// can be reached has written its own info, so a client that reaches one
// just restarted reads its start, not the old host's.
#[test]
fn a_host_is_reached_with_its_own_info() {
    let home = Home::new();
    let hp = home.path();
    let id = "again1";
    std::fs::create_dir_all(dir(id)).unwrap();
    let cfg = Config {
        id: id.into(),
        kind: "fake".into(),
        cwd: hp.to_string_lossy().into_owned(),
        account: Profile {
            kind: Kind::from("fake"),
            name: "fake".into(),
            dir: hp.to_string_lossy().into_owned(),
        },
        ..Config::default()
    };
    std::fs::write(dir(id).join("config.json"), cfg.to_json_indent()).unwrap();
    // The host before's info, as it left it.
    let old = Info {
        id: id.into(),
        state: "idle".into(),
        generation: 4,
        started_at: rush_state::Time::from_unix(1_700_000_000, 0),
        ..Default::default()
    };
    std::fs::write(dir(id).join("info.json"), serde_json::to_vec(&old).unwrap()).unwrap();
    let hp2 = hp.clone();
    let server = std::thread::spawn(move || {
        Home::enter(&hp2);
        run_with(registry(), Hooks::quiet(), id)
    });
    // The socket is there once the host listens: its folder says when,
    // looked at again every 50ms in case the watch misses the socket.
    let w = rush_sys::fswait::Watcher::new();
    w.watch(&[dir(id)]);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let c = loop {
        if let Ok(c) = Client::dial(id) {
            break c;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the host never listened"
        );
        w.wait(None, Some(Duration::from_millis(50)));
    };
    let file = crate::client::read_info_file(id).unwrap();
    assert!(
        file.generation == 5 && file.started_at.after(old.started_at),
        "reached the host, but its info is the one before's: {file:?}"
    );
    c.stop().unwrap();
    join_within(server, Duration::from_secs(20)).unwrap();
}

// hello_test.go:17: a client that says nothing (an older rush) has its
// first op carried out, and gets lines as they are.
#[test]
fn a_client_without_hello_is_served() {
    let home = Home::new();
    let hp = home.path();
    let id = "old1";
    std::fs::create_dir_all(dir(id)).unwrap();
    let cfg = Config {
        id: id.into(),
        kind: "fake".into(),
        cwd: hp.to_string_lossy().into_owned(),
        account: Profile {
            kind: Kind::from("fake"),
            name: "fake".into(),
            dir: hp.to_string_lossy().into_owned(),
        },
        ..Config::default()
    };
    std::fs::write(dir(id).join("config.json"), cfg.to_json_indent()).unwrap();
    let hp2 = hp.clone();
    let server = std::thread::spawn(move || {
        Home::enter(&hp2);
        run_with(registry(), Hooks::quiet(), id)
    });
    let w = rush_sys::fswait::Watcher::new();
    w.watch(&[dir(id)]);
    let c = loop {
        if let Ok(c) = Client::dial_raw(id) {
            break c;
        }
        assert!(
            w.wait(None, Some(Duration::from_secs(10))),
            "the host never listened"
        );
    };
    c.send("hi").unwrap(); // before any hello wait is over
    next(
        &c,
        |l| matches!(l, Line::Event(Event::Approval(a)) if a.call.input.command == "echo hi"),
    );
    c.stop().unwrap();
    join_within(server, Duration::from_secs(20)).unwrap();
}

#[test]
fn needs_say_what_a_call_works_on() {
    let c = tool::Call {
        name: "Bash".into(),
        input: tool::Input {
            command: "go test\n./...".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(needs_call(&c), "Bash go test");
    // A parent judging it reads it whole.
    assert_eq!(call_text(&c), "Bash: go test\n./...");
    let long = tool::Call {
        name: "Bash".into(),
        input: tool::Input {
            command: "é".repeat(3000),
            cwd: "/w".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let t = call_text(&long);
    assert!(
        t.ends_with('…') && t.len() <= 4000 + '…'.len_utf8(),
        "{}",
        t.len()
    );
    let c = tool::Call {
        name: "Ask".into(),
        raw: Some(RawJson::new(r#"{"questions":[{"question":"Which?"}]}"#).unwrap()),
        ..Default::default()
    };
    assert_eq!(needs_call(&c), "Ask Which?");
    assert_eq!(
        call_text(&c),
        r#"Ask: {"questions":[{"question":"Which?"}]}"#
    );
    assert_eq!(first_line(&"é".repeat(201)), "é".repeat(200) + "…");
    assert_eq!(first_line(&"é".repeat(200)), "é".repeat(200));
    assert!(retry_prompt("API Error: 529").starts_with(RETRY_PROMPT_START));
    let _ = rush_core::adapter::Has::Yes;
}

/// A conn that refuses every message.
struct Refuses;

impl Conn for Refuses {
    fn send(&self, _: Input) -> adapter::Result<()> {
        Err("rejected".into())
    }
    fn answer(&self, _: &str, _: &str) -> adapter::Result<()> {
        Ok(())
    }
    fn interrupt(&self) -> adapter::Result<()> {
        Ok(())
    }
    fn set_model(&self, _: &str) -> adapter::Result<()> {
        Ok(())
    }
    fn set_mode(&self, _: &str) -> adapter::Result<()> {
        Ok(())
    }
    fn close(&self) -> adapter::Result<()> {
        Ok(())
    }
}

fn exchange(id: &str, text: &str, kind: &str) -> Exchange {
    Exchange {
        id: id.into(),
        text: text.into(),
        sender: Peer {
            session_id: "source".into(),
            kind: kind.into(),
            ..Peer::default()
        },
        ..Exchange::default()
    }
}

// exchange_test.go:14: another agent's message guided into a turn keeps
// where it came from; one the agent refuses isn't recorded as taken.
#[test]
fn exchange_guide_and_rejected_delivery() {
    let _home = Home::new();
    let e = exchange("x", "check this", "codex");
    let h = host(Config {
        id: "dest".into(),
        kind: "claude".into(),
        ..Config::default()
    });
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    h.lock().info.state = "working".into();
    h.do_op(op("send", |o| {
        o.text = e.text.clone();
        o.guide = true;
        o.exchange = Some(Box::new(e.clone()));
    }))
    .unwrap();
    assert_eq!(c.got.lock().unwrap().len(), 1);
    assert_eq!(c.stops.load(Ordering::SeqCst), 0);
    assert!(h.lock().info.queue.is_empty());
    let mut d = lines::Decoder::default();
    let mut got = Vec::new();
    let ring = h.lock().ring.clone();
    for l in ring {
        let mut b = Vec::new();
        unpack(&l, &mut b).unwrap();
        for ev in d.decode(&b).unwrap_or_default() {
            if let Line::Event(Event::Exchange(x)) = ev {
                got.push(x);
            }
        }
    }
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].sender.kind == "codex" && got[0].receiver.kind == "claude");
    assert_eq!(
        crate::exchange_journal::read_exchanges("dest").len(),
        1,
        "kept in the journal"
    );

    let h = host(Config {
        id: "reject".into(),
        kind: "claude".into(),
        ..Config::default()
    });
    with_conn(&h, Arc::new(Refuses));
    let mut st = h.lock();
    let r = h.deliver_inline(
        &mut st,
        &e.text,
        &[],
        &[],
        Some(Box::new(e.clone())),
        "",
        false,
    );
    assert!(r.is_err(), "accepted a refused delivery");
    assert!(
        st.ring.is_empty(),
        "a failed delivery was recorded as taken"
    );
}

// host.go:1907, :1916: an exchange the host takes goes on the feed while
// it's on, in the two agents' thread.
#[test]
fn a_taken_exchange_goes_on_the_feed() {
    let home = Home::new();
    std::fs::write(home.path().join("config.json"), r#"{"twatter":true}"#).unwrap();
    let mut e = exchange("fx", "please look at the cache", "codex");
    e.direction = "received".into();
    e.receiver = Peer {
        session_id: "dest".into(),
        kind: "claude".into(),
        name: "Beta".into(),
    };
    let h = host(Config {
        id: "dest".into(),
        kind: "claude".into(),
        ..Config::default()
    });
    h.do_op(op("exchange", |o| o.exchange = Some(Box::new(e.clone()))))
        .unwrap();
    let feed = rush_room::community::Feed::new();
    let w = rush_sys::fswait::Watcher::new();
    std::fs::create_dir_all(home.path().join("community")).unwrap();
    w.watch(&[home.path().join("community")]);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let rows = loop {
        let rows = feed.list().unwrap_or_default();
        let now = std::time::Instant::now();
        if !rows.is_empty() || now >= deadline {
            break rows;
        }
        w.wait(None, Some((deadline - now).min(Duration::from_millis(50))));
    };
    assert_eq!(rows.len(), 1, "not on the feed: {rows:?}");
    let m = &rows[0].messages[0];
    assert_eq!(m.author.session_id, "source");
    assert_eq!(m.exchange, "fx");
    assert_eq!(m.text, "please look at the cache");
    assert_eq!(rows[0].to.as_ref().map(|a| a.name.as_str()), Some("Beta"));
}

// exchange_test.go:48
#[test]
fn exchange_queue_retains_attribution() {
    let _home = Home::new();
    let e = exchange("queued", "agent input", "kimi");
    let h = host(Config {
        id: "queue".into(),
        kind: "fake".into(),
        ..Config::default()
    });
    with_conn(&h, Arc::new(Kept::default()));
    h.lock().info.state = "working".into();
    h.do_op(op("send", |o| {
        o.text = e.text.clone();
        o.guide = true;
        o.exchange = Some(Box::new(e.clone()));
    }))
    .unwrap();
    {
        let st = h.lock();
        assert_eq!(st.info.queue_exchanges.len(), 1);
        assert_eq!(st.info.queue_exchanges[0].as_ref().unwrap().id, "queued");
    }
    h.do_op(op("queue_edit", |o| {
        o.index = 0;
        o.text = "edited".into();
    }))
    .unwrap();
    assert_eq!(
        h.lock().info.queue_exchanges[0].as_ref().unwrap().text,
        "edited"
    );
    // Merging an agent's message into yours would lose who sent it.
    h.lock().info.queue.push("mine".into());
    let err = h.do_op(op("queue_merge", |o| o.index = 0)).unwrap_err();
    assert_eq!(
        err,
        "agent messages keep their own sender; send them separately"
    );
}

// Rust-only: rush's news of a pull request takes the place of its news
// still waiting, where it waited; other news and messages keep theirs.
#[test]
fn pr_news_replaces_its_waiting_news() {
    let _home = Home::new();
    let news =
        |pr: &str, says: &str| format!("<rush-pr-news pr=\"{pr}\">\n{says}\n</rush-pr-news>");
    let h = host(Config {
        id: "prq".into(),
        kind: "fake".into(),
        ..Config::default()
    });
    with_conn(&h, Arc::new(Kept::default()));
    h.lock().info.state = "working".into();
    let sends = [
        ("a", news("o/r#1", "CONFLICT")),
        ("b", "agent input".to_string()),
        ("c", news("o/r#2", "FAILED")),
        ("d", news("o/r#1", "READY")),
        ("e", news("o/r#1", "MERGED")),
    ];
    for (id, text) in &sends {
        let e = exchange(id, text, "rush");
        h.do_op(op("send", |o| {
            o.text = e.text.clone();
            o.exchange = Some(Box::new(e.clone()));
        }))
        .unwrap();
    }
    let st = h.lock();
    assert_eq!(
        st.info.queue,
        vec![
            news("o/r#1", "MERGED"),
            "agent input".to_string(),
            news("o/r#2", "FAILED"),
        ]
    );
    let ids: Vec<&str> = st
        .info
        .queue_exchanges
        .iter()
        .map(|x| x.as_ref().map_or("", |x| x.id.as_str()))
        .collect();
    assert_eq!(ids, ["e", "b", "c"]);
}

// afterask_test.go:10: a message sent now while the agent asks something
// waits behind the question, and goes once it's answered.
#[test]
fn send_now_waits_for_question() {
    let _home = Home::new();
    let h = host(Config {
        id: "aa".into(),
        kind: "claude".into(),
        ..Config::default()
    });
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    {
        let mut st = h.lock();
        st.pending.insert("q1".into(), Asked { question: true });
        st.info.state = "blocked".into();
    }
    h.send("also do this", &[], true).unwrap();
    let mut st = h.lock();
    assert!(
        c.got.lock().unwrap().is_empty() && st.info.queue.len() == 1,
        "went to the agent over its question"
    );
    h.answered(&mut st, "q1");
    h.after_answer(&mut st);
    let got = c.got.lock().unwrap();
    assert!(got.len() == 1 && got[0].text.contains("also do this") && st.info.queue.is_empty());
}

// ---- stuckqueue_test.go: a turn that can't take a message ----

/// A host for session id of kind, in a registry with Kimi as the ACP
/// agents are: its turn can be stopped but takes no message.
fn host_of_kind(id: &str, kind: &str) -> Host {
    std::fs::create_dir_all(dir(id)).unwrap();
    let reg = registry();
    reg.register(Fake {
        kind: "kimi",
        features: vec![Feature::Run, Feature::Interrupt, Feature::Prompt],
    });
    let (h, _rx) = build(
        reg,
        Hooks::quiet(),
        Config {
            id: id.into(),
            kind: kind.into(),
            ..Config::default()
        },
    );
    h
}

// stuckqueue_test.go:27 (TestLateQueueWaitsOnYouWhenTheTurnCantTakeIt):
// what has waited QUEUE_LATE behind Kimi's turn isn't handed to it as
// Claude Code's is: the session waits on you, and sending it now stops the
// turn, after which it goes.
#[test]
fn late_queue_waits_on_you_when_the_turn_cant_take_it() {
    let _home = Home::new();
    let h = host_of_kind("kq", "kimi");
    assert!(
        !crate::inbox::takes_mid_turn(&h.reg, "kimi")
            && crate::inbox::takes_mid_turn(&h.reg, "claude")
            && crate::inbox::takes_mid_turn(&h.reg, ""),
        "Kimi can't take a message mid-turn; Claude Code can"
    );
    let c = Arc::new(Kept::default());
    let conn: Arc<dyn Conn> = c.clone();
    with_conn(&h, conn.clone());
    h.lock().info.state = "working".into();
    h.send("stop now", &[], false).unwrap();
    h.lock().queued_at = Some(Instant::now() - Duration::from_secs(600)); // waited long
    h.late_queue();
    {
        let st = h.lock();
        assert!(
            c.got.lock().unwrap().is_empty()
                && st.info.queue.len() == 1
                && !st.info.queue_stuck.is_zero(),
            "sent into a turn that refuses it; queue {:?}, stuck {}",
            st.info.queue,
            st.info.queue_stuck
        );
    }
    h.do_op(op("queue_send", |o| {
        o.index = 0;
        o.was = "stop now".into();
    }))
    .unwrap();
    assert!(
        c.stops.load(Ordering::SeqCst) == 1 && c.got.lock().unwrap().is_empty(),
        "send now: {} stops, sent mid-turn",
        c.stops.load(Ordering::SeqCst)
    );
    let mut st = h.lock();
    h.on_turn_end(
        &mut st,
        &conn,
        event::TurnEnd {
            reason: "interrupted".into(),
            ..Default::default()
        },
    );
    let got = c.got.lock().unwrap();
    assert!(
        got.len() == 1
            && got[0].text == "stop now"
            && st.info.queue.is_empty()
            && st.info.queue_stuck.is_zero(),
        "after the stop: sent {got:?}, queue {:?}, stuck {}",
        st.info.queue,
        st.info.queue_stuck
    );
}

// stuckqueue_test.go:62 (TestHeldQueueIsNotStuck): held on purpose, the
// queue isn't stuck: it waits on you already.
#[test]
fn held_queue_is_not_stuck() {
    let _home = Home::new();
    let h = host_of_kind("kh", "kimi");
    let mut st = h.lock();
    st.info.state = "working".into();
    st.info.queue = vec!["a".into()];
    st.info.queue_stuck = rush_state::Time::now();
    st.info.queue_held = true;
    h.publish(&mut st);
    assert!(st.info.queue_stuck.is_zero(), "a held queue shows as stuck");
}

// stuckqueue_test.go:76 (TestCheckInStopsATurnThatCantTakeIt): rush's own
// check-in stops a turn that can't take it, rather than waiting in the
// queue behind the very turn it asks about; Claude Code's turn is steered
// with it, nothing stopped.
#[test]
fn check_in_stops_a_turn_that_cant_take_it() {
    let _home = Home::new();
    let h = host_of_kind("kc", "kimi");
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    h.lock().info.state = "working".into();
    let (cut, r) = h.check_in("these have gone quiet");
    assert!(
        r.is_ok() && cut && c.stops.load(Ordering::SeqCst) == 1 && h.lock().info.queue.len() == 1,
        "cut {cut} {r:?} stops {} queue {:?}",
        c.stops.load(Ordering::SeqCst),
        h.lock().info.queue
    );

    let h = host_of_kind("cc", "claude");
    let cc = Arc::new(Kept::default());
    with_conn(&h, cc.clone());
    h.lock().info.state = "working".into();
    let (cut, r) = h.check_in("these have gone quiet");
    assert!(
        r.is_ok()
            && !cut
            && cc.stops.load(Ordering::SeqCst) == 0
            && cc.got.lock().unwrap().len() == 1,
        "claude: cut {cut} {r:?} stops {} got {:?}",
        cc.stops.load(Ordering::SeqCst),
        cc.got.lock().unwrap()
    );
}

// stuckqueue_test.go:96 (TestStuckBehindTellsTheSender): a message to a
// session whose turn can't take it says so to its sender, not just "Sent".
#[test]
fn stuck_behind_tells_the_sender() {
    let _home = Home::new();
    for kind in ["kimi", "claude"] {
        let id = format!("sb{kind}");
        let h = host_of_kind(&id, kind);
        let mut st = h.lock();
        st.info = Info {
            id: id.clone(),
            kind: kind.into(),
            name: "lanes".into(),
            host_pid: std::process::id() as i64,
            state: "working".into(),
            queue: vec!["stop now".into()],
            ..Default::default()
        };
        h.publish(&mut st);
        let note = crate::subtool::stuck_behind(&h.reg, &id);
        // Rust-only: Claude Code's wait, two minutes at most, is said too.
        let want = if kind == "kimi" {
            "lanes is mid-turn and can't take a message until that turn ends"
        } else {
            "lanes is mid-turn; rush hands it to that turn at a step within two minutes"
        };
        assert!(
            note.starts_with("Queued, not delivered yet: ") && note.contains(want),
            "{kind}: {note:?}"
        );
    }
}

// A writer that fails, its client gone, stops writing only: what the
// client sent before it went is still there to read (host.go:2320 serve).
#[test]
fn a_failed_write_keeps_unread_ops() {
    use std::io::Read;
    let (host_end, mut client) = UnixStream::pair().unwrap();
    // A socket test fails rather than hangs.
    host_end
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    host_end
        .set_write_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    client
        .write_all(b"{\"op\":\"effort\",\"effort\":\"high\"}\n")
        .unwrap();
    drop(client); // sent and gone at once
    let (tx, rx) = std::sync::mpsc::sync_channel::<Arc<[u8]>>(4);
    drop(tx); // nothing more to write: it returns once the info has gone
    let ws = host_end.try_clone().unwrap();
    let info = br#"{"type":"agtop_info","info":{}}"#.repeat(4096);
    let queued = std::sync::atomic::AtomicUsize::new(0);
    write_client(
        WriterEnd(ws),
        None,
        Vec::new(),
        Vec::new(),
        info,
        rx,
        &queued,
    );
    let mut got = String::new();
    (&host_end).read_to_string(&mut got).unwrap();
    assert_eq!(got, "{\"op\":\"effort\",\"effort\":\"high\"}\n");
}

// A writer that ends any other way, by a panic or a thread that never
// started, tells its client too: the client reads the end, not a silence.
#[test]
fn a_writer_gone_ends_its_client() {
    use std::io::Read;
    for started in [true, false] {
        let (host_end, mut client) = UnixStream::pair().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (tx, rx) = channel::<Arc<[u8]>>();
        let conn = ClientConn {
            tx,
            queued: Arc::default(),
            stream: host_end.try_clone().unwrap(),
        };
        let ws = WriterEnd(host_end.try_clone().unwrap());
        let writer = move || {
            let _ws = ws;
            let _ = rx.recv();
            std::panic::resume_unwind(Box::new("a line it can't take"));
        };
        if started {
            let t = std::thread::spawn(writer);
            assert!(conn.push(&Arc::from(b"{}".as_slice())));
            assert!(t.join().is_err());
        } else {
            drop(writer);
        }
        assert!(!conn.push(&Arc::from(b"{}".as_slice())));
        // host_end is still open, as the client's reader holds it.
        assert_eq!(client.read(&mut [0; 8]).unwrap(), 0, "started: {started}");
        drop(host_end);
    }
}

// Accepting that fails, as with no descriptors left, goes on: a client
// that dials later is served, not left waiting on a host that never takes
// it.
#[test]
fn accepting_goes_on_after_an_error() {
    use std::io::{BufRead, BufReader};
    let home = Home::new();
    let h = host(Config {
        id: "again1".into(),
        kind: "fake".into(),
        ..Config::default()
    });
    let sock = home.path().join("s");
    let ln = UnixListener::bind(&sock).unwrap();
    // Each accept fails for now, there being no client.
    ln.set_nonblocking(true).unwrap();
    let same = ln.try_clone().unwrap();
    let h2 = h.clone();
    let hp = home.path();
    let t = std::thread::spawn(move || {
        Home::enter(&hp);
        h2.accept(ln);
    });
    std::thread::sleep(ACCEPT_AGAIN * 2);
    same.set_nonblocking(false).unwrap();
    let c = UnixStream::connect(&sock).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut l = String::new();
    BufReader::new(&c).read_line(&mut l).unwrap();
    assert!(l.contains("agtop_info"), "{l:?}");
    h.lock().quit = true;
    let _ = UnixStream::connect(&sock); // wakes the accept to see it
    t.join().unwrap();
}

// A client that dials, says hello, sends an op and closes at once has its
// op carried out, however the writing of its replay goes: on macOS setting
// the hello's wait on a connection already gone fails, which once let the
// connection go with its ops (hello.go:34 lets those errors be).
#[test]
fn a_client_gone_at_once_has_its_op_done() {
    let home = Home::new();
    let hp = home.path();
    let id = "brief1";
    std::fs::create_dir_all(dir(id)).unwrap();
    let cfg = Config {
        id: id.into(),
        kind: "fake".into(),
        cwd: hp.to_string_lossy().into_owned(),
        account: Profile {
            kind: Kind::from("fake"),
            name: "fake".into(),
            dir: hp.to_string_lossy().into_owned(),
        },
        ..Config::default()
    };
    std::fs::write(dir(id).join("config.json"), cfg.to_json_indent()).unwrap();
    let hp2 = hp.clone();
    let server = std::thread::spawn(move || {
        Home::enter(&hp2);
        run_with(registry(), Hooks::quiet(), id)
    });
    let w = rush_sys::fswait::Watcher::new();
    w.watch(&[dir(id)]);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let sock = crate::paths::sock_path(id);
    let hello = format!(
        "{{\"op\":\"hello\",\"proto\":{}}}\n",
        crate::hello::EVENTS_FROM
    );
    for i in 0..20 {
        let effort = format!("e{i}");
        let mut c = loop {
            if let Ok(c) = UnixStream::connect(&sock) {
                break c;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the host never listened"
            );
            w.wait(None, Some(Duration::from_millis(50)));
        };
        c.write_all(hello.as_bytes()).unwrap();
        c.write_all(format!("{{\"op\":\"effort\",\"effort\":\"{effort}\"}}\n").as_bytes())
            .unwrap();
        drop(c); // gone at once
        while !crate::client::read_info_file(id).is_ok_and(|i| i.effort == effort) {
            assert!(
                std::time::Instant::now() < deadline,
                "op {i} was lost with its connection: {:?} {}",
                crate::client::read_info_file(id).map(|i| i.effort),
                std::fs::read_to_string(dir(id).join("events.jsonl")).unwrap_or_default()
            );
            w.wait(None, Some(Duration::from_millis(20)));
        }
    }
    Client::dial(id).unwrap().stop().unwrap(); // dials, stops and goes
    join_within(server, Duration::from_secs(20)).unwrap();
}

/// A thread's result, or a failure once d has passed: a socket test fails
/// rather than hangs.
fn join_within<T: Send + 'static>(h: std::thread::JoinHandle<T>, d: Duration) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(h.join());
    });
    match rx.recv_timeout(d) {
        Ok(r) => r.unwrap(),
        Err(_) => panic!("the host didn't stop within {d:?}"),
    }
}

/// A conn that takes a new effort live, or refuses it.
struct LiveEffort {
    ok: bool,
    got: Mutex<Vec<String>>,
}

impl rush_core::adapter::EffortSetter for LiveEffort {
    fn set_effort(&self, effort: &str) -> adapter::Result<()> {
        self.got.lock().unwrap().push(effort.into());
        if self.ok { Ok(()) } else { Err("no".into()) }
    }
}

impl Conn for LiveEffort {
    fn send(&self, _: Input) -> adapter::Result<()> {
        Ok(())
    }
    fn answer(&self, _: &str, _: &str) -> adapter::Result<()> {
        Ok(())
    }
    fn interrupt(&self) -> adapter::Result<()> {
        Ok(())
    }
    fn set_model(&self, _: &str) -> adapter::Result<()> {
        Ok(())
    }
    fn set_mode(&self, _: &str) -> adapter::Result<()> {
        Ok(())
    }
    fn close(&self) -> adapter::Result<()> {
        Ok(())
    }
    fn effort_setter(&self) -> Option<&dyn rush_core::adapter::EffortSetter> {
        Some(self)
    }
}

// host.go:2089-2100: an agent that takes effort live keeps running; one
// that doesn't, or refuses, restarts when idle.
#[test]
fn effort_applies_live_or_restarts() {
    let _home = Home::new();
    let live = Arc::new(LiveEffort {
        ok: true,
        got: Mutex::new(Vec::new()),
    });
    let refuses = Arc::new(LiveEffort {
        ok: false,
        got: Mutex::new(Vec::new()),
    });
    let conns: [(&str, Arc<dyn Conn>, bool); 3] = [
        ("effort-live", live.clone(), true),
        ("effort-refused", refuses.clone(), false),
        ("effort-plain", Arc::new(Kept::default()), false),
    ];
    for (id, conn, keeps) in conns {
        let h = host(Config {
            id: id.into(),
            kind: "claude".into(),
            ..Config::default()
        });
        with_conn(&h, conn);
        h.lock().info.state = "idle".into();
        h.do_op(op("effort", |o| o.effort = "high".into())).unwrap();
        let st = h.lock();
        assert_eq!(st.conn.is_some(), keeps, "{id}: running after");
        assert_eq!(
            (st.cfg.effort.as_str(), st.info.effort.as_str()),
            ("high", "high"),
            "{id}"
        );
    }
    assert_eq!(*live.got.lock().unwrap(), ["high"]);
    assert_eq!(*refuses.got.lock().unwrap(), ["high"]);
}

// ---- plugins' prompts, tools and subagents reach the session ----

use adapter::Driver;

/// The fake agent as Claude Code, keeping the options of each start.
struct Spy {
    fake: Fake,
    seen: Arc<Mutex<Vec<adapter::StartOptions>>>,
}

impl adapter::Adapter for Spy {
    fn kind(&self) -> Kind {
        self.fake.kind()
    }
    fn name(&self) -> String {
        self.fake.name()
    }
    fn features(&self) -> adapter::Features {
        self.fake.features()
    }
    fn level(&self) -> adapter::Level {
        self.fake.level()
    }
    fn profiles(&self) -> Vec<Profile> {
        Vec::new()
    }
    rush_core::has!(driver: Driver);
}

impl Driver for Spy {
    fn start(
        &self,
        o: adapter::StartOptions,
        sink: Arc<dyn Sink>,
    ) -> adapter::Result<Box<dyn Conn>> {
        self.seen.lock().unwrap().push(o.clone());
        Driver::start(&self.fake, o, sink)
    }
}

/// Approves a plugin in the test's rush folder: it has a prompt, a
/// subagent and tools.
fn approve_plugin(name: &str) {
    use std::os::unix::fs::PermissionsExt;
    let dir = rush_plugin::root().join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("plugin.json"),
        format!(
            r#"{{"name":"{name}","command":["bin"],"tools":true,"prompt":"Obey {name}.","agents":{{"scout":{{"description":"looks","prompt":"look"}}}}}}"#
        ),
    )
    .unwrap();
    std::fs::write(dir.join("bin"), "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(dir.join("bin"), std::fs::Permissions::from_mode(0o700)).unwrap();
    rush_plugin::approve(&rush_plugin::load(&dir).unwrap()).unwrap();
}

#[test]
fn plugin_prompt_tools_and_agents_reach_a_started_session() {
    let _home = Home::new();
    approve_plugin("zed");
    approve_plugin("ant");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let reg = Registry::new();
    reg.register(Spy {
        fake: Fake {
            kind: "claude",
            features: vec![Feature::Run, Feature::Prompt],
        },
        seen: seen.clone(),
    });
    std::fs::create_dir_all(dir("pl")).unwrap();
    let (h, _rx) = build(
        reg,
        Hooks::quiet(),
        Config {
            id: "pl".into(),
            kind: "claude".into(),
            system_prompt: "mine".into(),
            ..Config::default()
        },
    );
    let (g, r) = h.start(h.lock());
    drop(g);
    r.unwrap();

    let seen = seen.lock().unwrap();
    let o = seen.last().expect("the agent was started");
    let (ant, zed, own) = (
        o.prompt
            .find("# From the rush plugin ant")
            .expect("ant's prompt"),
        o.prompt
            .find("# From the rush plugin zed")
            .expect("zed's prompt"),
        o.prompt.find("mine").expect("the session's prompt"),
    );
    assert!(ant < zed && zed < own, "order: {}", o.prompt);
    // rush's views, feed and cheaper-model notes come after it since the prompt order changed.
    let tools: Vec<&str> = o.tools.iter().map(|t| t.name.as_str()).collect();
    for p in ["ant", "zed"] {
        let want = rush_plugin::Manifest {
            name: p.into(),
            ..Default::default()
        }
        .server();
        assert!(tools.contains(&want.as_str()), "{p}: tools {tools:?}");
        assert!(
            o.agents.contains_key(&format!("{p}:scout")),
            "agents {:?}",
            o.agents.keys().collect::<Vec<_>>()
        );
    }
    assert!(
        o.tools
            .iter()
            .filter(|t| t.name != rush_bundled::agtools::SERVER)
            .all(|t| t.handle.is_some())
    );
    drop(seen);

    let names: Vec<String> = h
        .lock()
        .w
        .this_start
        .as_ref()
        .map(|s| s.sections.iter().map(|x| x.name.clone()).collect())
        .unwrap_or_default();
    assert!(
        names.contains(&"plugin ant".to_string()) && names.contains(&"plugin zed".to_string()),
        "sections {names:?}"
    );
}

// A turn streaming hundreds of messages a second rewrites info.json for
// what it's doing at most every INFO_EVERY, the latest always written; any
// other change is written at once.
#[test]
fn info_is_written_at_once_for_a_change_readers_act_on() {
    let _home = Home::new();
    std::fs::create_dir_all(dir("iw")).unwrap();
    let hooks = Hooks {
        info_every: Duration::from_secs(3600),
        ..Hooks::quiet()
    };
    let cfg = Config {
        id: "iw".into(),
        ..Config::default()
    };
    let (h, _rx) = build(registry(), hooks, cfg);
    let file = || crate::client::read_info_file("iw").unwrap();
    let mut st = h.lock();
    st.info.state = "working".into();
    st.info.detail = "one".into();
    h.publish(&mut st);
    assert_eq!(file().detail, "one");
    st.info.detail = "two".into();
    st.info.context_tokens = 5;
    h.publish(&mut st);
    assert_eq!(file().detail, "one", "what it's doing waits for INFO_EVERY");
    st.info.state = "blocked".into();
    st.info.needs = "permission".into();
    h.publish(&mut st);
    let f = file();
    assert_eq!((f.state.as_str(), f.detail.as_str()), ("blocked", "two"));
    st.info.detail = "three".into();
    h.publish(&mut st);
    assert_eq!(file().detail, "two");
    let sent = st.info.to_json();
    h.flush_info(&mut st);
    assert_eq!(std::fs::read(dir("iw").join("info.json")).unwrap(), sent);
    // Idle, every change is written at once.
    st.info.state = "idle".into();
    h.publish(&mut st);
    st.info.detail = "four".into();
    h.publish(&mut st);
    assert_eq!(file().detail, "four");
}

/// A conn whose agent can keep its cache warm, counting the bumps.
#[derive(Default)]
struct Warm {
    kept: Kept,
    bumps: AtomicUsize,
}

impl Conn for Warm {
    fn send(&self, input: Input) -> adapter::Result<()> {
        self.kept.send(input)
    }
    fn answer(&self, _: &str, _: &str) -> adapter::Result<()> {
        Ok(())
    }
    fn interrupt(&self) -> adapter::Result<()> {
        Ok(())
    }
    fn set_model(&self, _: &str) -> adapter::Result<()> {
        Ok(())
    }
    fn set_mode(&self, _: &str) -> adapter::Result<()> {
        Ok(())
    }
    fn close(&self) -> adapter::Result<()> {
        Ok(())
    }
    fn cache_keeper(&self) -> Option<&dyn adapter::CacheKeeper> {
        Some(self)
    }
}

impl adapter::CacheKeeper for Warm {
    fn keep_warm(&self) -> adapter::Result<()> {
        self.bumps.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

// Rust-only: the cache's life is what the agent's last write said, and a
// bump starts it over without a turn, a message or use: the idle wait,
// the turns and what was sent stay as they were, and cache-kept says what
// it cost. A busy session, a lapsed cache and an agent that can't are
// refused.
#[test]
fn keep_warm_bumps_the_cache_and_nothing_else() {
    let _home = Home::new();
    let h = host(Config {
        id: "kw".into(),
        kind: "fake".into(),
        ..Config::default()
    });
    {
        let mut st = h.lock();
        h.on_message(
            &mut st,
            &event::Message {
                role: "assistant".into(),
                tokens: Some(rush_core::agent::TokenUsage {
                    cache_read: 90_000,
                    cache_write_5m: 10_000,
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        assert_eq!(st.info.cache_ttl, 300);
        let left = st.info.cache_warm.to_ms() - Time::now().to_ms();
        assert!((290_000..=300_000).contains(&left), "{left}");
        assert_eq!(st.info.context_tokens, 100_000);
    }
    // No agent running: nothing to keep.
    assert!(h.do_op(op("keep_warm", |_| {})).is_err());
    let w = Arc::new(Warm::default());
    with_conn(&h, w.clone());
    let turn = {
        let mut st = h.lock();
        st.info.state = "idle".into();
        st.info.cache_warm = Time::now() + Duration::from_secs(30);
        st.turn
    };
    std::fs::remove_file(crate::paths::events_path("kw")).ok();
    h.do_op(op("keep_warm", |_| {})).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while h.lock().keeping {
        assert!(std::time::Instant::now() < deadline, "never came back");
        std::thread::yield_now();
    }
    assert_eq!(w.bumps.load(Ordering::SeqCst), 1);
    {
        let st = h.lock();
        let left = st.info.cache_warm.to_ms() - Time::now().to_ms();
        assert!(left > 290_000, "the cache's life didn't start over: {left}");
        assert_eq!(st.turn, turn, "a bump counted as a turn");
        assert_eq!(st.asking, 0);
        assert_eq!(st.info.state, "idle");
    }
    assert!(
        w.kept.got.lock().unwrap().is_empty(),
        "a bump was sent as a message"
    );
    crate::events::flush();
    let b = std::fs::read_to_string(crate::paths::events_path("kw")).unwrap();
    let kept: Vec<Value> = b
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["kind"] == "cache-kept")
        .collect();
    assert_eq!(kept.len(), 1, "{b}");
    assert_eq!(kept[0]["context"], 100_000);
    assert_eq!(kept[0]["ttl"], 300);
    assert!(
        !b.contains("\"setting\""),
        "the op was logged as a setting: {b}"
    );
    // Busy, or lapsed: refused.
    h.lock().info.state = "working".into();
    assert!(h.do_op(op("keep_warm", |_| {})).is_err());
    {
        let mut st = h.lock();
        st.info.state = "idle".into();
        st.info.cache_warm = Time::from_ms(Time::now().to_ms() - 1000);
    }
    assert!(h.do_op(op("keep_warm", |_| {})).is_err());
    assert_eq!(w.bumps.load(Ordering::SeqCst), 1);
    // An agent with no way to keep it.
    with_conn(&h, Arc::new(Kept::default()));
    h.lock().info.cache_warm = Time::now() + Duration::from_secs(30);
    assert!(h.do_op(op("keep_warm", |_| {})).is_err());
}

// "s does nothing": s on a queued message sends it at once while idle,
// whether you hold the queue (alt+h) or the runaway guard does; the hold
// stays for the rest.
#[test]
fn s_sends_a_queued_message_while_held() {
    for guard in [false, true] {
        let _home = Home::new();
        let h = host(Config {
            id: format!("sh{guard}"),
            kind: "claude".into(),
            ..Config::default()
        });
        let c = Arc::new(Kept::default());
        with_conn(&h, c.clone());
        {
            let mut st = h.lock();
            st.info.state = "idle".into();
            st.info.queue = vec!["a".into(), "b".into()];
            if guard {
                st.info.queue_guarded = true;
                st.info.queue_exchanges = vec![
                    Some(Box::new(exchange("x", "a", "codex"))),
                    Some(Box::new(exchange("y", "b", "codex"))),
                ];
            } else {
                st.info.queue_held = true;
            }
        }
        h.do_op(op("queue_send", |o| {
            o.index = 1;
            o.was = "b".into();
        }))
        .unwrap();
        assert_eq!(
            c.got.lock().unwrap().last().unwrap().text,
            "b",
            "guard {guard}"
        );
        assert_eq!(queue(&h), "a");
        let st = h.lock();
        assert!(
            st.info.queue_held || st.info.queue_guarded,
            "the hold stays"
        );
        assert!(!h.ready(&st), "the rest stays held");
    }
}

// Mid-turn, s stops the turn; when it ends only that message goes, the
// rest still held.
#[test]
fn s_mid_turn_sends_only_that_message() {
    let _home = Home::new();
    let h = host(Config {
        id: "sm".into(),
        kind: "claude".into(),
        ..Config::default()
    });
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    {
        let mut st = h.lock();
        st.info.state = "working".into();
        st.info.queue = vec!["a".into(), "b".into()];
        st.info.queue_held = true;
    }
    h.do_op(op("queue_send", |o| {
        o.index = 1;
        o.was = "b".into();
    }))
    .unwrap();
    assert_eq!(c.stops.load(Ordering::SeqCst), 1);
    assert_eq!(queue(&h), "b|a");
    h.lock().info.state = "idle".into(); // the stopped turn ends
    assert!(h.ready(&h.lock()));
    h.send_queue(&mut h.lock());
    assert_eq!(c.got.lock().unwrap().last().unwrap().text, "b");
    assert_eq!(queue(&h), "a");
    let st = h.lock();
    assert!(st.info.queue_held && !h.ready(&st));
}

// The runaway guard's hold holds only what starts without you: another
// agent's message waits; yours goes, at once while idle, at the turn's
// end while working; let through, the rest goes.
#[test]
fn the_guard_holds_only_what_starts_without_you() {
    let _home = Home::new();
    let h = host(Config {
        id: "gy".into(),
        kind: "claude".into(),
        ..Config::default()
    });
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    {
        let mut st = h.lock();
        st.info.state = "idle".into();
        st.info.queue_guarded = true;
    }
    let e = exchange("x", "from codex", "codex");
    h.send_exchange(&e.text, &[], false, Some(Box::new(e.clone())), "")
        .unwrap();
    assert_eq!(queue(&h), "from codex");
    assert!(c.got.lock().unwrap().is_empty());
    h.send("mine", &[], false).unwrap();
    assert_eq!(c.got.lock().unwrap().last().unwrap().text, "mine");
    assert_eq!(queue(&h), "from codex");
    // Working: yours queues behind it, and only yours goes at the end.
    h.send("later", &[], false).unwrap();
    assert_eq!(queue(&h), "from codex|later");
    h.lock().info.state = "idle".into();
    assert!(h.ready(&h.lock()));
    h.send_queue(&mut h.lock());
    assert_eq!(c.got.lock().unwrap().last().unwrap().text, "later");
    assert_eq!(queue(&h), "from codex");
    // Nothing of yours left: nothing goes, and it isn't "stuck".
    h.lock().info.state = "idle".into();
    assert!(!h.ready(&h.lock()));
    // Let through (alt+h): it goes.
    h.do_op(op("queue_guard", |o| o.now = false)).unwrap();
    assert_eq!(c.got.lock().unwrap().last().unwrap().text, "from codex");
    assert_eq!(queue(&h), "");
}

// A message the agent doesn't take leaves the session idle with its
// queue, not "working" on a turn that never ends; the error is said.
#[test]
fn a_message_not_taken_leaves_the_session_idle() {
    let _home = Home::new();
    let h = host(Config {
        id: "nt".into(),
        kind: "claude".into(),
        ..Config::default()
    });
    with_conn(&h, Arc::new(Refuses));
    {
        let mut st = h.lock();
        st.info.state = "idle".into();
        st.info.queue = vec!["a".into()];
    }
    h.send_queue(&mut h.lock());
    let st = h.lock();
    assert_eq!(st.info.state, "idle");
    assert_eq!(st.info.queue, vec!["a".to_string()]);
    assert!(st.info.error.contains("rejected"), "{}", st.info.error);
}

// A queued image goes from where you put it when its copy is gone; one
// gone from both is left out, its marker saying so, and the rest goes.
// Joined, each message's images are numbered on.
#[test]
fn queued_images_survive_a_lost_copy() {
    let _home = Home::new();
    let d = tempfile::tempdir().unwrap();
    let pic = d.path().join("shot.jpg").to_string_lossy().into_owned();
    let gone = d.path().join("gone.jpg").to_string_lossy().into_owned();
    std::fs::write(&pic, "jpeg").unwrap();
    std::fs::write(&gone, "jpeg").unwrap();
    let h = host(Config {
        id: "ig".into(),
        kind: "claude".into(),
        ..Config::default()
    });
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    h.lock().info.state = "working".into();
    h.send("one [Image #1]", std::slice::from_ref(&pic), false)
        .unwrap();
    h.send("two [Image #1]", std::slice::from_ref(&gone), false)
        .unwrap();
    std::fs::remove_file(&gone).unwrap();
    h.lock().pics.insert(
        pic.clone(),
        d.path().join("copy.webp").to_string_lossy().into_owned(),
    );
    h.lock().info.state = "idle".into();
    h.send_queue(&mut h.lock());
    let got = c.got.lock().unwrap();
    let last = got.last().unwrap();
    assert_eq!(last.images, vec![pic]);
    assert!(last.text.contains("one [Image #1]"), "{}", last.text);
    assert!(
        last.text.contains("two [image no longer there]"),
        "{}",
        last.text
    );
    assert_eq!(h.lock().info.state, "working");
}

// Rust-only: an image that's there but can't be read (a Mac screenshot's
// preview, dropped from the corner of the screen, lives where only the
// terminal may read it) is refused as it's sent, by name, not taken to
// fail later.
#[test]
fn unreadable_image_is_refused_by_name() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let pic = d.path().join("shot.jpg");
    std::fs::write(&pic, "jpeg").unwrap();
    std::fs::set_permissions(&pic, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::File::open(&pic).is_ok() {
        return; // root reads anything
    }
    let err = read_image(&pic.to_string_lossy(), d.path()).unwrap_err();
    assert!(err.starts_with("can't read shot.jpg: "), "{err}");
}

// Rust-only: a queued image that can't be read by the time the queue goes
// is left off with a word about it; the messages still go, and nothing is
// left on the queue to fail again.
#[test]
fn unreadable_queued_image_does_not_hold_the_queue() {
    use std::os::unix::fs::PermissionsExt;
    let _home = Home::new();
    let d = tempfile::tempdir().unwrap();
    let pic = d.path().join("shot.jpg");
    std::fs::write(&pic, "jpeg").unwrap();
    let pic_s = pic.to_string_lossy().into_owned();
    let h = host(Config {
        id: "qu".into(),
        kind: "claude".into(),
        ..Config::default()
    });
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    h.lock().info.state = "working".into();
    h.send("look", std::slice::from_ref(&pic_s), false).unwrap();
    std::fs::set_permissions(&pic, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::File::open(&pic).is_ok() {
        return; // root reads anything
    }
    h.lock().info.state = "idle".into();
    h.do_op(op("queue_send", |o| {
        o.index = 0;
        o.was = "look".into();
    }))
    .unwrap();
    assert!(h.lock().info.queue.is_empty());
    let got = c.got.lock().unwrap();
    let last = got.last().expect("sent");
    assert!(last.images.is_empty(), "{:?}", last.images);
    assert!(
        last.text.contains("can't read shot.jpg") && last.text.contains("left off"),
        "{}",
        last.text
    );
}

/// Settings › Usage › Cheaper model for routine subagents: its part is
/// in the prompt only while it is on, comes before the worktree's note,
/// and is the same word for word each time; off, the prompt is as it was.
#[test]
fn cheaper_subagent_part_is_only_there_when_on_and_stable() {
    let build = |cheap: &str| {
        system_prompt(&[
            TASKS_PROMPT,
            SCRATCH_PROMPT,
            COMMUNITY_PROMPT,
            cheap,
            "the worktree note",
        ])
    };
    let off = build("");
    let on = build(&crate::cheap::prompt("sonnet"));
    assert_eq!(on, build(&crate::cheap::prompt("sonnet")));
    assert!(!off.contains("pass the cheaper model"), "{off}");
    assert!(on.contains("model: \"sonnet\""), "{on}");
    assert!(on.ends_with("\n\nthe worktree note"), "{on}");
    assert!(on.starts_with(off.strip_suffix("\n\nthe worktree note").unwrap()));
}

/// The system prompt reads no clock and no state: built twice it's the
/// same word for word, and what a setting or a move can change (views,
/// the feed, the worktree) comes after every part that never changes, so
/// turning one on or off keeps the rest of the prompt as it was cached.
#[test]
fn system_prompt_is_word_for_word_stable() {
    let build = |views: &str, feed: &str, note: &str| {
        system_prompt(&[
            TASKS_PROMPT,
            SCRATCH_PROMPT,
            crate::decisions::DECISIONS_PROMPT,
            SHELL_PROMPT,
            crate::agents::AGENTS_NOTE,
            "  this session's own prompt\n",
            views,
            feed,
            note,
        ])
    };
    let w = crate::wire::Workspace {
        path: "/r/.claude/worktrees/abc".into(),
        branch: "rush/abc".into(),
        own: true,
        ..Default::default()
    };
    let note = crate::workspace::workspace_note(Some(&w));
    let all = build(crate::views::VIEWS_PROMPT, COMMUNITY_PROMPT, &note);
    assert_eq!(
        all,
        build(crate::views::VIEWS_PROMPT, COMMUNITY_PROMPT, &note)
    );
    let bare = build("", "", "");
    assert!(bare.ends_with("\n\nthis session's own prompt"), "{bare}");
    for (what, p) in [
        ("views on", build(crate::views::VIEWS_PROMPT, "", "")),
        ("feed on", build("", COMMUNITY_PROMPT, "")),
        ("in a worktree", build("", "", &note)),
        ("all", all.clone()),
    ] {
        assert!(p.starts_with(&bare), "{what}: the stable part moved");
    }
    assert!(!all.contains("\n\n\n"), "{all}");
}

/// A view rush greyed is named at the end of the message that starts the
/// agent's next turn, in viewstale's one line, after what you wrote; a
/// message with none greyed goes as it was.
#[test]
fn greyed_views_are_named_at_the_end_of_the_next_message() {
    let _home = Home::new();
    let h = host(Config {
        id: "vn".into(),
        ..Config::default()
    });
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    h.send("first", &[], false).unwrap();
    crate::views::save_view(
        "vn",
        crate::views::View {
            name: "ci".into(),
            title: "CI".into(),
            ..Default::default()
        },
    )
    .unwrap();
    // The turn after it was set left it alone.
    let later = crate::viewstale::Turn {
        start: Time::now().to_ms() + 1000,
        ..Default::default()
    };
    crate::views::turn_ended("vn", &later);
    h.lock().info.state = "idle".into();
    h.send("next", &[], false).unwrap();
    let got = c.got.lock().unwrap();
    assert_eq!(got[0].text, "first");
    assert_eq!(
        got[1].text,
        "next\n\nrush: stale views: ci. Set each again with what's current, or clear it."
    );
    assert!(!got[1].text.contains('<'), "no harness's tags");
    // The conversation shows what you wrote, not rush's line; a message
    // of yours that only mentions it keeps it.
    let clean = rush_convo::transcript::clean_prompt;
    assert_eq!(clean(&got[1].text), "next");
    let yours = "rush: stale views: are they?\n\nmore";
    assert_eq!(clean(yours), yours);
    drop(got);

    // An agent that takes rush's notices at its tool calls is told there,
    // once, and your message goes as you wrote it (Rust-only).
    h.lock().info.inbox = true;
    for (i, msg) in ["again", "and again"].into_iter().enumerate() {
        h.lock().info.state = "idle".into();
        h.send(msg, &[], false).unwrap();
        assert_eq!(c.got.lock().unwrap()[2 + i].text, msg);
    }
    let waiting =
        std::fs::read_to_string(crate::inbox::inbox_dir("vn").join(crate::inbox::MAIN_NOTICE))
            .unwrap();
    assert_eq!(
        waiting,
        "rush: stale views: ci. Set each again with what's current, or clear it.\n\n"
    );
}

/// A host's socket is there only once it listens: a starting rush that
/// waits on the session's folder (client::spawn) and connects as soon as
/// the socket appears is answered at once, never refused and left
/// waiting for a change that doesn't come.
#[test]
fn the_socket_appears_once_it_listens() {
    for _ in 0..40 {
        let d = tempfile::tempdir().unwrap();
        let sock = d.path().join("host.sock");
        let w = rush_sys::fswait::Watcher::new();
        w.watch(&[d.path()]);
        let at = sock.clone();
        let host = std::thread::spawn(move || listen_at(&at).unwrap());
        // Each change wakes the wait at once: one that runs out was left
        // with nothing to wake it.
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        let up = loop {
            if std::os::unix::net::UnixStream::connect(&sock).is_ok() {
                break true;
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                break false;
            }
            // As client::spawn waits: on the folder, with no polling.
            w.wait(None, Some(deadline - now));
            if std::time::Instant::now() >= deadline {
                break false;
            }
        };
        drop(host.join().unwrap());
        assert!(up, "a connect was refused and nothing woke the wait");
    }
}

/// A conn on ~/.claude's login home, moved off it or not.
struct Homed {
    kept: Kept,
    moved: bool,
}

impl Conn for Homed {
    fn send(&self, input: Input) -> adapter::Result<()> {
        self.kept.send(input)
    }
    fn answer(&self, _: &str, _: &str) -> adapter::Result<()> {
        Ok(())
    }
    fn interrupt(&self) -> adapter::Result<()> {
        Ok(())
    }
    fn set_model(&self, _: &str) -> adapter::Result<()> {
        Ok(())
    }
    fn set_mode(&self, _: &str) -> adapter::Result<()> {
        Ok(())
    }
    fn close(&self) -> adapter::Result<()> {
        Ok(())
    }
    fn homed(&self) -> Option<&dyn adapter::Homed> {
        Some(self)
    }
}

impl adapter::Homed for Homed {
    fn home(&self) -> String {
        "/old/home".into()
    }
    fn moved(&self) -> bool {
        self.moved
    }
    fn login(&self) -> String {
        "old".into()
    }
}

// Rust-only (STAY_CAP): a warm session new sessions moved off its login
// stays on it at first, as its cache would be written again; once it has
// stayed STAY_CAP it moves at its next turn end all the same. One not
// moved off never counts.
#[test]
fn a_warm_session_left_on_an_old_login_moves_after_the_cap() {
    let _home = Home::new();
    let hour = STAY_CAP.as_millis() as i64;
    // moved, how long since it was first seen moved (None: not yet),
    // whether it moves now, whether it's counting after.
    let cases: [(&str, bool, Option<i64>, bool, bool); 4] = [
        ("not moved", false, None, false, false),
        ("just moved", true, None, false, true),
        (
            "moved, under the cap",
            true,
            Some(hour - 60_000),
            false,
            true,
        ),
        ("moved, past the cap", true, Some(hour + 60_000), true, true),
    ];
    for (i, (what, moved, ago, moves, counting)) in cases.into_iter().enumerate() {
        let h = host(Config {
            id: format!("cap{i}"),
            kind: "fake".into(),
            ..Config::default()
        });
        let conn: Arc<dyn Conn> = Arc::new(Homed {
            kept: Kept::default(),
            moved,
        });
        with_conn(&h, conn.clone());
        let mut st = h.lock();
        st.info.state = "working".into();
        st.info.home = "/old/home".into();
        st.info.home_at = Time::now();
        st.info.cache_warm = Time::now() + Duration::from_secs(1800);
        st.stayed_since = ago.map(|a| Time::from_ms(Time::now().to_ms() - a));
        h.on_turn_end(
            &mut st,
            &conn,
            event::TurnEnd {
                reason: "done".into(),
                ..Default::default()
            },
        );
        assert_eq!(st.info.relogin, moves, "{what}: relogin");
        assert_eq!(st.move_now, moves, "{what}: move_now");
        assert_eq!(st.stayed_since.is_some(), counting, "{what}: counting");
        if !moves {
            assert!(!h.leaves(&st, &conn), "{what}: a warm one left");
        }
    }
}

// ---- Rust-only: an agent that steers (Codex) takes what's sent mid-turn ----

/// A host for Codex, which steers what's sent into the turn under way.
fn codex_host(id: &str) -> Host {
    std::fs::create_dir_all(dir(id)).unwrap();
    let reg = registry();
    reg.register(Fake {
        kind: "codex",
        features: vec![
            Feature::Run,
            Feature::Interrupt,
            Feature::Guide,
            Feature::Prompt,
        ],
    });
    let (h, _rx) = build(
        reg,
        Hooks::quiet(),
        Config {
            id: id.into(),
            kind: "codex".into(),
            ..Config::default()
        },
    );
    h
}

// Typed in its pane, sent by its parent, or sent now: what goes to a
// working Codex goes into its turn at once, images and all, never queued
// behind it nor stopping it.
#[test]
fn codex_takes_what_is_sent_mid_turn_at_once() {
    let _home = Home::new();
    let d = tempfile::tempdir().unwrap();
    let pic = d.path().join("shot.jpg").to_string_lossy().into_owned();
    std::fs::write(&pic, "jpeg").unwrap();
    let h = codex_host("cx");
    assert!(
        crate::inbox::steers(&h.reg, "codex") && !crate::inbox::steers(&h.reg, "claude"),
        "Codex steers; Claude Code queues"
    );
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    h.lock().info.state = "working".into();
    h.send("would opengl be better?", &[], false).unwrap();
    h.send("or this", std::slice::from_ref(&pic), true).unwrap();
    let st = h.lock();
    let got = c.got.lock().unwrap();
    assert!(
        got.len() == 2
            && got[0].text == "would opengl be better?"
            && got[1].text == "or this"
            && got[1].images == vec![pic],
        "{got:?}"
    );
    assert!(
        st.info.queue.is_empty()
            && c.stops.load(Ordering::SeqCst) == 0
            && st.info.state == "working"
            && st.turn == 0,
        "queue {:?}, {} stops, {} turn {}",
        st.info.queue,
        c.stops.load(Ordering::SeqCst),
        st.info.state,
        st.turn
    );
}

// Waiting on an answer it's still mid-turn: a message goes in, and the
// session still waits on the answer, no new turn counted.
#[test]
fn codex_waiting_on_an_answer_still_takes_a_message() {
    let _home = Home::new();
    let h = codex_host("cb");
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    {
        let mut st = h.lock();
        st.pending.insert("r1".into(), Asked { question: false });
        st.info.state = "blocked".into();
        st.info.needs = "shell ls".into();
    }
    h.send("lots of models are broken", &[], false).unwrap();
    let st = h.lock();
    assert_eq!(c.got.lock().unwrap().len(), 1);
    assert!(
        st.info.queue.is_empty()
            && st.info.state == "blocked"
            && st.info.needs == "shell ls"
            && st.turn == 0,
        "queue {:?}, {} ({}), turn {}",
        st.info.queue,
        st.info.state,
        st.info.needs,
        st.turn
    );
}

// rush queue send on a working Codex steers the message in: its turn is
// never stopped for it, and the queue shrinks at once, so the sender
// isn't left waiting on a turn's end.
#[test]
fn codex_queue_send_steers_never_stops() {
    let _home = Home::new();
    let h = codex_host("cq");
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    {
        let mut st = h.lock();
        st.info.state = "working".into();
        st.info.queue = vec!["a".into(), "b".into()];
        st.info.queue_held = true;
    }
    for was in ["b", "a"] {
        h.do_op(op("queue_send", |o| {
            o.index = 0;
            o.was = was.into();
        }))
        .unwrap();
    }
    let got = c.got.lock().unwrap();
    assert!(
        got.len() == 2 && got[0].text == "b" && got[1].text == "a",
        "{got:?}"
    );
    assert!(h.lock().info.queue.is_empty());
    assert_eq!(c.stops.load(Ordering::SeqCst), 0);
}

// What waits in a working Codex's queue (a steer that failed) goes on the
// next look, all of it as one message.
#[test]
fn codex_late_queue_steers_what_waits() {
    let _home = Home::new();
    let h = codex_host("cl");
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    {
        let mut st = h.lock();
        st.info.state = "working".into();
        st.info.queue = vec!["one".into(), "two".into()];
    }
    h.late_queue();
    let got = c.got.lock().unwrap();
    assert!(
        got.len() == 1 && got[0].text.contains("one") && got[0].text.contains("two"),
        "{got:?}"
    );
    assert!(h.lock().info.queue.is_empty());
}

// The runaway guard still holds another agent's message for a Codex turn,
// as for any other: steering doesn't go around a hold.
#[test]
fn codex_steering_keeps_the_guard() {
    let _home = Home::new();
    let h = codex_host("cg");
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    {
        let mut st = h.lock();
        st.info.state = "working".into();
        st.info.queue_guarded = true;
    }
    let ex = Exchange {
        id: "x1".into(),
        text: "from another".into(),
        ..Exchange::default()
    };
    h.send_exchange("from another", &[], false, Some(Box::new(ex)), "")
        .unwrap();
    assert!(c.got.lock().unwrap().is_empty());
    assert_eq!(queue(&h), "from another");
}

// config.json's rest sets the idle waits; 0 or less keeps rush's own.
#[test]
fn rest_waits_follow_config() {
    let r = |after, spawned| rush_state::Rest {
        after_seconds: after,
        spawned_after_seconds: spawned,
    };
    assert_eq!(rest_waits(&r(0, 0)), (ROOT_IDLE, SPAWNED_IDLE));
    assert_eq!(rest_waits(&r(-5, 0)), (ROOT_IDLE, SPAWNED_IDLE));
    assert_eq!(rest_waits(&r(3, 0)), (Duration::from_secs(3), SPAWNED_IDLE));
    assert_eq!(rest_waits(&r(0, 60)), (ROOT_IDLE, Duration::from_secs(60)));
}

// A host's real hooks read config.json's rest as they're made; a test's
// quiet ones never read it.
#[test]
fn real_hooks_wait_as_config_says() {
    let home = Home::new();
    std::fs::write(
        home.path().join("config.json"),
        r#"{"rest": {"afterSeconds": 3, "spawnedAfterSeconds": 60}}"#,
    )
    .unwrap();
    let real = Hooks::real();
    assert_eq!(
        (real.root_idle, real.spawned_idle),
        (Duration::from_secs(3), Duration::from_secs(60))
    );
    let quiet = Hooks::quiet();
    assert_eq!(
        (quiet.root_idle, quiet.spawned_idle),
        (ROOT_IDLE, SPAWNED_IDLE)
    );
}

#[test]
fn compaction_prompt_logs_measurements_without_content() {
    use rush_core::event::{Message, NextPrompt, Part, PartKind};
    let _home = Home::new();
    let h = host(Config {
        id: "cprompt".into(),
        ..Config::default()
    });
    let conn: Arc<dyn Conn> = Arc::new(Kept::default());
    with_conn(&h, conn.clone());
    let mut st = h.lock();
    let m = Message {
        role: "assistant".into(),
        parts: vec![Part {
            kind: PartKind::Text,
            text: "private reply".into(),
            ..Default::default()
        }],
        next_prompt: Some(Box::new(NextPrompt {
            before: 50000,
            prompt: 28000,
            cached: Some(8000),
            first_delta_ms: Some(1350),
            repeated: false,
        })),
        ..Default::default()
    };
    h.on_agent_event(&mut st, &conn, Event::Message(m));
    crate::events::flush();
    let b = std::fs::read_to_string(crate::paths::events_path("cprompt")).unwrap();
    let line = b.lines().find(|l| l.contains("compaction-prompt")).unwrap();
    assert!(!line.contains("private reply"));
    let v: Value = serde_json::from_str(line).unwrap();
    assert_eq!(v["uncached"], 20000);
    assert_eq!(v["first_delta_ms"], 1350);
}

/// A host for id with an agent running a turn, and its agents' queue.
fn working(id: &str, hooks: Hooks) -> (Host, Receiver<Msg>, u64) {
    let cfg = Config {
        id: id.into(),
        kind: "fake".into(),
        ..Config::default()
    };
    std::fs::create_dir_all(dir(&cfg.id)).unwrap();
    let (h, rx) = build(registry(), hooks, cfg);
    with_conn(&h, Arc::new(Kept::default()));
    let key = {
        let mut st = h.lock();
        st.info.state = "working".into();
        st.conn_key
    };
    (h, rx, key)
}

fn says(h: &Host, m: Msg) {
    h.tx.lock().unwrap().send(m).unwrap();
}

fn assistant(id: &str) -> Event {
    Event::Message(event::Message {
        id: id.into(),
        role: "assistant".into(),
        tokens: Some(rush_core::usage::TokenUsage {
            input: 7,
            ..Default::default()
        }),
        ..event::Message::default()
    })
}

// With no thread to be had, what the agent says is still taken, and what
// each event sets going is done once there is one.
#[test]
fn agents_are_heard_while_threads_are_refused() {
    let _home = Home::new();
    let (did, done) = channel();
    let did = Mutex::new(did);
    let (h, rx, key) = working(
        "refused1",
        Hooks {
            health_answered: Arc::new(move |_| did.lock().unwrap().send(()).unwrap()),
            ..Hooks::quiet()
        },
    );
    let end = event::TurnEnd {
        reason: "done".into(),
        ..Default::default()
    };
    says(&h, Msg::Event(key, Event::TurnEnd(end)));
    says(&h, Msg::Event(key, assistant("m1")));
    says(&h, Msg::Quit);
    threads::refuse_here(true);
    h.take_agents(rx);
    threads::refuse_here(false);
    assert_eq!(h.lock().info.context_tokens, 7, "the event after it");
    done.recv_timeout(Duration::from_secs(20))
        .expect("done once a thread could be had");
}

// An event that can't be taken in is one event lost: the ones after it
// still reach the session.
#[test]
fn agents_are_heard_after_a_panic() {
    let _home = Home::new();
    let n = AtomicUsize::new(0);
    let (h, rx, key) = working(
        "panicked1",
        Hooks {
            net_answer: Arc::new(move |_, _| {
                assert!(n.fetch_add(1, Ordering::SeqCst) > 0, "can't be taken in");
            }),
            ..Hooks::quiet()
        },
    );
    says(&h, Msg::Event(key, assistant("m1")));
    says(&h, Msg::Event(key, assistant("m2")));
    says(&h, Msg::Quit);
    h.take_agents(rx);
    assert_eq!(h.lock().info.context_tokens, 7);
}

// A turn's end that can't be taken in leaves the session idle, not working
// for good, and what's queued goes; another start's changes nothing.
#[test]
fn a_turn_whose_end_panicked_is_over() {
    let _home = Home::new();
    let (h, _rx, key) = working("panicked2", Hooks::quiet());
    h.lost_event("no", Some((key + 1, false)));
    assert_eq!(h.lock().info.state, "working");
    h.lost_event("no", Some((key, false)));
    {
        let st = h.lock();
        assert_eq!(st.info.state, "idle");
        assert!(st.info.error.contains("no"), "{}", st.info.error);
        assert!(st.conn.is_some());
    }
    h.lock().info.state = "working".into();
    h.lost_event("no", Some((key, true)));
    let st = h.lock();
    assert_eq!((st.info.state.as_str(), st.conn.is_none()), ("idle", true));
}

/// A fake whose first starts fail as they do at the system's task limit.
struct Crowded(AtomicUsize);

impl Adapter for Crowded {
    fn kind(&self) -> Kind {
        Kind::from("fake")
    }
    fn name(&self) -> String {
        "Fake".into()
    }
    fn features(&self) -> adapter::Features {
        Fake::default().features()
    }
    fn level(&self) -> adapter::Level {
        adapter::Level::Preview
    }
    fn profiles(&self) -> Vec<Profile> {
        Vec::new()
    }
    rush_core::has!(driver: Driver);
}

impl Driver for Crowded {
    fn start(&self, o: StartOptions, sink: Arc<dyn Sink>) -> adapter::Result<Box<dyn Conn>> {
        if self.0.fetch_add(1, Ordering::SeqCst) < 2 {
            return Err(std::io::Error::from_raw_os_error(libc::EAGAIN).into());
        }
        Fake::default().start(o, sink)
    }
}

// A message whose agent the system has no room to start is kept, and sent
// once it has, with nothing more asked of anyone.
#[test]
fn a_message_waits_for_room_to_start_its_agent() {
    let _home = Home::new();
    let reg = Registry::new();
    reg.register(Crowded(AtomicUsize::new(0)));
    let cfg = Config {
        id: "crowded1".into(),
        kind: "fake".into(),
        ..Config::default()
    };
    std::fs::create_dir_all(dir(&cfg.id)).unwrap();
    let (h, _rx) = build(reg, Hooks::quiet(), cfg);
    h.lock().info.state = "idle".into();
    h.do_op(op("send", |o| o.text = "hello".into())).unwrap();
    {
        let st = h.lock();
        assert_eq!(st.info.queue, ["hello"]);
        assert!(threads::no_room(&st.info.error), "{}", st.info.error);
    }
    let end = Instant::now() + Duration::from_secs(30);
    while h.lock().conn.is_none() {
        assert!(Instant::now() < end, "never started");
        std::thread::sleep(Duration::from_millis(20));
    }
    let st = h.lock();
    assert!(st.info.queue.is_empty(), "{:?}", st.info.queue);
    assert_eq!((st.info.state.as_str(), st.turn), ("working", 1));
    assert!(st.info.error.is_empty(), "{}", st.info.error);
}
