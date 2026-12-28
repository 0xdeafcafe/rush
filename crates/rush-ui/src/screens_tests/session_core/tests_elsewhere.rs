//! Opening a conversation from another machine (live.rs, Rust-only): it
//! opens on its last messages, at the bottom; the rest, which comes from
//! its start, is never drawn on its way and takes their place without
//! moving what's on screen; one cut short leaves them be.

use std::sync::Arc;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::Duration;

use rush_core::agent::State;
use rush_core::event::{Event, TurnEnd};
use rush_draw::{App, Canvas, Loop, Msg, Step};

use super::host::{Fake, Info, Said};
use super::tests::{KEY, NOW, agent, open, screen, sess};
use super::{conn, live};
use crate::model::Model;
use crate::session::Pos;
use crate::worker::Note;

/// Runs the model's loop until done says so.
fn run_until(m: &mut Model, lp: &Loop<Note>, done: impl Fn(&mut Model) -> bool) {
    struct Until<'a, F>(&'a mut Model, F);
    impl<F: Fn(&mut Model) -> bool> App<Note> for Until<'_, F> {
        fn update(&mut self, msg: Msg<Note>) -> Step {
            let s = self.0.update(msg);
            if (self.1)(self.0) { Step::Quit } else { s }
        }
        fn draw(&mut self, c: &mut Canvas) {
            self.0.draw(c);
        }
    }
    if done(m) {
        return;
    }
    // One that never comes about fails, rather than waiting for ever.
    let (over, wait) = channel::<()>();
    let tx = lp.sender();
    std::thread::spawn(move || {
        if wait.recv_timeout(Duration::from_secs(20)) == Err(RecvTimeoutError::Timeout) {
            tx.send(Note::Apply(Box::new(|_| panic!("it never came about"))));
        }
    });
    lp.run_with(&mut Until(m, done), |_| Ok(())).unwrap();
    drop(over);
}

/// Message i, said at its own time, and its turn over.
fn ask(i: i64) -> [Said; 3] {
    [
        Said::Stamp(NOW - 100_000 + i * 1000),
        Said::Sent {
            text: format!("ask number {i}."),
            images: Vec::new(),
            exchange: None,
        },
        Said::Event(Event::TurnEnd(TurnEnd::default())),
    ]
}

fn asks(of: std::ops::RangeInclusive<i64>) -> Vec<Said> {
    of.flat_map(ask).collect()
}

/// The host's info, telling one from another by its model.
fn info(model: &str) -> Said {
    Said::Info(Info {
        model: model.into(),
        ..Info::default()
    })
}

/// Forty messages on another machine, the last two of them at hand; the
/// rest come as they're sent.
fn elsewhere() -> (Model, Arc<Fake>, Loop<Note>, Sender<Vec<Said>>) {
    let fake = Fake::new();
    fake.host(KEY);
    let (tx, rx) = channel();
    *fake.more.lock().unwrap() = Some(rx);
    *fake.end.lock().unwrap() = Some(asks(39..=40));
    let mut a = agent("steer", State::Idle);
    a.peer = "box".into();
    let mut m = open(a, &fake, 120, 40);
    m.session.as_mut().unwrap().read = false;
    let lp: Loop<Note> = Loop::new();
    m.tx = Some(lp.sender());
    live::sync(&mut m);
    run_until(&mut m, &lp, |m| {
        sess(m).turns.len() == 2 && conn(m, KEY).hosted()
    });
    (m, fake, lp, tx)
}

#[test]
fn it_opens_at_the_bottom_and_the_rest_comes_unseen() {
    let (mut m, _fake, lp, tx) = elsewhere();
    let v = m.session.as_ref().unwrap();
    assert!(v.read && v.pos == Pos::End);
    assert!(v.sess.partial, "there's more than it shows");
    let f = screen(&mut m).join("\n");
    assert!(f.contains("ask number 40."), "{f}");

    // Most of it comes, from the start: what the host is shows at once,
    // the conversation not until it's all in.
    let mut some = vec![info("halfway")];
    some.extend(asks(1..=30));
    tx.send(some).unwrap();
    run_until(&mut m, &lp, |m| conn(m, KEY).info.model == "halfway");
    assert_eq!(sess(&mut m).turns.len(), 2);
    let f = screen(&mut m).join("\n");
    assert!(f.contains("ask number 40."), "{f}");
    assert!(!f.contains("ask number 30."), "{f}");

    // Scrolled to the first it shows, it stays on it.
    m.session.as_mut().unwrap().pos = Pos::At { n: 1, off: 0 };
    let mut rest = asks(31..=40);
    rest.push(Said::Ready);
    tx.send(rest).unwrap();
    run_until(&mut m, &lp, |m| sess(m).turns.len() > 2);
    let v = m.session.as_ref().unwrap();
    assert_eq!(v.sess.turns.len(), 40);
    assert!(!v.sess.partial);
    assert!(v.pos == Pos::At { n: 39, off: 0 });

    // From then on it's live.
    tx.send(asks(41..=41)).unwrap();
    run_until(&mut m, &lp, |m| sess(m).turns.len() == 41);
}

/// A rush from before Ready was said, as while one updates: the info that
/// ends the host's replay says it's all in.
#[test]
fn an_older_rush_ends_it_with_the_info() {
    let (mut m, _fake, lp, tx) = elsewhere();
    let mut all = vec![info("first")];
    all.extend(asks(1..=40));
    all.push(info("last"));
    tx.send(all).unwrap();
    run_until(&mut m, &lp, |m| sess(m).turns.len() == 40);
    assert_eq!(m.session.as_ref().unwrap().pos, Pos::End);
}

/// The connection goes part way: the last messages stay, not the first.
#[test]
fn one_cut_short_leaves_the_end_on_screen() {
    let (mut m, fake, lp, tx) = elsewhere();
    *fake.down.lock().unwrap() = true;
    tx.send(asks(1..=5)).unwrap();
    drop(tx);
    run_until(&mut m, &lp, |m| !conn(m, KEY).hosted());
    assert_eq!(sess(&mut m).turns.len(), 2);
    let f = screen(&mut m).join("\n");
    assert!(f.contains("ask number 40."), "{f}");
    assert!(!f.contains("ask number 5."), "{f}");
}
