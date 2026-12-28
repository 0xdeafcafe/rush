//! The Session's keys: typing in its box, sending (enter, now, the ways
//! it sends while it works), stopping a turn, the queue, and the paste and
//! clicks that land in the box. After Go's internal/ui/rushmode.go
//! (paneKey :3792, the box's parts of it; answerHost :4424, sendPane
//! :4440, sendOffline :5001, moveToRushWith :5218), localqueue.go (reply
//! :63), sending.go (sendingVia :150, sendFailed :162), hosted.go
//! (canInterrupt :196, stopTurn :202), stash.go (wipeBox :173, keepSent
//! :199, boxVert :225) and sessionviews.go (endQueueEdit :349). Plugins
//! asked first (sendPane :4627, :4637) is plugin_ui::intercept.
//!
//! The rest of paneKey (a picked row's keys, views, subagents, cards'
//! own keys, rewind and fork, the stash, slash commands) is the session
//! views', cards' and command bar's.

use rush_core::adapter::Feature;
use rush_core::agent::Agent;
use rush_draw::{Button, MouseKind};

use super::host::{Op, SendErr, hosts};
use super::queue::{self, queue_of, with_images};
use super::sendmode::{self, SendMode};
use super::{agent, busy, conn, core, open_key, where_};
use crate::frame::editor::{clean_paste, extract_images, look_disk};
use crate::frame::inputbox::rune_w;
use crate::frame::{Mouse, Out, Press};
use crate::model::Model;
use crate::session::Pos;
use rush_ui_plugin_ui::{hooks, intercept};

/// Whether the Session showing has the keys: no box over it, no place.
fn showing(m: &Model) -> bool {
    m.session.is_some() && m.confirm.is_none() && m.sheet.is_none() && !m.on_place()
}

/// The conversation's pick ("" for none).
fn sel(m: &Model) -> String {
    m.session
        .as_ref()
        .map(|v| v.sel.clone())
        .unwrap_or_default()
}

fn set_sel(m: &mut Model, s: String) {
    if let Some(v) = m.session.as_mut() {
        v.sel = s;
    }
}

/// esc twice within a second with nothing typed asks whether to close the
/// agent (askClose): it hides, stops, restarts, switches or deletes it.
/// Each esc that meets the empty box arms it, whatever else it does (drop
/// dragged-over text, close a watched run, stop the turn, go back), so it
/// goes before every other Session key; one that drops a picked row
/// doesn't (rushmode.go:4033-4036, :4145-4152).
pub fn esc_twice(m: &mut Model, k: &Press) -> Out {
    if k.s != "esc" || !showing(m) {
        return Out::Pass;
    }
    let Some(key) = open_key(m) else {
        return Out::Pass;
    };
    let now = m.now;
    let c = conn(m, &key);
    if !c.input.is_empty() || c.edit_q > 0 {
        return Out::Pass;
    }
    // A picked row is dropped; a run open is closed (subview::key_first).
    if !sel(m).is_empty() || super::openrun::is_open(m, &key) {
        core(m).esc_at = 0;
        return Out::Pass;
    }
    let co = core(m);
    if co.esc_key == key && co.esc_at != 0 && now - co.esc_at < 1000 {
        co.esc_at = 0;
        let a = agent(m, &key).cloned();
        return rush_ui_cmdbar::stops::ask_close(m, a);
    }
    // Hosted alone, esc on the empty box takes the keys off it, and esc
    // again there only stops a running turn (hosted.rs away_key): it's
    // enter, giving the box the keys back, then esc that asks.
    let co = core(m);
    co.esc_at = now;
    co.esc_key = key;
    Out::Pass
}

/// A key in the open Session, before the conversation's own (paneKey):
/// Pass leaves it to them.
pub fn key(m: &mut Model, k: &Press) -> Out {
    let Some(key) = open_key(m) else {
        return Out::Pass;
    };
    let s = k.s.as_str();
    // ↑↓ through what's stacked on the box, in the order it's drawn.
    let o = stack_nav(m, &key, s);
    if o.used() {
        return o;
    }
    // The task row's head on the box, picked: its own keys.
    let o = tasks_keys(m, &key, s);
    if o.used() {
        return o;
    }
    let picked = sel(m);
    let empty = conn(m, &key).input.is_empty();
    // A picked queued message takes plain keys.
    let o = queue::key(m, &key, s);
    if o.used() {
        return o;
    }
    // o on a picked step asks what to do with its file, as a click on it
    // (rushmode.go:4126).
    if s == "o"
        && empty
        && !picked.is_empty()
        && let Some(u) = super::conversation::picked_link(m)
        && rush_ui_cmdbar::linkmenu::open_link_menu(m, &u)
    {
        return Out::Draw;
    }
    // v on a picked step shows its output another way (text, pretty); w
    // keeps each line of it to one row, or wraps it again
    // (rushmode.go:4101-4117).
    if (s == "v" || s == "w")
        && empty
        && picked.contains(":s:")
        && let Some(v) = m.session.as_mut()
    {
        if s == "w" {
            let k = rush_convo::render::no_wrap_ref(&picked);
            let on = v.o.open.get(&k).copied().unwrap_or(false);
            v.o.open.insert(k, !on);
            v.o.open.insert(picked, true);
            return Out::Draw;
        }
        let cur = v.o.view.get(&picked).cloned().unwrap_or_default();
        let next = rush_convo::render::next_view(&v.sess, &picked, &cur);
        if !next.is_empty() {
            v.o.view.insert(picked.clone(), next);
            v.o.open.insert(picked, true);
            return Out::Draw;
        }
    }
    if s == "?" && empty {
        return Out::Pass; // the keys' help
    }
    if !picked.is_empty() && s == "ctrl+enter" {
        let rk = super::row_key(m);
        m.flash(&format!(
            "{rk} opens or closes the row · esc returns to your message"
        ));
        return Out::Draw;
    }
    if !picked.is_empty() && s == "esc" {
        return Out::Pass; // the first esc drops the pick
    }
    if s == "esc" && conn(m, &key).edit_q > 0 {
        conn(m, &key).input.clear();
        end_queue_edit(m, &key);
        return Out::Draw;
    }
    let o = answer_key(m, &key, s, empty && picked.is_empty());
    if o.used() {
        return o;
    }
    // Emeritus: a retired session's box is read-only, enter opening its
    // successor; alt+o opens the session this one took over from.
    if picked.is_empty() {
        let o = super::emeritus::key(m, k);
        if o.used() {
            return o;
        }
    }
    // → with nothing typed, or the cursor at the end of what is, opens
    // the picked row. It never changes pane (Rust-only, as the column
    // beside the conversation is: tab goes there).
    if s == "right" && (empty || conn(m, &key).input.pos >= conn(m, &key).input.text.len()) {
        let o = arrow_right(m, &key, empty, !picked.is_empty());
        if o.used() {
            return o;
        }
    }
    match s {
        "esc" => {
            // Something picked in the box (an image, a run of words): esc
            // lets go of it first, and only the next clears the box. Go
            // cleared at once, the picked image with all the rest.
            let c = conn(m, &key);
            if c.input.selection().is_some() {
                c.input.anchor = None;
                return Out::Draw;
            }
            if !empty {
                wipe_box(m, &key);
                return Out::Draw;
            }
            if can_interrupt(m, &key) {
                stop_turn(m, &key);
                return Out::Draw;
            }
            return Out::Pass; // back to the list
        }
        "ctrl+c" => {
            if conn(m, &key).input.selection().is_none() {
                if empty {
                    return Out::Pass;
                }
                wipe_box(m, &key);
                return Out::Draw;
            }
            // A selection: the editor copies it.
        }
        "enter" | "space" | "right" if !picked.is_empty() => return Out::Pass,
        "enter" => {
            if empty {
                return Out::Idle;
            }
            return send(m, &key, false);
        }
        "ctrl+t" => {
            cycle_mode(m, &key);
            return Out::Draw;
        }
        // Done with this agent: put away in Earlier, its idle process
        // stopped (rushmode.go:4370).
        "ctrl+d" | "alt+d" => {
            let a = agent(m, &key).cloned();
            return rush_ui_cmdbar::stops::mark_done(m, a);
        }
        // The agent that has waited longest for you, picked in the list
        // (rushmode.go:4444, keys.go:595 nextNeedingYou).
        "ctrl+n" => return next_needing_you(m),
        // The stash: set what's typed aside or bring it back, and what was
        // set aside, sent, cleared and replaced (rushmode.go:4337-4340).
        "ctrl+p" => return rush_ui_list_extras::stash::command(m, "stash"),
        "ctrl+r" => return rush_ui_list_extras::stash::command(m, "history"),
        // Gone for good: stopped with all it set going (rushmode.go:4440).
        "ctrl+x" => {
            // Waiting to try again after a provider's error: it gives
            // that up, and the session stays (Rust-only).
            let live = m.session.as_ref().is_some_and(|v| v.sess.live().is_some());
            let c = conn(m, &key);
            if !live && c.hosted() && c.info.retry.as_ref().is_some_and(|r| !r.gave_up) {
                queue::run(m, &key, Op::Interrupt);
                m.flash("it won't try again by itself · your next message carries it on");
                return Out::Draw;
            }
            let a = agent(m, &key).cloned();
            return rush_ui_cmdbar::stops::dismiss(m, a);
        }
        "ctrl+enter" => {
            if !empty {
                return send(m, &key, true);
            }
            if !queue_of(m, &key).items.is_empty() {
                queue::send_now(m, &key, "");
                return Out::Draw;
            }
            return Out::Idle;
        }
        "up" | "down" => {
            if empty || !picked.is_empty() {
                return Out::Pass; // the conversation's rows
            }
            // ↑ on the box's first line leaves it for the conversation;
            // below that it moves the cursor up.
            if s == "up" && on_first_row(m, &key) && leave_box(m, &key) {
                return Out::Draw;
            }
            box_vert(m, &key, if s == "up" { -1 } else { 1 }, false);
            return Out::Draw;
        }
        "shift+up" | "shift+down" if !empty => {
            box_vert(m, &key, if s == "shift+up" { -1 } else { 1 }, true);
            return Out::Draw;
        }
        "alt+h" => {
            conn(m, &key).edit_held = false; // yours now, not the edit's
            queue::hold_key(m, &key);
            return Out::Draw;
        }
        "left" => {
            if !picked.is_empty() && !empty {
                set_sel(m, String::new());
                return Out::Draw;
            }
            // ← pushed into the start of what's typed, a third time within
            // a second, asks to go back to the list; a fourth says yes
            // (rushmode.go:4346, edgepush.go:8).
            if !empty
                && conn(m, &key).input.pos == 0
                && !(m.ext.calls.hosted_alone())(m)
                && m.edge.push("pane-left", std::time::Instant::now())
            {
                let mut q = crate::frame::confirm::Confirm::new("Back to the list?", |m| {
                    m.close();
                    super::live::sync(m);
                    Out::Draw
                })
                .detail("what's typed stays in this session's box");
                q.again = "left".into();
                m.ask(q);
                return Out::Draw;
            }
            if empty {
                // ← goes back a stage at a time: it shuts what's open
                // round the picked row (a step, a group of steps, a turn),
                // then, with nothing open, off the row to the box, then
                // from the box to the list (leavePane). esc is the
                // agent's (it interrupts), so ← is the way back.
                if !picked.is_empty() {
                    let rows = conn(m, &key).vs.rows.max(1);
                    let shut = m.session.as_mut().is_some_and(|v| v.fold_in(rows));
                    if !shut {
                        set_sel(m, String::new());
                    }
                } else if !(m.ext.calls.hosted_alone())(m) {
                    to_list(m);
                }
                return Out::Draw;
            }
        }
        "pgup" | "pgdown" | "ctrl+o" => return Out::Pass,
        // tab and } go on to the next pane, { back to the one before:
        // the list, the conversation, the column beside it (Rust-only:
        // → went into the column and ← came back). With no column they
        // go back to the list, as they came (switchFocus). tab completes
        // a / command being typed.
        "{" if empty => {
            to_list(m);
            return Out::Draw;
        }
        "}" if empty => {
            next_pane(m, &key);
            return Out::Draw;
        }
        "tab" if !conn(m, &key).input.string().starts_with('/') => {
            next_pane(m, &key);
            return Out::Draw;
        }
        // shift+← → move the list's edge, as in the list (stepSplit).
        "shift+left" | "shift+right" if empty => {
            let o = rush_ui_list_extras::split::key(m, k);
            if o.used() {
                return o;
            }
        }
        // alt+← → make the column beside the conversation narrower or
        // wider; typing, they jump a word as ever.
        "alt+left" | "alt+right" | "ctrl+left" | "ctrl+right" if empty => {
            let o = super::side::resize_key(m, &key, k);
            if o.used() {
                return o;
            }
        }
        "home" | "end" | "[" | "]" if empty => return Out::Pass,
        _ => {}
    }
    if k.text().is_some() && !picked.is_empty() {
        set_sel(m, String::new()); // typing returns to the box
    }
    let c = conn(m, &key);
    match c.input.key(k) {
        Some(copied) => {
            if k.s == "space" || k.s == "enter" {
                // A path you typed to an image becomes the image once it's
                // done, where it was typed (rushmode.go:4483-4489).
                inline_typed(&mut c.base.input, &mut c.base.imgs);
            }
            if !copied.is_empty() {
                m.copy_text(copied);
            }
            Out::Draw
        }
        None => Out::Pass,
    }
}

/// ctrl+n from a Session: the keys go to the list, on the agent that has
/// waited longest for you (rushmode.go:4444: paneFocus off, then
/// nextNeedingYou).
pub fn next_needing_you(m: &mut Model) -> Out {
    m.close();
    super::live::sync(m);
    m.next_needing_you();
    Out::Draw
}

/// The keys to the list, the Session staying beside it where it shows
/// there (leavePane).
pub fn to_list(m: &mut Model) {
    m.close();
    super::live::sync(m);
}

/// tab or } from the conversation: on to the column beside it (or the
/// views panel in its place) when one shows with something to pick, else
/// round to the list.
fn next_pane(m: &mut Model, key: &str) {
    if view_is_conversation(m, key)
        && (super::side::focus(m, key) || rush_ui_plugin_ui::views::beside::focus(m, key))
    {
        return;
    }
    to_list(m);
}

/// The keys between panes while the views panel beside the conversation
/// has them, as in the column whose place it stands in (side::focus_key):
/// { back to the conversation, tab or } on to the list.
pub fn panel_pane_key(m: &mut Model, k: &Press) -> Out {
    let s = k.s.as_str();
    if !matches!(s, "tab" | "{" | "}") || !showing(m) {
        return Out::Pass;
    }
    let Some(key) = open_key(m) else {
        return Out::Pass;
    };
    use rush_ui_plugin_ui::views::read;
    if !read::state_of(m, &key).is_some_and(|st| st.focus) {
        return Out::Pass;
    }
    read::state(m, &key).focus = false;
    if s != "{" {
        to_list(m);
    }
    Out::Draw
}

/// Where the cursor stops between the box and the conversation's rows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Stop {
    /// The task list's head on the box (TASKS_REF).
    Tasks,
    /// The card waiting on you.
    Card,
    /// A queued message (`q:N`) or one of the dock's runs.
    Row(String),
}

/// What's stacked on the box where the cursor stops, from the box up as
/// it's drawn: the task list's head, the card waiting, the queue's
/// messages last to first, the dock's runs last to first. On a wide
/// conversation the tasks and the runs are in the column beside it, and
/// are that pane's to pick, not stops on the way up.
fn stops(m: &mut Model, key: &str) -> Vec<Stop> {
    let mut out = Vec::new();
    let conversation = view_is_conversation(m, key);
    if conversation && conn(m, key).task_rows > 0 {
        out.push(Stop::Tasks);
    }
    if rush_ui_session_cards::card_waits(m, key) {
        out.push(Stop::Card);
    }
    let n = queue_of(m, key).items.len();
    out.extend((0..n).rev().map(|i| Stop::Row(format!("q:{i}"))));
    let c = conn(m, key);
    let in_column = c.side.w > 0 && c.run_rows.1.is_empty();
    if !in_column {
        let runs = super::subview::dock_refs(m, key);
        out.extend(runs.into_iter().rev().map(Stop::Row));
    }
    out
}

/// Which of stops the cursor is on; none in the box or the conversation.
fn stop_at(m: &Model, key: &str, stops: &[Stop]) -> Option<usize> {
    let on_card = rush_ui_session_cards::conn_ref(m, key).is_some_and(|c| c.card_focus);
    if on_card {
        return stops.iter().position(|s| *s == Stop::Card);
    }
    let picked = sel(m);
    if picked == super::tasks::TASKS_REF {
        return stops.iter().position(|s| *s == Stop::Tasks);
    }
    stops
        .iter()
        .position(|s| matches!(s, Stop::Row(r) if *r == picked))
}

/// Puts the cursor on a stop; none is the box.
fn go_stop(m: &mut Model, key: &str, to: Option<&Stop>) {
    if rush_ui_session_cards::conn_ref(m, key).is_some_and(|c| c.card_focus) {
        rush_ui_session_cards::conn(m, key).card_focus = false;
    }
    match to {
        None => set_sel(m, String::new()),
        Some(Stop::Tasks) => set_sel(m, super::tasks::TASKS_REF.to_string()),
        Some(Stop::Card) => {
            set_sel(m, String::new());
            rush_ui_session_cards::conn(m, key).card_focus = true;
        }
        Some(Stop::Row(r)) => {
            set_sel(m, r.clone());
            super::subview::keep_pick(m, key);
        }
    }
}

/// The next row up (d < 0) or down in the view showing.
fn row_step(m: &mut Model, key: &str, d: isize) {
    match super::views::view_name(m, key) {
        "conversation" => {
            let rows = conn(m, key).vs.rows.max(1);
            if let Some(v) = m.session.as_mut() {
                v.move_sel(d, rows);
            }
        }
        "memory" => {
            super::memory::step(m, d);
        }
        _ => super::views::move_sel(m, key, d),
    }
}

/// ↑↓ between the box and the conversation go through every stop on the
/// way, in the order it's drawn (stops), one at a time: ↑ from the box,
/// nothing typed or the cursor on its first line, lands on the nearest;
/// ↑ past the topmost goes on into the conversation; ↓ past the
/// conversation's last row comes down onto the topmost, and ↓ past the
/// nearest is back in the box. Not Go's (moveSel, dockRefs, cardKey's ↑↓),
/// where each part moved the cursor its own way and a card took ↑ from
/// the box past the task list, ↑ from a card went past the queue, and ↓
/// from the conversation, the queue or a card went past whatever was
/// under it. A card is a stop only over an empty box, as its letters
/// answer it.
fn stack_nav(m: &mut Model, key: &str, s: &str) -> Out {
    if s != "up" && s != "down" {
        return Out::Pass;
    }
    let up = s == "up";
    let c = conn(m, key);
    let (editing, empty) = (c.edit_q > 0, c.input.is_empty());
    let mut all = stops(m, key);
    all.retain(|s| empty || *s != Stop::Card);
    let at = stop_at(m, key, &all);
    let picked = sel(m);
    match at {
        // The box.
        None if picked.is_empty() => {
            if !up || editing || !(empty || on_first_row(m, key)) {
                return Out::Pass;
            }
            let Some(first) = all.first() else {
                return Out::Pass;
            };
            go_stop(m, key, Some(first));
        }
        // A row of the conversation: ↓ past its last comes down onto
        // what's stacked on the box, its topmost first.
        None => {
            if up || all.is_empty() {
                return Out::Pass;
            }
            row_step(m, key, 1);
            if sel(m).is_empty() {
                go_stop(m, key, all.last());
            }
        }
        Some(i) if up => match all.get(i + 1) {
            Some(next) => go_stop(m, key, Some(next)),
            // Past the topmost: the conversation's last row in view;
            // with none to pick, it stays. From a card that's the last
            // row drawn that can be picked, as cardKey had it: a card
            // can be the conversation's own last part, the rows over it
            // under a pinned prompt, where a step would scroll instead.
            None if all[i] == Stop::Card => {
                let conversation = view_is_conversation(m, key);
                let above = m
                    .session
                    .as_ref()
                    .filter(|_| conversation)
                    .and_then(|v| v.shown.iter().rev().find(|r| !r.is_empty()).cloned());
                if let Some(above) = above {
                    go_stop(m, key, None);
                    set_sel(m, above);
                }
            }
            None => {
                go_stop(m, key, None);
                row_step(m, key, -1);
                if sel(m).is_empty() {
                    go_stop(m, key, Some(&all[i]));
                }
            }
        },
        Some(0) => go_stop(m, key, None),
        Some(i) => go_stop(m, key, Some(&all[i - 1])),
    }
    Out::Draw
}

/// The task list's head on the box takes the cursor (Rust-only: only a
/// click opened and shut it; ↑↓ onto and off it are stack_nav's): enter
/// and space there shut and open the list, ← shuts it, → opens it and
/// then the Tasks view, esc goes back to the box. Anything else is the
/// box's again.
fn tasks_keys(m: &mut Model, key: &str, s: &str) -> Out {
    use super::tasks::TASKS_REF;
    if sel(m) != TASKS_REF {
        return Out::Pass;
    }
    if conn(m, key).task_rows == 0 || !view_is_conversation(m, key) {
        set_sel(m, String::new());
        return Out::Pass;
    }
    match s {
        "enter" | "space" => {
            let c = conn(m, key);
            c.tasks_open = !c.tasks_open;
            Out::Draw
        }
        "left" => {
            conn(m, key).tasks_open = false;
            Out::Draw
        }
        // → opens it, and from open goes on to the Tasks view.
        "right" => {
            if conn(m, key).tasks_open {
                set_sel(m, String::new());
                super::views::show_view(m, key, "tasks");
            } else {
                conn(m, key).tasks_open = true;
            }
            Out::Draw
        }
        "esc" => {
            set_sel(m, String::new());
            Out::Draw
        }
        _ => {
            set_sel(m, String::new());
            Out::Pass
        }
    }
}

/// y · a · n on an approval waiting, with the box empty and no row
/// picked (alt+y · alt+a · alt+n always); typed text and enter denies
/// with it as why (the box's part of cardKey :5811-5831: the card itself
/// is the cards').
fn answer_key(m: &mut Model, key: &str, s: &str, direct: bool) -> Out {
    if !conn(m, key).hosted() {
        return Out::Pass;
    }
    let Some(v) = m.session.as_ref() else {
        return Out::Pass;
    };
    let Some(&sid) = v.sess.pending().first() else {
        return Out::Pass;
    };
    let Some(req) = v.sess.step(sid).approval.clone() else {
        return Out::Pass;
    };
    let req = *req;
    if req.question.is_some() {
        return Out::Pass; // a question is answered on its card
    }
    let typed = !conn(m, key).input.is_empty();
    let picked = !sel(m).is_empty();
    let op = match s {
        "alt+y" => Op::Allow {
            id: req.id,
            always: false,
        },
        "y" if direct => Op::Allow {
            id: req.id,
            always: false,
        },
        "alt+a" => Op::Allow {
            id: req.id,
            always: true,
        },
        "a" if direct => Op::Allow {
            id: req.id,
            always: true,
        },
        "alt+n" => Op::Deny {
            id: req.id,
            message: String::new(),
        },
        "n" if direct => Op::Deny {
            id: req.id,
            message: String::new(),
        },
        "enter" if typed && !picked => {
            // What's typed is why not: it's denied, and the agent's told.
            let why = conn(m, key).input.sent(false).trim().to_string();
            conn(m, key).input.clear_sent();
            Op::Deny {
                id: req.id,
                message: why,
            }
        }
        _ => return Out::Pass,
    };
    queue::run(m, key, op);
    Out::Draw
}

/// How enter sends to session key now.
pub fn mode_of(m: &mut Model, key: &str) -> SendMode {
    let kind = agent(m, key)
        .map(|a| a.kind.as_str().to_string())
        .unwrap_or_default();
    let modes = sendmode::modes(&m.reg, &kind);
    let picked = core(m).send_modes.get(key).copied();
    sendmode::mode_of(picked, &modes)
}

/// ctrl+t: the next way enter sends (cycleSendMode).
pub fn cycle_mode(m: &mut Model, key: &str) {
    let kind = agent(m, key)
        .map(|a| a.kind.as_str().to_string())
        .unwrap_or_default();
    let modes = sendmode::modes(&m.reg, &kind);
    let picked = core(m).send_modes.get(key).copied();
    let next = sendmode::next_mode(picked, &modes);
    core(m).send_modes.insert(key.to_string(), next);
    m.flash(&sendmode::cycled(next));
}

/// Whether session key has a turn running that can be stopped, and wasn't
/// just asked to stop (canInterrupt).
pub fn can_interrupt(m: &mut Model, key: &str) -> bool {
    let now = m.now;
    let kind = agent(m, key)
        .map(|a| a.kind.as_str().to_string())
        .unwrap_or_default();
    let live = m.session.as_ref().is_some_and(|v| v.sess.live().is_some());
    let supports = m.reg.supports(&kind, Feature::Interrupt);
    let c = conn(m, key);
    c.hosted() && live && now - c.stop_armed > 2000 && supports
}

/// esc on a running turn: it stops at once (stopTurn).
pub fn stop_turn(m: &mut Model, key: &str) {
    conn(m, key).stop_armed = m.now;
    // esc again soon after asks to close, restart or switch it.
    let (now, c) = (m.now, core(m));
    c.esc_at = now;
    c.esc_key = key.to_string();
    m.flash("stopping the turn · esc again to close, restart or switch it");
    queue::run(m, key, Op::Interrupt);
}

/// Clears the box, kept to undo (wipeBox).
pub fn wipe_box(m: &mut Model, key: &str) {
    let now = m.now;
    let c = conn(m, key);
    if c.input.is_empty() {
        return;
    }
    let (text, pos) = (c.input.text.clone(), c.input.pos);
    c.input.undo.save(&text, pos, false);
    c.input.text.clear();
    c.input.pos = 0;
    c.input.anchor = None;
    c.cleared_at = now;
    // The stash told, for its history's Cleared (stash.go:178).
    let text: String = text.iter().collect();
    hooks::cleared(m, key, &text);
}

/// The queue let go again if editing held it (endQueueEdit).
fn end_queue_edit(m: &mut Model, key: &str) {
    let c = conn(m, key);
    c.edit_q = 0;
    if !c.edit_held {
        return;
    }
    c.edit_held = false;
    queue::hold(m, key, false);
}

/// → from the box (empty, or its cursor at the end of the text): opens the
/// row picked in the conversation when it can open and is not open. Pass
/// when the conversation's own keys should have it (an empty box with a
/// pick: a step a subagent made goes on into its run), Idle when there
/// is nothing to open.
fn arrow_right(m: &mut Model, key: &str, empty: bool, picked: bool) -> Out {
    if view_is_conversation(m, key) {
        let rows = conn(m, key).vs.rows.max(1);
        if picked && m.session.as_mut().is_some_and(|v| v.can_open(rows)) {
            if empty {
                return Out::Pass; // the conversation opens it
            }
            if let Some(v) = m.session.as_mut() {
                let sel = v.sel.clone();
                v.o.open.insert(sel, true);
            }
            return Out::Draw;
        }
    }
    if picked && empty {
        return Out::Pass; // what that row does with →
    }
    Out::Idle
}

fn view_is_conversation(m: &mut Model, key: &str) -> bool {
    super::views::view_name(m, key) == "conversation"
}

/// Whether the box's cursor is on its first line, as wrapped.
fn on_first_row(m: &mut Model, key: &str) -> bool {
    let c = conn(m, key);
    let mut b = c.drawn.clone();
    b.text = c.input.text.clone();
    let segs = b.segs();
    let pos = c.input.pos.min(c.input.text.len());
    segs.iter()
        .position(|sg| pos >= sg.from && pos <= sg.to)
        .is_none_or(|row| row == 0)
}

/// ↑ out of the box into the conversation: the row nearest the box picked
/// (what's stacked on the box came first: stack_nav). What's typed stays in the
/// box. Whether it moved; the conversation not showing, or nothing to
/// pick, leaves the cursor to move instead.
fn leave_box(m: &mut Model, key: &str) -> bool {
    if !view_is_conversation(m, key) {
        return false;
    }
    let rows = conn(m, key).vs.rows.max(1);
    let Some(v) = m.session.as_mut() else {
        return false;
    };
    v.sel.clear();
    v.move_sel(-1, rows);
    !v.sel.is_empty()
}

/// Moves the box's cursor a row up or down through its text as wrapped,
/// keeping its column; past the first row to the start, past the last to
/// the end. shift extends the selection (boxVert).
pub fn box_vert(m: &mut Model, key: &str, d: isize, shift: bool) {
    let c = conn(m, key);
    let mut b = c.drawn.clone();
    b.text = c.input.text.clone();
    let segs = b.segs();
    let text = &c.base.input.text;
    let mut pos = c.input.pos.min(text.len());
    let row = segs
        .iter()
        .position(|sg| pos >= sg.from && pos <= sg.to)
        .unwrap_or(segs.len().saturating_sub(1));
    if shift && c.input.anchor.is_none() {
        c.base.input.anchor = Some(pos);
    } else if !shift {
        c.base.input.anchor = None;
    }
    let to = row as isize + d;
    if to < 0 {
        pos = 0;
    } else if to as usize >= segs.len() {
        pos = text.len();
    } else {
        let col: usize = text[segs[row].from..pos].iter().map(|&r| rune_w(r)).sum();
        let sg = segs[to as usize];
        let mut w = 0;
        pos = sg.from;
        while pos < sg.to && w + rune_w(text[pos]) <= col {
            w += rune_w(text[pos]);
            pos += 1;
        }
    }
    c.input.pos = pos;
}

/// Sends what's in the box (sendPane): now, or as enter sends while it
/// works (queued, guiding, stopping it first). A trailing backslash goes
/// on to a new line instead.
pub fn send(m: &mut Model, key: &str, now: bool) -> Out {
    // Plugins still looking at it, or a wake taking it: it goes once
    // that's done (rushmode.go:4627).
    if conn(m, key).intercepting || conn(m, key).waking {
        return Out::Idle;
    }
    let working = m.session.as_ref().is_some_and(|v| v.sess.live().is_some());
    let mode = mode_of(m, key);
    let asked_now = now;
    let now = now || working && mode == SendMode::Stop;
    let guide = !now && working && mode == SendMode::Guide;
    // Plugins with "intercept" have their say first (rushmode.go:4637).
    if intercept::wants(m, key, now) {
        return intercept::ask(m, key, now);
    }
    let c = conn(m, key);
    let raw = c.input.string();
    if raw.ends_with('\\') && !now {
        c.input.text.pop();
        c.input.text.push('\n');
        c.input.pos = c.input.text.len();
        return Out::Draw;
    }
    // Each paste's chip its text again. Claude Code sessions are typed
    // into, where tags would show as typed (rushmode.go:4646-4647).
    let tagged = c.hosted() || agent(m, key).is_none_or(|a| a.rush);
    let c = conn(m, key);
    let text = c.input.sent(tagged).trim().to_string();
    if c.edit_q > 0 {
        // Saved back in place, before the queue's let go, so the old text
        // never goes.
        let (i, was) = (c.edit_q - 1, std::mem::take(&mut c.edit_was));
        c.input.clear_sent();
        save_edit(m, key, i, was, text);
        return Out::Draw;
    }
    // # and a letter; # Plan or #123 is sent as it is (rushmode.go:4705).
    if rush_ui_cmdbar::fleetslash::is_hash_cmd(&text) {
        conn(m, key).input.clear_sent();
        return m.command(&text);
    }
    // The / commands rush answers itself, not the agent; one neither it
    // nor the session knows asks first (rushmode.go:4709-4720,
    // sessionviews.go:847 runRushCommand, :1015 askUnknown).
    if super::host::is_command(&text) {
        use rush_ui_session_cards::claudescreen;
        let o = super::rushcmd::run(m, key, &text);
        if o.used() {
            let c = conn(m, key);
            c.input.clear_sent();
            c.slash_sel = 0;
            return o;
        }
        if claudescreen::ask_unknown(m, key, &text, now) {
            return Out::Draw;
        }
    }
    // A message goes to the session it was typed in. Go asked first when
    // it looked meant for another agent (rushmode.go:4722 askMisdirected);
    // the guess was wrong more often than right and sent messages off to
    // sessions you weren't looking at, so rush no longer asks.
    // A message waking a cold cache asks first; yes sends it as it was
    // (rushmode.go:4725 askCold).
    let k = key.to_string();
    let again: crate::frame::confirm::Then = Box::new(move |m| send(m, &k, asked_now));
    if rush_ui_session_cards::compact::ask_cold(m, key, &text, again) {
        return Out::Draw;
    }
    // The box's [Image #N] are its images, numbered as they go
    // (rushmode.go:4731 resolve); paths typed or dropped become images
    // too, at the end.
    let c = conn(m, key);
    let (text, mut images) = c.imgs.resolve(&text);
    // Not for another machine's agent: a path in a reply it wrote would
    // send that file of yours there (Rust-only).
    let text = if m.peer_of(key).is_some() {
        text
    } else {
        let (text, typed) = extract_images(&text, &look_disk);
        images.extend(typed);
        text
    };
    // A file tagged with @ goes as its plain path to a harness that
    // doesn't read @path.
    let kind = rush_ui_session_cards::claudescreen::kind_of(m, key);
    let dir = rush_ui_session_cards::mention::session_dir(m, key);
    let text = rush_ui_session_cards::mentionfiles::send_files(&m.reg, &kind, &dir, &text);
    // Each agent it names is kept by its session's id, so the message
    // keeps pointing at it when its title changes; drawn, it shows the
    // title it has then.
    let text = if conn(m, key).hosted() {
        rush_ui_session_cards::mention::keep(&text)
    } else {
        text
    };
    let t = m.now;
    let c = conn(m, key);
    c.input.clear_sent();
    c.imgs = Default::default();
    c.last_send = t;
    if let Some(v) = m.session.as_mut() {
        v.pos = Pos::End;
    }
    // The stash told, for its history's Sent (rushmode.go:4743 keepSent);
    // the flash says where it went: queued while it works, unless enter
    // guides or stops it (Rust-only: Go said "sent" of all three).
    let went = if guide {
        hooks::Went::Guided
    } else if working && !now && conn(m, key).hosted() {
        hooks::Went::Queued
    } else {
        hooks::Went::Sent
    };
    hooks::keep_sent(m, key, &text, went);
    // Commands you ran waiting to go with it (+ with my next message), in
    // front of your words (Rust-only).
    let text = super::shellbox::with_attached(m, key, text);
    if now && images.is_empty() && !queue_of(m, key).items.is_empty() {
        queue::send_now(m, key, &text);
        return Out::Draw;
    }
    if !conn(m, key).hosted() {
        return send_offline(m, key, text, images, now);
    }
    mark_sending(m, key, &text);
    let op = if guide {
        Op::Guide { text, images }
    } else {
        Op::Send { text, images, now }
    };
    sending_via(m, key, op);
    Out::Draw
}

/// Saves an edited queued message back in place (editLocal, and the
/// host's EditQueued), then lets the queue go if editing held it.
fn save_edit(m: &mut Model, key: &str, i: usize, was: String, text: String) {
    let c = conn(m, key);
    c.edit_q = 0;
    let release = std::mem::take(&mut c.edit_held);
    if !c.hosted() {
        let q = core(m).local_q.entry(key.to_string()).or_default();
        let at = if q.items.get(i) == Some(&was) {
            Some(i)
        } else {
            q.items.iter().position(|it| *it == was)
        };
        match at {
            Some(i) => q.items[i] = text,
            None => m.flash_err("that message has already been sent"),
        }
        if release {
            queue::hold(m, key, false);
        }
        return;
    }
    if c.info.queue.get(i) == Some(&was) {
        c.info.queue[i] = text.clone();
    }
    let mut ops = vec![Op::EditQueued { i, was, text }];
    if release {
        c.info.queue_held = false;
        ops.push(Op::HoldQueue(false));
    }
    queue::run_all(m, key, ops);
}

/// Sends text to the session rush hosts as if typed, the box left as it
/// is: a view's button (asksheets.go:51 sendAs).
pub fn send_as(m: &mut Model, key: &str, text: &str) {
    mark_sending(m, key, text);
    sending_via(
        m,
        key,
        Op::Send {
            text: text.to_string(),
            images: Vec::new(),
            now: false,
        },
    );
}

/// Sends text, not the box's, to session key's agent: a shell box's
/// command and output (shellbox.rs). The box is left as it is (what's
/// typed, its pastes and images, the queued message being edited there)
/// and the text isn't kept as a message you sent. With again (→ send,
/// ≈ summary: your press) it goes as enter would send it: queued,
/// guiding or stopping the agent as the send mode says, waking or
/// resuming an agent rush isn't running now, and a cold cache asking
/// first, yes doing again. Without (what the agent asked for, going by
/// itself) it only goes to an agent rush runs now, queued plainly while
/// it works: never interrupting, waking or resuming it. Says too whether
/// it went (sent, queued, or waking a host with it).
pub fn send_out(
    m: &mut Model,
    key: &str,
    text: &str,
    again: Option<crate::frame::confirm::Then>,
) -> (Out, bool) {
    let text = text.trim().to_string();
    if text.is_empty() {
        return (Out::Idle, false);
    }
    let hosted = conn(m, key).hosted() && !conn(m, key).sleeping;
    let Some(again) = again else {
        if !hosted || conn(m, key).waking {
            return (Out::Idle, false);
        }
        send_as(m, key, &text);
        return (Out::Draw, true);
    };
    if conn(m, key).waking {
        m.flash_err("it's waking · send it again once it's up");
        return (Out::Draw, false);
    }
    if rush_ui_session_cards::compact::ask_cold(m, key, &text, again) {
        return (Out::Draw, false);
    }
    let working = m
        .session
        .as_ref()
        .filter(|v| v.key == key)
        .is_some_and(|v| v.sess.live().is_some());
    let mode = mode_of(m, key);
    let now = working && mode == SendMode::Stop;
    let guide = working && mode == SendMode::Guide;
    if let Some(v) = m.session.as_mut().filter(|v| v.key == key) {
        v.pos = Pos::End;
    }
    if now && !queue_of(m, key).items.is_empty() {
        queue::send_now(m, key, &text);
        return (Out::Draw, true);
    }
    if !conn(m, key).hosted() {
        let Some(a) = agent(m, key).cloned() else {
            return (Out::Idle, false);
        };
        let o = send_offline(m, key, text, Vec::new(), now);
        // It went unless rush can't send to it, or couldn't start its
        // host (each says why).
        let went = !a.interactive && (a.past || !hosts(m).hosts(&a) || conn(m, key).waking);
        return (o, went);
    }
    mark_sending(m, key, &text);
    let images = Vec::new();
    let op = if guide {
        Op::Guide { text, images }
    } else {
        Op::Send { text, images, now }
    };
    sending_via(m, key, op);
    (Out::Draw, true)
}

/// Sends a decisions card's answers to the session rush hosts, as
/// send_as does; their card comes back if they don't go.
pub fn send_answer(m: &mut Model, key: &str, text: String, id: String) {
    mark_sending(m, key, &text);
    let Some(link) = conn(m, key).link.clone() else {
        conn(m, key).out.failed();
        answer_failed(m, key, &id);
        m.flash_err("this session can't take answers here");
        return;
    };
    let key = key.to_string();
    super::later(
        m,
        move || {
            link.op(Op::Send {
                text,
                images: Vec::new(),
                now: false,
            })
        },
        move |m, r| match r {
            Ok(()) => {
                rush_ui_session_cards::question::answer_sent(m, &key, &id);
                Out::Idle
            }
            Err(e) => {
                conn(m, &key).out.failed();
                answer_failed(m, &key, &id);
                m.fail(&e);
                Out::Draw
            }
        },
    );
}

/// A decisions card's answers to a session rush doesn't run now: they
/// wake its host or resume it, as a message from the box does
/// (sendAnswers' wakeHost).
pub fn send_offline_answer(m: &mut Model, key: &str, text: String, id: String) -> Out {
    send_offline_as(m, key, text, Vec::new(), false, Some(id))
}

fn answer_failed(m: &mut Model, key: &str, id: &str) {
    // Not sent: the same answers may go again.
    if core(m)
        .sent_answers
        .get(key)
        .is_some_and(|(at, _)| at == id)
    {
        core(m).sent_answers.remove(key);
    }
    rush_ui_session_cards::question::answer_failed(m, key, id);
}

/// Shows text as sending until the agent has it, and brings it back from
/// put away: else a put-away session sent to works on in Earlier
/// (markSending, sending.go:46).
fn mark_sending(m: &mut Model, key: &str, text: &str) {
    // Commands you ran sent with it show as they'll be drawn: your words,
    // else `! cmd` (Rust-only).
    let shown = rush_convo::shellbox::sent_prompt(text);
    let text = shown.as_deref().unwrap_or(text);
    rush_ui_cmdbar::stops::undone(m, key);
    let now = m.now;
    let queued = queue_of(m, key).items.len();
    let Some(v) = m.session.as_ref().filter(|v| v.key == key) else {
        return;
    };
    let c = m
        .kept
        .get::<super::Core>()
        .conns
        .entry(key.to_string())
        .or_default();
    c.out.mark(&v.sess, queued, text, now);
}

/// Asks the host for op; a failure takes the message off as sending and
/// says why (sendingVia, sendFailed).
fn sending_via(m: &mut Model, key: &str, op: Op) {
    let Some(link) = conn(m, key).link.clone() else {
        return;
    };
    let key = key.to_string();
    super::later(
        m,
        move || link.op(op),
        move |m, r| match r {
            Ok(()) => Out::Idle,
            Err(e) => {
                conn(m, &key).out.failed();
                m.fail(&e);
                Out::Draw
            }
        },
    );
}

/// Sends from the box of a session rush isn't hosting (sendOffline): a
/// past one moves to rush mode with it, a stopped rush session resumes
/// with it, and one its agent's daemon runs gets it as a reply, or queued
/// while it works.
fn send_offline(m: &mut Model, key: &str, text: String, images: Vec<String>, now: bool) -> Out {
    send_offline_as(m, key, text, images, now, None)
}

/// send_offline, answer the decisions card the text answers, if it does:
/// what doesn't go brings that card back rather than the text to the box.
fn send_offline_as(
    m: &mut Model,
    key: &str,
    text: String,
    images: Vec<String>,
    now: bool,
    answer: Option<String>,
) -> Out {
    let Some(a) = agent(m, key).cloned() else {
        if let Some(id) = &answer {
            answer_failed(m, key, id);
        }
        return Out::Idle;
    };
    let name = a.display_name.clone();
    if a.interactive {
        if let Some(id) = &answer {
            answer_failed(m, key, id);
        }
        m.flash_err(&format!("{name} is {}; rush can't send to it", where_(&a)));
        return Out::Draw;
    }
    if a.past {
        adopt(m, &a, &with_images(&text, &images));
        return Out::Draw;
    }
    let h = hosts(m);
    if h.hosts(&a) {
        if !can_resume(m, &a) {
            if let Some(id) = &answer {
                answer_failed(m, key, id);
            }
            return Out::Draw;
        }
        let c = conn(m, key);
        if c.waking {
            if let Some(id) = &answer {
                answer_failed(m, key, id);
                m.flash_err("it's waking: send the answers again once it's up");
            }
            return Out::Draw;
        }
        // Asleep, its host wakes with what was sent going over its new
        // socket once (wakeHost); stopped, a new host resumes the
        // conversation with it (sendOffline's host.Spawn). Whether it's
        // asleep is read off disk when the link didn't say.
        let asleep = c.sleeping;
        c.waking = true;
        if asleep {
            super::live::hold(m, key);
        }
        let word = if asleep { "waking" } else { "resuming" };
        m.flash(&format!("{word} {name}…"));
        mark_sending(m, key, &text);
        let key = key.to_string();
        let reg = m.reg.clone();
        super::later(
            m,
            move || {
                // Running still, its connection was let go (too far
                // behind): dialled again with what was sent, as a wake,
                // never a second host started over it.
                if asleep || h.sleeping(&a) || h.running(&a) {
                    Ok(h.wake(&a, &text, &images, now)
                        .map(|l| super::live::read_woken(&reg, &a, l))
                        .map_err(|e| (e, text)))
                } else {
                    Err(h.resume(&a, &text, &images))
                }
            },
            move |m, r| match r {
                Ok(r) => {
                    let (r, mut text) = match r {
                        Ok(l) => (Ok(l), String::new()),
                        Err((e, t)) => (Err(e), t),
                    };
                    if let Some(id) = &answer {
                        // Answers come back on their card, not in the box.
                        text.clear();
                        match r {
                            Ok(_) => rush_ui_session_cards::question::answer_sent(m, &key, id),
                            Err(_) => answer_failed(m, &key, id),
                        }
                    }
                    super::live::woke(m, &key, r, text)
                }
                Err(r) => {
                    conn(m, &key).waking = false;
                    match r {
                        Ok(()) => {
                            // The conversation stays on screen while the new
                            // host's comes in behind it.
                            super::live::keep_shown(m, &key);
                            m.flash(&format!("resumed {name}"));
                            if let Some(id) = &answer {
                                rush_ui_session_cards::question::answer_sent(m, &key, id);
                            }
                        }
                        Err(e) => {
                            conn(m, &key).out.failed();
                            if let Some(id) = &answer {
                                answer_failed(m, &key, id);
                            }
                            m.fail(&e);
                        }
                    }
                    Out::Draw
                }
            },
        );
        return Out::Draw;
    }
    let text = with_images(&text, &images);
    if !now && (busy(&a) || !queue_of(m, key).items.is_empty()) {
        // It's working: the message waits in the queue and goes when it's
        // idle, with anything else waiting.
        let n = queue::queue_local(m, key, &text, m.now);
        m.flash(&format!("queued · {n} waiting · goes to {name} within 15s"));
        return Out::Draw;
    }
    mark_sending(m, key, &text);
    send_reply(m, &a, text, true, answer);
    Out::Draw
}

/// Starts the host of a session rush runs but that's stopped or asleep,
/// with no message, then does then once its info is in (Act::Start):
/// what a command that needs it running does rather than refusing. A
/// session rush doesn't run says so, as before.
pub fn start_then(m: &mut Model, key: &str, then: rush_ui_session_cards::Then) -> Out {
    let Some(a) = agent(m, key).cloned() else {
        return Out::Idle;
    };
    let h = hosts(m);
    if a.interactive || a.past || !h.hosts(&a) {
        m.flash_err("that works on a session rush runs: send it a message to move it over");
        return Out::Draw;
    }
    if !can_resume(m, &a) {
        return Out::Draw;
    }
    let c = conn(m, key);
    c.on_up = Some(then);
    if c.waking {
        return Out::Draw;
    }
    let asleep = c.sleeping;
    c.waking = true;
    if asleep {
        super::live::hold(m, key);
    }
    let name = a.display_name.clone();
    m.flash(&format!("starting {name}…"));
    let key = key.to_string();
    let reg = m.reg.clone();
    super::later(
        m,
        move || {
            // One still running that let this rush go is reached again,
            // never a second host started over it.
            if asleep || h.sleeping(&a) || h.running(&a) {
                Ok(h.wake(&a, "", &[], false)
                    .map(|l| super::live::read_woken(&reg, &a, l)))
            } else {
                Err(h.resume(&a, "", &[]))
            }
        },
        move |m, r| match r {
            Ok(r) => super::live::woke(m, &key, r, String::new()),
            Err(r) => {
                conn(m, &key).waking = false;
                match r {
                    Ok(()) => super::live::keep_shown(m, &key),
                    Err(e) => {
                        conn(m, &key).on_up = None;
                        m.fail(&e);
                    }
                }
                Out::Draw
            }
        },
    );
    Out::Draw
}

/// Whether a's agent can pick its conversation up again, saying so when
/// it can't (canResume).
pub fn can_resume(m: &mut Model, a: &Agent) -> bool {
    if m.reg
        .supports(a.kind.as_str(), rush_core::adapter::Feature::Resume)
    {
        return true;
    }
    let h = crate::session::harness_name(&m.reg, &a.kind);
    m.flash_err(&format!("{h} can't pick a conversation up again"));
    false
}

/// Sends text to a, a session rush doesn't run, through its agent's
/// daemon (reply): one the daemon let go carries on in rush mode.
pub fn reply(m: &mut Model, a: &Agent, text: String) {
    send_reply(m, a, text, false, None);
}

/// answer is the decisions card the text answers, if it does: it's
/// known to have gone, or comes back when it didn't.
fn send_reply(m: &mut Model, a: &Agent, text: String, sending: bool, answer: Option<String>) {
    let h = hosts(m);
    let a = a.clone();
    super::later(
        m,
        move || {
            let r = h.reply(&a, &text);
            (a, text, r)
        },
        move |m, (a, text, r)| {
            match r {
                Ok(()) => {
                    if let Some(id) = &answer {
                        rush_ui_session_cards::question::answer_sent(m, &a.key, id);
                    }
                    m.flash(&format!("sent to {}", a.display_name));
                }
                Err(SendErr::Gone) => adopt(m, &a, &text),
                Err(SendErr::Failed(e)) => {
                    if sending {
                        conn(m, &a.key).out.failed();
                    }
                    if let Some(id) = &answer {
                        answer_failed(m, &a.key, id);
                    }
                    m.fail(&format!("couldn't send to {}: {e}", a.display_name));
                }
            }
            Out::Draw
        },
    );
}

/// Moves a, a session rush doesn't run, to rush mode, text its next
/// message (moveToRushWith).
pub fn adopt(m: &mut Model, a: &Agent, text: &str) {
    super::rushmove::move_to_rush_with(m, a, text);
}

/// A paste into the Session's box, made clean (the frame's Agents box
/// takes the rest).
pub fn paste(m: &mut Model, text: &str) -> Out {
    if !showing(m) {
        return Out::Pass;
    }
    let Some(key) = open_key(m) else {
        return Out::Pass;
    };
    set_sel(m, String::new());
    // Image files dropped onto the terminal arrive as a paste of their
    // paths: each becomes [Image #N] where it was dropped (model.go:1420).
    // Newlines kept, so a pasted log or snippet arrives whole; a long one
    // shows as a chip and goes out whole (model.go:1435-1446).
    let text = clean_paste(text);
    // Only a picture's name, the picture itself on another machine: the
    // clipboard is asked for it (Rust-only).
    if crate::frame::editor::names_far_image(&text, &look_disk) {
        return rush_ui_session_cards::clipimage::paste_named(m, &key, text, |m, key, text| {
            conn(m, key).input.paste(text, true);
        });
    }
    let c = conn(m, &key);
    let mut text = text;
    if let Some(t) = c.imgs.inline(&text, &look_disk) {
        text = t;
    }
    c.input.paste(&text, true);
    Out::Draw
}

/// Image files named in a box's text, typed or dropped in as keys, as
/// [Image #N] where they were; the cursor kept as far from the end
/// (rushmode.go:4486-4489).
pub fn inline_typed(input: &mut crate::frame::Editor, imgs: &mut crate::imagerefs::ImageRefs) {
    let text = input.string();
    if let Some(t) = imgs.inline(&text, &look_disk) {
        let back = input.text.len() - input.pos.min(input.text.len());
        input.text = t.chars().collect();
        input.pos = input.text.len() - back.min(input.text.len());
        input.anchor = None;
    }
}

/// A click on the Session, before any of its parts has it, takes the keys
/// off the column beside the conversation and drops the text dragged over
/// before (model.go:1664-1668: txt.on = false); the press itself goes on
/// to the box, the conversation or wherever it landed.
pub fn click_drops(m: &mut Model, e: &Mouse) -> Out {
    if !showing(m) || e.kind != MouseKind::Down(Button::Left) {
        return Out::Pass;
    }
    let Some(key) = open_key(m) else {
        return Out::Pass;
    };
    let c = conn(m, &key);
    c.side_pick = None;
    if !c.txt.drag {
        c.txt.on = false;
    }
    Out::Pass
}

/// The picked agent's key while a draft to it is in its Session's box,
/// opened or beside the list; else "" (typingIn, model.go:2129). The list
/// keeps that row where it was meanwhile (Model::rebuild).
pub fn typing_in(m: &mut Model) -> String {
    let Some(key) = crate::sess::showing(m).filter(|k| *k == m.sel) else {
        return String::new();
    };
    if core(m).conns.get(&key).is_some_and(|c| !c.input.is_empty()) {
        key
    } else {
        String::new()
    }
}

/// Another agent's Session opened: no column beside any conversation has
/// the keys still, so coming back to one gives them its box again.
pub fn on_open(m: &mut Model) {
    for c in super::core(m).conns.values_mut() {
        c.side_pick = None;
    }
}

/// A click in the box puts the cursor there and gives it the keys, or
/// opens the paste chip under it; a click on a queued message picks it
/// (clickBox, queueHover). The pointer over a chip lights it (hoverChip).
pub fn mouse(m: &mut Model, e: &Mouse) -> Out {
    if showing(m) && e.kind == MouseKind::Moved {
        return hover_chip(m, e);
    }
    if !showing(m) || e.kind != MouseKind::Down(Button::Left) {
        return Out::Pass;
    }
    let Some(key) = open_key(m) else {
        return Out::Pass;
    };
    let (x, y) = (e.x as usize, e.y as usize);
    let c = conn(m, &key);
    let Some(top) = c.box_y else {
        return Out::Pass;
    };
    // The parts of the box's top edge a click takes: the permission
    // mode, the send mode.
    if let Some(act) = edge_hit(c, top, x, y) {
        c.edge_lit = None;
        return match act {
            super::dock::EdgeAct::Mode => {
                rush_ui_session_cards::permissions::permission_command(m, &key, "", false)
            }
            super::dock::EdgeAct::SendMode => {
                cycle_mode(m, &key);
                Out::Draw
            }
        };
    }
    // The task rows on the box: the head opens or shuts them, the rest
    // (the last says "all tasks ›") opens the Tasks view (clickTasks).
    if c.task_rows > 0 && y + c.task_rows >= top && y < top {
        if y + c.task_rows == top {
            c.tasks_open = !c.tasks_open;
            return Out::Draw;
        }
        super::views::show_view(m, &key, "tasks");
        return Out::Draw;
    }
    if let Some(Some(i)) = y
        .checked_sub(c.q_top)
        .filter(|_| y >= c.q_shown.0 && y < c.q_shown.1)
        .and_then(|r| c.q_rows.get(r))
    {
        let i = *i;
        set_sel(m, format!("q:{i}"));
        return Out::Draw;
    }
    // Who waits next (nextup.rs): as ctrl+n.
    if c.next_at
        .is_some_and(|(at, from, to)| y == at && x >= from && x < to)
    {
        return super::needsjump::go(m);
    }
    let rows = c.drawn.rows();
    if y <= top || y > top + rows {
        return Out::Pass;
    }
    let mut b = c.drawn.clone();
    b.text = c.input.text.clone();
    b.cursor = c.input.pos;
    let p = b.at(y - top - 1, x as isize - dock_x() as isize);
    // An image's chip opens the image, the draft as it was (draftImage).
    if let Some(sp) = crate::imagerefs::chip_on(&c.input.text, p) {
        let marker: String = c.input.text[sp.from..sp.to].iter().collect();
        let refs = c.imgs.clone();
        let o = rush_ui_session_cards::message::draft_image(m, &marker, &refs);
        if o.used() {
            return o;
        }
    }
    let c = conn(m, &key);
    if !c.input.open_chip_at(p) {
        c.input.pos = p;
        c.input.anchor = None;
    }
    set_sel(m, String::new());
    Out::Draw
}

/// The paste chip under the pointer lit, in the box as drawn last; Pass
/// when what's lit didn't change (hoverChip).
fn hover_chip(m: &mut Model, e: &Mouse) -> Out {
    let Some(key) = open_key(m) else {
        return Out::Pass;
    };
    let (x, y) = (e.x as usize, e.y as usize);
    let c = conn(m, &key);
    // A part of the top edge a click takes, lit under the pointer.
    let lit = c.box_y.and_then(|top| {
        let x = x.checked_sub(dock_x())?;
        (y == top)
            .then(|| c.edge_hits.iter().find(|h| x >= h.0 && x < h.1))
            .flatten()
            .map(|h| (h.0, h.1))
    });
    let edge = c.edge_lit != lit;
    c.edge_lit = lit;
    let at = c.box_y.and_then(|top| {
        let rows = c.drawn.rows();
        let x0 = dock_x() + 2;
        (y > top && y <= top + rows && x >= x0 && x < dock_x() + c.drawn.w).then(|| {
            let mut b = c.drawn.clone();
            b.text = c.input.text.clone();
            b.cursor = c.input.pos;
            b.at(y - top - 1, x as isize - dock_x() as isize)
        })
    });
    if c.input.hover(at) || edge {
        Out::Draw
    } else {
        Out::Pass
    }
}

/// What a click at x, y takes on the top edge of the box drawn from row
/// top (dock_x's columns in).
fn edge_hit(c: &super::Conn, top: usize, x: usize, y: usize) -> Option<super::dock::EdgeAct> {
    let x = x.checked_sub(dock_x())?;
    (y == top)
        .then(|| c.edge_hits.iter().find(|h| x >= h.0 && x < h.1))
        .flatten()
        .map(|h| h.2)
}

/// The column the dock's box starts at.
pub fn dock_x() -> usize {
    super::dock::INDENT
}
