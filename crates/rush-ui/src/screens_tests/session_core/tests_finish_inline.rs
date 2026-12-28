//! rush-ui-session-core's finish.rs tests: they make a whole UI model.

use super::finish::*;
use crate::model::Model;
use rush_core::agent::{Agent, State};

fn finished(m: &mut Model) -> usize {
    m.kept::<Finish>()
        .events
        .iter()
        .filter(|e| e.what == "finished")
        .count()
}

fn read(m: &mut Model, a: &Agent) {
    m.agents = vec![a.clone()];
    on_fleet(m);
}

// finishnote_test.go: a turn that ends with agents still running in
// the background hasn't finished; it's noted finished once they're
// done, not when the turn ends.
#[test]
fn finished_waits_for_background_work() {
    let mut m = crate::new_model("test");
    m.clock = Some(1_790_000_000_000);
    let mut a = Agent {
        key: "k".into(),
        display_name: "porter".into(),
        pid: std::process::id() as i32,
        ..Agent::default()
    };
    a.job.state = State::Working;
    read(&mut m, &a); // the first read only learns what's there
    read(&mut m, &a);
    a.job.state = State::Done;
    a.job.in_flight = 1;
    a.job.background = vec!["task\0port the next round".into()];
    read(&mut m, &a);
    assert_eq!(
        finished(&mut m),
        0,
        "noted finished while its workflow runs"
    );
    a.job.in_flight = 0;
    a.job.background.clear();
    read(&mut m, &a);
    assert_eq!(finished(&mut m), 1, "noted once its workflow ended");
    assert_eq!(m.kept::<Finish>().fx.kind, Fx::Done, "and clanker reacted");
}

fn fx(m: &mut Model) -> Fx {
    m.kept::<Finish>().fx.kind
}

/// Clanker reacts to an ask, to one you kept waiting moving on (busy
/// with what it left running counts as working), and to one finishing
/// (model.go:1975-1986).
#[test]
fn clanker_reacts() {
    let mut m = crate::new_model("test");
    m.clock = Some(1_790_000_000_000);
    let mut a = Agent {
        key: "k".into(),
        display_name: "porter".into(),
        pid: std::process::id() as i32,
        ..Agent::default()
    };
    a.job.state = State::Working;
    read(&mut m, &a);
    read(&mut m, &a);
    assert_eq!(fx(&mut m), Fx::None, "nothing happened");
    a.job.state = State::Blocked;
    a.job.needs = "allow Bash?".into();
    read(&mut m, &a);
    assert_eq!(fx(&mut m), Fx::Ask);
    // Answered: a weaker reaction doesn't take over a stronger one
    // running, so let the ask run out first.
    while fx_tick(&mut m.kept::<Finish>().fx) {}
    a.job.state = State::Done;
    a.job.needs.clear();
    a.job.in_flight = 1; // busy: it reads as working
    a.job.background = vec!["task\0port the next round".into()];
    read(&mut m, &a);
    assert_eq!(fx(&mut m), Fx::Answered);
    a.job.in_flight = 0;
    a.job.background.clear();
    read(&mut m, &a);
    assert_eq!(fx(&mut m), Fx::Answered, "done is weaker than answered");
}

/// A stronger reaction takes over a weaker one, never the other way;
/// each runs its frames and ends (react, onFXTick).
#[test]
fn reactions_by_strength() {
    let mut r = Reaction::default();
    react(&mut r, Fx::Done);
    react(&mut r, Fx::Error);
    assert_eq!(r.kind, Fx::Error);
    react(&mut r, Fx::Ask);
    assert_eq!(r.kind, Fx::Error, "an ask doesn't take over an error");
    let mut n = 1;
    while fx_tick(&mut r) {
        n += 1;
    }
    assert_eq!(n, Fx::Error.frames());
    assert_eq!(r, Reaction::default());
    react(&mut r, Fx::Ask);
    assert_eq!(r.kind, Fx::Ask, "anything once it's over");
}

fn told(m: &mut Model) -> Vec<(String, String)> {
    std::mem::take(&mut m.kept::<Finish>().told)
}

fn working_agent() -> Agent {
    let mut a = Agent {
        key: "k".into(),
        display_name: "porter".into(),
        pid: std::process::id() as i32,
        ..Agent::default()
    };
    a.job.state = State::Working;
    a
}

/// One that starts waiting on you is a notification, once for the same
/// decisions; not while you're looking at it, nor in a quiet rush or
/// one that follows another (model.go:1990-2001).
#[test]
fn needs_you_notifies() {
    let mut m = crate::new_model("test");
    m.clock = Some(1_790_000_000_000);
    let mut a = working_agent();
    read(&mut m, &a);
    read(&mut m, &a);
    a.job.state = State::Blocked;
    a.job.needs = "allow Bash?".into();
    a.decisions_key = "d1".into();
    read(&mut m, &a);
    assert_eq!(
        told(&mut m),
        [("porter needs you".to_string(), "allow Bash?".to_string())]
    );
    // Answered, then the same decisions asked again: said already.
    a.job.state = State::Working;
    read(&mut m, &a);
    a.job.state = State::Blocked;
    read(&mut m, &a);
    assert!(told(&mut m).is_empty(), "the same decisions twice");
    // Following another rush: it notifies.
    a.job.state = State::Working;
    a.decisions_key.clear();
    read(&mut m, &a);
    m.follows = true;
    a.job.state = State::Blocked;
    read(&mut m, &a);
    assert!(told(&mut m).is_empty(), "a follower is quiet");
}

/// A stall is said once, and is a notification (model.go:2004-2011).
#[test]
fn a_stall_notifies() {
    let mut m = crate::new_model("test");
    let now = 1_790_000_000_000;
    m.clock = Some(now);
    let mut a = working_agent();
    read(&mut m, &a);
    a.stalled = now - 5 * 60_000;
    read(&mut m, &a);
    assert_eq!(
        told(&mut m),
        [(
            "porter stalled".to_string(),
            "nothing from the model for 5m and no step running · it keeps waiting until you stop it or send it something".to_string()
        )]
    );
    read(&mut m, &a);
    assert!(told(&mut m).is_empty(), "once a stall");
}

/// A usage limit rush moves a session on from by itself is noted
/// quietly, not as an error: here another login has room
/// (limitHandled, model.go:1963-1969).
#[test]
fn a_handled_limit_is_noted_quietly() {
    let mut m = crate::new_model("test");
    let now = 1_790_000_000_000;
    m.clock = Some(now);
    let login = |current: bool| crate::accounts::LoginView {
        current,
        quota: rush_core::usage::Quota {
            fetched_at: now,
            ..Default::default()
        },
        ..Default::default()
    };
    crate::accounts::accounts(&mut m).logins = vec![login(true), login(false)];
    let mut a = working_agent();
    a.rush = true;
    a.kind = rush_state::LOGINS_KIND.into();
    read(&mut m, &a);
    read(&mut m, &a);
    a.job.state = State::Blocked;
    a.job.detail = "usage limit · resets 5pm".into();
    read(&mut m, &a);
    let f = m.kept::<Finish>();
    let last = f.events.last().expect("noted");
    assert_eq!(
        (last.glyph.as_str(), last.what.as_str()),
        ("↻", "usage limit · rush moves it on")
    );
    assert_ne!(f.fx.kind, Fx::Error, "nothing went wrong");
    // A rush that waits at a limit says it stopped.
    assert!(!limit_handled(
        &m,
        &Agent {
            rush: false,
            ..a.clone()
        }
    ));
}

fn stopped(name: &str, kind: &str, text: &str) -> Agent {
    let mut a = working_agent();
    a.key = name.into();
    a.display_name = name.into();
    a.pid = 0;
    a.job.state = State::Done;
    a.spend.halt = Some(rush_core::agent::Halt {
        kind: kind.into(),
        text: text.into(),
        at: 1_790_000_000_000,
    });
    a
}

/// Reads the list with each of `now` in place of the agent of its name.
fn change(m: &mut Model, now: &[Agent]) {
    for a in now {
        *m.agents.iter_mut().find(|b| b.key == a.key).unwrap() = a.clone();
    }
    on_fleet(m);
}

fn at_work(names: &[&str]) -> Model {
    let mut m = crate::new_model("test");
    m.clock = Some(1_790_000_000_000);
    m.agents = names
        .iter()
        .map(|n| {
            let mut a = stopped(n, "", "");
            a.spend.halt = None;
            a.job.state = State::Working;
            a
        })
        .collect();
    on_fleet(&mut m);
    m
}

fn later(m: &mut Model, secs: i64) {
    *m.clock.as_mut().unwrap() += secs * 1000;
    say_stops(m);
}

fn said(title: &str, body: &str) -> (String, String) {
    (title.into(), body.into())
}

const REFUSED: (&str, &str) = ("authentication_failed", "Claude refused your subscription");

/// Agents one account problem stops, seconds apart, are one notification;
/// more it stops soon after are only noted in the feed.
#[test]
fn one_problem_is_said_once() {
    let mut m = at_work(&["a", "b", "c", "d"]);
    let stop = |n| stopped(n, REFUSED.0, REFUSED.1);
    change(&mut m, &[stop("a")]);
    assert!(stops_wait(&m));
    later(&mut m, 4);
    change(&mut m, &[stop("b")]);
    later(&mut m, 27);
    change(&mut m, &[stop("c")]);
    assert!(told(&mut m).is_empty(), "others are waited for");
    later(&mut m, 15);
    assert_eq!(told(&mut m), [said("3 agents stopped", REFUSED.1)]);
    assert!(!stops_wait(&m), "nothing left to wake for");
    later(&mut m, 400);
    change(&mut m, &[stop("d")]);
    later(&mut m, 60);
    assert!(told(&mut m).is_empty(), "the same problem, said already");
    let noted = m.kept::<Finish>().events.iter();
    assert_eq!(noted.filter(|e| e.glyph == "✗").count(), 4);
}

/// Different problems each get their own, and an agent's own error is
/// said at once under its name.
#[test]
fn different_problems_are_said_apart() {
    let mut m = at_work(&["a", "b", "c", "d"]);
    change(
        &mut m,
        &[
            stopped("a", REFUSED.0, REFUSED.1),
            stopped("b", "billing_error", "Your credit ran out"),
            stopped("c", "model_not_found", "No such model"),
            stopped("d", "model_not_found", "No such model"),
        ],
    );
    assert_eq!(
        told(&mut m),
        [
            said("c stopped", "No such model"),
            said("d stopped", "No such model")
        ]
    );
    later(&mut m, 45);
    let mut two = told(&mut m);
    two.sort();
    assert_eq!(
        two,
        [
            said("a stopped", REFUSED.1),
            said("b stopped", "Your credit ran out")
        ]
    );
}

/// One going again before it's said isn't counted, and a problem that
/// comes back after its account worked again is news.
#[test]
fn a_problem_over_is_forgotten() {
    let mut m = at_work(&["a", "b"]);
    let going = m.agents.clone();
    let stop = |n| stopped(n, REFUSED.0, REFUSED.1);
    change(&mut m, &[stop("a"), stop("b")]);
    change(&mut m, &going[..1]);
    later(&mut m, 45);
    assert_eq!(told(&mut m), [said("b stopped", REFUSED.1)]);
    change(&mut m, &going);
    let mut done = going[1].clone();
    done.job.state = State::Done;
    change(&mut m, &[done]);
    change(&mut m, &[stop("a")]);
    later(&mut m, 45);
    assert_eq!(told(&mut m), [said("a stopped", REFUSED.1)]);
}
