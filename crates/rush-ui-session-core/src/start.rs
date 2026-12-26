//! Starting sessions rush hosts: a task typed in the Agents box, #new,
//! #use, the sheets and #ask all come here, and each starts through the
//! hosts the binary set ([`super::host::Hosts::start`]). Once the list
//! has the new session it's picked and opened, its box with the keys.
//! After Go's internal/ui/rushmode.go (startHosted :5341, configAs
//! :5392, sendHostedID :5419), keys.go (submit's start :850),
//! newcmd.go:51 (startAs: the account switched to first), setup.go:282
//! (accountSwitch), askrush.go:16 (askRush's config) and model.go:1056
//! (hostStartedMsg: select on load, the pane focused).

use rush_state::LOGINS_KIND;

use super::core;
use super::host::{Start, Started, hosts};
use crate::accounts::HostedStart;
use crate::accounts::StartOver;
use crate::accounts::{accounts, cfg};
use crate::frame::Out;
use crate::frame::editor::{extract_images, look_disk};
use crate::model::Model;
use crate::startdir::start_dir;
use rush_ui_accounts::rows::{account_rows, accounts_of, start_profile};
use rush_ui_accounts::setup::{next_start, start_id};

/// Lets the screens that start sessions start them here (set_hosts with
/// hosts that can).
pub fn install(m: &mut Model) {
    let a = accounts(m);
    a.starter = Some(starter);
    a.hosted_starter = Some(hosted_starter);
    // Switching a session, and a usage limit's hand-on, move them here.
    super::switch::install(m);
    // The cleanup agent starts here too (machinecare.go:313).
    m.kept::<rush_ui_projects_machine::CareStarter>().0 =
        Some(rush_ui_projects_machine::care_start_with_hosts);
    // Settings › Disk's Research now starts it in research mode (once per
    // process; the row shows from then on).
    rush_ui_settings::disk::on_research(rush_ui_projects_machine::research::research_now);
}

/// Accounts' starter: a session on o with msg in dir, once o's account is
/// switched to (startAs).
fn starter(m: &mut Model, o: &StartOver, msg: &str, dir: &str) -> Out {
    accounts(m).start_over = Some(o.clone());
    let (msg, dir) = (msg.to_string(), dir.to_string());
    switch_then(m, o, Box::new(move |m| start_hosted(m, &msg, &dir, None)))
}

/// #ask's start (askRush): in rush's folder, never in a worktree of its
/// own, with the guide in its system prompt.
fn hosted_starter(m: &mut Model, s: HostedStart) -> Out {
    let dir = s.dir.clone();
    let task = s.task.clone();
    start_hosted(m, &task, &dir, Some(s))
}

/// Enter in the Agents box with a task (submit): a new session, on what
/// the next one starts as, in the folder new ones start in. A / command
/// isn't a task.
pub fn submit(m: &mut Model, text: &str) -> Out {
    if !hosts(m).can_start() {
        return Out::Pass;
    }
    let dir = start_dir(m);
    start_hosted(m, text, &dir, None)
}

/// o's account switched to first, when it names one other than the one
/// in use, then then (accountSwitch, then the start in sequence).
pub fn switch_then(m: &mut Model, o: &StartOver, then: Then) -> Out {
    if o.account.is_empty() {
        return then(m);
    }
    let want = rush_ui_accounts::setup::name_word(&o.account);
    let row = accounts_of(&account_rows(m), &o.kind)
        .into_iter()
        .find(|r| !r.current && rush_ui_accounts::setup::name_word(&r.name(m)) == want);
    let Some(r) = row else {
        return then(m);
    };
    match r.login {
        None => rush_ui_accounts::keys::switch_account_then(m, r.acct, "", then),
        Some(l) => match rush_ui_accounts::keys::login_ops(m) {
            // The vault switches it in place in the background; what
            // starts as it waits till the new login is written.
            Some(ops) => (ops.switch_then)(m, l.login.clone(), "", true, then),
            None => {
                m.flash_err(&format!(
                    "{}'s logins can't be switched from this rush yet · start it on the one in use",
                    crate::look::harness_name(&m.reg, LOGINS_KIND)
                ));
                Out::Draw
            }
        },
    }
}

/// What runs once an account switch is done.
pub type Then = crate::accounts::AfterSwitch;

/// A new rush-mode session in dir with text its first message: the model,
/// effort and mode Settings gives its agent, or the start picked for this
/// one session; ask is #ask's (startHosted).
pub fn start_hosted(m: &mut Model, text: &str, dir: &str, ask: Option<HostedStart>) -> Out {
    let text = rush_ui_session_cards::mention::with_mentions(m, text.trim(), "");
    // The Agents box's images first, each [Image #N] where it was put,
    // then any path still typed out (rushmode.go:5342-5345).
    let (text, mut images) = m.imgs.resolve(&text);
    let (text, typed) = extract_images(&text, &look_disk);
    images.extend(typed);
    // Each agent starts with what its own Settings page says, or what the
    // start sheet picked for this one session.
    let next = next_start(m, dir);
    // A file tagged with @ goes as its plain path to a harness that
    // doesn't read @path.
    let text = rush_ui_session_cards::mentionfiles::send_files(&m.reg, &next.kind, dir, &text);
    let why = m.reg.unreadable(&next.kind, &next.model, &images);
    if !why.is_empty() {
        m.flash_err(&why);
        return Out::Draw;
    }
    let mut s = config_as(m, &next, dir);
    s.prompt = text;
    s.images = images;
    s.profile = if next.profile.is_empty() {
        start_profile(m, dir).name
    } else {
        next.profile.clone()
    };
    let project = rush_fleet::main_checkout(dir);
    s.own_worktree = cfg(m).own_worktree(&project);
    if let Some(a) = ask {
        if !a.name.is_empty() {
            s.name = a.name;
        }
        s.own_worktree = a.own_worktree;
        s.system_prompt = a.system_prompt;
    }
    m.imgs = Default::default();
    let a = accounts(m);
    a.profile.clear(); // a profile picked with #preset is for one session
    a.start_over = None; // and a start picked on the sheet
    m.flash("starting a new session…");
    let h = hosts(m);
    m.later(move || h.start(&s), started);
    Out::Draw
}

/// A new session in dir as o starts it, with what Settings gives its
/// agent for the rest (configAs).
pub fn config_as(m: &Model, o: &StartOver, dir: &str) -> Start {
    let c = cfg(m);
    let d = &c.dispatch;
    let mut s = Start {
        kind: o.kind.clone(),
        cwd: dir.to_string(),
        model: o.model.clone(),
        effort: o.effort.clone(),
        permission_mode: d.resolved(&start_id(&m.reg, o), &o.kind).mode,
        billing: o.billing.clone(),
        ..Start::default()
    };
    if o.mode_set {
        s.permission_mode = o.mode.clone();
    }
    if o.kind == LOGINS_KIND {
        // Dispatch's own settings are this agent's, and its account the
        // one switched in.
        let f = c.active_account();
        s.account = Some((f.name, f.config_dir));
        s.limit_mode = d.on_limit.clone();
        s.lean = d.quick_start();
    }
    s
}

/// A session started, or why not (hostStartedMsg): picked once a reading
/// of the list has it, its box with the keys.
pub fn started(m: &mut Model, r: Result<Started, String>) -> Out {
    let st = match r {
        Ok(st) => st,
        Err(e) => {
            m.fail(&e);
            return Out::Draw;
        }
    };
    if (m.ext.calls.hosted_id())(m).is_some() {
        // It's in Agents; the hosted view stays on its own session
        // (model.go:1057).
        m.flash(&format!("started {} · it's in rush's Agents", st.name));
        return Out::Draw;
    }
    core(m).select_on_load = rush_state::dir::key(&st.acct, &format!("a:{}", st.id));
    m.flash(&format!("started {}", st.name));
    pick_started(m);
    Out::Draw
}

/// After each reading of the list: the session just started, once it's
/// in the list, picked and opened (selectOnLoad).
pub fn pick_started(m: &mut Model) {
    // A retired session open here stays a row while it's open (Emeritus).
    super::emeritus::keep_open(m);
    // A spawned agent opened as a session of its own, once it's a row
    // (spawned::open_session; Rust-only).
    let id = core(m).open_on_load.clone();
    if !id.is_empty()
        && let Some(a) = m.agents.iter().find(|a| a.rush && a.job.id == id)
    {
        let key = a.key.clone();
        core(m).open_on_load.clear();
        super::menubar_jump::jump_to(m, key);
    }
    let key = core(m).select_on_load.clone();
    if key.is_empty() {
        return;
    }
    let Some(i) = m.agents.iter().position(|a| a.key == key) else {
        return;
    };
    core(m).select_on_load.clear();
    // Started here while the list shows another machine: shown, not
    // hidden by it.
    if !rush_ui_base::heads::shows(m, &m.agents[i]) {
        m.pick_head(rush_ui_base::heads::Pick::All);
    }
    if m.session.is_some() {
        m.session = None;
    }
    m.select(key);
    m.open(i);
    super::live::sync(m); // its host's link, now it's showing
}
