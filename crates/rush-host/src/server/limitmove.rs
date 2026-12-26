//! A session a usage limit stopped moves to another login and carries on,
//! with no view open to do it. The rules are the view's (rush-ui-accounts'
//! autoswitch.rs): the profile that waits, borrowed logins, the runaway
//! guard and rush-fleet's next_login. Rust-only.
//!
//! A turn that ends on a limit is the only thing that starts it: nothing
//! is watched and no timer waits. The limit is first kept with the
//! readings (LoginKeeper::ran_out), so its login reads as out to every
//! rush until it resets; that's what bounds the switches, one for each
//! login with room. Sessions stopped together take a lock one after
//! another: the first switches and tells the others, and one that finds
//! the login already switched only carries on.
//!
//! While a view that leads is open it does all this instead. A session
//! that pays with its environment's credentials (Homed::own_pay) has no
//! part in any of it: its limit isn't a saved login's.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use rush_core::adapter::Conn;
use rush_core::guard::{self, Acct, Sample};
use rush_core::time::{Ms, now};
use rush_core::usage;
use rush_fleet::{LoginView, login_views, next_login};
use rush_state::config::SWITCH_AT;
use rush_state::vault::{LimitHit, LoginKeeper};
use rush_state::{Config, LOGINS_KIND};
use serde_json::json;

use super::{Host, State, same_conn};
use crate::events::{log, log_event};
use crate::relogin::{carry_on_stopped, host_spawn, mark_moved};

type Keeper = Arc<dyn LoginKeeper>;

impl Host {
    /// A turn of conn's ended on a usage limit, saying said. moves: the
    /// session was due to move to the login in use, so it does.
    pub(super) fn at_limit(&self, st: &State, conn: &Arc<dyn Conn>, said: &str, moves: bool) {
        let login = st.info.login.clone();
        let pays = st.cfg.kind == LOGINS_KIND && !login.is_empty() && !st.info.own_pay;
        let keeper = self.hooks.keeper.clone().filter(|_| pays);
        if keeper.is_none() && !moves {
            return;
        }
        let limited = st.limited.clone().unwrap_or_default();
        let model = if st.info.model.is_empty() {
            &st.cfg.model
        } else {
            &st.info.model
        };
        let hit = LimitHit {
            window: limited.window,
            resets_at: limited.resets_at,
            said: said.to_string(),
            model: model.clone(),
        };
        let (h, conn) = (self.clone(), conn.clone());
        self.go("limit", move |_| {
            if let Some(k) = &keeper {
                k.ran_out(&readings_path().to_string_lossy(), &login, &hit);
            }
            if moves {
                h.relogin_from(conn);
            } else if let Some(k) = keeper {
                h.leave_login(&k, conn, &login, &hit.model);
            }
        });
    }

    /// Moves the session off conn's login, while conn is still its agent.
    fn relogin_from(&self, conn: Arc<dyn Conn>) {
        let st = self.lock();
        if same_conn(&st.conn, &Some(conn.clone())) {
            self.relogin(st, Some(conn));
        }
    }

    /// Carries the session on under a login with room, making it the one
    /// new sessions run as unless it is already. With none, it stays
    /// stopped as it is.
    fn leave_login(&self, k: &Keeper, conn: Arc<dyn Conn>, ran_on: &str, model: &str) {
        let c = rush_state::Store::load().config;
        let (id, wait) = {
            let st = self.lock();
            let p = c.profile_for(&st.cfg.cwd, &st.cfg.profile);
            (
                st.cfg.id.clone(),
                p.limit() == rush_state::profiles::LIMIT_WAIT,
            )
        };
        let theirs = || rush_state::instances::led();
        if wait || theirs() {
            return;
        }
        let _one = one_at_a_time();
        let stopped = {
            let st = self.lock();
            same_conn(&st.conn, &Some(conn.clone())) && st.info.limit.is_some() && !st.stopping
        };
        if !stopped || theirs() {
            return; // told to carry on meanwhile, or a view's to move
        }
        let path = readings_path().to_string_lossy().into_owned();
        let in_use = k.login_in_use(&c);
        let has_model = |l: &LoginView| !k.out_for(&path, &l.id, model);
        let kept = read(k, &c, &path, &in_use, true);
        if in_use != ran_on
            && let Some(l) = kept.iter().find(|l| l.current)
            && l.quota.room("", usage::LEAD, now())
            && has_model(l)
        {
            log_event(
                &id,
                "limit-carry-on",
                json!({"from": ran_on, "to": l.name, "why": "the login in use has room"}),
            );
            self.relogin_from(conn);
            return;
        }
        let mut logins = read(k, &c, &path, &in_use, false);
        let at = now();
        let over = past_pace(&c, &logins, at);
        logins.retain(|l| l.current || has_model(l) && !over.contains(&guard_id(l)));
        while let Some(to) = next_login(&logins, true, at) {
            match switch(k, &c, &to) {
                Ok(()) => return,
                Err(e) => log_event(&id, "limit-switch-failed", json!({"to": to.name, "err": e})),
            }
            logins.retain(|l| l.id != to.id);
        }
        let why: BTreeMap<String, String> = read(k, &c, &path, &in_use, true)
            .iter()
            .map(|l| (l.name.clone(), why_not(l, at)))
            .collect();
        log_event(
            &id,
            "limit-no-login",
            json!({"from": ran_on, "logins": why}),
        );
    }
}

/// Makes to the login new sessions run as, and has the sessions a limit
/// stopped carry on in it.
fn switch(k: &Keeper, c: &Config, to: &LoginView) -> Result<(), String> {
    const WHY: &str = "a session hit a usage limit";
    if rush_core::dryrun::would("switch-login", &to.name, WHY) {
        return Ok(());
    }
    let root = c.active_account().name;
    let mut f =
        json!({"from": root, "to": to.name, "why": WHY, "by": "a session's host", "move": true});
    if let Err(e) = k.use_login(c, &to.login) {
        f["err"] = e.to_string().into();
        log("login-switch", f);
        return Err(e.to_string());
    }
    match k.ready_login(c) {
        Ok(true) => f["renewed"] = true.into(),
        Err(e) => f["renewErr"] = e.into(),
        Ok(false) => {}
    }
    mark_moved();
    f["resumed"] = carry_on_stopped(&root, c, host_spawn).into();
    log("login-switch", f);
    Ok(())
}

/// Every saved login with its plan's reading: as kept, or read again where
/// it's old. Each is read on a thread of its own, as one that doesn't
/// answer takes its whole deadline.
fn read(k: &Keeper, c: &Config, path: &str, in_use: &str, offline: bool) -> Vec<LoginView> {
    let dirs = rush_state::thread_dirs();
    let fetched = std::thread::scope(|s| {
        let all: Vec<_> = c
            .logins
            .iter()
            .map(|l| {
                let dirs = dirs.clone();
                s.spawn(move || {
                    rush_state::set_thread_dirs(dirs);
                    (l.usage_key(), k.refresh_login(path, c, l, offline))
                })
            })
            .collect();
        all.into_iter().filter_map(|t| t.join().ok()).collect()
    });
    login_views(c, in_use, in_use, &fetched, now())
}

/// The logins past their pace, by the runaway guard's ids, while it's on.
fn past_pace(c: &Config, logins: &[LoginView], at: Ms) -> std::collections::HashSet<String> {
    let Some(pace) = c.guard.settings().pace else {
        return Default::default();
    };
    let accts: Vec<_> = logins
        .iter()
        .map(|l| {
            let week = l.quota.weekly().filter(|w| w.resets_at != 0);
            (
                Acct {
                    id: guard_id(l),
                    out: l.quota.used("") >= SWITCH_AT,
                    borrowed: l.borrowed,
                    current: l.current,
                    ..Acct::default()
                },
                week.map(|w| Sample(l.quota.fetched_at, w.percent, w.resets_at)),
            )
        })
        .collect();
    guard::past_pace(&rush_state::dir(), &accts, &pace, at)
}

fn guard_id(l: &LoginView) -> String {
    format!("{LOGINS_KIND}:{}", l.id)
}

/// Why l wasn't moved to, for the events.
fn why_not(l: &LoginView, at: Ms) -> String {
    if l.borrowed {
        return "borrowed".into();
    }
    if !l.usage.problem.is_empty() {
        return l.usage.problem.clone();
    }
    if l.quota.fetched_at == 0 {
        return "never read".into();
    }
    let mins = (at - l.quota.fetched_at) / 60_000;
    format!("{:.0}% used, read {mins} min ago", l.quota.used(""))
}

/// Where every rush and session shares the logins' readings.
fn readings_path() -> PathBuf {
    rush_state::dir().join("usage.json")
}

/// Waits for the lock on switching logins, across every session's host;
/// held until dropped. Without one to be had it holds nothing.
fn one_at_a_time() -> Option<std::fs::File> {
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(rush_state::dir().join("logins.lock"))
        .ok()?;
    f.lock().ok()?;
    Some(f)
}

#[cfg(test)]
#[path = "limitmove_tests.rs"]
mod tests;
