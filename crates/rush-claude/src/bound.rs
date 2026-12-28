//! The git worktree a conversation is bound to: Claude Code writes each
//! entering and leaving of one to the transcript, and again near its end as
//! it grows, so the last such line is the binding now. Rust-only.

use std::path::Path;

use rush_core::tailread::BackLines;
use serde::Deserialize;

/// How much of a transcript's end is looked through.
const BOUND_TAIL: u64 = 4 << 20;

const TYPE: &str = "worktree-state";

#[derive(Deserialize)]
struct Line {
    #[serde(rename = "type")]
    typ: String,
    #[serde(rename = "worktreeSession")]
    session: Option<Bound>,
}

#[derive(Deserialize)]
struct Bound {
    #[serde(rename = "worktreePath")]
    path: String,
}

/// The worktree the transcript at path is bound to; None when it's in none,
/// or its end doesn't say.
pub(crate) fn bound_in(path: &Path) -> Option<String> {
    let f = std::fs::File::open(path).ok()?;
    let size = f.metadata().ok()?.len();
    let mut back = BackLines::new(f, size).ok()?;
    let from = size.saturating_sub(BOUND_TAIL);
    let has = memchr::memmem::Finder::new(TYPE);
    while let Some((at, l)) = back.next_line().ok()? {
        if has.find(&l).is_some()
            && let Ok(line) = serde_json::from_slice::<Line>(&l)
            && line.typ == TYPE
        {
            return line.session.map(|s| s.path).filter(|p| !p.is_empty());
        }
        if at <= from {
            break;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_state_is_the_binding() {
        let into = |p: &str| {
            format!(
                r#"{{"type":"worktree-state","worktreeSession":{{"originalCwd":"/r","worktreePath":"{p}"}},"sessionId":"s"}}"#
            )
        };
        let out = r#"{"sessionId":"s","worktreeSession":null,"type":"worktree-state"}"#.to_string();
        let said =
            r#"{"type":"user","message":{"content":"a \"worktree-state\" line"}}"#.to_string();
        let big = format!(r#"{{"type":"user","x":"{}"}}"#, "y".repeat(1 << 20));
        let past: Vec<String> = [into("/a")]
            .into_iter()
            .chain(std::iter::repeat_n(big.clone(), 5))
            .collect();
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("t.jsonl");
        for (what, lines, want) in [
            ("never in one", vec![said.clone()], None),
            ("in one", vec![into("/a"), said.clone(), big], Some("/a")),
            ("into another", vec![into("/a"), into("/a/b")], Some("/a/b")),
            ("left", vec![into("/a"), out.clone(), said], None),
            ("in again", vec![out, into("/a")], Some("/a")),
            ("too far back", past, None),
        ] {
            std::fs::write(&p, lines.join("\n") + "\n").unwrap();
            assert_eq!(bound_in(&p).as_deref(), want, "{what}");
        }
        assert_eq!(bound_in(&d.path().join("none.jsonl")), None);
    }
}
