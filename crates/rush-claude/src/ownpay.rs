//! Whether a Claude Code session pays with credentials from its
//! environment: a token or API key set there, or a cloud's set-up. Claude
//! Code takes those ahead of the sign-in in its config folder, so the
//! login the folder is signed in as isn't who pays, and neither its limits
//! nor a switch of logins have anything to do with the session. Rust-only.

use std::collections::{BTreeMap, HashMap};

use rush_core::adapter::Profile;
use rush_state::settingsfile::File as Settings;
use serde_json::Value;

use crate::account::Account;

/// Variables that hold credentials, or the file they're read from.
const HELD: [&str; 6] = [
    "CLAUDE_CODE_OAUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR",
    "CLAUDE_CODE_API_KEY_FILE_DESCRIPTOR",
    "CLAUDE_CODE_GATEWAY_TOKEN_FILE_DESCRIPTOR",
];

/// Variables that turn on another way to reach the models, paid there.
const CLOUDS: [&str; 7] = [
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_USE_ANTHROPIC_AWS",
    "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
    "CLAUDE_CODE_USE_MANTLE",
    "CLAUDE_CODE_USE_GATEWAY",
];

/// Whether a session of acct in dir, started with env on top of what this
/// process has, pays with its environment's credentials.
pub(crate) fn own_pay(env: &[String], acct: &Account, dir: &str) -> bool {
    let p = Profile {
        dir: acct.config_dir.to_string_lossy().into_owned(),
        ..Profile::default()
    };
    let mut files: Vec<String> = crate::settings::settings_files(&p, dir)
        .into_iter()
        .map(|f| f.path)
        .collect();
    files.push(MANAGED.into());
    pays(|k| std::env::var(k).ok(), env, &files)
}

/// The settings a machine's owner sets for everyone on it.
const MANAGED: &str = if cfg!(target_os = "macos") {
    "/Library/Application Support/ClaudeCode/managed-settings.json"
} else {
    "/etc/claude-code/managed-settings.json"
};

/// own_pay, over the environment had, then env's, then each settings
/// file's, the last to set a variable having the last word.
fn pays(had: impl Fn(&str) -> Option<String>, env: &[String], files: &[String]) -> bool {
    let mut vars: HashMap<&str, String> = HashMap::new();
    for k in HELD.into_iter().chain(CLOUDS) {
        let set = env.iter().rev().find_map(|e| match e.split_once('=') {
            Some((n, v)) if n == k => Some(v.to_string()),
            _ => None,
        });
        if let Some(v) = set.or_else(|| had(k)) {
            vars.insert(k, v);
        }
    }
    let mut helper = false;
    for f in files {
        let Ok(s) = Settings::load(f) else { continue };
        helper |= !s.string("apiKeyHelper").is_empty();
        let set: BTreeMap<String, Value> = s.get("env").unwrap_or_default();
        for k in HELD.into_iter().chain(CLOUDS) {
            match set.get(k) {
                Some(Value::String(v)) => vars.insert(k, v.clone()),
                Some(v) => vars.insert(k, v.to_string()),
                None => continue,
            };
        }
    }
    let var = |k: &str| vars.get(k).map_or("", |v| v.trim());
    helper
        || HELD.iter().any(|k| !var(k).is_empty())
        || CLOUDS
            .iter()
            .any(|k| matches!(var(k).to_lowercase().as_str(), "1" | "true" | "yes" | "on"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_pays() {
        const TOKEN: &str = "CLAUDE_CODE_OAUTH_TOKEN";
        // What the host has, what the session starts with, and yours,
        // then the project's settings.json.
        type Case<'a> = (
            &'a str,
            &'a [(&'a str, &'a str)],
            &'a [&'a str],
            [&'a str; 2],
            bool,
        );
        let cases: [Case; 14] = [
            ("its login", &[], &["TMPDIR=/t"], ["", ""], false),
            ("the host's token", &[(TOKEN, "t")], &[], ["", ""], true),
            (
                "its own token",
                &[],
                &["CLAUDE_CODE_OAUTH_TOKEN=t"],
                ["", ""],
                true,
            ),
            ("a key", &[], &["ANTHROPIC_API_KEY=k"], ["", ""], true),
            (
                "a bearer token",
                &[],
                &["ANTHROPIC_AUTH_TOKEN=k"],
                ["", ""],
                true,
            ),
            (
                "the host's, emptied",
                &[("ANTHROPIC_API_KEY", "k")],
                &["ANTHROPIC_API_KEY="],
                ["", ""],
                false,
            ),
            (
                "Bedrock",
                &[("CLAUDE_CODE_USE_BEDROCK", "1")],
                &[],
                ["", ""],
                true,
            ),
            (
                "Vertex",
                &[],
                &["CLAUDE_CODE_USE_VERTEX=true"],
                ["", ""],
                true,
            ),
            (
                "Bedrock off",
                &[],
                &["CLAUDE_CODE_USE_BEDROCK=0"],
                ["", ""],
                false,
            ),
            (
                "your settings",
                &[],
                &[],
                [r#"{"env":{"CLAUDE_CODE_OAUTH_TOKEN":"t"}}"#, ""],
                true,
            ),
            (
                "the project's settings",
                &[],
                &[],
                ["", r#"{"env":{"CLAUDE_CODE_USE_BEDROCK":1}}"#],
                true,
            ),
            (
                "a command that says the key",
                &[],
                &[],
                [r#"{"apiKeyHelper":"get-key"}"#, ""],
                true,
            ),
            (
                "settings that empty the host's",
                &[(TOKEN, "t")],
                &[],
                ["", r#"{"env":{"CLAUDE_CODE_OAUTH_TOKEN":""}}"#],
                false,
            ),
            (
                "only where requests go",
                &[],
                &["ANTHROPIC_BASE_URL=http://127.0.0.1"],
                ["", ""],
                false,
            ),
        ];
        for (name, had, env, settings, want) in cases {
            let d = tempfile::tempdir().unwrap();
            let files: Vec<String> = ["yours.json", "project.json"]
                .iter()
                .zip(settings)
                .map(|(f, s)| {
                    let p = d.path().join(f);
                    if !s.is_empty() {
                        std::fs::write(&p, s).unwrap();
                    }
                    p.to_string_lossy().into_owned()
                })
                .collect();
            let env: Vec<String> = env.iter().map(|s| s.to_string()).collect();
            let had = |k: &str| had.iter().find(|h| h.0 == k).map(|h| h.1.to_string());
            assert_eq!(pays(had, &env, &files), want, "{name}");
        }
    }
}
