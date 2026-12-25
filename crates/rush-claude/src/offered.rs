//! The models Claude Code itself says it offers, and which one each short
//! name runs. It answers every session's initialize with them (2.1.357:
//! {"models": [{"value", "resolvedModel", "displayName", …}]}), so a model
//! it comes to know shows in rush the next time a session starts, with no
//! new rush. Kept in rush's folder for the processes that start none.
//!
//! Rust-only.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::headless::ControlReply;

/// One model as Claude Code offers it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Offered {
    /// What --model takes: "opus", or "default".
    pub value: String,
    /// The id it runs: "claude-opus-5-6".
    pub resolved_model: String,
    pub description: String,
}

/// How long what was read stands before the file is looked at again.
const FRESH: Duration = Duration::from_secs(5);

type Read = (PathBuf, Instant, Arc<Vec<Offered>>);
static LAST: Mutex<Option<Read>> = Mutex::new(None);

fn path() -> PathBuf {
    rush_state::dir().join("claude-models.json")
}

/// The models in an initialize reply that are Claude's own; none when a
/// short name runs another's, as a provider riding Claude Code maps them:
/// they say nothing of Claude's.
fn of(reply: &ControlReply) -> Vec<Offered> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct R {
        models: Vec<Offered>,
    }
    let ms = reply
        .body
        .as_ref()
        .and_then(|b| serde_json::from_str::<R>(b.get()).ok())
        .unwrap_or_default()
        .models;
    let own = |m: &Offered| m.resolved_model.starts_with("claude-");
    let short = |m: &Offered| {
        let v = m.value.trim_end_matches("[1m]");
        ["default", "opus", "sonnet", "haiku", "fable"].contains(&v)
    };
    if ms.iter().any(|m| short(m) && !own(m)) {
        return Vec::new();
    }
    ms.into_iter()
        .filter(|m| !m.value.is_empty() && own(m))
        .collect()
}

/// Keeps what an initialize reply offers, when it says and it's news.
pub fn keep(reply: &ControlReply) {
    let ms = of(reply);
    if ms.is_empty() || *offered() == ms {
        return;
    }
    let p = path();
    if let Ok(b) = serde_json::to_vec_pretty(&ms)
        && crate::files::write_file_atomic(&p, &b, 0o600).is_ok()
    {
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((p, Instant::now(), Arc::new(ms)));
    }
}

/// What Claude Code last said it offers; empty when it never has.
pub fn offered() -> Arc<Vec<Offered>> {
    let p = path();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((lp, at, ms)) = last.as_ref()
        && *lp == p
        && at.elapsed() < FRESH
    {
        return ms.clone();
    }
    let ms: Arc<Vec<Offered>> = Arc::new(
        std::fs::read(&p)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default(),
    );
    *last = Some((p, Instant::now(), ms.clone()));
    ms
}

/// The id short name m runs, as Claude Code last said. An account may be
/// offered one only with its long context.
pub fn resolved(m: &str) -> Option<String> {
    let all = offered();
    all.iter()
        .find(|o| o.value == m)
        .or_else(|| all.iter().find(|o| o.value.strip_suffix("[1m]") == Some(m)))
        .map(|o| o.resolved_model.trim_end_matches("[1m]").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rush_core::adapter::Chooser;
    use rush_core::wire::RawJson;

    fn reply(body: &str) -> ControlReply {
        ControlReply {
            body: Some(RawJson::new(body).unwrap()),
            ..ControlReply::default()
        }
    }

    #[test]
    fn a_new_model_shows_once_claude_code_offers_it() {
        let d = tempfile::tempdir().unwrap();
        rush_state::set_thread_dir(Some(d.path().to_path_buf()));
        assert!(offered().is_empty());
        let named = |m: &str| crate::modelname::model_name(m);
        assert_eq!(named("opus"), "Opus 5.5");
        // Another provider's, riding Claude Code, isn't Claude's.
        keep(&reply(
            r#"{"models":[{"value":"opus","resolvedModel":"glm-5.3"}]}"#,
        ));
        keep(&reply(r#"{"commands":[]}"#));
        assert_eq!(named("opus"), "Opus 5.5");
        keep(&reply(
            r#"{"models":[
                {"value":"default","resolvedModel":"claude-opus-5-7","description":"Opus 5.7 · x"},
                {"value":"opus","resolvedModel":"claude-opus-5-7","description":"Opus 5.7 · x"},
                {"value":"their-own","resolvedModel":"glm-5.3"},
                {"value":"saga","resolvedModel":"claude-saga-6","description":"Saga 6 · For sagas"}]}"#,
        ));
        assert_eq!(named("opus[1m]"), "Opus 5.7");
        assert_eq!(named("sonnet"), "Sonnet 5.5", "one it didn't name");
        let c = crate::adapter::Claude::at(crate::account::Account::at("", d.path()));
        let ids: Vec<String> = c.choices().models.into_iter().map(|m| m.id).collect();
        assert_eq!(
            ids,
            ["opus", "opus[1m]", "sonnet", "haiku", "fable", "saga"]
        );
        use rush_core::adapter::DefaultModeler;
        assert_eq!(c.default_model(), "claude-opus-5-7");
        // Another process reads it from the file.
        *LAST.lock().unwrap() = None;
        assert_eq!(offered().len(), 3);
        // An account offered it only with the long context.
        keep(&reply(
            r#"{"models":[{"value":"opus[1m]","resolvedModel":"claude-opus-5-8[1m]"}]}"#,
        ));
        assert_eq!(named("opus"), "Opus 5.8");
        rush_state::set_thread_dir(None);
    }
}
