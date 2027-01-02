//! The plans' limits read again every few minutes, off the UI thread, so
//! the meters move: the logins agent's plan through its adapter's
//! PlanReader (into usage.json), every other agent's account in use
//! through its QuotaSource (into quotas.json), both shared with every
//! rush and session. After Go's internal/ui/model.go:613 (fetchUsage),
//! agentquota.go:26 (fetchQuotas, with each kept sign-in of an agent
//! whose QuotaSource reads any account's: AnyAccountQuota, :39) and
//! logins.go:80 (fetchLoginUsage: every saved login but the one in use,
//! through the logins agent's RefreshLogin, adapters/claude/logins.go:159,
//! which the binary hands in with [`set_login_refresher`]).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use rush_core::adapter::{Account, AdapterRef, Profile};
use rush_core::time::Ms;
use rush_core::usage::{self, EVERY, Reading};
use rush_state::{Config, Login};

use crate::accounts::cfg;
use crate::frame::Out;
use crate::look::LOGINS_KIND;
use crate::model::Model;
use rush_ui_accounts::rows::{agent_order, profile_of, sign_in_account};

/// Reads a saved login's plan usage into the readings shared through
/// path (state.LoginKeeper's RefreshLogin): the logins agent's.
pub type LoginRefresher = fn(path: &str, cfg: &Config, lg: &Login, offline: bool) -> Reading;

static REFRESH_LOGIN: OnceLock<LoginRefresher> = OnceLock::new();

/// Hands in how saved logins' usage is read: the binary's, once.
pub fn set_login_refresher(f: LoginRefresher) {
    let _ = REFRESH_LOGIN.set(f);
}

/// One agent's readings to take: its profile, and the accounts kept for
/// it when its QuotaSource reads any account's.
type Job = (AdapterRef, Profile, Vec<Account>);

/// When the limits were last read, and whether a read is out.
#[derive(Default)]
pub struct Fetch {
    at: Ms,
    /// Reads out.
    busy: u32,
    /// A wake-up for the next read is set (arm).
    armed: bool,
}

impl Fetch {
    /// Whether to read again at now: once the last is EVERY old and
    /// none is out; asked for (r), always, a read out or not, as Go's
    /// fetchUsage and fetchQuotas start one each time.
    fn due(&self, now: Ms, asked: bool) -> bool {
        asked || self.busy == 0 && now - self.at >= EVERY.as_millis() as Ms
    }
}

/// The network as the readings ask it: not while it's down, and each
/// failure said (netwatch).
struct Net;

impl usage::Network for Net {
    fn run(&self, job: &str) -> bool {
        rush_net::netwatch::run(job)
    }
    fn done(&self, job: &str, err: Option<&str>) {
        let e = err.map(std::io::Error::other);
        rush_net::netwatch::done(
            job,
            e.as_ref().map(|e| e as &(dyn std::error::Error + 'static)),
        );
    }
}

/// With each reading of the list, once the last read is EVERY old: every
/// agent's plan read again, then the accounts' readings taken in. Only
/// with a loop: a test or `--render` never asks the network.
pub fn on_fleet(m: &mut Model) {
    read_again(m, false);
    arm(m);
}

/// The limits read again every EVERY whether or not the list is: Go read
/// them on its tick, but the list here is read again only when something
/// changes, which an idle machine never does, and every account's row
/// aged into "not read since" while a sign-in nothing used ran out
/// unrenewed (a read is what renews one, oauth's or_renew). A wake-up of
/// the loop's own, one at a time, set by the first reading of the list;
/// each account is still asked at most once per EVERY, whoever asks.
/// Rust-only.
fn arm(m: &mut Model) {
    if m.sender().is_none() || m.ext.calls.hosted_id()(m).is_some() {
        return;
    }
    let st = m.kept::<Fetch>();
    if st.armed {
        return;
    }
    st.armed = true;
    // A second past it, so the read it wakes for is due by the clock too.
    m.after(EVERY + std::time::Duration::from_secs(1), |m| {
        m.kept::<Fetch>().armed = false;
        read_again(m, false);
        arm(m);
        Out::Idle
    });
}

/// Whether the plans' limits have been read once since rush started,
/// none still out.
pub fn fetched_once(m: &Model) -> bool {
    m.kept
        .peek::<Fetch>()
        .is_some_and(|f| f.at != 0 && f.busy == 0)
}

/// Every agent's plan read again, when due or asked (r).
fn read_again(m: &mut Model, asked: bool) {
    // Hosted never fetches usage or quotas by itself (model.go:556,
    // :1125): the window that leads does. Asked there, it reads them: what
    // another window read less than EVERY ago is kept (usage::refresh), and
    // a sign-in is renewed only by the one that leads (lead::renews).
    if m.sender().is_none() || !asked && m.ext.calls.hosted_id()(m).is_some() {
        return;
    }
    // Before rush's config is loaded there are no logins to read: a round
    // started then would leave them for the next, EVERY later.
    if crate::accounts::loaded_config(m).is_none() {
        return;
    }
    let now = rush_core::time::now();
    let st = m.kept::<Fetch>();
    if !st.due(now, asked) {
        return;
    }
    st.at = now;
    let c = cfg(m).clone();
    let jobs: Vec<Job> = agent_order(m)
        .into_iter()
        .filter(|a| a.plan_reader().is_some() || a.quota_source().is_some())
        .filter_map(|a| {
            let kept = if a.reads_any_account() {
                c.sign_ins_of(a.kind().as_str())
                    .iter()
                    .map(sign_in_account)
                    .collect()
            } else {
                Vec::new()
            };
            profile_of(m, &a).map(|p| (a, p, kept))
        })
        .collect();
    // Every saved login. Go left out the one in use, read through
    // ~/.claude; but after a switch the login in use runs in a home of
    // its own while ~/.claude stays signed in as the old one, so it was
    // never read here (logins.rs refresh_logins, which r runs, says the
    // same). Each is asked at most once per EVERY whichever way it's
    // read, so the one ~/.claude does hold costs nothing more. Rust-only.
    let logins: Vec<Login> = c.logins.clone();
    let fresh = if rush_ui_base::lead::renews(m)() {
        keep_fresh_jobs(m)
    } else {
        Vec::new()
    };
    // Each account on its own, shown as it lands: one whose sign-in is dead
    // or whose provider is slow holds none of the others. Rust-only: Go
    // read them one after another, and showed them once all were in.
    for job in jobs {
        read_one(m, move || read_job(&job));
    }
    let c = std::sync::Arc::new(c);
    for lg in logins {
        let c = c.clone();
        read_one(m, move || read_login(&c, &lg));
    }
    if !fresh.is_empty() {
        m.later(move || keep_fresh(&fresh), |_, ()| Out::Idle);
    }
}

/// One account's limits read off the UI thread, then taken in.
fn read_one(m: &mut Model, read: impl FnOnce() -> Got + Send + 'static) {
    m.kept::<Fetch>().busy += 1;
    m.later(read, |m, got| {
        let st = m.kept::<Fetch>();
        st.busy = st.busy.saturating_sub(1);
        // What each read said, why it failed included, kept as Go's
        // usageMsg and quotaMsg keep it: the shared files only hold the
        // good ones.
        for (k, u) in got.readings {
            crate::accounts::set_fetched(m, k, u);
        }
        crate::accounts::set_quotas(m, got.quotas);
        rush_ui_accounts::state::read(m);
        Out::Idle
    });
}

/// Every agent's plan read again now, whenever the last read was
/// (Models › Providers' r: fetchUsage and fetchQuotas). Each reading
/// younger than usage::EVERY is still kept, as usage::refresh keeps it.
pub fn fetch_now(m: &mut Model) {
    read_again(m, true);
}

/// A saved login's plan usage read again, into usage.json
/// (fetchLoginUsage): what the read said, by its reading key.
fn read_login(cfg: &Config, lg: &Login) -> Got {
    let mut got = Got::default();
    if let Some(refresh) = REFRESH_LOGIN.get() {
        let path = rush_state::dir().join("usage.json");
        got.readings.push((
            lg.usage_key(),
            refresh(&path.to_string_lossy(), cfg, lg, false),
        ));
    }
    got
}

/// What a read said: the logins' plans by reading key, every
/// other account's limits by key (usageMsg, quotaMsg).
#[derive(Default)]
struct Got {
    readings: Vec<(String, Reading)>,
    quotas: HashMap<String, usage::Quota>,
}

/// One agent's limits read again: the logins agent's plan, each account
/// kept for an agent that reads any account's, or the one in use.
fn read_job((ad, p, kept): &Job) -> Got {
    let mut got = Got::default();
    let dir = rush_state::dir();
    let quotas: PathBuf = dir.join("quotas.json");
    if ad.kind().as_str() == LOGINS_KIND {
        if let Some(pr) = ad.plan_reader() {
            let u = pr.refresh_plan(&dir.join("usage.json").to_string_lossy(), p, false);
            got.readings.push((reading_key(p, &u), u));
        }
        return got;
    }
    let Some(src) = ad.quota_source() else {
        return got;
    };
    if !kept.is_empty() {
        // It reads any account's: each kept one by its own key.
        for a in kept {
            let q = usage::refresh(&quotas, &a.key, false, &Net, || {
                src.quota(p, a).map_err(|e| e.to_string())
            });
            got.quotas.insert(a.key.clone(), q);
        }
        return got;
    }
    let key = rush_host::kind::quota_key(p);
    let a = Account {
        kind: p.kind.clone(),
        ..Account::default()
    };
    let q = usage::refresh(&quotas, &key, false, &Net, || {
        src.quota(p, &a).map_err(|e| e.to_string())
    });
    if !q.account.is_empty() && q.problem.is_empty() && q.fetched_at != 0 {
        // Kept as the account's too, for when it's no longer the one in
        // use.
        let older = usage::load(&quotas)
            .get(&q.account)
            .is_none_or(|old| old.fetched_at < q.fetched_at);
        if older {
            let _ = usage::record(&quotas, &q.account.clone(), &q);
        }
        got.quotas.insert(q.account.clone(), q.clone());
    }
    got.quotas.insert(key, q);
    got
}

/// Each agent that keeps accounts, with its profiles and the accounts
/// kept for it (keep_fresh).
type FreshJob = (AdapterRef, Vec<Profile>, Vec<Account>);

fn keep_fresh_jobs(m: &Model) -> Vec<FreshJob> {
    let c = cfg(m);
    agent_order(m)
        .into_iter()
        .filter(|a| a.kind().as_str() != LOGINS_KIND && a.accounts().is_some())
        .filter_map(|a| {
            let kept: Vec<Account> = c
                .sign_ins_of(a.kind().as_str())
                .iter()
                .map(sign_in_account)
                .collect();
            let profiles = m.reg.profiles_of(&a);
            (!kept.is_empty()).then_some((a, profiles, kept))
        })
        .collect()
}

/// Refreshes the kept sign-ins of accounts not in use once they've gone
/// unused long enough to lapse (Accounts::keep_fresh), off the UI thread.
/// Only the rush that leads does this, as only it refreshes Claude's.
fn keep_fresh(jobs: &[FreshJob]) {
    const JOB: &str = "keep sign-ins fresh";
    for (ad, profiles, kept) in jobs {
        let Some(ac) = ad.accounts() else { continue };
        for a in kept {
            if !rush_net::netwatch::run(JOB) {
                return;
            }
            let r = ac.keep_fresh(profiles, a);
            rush_net::netwatch::done(
                JOB,
                r.as_ref()
                    .err()
                    .map(|e| &**e as &(dyn std::error::Error + 'static)),
            );
        }
    }
}

// Where a reading is kept is the base's (the accounts read it too).
pub use crate::accounts::reading_key;

#[cfg(test)]
mod tests {
    use super::*;

    // settings_providers.go:271: r reads every limit again even while a
    // reading is out; the reading with the list waits for it and its time.
    #[test]
    fn r_reads_again_while_a_reading_is_out() {
        let now = 10 * EVERY.as_millis() as Ms;
        let out = Fetch {
            at: now - 1,
            busy: 1,
            ..Fetch::default()
        };
        assert!(out.due(now, true), "asked, it reads again");
        assert!(!out.due(now, false), "by itself, it waits");
        let old = Fetch {
            at: now - EVERY.as_millis() as Ms,
            ..Fetch::default()
        };
        assert!(old.due(now, false));
        let fresh = Fetch {
            at: now - 1,
            ..Fetch::default()
        };
        assert!(!fresh.due(now, false));
    }
}
