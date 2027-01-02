//! Settings › Updates: rush and each harness it runs, what's installed and
//! what's newest, and enter updates the one under the cursor. After Go's
//! internal/ui/settings_updates.go (updatesState :27, updatesCount :46,
//! checkHarnesses :61, recheckAfter :99, updateHarness :107, updatesPage
//! :215, updatesSections :219, updateKey :238, updateLine :253, rushRow
//! :265, harnessRow :310, hostsRow :337, goneNote :201, watchHosts
//! :143-200 as of 725b08b8, startStamp :45), reload.go:134 (watchBinary)
//! and internal/harnessup's Check :76 (which harnesses, and where their
//! programs really are).
//!
//! Installing a newer rush and reloading onto it are the commands #update
//! and #reload, run from here when they're registered. The sessions' hosts
//! on an older rush are counted with each reading of the list, every 30s
//! at most, off the UI; enter on Sessions (or #upgrade) moves them onto
//! the installed rush, and the rush that leads moves them by itself once
//! the new rush has settled. A move is in place: the host execs the new
//! rush, its agent running on (rush-host upgrade.rs, Rust-only); one in a
//! turn moves once it ends, and none is restarted.
//!
//! New in the port (no Go source): while a look runs, its rows say
//! "checking…" and keep the last newest version known, and r asks GitHub
//! again whatever rush kept; the Harnesses section says when the last look
//! ended; a view started on a newer rush than the last one ran says so
//! once as news (rush-state ranversion.rs); and the rush row shows what's
//! new, from its GitHub releases (rush-update notes.rs), in a sheet drawn
//! as the settings' HelpSheet is: a column of text that scrolls.

use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Instant;

use rush_host::client::Lister;
use rush_host::wire::BinStamp;

use rush_core::text::Line;
use rush_core::time::Ms;
use rush_harnessup::{Harness, State as Up, Status};
use rush_update::{Item, Notes, Release};

use super::common::reg;
use super::form::{Section, Setting};
use super::paint::{first_non_empty, trunc};
use super::{Page, State};
use crate::frame::overlayclick::MouseEv;
use crate::frame::sheet::sheet_title;
use crate::frame::{Out, Press, Sheet};
use crate::model::Model;
use crate::style::*;

/// What the page knows, all of it read off the UI (updatesState).
#[derive(Default)]
pub struct Updates {
    pub rows: Vec<Status>,
    pub checked: bool,
    pub checking: bool,
    /// Harnesses being updated, by kind.
    pub running: HashSet<String>,
    /// The newest rush, whether or not it's newer.
    pub rush_new: Release,
    /// The newest rush when it's newer than this one.
    pub newer: Release,
    /// The count was flashed once.
    pub said: bool,
    /// Live sessions on an older rush than the installed one.
    pub stale: usize,
    /// Restarts the last enter asked for that failed.
    pub failed: usize,
    /// Sessions on an older rush whose folder is gone.
    pub gone: usize,
    /// How many couldn't move at the last look logged, so one that can't
    /// is logged when that changes, not at every look. Rust-only.
    pub failed_logged: usize,
    pub checked_at: Option<Instant>,
    /// When the last look ended, by the clock (Unix ms; 0 before one), for
    /// "checked 4m ago". Rust-only.
    pub checked_ms: Ms,
    /// The rush the last view ran, when this one is newer: what's new is
    /// what came since. Rust-only.
    pub updated_from: Option<String>,
    /// Stands in for GitHub's release notes, in tests.
    pub notes: Option<NotesFn>,
    /// A look at the hosts is out, and the installed rush as the last one
    /// found it.
    pub sweeping: bool,
    pub installed: BinStamp,
    /// A newer rush was installed since this one started, and the news
    /// said so.
    pub rebuilt: bool,
    pub rebuilt_said: bool,
    /// Lists the sessions again and again, reading only what changed.
    pub lister: Arc<Mutex<Lister>>,
    /// Stands in for the sweep and the installed rush's stamp, in tests.
    pub sweep: Option<SweepFn>,
}

/// The notes of the releases after from up to to (versions without their
/// v), newest first; with no from, to's alone.
pub type NotesFn = fn(Option<&str>, &str) -> Result<Vec<Notes>, String>;

/// Counts the sessions on an older rush than installed, restarting the
/// idle ones when told to: (stale, restarted, failed, gone)
/// (Lister.Sweep).
pub type SweepFn = fn(&mut Lister, BinStamp, bool) -> (usize, usize, usize, usize);

/// The rush binary as it was when this one started (startStamp).
static START_STAMP: LazyLock<BinStamp> = LazyLock::new(BinStamp::exe);

/// Notes the running rush's stamp, as it starts.
pub fn note_start() {
    LazyLock::force(&START_STAMP);
}

/// Every 30 seconds of the tick (chores.rs), while a loop runs: the
/// installed rush looked at, and the sessions on an older one counted;
/// the rush that leads moves them onto it (reload.go:134 watchBinary).
pub fn watch_binary(m: &mut Model) {
    if m.sender().is_none() {
        return;
    }
    watch_hosts(m, true, false);
}

/// The installed rush's binary looked at, and the sessions on an older one
/// counted; with restart, they're moved onto it in place, their agents
/// running on. That's you asking (enter, #upgrade: asked), or the rush
/// that leads once the binary has stopped changing: a move stops nothing,
/// so it needs no Restart on install (Rust-only; Go restarted, and only
/// with it). A reload asks too: the leading rush moves sessions until
/// every one is on the rush it reloaded to. Off the UI (watchHosts).
pub fn watch_hosts(m: &mut Model, restart: bool, asked: bool) {
    let lead = m.leads();
    let u = &mut m.kept::<State>().updates;
    if u.sweeping {
        return;
    }
    u.sweeping = true;
    let was = u.installed;
    let lister = u.lister.clone();
    // Over the list's own listing, which its watcher keeps fresh, where
    // Go looks at every session's info (stale.go:59).
    let sweep = u.sweep.unwrap_or(|l, now, r| l.sweep_listed(now, r));
    let fake = u.sweep.is_some();
    m.later(
        move || {
            // In tests the stamp is the start's: nothing was installed.
            let now = if fake { *START_STAMP } else { BinStamp::exe() };
            // Not asked, it moves them only in the rush that leads.
            let auto = !asked && restart && lead;
            // Restart on install reloads this rush too.
            let restart_on_install =
                auto && (fake || rush_state::Store::load().config.restart_on_install);
            // The same stamp as the last watch: a rush still being written
            // is never restarted onto.
            let settled = now == was;
            let mut restart = (asked && restart) || auto && settled;
            // The reload's note names the rush it wants: settled enough.
            let reloading =
                lead && !now.mod_.is_zero() && !fake && rush_host::reload::reload_wanted(now);
            restart = restart || reloading;
            let (mut stale, mut restarted, mut failed, mut gone) = (0, 0, 0, 0);
            if !now.mod_.is_zero() {
                let mut l = lister.lock().unwrap_or_else(|e| e.into_inner());
                l.retry = asked; // a move that failed is tried again at once when you ask
                (stale, restarted, failed, gone) = sweep(&mut l, now, restart);
                l.retry = false;
            }
            if reloading && stale <= failed {
                rush_host::reload::reload_done();
            }
            Swept {
                now,
                settled,
                restart,
                restart_on_install,
                stale,
                restarted,
                failed,
                gone,
            }
        },
        move |m, s| on_swept(m, s, asked),
    );
}

/// What a look at the hosts found.
pub struct Swept {
    now: BinStamp,
    settled: bool,
    restart: bool,
    restart_on_install: bool,
    stale: usize,
    restarted: usize,
    failed: usize,
    gone: usize,
}

/// A look at the hosts taken in: the count kept, a new install noticed
/// once, restarts said (an answer when asked, else news), and with
/// Restart on install the reload onto the new rush (watchHosts' apply).
fn on_swept(m: &mut Model, s: Swept, asked: bool) -> Out {
    let u = &mut m.kept::<State>().updates;
    // Go logged at every look while a session couldn't move: every 30s,
    // the same line, for as long as its agent ran.
    if s.stale != u.stale || asked || s.restarted > 0 || s.failed != u.failed_logged {
        u.failed_logged = s.failed;
        rush_sys::events::log(
            "stale-hosts",
            serde_json::json!({
                "stale": s.stale, "was": u.stale, "restarted": s.restarted,
                "failed": s.failed, "gone": s.gone, "restart": s.restart, "asked": asked,
            }),
        );
    }
    // What the Updates page and the version tag show of it, before.
    let was = (u.failed, u.stale, u.gone, u.rebuilt);
    if s.restart {
        u.failed = s.failed;
    }
    u.sweeping = false;
    u.stale = s.stale;
    u.gone = s.gone;
    u.installed = s.now;
    let mut news = None;
    if !s.now.mod_.is_zero() && s.now.mod_.after(START_STAMP.mod_) && !u.rebuilt {
        rush_sys::events::log(
            "rush-rebuilt",
            serde_json::json!({"installedAt": s.now.mod_, "startedAt": START_STAMP.mod_}),
        );
        u.rebuilt = true;
        if !u.rebuilt_said {
            u.rebuilt_said = true;
            news = Some("rush was installed again: #reload runs it, sessions carry on");
        }
    }
    let rebuilt = u.rebuilt;
    let changed = was != (u.failed, u.stale, u.gone, u.rebuilt) || news.is_some();
    if rebuilt {
        m.kept::<crate::update::Update>().rebuilt = true;
    }
    if !s.now.mod_.is_zero() {
        m.kept::<crate::update::Update>().installed = s.now.mod_.to_ms();
    }
    if let Some(n) = news {
        m.news(n, "");
    }
    // Those that can't move are said once, not at every look.
    let said = if s.failed > 0 && (asked || s.restarted > 0) {
        Some(format!(
            "moved {} sessions to the new build · {} can't move while their agent runs, so stay on the old one · {} still busy{}",
            s.restarted,
            s.failed,
            s.stale - s.failed,
            gone_note(s.gone)
        ))
    } else if asked || s.restarted > 0 {
        Some(format!(
            "moved {} sessions to the new build, their agents running on · {} still busy, moved as soon as nothing is lost by it{}",
            s.restarted,
            s.stale,
            gone_note(s.gone)
        ))
    } else {
        None
    };
    let changed = changed || said.is_some();
    // Asked for, it's an answer; on its own, it's news.
    if let Some(t) = said {
        match (asked, s.failed > 0) {
            (true, true) => m.flash_err(&t),
            (true, false) => m.flash(&t),
            (false, _) => m.news(&t, ""),
        }
    }
    if rebuilt
        && s.settled
        && s.restart_on_install
        && !rush_core::dryrun::would(
            "reload",
            "this rush",
            "restart on install: a new rush was installed",
        )
    {
        rush_sys::events::log("reload", serde_json::json!({"why": "restart on install"}));
        return (m.ext.calls.reload())(m, false);
    }
    // A look that found what the last did draws nothing (Go redraws
    // every second anyway; here only a change is drawn).
    if changed { Out::Draw } else { Out::Idle }
}

fn upd(m: &Model) -> Option<&Updates> {
    m.kept.peek::<State>().map(|s| &s.updates)
}

/// The page.
pub fn page() -> Page {
    Page {
        name: "Updates",
        form: Some(sections),
        keys: vec!["r".into(), "check again".into()],
        ..Page::default()
    }
}

/// How many things have an update: the harnesses, and rush
/// (updatesCount).
pub fn count(m: &Model) -> usize {
    let Some(u) = upd(m) else {
        return 0;
    };
    u.rows.iter().filter(|r| r.state() == Up::Available).count()
        + usize::from(!u.newer.version.is_empty())
}

/// Where rush's stand-ins for agents' programs are (host.ShimDir).
fn shim_dir() -> PathBuf {
    rush_state::cache_path("shims")
}

/// A program on PATH, as rush finds agents.
fn find(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        return Some(PathBuf::from(name));
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).find_map(|d| {
        use std::os::unix::fs::PermissionsExt;
        let c = d.join(name);
        let m = std::fs::metadata(&c).ok()?;
        (!m.is_dir() && m.permissions().mode() & 0o111 != 0).then_some(c)
    })
}

/// Every installed harness, once, by its real program (Check's list).
fn harnesses() -> Vec<Harness> {
    let r = reg();
    let shims = shim_dir();
    let without: std::ffi::OsString = std::env::var_os("PATH")
        .map(|p| {
            let keep: Vec<PathBuf> = std::env::split_paths(&p)
                .filter(|d| !d.as_os_str().is_empty() && *d != shims)
                .collect();
            std::env::join_paths(keep).unwrap_or_default()
        })
        .unwrap_or_default();
    let mut out: Vec<Harness> = Vec::new();
    for a in r.installed_all() {
        let k = a.kind();
        if r.current_kind(k.as_str()) != k {
            continue;
        }
        let program = r.program_of(k.as_str());
        let found = r.path(k.as_str());
        if program.is_empty() || found.is_empty() {
            continue;
        }
        let Some(path) =
            rush_harnessup::real_program(std::path::Path::new(&found), &program, &shims, &without)
        else {
            continue;
        };
        if out.iter().any(|h| h.path == path) {
            continue;
        }
        out.push(Harness {
            kind: k.0.clone(),
            name: a.name(),
            path,
            published: a
                .publisher()
                .map(|p| {
                    let p = p.published();
                    rush_harnessup::Published {
                        npm: p.npm,
                        pypi: p.pypi,
                        update: p.update,
                    }
                })
                .unwrap_or_default(),
        });
    }
    out
}

/// Looks for updates from the start, as Go's Init does
/// (checkHarnesses(false), model.go:560), and again each time EVERY has
/// passed (recheckAfter on the tick, model.go:1095): the list says when
/// some are found without Settings › Updates being opened. Only with a
/// loop: a test or `--render` never asks the registries.
pub fn start(m: &mut Model) {
    if m.sender().is_none() {
        return;
    }
    check(m, false);
    recheck_later(m);
    note_version(m, rush_update::current());
}

/// Keeps cur (without its v) as the rush that last ran, and when the one
/// kept before is older, says once, as news, that rush was updated and
/// where what's new is. Off the UI. Rust-only.
pub fn note_version(m: &mut Model, cur: Option<String>) {
    let Some(cur) = cur else {
        return;
    };
    let v = cur.clone();
    m.later(
        move || rush_state::ranversion::swap(&v).ok().flatten(),
        move |m, was| {
            let Some(was) = was.filter(|w| rush_update::newer(w, &cur)) else {
                return Out::Idle;
            };
            m.kept::<State>().updates.updated_from = Some(was);
            m.news(&updated_news(&cur), "");
            Out::Draw
        },
    );
}

/// The news that rush was updated to version (without its v).
pub fn updated_news(version: &str) -> String {
    format!("rush updated to v{version}: what's new in Settings › Updates")
}

/// Wakes when the last look turns EVERY old (RECHECK_WAKE at the least)
/// and recheck_after decides, as Go asks it every tick, then waits again:
/// on the UI thread's own deadline (Model::after), not a thread asleep
/// and woken each RECHECK_WAKE. A wake that looks at nothing draws
/// nothing.
fn recheck_later(m: &mut Model) {
    let left = upd(m)
        .and_then(|u| u.checked_at)
        .map_or(RECHECK_WAKE, |at| {
            (at + rush_harnessup::EVERY)
                .saturating_duration_since(Instant::now())
                .max(RECHECK_WAKE)
        });
    m.after(left, |m| {
        recheck_after(m);
        recheck_later(m);
        // A look under way says so on the page.
        if upd(m).is_some_and(|u| u.checking) {
            Out::Draw
        } else {
            Out::Idle
        }
    });
}

/// Looks for newer harnesses and rush, in the background; force asks the
/// registries again rather than trusting what was kept (checkHarnesses).
pub fn check(m: &mut Model, force: bool) {
    // A whole view started in a test (tests/threads.rs) never asks the
    // registries.
    if m.sender().is_some() && rush_core::sandbox::active() {
        return;
    }
    let u = &mut m.kept::<State>().updates;
    if u.checking {
        return;
    }
    u.checking = true;
    m.later(
        move || {
            let hs = harnesses();
            let rows = rush_harnessup::check(&rush_state::dir(), &hs, force, &|n| find(n));
            let (latest, newer) = rush_update::check(&rush_update::Quiet, force);
            let mut avail: Vec<String> = rows
                .iter()
                .filter(|r| r.state() == Up::Available)
                .map(|r| format!("{} {} → {}", r.kind, r.installed, r.latest))
                .collect();
            if newer {
                avail.push(format!("rush → {}", latest.version));
            }
            if !avail.is_empty() {
                let f = serde_json::json!({"updates": avail, "force": force});
                rush_events::log(
                    "updates-available",
                    f.as_object().cloned().unwrap_or_default(),
                );
            }
            (rows, latest, newer)
        },
        move |m, (rows, latest, newer)| {
            let ended = m.clock.unwrap_or_else(rush_core::time::now);
            let u = &mut m.kept::<State>().updates;
            u.rows = rows;
            u.checked = true;
            u.checking = false;
            u.checked_at = Some(Instant::now());
            u.checked_ms = ended;
            if newer && u.newer.version.is_empty() {
                u.newer = latest.clone();
            }
            u.rush_new = latest.clone();
            // The header's notice reads the base's: what's found here
            // shows there too.
            if newer {
                let b = m.kept::<crate::update::Update>();
                if !b.updating && !b.rebuilt {
                    b.newer = Some(latest);
                }
            }
            let n = count(m);
            let u = &mut m.kept::<State>().updates;
            if n > 0 && !u.said {
                u.said = true;
                if force {
                    m.flash(&format!("{n} updates · Settings › Updates"));
                } else {
                    m.news(
                        &format!("{n} updates found: Settings › Updates has them"),
                        "",
                    );
                }
            }
            Out::Draw
        },
    );
}

/// How often the look for updates wakes to see whether one is due.
pub const RECHECK_WAKE: std::time::Duration = std::time::Duration::from_secs(60);

/// Whether a look last made at checked_at (None: never) is due again at
/// now: once EVERY has passed.
pub fn recheck_due(checked_at: Option<Instant>, now: Instant) -> bool {
    checked_at.is_none_or(|at| now.saturating_duration_since(at) >= rush_harnessup::EVERY)
}

/// check again once EVERY has passed (recheckAfter).
pub fn recheck_after(m: &mut Model) {
    let at = upd(m).and_then(|u| u.checked_at);
    if recheck_due(at, Instant::now()) {
        check(m, false);
    }
}

/// Runs the update of one harness, then looks again (updateHarness).
fn update_harness(m: &mut Model, r: Status) -> Out {
    let u = &mut m.kept::<State>().updates;
    if u.running.contains(&r.kind) {
        m.flash(&format!("already updating {}…", r.name));
        return Out::Draw;
    }
    u.running.insert(r.kind.clone());
    m.flash(&format!("updating {}: {}…", r.name, r.update.label));
    let r2 = r.clone();
    m.later(
        move || {
            let err = rush_harnessup::run(&r2, &|n| find(n)).err();
            reg().recheck();
            let rows = rush_harnessup::check(&rush_state::dir(), &harnesses(), false, &|n| find(n));
            (err, rows)
        },
        move |m, (err, rows)| {
            let u = &mut m.kept::<State>().updates;
            u.running.remove(&r.kind);
            u.rows = rows;
            match err {
                Some(e) => m.fail(&e),
                None => m.flash(&format!("{} updated", r.name)),
            }
            Out::Draw
        },
    );
    Out::Draw
}

/// Runs the command registered as name, as typing #name would; a flash
/// when none is.
fn run_command(m: &mut Model, name: &str) -> Out {
    match m
        .ext
        .commands
        .iter()
        .find(|c| c.name == name)
        .map(|c| c.run)
    {
        Some(run) => run(m, ""),
        None => {
            m.flash_err(&format!("#{name} isn't in this rush yet"));
            Out::Draw
        }
    }
}

/// The page's sections: rush, the harnesses, the sessions' hosts
/// (updatesSections).
fn sections(m: &Model) -> Vec<Section> {
    let rush = Section::new("rush", vec![rush_row(m)]);
    let mut hs = Section {
        title: "Harnesses".into(),
        note: harnesses_note(m),
        ..Section::default()
    };
    let (checked, rows) = upd(m).map_or((false, Vec::new()), |u| (u.checked, u.rows.clone()));
    if !checked {
        hs.rows.push(Setting {
            label: "checking".into(),
            line: Some(Rc::new(|_| line([sp("checking what's installed…", DIM)]))),
            ..Setting::default()
        });
    } else if rows.is_empty() {
        hs.rows.push(Setting {
            label: "none".into(),
            line: Some(Rc::new(|_| line([sp("No harness is installed.", DIM)]))),
            ..Setting::default()
        });
    }
    for r in rows {
        hs.rows.push(harness_row(m, r));
    }
    let hosts = Section {
        title: "Sessions".into(),
        note: "each runs in a host that stays on the rush it started with".into(),
        rows: vec![hosts_row(m)],
        ..Section::default()
    };
    vec![rush, hs, hosts]
}

/// The Harnesses section's note: the columns, then that a look is under
/// way or when the last one ended. Rust-only.
pub fn harnesses_note(m: &Model) -> String {
    match checked_words(m) {
        w if w.is_empty() => "installed → latest".into(),
        w => format!("installed → latest · {w}"),
    }
}

/// "checking…" while a look runs, else "checked 4m ago" from the last
/// one ended; "" before any.
fn checked_words(m: &Model) -> String {
    match upd(m) {
        Some(u) if u.checking => "checking…".into(),
        Some(u) if u.checked_ms > 0 => {
            format!("checked {} ago", age_since((m.now - u.checked_ms).max(0)))
        }
        _ => String::new(),
    }
}

/// What a row says while a look runs: its last answer may be about to
/// change.
fn checking_state() -> Line {
    line([sp("checking…", DIM)])
}

/// A row's keys: enter does what the row does, r looks again (updateKey).
fn update_key(act: impl Fn(&mut Model) -> Out + 'static) -> super::form::KeyFn {
    Rc::new(move |m, s| match s {
        "enter" => act(m),
        "r" => {
            m.flash("checking again…");
            check(m, true);
            Out::Draw
        }
        _ => Out::Pass,
    })
}

/// One row: name, installed, newest and how it stands (updateLine).
pub fn update_line(w: usize, name: &str, have: &str, latest: &str, state: Line) -> Line {
    // Dates remain in About; keep the version and status readable in the row.
    let have = have.split(" (").next().unwrap_or("");
    let latest = latest.split(" (").next().unwrap_or("");
    let name_w = 24.min(12.max(w / 4));
    let version_w = 18.min(8.max((w as isize - name_w as isize - 24) / 2) as usize);
    let mut l = line([
        plain(fit_str(name, name_w)),
        plain(" "),
        plain(fit_str(have, version_w)),
        plain(" → "),
        plain(fit_str(latest, version_w)),
        plain(" "),
    ]);
    join(&mut l, state);
    trunc(l, w)
}

/// rush's own row (rushRow).
fn rush_row(m: &Model) -> Setting {
    let have = rush_update::current().map_or_else(|| "dev build".to_string(), |c| format!("v{c}"));
    let rush_new = upd(m).map_or(Release::default(), |u| u.rush_new.clone());
    // What #update knows: under way, a newer one out, or one installed
    // that #reload runs (m.updating, m.newer, m.rebuilt).
    let (updating, rebuilt, out) = m
        .kept
        .peek::<crate::update::Update>()
        .map_or((false, false, None), |u| {
            (u.updating, u.rebuilt, u.newer.clone())
        });
    let newer = match out {
        Some(r) => r,
        None if rebuilt => Release::default(),
        None => upd(m).map_or(Release::default(), |u| u.newer.clone()),
    };
    let mut latest = if rush_new.version.is_empty() {
        "unknown".to_string()
    } else {
        rush_new.short()
    };
    let has_newer = !newer.version.is_empty();
    if has_newer {
        // While a look runs too: the newest known stays till it answers.
        latest = newer.short();
    }
    let checking = upd(m).is_some_and(|u| u.checking);
    let state = if updating {
        line([sp("updating…", YELLOW)])
    } else if rebuilt && !has_newer {
        line([sp("installed · enter reloads it", YELLOW)])
    } else if checking {
        checking_state()
    } else if has_newer {
        line([sp("update available", YELLOW)])
    } else if have == "dev build" || rush_new.version.is_empty() {
        line([sp("unknown", DIM)])
    } else {
        line([sp("up to date", GREEN)])
    };
    let (h1, l1, s1) = (have.clone(), latest.clone(), state.clone());
    let checked = checked_words(m);
    let now = if checked.is_empty() || checking {
        state.plain()
    } else {
        format!("{} · {checked}", state.plain())
    };
    let from = upd(m).and_then(|u| u.updated_from.clone());
    let cur = rush_update::current();
    Setting {
        label: "rush".into(),
        line: Some(Rc::new(move |w| {
            update_line(w, "rush", &h1, &l1, s1.clone())
        })),
        about: Some(Rc::new(move || {
            (
                "rush".into(),
                format!(
                    "rush updates from its GitHub release, or with brew when brew installed it. Enter installs the newest (#update), then reloads it (#reload): your sessions carry on. n shows what's new. Installed: {have}; latest: {latest}."
                ),
                now.clone(),
            )
        })),
        key: Some(rush_key(has_newer, rebuilt, from, cur)),
        keys: match (has_newer, rebuilt) {
            (true, _) => vec!["enter", "update", "n", "what's new"],
            (false, true) => vec!["enter", "reload", "n", "what's new"],
            (false, false) => vec!["enter", "what's new"],
        }
        .into_iter()
        .map(String::from)
        .collect(),
        ..Setting::default()
    }
}

/// The rush row's keys: enter installs a newer rush, or reloads one
/// installed, else shows what's new in this one, as n always does; r
/// looks again.
fn rush_key(
    has_newer: bool,
    rebuilt: bool,
    from: Option<String>,
    cur: Option<String>,
) -> super::form::KeyFn {
    let (f2, c2) = (from.clone(), cur.clone());
    let enter = update_key(move |m| {
        if has_newer {
            return run_command(m, "update");
        }
        if rebuilt {
            return run_command(m, "reload");
        }
        whats_new(m, f2.clone(), c2.clone())
    });
    Rc::new(move |m, s| match s {
        "n" => whats_new(m, from.clone(), cur.clone()),
        _ => enter(m, s),
    })
}

/// Opens what's new in cur, the rush running (without its v): since from
/// when it was updated from it, else in cur alone. A rush built from
/// source has no release to read.
pub fn whats_new(m: &mut Model, from: Option<String>, cur: Option<String>) -> Out {
    let Some(to) = cur else {
        m.flash("a rush built from source has no release notes");
        return Out::Draw;
    };
    open_notes(m, from, to);
    Out::Draw
}

/// Opens the notes of the releases after from up to to (without their
/// v), asking GitHub off the UI (rush-update keeps the answer an hour).
pub fn open_notes(m: &mut Model, from: Option<String>, to: String) {
    let stand_in = upd(m).and_then(|u| u.notes);
    let (f, t) = (from.clone(), to.clone());
    let work = move || match stand_in {
        Some(get) => get(f.as_deref(), &t),
        // A test never asks GitHub.
        None if rush_core::sandbox::active() => Err("GitHub isn't asked in a test".into()),
        None => match &f {
            Some(f) => rush_update::between(f, &t, &rush_update::Quiet),
            None => rush_update::of(&t, &rush_update::Quiet).map(|n| n.into_iter().collect()),
        }
        .map_err(|e| e.0),
    };
    let mut s = NotesSheet {
        from,
        to,
        ..NotesSheet::default()
    };
    if let Some(got) = super::sheets::later_to::<NotesSheet, _>(m, work, |s, got| s.got = Some(got))
    {
        s.got = Some(got);
    }
    m.open_sheet(Box::new(s));
}

/// What's new in rush: the notes of its releases since the rush that ran
/// before, or of the one running, scrolled as HelpSheet scrolls a
/// setting's whole explanation. Rust-only.
#[derive(Default)]
pub struct NotesSheet {
    /// The version updated from, without its v; None for to's alone.
    pub from: Option<String>,
    pub to: String,
    /// GitHub's answer, once it's in.
    pub got: Option<Result<Vec<Notes>, String>>,
    pub scroll: usize,
    height: usize,
    count: usize,
}

impl NotesSheet {
    /// The notes as rows w wide: each release's version, what's new in it,
    /// and its page on GitHub.
    pub fn rows(&self, w: usize) -> Vec<Line> {
        let w = w.max(8);
        let mut out = Vec::new();
        let notes = match &self.got {
            None => return vec![line([sp("asking GitHub…", DIM)])],
            Some(Err(e)) => {
                return wrap(&format!("can't get what's new: {e}"), w)
                    .into_iter()
                    .map(|l| line([sp(l, RED)]))
                    .collect();
            }
            Some(Ok(n)) if n.is_empty() => {
                return vec![line([sp(
                    format!("GitHub has no notes for v{}", self.to),
                    DIM,
                )])];
            }
            Some(Ok(n)) => n,
        };
        for (i, n) in notes.iter().enumerate() {
            if i > 0 {
                out.push(Line::new());
            }
            out.push(line([spb(n.short(), TEXT)]));
            let items = n.items();
            if items.is_empty() {
                out.push(line([sp("  nothing written down for it", DIM)]));
            }
            for it in items {
                match it {
                    Item::Heading(h) => {
                        for l in wrap(&h, w - 2) {
                            out.push(line([plain("  "), sp(l, SUB)]));
                        }
                    }
                    Item::Bullet(b) => {
                        for (j, l) in wrap(&b, w - 4).into_iter().enumerate() {
                            let mark = if j == 0 { "  · " } else { "    " };
                            out.push(line([sp(mark, DIM), sp(l, TEXT)]));
                        }
                    }
                    Item::Text(t) => {
                        for l in wrap(&t, w - 2) {
                            out.push(line([plain("  "), sp(l, SUB)]));
                        }
                    }
                }
            }
            if !n.url.is_empty() {
                out.push(line([plain("  "), sp(fit_str(&n.url, w - 2), FAINT)]));
            }
        }
        out
    }
}

impl Sheet for NotesSheet {
    fn width(&self, _m: &Model) -> usize {
        92
    }

    fn body(&mut self, _m: &Model, w: usize, h: usize) -> Vec<Line> {
        let about = match &self.from {
            Some(f) => format!("since v{f} · from rush's GitHub releases"),
            None => format!("in v{} · from its GitHub release", self.to),
        };
        let rows = self.rows(w);
        self.height = h.saturating_sub(4).max(1);
        self.count = rows.len();
        self.scroll = self.scroll.min(rows.len().saturating_sub(self.height));
        let to = rows.len().min(self.scroll + self.height);
        let mut out = vec![sheet_title("What's new", &about, w), Line::new()];
        out.extend_from_slice(&rows[self.scroll..to]);
        out.push(Line::new());
        out.push(keys_fit(w, &[("↑↓", "scroll"), ("esc", "back")]));
        out
    }

    fn key(&mut self, _m: &mut Model, k: &Press) -> Out {
        let mut s = self.scroll as isize;
        let h = self.height as isize;
        match k.s.as_str() {
            "esc" | "q" | "n" | "enter" => return Out::Close,
            "up" | "k" => s -= 1,
            "down" | "j" => s += 1,
            "pgup" => s -= h,
            "pgdown" | "space" => s += h,
            "home" => s = 0,
            "end" => s = self.count as isize,
            _ => {}
        }
        self.scroll = s.clamp(0, (self.count as isize - h).max(0)) as usize;
        Out::Draw
    }

    fn mouse(&mut self, m: &mut Model, ev: MouseEv, _x: i32, _y: i32) -> Out {
        match ev {
            MouseEv::WheelDown => self.key(m, &Press::of("down").expect("down")),
            MouseEv::WheelUp => self.key(m, &Press::of("up").expect("up")),
            _ => Out::Idle,
        }
    }
}

/// One harness's row (harnessRow).
fn harness_row(m: &Model, r: Status) -> Setting {
    let running = upd(m).is_some_and(|u| u.running.contains(&r.kind));
    let checking = upd(m).is_some_and(|u| u.checking);
    let state = if running {
        line([sp("updating…", YELLOW)])
    } else if checking {
        checking_state()
    } else {
        match r.state() {
            Up::Available => line([sp("update available", YELLOW)]),
            Up::UpToDate => line([sp("up to date", GREEN)]),
            Up::Unknown => line([sp("unknown", DIM)]),
        }
    };
    let name = reg().harness_label(&r.kind);
    let latest = first_non_empty(&[&r.latest, "unknown"]).to_string();
    let how = first_non_empty(&[
        &r.update.label,
        "unknown: update it the way you installed it",
    ])
    .to_string();
    let installed = first_non_empty(&[&r.installed, "?"]).to_string();
    let (n1, n2, n3, s1, s2, s3) = (
        name.clone(),
        name.clone(),
        name.clone(),
        state.clone(),
        state.clone(),
        state,
    );
    let path = tildify(&r.path.to_string_lossy());
    Setting {
        label: name,
        line: Some(Rc::new(move |w| {
            update_line(w, &n1, &installed, &latest, s1.clone())
        })),
        about: Some(Rc::new(move || {
            (
                n2.clone(),
                format!("Enter updates it with: {how}. It lives at {path}."),
                s2.plain(),
            )
        })),
        key: Some(update_key(move |m| {
            if r.state() != Up::Available {
                if checking {
                    m.flash("still checking…");
                    return Out::Draw;
                }
                m.flash(&format!("{n3} is {}", s3.plain().to_lowercase()));
                return Out::Draw;
            }
            update_harness(m, r.clone())
        })),
        keys: vec!["enter".into(), "update".into()],
        ..Setting::default()
    }
}

/// The calm aside for sessions whose folder is gone: they can never move
/// to the installed rush, so they aren't a failure, just something to
/// close (goneNote).
pub fn gone_note(gone: usize) -> String {
    match gone {
        0 => String::new(),
        1 => " · 1 session's folder is gone · close it".into(),
        n => format!(" · {n} sessions' folders are gone · close them"),
    }
}

/// The sessions' hosts: how many are on an older rush (hostsRow).
pub fn hosts_row(m: &Model) -> Setting {
    let (n, f, g) = upd(m).map_or((0, 0, 0), |u| (u.stale, u.failed, u.gone));
    let mut what = "none".to_string();
    if n == 1 {
        what = "1 session on an old build · enter moves it to the new one".into();
    } else if n > 0 {
        what = format!("{n} sessions on an old build · enter moves them to the new one");
    }
    if f > 0 {
        what.push_str(&format!(
            " · {f} can't move while their agent runs, so stay as they are"
        ));
    }
    what.push_str(&gone_note(g));
    let w1 = what.clone();
    Setting {
        label: "hosts".into(),
        line: Some(Rc::new(move |w| {
            trunc(
                line([
                    plain(fit_str("Sessions", 30)),
                    plain(" "),
                    plain(w1.clone()),
                ]),
                w,
            )
        })),
        about: Some(Rc::new(move || {
            (
                "Sessions".into(),
                "Enter moves sessions to the new build now, their agents running on: same process, same conversation. One in a turn, with something queued or a question waiting, moves once it's over. One whose host is from before moves, or on another machine, stays where it is.".into(),
                what.clone(),
            )
        })),
        key: Some(update_key(|m| {
            watch_hosts(m, true, true);
            Out::Draw
        })),
        keys: vec!["enter".into(), "move sessions to the new build".into()],
        ..Setting::default()
    }
}
