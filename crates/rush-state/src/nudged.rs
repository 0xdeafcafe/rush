//! The subagent runs rush has told their session to look at (Rust-only):
//! nudged-subs.json under rush's folder, a list of `agent key NUL run id`.
//! Each nudge wakes the session and re-sends its whole context, so a run
//! is told of once ever: the list outlives a restart of rush.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The most runs kept; the oldest keys (by order) go first.
const KEPT: usize = 20_000;

/// rush's nudged-subs.json.
pub fn path() -> PathBuf {
    crate::dir().join("nudged-subs.json")
}

/// The runs told of, as saved at p.
pub fn load(p: &Path) -> BTreeSet<String> {
    std::fs::read(p)
        .ok()
        .and_then(|b| crate::json::from_slice::<Vec<String>>(&b).ok())
        .map(|v| v.into_iter().collect())
        .unwrap_or_default()
}

/// Saves the runs told of at p.
pub fn save(p: &Path, told: &BTreeSet<String>) {
    let skip = told.len().saturating_sub(KEPT);
    let v: Vec<&String> = told.iter().skip(skip).collect();
    let _ = crate::write_json(p, &v);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_saved_is_loaded() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("n.json");
        assert!(load(&p).is_empty());
        let t: BTreeSet<String> = ["a\0r1", "b\0r2"].iter().map(|s| s.to_string()).collect();
        save(&p, &t);
        assert_eq!(load(&p), t);
    }
}
