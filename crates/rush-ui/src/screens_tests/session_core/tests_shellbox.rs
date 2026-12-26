//! Shell commands rush runs itself (shellbox.rs): a shell block of a
//! reply run by a click on ▶ run or enter on it picked, c copying it, x
//! stopping it, r running it again, ✎ edit changing it before it runs;
//! → send sending the command and its output to the agent, ✎ draft
//! putting them in the message box, ≈ summary sending what the quick
//! model made of them, none of them touching what's in the message box;
//! a run of a block the agent asked for (```sh send) going to it by
//! itself as it ends, once, never interrupting or waking it, unless
//! Settings holds it (any other block's, or a `!` run's, never); `!`
//! in the empty box turning it to running commands, esc
//! and a backspace at its start turning it back, enter running one in
//! the session's folder, drawn in the conversation; and the runs kept on
//! disk for the session opened again. Nothing runs: a fake stands in for
//! the shell.

use std::sync::{Arc, Mutex};

use rush_core::adapter::Profile;
use rush_core::agent::State;
use rush_core::event::{Event, Message, Part, PartKind, TurnEnd};
use rush_core::text::width;
use rush_draw::{Button, KeyMods, MouseKind};

use super::host::{Fake, Op};
use super::tests::{KEY, agent, open, press, screen, sess, typed};
use super::viewsuggest::{self, Ask, Call};
use super::{conn, core, shellbox};
use crate::frame::Mouse;
use crate::model::Model;

const REPLY: &str = "Remove the key:\n\n```sh\n$ rm ~/x.p12\n```\n\nThen you're done.";
/// The same reply, its block one whose output the agent asked for.
const ASKED: &str = "Remove the key:\n\n```sh send\n$ rm ~/x.p12\n```\n\nThen you're done.";
const BOX: &str = "t1:sh:0:0";

fn printed(cmd: &str, cwd: &str) -> Option<(String, i32)> {
    Some((format!("ran {cmd} in {cwd}\n"), 0))
}

fn hangs(_: &str, _: &str) -> Option<(String, i32)> {
    None
}

/// The session open with one turn: a question and a reply holding a
/// shell block; its view in memory only, no map beside it.
fn replied(fake: &Arc<Fake>) -> Model {
    replied_keeping(fake, false)
}

/// The same, its runs kept on disk when keep.
fn replied_keeping(fake: &Arc<Fake>, keep: bool) -> Model {
    replied_as(fake, keep, false, REPLY)
}

/// The same in a session rush hosts, what's sent to it a Send to fake.
fn replied_hosted(fake: &Arc<Fake>) -> Model {
    let mut m = replied_as(fake, false, true, REPLY);
    assert!(conn(&mut m, KEY).hosted(), "the link is open");
    m
}

/// The reply as the agent asking for its block's output (```sh send),
/// in a session rush hosts when host.
fn asked(fake: &Arc<Fake>, host: bool) -> Model {
    let mut m = replied_as(fake, false, host, ASKED);
    assert_eq!(conn(&mut m, KEY).hosted(), host);
    m
}

fn replied_as(fake: &Arc<Fake>, keep: bool, host: bool, reply: &str) -> Model {
    shellbox::set_fake(Some(printed));
    shellbox::set_keep(keep);
    let kind = if host { "steer" } else { "plain" };
    if host {
        fake.host(KEY);
    }
    let mut m = open(agent(kind, State::Idle), fake, 120, 40);
    if host {
        // The link open first: it takes the conversation as its host has
        // it (nothing), and this turn goes in after.
        super::live::sync(&mut m);
    }
    crate::accounts::use_store(&mut m, rush_state::Store::default());
    crate::accounts::accounts(&mut m).read_only = true;
    core(&mut m).hide_map = true;
    let now = m.now;
    sess(&mut m).sent("how do I clean up?".into(), Vec::new(), now - 60_000);
    sess(&mut m).apply(
        &Event::Message(Message {
            role: "assistant".into(),
            id: "a1".into(),
            parts: vec![Part {
                kind: PartKind::Text,
                text: reply.into(),
                ..Part::default()
            }],
            ..Message::default()
        }),
        now - 59_000,
    );
    sess(&mut m).apply(
        &Event::TurnEnd(TurnEnd {
            reason: "done".into(),
            ..TurnEnd::default()
        }),
        now - 58_000,
    );
    m.session.as_mut().unwrap().read = true;
    let _ = screen(&mut m);
    m
}

fn shown(m: &mut Model) -> String {
    // Twice: what a frame's dock takes in shows on the next.
    let _ = screen(m);
    screen(m).join("\n")
}

/// Where needle is drawn: its 0-based (column, row), in cells.
fn cell_of(m: &mut Model, needle: &str) -> (usize, usize) {
    let rows = screen(m);
    for (y, r) in rows.iter().enumerate() {
        if let Some(i) = r.find(needle) {
            return (width(&r[..i]), y);
        }
    }
    panic!("{needle:?} isn't on screen:\n{}", rows.join("\n"));
}

fn click(m: &mut Model, x: usize, y: usize) {
    for kind in [MouseKind::Down(Button::Left), MouseKind::Up(Button::Left)] {
        m.mouse_event(&Mouse {
            kind,
            x: x as u16,
            y: y as u16,
            mods: KeyMods::NONE,
        });
    }
}

fn pick_the_box(m: &mut Model) {
    for _ in 0..6 {
        if m.session.as_ref().is_some_and(|v| v.sel == BOX) {
            return;
        }
        press(m, "up");
        let _ = screen(m);
    }
    panic!(
        "↑ never picked the box; picked {:?}:\n{}",
        m.session.as_ref().map(|v| v.sel.clone()),
        screen(m).join("\n")
    );
}

/// The block is drawn as a box with ▶ run and ⧉ copy; a click on ▶ run
/// runs it in the session's folder, and its output and exit show in the
/// box. Nothing goes to the agent.
#[test]
fn a_click_on_run_runs_the_block() {
    let fake = Fake::new();
    let mut m = replied(&fake);
    let s = shown(&mut m);
    assert!(s.contains("shell · /src/checkout"), "{s}");
    assert!(s.contains("▶ run  ◐ background  ✎ edit  ⧉ copy"), "{s}");
    assert!(s.contains("$ rm ~/x.p12"), "{s}");
    assert!(shellbox::ran().is_empty(), "nothing runs by itself");
    let (x, y) = cell_of(&mut m, "▶ run");
    click(&mut m, x + 1, y);
    assert_eq!(
        shellbox::ran(),
        [("rm ~/x.p12".to_string(), "/src/checkout".to_string())]
    );
    let s = shown(&mut m);
    assert!(s.contains("ran rm ~/x.p12 in /src/checkout"), "{s}");
    assert!(s.contains("✓ exit 0"), "{s}");
    assert!(s.contains("→ send"), "{s}");
    assert!(!s.contains("▶ run"), "{s}");
    assert!(fake.ops().is_empty(), "nothing went to the agent");
    assert!(conn(&mut m, KEY).input.is_empty());
}

/// A click on ⧉ copy copies the command as it runs, without the $.
#[test]
fn a_click_on_copy_copies_the_command() {
    let fake = Fake::new();
    let mut m = replied(&fake);
    let (x, y) = cell_of(&mut m, "⧉ copy");
    click(&mut m, x + 1, y);
    assert_eq!(m.pending_copy.as_deref(), Some("rm ~/x.p12"));
    assert!(shellbox::ran().is_empty());
}

/// Picked with ↑, c copies it and enter runs it; enter again opens all
/// it wrote; r runs it again; x clears it, the box as before.
#[test]
fn keys_on_the_picked_block() {
    let fake = Fake::new();
    let mut m = replied(&fake);
    pick_the_box(&mut m);
    let s = shown(&mut m);
    assert!(
        s.contains("enter runs it · b in the background · e edits it · c copies it"),
        "{s}"
    );
    press(&mut m, "c");
    assert_eq!(m.pending_copy.as_deref(), Some("rm ~/x.p12"));
    assert!(shellbox::ran().is_empty(), "c doesn't run it");
    assert!(conn(&mut m, KEY).input.is_empty(), "c isn't typed");
    press(&mut m, "enter");
    assert_eq!(shellbox::ran().len(), 1);
    assert!(shown(&mut m).contains("✓ exit 0"));
    press(&mut m, "enter");
    assert_eq!(shellbox::ran().len(), 1, "enter on a run one opens it");
    assert_eq!(
        m.session.as_ref().unwrap().o.open.get(BOX).copied(),
        Some(true)
    );
    press(&mut m, "r");
    assert_eq!(shellbox::ran().len(), 2, "r runs it again");
    press(&mut m, "x");
    assert!(shellbox::run_of(&mut m, KEY, BOX).is_none(), "x clears it");
    assert!(shown(&mut m).contains("▶ run"));
}

/// A run that goes on: its foot says so with ✕ stop; x stops it.
#[test]
fn x_stops_a_run() {
    let fake = Fake::new();
    let mut m = replied(&fake);
    shellbox::set_fake(Some(hangs));
    pick_the_box(&mut m);
    press(&mut m, "enter");
    let run = shellbox::run_of(&mut m, KEY, BOX).expect("it runs");
    assert!(run.running());
    let s = shown(&mut m);
    assert!(s.contains("✕ stop"), "{s}");
    press(&mut m, "x");
    let run = shellbox::run_of(&mut m, KEY, BOX).expect("kept");
    assert!(!run.running() && run.stopped);
    assert!(shown(&mut m).contains("✕ stopped"));
}

const SENT: &str = "I ran `rm ~/x.p12` (exit 0):\n```\nran rm ~/x.p12 in /src/checkout\n```";

/// What was sent to the agent, in order.
fn sends(fake: &Fake) -> Vec<String> {
    fake.ops()
        .into_iter()
        .filter_map(|o| match o {
            Op::Send { text, .. } => Some(text),
            _ => None,
        })
        .collect()
}

/// The finished box's foot: → send, ✎ draft, ≈ summary, ↻, ✕.
#[test]
fn a_finished_box_has_three_ways_to_send() {
    let fake = Fake::new();
    let mut m = replied(&fake);
    pick_the_box(&mut m);
    press(&mut m, "enter");
    let s = shown(&mut m);
    let foot = s
        .lines()
        .find(|l| l.contains("✓ exit 0"))
        .expect(&s)
        .to_string();
    assert!(foot.contains("→ send"), "{foot}");
    assert!(foot.contains("✎ draft"), "{foot}");
    assert!(foot.contains("≈ summary"), "{foot}");
    assert!(foot.contains('↻') && foot.contains('✕'), "{foot}");
    // Its keys are on the bottom row, once the flash saying how to send
    // it has gone.
    m.flash = None;
    let s = shown(&mut m);
    assert!(s.contains("send to agent"), "{s}");
    assert!(s.contains("summarise and send"), "{s}");
    assert!(s.contains("with my next message"), "{s}");
}

/// → send sends the command and its output to the agent at once, as a
/// message you typed; what you were typing stays in the box.
#[test]
fn send_sends_it_to_the_agent() {
    let fake = Fake::new();
    let mut m = replied_hosted(&fake);
    pick_the_box(&mut m);
    press(&mut m, "enter");
    let _ = fake.ops();
    conn(&mut m, KEY).input.set("half a thought");
    let (x, y) = cell_of(&mut m, "→ send");
    click(&mut m, x + 2, y);
    assert_eq!(sends(&fake), [SENT]);
    assert_eq!(conn(&mut m, KEY).input.string(), "half a thought");
    let run = shellbox::run_of(&mut m, KEY, BOX).unwrap();
    assert!(run.told && !run.sent);
    assert!(shown(&mut m).contains("✓ sent"));
}

/// → send leaves the message box as it was: a queued message being
/// edited there is neither saved over with the run nor let go of.
#[test]
fn send_leaves_a_queued_message_being_edited() {
    let fake = Fake::new();
    let mut m = replied_hosted(&fake);
    pick_the_box(&mut m);
    press(&mut m, "enter");
    let _ = fake.ops();
    {
        let c = conn(&mut m, KEY);
        c.input.set("the queued one, changed");
        (c.edit_q, c.edit_was) = (1, "the queued one".into());
    }
    let (x, y) = cell_of(&mut m, "→ send");
    click(&mut m, x + 2, y);
    let ops = fake.ops();
    assert!(
        !ops.iter().any(|o| matches!(o, Op::EditQueued { .. })),
        "{ops:?}"
    );
    let sent: Vec<&Op> = ops
        .iter()
        .filter(|o| matches!(o, Op::Send { .. }))
        .collect();
    assert!(
        matches!(sent.as_slice(), [Op::Send { text, .. }] if text == SENT),
        "{ops:?}"
    );
    let c = conn(&mut m, KEY);
    assert_eq!(c.input.string(), "the queued one, changed");
    assert_eq!((c.edit_q, c.edit_was.as_str()), (1, "the queued one"));
    assert!(shellbox::run_of(&mut m, KEY, BOX).unwrap().told);
}

/// s on the picked box sends it too.
#[test]
fn s_sends_it_to_the_agent() {
    let fake = Fake::new();
    let mut m = replied_hosted(&fake);
    pick_the_box(&mut m);
    press(&mut m, "enter");
    let _ = fake.ops();
    press(&mut m, "s");
    assert_eq!(sends(&fake), [SENT]);
    assert!(conn(&mut m, KEY).input.is_empty());
}

/// What a run of the block came to: what went to the agent, whether
/// the run was told, and whether → send is still there for you.
fn ran_it(m: &mut Model, fake: &Fake) -> (Vec<String>, bool, bool) {
    pick_the_box(m);
    let before = shellbox::ran().len();
    press(m, "enter");
    assert_eq!(shellbox::ran().len(), before + 1, "it ran");
    let told = shellbox::run_of(m, KEY, BOX).unwrap().told;
    let s = shown(m);
    assert_eq!(s.contains("✓ sent"), told, "{s}");
    (sends(fake), told, s.contains("→ send"))
}

fn printed_nothing(_: &str, _: &str) -> Option<(String, i32)> {
    Some((String::new(), 0))
}

fn printed_long(_: &str, _: &str) -> Option<(String, i32)> {
    Some(("a line\n".repeat(rush_convo::shellbox::AUTO_LINES + 1), 0))
}

/// A block the agent asked for the output of (```sh send) sends it by
/// itself as it ends, as → send would, empty output too, the box picked
/// still and what you were typing kept; a plain block's waits for you,
/// and says how to send it; so does one asked for that printed too
/// much, or with Settings holding it.
#[test]
fn only_what_the_agent_asked_for_sends_itself() {
    type Shell = fn(&str, &str) -> Option<(String, i32)>;
    // Its name, the reply, what the shell printed, whether Settings holds
    // it, what went to the agent, and what rush said.
    type Case = (
        &'static str,
        &'static str,
        Shell,
        bool,
        &'static [&'static str],
        &'static str,
    );
    const NO_OUTPUT: &str = "I ran `rm ~/x.p12` (exit 0):\n(no output)";
    const ASKED_SAID: &str = "sent to the agent, which asked for it";
    let cases: [Case; 5] = [
        ("asked", ASKED, printed, false, &[SENT], ASKED_SAID),
        (
            "asked, no output",
            ASKED,
            printed_nothing,
            false,
            &[NO_OUTPUT],
            ASKED_SAID,
        ),
        (
            "not asked",
            REPLY,
            printed,
            false,
            &[],
            "done · s sends it to the agent",
        ),
        (
            "asked, too long",
            ASKED,
            printed_long,
            false,
            &[],
            "its output is long · s sends its end, m a summary",
        ),
        (
            "asked, held",
            ASKED,
            printed,
            true,
            &[],
            "the agent asked for it · s sends it",
        ),
    ];
    for (name, reply, shell, hold, want, said) in cases {
        let fake = Fake::new();
        let mut m = replied_as(&fake, false, true, reply);
        shellbox::set_fake(Some(shell));
        crate::accounts::config_mut(&mut m).hold_asked_output = hold;
        let (got, told, button) = ran_it(&mut m, &fake);
        assert_eq!(got, want, "{name}");
        assert_eq!(told, !want.is_empty(), "{name}");
        assert_eq!(button, want.is_empty(), "{name}: → send there");
        assert_eq!(super::tests::flash(&m), said, "{name}");
        assert_eq!(m.session.as_ref().unwrap().sel, BOX, "{name}: picked");
        assert!(conn(&mut m, KEY).input.is_empty(), "{name}: the box");
    }
}

/// What's typed in the message box stays there as what the agent asked
/// for goes by itself.
#[test]
fn what_was_asked_for_leaves_your_message() {
    let fake = Fake::new();
    let mut m = asked(&fake, true);
    pick_the_box(&mut m);
    conn(&mut m, KEY).input.set("half a thought");
    let _ = fake.ops();
    // Clicked, as typing goes to the box.
    let (x, y) = cell_of(&mut m, "▶ run");
    click(&mut m, x + 1, y);
    assert_eq!(sends(&fake), [SENT]);
    assert_eq!(conn(&mut m, KEY).input.string(), "half a thought");
}

/// What the agent asked for goes once a box: run again (↻), or let go
/// of and run again, it waits for → send; and a run you edited isn't
/// what the agent asked for, so it waits too.
#[test]
fn what_was_asked_for_goes_once() {
    let fake = Fake::new();
    let mut m = asked(&fake, true);
    let (got, _, _) = ran_it(&mut m, &fake);
    assert_eq!(got, [SENT]);
    for (name, keys) in [("↻", &["r"][..]), ("✕ then ▶", &["x", "enter"][..])] {
        for k in keys {
            // ✕ lets go of the pick too.
            pick_the_box(&mut m);
            press(&mut m, k);
        }
        let run = shellbox::run_of(&mut m, KEY, BOX).expect(name);
        assert!(run.told_before && !run.told, "{name}: {run:?}");
        assert_eq!(sends(&fake), [SENT], "{name}: not sent again");
        assert!(shown(&mut m).contains("→ send"), "{name}");
    }
    // s still sends it.
    press(&mut m, "s");
    assert_eq!(sends(&fake), [SENT, SENT]);

    let fake = Fake::new();
    let mut m = asked(&fake, true);
    pick_the_box(&mut m);
    press(&mut m, "e");
    typed(&mut m, " -f");
    let _ = fake.ops();
    press(&mut m, "enter");
    assert!(shellbox::run_of(&mut m, KEY, BOX).unwrap().edited);
    assert!(sends(&fake).is_empty(), "an edited run waits");
    assert!(shown(&mut m).contains("→ send"));
}

/// While the agent works, what it asked for is queued plainly, whatever
/// enter's send mode: never guiding it nor stopping it to say it.
#[test]
fn what_was_asked_for_mid_turn_is_queued() {
    use super::sendmode::SendMode;
    for mode in [SendMode::Queue, SendMode::Guide, SendMode::Stop] {
        let fake = Fake::new();
        let mut m = asked(&fake, true);
        core(&mut m).send_modes.insert(KEY.into(), mode);
        let now = m.now;
        sess(&mut m).sent("and the other one?".into(), Vec::new(), now);
        assert!(m.session.as_ref().unwrap().sess.live().is_some());
        pick_the_box(&mut m);
        let _ = fake.ops();
        press(&mut m, "enter");
        let ops: Vec<Op> = fake
            .ops()
            .into_iter()
            .filter(|o| matches!(o, Op::Send { .. } | Op::Guide { .. }))
            .collect();
        assert!(
            matches!(ops.as_slice(), [Op::Send { text, now: false, .. }] if text == SENT),
            "{mode:?}: {ops:?}"
        );
    }
}

/// An agent rush isn't running now (one it doesn't host, or asleep)
/// isn't woken or resumed for what it asked for: it waits for → send.
#[test]
fn what_was_asked_for_never_wakes_the_agent() {
    for asleep in [false, true] {
        let fake = Fake::new();
        let mut m = asked(&fake, false);
        conn(&mut m, KEY).sleeping = asleep;
        let (got, told, button) = ran_it(&mut m, &fake);
        assert!(got.is_empty() && !told && button, "asleep {asleep}");
        assert!(fake.replies.lock().unwrap().is_empty(), "asleep {asleep}");
        assert!(fake.wakes.lock().unwrap().is_empty(), "asleep {asleep}");
        assert!(fake.resumed.lock().unwrap().is_empty(), "asleep {asleep}");
        assert!(!conn(&mut m, KEY).waking, "asleep {asleep}");
        assert_eq!(
            super::tests::flash(&m),
            "the agent asked for it · s sends it (it isn't running now)"
        );
    }
}

/// A run that ended while its session wasn't open, longer ago than
/// LATE, doesn't send itself as the session is seen again: it waits for
/// → send; one that ended a moment ago does.
#[test]
fn what_was_asked_for_long_ago_waits() {
    for (ago, sent) in [(shellbox::LATE + 1, false), (1_000, true)] {
        let fake = Fake::new();
        let mut m = asked(&fake, true);
        shellbox::set_fake(Some(hangs));
        pick_the_box(&mut m);
        press(&mut m, "enter");
        assert!(shellbox::run_of(&mut m, KEY, BOX).unwrap().running());
        let _ = fake.ops();
        let at = m.now - ago;
        let out = "ran rm ~/x.p12 in /src/checkout\n";
        shellbox::end_fake(&mut m, KEY, BOX, out, 0, at);
        let _ = shown(&mut m);
        let run = shellbox::run_of(&mut m, KEY, BOX).unwrap();
        assert!(!run.running(), "{ago}");
        assert_eq!(run.told, sent, "{ago}");
        let want: &[&str] = if sent { &[SENT] } else { &[] };
        assert_eq!(sends(&fake), want, "{ago}");
    }
}

/// ✎ draft (d) puts the command and its output in the message box, for
/// you to change and send; nothing is sent until you do.
#[test]
fn draft_fills_the_box() {
    let fake = Fake::new();
    let mut m = replied(&fake);
    pick_the_box(&mut m);
    press(&mut m, "enter");
    let (x, y) = cell_of(&mut m, "✎ draft");
    click(&mut m, x + 2, y);
    assert_eq!(conn(&mut m, KEY).input.string(), SENT);
    assert!(fake.ops().is_empty(), "nothing sent");
    assert!(fake.replies.lock().unwrap().is_empty());
    assert!(shown(&mut m).contains("✓ in"));
    // d does the same.
    let mut m = replied(&fake);
    pick_the_box(&mut m);
    press(&mut m, "enter");
    press(&mut m, "d");
    assert_eq!(conn(&mut m, KEY).input.string(), SENT);
    assert!(fake.ops().is_empty(), "nothing sent");
}

/// The quick model, answering the same each time and keeping what it was
/// asked.
struct Quick {
    answer: Result<String, String>,
    asked: Mutex<Vec<String>>,
}

impl Ask for Quick {
    fn models(&self, _: &Profile) -> (String, String) {
        ("quick".into(), "careful".into())
    }
    fn ask(&self, _: &Profile, c: &Call) -> (f64, Result<Vec<u8>, String>) {
        assert_eq!(c.model, "quick");
        self.asked.lock().unwrap().push(c.prompt.clone());
        (0.0, self.answer.clone().map(String::into_bytes))
    }
}

fn quick(m: &mut Model, answer: Result<&str, &str>) -> Arc<Quick> {
    let q = Arc::new(Quick {
        answer: answer.map(str::to_string).map_err(str::to_string),
        asked: Mutex::new(Vec::new()),
    });
    viewsuggest::use_asker(m, q.clone());
    q
}

/// ≈ summary (m): the quick model sums the run up, and its summary goes
/// to the agent at once under a line saying it's one.
#[test]
fn summary_sends_what_the_quick_model_made_of_it() {
    let fake = Fake::new();
    let mut m = replied_hosted(&fake);
    let q = quick(&mut m, Ok(r#"{"summary":"removed it; no errors"}"#));
    pick_the_box(&mut m);
    press(&mut m, "enter");
    let _ = fake.ops();
    press(&mut m, "m");
    let asked = q.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert!(
        asked[0].starts_with("This command was run `rm ~/x.p12` (exit 0):"),
        "{}",
        asked[0]
    );
    assert!(asked[0].contains("ran rm ~/x.p12 in /src/checkout"));
    assert_eq!(
        sends(&fake),
        ["A summary of a command I ran, `rm ~/x.p12` (exit 0):\nremoved it; no errors"]
    );
    let run = shellbox::run_of(&mut m, KEY, BOX).unwrap();
    assert!(run.told_summary && !run.summing && run.note.is_empty());
    assert!(shown(&mut m).contains("✓ summary"));
}

/// A summary that fails sends nothing: the box says why, and ≈ summary
/// is there to try again.
#[test]
fn a_failed_summary_sends_nothing() {
    let fake = Fake::new();
    let mut m = replied_hosted(&fake);
    quick(&mut m, Err("timed out"));
    pick_the_box(&mut m);
    press(&mut m, "enter");
    let _ = fake.ops();
    let (x, y) = cell_of(&mut m, "≈ summary");
    click(&mut m, x + 2, y);
    assert!(sends(&fake).is_empty(), "nothing sent");
    assert!(conn(&mut m, KEY).input.is_empty());
    let run = shellbox::run_of(&mut m, KEY, BOX).unwrap();
    assert!(!run.told && !run.summing, "{run:?}");
    assert_eq!(run.note, "couldn't sum it up: timed out");
    let s = shown(&mut m);
    assert!(s.contains("✗ couldn't sum it up: timed out"), "{s}");
    assert!(s.contains("≈ summary"), "{s}");
}

// ---- editing a block's commands before they run ----

/// ✎ edit (e) turns the box to an editor of its commands: what's typed
/// changes them, ⇧enter (ctrl+j) adds a line, enter runs them as
/// edited. The box shows and sends the edited commands, marked edited;
/// the agent's reply is as it was.
#[test]
fn edit_then_run_runs_the_edited_commands() {
    let fake = Fake::new();
    let mut m = replied(&fake);
    let (x, y) = cell_of(&mut m, "✎ edit");
    click(&mut m, x + 2, y);
    assert!(shellbox::editing(&mut m, KEY));
    let s = shown(&mut m);
    assert!(s.contains("shell · editing"), "{s}");
    assert!(s.contains("enter runs it"), "{s}");
    assert!(s.contains("esc as it was"), "{s}");
    typed(&mut m, " -f");
    press(&mut m, "ctrl+j");
    typed(&mut m, "ls");
    assert!(shellbox::ran().is_empty(), "nothing runs while it's edited");
    assert!(
        conn(&mut m, KEY).input.is_empty(),
        "nothing typed in the box"
    );
    let s = shown(&mut m);
    assert!(s.contains("$ rm ~/x.p12 -f"), "{s}");
    assert!(s.contains("$ ls"), "{s}");
    press(&mut m, "enter");
    assert!(!shellbox::editing(&mut m, KEY));
    assert_eq!(
        shellbox::ran(),
        [("rm ~/x.p12 -f\nls".to_string(), "/src/checkout".to_string())]
    );
    let run = shellbox::run_of(&mut m, KEY, BOX).unwrap();
    assert!(run.edited);
    let text = run.send_text();
    assert!(
        text.starts_with("I ran this (exit 0):\n```sh\nrm ~/x.p12 -f\nls\n```"),
        "{text}"
    );
    let s = shown(&mut m);
    assert!(s.contains("shell · edited"), "{s}");
    assert!(s.contains("✓ exit 0"), "{s}");
    assert!(s.contains("$ rm ~/x.p12 -f"), "{s}");
}

/// esc leaves the commands as they were: nothing runs, and enter then
/// runs the agent's.
#[test]
fn esc_keeps_the_commands_as_they_were() {
    let fake = Fake::new();
    let mut m = replied(&fake);
    pick_the_box(&mut m);
    press(&mut m, "e");
    assert!(shellbox::editing(&mut m, KEY));
    typed(&mut m, " -f");
    press(&mut m, "esc");
    assert!(!shellbox::editing(&mut m, KEY));
    assert!(shellbox::ran().is_empty());
    let s = shown(&mut m);
    assert!(!s.contains("editing"), "{s}");
    assert!(!s.contains("-f"), "{s}");
    press(&mut m, "enter");
    assert_eq!(
        shellbox::ran(),
        [("rm ~/x.p12".to_string(), "/src/checkout".to_string())]
    );
    assert!(!shellbox::run_of(&mut m, KEY, BOX).unwrap().edited);
}

/// ✎ edit on a finished box: enter runs it again as edited, and ↻ after
/// that runs the edited commands too.
#[test]
fn edit_on_a_finished_box_runs_it_again_edited() {
    let fake = Fake::new();
    let mut m = replied(&fake);
    pick_the_box(&mut m);
    press(&mut m, "enter");
    assert_eq!(shellbox::ran().len(), 1);
    press(&mut m, "e");
    assert!(shellbox::editing(&mut m, KEY));
    typed(&mut m, " -f");
    press(&mut m, "enter");
    let ran = shellbox::ran();
    assert_eq!(ran.len(), 2);
    assert_eq!(ran[1].0, "rm ~/x.p12 -f");
    assert!(shown(&mut m).contains("shell · edited"));
    press(&mut m, "r");
    assert_eq!(shellbox::ran()[2].0, "rm ~/x.p12 -f", "↻ keeps the edit");
}

/// `!` into the empty box turns it to running commands: its edge says
/// so; esc turns it back, and so does a backspace at its start.
#[test]
fn bang_mode_in_and_out() {
    let fake = Fake::new();
    let mut m = replied(&fake);
    typed(&mut m, "!");
    assert!(conn(&mut m, KEY).bang);
    assert!(conn(&mut m, KEY).input.is_empty(), "the ! isn't typed");
    let s = shown(&mut m);
    assert!(s.contains("! shell · /src/checkout"), "{s}");
    assert!(s.contains("enter runs · esc back"), "{s}");
    press(&mut m, "esc");
    assert!(!conn(&mut m, KEY).bang, "esc goes back");
    typed(&mut m, "!");
    typed(&mut m, "ls");
    press(&mut m, "backspace");
    press(&mut m, "backspace");
    assert!(conn(&mut m, KEY).bang, "still, with what's typed gone");
    press(&mut m, "backspace");
    assert!(
        !conn(&mut m, KEY).bang,
        "a backspace at its start goes back"
    );
    // ! with something typed is only a !.
    typed(&mut m, "hi!");
    assert!(!conn(&mut m, KEY).bang);
    assert_eq!(conn(&mut m, KEY).input.string(), "hi!");
}

/// enter runs what's typed after ! in the session's folder, drawn as a
/// box after the turn's reply; the box is back to messages, and nothing
/// went to the agent. Its ✎ draft fills the box as a block's.
#[test]
fn bang_enter_runs_it_here() {
    let fake = Fake::new();
    let mut m = replied(&fake);
    typed(&mut m, "!");
    typed(&mut m, "git status");
    press(&mut m, "enter");
    assert_eq!(
        shellbox::ran(),
        [("git status".to_string(), "/src/checkout".to_string())]
    );
    assert!(!conn(&mut m, KEY).bang);
    assert!(conn(&mut m, KEY).input.is_empty());
    let s = shown(&mut m);
    let reply = s.find("Then you're done.").expect(&s);
    let ran = s.find("$ git status").expect(&s);
    assert!(ran > reply, "after the reply:\n{s}");
    assert!(s.contains("ran git status in /src/checkout"), "{s}");
    assert!(fake.ops().is_empty(), "nothing went to the agent");
    let (x, y) = cell_of(&mut m, "✎ draft");
    click(&mut m, x + 2, y);
    assert!(
        conn(&mut m, KEY)
            .input
            .string()
            .starts_with("I ran `git status` (exit 0):"),
        "{}",
        conn(&mut m, KEY).input.string()
    );
    assert!(fake.ops().is_empty(), "still nothing sent");
}

/// What ran is there when the session is opened again: kept in rush's
/// folder, read back by the next model.
#[test]
fn runs_are_kept_for_the_session() {
    let home = tempfile::tempdir().unwrap();
    rush_state::set_thread_dir(Some(home.path().to_path_buf()));
    let fake = Fake::new();
    let mut m = replied_keeping(&fake, true);
    pick_the_box(&mut m);
    press(&mut m, "enter");
    assert!(shellbox::file_of(KEY).starts_with(home.path()));
    assert!(shellbox::file_of(KEY).exists(), "kept on disk");
    let mut again = replied_keeping(&fake, true);
    let s = shown(&mut again);
    assert!(s.contains("✓ exit 0"), "{s}");
    assert!(s.contains("ran rm ~/x.p12 in /src/checkout"), "{s}");
    rush_state::set_thread_dir(None);
}

/// `!` in a session that has had no turn yet: enter runs it, and its box
/// is the conversation, in place of "nothing yet".
#[test]
fn bang_in_a_session_with_no_turn() {
    shellbox::set_fake(Some(printed));
    shellbox::set_keep(false);
    let fake = Fake::new();
    let mut m = open(agent("plain", State::Idle), &fake, 120, 40);
    crate::accounts::use_store(&mut m, rush_state::Store::default());
    crate::accounts::accounts(&mut m).read_only = true;
    core(&mut m).hide_map = true;
    assert!(shown(&mut m).contains("nothing yet"));
    typed(&mut m, "!");
    assert!(conn(&mut m, KEY).bang);
    typed(&mut m, "git status");
    press(&mut m, "enter");
    assert_eq!(
        shellbox::ran(),
        [("git status".to_string(), "/src/checkout".to_string())]
    );
    let s = shown(&mut m);
    assert!(!s.contains("nothing yet"), "{s}");
    assert!(s.contains("$ git status"), "{s}");
    assert!(s.contains("ran git status in /src/checkout"), "{s}");
    assert!(s.contains("→ send"), "{s}");
    let r = m
        .session
        .as_ref()
        .unwrap()
        .o
        .shells
        .keys()
        .next()
        .cloned()
        .expect("kept");
    assert!(r.starts_with("t0:bang:"), "{r}");
    assert!(fake.ops().is_empty(), "nothing went to the agent");
}

/// Runs rush was closed on, read back as the session opens: one whose
/// process is still the same one runs on in its box with what it wrote
/// so far; one whose code was written is done with it; one with
/// neither ended while rush was closed. The records are written as rush
/// writes them; this test's own process stands in for the one still
/// running (and is never stopped).
#[test]
fn runs_rush_was_closed_on_are_picked_up() {
    let home = tempfile::tempdir().unwrap();
    rush_state::set_thread_dir(Some(home.path().to_path_buf()));
    let fake = Fake::new();
    let now = replied_keeping(&fake, false).now;
    let me = std::process::id() as i32;
    let my_start = shellbox::started_ms(me);
    let log = |r: &str, at: i64, text: &str| {
        let p = shellbox::log_of(KEY, r, at);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
        p.to_string_lossy().into_owned()
    };
    let (a, b, c) = (now - 30_000, now - 20_000, now - 10_000);
    let (ra, rb, rc) = (
        BOX.to_string(),
        format!("t1:bang:{b}"),
        format!("t1:bang:{c}"),
    );
    let done = log(&rb, b, "built\n");
    std::fs::write(shellbox::exit_of(std::path::Path::new(&done)), "4\n").unwrap();
    let mut runs = serde_json::Map::new();
    runs.insert(
        ra.clone(),
        serde_json::json!({
            "command": "rm ~/x.p12", "cwd": "/src/checkout", "start": a,
            "pid": me, "pid_start": my_start, "log": log(&ra, a, "removing…\n"),
        }),
    );
    runs.insert(
        rb.clone(),
        serde_json::json!({
            "command": "make", "cwd": "/src/checkout", "bang": true, "turn": 1,
            "after": 1, "start": b, "pid": me, "pid_start": my_start - 60_000,
            "log": done,
        }),
    );
    runs.insert(
        rc.clone(),
        serde_json::json!({
            "command": "sleep 100", "cwd": "/src/checkout", "bang": true, "turn": 1,
            "after": 1, "start": c, "pid": me, "pid_start": my_start - 60_000,
            "log": log(&rc, c, "zzz\n"),
        }),
    );
    let file = serde_json::json!({ "runs": runs });
    let path = shellbox::file_of(KEY);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();

    let mut m = replied_keeping(&fake, true);
    let s = shown(&mut m);
    let run = shellbox::run_of(&mut m, KEY, &ra).expect("read back");
    assert!(run.running(), "{run:?}");
    assert!(s.contains("removing…"), "{s}");
    assert!(s.contains("✕ stop"), "{s}");
    let run = shellbox::run_of(&mut m, KEY, &rb).expect("read back");
    assert_eq!((run.running(), run.exit), (false, Some(4)));
    assert!(s.contains("✗ exit 4"), "{s}");
    assert!(s.contains("built"), "{s}");
    let run = shellbox::run_of(&mut m, KEY, &rc).expect("read back");
    assert!(run.lost && !run.running(), "{run:?}");
    assert!(s.contains("ended while rush was closed"), "{s}");
    assert!(s.contains("zzz"), "{s}");
    drop(m);
    rush_state::set_thread_dir(None);
}

/// The foot's "+ with my next message" (a): nothing goes until you send a message,
/// then the run goes in front of your words, once.
#[test]
fn a_run_goes_with_your_next_message() {
    let fake = Fake::new();
    let mut m = replied_hosted(&fake);
    pick_the_box(&mut m);
    press(&mut m, "enter");
    let _ = fake.ops();
    press(&mut m, "a");
    assert!(shellbox::run_of(&mut m, KEY, BOX).unwrap().attached);
    assert!(shown(&mut m).contains("✓ with"), "the foot says it waits");
    assert!(sends(&fake).is_empty(), "nothing goes yet");
    if let Some(v) = m.session.as_mut() {
        v.sel.clear();
    }
    conn(&mut m, KEY).input.set("why is it there?");
    let _ = super::keys::send(&mut m, KEY, false);
    assert_eq!(sends(&fake), [format!("{SENT}\n\nwhy is it there?")]);
    let run = shellbox::run_of(&mut m, KEY, BOX).unwrap();
    assert!(run.told && !run.attached);
    // The next message goes alone.
    conn(&mut m, KEY).input.set("thanks");
    let _ = super::keys::send(&mut m, KEY, false);
    assert_eq!(sends(&fake).last().map(String::as_str), Some("thanks"));
}

/// ◐ background (b): the run is a row while it runs, w has it go to the
/// agent when it's done.
#[test]
fn a_background_run_sends_when_done() {
    let fake = Fake::new();
    let mut m = replied_hosted(&fake);
    shellbox::set_fake(Some(hangs));
    pick_the_box(&mut m);
    press(&mut m, "b");
    let run = shellbox::run_of(&mut m, KEY, BOX).expect("started");
    assert!(run.running() && run.background);
    let s = shown(&mut m);
    assert!(s.contains("◐ $ rm ~/x.p12"), "{s}");
    press(&mut m, "w");
    assert!(shellbox::run_of(&mut m, KEY, BOX).unwrap().send_done);
    assert!(shown(&mut m).contains("☑ send when done"));
}

/// To a Claude agent a run goes as Claude Code's own `!`; to any other,
/// as "I ran".
#[test]
fn a_claude_agent_gets_its_own_bang() {
    let fake = Fake::new();
    let mut m = replied(&fake);
    pick_the_box(&mut m);
    press(&mut m, "enter");
    let run = shellbox::run_of(&mut m, KEY, BOX).unwrap();
    assert_eq!(shellbox::out_text(&m, KEY, &run), SENT);
    if let Some(a) = m.agents.iter_mut().find(|a| a.key == KEY) {
        a.kind = rush_core::adapter::Kind::new("claude");
    }
    assert_eq!(
        shellbox::out_text(&m, KEY, &run),
        "<bash-input>rm ~/x.p12</bash-input>\n<bash-stdout>ran rm ~/x.p12 in /src/checkout</bash-stdout><bash-stderr></bash-stderr>"
    );
}

/// With commands in a terminal and passwords typed in their box, a run
/// whose terminal asks for one shows a masked field: what's typed is
/// dots, letters that are a box's keys are typed too, ⌫ rubs one out,
/// and enter gives it, with a new line, to the command; the field goes
/// once it no longer asks.
#[test]
fn a_password_is_typed_in_its_box() {
    let fake = Fake::new();
    let mut m = replied(&fake);
    shellbox::set_fake(Some(hangs));
    crate::accounts::config_mut(&mut m).shell_terminal = true;
    crate::accounts::config_mut(&mut m).shell_passwords = true;
    pick_the_box(&mut m);
    press(&mut m, "enter");
    assert!(
        shellbox::run_of(&mut m, KEY, BOX).unwrap().tty,
        "in a terminal"
    );
    assert!(!shown(&mut m).contains("password"));
    shellbox::ask_fake(&mut m, KEY, BOX, true);
    let s = shown(&mut m);
    assert!(s.contains("password"), "{s}");
    assert!(s.contains("enter gives it to the command"), "{s}");
    for k in ["x", "s", "r", "c", "space", "k", "p", "!"] {
        press(&mut m, k);
    }
    press(&mut m, "backspace");
    let s = shown(&mut m);
    assert!(s.contains("password •••••••"), "{s}");
    assert!(!s.contains("password ••••••••"), "{s}");
    let run = shellbox::run_of(&mut m, KEY, BOX).unwrap();
    assert!(run.running() && !run.stopped, "x, k and p were typed");
    assert!(m.pending_copy.is_none(), "c was typed");
    press(&mut m, "enter");
    assert_eq!(shellbox::typed(), ["xsrc kp\n"]);
    assert!(
        shown(&mut m).contains("password  "),
        "the field is empty again"
    );
    shellbox::ask_fake(&mut m, KEY, BOX, false);
    // The flash may still say it asked; the field is gone.
    let s = shown(&mut m);
    assert!(
        !s.contains("password  ") && !s.contains("enter gives it"),
        "{s}"
    );
    assert!(shellbox::run_of(&mut m, KEY, BOX).unwrap().running());
}

/// esc in the field wipes it and unpicks the box; ctrl+c stops the run.
#[test]
fn esc_and_ctrl_c_in_a_password_field() {
    let fake = Fake::new();
    let mut m = replied(&fake);
    shellbox::set_fake(Some(hangs));
    crate::accounts::config_mut(&mut m).shell_terminal = true;
    crate::accounts::config_mut(&mut m).shell_passwords = true;
    pick_the_box(&mut m);
    press(&mut m, "enter");
    shellbox::ask_fake(&mut m, KEY, BOX, true);
    let _ = shown(&mut m);
    press(&mut m, "a");
    press(&mut m, "esc");
    assert_eq!(shellbox::run_of(&mut m, KEY, BOX).unwrap().typed, 0);
    pick_the_box(&mut m);
    press(&mut m, "ctrl+c");
    let run = shellbox::run_of(&mut m, KEY, BOX).unwrap();
    assert!(!run.running() && run.stopped);
    assert!(shellbox::typed().is_empty(), "nothing was given");
}

/// Without "Passwords commands ask for" on, no field shows: rush says,
/// once, which row of Settings gives one.
#[test]
fn a_password_asked_for_without_the_setting() {
    let fake = Fake::new();
    let mut m = replied(&fake);
    shellbox::set_fake(Some(hangs));
    crate::accounts::config_mut(&mut m).shell_terminal = true;
    pick_the_box(&mut m);
    press(&mut m, "enter");
    shellbox::ask_fake(&mut m, KEY, BOX, true);
    let s = shown(&mut m);
    assert!(
        !s.contains("password •") && !s.contains("enter gives it"),
        "{s}"
    );
    assert!(
        super::tests::flash(&m).contains("\"Passwords commands ask for\""),
        "{}",
        super::tests::flash(&m)
    );
    press(&mut m, "x");
    assert!(
        shellbox::run_of(&mut m, KEY, BOX).unwrap().stopped,
        "x is a key"
    );
}

fn sudo_says(_: &str, _: &str) -> Option<(String, i32)> {
    Some((
        "sudo: a terminal is required to read the password; either use the -S option to read from standard input or configure an askpass helper\nsudo: a password is required\n".into(),
        1,
    ))
}

/// sudo saying it needs a terminal, in a run without one, has rush say
/// which row of Settings gives one: once while rush runs.
#[test]
fn sudo_without_a_terminal_says_which_row_once() {
    let fake = Fake::new();
    let mut m = replied(&fake);
    shellbox::set_fake(Some(sudo_says));
    pick_the_box(&mut m);
    press(&mut m, "enter");
    assert!(!shellbox::run_of(&mut m, KEY, BOX).unwrap().tty);
    let f = super::tests::flash(&m);
    assert!(
        f.contains("Settings › General › \"Commands you run\""),
        "{f}"
    );
    press(&mut m, "r");
    let f = super::tests::flash(&m);
    assert!(!f.contains("Commands you run"), "said once: {f}");
}

/// A command another machine's agent wrote is never run on this one: not
/// by its button, its key, or `!` in that conversation.
#[test]
fn another_machines_commands_never_run_here() {
    let fake = Arc::new(Fake::default());
    let mut m = replied(&fake);
    for a in &mut m.agents {
        a.peer = "studio".into();
    }
    shellbox::click(&mut m, KEY, &format!("rush:shell/run/{BOX}"));
    let said = m.flash.as_ref().unwrap().0.clone();
    assert!(said.contains("that's for studio"), "{said}");
    shellbox::start(&mut m, KEY, "t1:bang:1", "rm -rf x", Some((1, 0)));
    assert!(shellbox::run_of(&mut m, KEY, BOX).is_none());
    assert!(shellbox::run_of(&mut m, KEY, "t1:bang:1").is_none());
}

/// Nor once its row has left the list with the conversation still open:
/// its key says whose it is.
#[test]
fn nor_with_its_row_gone() {
    let mut m = replied(&Arc::new(Fake::default()));
    m.agents.clear();
    let key = "@studio/a:abcd1234";
    assert_eq!(m.peer_of(key).as_deref(), Some("studio"));
    assert_eq!(m.peer_of("default/a:abcd1234"), None);
    shellbox::start(&mut m, key, BOX, "rm -rf x", None);
    assert!(shellbox::run_of(&mut m, key, BOX).is_none());
    let said = m.flash.as_ref().unwrap().0.clone();
    assert!(said.contains("that's for studio"), "{said}");
}
