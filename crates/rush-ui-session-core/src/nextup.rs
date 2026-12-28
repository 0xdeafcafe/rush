//! After you answer a card, who's waiting next: how many more agents want
//! an answer, and the name and question of the one ctrl+n goes to
//! or a click goes to (needsjump.rs), on a row of its own under what you sent. It's there
//! until you type or leave the conversation. Rust-only.

use rush_core::text::Line;

use super::core;
use crate::model::Model;
use crate::style::*;
use rush_ui_base::turnwants::{needs_you_of, wants_of};

/// You answered a card in session key: with its conversation open, the
/// next is offered there.
pub fn answered(m: &mut Model, key: &str) {
    let here = m.session.as_ref().is_some_and(|v| v.key == key);
    core(m).answered = here.then(|| key.to_string());
}

/// The row for session key's dock, w wide. None until you've answered
/// there, once you type, and with nobody else waiting.
pub fn row(m: &mut Model, key: &str, typed: bool, w: usize) -> Option<Line> {
    if core(m).answered.as_deref() != Some(key) || typed {
        core(m).answered = None;
        return None;
    }
    // Showing one session alone, there's nowhere to go.
    if (m.ext.calls.hosted_alone())(m) {
        return None;
    }
    let (n, next, name) = m.waiting_elsewhere()?;
    let mut what = name;
    if let Some(q) = asked(m, &next) {
        what.push_str(&format!(": \"{q}\""));
    }
    let mut l = line([sp(format!("{n} more waiting"), YELLOW), sp(" · ", DIM)]);
    join(&mut l, crate::paint::pairs_line(&[("ctrl+n", &what)]));
    Some(fit(l, w))
}

/// What the agent with row key asks, in its own words where it has any.
fn asked(m: &Model, key: &str) -> Option<String> {
    let a = m.agents.iter().find(|a| a.key == key)?;
    let n = needs_you_of(m.now, a, &wants_of(m, a))?;
    let said = if n.kind == "decision" && !n.text.is_empty() {
        &n.text
    } else {
        &n.reason
    };
    let said = one_line(said.strip_prefix("asks:").unwrap_or(said).trim());
    (!said.is_empty()).then_some(said)
}
