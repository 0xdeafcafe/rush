//! The per-agent watching, driven by hand: sleep_test.go, decisions_test.go
//! (on the session), away_test.go, stall_test.go, subtool_test.go
//! (TestAnswerLifecycle), heard_test.go, startctx_test.go, longtask_test.go
//! (askable).

use std::sync::{Arc, Mutex};

use rush_core::adapter::{self, Conn, CwdReader, Driver, Hearer, Input};
use rush_core::event::{self, Event, Part, PartKind};
use rush_core::tool;
use rush_state::Time;

use super::super::Hooks;
use super::super::tests::{Fake, Kept, git, host, main_repo, with_conn};
use super::*;
use crate::subtool::{finished, report, report_path};
use crate::testing::Home;
use crate::wire::{Away, Config, Held, Limit, Retry, Task};

fn cfg(id: &str) -> Config {
    Config {
        id: id.into(),
        kind: "claude".into(),
        ..Config::default()
    }
}

/// A host between turns, as rest sees it.
fn idle_host(id: &str, spawned: bool) -> Host {
    let mut c = cfg(id);
    if spawned {
        c.meta.insert("spawnedBy".into(), "parent".into());
    }
    let h = host(c);
    h.lock().info.state = "idle".into();
    h
}

/// rest as the idle wait running out would call it.
fn rest_now(h: &Host) {
    let g = {
        let mut st = h.lock();
        h.arm_idle(&mut st);
        st.w.idle_gen
    };
    h.rest(g);
}

// sleep_test.go:181: whatever is left to do keeps the host up; without
// any of it, it sleeps, saved to resume.
#[test]
fn idle_sleep_preserves_pending_work() {
    let _home = Home::new();
    type Change = fn(&mut State);
    let cases: Vec<(&str, bool, Change)> = vec![
        ("queue", false, |s| {
            s.info.queue = vec!["keep".into()];
            s.info.queue_held = true;
        }),
        ("approval", false, |s| {
            s.pending.insert("a".into(), super::super::Asked::default());
        }),
        ("needs", false, |s| s.info.needs = "Bash ls".into()),
        ("question", false, |s| s.asking = 1),
        ("background", false, |s| {
            s.info.background = vec![Task {
                id: "running".into(),
                ..Task::default()
            }]
        }),
        ("tasks", false, |s| {
            s.info.tasks = 1;
            s.task_start.insert("t1".into(), Time::now());
        }),
        ("retry", false, |s| s.info.retry = Some(Retry::default())),
        ("limit", false, |s| {
            s.info.limit = Some(Limit {
                continue_: true,
                ..Limit::default()
            })
        }),
        ("unanswered", false, |s| s.waiting = Some(Instant::now())),
        ("relogin", false, |s| s.info.relogin = true),
        ("away", false, |s| {
            s.info.away = Some(Away {
                until: Time::now() + Duration::from_secs(3600),
                ..Away::default()
            })
        }),
        ("owed answer", true, |s| {
            s.w.owed = "the first turn's answer".into()
        }),
        ("sending", true, |s| s.w.reporting = 1),
        ("asked for it", true, |s| {
            report(&s.cfg.id, "parent").unwrap();
        }),
    ];
    for (name, spawned, change) in cases {
        let h = idle_host("pending", spawned);
        change(&mut h.lock());
        rest_now(&h);
        let st = h.lock();
        assert!(
            !st.info.sleeping && !st.quit,
            "{name}: slept with work left"
        );
        drop(st);
        let _ = report("pending", "");
    }
    // Without any of it, both sleep: the cases above aren't vacuous.
    for spawned in [false, true] {
        let h = idle_host("clean", spawned);
        {
            let mut st = h.lock();
            st.began = true;
            st.cfg.session_id = "sid".into();
        }
        rest_now(&h);
        let st = h.lock();
        assert!(
            st.info.sleeping && st.quit,
            "idle host (spawned {spawned}) didn't sleep"
        );
        let saved = crate::client::read_config("clean").unwrap();
        assert!(saved.resume, "slept without saving it to resume");
        let ev = std::fs::read_to_string(crate::paths::events_path("clean")).unwrap_or_default();
        crate::events::flush();
        let ev = if ev.is_empty() {
            std::fs::read_to_string(crate::paths::events_path("clean")).unwrap_or_default()
        } else {
            ev
        };
        assert!(ev.contains("\"sleep\""), "{ev}");
    }
}

// sleep_test.go:234: the CLI shim owns its host: its agent rests, but the
// host stays for it.
#[test]
fn idle_owned_host_doesnt_sleep() {
    let _home = Home::new();
    let h = idle_host("owned", false);
    h.lock().cfg.owner = std::process::id() as i64;
    rest_now(&h);
    assert!(!h.lock().info.sleeping);
}

// sleep_test.go:244 and :253: a wait a send stopped does nothing.
#[test]
fn send_disarms_idle() {
    let _home = Home::new();
    let h = idle_host("sent", false);
    let armed = {
        let mut st = h.lock();
        h.arm_idle(&mut st);
        let g = st.w.idle_gen;
        h.disarm_idle(&mut st);
        g
    };
    h.rest(armed);
    assert!(
        !h.lock().info.sleeping,
        "slept on a wait a send had stopped"
    );
}

/// A conn whose close returns at once, its process left running.
struct EarlyClose(i32);

impl Conn for EarlyClose {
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
    fn pid(&self) -> Option<i32> {
        Some(self.0)
    }
}

// sleep_test.go:273: the agent's process goes before rest carries on.
#[test]
fn idle_retirement_waits_for_actual_process() {
    let mut p = std::process::Command::new("/bin/sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let pid = p.id() as i32;
    let reaper = std::thread::spawn(move || p.wait());
    let c: Arc<dyn Conn> = Arc::new(EarlyClose(pid));
    stop_resting_agent(&c);
    reaper.join().unwrap().unwrap();
    assert!(!crate::alive(pid as i64), "runtime PID remains alive");
}

pub(crate) const M1326: &str = "**Branch prompts in boxer's project context:** I read boxer's root (#1) from here.\n\n**My take:** you're right, they don't belong there in full.\n- **Already covered:** each branch's abstract already opens with an \"Ask:\" line.\n\nDecisions (my picks: 1a 2a):\n1. **Branch starts in the context:** (a) one-line intent plus breadcrumb; (b) drop them, rely on abstracts; (c) leave as is.\n2. **Boxer's copied `agents/ultimate.md`:** (a) assess a way for projects to add tools to @ultimate without forking it; (b) leave it.";

const M1335: &str = "**The main cause is my message format, not the card.**\n1. **Stated picks read as decided.** The prompt says to leave out \"anything already decided\".\n2. **Extra questions:** a trailing \"go\" or \"Build it?\" turned into an extra question.\n\nDecisions:\n1. **Scope:** (a) the full recommendation; (b) the easier alternative.\n2. **Keyboard browser test:** (a) add one that answers a 3-question card with the keyboard; (b) fast tests only.\n3. **Answer format:** (a) `1a. Topic: label` lines; (b) keep `Q:/A:`.\n\nMy picks: 1a 2a 3a.";

fn said(text: &str) -> event::Message {
    event::Message {
        role: "assistant".into(),
        parts: vec![Part {
            kind: PartKind::Text,
            text: text.into(),
            ..Part::default()
        }],
        ..event::Message::default()
    }
}

// decisions_test.go:210: a turn that ends with decisions puts the card on
// the session, which may still sleep: they don't need it. What you send
// next takes the card away, and so does dismissing it.
#[test]
fn decisions_on_the_session() {
    let _home = Home::new();
    let h = host(cfg("dec"));
    let c = Arc::new(Kept::default());
    let conn: Arc<dyn Conn> = c.clone();
    with_conn(&h, conn.clone());
    let turn = |text: &str, reason: &str| {
        let mut st = h.lock();
        st.info.state = "working".into();
        if !text.is_empty() {
            h.said(&mut st, &said(text));
        }
        h.on_turn_end(
            &mut st,
            &conn,
            event::TurnEnd {
                reason: reason.into(),
                turns: 1,
                ..Default::default()
            },
        );
    };
    turn(M1335, "done");
    let d = {
        let st = h.lock();
        let d = st.info.decisions.clone().expect("a card");
        assert!(d.asks.len() == 3 && st.info.needs.is_empty() && st.info.state == "idle");
        assert!(
            h.runtime_idle_safe(&st) && h.sleep_safe(&st) && st.info.quiet(),
            "open decisions keep the agent's program or the host up"
        );
        d
    };
    let answer = crate::decisions::decision_answer(
        &d,
        &HashMap::from([(d.asks[0].text.clone(), d.asks[0].options[0].label.clone())]),
    );
    h.send(&answer, &[], false).unwrap();
    {
        let st = h.lock();
        let got = c.got.lock().unwrap();
        assert!(st.info.decisions.is_none() && got.len() == 1);
        assert_eq!(got[0].text, "1a. Scope: the full recommendation");
    }
    // The next turn said nothing new: last turn's block isn't asked again.
    turn("", "done");
    assert!(
        h.lock().info.decisions.is_none(),
        "asked again from an earlier turn"
    );
    turn(M1326, "interrupted");
    assert!(
        h.lock().info.decisions.is_none(),
        "asked from an interrupted turn"
    );
    turn(M1326, "done");
    let id = {
        let st = h.lock();
        let d = st.info.decisions.as_ref().expect("a card");
        assert_eq!(crate::decisions::needs_decisions(d), "2 decisions");
        d.id.clone()
    };
    // The same block asked again is the same card, its id kept.
    turn(M1326, "done");
    assert_eq!(
        h.lock().info.decisions.as_ref().map(|d| d.id.clone()),
        Some(id.clone()),
        "the same block asked again is a new card"
    );
    let mut o = crate::op::Op::named("decisions_dismiss");
    o.id = "someone else's".into();
    h.do_op(o).unwrap();
    assert!(h.lock().info.decisions.is_some());
    let mut o = crate::op::Op::named("decisions_dismiss");
    o.id = id;
    h.do_op(o).unwrap();
    assert!(h.lock().info.decisions.is_none());
    assert_eq!(c.got.lock().unwrap().len(), 1, "dismissing sent something");
}

// subtool_test.go:107: an answer rush will try again isn't the last; a
// turn that ends with a message queued is answered with the next, its
// error kept though it ended "done"; and it's reported once.
#[test]
fn answer_lifecycle() {
    let _home = Home::new();
    let id = "answer01";
    let mut c = cfg(id);
    c.meta.insert("spawnedBy".into(), "nobody00".into());
    let h = host(c);
    let mut st = h.lock();
    st.info.state = "idle".into();
    st.info.queue = vec!["next".into()];
    st.last_said = "first".into();
    h.turn_done(
        &mut st,
        &event::TurnEnd {
            reason: "done".into(),
            ..Default::default()
        },
    );
    assert!(
        !finished(&h.reg, id, &st.info, Time::default()).1,
        "finished with a message queued"
    );
    report(id, "nobody00").unwrap();
    st.info.queue.clear();
    st.last_said = "second".into();
    h.turn_done(
        &mut st,
        &event::TurnEnd {
            reason: "done".into(),
            err: "is_error".into(),
            ..Default::default()
        },
    );
    let (a, done) = finished(&h.reg, id, &st.info, Time::default());
    assert!(
        done && a.text == "first\n\nsecond" && a.err == "is_error",
        "{a:?}"
    );
    assert!(
        !report_path(id).exists(),
        "reported, but would report again"
    );
    assert_eq!(st.w.reporting, 1, "the answer is being sent");
}

// away_test.go:58: at a check-in an idle session is told to keep going;
// the time's up ends an away but keeps it for you, and ends a loop
// outright.
#[test]
fn check_away() {
    let _home = Home::new();
    let h = host(cfg("aw"));
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    let now = Time::now();
    let mut st = h.lock();
    st.info.state = "idle".into();
    st.info.away = Some(Away {
        until: now + Duration::from_secs(3600),
        every: Duration::from_secs(1800),
        next: now,
        held: vec![Held {
            kind: "question".into(),
            text: "which?".into(),
            ..Held::default()
        }],
        ..Away::default()
    });
    h.check_away(&mut st, now);
    {
        let got = c.got.lock().unwrap();
        let a = st.info.away.as_ref().unwrap();
        assert!(
            got.len() == 1 && got[0].text.contains("Rush check-in"),
            "{got:?}"
        );
        assert!(
            a.nudges == 1 && a.next == now + Duration::from_secs(1800),
            "{a:?}"
        );
    }
    st.info.state = "idle".into();
    h.check_away(&mut st, now + Duration::from_secs(3600));
    let a = st.info.away.clone().expect("kept for you");
    assert!(!a.on() && a.held.len() == 1, "{a:?}");
    assert!(st.info.quiet(), "what an away left keeps its host up");
    st.info.away = Some(Away {
        until: now + Duration::from_secs(3600),
        r#loop: true,
        next: now + Duration::from_secs(60),
        ..Away::default()
    });
    h.check_away(&mut st, now + Duration::from_secs(3600));
    assert!(
        st.info.away.is_none(),
        "a loop's time is up and it's still on"
    );
}

// away_test.go:86: away, what the agent asks is saved for you and refused
// at once; looping, it waits for you as ever.
#[test]
fn away_holds() {
    let _home = Home::new();
    let h = host(cfg("ah"));
    let c = Arc::new(Kept::default());
    let conn: Arc<dyn Conn> = c.clone();
    with_conn(&h, conn.clone());
    let mut st = h.lock();
    st.info.state = "working".into();
    st.info.away = Some(Away {
        until: Time::now() + Duration::from_secs(3600),
        ..Away::default()
    });
    let q = event::Question {
        id: "q".into(),
        asks: vec![event::Ask {
            text: "Which DB?".into(),
            options: vec![
                event::Choice {
                    label: "pg".into(),
                    ..Default::default()
                },
                event::Choice {
                    label: "sqlite".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }],
        ..Default::default()
    };
    h.on_agent_event(&mut st, &conn, Event::Question(q));
    let ap = event::Approval {
        id: "p".into(),
        call: tool::Call {
            name: "Bash".into(),
            input: tool::Input {
                command: "rm -rf build".into(),
                ..Default::default()
            },
            ..Default::default()
        },
        ..Default::default()
    };
    h.on_agent_event(&mut st, &conn, Event::Approval(Box::new(ap)));
    let held = st.info.away.as_ref().unwrap().held.clone();
    assert!(st.info.state != "blocked", "blocked while away");
    assert!(
        held.len() == 2
            && held[0].text == "Which DB? (pg / sqlite)"
            && held[1].kind == "permission",
        "{held:?}"
    );
    st.info.away.as_mut().unwrap().r#loop = true;
    let q2 = event::Question {
        id: "q2".into(),
        asks: vec![event::Ask {
            text: "And?".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    h.on_agent_event(&mut st, &conn, Event::Question(q2));
    assert!(st.info.state == "blocked" && st.info.away.as_ref().unwrap().held.len() == 2);
}

// Rust-only: a question asked is in the info whole, for a parent's
// session to answer it from (Info.questions); asking stays permissions
// only; answered, it's gone.
#[test]
fn an_open_question_is_in_the_info() {
    let _home = Home::new();
    let h = host(cfg("oq"));
    let c = Arc::new(Kept::default());
    let conn: Arc<dyn Conn> = c.clone();
    with_conn(&h, conn.clone());
    let mut st = h.lock();
    st.info.state = "working".into();
    let q = event::Question {
        id: "q1".into(),
        asks: vec![event::Ask {
            text: "Which DB?".into(),
            multi: true,
            options: vec![event::Choice {
                label: "pg".into(),
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    };
    h.on_agent_event(&mut st, &conn, Event::Question(q.clone()));
    assert_eq!(st.info.state, "blocked");
    assert_eq!(st.info.questions, [q]);
    assert!(st.info.asking.is_empty(), "{:?}", st.info.asking);
    let back: crate::wire::Info =
        serde_json::from_slice(&serde_json::to_vec(&st.info).unwrap()).unwrap();
    assert_eq!(back.questions, st.info.questions, "written and read back");
    h.on_agent_event(
        &mut st,
        &conn,
        Event::ApprovalCancelled(event::ApprovalCancelled { id: "q1".into() }),
    );
    assert!(st.info.questions.is_empty());
}

// stall_test.go:14: a turn silent for STALL_AFTER with nothing running is
// marked stalled and never stopped; a tool running, a question asked, or a
// word from the agent keeps it from showing, and the next word clears it.
#[test]
fn stalled_turn_is_shown_never_stopped() {
    let _home = Home::new();
    let h = host(cfg("stall"));
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    let mut st = h.lock();
    st.info.state = "working".into();
    let now = Instant::now();
    let call = tool::Call {
        id: "c1".into(),
        name: "shell".into(),
        ..Default::default()
    };
    let msg = |role: &str, id: &str, p: Part| {
        Event::Message(event::Message {
            role: role.into(),
            id: id.into(),
            parts: vec![p],
            ..Default::default()
        })
    };
    h.heard_from(
        &mut st,
        &msg(
            "assistant",
            "",
            Part {
                kind: PartKind::ToolCall,
                call: Some(Box::new(call)),
                ..Default::default()
            },
        ),
    );
    h.mark_stall(&mut st, now + Duration::from_secs(3600));
    assert!(st.info.stalled.is_zero(), "stalled while a tool runs");
    h.heard_from(
        &mut st,
        &msg(
            "user",
            "",
            Part {
                kind: PartKind::ToolResult,
                output: Some(Box::new(tool::Output {
                    call_id: "c1".into(),
                    ..Default::default()
                })),
                ..Default::default()
            },
        ),
    );
    h.mark_stall(&mut st, Instant::now() + Duration::from_secs(60));
    assert!(
        st.info.stalled.is_zero(),
        "stalled a minute after its tool returned"
    );
    st.pending
        .insert("ap".into(), super::super::Asked::default());
    h.mark_stall(&mut st, Instant::now() + Duration::from_secs(3600));
    assert!(
        st.info.stalled.is_zero(),
        "stalled while it asks you something"
    );
    st.pending.remove("ap");
    h.mark_stall(
        &mut st,
        Instant::now() + STALL_AFTER + Duration::from_secs(1),
    );
    assert!(
        !st.info.stalled.is_zero(),
        "not stalled after STALL_AFTER of silence"
    );
    assert_eq!(
        c.stops.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "rush stopped a stalled turn"
    );
    // A word from the agent ends the stall, as does the turn's end.
    h.heard_from(
        &mut st,
        &msg(
            "assistant",
            "m2",
            Part {
                kind: PartKind::Text,
                text: "back".into(),
                ..Default::default()
            },
        ),
    );
    assert!(
        st.info.stalled.is_zero(),
        "still stalled once the agent spoke"
    );
    h.mark_stall(&mut st, Instant::now() + STALL_AFTER * 2);
    assert!(
        !st.info.stalled.is_zero(),
        "not stalled again after another silence"
    );
    h.quiet_turn(&mut st);
    assert!(st.info.stalled.is_zero(), "a new turn starts stalled");
}

// longtask_test.go:11: a subagent's task, and one the agent said ended,
// aren't asked about.
#[test]
fn askable_skips_subagents_and_ended() {
    let _home = Home::new();
    let h = host(cfg("lt"));
    let mut st = h.lock();
    let task = |id: &str, parent: &str| event::BackgroundTask {
        id: id.into(),
        kind_word: "local_bash".into(),
        parent: parent.into(),
        ..Default::default()
    };
    h.on_task(
        &mut st,
        &Event::Background(event::Background {
            tasks: vec![task("mine", ""), task("theirs", "a1"), task("killed", "")],
        }),
    );
    for (id, status) in [("killed", "killed"), ("mine", "running")] {
        h.on_task(
            &mut st,
            &Event::TaskUpdated(event::TaskUpdated {
                id: id.into(),
                status: status.into(),
                ..Default::default()
            }),
        );
    }
    let got: Vec<String> = h.askable(&st).into_iter().map(|t| t.id).collect();
    assert_eq!(got, ["mine"]);
}

/// A conn that says whether it heard a message, and keeps what it's sent.
#[derive(Default)]
struct Deaf {
    got: Mutex<Vec<Input>>,
    /// Its transcript has the message: it read it, and answered nothing.
    has_it: bool,
}

impl Hearer for Deaf {
    fn heard(&self, _: &str, _: rush_core::time::Ms) -> Option<bool> {
        Some(self.has_it)
    }
}

impl Conn for Deaf {
    fn send(&self, input: Input) -> adapter::Result<()> {
        self.got.lock().unwrap().push(input);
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
    fn hearer(&self) -> Option<&dyn Hearer> {
        Some(self)
    }
}

// heard_test.go:22: a turn the agent ended without reading the message
// sends it again, once.
#[test]
fn dropped_message_goes_again() {
    let _home = Home::new();
    let mut c = cfg("heard");
    c.kind = "fake".into();
    std::fs::create_dir_all(dir("heard")).unwrap();
    let (h, _rx) = super::super::build(
        super::super::tests::registry(),
        Hooks {
            heard_wait: Duration::ZERO,
            ..Hooks::quiet()
        },
        c,
    );
    let d = Arc::new(Deaf::default());
    let conn: Arc<dyn Conn> = d.clone();
    with_conn(&h, conn.clone());
    h.send("do the thing", &[], false).unwrap();
    let end = event::TurnEnd {
        reason: "done".into(),
        ..Default::default()
    };
    // Sent again off the lock: its folder's info says when it's working.
    let w = rush_sys::fswait::Watcher::new();
    w.watch(&[dir("heard")]);
    {
        let mut st = h.lock();
        h.on_turn_end(&mut st, &conn, end.clone());
    }
    while d.got.lock().unwrap().len() < 2 {
        assert!(
            w.wait(None, Some(Duration::from_secs(10))),
            "never sent again"
        );
    }
    assert_eq!(d.got.lock().unwrap()[1].text, "do the thing");
    // The second time it's dropped, it isn't sent a third: it stops on an
    // error instead of sitting idle.
    {
        let mut st = h.lock();
        assert!(st.w.unheard.as_ref().is_some_and(|u| u.again));
        h.on_turn_end(&mut st, &conn, end);
        assert_eq!(st.info.error, SILENT_TURN);
    }
    assert_eq!(d.got.lock().unwrap().len(), 2);
}

/// Ends the turn of turn_under_way's message with nothing run and nothing
/// said, at what it cost and how it ended.
fn end_silently(h: &Host, conn: &Arc<dyn Conn>, reason: &str, cost: f64) {
    let mut st = h.lock();
    h.on_turn_end(
        &mut st,
        conn,
        event::TurnEnd {
            reason: reason.into(),
            cost,
            ..Default::default()
        },
    );
}

// A turn that ran to completion, cost nothing and said nothing never
// happens for a real prompt: it's a resume that failed to load, with no
// error of its own. It stalls on an error rather than going idle with
// nothing to show for it.
#[test]
fn silent_empty_turn_stalls() {
    let _home = Home::new();
    let (h, conn) = turn_under_way("silent");
    end_silently(&h, &conn, "done", 0.0);
    let st = h.lock();
    assert_eq!(st.info.state, "idle");
    assert_eq!(st.info.error, SILENT_TURN);
}

// The same empty turn, interrupted rather than done, is someone stopping
// it on purpose: not a silent failure.
#[test]
fn interrupted_empty_turn_does_not_stall() {
    let _home = Home::new();
    let (h, conn) = turn_under_way("silent-interrupted");
    end_silently(&h, &conn, "interrupted", 0.0);
    assert!(h.lock().info.error.is_empty());
}

// A done turn that spent something, even with no closing words, is an
// ordinary turn and doesn't stall.
#[test]
fn empty_text_with_cost_does_not_stall() {
    let _home = Home::new();
    let (h, conn) = turn_under_way("silent-cost");
    end_silently(&h, &conn, "done", 0.01);
    assert!(h.lock().info.error.is_empty());
}

// A slash command's turn (a /compact) can end with nothing said and
// nothing spent on purpose.
#[test]
fn silent_slash_command_does_not_stall() {
    let _home = Home::new();
    let (h, conn) = turn_on("silent-slash", "/compact");
    end_silently(&h, &conn, "done", 0.0);
    assert!(h.lock().info.error.is_empty());
}

// An agent that can say whether it read the message, and did, yet ended
// the turn with nothing said: it isn't sent again, it stops on an error.
#[test]
fn silent_turn_on_a_message_it_read_stalls() {
    let _home = Home::new();
    let mut c = cfg("heard-silent");
    c.kind = "fake".into();
    std::fs::create_dir_all(dir("heard-silent")).unwrap();
    let (h, _rx) = super::super::build(
        super::super::tests::registry(),
        Hooks {
            heard_wait: Duration::ZERO,
            ..Hooks::quiet()
        },
        c,
    );
    let d = Arc::new(Deaf {
        has_it: true,
        ..Default::default()
    });
    let conn: Arc<dyn Conn> = d.clone();
    with_conn(&h, conn.clone());
    h.send("do the thing", &[], false).unwrap();
    let w = rush_sys::fswait::Watcher::new();
    w.watch(&[dir("heard-silent")]);
    end_silently(&h, &conn, "done", 0.0);
    while h.lock().info.error.is_empty() {
        assert!(
            w.wait(None, Some(Duration::from_secs(10))),
            "never said nothing came back"
        );
    }
    assert_eq!(h.lock().info.error, SILENT_TURN);
    assert_eq!(d.got.lock().unwrap().len(), 1, "sent again");
}

// startctx_test.go:14: a start says what changed from the last.
#[test]
fn restart_says_what_changed() {
    let _home = Home::new();
    let h = host(cfg("ctx"));
    let mut st = h.lock();
    let sec = |n: &str, t: i64| rush_core::usage::Section {
        name: n.into(),
        tokens: t,
    };
    let init = |tools: &[&str]| event::Init {
        tools: tools.iter().map(|t| t.to_string()).collect(),
        ..Default::default()
    };
    h.begin_start(&mut st, vec![sec("rush's views", 100)]);
    h.start_init(&mut st, &init(&["Bash", "Read"]));
    assert!(dir("ctx").join(START_FILE).exists(), "the start isn't kept");
    // The next start has a tool more and a bigger section.
    h.begin_start(&mut st, vec![sec("rush's views", 300)]);
    assert!(st.w.last_start.is_some());
    h.start_init(&mut st, &init(&["Bash", "Read", "Write"]));
    assert!(
        st.info.context_change.is_some(),
        "nothing said of what changed"
    );
}

// host.go:710: a detached agent's shells are no longer waited on, so the
// hung-shell look stops rather than carrying them to the next start.
#[test]
fn detach_forgets_the_shells_waited_on() {
    let _home = Home::new();
    let h = host(cfg("detach-shells"));
    let c = Arc::new(Kept::default());
    with_conn(&h, c.clone());
    let mut st = h.lock();
    let call = tool::Call {
        id: "s1".into(),
        kind: tool::Kind::Shell,
        ..Default::default()
    };
    h.shell_calls(
        &mut st,
        &event::Message {
            role: "assistant".into(),
            parts: vec![Part {
                kind: PartKind::ToolCall,
                call: Some(Box::new(call)),
                ..Default::default()
            }],
            ..Default::default()
        },
    );
    assert_eq!(st.w.waits_on.len(), 1);
    h.detach(&mut st);
    assert!(
        st.w.waits_on.is_empty(),
        "still waits on a detached agent's shell"
    );
}

/// A host with a Kept conn whose message was just sent: a turn under way.
fn turn_under_way(id: &str) -> (Host, Arc<dyn Conn>) {
    turn_on(id, "watch the build")
}

/// turn_under_way, on the message text.
fn turn_on(id: &str, text: &str) -> (Host, Arc<dyn Conn>) {
    let mut c = cfg(id);
    c.kind = "fake".into();
    std::fs::create_dir_all(dir(id)).unwrap();
    let (h, _rx) = super::super::build(super::super::tests::registry(), Hooks::quiet(), c);
    let conn: Arc<dyn Conn> = Arc::new(Kept::default());
    with_conn(&h, conn.clone());
    h.send(text, &[], false).unwrap();
    (h, conn)
}

fn reply(text: &str) -> Event {
    Event::Message(said(text))
}

fn turn_end(text: &str) -> Event {
    Event::TurnEnd(event::TurnEnd {
        reason: "done".into(),
        text: text.into(),
        turns: 1,
        ..Default::default()
    })
}

fn monitor(id: &str) -> event::BackgroundTask {
    event::BackgroundTask {
        id: id.into(),
        kind_word: "monitor".into(),
        label: "watch the build".into(),
        ..Default::default()
    }
}

/// A background task that ends inside a turn has its notice taken up by
/// the agent in a turn of its own, after this one ends: this turn's reply
/// doesn't answer it, so the idle rest leaves the agent up until that turn
/// begins, and rests it once that turn is done. Told by the list of tasks
/// shrinking, or by the task's own end.
#[test]
fn a_task_ending_mid_turn_keeps_the_agent_up_for_its_notice() {
    let _home = Home::new();
    type Ends = fn() -> Vec<Event>;
    let cases: Vec<(&str, Ends)> = vec![
        ("the list shrinks", || {
            vec![
                Event::Background(event::Background {
                    tasks: vec![monitor("mon1")],
                }),
                Event::Background(event::Background { tasks: vec![] }),
            ]
        }),
        ("the task ends", || {
            vec![
                Event::TaskStarted(event::TaskStarted {
                    id: "mon1".into(),
                    ..Default::default()
                }),
                Event::TaskDone(event::TaskDone {
                    id: "mon1".into(),
                    status: "completed".into(),
                    ..Default::default()
                }),
            ]
        }),
    ];
    for (name, ends) in cases {
        let (h, conn) = turn_under_way(&format!("notice-{}", name.len()));
        {
            let mut st = h.lock();
            for ev in ends() {
                h.on_agent_event(&mut st, &conn, ev);
            }
            h.on_agent_event(&mut st, &conn, reply("Watching the build."));
            h.on_agent_event(&mut st, &conn, turn_end("Watching the build."));
            assert_eq!(st.info.state, "idle", "{name}");
            assert!(
                !h.runtime_idle_safe(&st),
                "{name}: rested before the agent took up the notice"
            );
            // The agent takes the notice up on its own, and is done.
            h.on_agent_event(&mut st, &conn, reply("The build passed."));
            h.on_agent_event(&mut st, &conn, turn_end("The build passed."));
            assert!(
                h.runtime_idle_safe(&st),
                "{name}: kept up after the notice's turn"
            );
        }
    }
}

/// A turn whose message is answered with nothing ending meanwhile rests as
/// before.
#[test]
fn an_answered_turn_rests() {
    let _home = Home::new();
    let (h, conn) = turn_under_way("answered");
    let mut st = h.lock();
    h.on_agent_event(&mut st, &conn, reply("Done."));
    h.on_agent_event(&mut st, &conn, turn_end("Done."));
    assert!(h.runtime_idle_safe(&st));
}

// Rust-only: a limit the agent said before stays its own. A sign-in that
// fails after it is the sign-in, never the limit again; and an agent
// started again (as a switch of login does) starts with none.
#[test]
fn a_limit_said_before_isnt_a_sign_in() {
    let _home = Home::new();
    for (name, before, err, limit, signed_out) in [
        (
            "signed out after a limit",
            true,
            "Failed to authenticate: OAuth session expired and could not be refreshed",
            false,
            true,
        ),
        ("an error after a limit", true, "is_error", true, false),
        (
            "a limit",
            false,
            "You've hit your weekly limit · resets Nov 15 at 4pm",
            true,
            false,
        ),
        (
            "signed out",
            false,
            "Not logged in · Please run /login",
            false,
            true,
        ),
    ] {
        let h = host(cfg("lim"));
        let conn: Arc<dyn Conn> = Arc::new(Kept::default());
        with_conn(&h, conn.clone());
        let mut st = h.lock();
        st.info.state = "working".into();
        st.healed = true; // putting it right has been tried
        if before {
            st.limited = Some(event::Limited {
                window: "seven_day".into(),
                resets_at: 1,
            });
            st.info.limit = Some(Limit::default());
        }
        h.on_turn_end(
            &mut st,
            &conn,
            event::TurnEnd {
                reason: "done".into(),
                err: err.into(),
                ..Default::default()
            },
        );
        assert_eq!(st.info.limit.is_some(), limit, "{name}: limit");
        assert_eq!(
            st.info.error.starts_with(crate::server::AUTH_STOPPED),
            signed_out,
            "{name}: {}",
            st.info.error
        );
    }
    let h = host(cfg("lim2"));
    with_conn(&h, Arc::new(Kept::default()));
    let mut st = h.lock();
    st.limited = Some(event::Limited::default());
    let _ = h.detach(&mut st);
    assert!(
        st.limited.is_none(),
        "a new agent starts with the old one's limit"
    );
}

// A usage limit asks you whether to carry on at the reset; a subagent's
// doesn't, as its agent waits on it and can't say: it carries on.
#[test]
fn a_limit_asks_you_but_not_of_a_subagent() {
    let _home = Home::new();
    for (spawned, asks) in [(false, true), (true, false)] {
        let h = idle_host("limited", spawned);
        let mut st = h.lock();
        let e = event::TurnEnd {
            reason: "error".into(),
            err: "Claude usage limit reached".into(),
            ..event::TurnEnd::default()
        };
        assert!(h.stalled(&mut st, &e), "spawned {spawned}: not a stall");
        let l = st.info.limit.as_ref().expect("a limit");
        assert_eq!(l.ask, asks, "spawned {spawned}");
    }
}

/// A conn whose agent keeps a task list of so many tasks.
struct Lists(Mutex<adapter::TaskCounts>);

impl Conn for Lists {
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
    fn task_counts(&self, session: &str) -> Option<adapter::TaskCounts> {
        (session == "claude-1").then(|| *self.0.lock().unwrap())
    }
}

// A task list grown long with finished tasks: its agent is told at its own
// next call, not at a subagent's, nor again by the next host. One that
// takes no notices isn't told. Rust-only.
#[test]
fn a_long_task_list_is_told_once_across_hosts() {
    let _home = Home::new();
    std::fs::create_dir_all(dir("longlist")).unwrap();
    let notice = crate::inbox::inbox_dir("longlist").join(crate::inbox::MAIN_NOTICE);
    let call = |parent: &str| event::Message {
        role: "assistant".into(),
        parent: parent.into(),
        parts: vec![event::Part {
            kind: event::PartKind::ToolCall,
            call: Some(Box::default()),
            ..event::Part::default()
        }],
        ..event::Message::default()
    };
    let start = |inbox: bool| {
        let h = host(cfg("longlist"));
        let n = adapter::TaskCounts {
            total: 60,
            finished: 45,
        };
        with_conn(&h, Arc::new(Lists(Mutex::new(n))));
        let mut st = h.lock();
        st.info.inbox = inbox;
        st.info.session_id = "claude-1".into();
        st.task_watch = crate::work::load("longlist").0;
        drop(st);
        h
    };
    let says = |h: &Host, m: &event::Message| {
        let mut st = h.lock();
        h.tasks_long(&mut st, m);
        Host::work_saw(&mut st, m);
        drop(st);
        let said = std::fs::read_to_string(&notice).unwrap_or_default();
        let _ = std::fs::remove_file(&notice);
        said
    };
    assert_eq!(says(&start(false), &call("")), "", "it takes no notices");
    let h = start(true);
    assert_eq!(says(&h, &call("agent-call")), "", "a subagent's call");
    let said = says(&h, &call(""));
    assert!(
        said.starts_with("Your task list has 60 tasks and 45 of them are finished."),
        "{said}"
    );
    assert_eq!(says(&h, &call("")), "", "again at its next call");
    assert_eq!(says(&start(true), &call("")), "", "again by the next host");
}

/// A conn whose agent never answers an interrupt: it only says when it's
/// closed.
struct Unanswering(Mutex<std::sync::mpsc::Sender<()>>);

impl Conn for Unanswering {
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
        let _ = self.0.lock().unwrap().send(());
        Ok(())
    }
}

// An interrupt its agent never answers: once the grace is over the agent
// is closed and the turn ends as interrupted, so the next message resumes
// it in a fresh one. Rust-only.
#[test]
fn an_unanswered_interrupt_ends_the_turn() {
    let _home = Home::new();
    std::fs::create_dir_all(dir("deafint")).unwrap();
    let (h, _rx) = super::super::build(
        super::super::tests::registry(),
        Hooks {
            interrupt_grace: Duration::from_millis(20),
            ..Hooks::quiet()
        },
        cfg("deafint"),
    );
    let (tx, closed) = std::sync::mpsc::channel();
    with_conn(&h, Arc::new(Unanswering(Mutex::new(tx))));
    {
        let mut st = h.lock();
        st.info.state = "working".into();
        st.turn = 1;
    }
    h.do_op(crate::op::Op::named("interrupt")).unwrap();
    closed
        .recv_timeout(Duration::from_secs(10))
        .expect("the agent was never closed");
    let st = h.lock();
    assert!(st.conn.is_none(), "the agent is still attached");
    assert_eq!(st.info.state, "idle");
    assert_eq!(st.info.error, "its agent did not answer the interrupt");
    let ended = st.ring.iter().any(|l| {
        let l = String::from_utf8_lossy(l);
        l.contains("turn_end") && l.contains("interrupted")
    });
    assert!(ended, "no turn end went out");
}

// An interrupt its agent answers in time leaves the agent running.
#[test]
fn an_answered_interrupt_keeps_the_agent() {
    let _home = Home::new();
    std::fs::create_dir_all(dir("hearint")).unwrap();
    let (h, _rx) = super::super::build(
        super::super::tests::registry(),
        Hooks {
            interrupt_grace: Duration::from_millis(20),
            ..Hooks::quiet()
        },
        cfg("hearint"),
    );
    let (tx, closed) = std::sync::mpsc::channel();
    let conn: Arc<dyn Conn> = Arc::new(Unanswering(Mutex::new(tx)));
    with_conn(&h, conn.clone());
    {
        let mut st = h.lock();
        st.info.state = "working".into();
        st.turn = 1;
    }
    h.do_op(crate::op::Op::named("interrupt")).unwrap();
    {
        let mut st = h.lock();
        let end = event::TurnEnd {
            reason: "interrupted".into(),
            ..Default::default()
        };
        h.on_turn_end(&mut st, &conn, end);
    }
    assert!(
        closed.recv_timeout(Duration::from_millis(500)).is_err(),
        "an agent that answered was closed"
    );
    assert!(h.lock().conn.is_some());
}

// Rust-only: a session whose sign-in ran out has it put right and carries
// on by itself, its agent started again; once. Failing again before
// anything was answered, or with nothing to put right, it stops for you.
#[test]
fn a_signed_out_session_heals_itself_once() {
    let _home = Home::new();
    for (name, heals, tries) in [("heals", true, 1), ("cant", false, 1)] {
        let asked = Arc::new(Mutex::new(Vec::<String>::new()));
        let (tx, rx) = std::sync::mpsc::channel();
        let seen = asked.clone();
        let hooks = super::super::Hooks {
            heal: Arc::new(move |_, kind, dir| {
                seen.lock().unwrap().push(format!("{kind} {dir}"));
                let _ = tx.send(());
                heals
            }),
            ..super::super::Hooks::quiet()
        };
        let (h, _rx) = super::super::build(crate::fake::registry(), hooks, cfg(name));
        let conn = Arc::new(Kept::default());
        with_conn(&h, conn.clone());
        let fail = event::TurnEnd {
            reason: "done".into(),
            err: "Failed to authenticate. API Error: 401 OAuth access token has expired.".into(),
            ..Default::default()
        };
        {
            let mut st = h.lock();
            st.info.home = "/x/home".into();
            assert!(h.stalled(&mut st, &fail));
            assert!(st.info.error.is_empty(), "{name}: {}", st.info.error);
            assert!(st.info.retry.is_some(), "{name}: it says it's trying");
        }
        rx.recv_timeout(Duration::from_secs(20)).unwrap();
        // What the try does next is under the lock: its end shows as the
        // retry gone.
        let mut st = h.lock();
        while st.info.retry.is_some() {
            drop(st);
            std::thread::yield_now();
            st = h.lock();
        }
        assert_eq!(st.conn.is_none(), heals, "{name}: its agent starts again");
        let stopped = st.info.error.starts_with(crate::server::AUTH_STOPPED);
        assert_eq!(stopped, !heals, "{name}: {}", st.info.error);
        // The next failure is yours.
        drop(st);
        with_conn(&h, conn);
        let mut st = h.lock();
        assert!(h.stalled(&mut st, &fail));
        assert!(st.info.error.starts_with(crate::server::AUTH_STOPPED));
        assert_eq!(asked.lock().unwrap().len(), tries, "{name}");
        assert_eq!(asked.lock().unwrap()[0], "claude /x/home");
    }
}

/// The fake agent as Claude Code, in the folder and bound to the worktree a
/// test says, keeping the folder of each start.
#[derive(Clone, Default)]
struct Roams {
    cwd: Arc<Mutex<String>>,
    bound: Arc<Mutex<String>>,
    starts: Arc<Mutex<Vec<String>>>,
}

impl Adapter for Roams {
    fn kind(&self) -> adapter::Kind {
        adapter::Kind::from("claude")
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
    rush_core::has!(driver: Driver, cwd_reader: CwdReader);
}

impl Driver for Roams {
    fn start(
        &self,
        o: adapter::StartOptions,
        sink: Arc<dyn adapter::Sink>,
    ) -> adapter::Result<Box<dyn Conn>> {
        self.starts.lock().unwrap().push(o.dir.clone());
        Fake::default().start(o, sink)
    }
}

impl CwdReader for Roams {
    fn session_cwd(&self, _: &Profile, _: i32) -> Option<(String, String)> {
        Some(("s-1".into(), self.cwd.lock().unwrap().clone()))
    }
    fn bound_worktree(&self, _: &Profile, _: &str, _: &str) -> Option<String> {
        Some(self.bound.lock().unwrap().clone()).filter(|b| !b.is_empty())
    }
}

/// A repository's main checkout, a worktree of it, and one nested in that.
fn nested_worktrees() -> (tempfile::TempDir, String, String, String) {
    let (d, main, _) = main_repo();
    let a = main.join(".claude/worktrees/a");
    let b = a.join(".claude/tmp/b");
    for (p, branch) in [(&a, "a"), (&b, "b")] {
        let p = p.to_string_lossy();
        git(&main, &["worktree", "add", "-q", "-b", branch, &p]);
    }
    let s = |p: &std::path::Path| p.to_string_lossy().into_owned();
    (d, s(&main), s(&a), s(&b))
}

/// A host with no socket for conversation s-1, begun in cwd, on agent r.
fn roaming(id: &str, cwd: &str, r: &Roams) -> Host {
    let reg = adapter::Registry::new();
    reg.register(r.clone());
    let mut hooks = Hooks::quiet();
    hooks.cwd_settle = Duration::ZERO;
    let c = Config {
        cwd: cwd.into(),
        session_id: "s-1".into(),
        resume: true,
        ..cfg(id)
    };
    std::fs::create_dir_all(dir(id)).unwrap();
    let (h, _rx) = super::super::build(reg, hooks, c);
    h.lock().info.state = "idle".into();
    h
}

// A shell's cd, or edits, in a worktree nested in the one the conversation
// is bound to don't move the session: it couldn't resume there. Entering
// the nested one does.
#[test]
fn a_session_never_moves_below_its_bound_worktree() {
    let _home = Home::new();
    crate::tmp::ignore_system_temp(true); // the repository is in it
    let (_d, main, a, b) = nested_worktrees();
    let r = Roams::default();
    let h = roaming("roams1", &main, &r);
    for (what, edits, cwd, bound, want) in [
        ("cd, bound to none", false, &a, "", &a),
        ("back up", false, &main, "", &main),
        ("into a worktree", false, &a, a.as_str(), &a),
        ("cd into the nested one", false, &b, a.as_str(), &a),
        ("edits in the nested one", true, &b, a.as_str(), &a),
        ("into the nested one", false, &b, b.as_str(), &b),
        ("back to the outer one", false, &a, a.as_str(), &a),
        ("edits, once in it", true, &b, b.as_str(), &b),
    ] {
        *r.cwd.lock().unwrap() = cwd.clone();
        *r.bound.lock().unwrap() = bound.into();
        if edits {
            let was = h.lock().cfg.cwd.clone();
            let dirs = vec![cwd.clone(); crate::left::EDITS_TO_MOVE];
            h.lock().w.edited = dirs.clone();
            h.look_edits(&was, &dirs);
            assert!(h.lock().w.edited.is_empty(), "{what}");
        } else {
            h.look_cwd(&r, &Profile::default(), 42);
        }
        let st = h.lock();
        assert_eq!((&st.cfg.cwd, &st.info.cwd), (want, want), "{what}");
    }
    crate::tmp::ignore_system_temp(false);
}

// A session saved below its bound worktree resumes at that worktree's top,
// and is saved there; where it was when the worktree is gone.
#[test]
fn a_start_below_the_bound_worktree_goes_back_to_it() {
    let _home = Home::new();
    let (_d, main, a, b) = nested_worktrees();
    let gone = format!("{main}/.claude/worktrees/gone");
    for (id, cwd, bound, want) in [
        ("heals1", &b, &a, &a),
        ("heals2", &b, &b, &b),
        ("heals3", &a, &main, &main),
        ("heals4", &main, &a, &main),
        ("heals5", &format!("{gone}/x"), &gone, &format!("{gone}/x")),
    ] {
        let r = Roams::default();
        *r.bound.lock().unwrap() = bound.clone();
        let h = roaming(id, cwd, &r);
        h.save_config(&h.lock());
        let (st, res) = h.start(h.lock());
        res.unwrap();
        assert_eq!((&st.cfg.cwd, &st.info.cwd), (want, want), "{id}");
        assert_eq!(&st.start_cwd, want, "{id}");
        drop(st);
        assert_eq!(
            *r.starts.lock().unwrap(),
            std::slice::from_ref(want),
            "{id}"
        );
        assert_eq!(&crate::client::read_config(id).unwrap().cwd, want, "{id}");
    }
}
