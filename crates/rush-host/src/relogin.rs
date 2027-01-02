//! Telling the rush sessions that new ones run as another login now: each
//! moves once it can, and one a usage limit stopped carries on. After
//! Go's internal/ui/logins.go (reloginHosts :385, stillLimited :659) and
//! internal/host/host.go (MarkMoved). A view does it when it switches, a
//! session's host when it does (server/limitmove.rs).

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use rush_core::time::Ms;
use rush_core::usage::Reading;
use rush_fleet::LoginView;
use serde_json::json;

use crate::events::log_event;
use crate::paths::moved_path;
use crate::replace::{IDLE_EVERY, busy, replace_host, replace_when_idle};
use crate::wire::{Config, Info};

/// Leaves the mark sessions started on their login before it read: they
/// move to the login in use when they next start (host.MarkMoved).
pub fn mark_moved() {
    let p = moved_path();
    if let Ok(f) = std::fs::File::create(&p) {
        let _ = f.set_modified(SystemTime::now());
    }
}

/// Starts a session's host (host.Spawn): rush's own `rush host run`; a
/// test's runs in its own process.
pub type HostSpawn = fn(Config) -> Result<Config, String>;

/// `rush host run` for a session, detached.
pub fn host_spawn(c: Config) -> Result<Config, String> {
    crate::spawn(c).map_err(|e| e.to_string())
}

/// Tells every rush session in the folder named root that it's signed in
/// as another account now; how many a usage limit had stopped, and how
/// many move over once their turn ends (an idle one does at once). A host
/// from before rush could switch can't be told: it's replaced by a new
/// one on the same conversation, started with spawn, at once when idle
/// and once its turn is done when busy. One whose profile waits at a
/// limit is moved all the same but left to wait; one running on a login
/// in roomy (by id) that no limit stopped stays on it (reloginHosts). One
/// that pays with its environment's credentials isn't told, nor one a
/// limit stopped on a model the login in use, read as in_use, is out of:
/// it would only stop again.
pub fn relogin_hosts(
    root: &str,
    c: &rush_state::Config,
    roomy: &BTreeMap<String, String>,
    in_use: &Reading,
    spawn: HostSpawn,
) -> (usize, usize) {
    relogin_some(root, c, roomy, in_use, spawn, |_| true)
}

/// relogin_hosts for only the sessions on one of the logins agent's logins
/// that a usage limit stopped: how many carry on. The others are left to
/// move when they next start, or once their cache has cooled. Rust-only.
pub fn carry_on_stopped(
    root: &str,
    c: &rush_state::Config,
    in_use: &Reading,
    spawn: HostSpawn,
) -> usize {
    let stopped = |i: &Info| i.limit.is_some() && !i.login.is_empty();
    relogin_some(root, c, &BTreeMap::new(), in_use, spawn, stopped).0
}

/// relogin_hosts for the sessions which picks.
pub fn relogin_some(
    root: &str,
    c: &rush_state::Config,
    roomy: &BTreeMap<String, String>,
    in_use: &Reading,
    spawn: HostSpawn,
    which: impl Fn(&Info) -> bool,
) -> (usize, usize) {
    // Each on a thread of its own: told one after another, each taking
    // seconds to stop and start, a switch of four took 18 s to say it had
    // happened, the sessions failing meanwhile. Rust-only.
    let dirs = rush_state::thread_dirs();
    std::thread::scope(|s| {
        let all: Vec<_> = crate::client::list()
            .into_iter()
            .filter(|i| which(i))
            .map(|info| {
                let dirs = dirs.clone();
                s.spawn(move || {
                    rush_state::set_thread_dirs(dirs);
                    relogin_host(info, root, c, roomy, in_use, spawn)
                })
            })
            .collect();
        all.into_iter()
            .filter_map(|t| t.join().ok())
            .fold((0, 0), |(r, w), (dr, dw)| (r + dr, w + dw))
    })
}

/// relogin_hosts for one session: whether it resumed, and whether it
/// moves once its turn ends, as counts.
fn relogin_host(
    info: Info,
    root: &str,
    c: &rush_state::Config,
    roomy: &BTreeMap<String, String>,
    in_use: &Reading,
    spawn: HostSpawn,
) -> (usize, usize) {
    if (info.account != root && !info.account.is_empty())
        || info.state == "stopped"
        || info.is_remote()
        || info.own_pay
    {
        return (0, 0); // not here, or on credentials of its own
    }
    if let Some(name) = roomy.get(&info.login)
        && info.limit.is_none()
    {
        log_event(
            &info.id,
            "relogin",
            json!({"account": root, "how": "stays", "login": name, "why": "its own login still has room"}),
        );
        return (0, 0);
    }
    if info.limit.is_some() && in_use.out_for(&info.model) {
        log_event(
            &info.id,
            "relogin",
            json!({"account": root, "how": "none", "why": "the login in use is out of its model"}),
        );
        return (0, 0);
    }
    let wait = info.limit.is_some()
        && c.profile_for(&info.cwd, &info.profile).limit() == rush_state::profiles::LIMIT_WAIT;
    if !info.homes && (info.kind.is_empty() || info.kind == rush_state::LOGINS_KIND) {
        if busy(&info) {
            log_event(
                &info.id,
                "relogin",
                json!({"account": root, "how": "replace once idle", "why": "a host from before homes, busy"}),
            );
            // On a thread of its own, in this one's rush folder.
            let (id, home, cache) = (info.id.clone(), rush_state::dir(), rush_state::cache_dir());
            let _ = std::thread::Builder::new()
                .name("replace-when-idle".into())
                .spawn(move || {
                    rush_state::set_thread_dir(Some(home));
                    rush_state::set_thread_cache_dir(Some(cache));
                    replace_when_idle(&id, IDLE_EVERY, &spawn);
                });
            return (0, 1);
        }
        let resumed = replace_host(&info, !wait, &spawn).is_ok() && info.limit.is_some() && !wait;
        return (usize::from(resumed), 0);
    }
    if wait {
        log_event(
            &info.id,
            "relogin",
            json!({"account": root, "how": "none", "why": "its profile waits at a limit"}),
        );
        return (0, 0);
    }
    if info.sleeping {
        return (0, 0); // no host to tell: it starts in the new home when woken
    }
    let cl = match crate::client::Client::dial(&info.id) {
        Ok(cl) => cl,
        Err(e) => {
            log_event(
                &info.id,
                "relogin",
                json!({"account": root, "how": "relogin", "err": e.to_string()}),
            );
            return (0, 0);
        }
    };
    let mut err = cl.relogin().err().map(|e| e.to_string());
    let mut how = "relogin";
    if err.is_none() && info.limit.is_some() && still_limited(&info) {
        how = "relogin, then restart its agent and host";
        cl.close();
        err = crate::client::restart_agent(&info.id, crate::server::LIMIT_CONTINUE)
            .err()
            .map(|e| e.to_string());
    }
    log_event(
        &info.id,
        "relogin",
        json!({"account": root, "how": how, "limited": info.limit.is_some(), "err": err.clone().unwrap_or_default()}),
    );
    if err.is_some() {
        (0, 0)
    } else if info.limit.is_some() {
        (1, 0)
    } else if busy(&info) {
        (0, 1)
    } else {
        (0, 0)
    }
}

/// Says why session id, stopped by a limit on login from, goes to none of
/// logins, each as it reads for model. Rust-only.
pub fn log_no_login(id: &str, from: &str, logins: &[LoginView], model: &str, at: Ms) {
    let why: BTreeMap<&str, String> = logins
        .iter()
        .map(|l| (l.name.as_str(), why_not(l, model, at)))
        .collect();
    log_event(id, "limit-no-login", json!({"from": from, "logins": why}));
}

fn why_not(l: &LoginView, model: &str, at: Ms) -> String {
    if l.borrowed {
        return "borrowed".into();
    }
    if !l.usage.problem.is_empty() {
        return l.usage.problem.clone();
    }
    if l.usage.out_for(model) {
        return format!("out of {model} until its limit resets");
    }
    if l.quota.fetched_at == 0 {
        return "never read".into();
    }
    let mins = (at - l.quota.fetched_at) / 60_000;
    format!("{:.0}% used, read {mins} min ago", l.quota.used(""))
}

/// Waits up to 3 s for a session a limit stopped, as was says, to carry on
/// (stillLimited). One that runs on another login by then has, though a
/// limit of that one stopped it again.
fn still_limited(was: &Info) -> bool {
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(100));
        if crate::client::list()
            .iter()
            .any(|i| i.id == was.id && (i.limit.is_none() || i.login != was.login))
        {
            return false;
        }
    }
    true
}
