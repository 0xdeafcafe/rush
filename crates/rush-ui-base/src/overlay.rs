//! The one way the UI changes rush's state.json (the overlay: names, put
//! away, seen, hidden, moved). Go saves it on the UI thread, in order
//! (model.go SaveOverlay); here each change is queued in the order made
//! and written off the UI thread on top of state.json as it is, so two
//! quick changes never save the earlier value over the later one. As
//! config::save does for config.json.

use rush_fleet::Predicates;

use crate::frame::Out;
use crate::model::Model;

/// A change to state.json, waiting to be written; true when it changed
/// anything.
type Change = Box<dyn FnOnce(&mut rush_state::Overlay) -> bool + Send>;

/// The changes not yet written, in the order they were made, each with the
/// rush folder it's for (as config's are).
static WAITING: std::sync::Mutex<Vec<(std::path::PathBuf, Change)>> =
    std::sync::Mutex::new(Vec::new());

/// One writer of state.json at a time, from whichever thread.
static KEEPING: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn queue(f: Change) {
    WAITING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((rush_state::dir(), f));
}

/// Writes every change waiting, in the order they were made, on top of
/// state.json as it is: whichever thread gets here first writes them all,
/// so a later change never lands before an earlier one.
fn write_waiting() -> Result<(), String> {
    let _g = KEEPING.lock().unwrap_or_else(|e| e.into_inner());
    let here = rush_state::dir();
    let changes: Vec<(std::path::PathBuf, Change)> = WAITING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .extract_if(.., |c| c.0 == here)
        .collect();
    if changes.is_empty() {
        return Ok(()); // an earlier thread wrote this one with its own
    }
    // Under a lock rush serve takes too: the phone marks chats read and
    // puts them away in the same file.
    rush_state::store::change_overlay(|o| {
        let mut changed = false;
        for (_, f) in changes {
            changed |= f(o);
        }
        changed
    })
    .map_err(|e| e.to_string())
}

/// The chat you're reading: the one opened with the keys, and since when.
#[derive(Default)]
struct Reading {
    key: String,
    since: rush_core::time::Ms,
}

/// How long a chat is open before leaving it says you've read it: the
/// pointer crossing it opens it too.
const READ_AFTER: rush_core::time::Ms = 1_500;

/// Marks a finished chat seen once you've had it open and left it, for
/// another or for the list, so it's out of Finished: reading an answer is
/// enough, where Go wanted a reply. While it's still on screen beside the
/// list it isn't left. A question stays under Needs you until it's
/// answered. Runs as the list is grouped (Model::rebuild). Rust-only.
pub(crate) fn note_read(m: &mut Model) {
    let open = m.session.as_ref().map(|v| v.key.clone());
    let beside = m.pane.as_ref().map(|v| v.key.clone());
    let now = m.now;
    let r = m.kept::<Reading>();
    if open.as_deref().unwrap_or_default() == r.key || beside.as_ref() == Some(&r.key) {
        return;
    }
    let was = std::mem::replace(
        r,
        Reading {
            key: open.unwrap_or_default(),
            since: now,
        },
    );
    if was.key.is_empty() || now - was.since < READ_AFTER {
        return;
    }
    let Some(a) = m.agents.iter_mut().find(|a| a.key == was.key) else {
        return;
    };
    if !a.your_turn(now) {
        return;
    }
    a.seen = true; // out of Finished at once; the file says so from the next reading
    let key = was.key;
    save(
        m,
        move |o| {
            o.seen.insert(key, rush_state::Time::now());
            true
        },
        |_, _| Out::Idle,
    );
}

/// Changes state.json as f says (f says whether it changed anything),
/// queued in the order made and written off the UI thread; done hears
/// how the write went, on the UI thread.
pub fn save(
    m: &mut Model,
    f: impl FnOnce(&mut rush_state::Overlay) -> bool + Send + 'static,
    done: impl FnOnce(&mut Model, Result<(), String>) -> Out + Send + 'static,
) {
    queue(Box::new(f));
    m.later(write_waiting, done);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two changes made in quick succession land in the order made, even
    /// when the later one's writer gets there first: Go saves them in
    /// order on the UI thread (SaveOverlay).
    #[test]
    fn changes_land_in_the_order_made() {
        let name = |n: &'static str| {
            move |o: &mut rush_state::Overlay| {
                o.names.insert("overlay-order-test".into(), n.into());
                true
            }
        };
        queue(Box::new(name("first")));
        queue(Box::new(name("second")));
        // The second change's writer first: it writes both, in order.
        write_waiting().unwrap();
        write_waiting().unwrap();
        rush_state::flush().unwrap();
        let names = rush_state::Store::load().overlay.names;
        assert_eq!(
            names.get("overlay-order-test").map(String::as_str),
            Some("second")
        );
    }

    /// Changes from two threads at once both land: neither loads before
    /// the other saved and writes the old state.json back.
    #[test]
    fn changes_from_two_threads_both_land() {
        let hide = |k: &'static str| {
            std::thread::spawn(move || {
                queue(Box::new(move |o: &mut rush_state::Overlay| {
                    o.hidden.insert(k.into(), rush_state::Time::now());
                    true
                }));
                write_waiting()
            })
        };
        let (a, b) = (hide("overlay-two-a"), hide("overlay-two-b"));
        a.join().unwrap().unwrap();
        b.join().unwrap().unwrap();
        rush_state::flush().unwrap();
        let hidden = rush_state::Store::load().overlay.hidden;
        assert!(hidden.contains_key("overlay-two-a"), "{hidden:?}");
        assert!(hidden.contains_key("overlay-two-b"), "{hidden:?}");
    }

    /// A finished chat is read once it's been open a while and left; one
    /// only passed over, still beside the list, or asking you, isn't.
    #[test]
    fn a_finished_chat_is_read_when_you_leave_it() {
        use crate::session::{SessionView, Source};
        use rush_core::agent::{Agent, State};
        let row = |key: &str, state: State, at| {
            let mut a = Agent {
                key: key.into(),
                rush: true,
                pid: 7,
                ..Agent::default()
            };
            a.job.state = state;
            a.job.updated_at = at;
            a
        };
        let view = |k: &str| Some(SessionView::new(k.into(), Source::Hosted, 1));
        let t = rush_core::time::now();
        // Its state, how long it's open, whether it stays beside the list.
        for (name, state, open, beside, read) in [
            ("read", State::Done, 5_000, false, true),
            ("passed over", State::Done, 200, false, false),
            ("still beside the list", State::Done, 5_000, true, false),
            ("asks you", State::Blocked, 5_000, false, false),
        ] {
            let mut m = Model::bare("t", |_| {});
            let key = format!("overlay-read/{name}");
            m.agents = vec![row(&key, state, t - 60_000), row("other", State::Done, t)];
            m.now = t;
            m.session = view(&key);
            note_read(&mut m);
            assert!(!m.agents[0].seen, "{name}: while it's open");
            m.now = t + open;
            m.pane = if beside { m.session.take() } else { None };
            m.session = None;
            note_read(&mut m);
            assert_eq!(m.agents[0].seen, read, "{name}");
            rush_state::flush().unwrap();
            let kept = rush_state::Store::load().overlay.seen.contains_key(&key);
            assert_eq!(kept, read, "{name}: in state.json");
        }
    }

    /// Through the UI's way in: a rename then putting it away, made one
    /// after the other, both kept.
    #[test]
    fn save_keeps_both() {
        let mut m = Model::bare("t", |_| {});
        let key = "overlay-save-test";
        save(
            &mut m,
            move |o| {
                o.names.insert(key.into(), "renamed".into());
                true
            },
            |_, r| {
                r.unwrap();
                Out::Idle
            },
        );
        save(
            &mut m,
            move |o| {
                o.done.insert(key.into(), rush_state::Time::now());
                true
            },
            |_, r| {
                r.unwrap();
                Out::Idle
            },
        );
        rush_state::flush().unwrap();
        let o = rush_state::Store::load().overlay;
        assert_eq!(o.names.get(key).map(String::as_str), Some("renamed"));
        assert!(o.done.contains_key(key));
    }
}
