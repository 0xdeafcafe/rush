//! Moving new sessions to another Claude Code login before the one in use
//! runs out, when it's worth it (which login is next is rush-fleet's
//! next_login). After Go's internal/ui/logins.go (switchGap/earlyGap :57,
//! autoSwitch :240). And
//! every other agent's: switching to another of its accounts when the one
//! in use is nearly out (agentquota.go:90-114 checkLimits, nextAccount
//! :121, profiles.go:73 limitStopped), then handing on the conversations
//! a limit stopped (handoff.rs, agentquota.go:114, logins.go:277).
//!
//! The switch itself is the vault's ([`super::keys::LoginOps`], set by
//! [`super::logins`] with a loop running); carrying on the sessions a
//! limit stopped is [`super::state::Accounts::limit_stopped`]'s and
//! `relogin`'s (logins.rs's unless the screens that host sessions set
//! their own). Only the rush that leads switches on its own (`leads`);
//! with no view open, the host of a session a limit stopped does
//! (rush-host's server/limitmove.rs).

use rush_core::time::Ms;
use rush_fleet::{week, window_left as left};
use rush_state::profiles::LIMIT_WAIT;

use super::keys::{has_room, login_ops, on_borrowed, switch_account};
use super::look::LOGINS_KIND;
use super::rows::{AcctRow, account_rows, accounts_of, agent_order, roughly, switches};
use super::state::{LoginView, accounts, cfg, peek};
use crate::frame::Out;
use crate::model::Model;

const MIN: Ms = 60_000;
const HOUR: Ms = 60 * MIN;

/// How long after a switch rush waits before switching on its own again:
/// the readings of both logins need time to catch up (switchGap).
pub const SWITCH_GAP: Ms = 10 * MIN;
/// How long it waits before moving early, while the one in use still has
/// room (earlyGap).
pub const EARLY_GAP: Ms = HOUR;

// Which login is next is the fleet's: a session's host asks it too, with
// no view open (rush-host's server/limitmove.rs).
pub use rush_fleet::{AfterLimit, next_login};

// What the screens that host sessions set is the base's (crate::accounts).
pub use crate::accounts::{LimitStopped, LimitedOn, Relogin};

/// What a session on model that a limit stopped does next, by the rule its
/// host has too. Rust-only.
pub fn after_limit(m: &Model, model: &str) -> AfterLimit {
    let logins = &peek(m).logins;
    if logins.len() < 2 {
        return AfterLimit::Stay; // no other to have moved from or to
    }
    let now = m.clock.unwrap_or_else(rush_core::time::now);
    let over = |l: &LoginView| super::guard::over(m, LOGINS_KIND, &l.id);
    rush_fleet::after_limit(logins, model, over, now)
}

/// Whether this rush may switch logins now: only the one that leads does
/// (model.go:1100), one switch at a time.
fn switches_logins(m: &Model) -> bool {
    let a = peek(m);
    m.leads() && !a.hosted && !a.switching && a.store.is_some()
}

/// The sessions on the logins' folder a limit stopped.
fn limited_on(m: &Model) -> Vec<LimitedOn> {
    let f = peek(m).limit_stopped;
    f.map_or_else(Vec::new, |f| f(m, &cfg(m).active_account().name))
}

/// The id of the login in use.
fn in_use(m: &Model) -> &str {
    let mut logins = peek(m).logins.iter();
    logins.find(|l| l.current).map_or("", |l| l.id.as_str())
}

/// Whether a limit stopped other sessions than auto_switch last saw, or
/// the same ones on another login: the list may show one stopped only
/// after the reading its limit changed was looked at, or while a switch
/// was under way. Rust-only.
pub fn limits_changed(m: &Model) -> bool {
    let (login, seen) = &peek(m).limits_seen;
    if !switches_logins(m) {
        return false;
    }
    let limited = limited_on(m);
    &limited != seen || !limited.is_empty() && in_use(m) != login
}

/// Says of each of stay, sessions a limit stopped that no login has room
/// for, that it stays stopped: once, until it isn't one of them.
fn say_no_login(m: &mut Model, stay: &[LimitedOn], now: Ms) {
    let a = accounts(m);
    a.no_login.retain(|id| stay.iter().any(|s| &s.id == id));
    // Not before the login in use was read, or known out: nothing has room
    // until then.
    let known = |l: &&LoginView| {
        l.current
            && (l.quota.fetched_at != 0 || !l.usage.out.is_empty() || !l.usage.problem.is_empty())
    };
    let Some(from) = a.logins.iter().find(known).map(|l| l.id.clone()) else {
        return;
    };
    for s in stay {
        if a.no_login.insert(s.id.clone()) {
            rush_host::relogin::log_no_login(&s.id, &from, &a.logins, &s.model, now);
        }
    }
}

/// Moves new sessions to another login when the one in use is nearly out
/// of its 5-hour or weekly usage, or a rush session was stopped by a
/// limit on it, unless the default profile waits and so do the sessions a
/// limit stopped (autoSwitch). Called after each reading of the logins
/// that changed one, or once the sessions a limit stopped are others
/// (limits_changed).
pub fn auto_switch(m: &mut Model) -> Out {
    let now = m.clock.unwrap_or_else(rush_core::time::now);
    if !switches_logins(m) {
        return Out::Idle;
    }
    let root = cfg(m).active_account();
    let limited = limited_on(m);
    accounts(m).limits_seen = (in_use(m).to_string(), limited.clone());
    let a = peek(m);
    // What each does next; the sessions no login has room for wait for a
    // reset, and hold nothing else up.
    let (mut carry_on, mut switch, mut stay) = (false, None, Vec::new());
    for s in &limited {
        match after_limit(m, &s.model) {
            AfterLimit::CarryOn => carry_on = true,
            AfterLimit::Switch(to) => switch = switch.or(Some(*to)),
            AfterLimit::Stay => stay.push(s.clone()),
        }
    }
    let stopped = carry_on || switch.is_some();
    // A limit that stopped a session is proof, no reading to wait for: the
    // login it ran on is kept as out until it resets, so moving on from it
    // at once can't go back and forth.
    let out = a.logins.iter().find(|l| l.current).is_some_and(|l| {
        l.quota.used("") >= 100.0 || limited.iter().any(|s| l.usage.out_for(&s.model))
    });
    say_no_login(m, &stay, now);
    if !stay.is_empty() && !has_room(m) && super::handoff::hand_off_stopped(m) == Out::Draw {
        // The sessions whose profile hands on went to the next provider
        // (handOffStopped).
        return Out::Draw;
    }
    if now - peek(m).login_switched_at < SWITCH_GAP && !(stopped && out) {
        return Out::Idle;
    }
    if cfg(m).default_profile().limit() == LIMIT_WAIT && !stopped {
        return Out::Idle;
    }
    // An account the runaway guard has past its pace isn't one to move
    // to.
    let logins: Vec<LoginView> = peek(m)
        .logins
        .iter()
        .filter(|l| l.current || !super::guard::over(m, LOGINS_KIND, &l.id))
        .cloned()
        .collect();
    if carry_on {
        // Stopped under a login rush has switched away from since: the
        // one in use has room, so they carry on in it.
        let a = accounts(m);
        if now - a.resumed_at < MIN {
            return Out::Idle;
        }
        a.resumed_at = now;
        if rush_core::dryrun::would(
            "relogin-stopped",
            &root.name,
            "sessions a usage limit stopped carry on in the login in use, which has room",
        ) {
            return Out::Idle;
        }
        return match a.relogin {
            Some(f) => f(m, &root.name),
            None => Out::Idle,
        };
    }
    let Some(to) = switch.or_else(|| next_login(&logins, false, now)) else {
        return Out::Idle;
    };
    // Early: the one in use still has room, so only sessions that start
    // anew move; one with a warm cache stays until it cools.
    let early = !stopped && has_room(m);
    if early && (now - peek(m).login_switched_at < EARLY_GAP || on_borrowed(m)) {
        return Out::Idle; // a borrowed one you picked is kept until it runs low
    }
    let mut why = "a session hit a usage limit".to_string();
    for l in &logins {
        if !l.current || stopped {
            continue;
        }
        if has_room(m) {
            // Neither nearly out: to's room would be lost sooner.
            let (tw, lw) = (week(&to.quota), week(&l.quota));
            why = format!(
                "{}'s {:.0}% left resets in {}, {}'s in {}",
                to.name,
                100.0 - tw.as_ref().map_or(0.0, |w| w.percent),
                roughly(tw.map_or(0, |w| left(&w, now))),
                l.name,
                roughly(lw.map_or(0, |w| left(&w, now)))
            );
        } else {
            why = format!("{} was at {:.0}%", l.name, l.quota.used(""));
        }
    }
    if rush_core::dryrun::would(
        "switch-login",
        &to.name,
        &format!("{why}{}", if early { " (new sessions only)" } else { "" }),
    ) {
        accounts(m).login_switched_at = now; // as a switch would: not asked again at once
        return Out::Idle;
    }
    match login_ops(m) {
        Some(ops) => (ops.switch)(m, to.login, &why, !early),
        None => Out::Idle,
    }
}

/// Whether a rush session of agent k is stopped by a usage limit, under a
/// profile that moves on from it (limitStopped, profiles.go:73).
pub fn kind_limit_stopped(m: &Model, k: &str) -> bool {
    let c = cfg(m);
    m.agents.iter().any(|a| {
        a.rush
            && a.peer.is_empty()
            && a.kind.as_str() == k
            && a.job.detail.starts_with("usage limit")
            && c.profile_for(&a.job.cwd, &a.profile).limit() != LIMIT_WAIT
    })
}

/// The account of agent k's to switch to when the one in use is nearly
/// out, and why: the one with the most room, unless that's nearly out
/// too (nextAccount over k's rows, agentquota.go:121).
pub fn next_account(m: &Model, accts: &[AcctRow], now: Ms) -> Option<(AcctRow, String)> {
    use crate::accounts::MeterRow;
    let meters: Vec<MeterRow> = accts
        .iter()
        .enumerate()
        .map(|(i, r)| MeterRow {
            label: i.to_string(),
            q: r.q.clone(),
            kind: r.kind.clone(),
            name: r.name(m),
            current: r.current,
            ..MeterRow::default()
        })
        .collect();
    let (to, why) = (m.ext.calls.next_account())(&meters, now)?;
    let i: usize = to.label.parse().ok()?;
    Some((accts.get(i)?.clone(), why))
}

/// Switches each other agent to another of its accounts when the one in
/// use is nearly out, unless the default profile waits and no session a
/// limit stopped moves on; only the rush that leads does (checkLimits,
/// agentquota.go:90-114). Claude Code's logins are auto_switch's.
pub fn check_limits(m: &mut Model) -> Out {
    if !m.leads() {
        return Out::Idle;
    }
    let now = m.clock.unwrap_or_else(rush_core::time::now);
    let waits = cfg(m).default_profile().limit() == LIMIT_WAIT;
    let rows = account_rows(m);
    let mut out = Out::Idle;
    for ad in agent_order(m) {
        let k = ad.kind().0;
        if waits && !kind_limit_stopped(m, &k) {
            continue;
        }
        let at = peek(m).switched_at.get(&k).copied().unwrap_or(0);
        if k == LOGINS_KIND || !switches(m, &k) || now - at < SWITCH_GAP {
            continue;
        }
        let accts: Vec<AcctRow> = accounts_of(&rows, &k)
            .into_iter()
            .filter(|r| r.current || !super::guard::over(m, &r.kind, r.id()))
            .collect();
        if let Some((to, why)) = next_account(m, &accts, now) {
            accounts(m).switched_at.insert(k.clone(), now);
            if rush_core::dryrun::would("switch-account", &format!("{k}: {}", to.name(m)), &why) {
                continue;
            }
            out = switch_account(m, to.acct, &why);
        }
    }
    // Then conversations a limit stopped, under a profile that hands on,
    // go to the next provider once their own has no room (agentquota.go:114).
    if super::handoff::hand_off_stopped(m) == Out::Draw {
        out = Out::Draw;
    }
    out
}
