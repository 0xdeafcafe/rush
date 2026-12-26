//! The task list Claude Code keeps on disk (TaskCreate, TaskUpdate): a file
//! a task in the config folder's tasks/<session id>/, the same list for the
//! session and its subagents. It is read afresh for every reminder, so what
//! is counted here is what the agent is told of. Rust-only.

use std::path::Path;

use rush_core::adapter::TaskCounts;
use serde::Deserialize;

#[derive(Deserialize)]
struct Task {
    status: String,
}

/// How many tasks session's list has under config_dir, and how many of
/// them are finished; None without a list. A file that doesn't read as a
/// task (one being written) counts as neither: Claude Code leaves it out
/// too.
pub fn counts(config_dir: &Path, session: &str) -> Option<TaskCounts> {
    if session.is_empty() {
        return None;
    }
    // Claude Code's own spelling of a list's folder.
    let id: String = session
        .chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '_' | '-' => c,
            _ => '-',
        })
        .collect();
    let mut n = TaskCounts::default();
    for f in std::fs::read_dir(config_dir.join("tasks").join(id)).ok()? {
        let Ok(path) = f.map(|f| f.path()) else {
            continue;
        };
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let Some(t) = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Task>(&b).ok())
        else {
            continue;
        };
        n.total += 1;
        n.finished += usize::from(t.status == "completed");
    }
    Some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_a_lists_files() {
        let d = tempfile::tempdir().unwrap();
        let list = d.path().join("tasks").join("s-1");
        std::fs::create_dir_all(&list).unwrap();
        for (name, body) in [
            ("1.json", r#"{"id":"1","subject":"a","status":"completed"}"#),
            (
                "2.json",
                r#"{"id":"2","subject":"b","status":"in_progress"}"#,
            ),
            ("3.json", r#"{"id":"3","subject":"c","status":"pending"}"#),
            ("4.json", r#"{"id":"4","subj"#),
            (".highwatermark", "7"),
            (".lock", ""),
        ] {
            std::fs::write(list.join(name), body).unwrap();
        }
        let want = TaskCounts {
            total: 3,
            finished: 1,
        };
        assert_eq!(counts(d.path(), "s-1"), Some(want));
        assert_eq!(counts(d.path(), "s.1"), Some(want), "its folder's name");
        assert_eq!(counts(d.path(), "s-2"), None);
        assert_eq!(counts(d.path(), ""), None);
    }
}
