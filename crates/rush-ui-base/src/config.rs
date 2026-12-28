//! The few settings the list reads from rush's config.json, read only.
//! After Go's internal/state/state.go (Dir :27, pick :52, Shows :962,
//! StackPercent :965) and ui/model.go (folded :2103, activeFor,
//! justLeftFor, justLeftCount) and model.go:698 (dockLines).

use std::collections::HashMap;
use std::path::PathBuf;

use rush_core::time::Ms;
use serde::Deserialize;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub hide_columns: Vec<String>,
    pub stack_at: i32,
    pub sort_by: String,
    pub folds: HashMap<String, bool>,
    pub dock_lines: i32,
    pub hide_logo: bool,
    pub active_minutes: i32,
    pub just_left_minutes: i32,
    pub just_left_count: i32,
    /// Reopen the last agent if rush closed within this many minutes: 0
    /// is the default (30), negative off.
    pub reopen_minutes: i32,
    /// No map beside the conversation (state.go:77 HideMinimap).
    pub hide_minimap: bool,
    /// "project" splits the list's sections by project (state.go SplitBy).
    pub split_by: String,
    /// "classic" is the list with a heading per project; else the rail
    /// look (state.go ListLook).
    pub list_look: String,
    /// What the rest of the list groups by: "agent", "group" (GroupBy).
    pub group_by: String,
    /// What the screen opens as: "split", "agent", "list" (state.go View).
    pub view: String,
    /// A wide screen kept to the list alone (state.go ListOnly).
    pub list_only: bool,
    /// The list's share of a split screen; 0 is rush's own (SideWidth).
    pub side_width: f64,
    /// The column right of the conversation's width; 0 is rush's own.
    pub column_width: i64,
    /// A Session opened from the list alone has the screen (ChatFull).
    pub chat_full: bool,
    /// The agents pinned as tiles beside the Session, and which sit under
    /// it; every one under it in an older config (state.go:78 Grid,
    /// GridBelow, GridBelowKeys, GridShare).
    pub grid: Vec<String>,
    pub grid_below: bool,
    pub grid_below_keys: Vec<String>,
    pub grid_share: f64,
    /// The one key that opens or closes a picked row, "" for both enter
    /// and space (state.go RowKey).
    pub row_key: String,
    /// How see-through a stacked row's second line is: "50%", or the
    /// older "dim" and "faint" (state.go SubLine).
    pub sub_line: String,
    /// How the Session's conversation is shown, one for every session
    /// (convoView): "" is Normal.
    pub convo_view: String,
}

/// rush's folder: RUSH_HOME, else ~/.config/rush, or ~/.config/agtop while
/// that's the one in use.
pub fn dir() -> PathBuf {
    let d = resolve_dir();
    rush_core::sandbox::guard("rush's folder", &d);
    d
}

fn resolve_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("RUSH_HOME").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let rush = home.join(".config").join("rush");
    let agtop = home.join(".config").join("agtop");
    if !rush.join("config.json").exists() && agtop.join("config.json").exists() {
        return agtop;
    }
    rush
}

impl Config {
    /// The config in rush's folder; defaults when there's none.
    pub fn load() -> Config {
        std::fs::read(dir().join("config.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// Whether the list is drawn in the rail look (rail.go:23).
    pub fn rail(&self) -> bool {
        self.list_look != "classic"
    }

    /// Whether each section's rows sit by project under its heading
    /// (folders.go:27 splitProjects).
    pub fn split_projects(&self) -> bool {
        if self.rail() {
            self.split_by == "project"
        } else {
            self.split_by != "none"
        }
    }

    /// Keeps the layout picked (state.go SetView).
    pub fn set_view(&mut self, v: &str) {
        self.view = v.into();
        self.list_only = v != "split";
        self.chat_full = v == "agent";
    }

    pub fn shows(&self, col: &str) -> bool {
        !self.hide_columns.iter().any(|c| c == col)
    }

    /// StackAt with its default: 42, and 0 when turned off.
    pub fn stack_percent(&self) -> usize {
        match self.stack_at {
            n if n < 0 => 0,
            0 => 42,
            n => n as usize,
        }
    }

    pub fn sort_by(&self) -> &str {
        if self.sort_by.is_empty() {
            "name"
        } else {
            &self.sort_by
        }
    }

    pub fn folded(&self, title: &str) -> bool {
        match self.folds.get(title) {
            Some(&v) => v,
            None => title == "Earlier" || title == "Scratch",
        }
    }

    /// How long a stopped agent stays in Idle before Today has it.
    pub fn active_for(&self) -> Ms {
        match self.active_minutes {
            n if n < 0 => 0,
            0 => 5 * 60_000,
            n => n as Ms * 60_000,
        }
    }

    /// How long an agent stays in Just left after its last activity.
    pub fn just_left_for(&self) -> Ms {
        match self.just_left_minutes {
            n if n < 0 => 0,
            0 => 2 * 3_600_000,
            n => n as Ms * 60_000,
        }
    }

    /// How recently rush must have closed for the next one to open the
    /// agent it had open again; 0 is off.
    pub fn reopen_for(&self) -> Ms {
        match self.reopen_minutes {
            n if n < 0 => 0,
            0 => 30 * 60_000,
            n => n as Ms * 60_000,
        }
    }

    pub fn just_left_count(&self) -> usize {
        if self.just_left_count == 0 {
            10
        } else {
            self.just_left_count.max(0) as usize
        }
    }

    /// The card's lines of text, for a screen h rows tall.
    pub fn dock_lines(&self, h: usize) -> usize {
        let n = if self.dock_lines == 0 {
            3
        } else {
            self.dock_lines.max(1) as usize
        };
        n.min((h / 3).max(1))
    }
}

/// A change to rush's config.json, waiting to be written. It can be made
/// again: config.json taken in from outside before it's written gets it
/// too.
type Change = Box<dyn Fn(&mut rush_state::Config) + Send>;

/// The changes not yet written, in the order they were made, each with the
/// rush folder it's for: tests side by side have one each, and none takes
/// another's.
static WAITING: std::sync::Mutex<Vec<(std::path::PathBuf, Change)>> =
    std::sync::Mutex::new(Vec::new());

fn wait_to_write(f: Change) {
    WAITING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((rush_state::dir(), f));
}

/// One writer of config.json at a time, from whichever thread.
static KEEPING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Writes every change waiting, in the order they were made, on top of
/// config.json as it is: whichever thread gets here first writes them
/// all, so a later change never lands before an earlier one.
pub fn write_waiting() -> Result<(), String> {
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
    // A save still on its way to disk is there before it's read again.
    rush_state::flush().map_err(|e| e.to_string())?;
    // Another rush's change this one hasn't taken in yet is in what's
    // written, so what's written isn't only this one's.
    let theirs = rush_state::config_on_disk().is_some();
    let mut s = rush_state::Store::load();
    for (_, f) in changes {
        f(&mut s.config);
    }
    s.save_config().map_err(|e| e.to_string())?;
    if theirs {
        rush_state::flush().map_err(|e| e.to_string())?;
        rush_state::forget_config();
    }
    Ok(())
}

/// Makes every change not yet written in c too: config.json taken in
/// from outside while one waits keeps it (it lands on disk after).
pub fn reapply_waiting(c: &mut rush_state::Config) {
    let here = rush_state::dir();
    for (d, f) in WAITING.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        if *d == here {
            f(c);
        }
    }
}

/// Makes f in rush's one config as held (the store Settings and the
/// accounts share), for a change written to disk another way (keep, off
/// the UI): the next whole save doesn't write the old value back.
pub fn hold(m: &mut crate::model::Model, f: impl FnOnce(&mut rush_state::Config)) {
    if let Some(c) = held_config(m) {
        f(c);
    }
}

/// The config the UI holds, Settings' and the accounts' one copy, once
/// loaded (crate::accounts' store).
fn held_config(m: &mut crate::model::Model) -> Option<&mut rush_state::Config> {
    crate::accounts::accounts(m)
        .store
        .as_mut()
        .map(|s| &mut s.config)
}

/// Writes what's been changed in the config the UI holds (Settings', the
/// accounts'), off the UI thread: queued as a change of each setting that
/// isn't as it was, so it lands after the changes queued before it and
/// before those after, and leaves another rush's changes to the rest be (a
/// whole copy undid them: an account just added there was gone). A
/// failed write is flashed after `what`. Rust-only: it was written on
/// the UI thread, which could wait there for another thread's write of
/// config.json (KEEPING) besides its own.
pub fn save_whole(m: &mut crate::model::Model, what: &'static str) {
    if crate::accounts::read_only(m) {
        return;
    }
    let Some(s) = crate::accounts::accounts(m).store.as_mut() else {
        return;
    };
    wait_to_write(Box::new(s.changes()));
    m.later(write_waiting, move |m, r| match r {
        Ok(()) => crate::frame::Out::Idle,
        Err(e) => {
            m.fail(&format!("{what}: {e}"));
            crate::frame::Out::Draw
        }
    });
}

/// Changes config.json as f says, for off the UI thread: each change is
/// made on top of the last one kept, so two quick ones (a pin and a
/// drag, say) don't save over each other.
pub fn keep(f: impl Fn(&mut rush_state::Config) + Send + 'static) -> Result<(), String> {
    wait_to_write(Box::new(f));
    write_waiting()
}

/// The one way the UI changes config.json (Go's SaveConfig, in order on
/// the UI thread): f made at once in the config rush holds (the one store
/// Settings and the accounts share, so neither writes the old value
/// back), then queued here,
/// in key order, and written off the UI thread. A failed write is flashed
/// after `what` ("couldn't keep the grid"). `--render` writes nothing.
pub fn save(
    m: &mut crate::model::Model,
    what: &'static str,
    f: impl Fn(&mut rush_state::Config) + Send + 'static,
) {
    if let Some(c) = held_config(m) {
        f(c);
    }
    if crate::accounts::read_only(m) {
        return; // --render leaves config.json as it was
    }
    wait_to_write(Box::new(f));
    m.later(write_waiting, move |m, r| match r {
        Ok(()) => crate::frame::Out::Idle,
        Err(e) => {
            m.fail(&format!("{what}: {e}"));
            crate::frame::Out::Draw
        }
    });
}

/// For tests: queues a change without writing it.
#[doc(hidden)]
pub fn queue(f: impl Fn(&mut rush_state::Config) + Send + 'static) {
    wait_to_write(Box::new(f));
}

/// For tests: no writer takes the changes queued while it's held.
#[doc(hidden)]
pub fn hold_writers() -> std::sync::MutexGuard<'static, ()> {
    KEEPING.lock().unwrap_or_else(|e| e.into_inner())
}

/// CompactKind for a default that prunes with PruneModel (prunerKind).
pub const PRUNER_KIND: &str = "ollama-prune";

#[cfg(test)]
mod tests {
    use super::*;

    /// Two changes made in quick succession land in the order made, even
    /// when the later one's writer gets there first: Go saves them in
    /// order on the UI thread (SaveConfig).
    #[test]
    fn changes_land_in_the_order_made() {
        let step = |s: &'static str| {
            move |c: &mut rush_state::Config| {
                c.onboarding.steps.retain(|x| !x.starts_with("order-test"));
                c.onboarding.steps.push(s.into());
            }
        };
        queue(step("order-test-first"));
        queue(step("order-test-second"));
        // The second change's writer first: it writes both, in order.
        write_waiting().unwrap();
        write_waiting().unwrap();
        let steps = rush_state::Store::load().config.onboarding.steps;
        assert!(
            steps.contains(&"order-test-second".to_string()),
            "{steps:?}"
        );
        assert!(
            !steps.contains(&"order-test-first".to_string()),
            "{steps:?}"
        );
    }
}
