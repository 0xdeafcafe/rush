//! Who a provider is signed in as, said first on its page: signed in or
//! not, as whom and on which machine, then how its requests go and, when
//! the last of them failed, why and whether that matters now. One shape
//! for every provider paid by a subscription: those whose own program signs
//! in and says who it is (an adapter with an AccountSummaryReader: nothing
//! here to add for a new one), and those whose accounts rush keeps.

use rush_core::text::Line;
use rush_core::usage;
use rush_state::health;

use super::acct::{AcctRow, accounts, accounts_of, roughly};
use super::common::{reg, switches};
use super::config;
use crate::model::Model;
use crate::style::*;

/// What an agent's own sign-in says of itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signed {
    /// It hasn't answered yet.
    Checking,
    In,
    Out,
    /// It answered, and couldn't tell.
    Unknown,
}

/// Whether agent k is signed in, as its own program says.
pub fn signed(m: &Model, k: &str) -> Signed {
    let a = accounts();
    if !(a.why)(m, k).is_empty() {
        return Signed::Out;
    }
    match (a.summary)(m, k) {
        Some(s) if s.signed_in => Signed::In,
        Some(_) => Signed::Unknown,
        None if (a.signed_in)(m, k) => Signed::In,
        None => Signed::Checking,
    }
}

/// This machine, as its hostname names it: a sign-in is one machine's, and
/// rush may be open over ssh on another than the one you sit at.
fn here() -> String {
    static NAME: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(rush_remote::config::hostname);
    if NAME.is_empty() {
        return "this machine".into();
    }
    NAME.clone()
}

/// The account line, and under it what of its accounts needs you.
pub fn account_lines(m: &Model, k: &str, label: &dyn Fn(&str) -> Line) -> Vec<Line> {
    let mut l = label("account");
    let why = (accounts().why)(m, k);
    if switches(k) {
        let rows = accounts_of(&(accounts().rows)(m), k);
        if !why.is_empty() {
            l.spans.push(sp("✗ signed out", RED));
            l.spans.push(sp(format!(" on {} · {why}", here()), DIM));
            return vec![l];
        }
        if rows.is_empty() {
            return Vec::new(); // the section under it adds one
        }
        l.spans.push(sp("✓ signed in", GREEN));
        let mut s = match rows.len() {
            1 => format!(" · 1 account on {}", here()),
            n => format!(" · {n} accounts on {}", here()),
        };
        if let Some(r) = rows.iter().find(|r| r.current) {
            s.push_str(&format!(" · new sessions run on {}", r.name()));
        }
        l.spans.push(sp(s, DIM));
        let mut out = vec![l];
        let gone: Vec<String> = rows
            .iter()
            .filter(|r| signed_out(m, r))
            .map(AcctRow::name)
            .collect();
        if !gone.is_empty() {
            let mut l = label("");
            l.spans.push(sp(
                format!(
                    "! {} {} signing in again: {}",
                    gone.len(),
                    if gone.len() == 1 { "needs" } else { "need" },
                    gone.join(", ")
                ),
                YELLOW,
            ));
            out.push(l);
        }
        return out;
    }
    let s = (accounts().summary)(m, k).unwrap_or_default();
    match signed(m, k) {
        Signed::Checking => l.spans.push(sp("checking…", FAINT)),
        Signed::Out => {
            l.spans.push(sp("✗ signed out", RED));
            l.spans.push(sp(format!(" on {} · {why}", here()), DIM));
        }
        Signed::Unknown => {
            let says = if s.status.is_empty() || s.status == "unknown" {
                "doesn't say whether it's signed in".to_string()
            } else {
                s.status.clone()
            };
            l.spans.push(sp(says, YELLOW));
        }
        Signed::In => {
            l.spans.push(sp("✓ signed in", GREEN));
            let who = [&s.email, &s.name].into_iter().find(|w| !w.is_empty());
            if let Some(who) = who {
                l.spans.push(sp(format!(" as {who}"), TEXT));
            }
            l.spans.push(sp(format!(" · on {}", here()), DIM));
        }
    }
    let mut out = vec![l];
    if !s.plan.is_empty() {
        let mut l = label("plan");
        l.spans.push(sp(s.plan.clone(), DIM));
        out.push(l);
    }
    out
}

/// Whether an account's readings stopped on its sign-in, which only
/// signing in again puts right.
fn signed_out(m: &Model, r: &AcctRow) -> bool {
    let p = (accounts().problem)(m, r);
    !p.is_empty() && !p.contains(usage::EXPIRED) && usage::sign_in_problem(&p)
}

/// How agent k's requests go, as every rush session saw its turns end: a
/// line for each account failing now, else when one last answered. A
/// failure something has answered since isn't news, nor is a signed-out
/// one once it's signed in again: that one is said, and that it's over,
/// unless it gave no reason, which tells nothing.
pub fn health_lines(m: &Model, k: &str, label: &dyn Fn(&str) -> Line) -> Vec<Line> {
    let harness = reg().current_kind(k).0;
    // As read off the UI thread (read_health); with no loop to read it
    // on (tests, --render), here.
    let all = match m.kept.peek::<super::State>().and_then(|s| s.health.clone()) {
        Some(a) => a,
        None if m.sender().is_none() => health::load(),
        None => Default::default(),
    };
    let logins = &config(m).logins;
    let st = health::standing(&all, &harness, |acct| logins.iter().any(|l| l.id == acct));
    let back_in = !switches(k) && signed(m, k) == Signed::In;
    let (mut out, mut over) = (Vec::new(), None);
    for (acct, e) in &st.failing {
        let ago = roughly(m.now - e.failed.to_ms());
        if back_in && e.signed_out() {
            if e.error != rush_core::failure::UNSAID {
                over = Some((e.error.clone(), ago));
            }
            continue;
        }
        let mut l = label("health");
        l.spans.push(sp(format!("✗ {}", e.error), RED));
        let whose = logins
            .iter()
            .find(|l| l.id == *acct)
            .map(|l| format!(" · {}", l.name))
            .unwrap_or_default();
        l.spans
            .push(sp(format!("{whose} · failing, last {ago} ago"), DIM));
        out.push(l);
    }
    if !out.is_empty() {
        return out;
    }
    if let Some((error, ago)) = over {
        let mut l = label("health");
        l.spans.push(sp("✓ signed in again", GREEN));
        l.spans.push(sp(
            format!(" · the last failure, {ago} ago, was: {error}"),
            FAINT,
        ));
        out.push(l);
    } else if !st.answered.is_zero() {
        let mut l = label("health");
        l.spans.push(sp("✓ answering", GREEN));
        l.spans.push(sp(
            format!(
                " · last answer {} ago",
                roughly(m.now - st.answered.to_ms())
            ),
            FAINT,
        ));
        out.push(l);
    }
    out
}
