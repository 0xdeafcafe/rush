//! Who rush says it is when it asks Anthropic about a sign-in: the
//! Claude Code installed here, by its version. Anthropic says what limit
//! resets an account has earned only to a client that can spend them, and
//! knows it by Claude Code's x-app and User-Agent (2.1.332's cd(): x-app
//! "cli", User-Agent "claude-cli/<version> (external, cli)"). Rust-only:
//! Go never asked for resets.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// The version said when no Claude Code can be found: the one whose
/// requests these were copied from.
const KNOWN: &str = "2.1.332";

/// How long a version found is kept before it's looked for again, so an
/// update is picked up within the hour without a look per request.
const KEEP: Duration = Duration::from_secs(3600);

static FOUND: LazyLock<Mutex<Option<(String, Instant)>>> = LazyLock::new(|| Mutex::new(None));

/// The User-Agent Claude Code sends, with the installed one's version.
pub fn user_agent() -> String {
    format!("claude-cli/{} (external, cli)", version())
}

/// The installed Claude Code's version, looked for at most once per KEEP.
pub fn version() -> String {
    let mut f = FOUND.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((v, at)) = f.as_ref()
        && at.elapsed() < KEEP
    {
        return v.clone();
    }
    let v = installed().unwrap_or_else(|| KNOWN.to_string());
    *f = Some((v.clone(), Instant::now()));
    v
}

/// The installed Claude Code's version: read off the folder it's
/// installed in when that names it (Homebrew's cask, Claude Code's own
/// installer), else what `claude --version` says.
fn installed() -> Option<String> {
    let p = program()?;
    let real = std::fs::canonicalize(&p).unwrap_or(p);
    if let Some(v) = version_in_path(&real) {
        return Some(v);
    }
    let o = rush_sys::cmd::output_within(
        Command::new(&real).arg("--version").env("NO_COLOR", "1"),
        Duration::from_secs(5),
    )
    .ok()?;
    version_in_output(&String::from_utf8_lossy(&o.out))
}

/// The real claude: the first on PATH that isn't rush's own stand-in,
/// else where Claude Code's installers put it.
fn program() -> Option<PathBuf> {
    let shims = rush_state::cache_path("shims");
    let path = std::env::var_os("PATH").unwrap_or_default();
    let home = crate::account::home_dir();
    std::env::split_paths(&path)
        .filter(|d| !d.as_os_str().is_empty() && *d != shims)
        .chain([home.join(".local/bin"), home.join(".claude/local")])
        .map(|d| d.join("claude"))
        .find(|c| runnable(c))
}

fn runnable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| !m.is_dir() && m.permissions().mode() & 0o111 != 0)
}

/// The version a folder of the install path names: ".../2.1.332/claude",
/// ".../versions/2.1.332".
pub(crate) fn version_in_path(p: &Path) -> Option<String> {
    p.components()
        .rev()
        .filter_map(|c| c.as_os_str().to_str())
        .find(|s| is_version(s))
        .map(str::to_string)
}

/// The version `claude --version` prints first: "2.1.332 (Claude Code)".
pub(crate) fn version_in_output(out: &str) -> Option<String> {
    out.split_whitespace()
        .next()
        .filter(|s| is_version(s))
        .map(str::to_string)
}

/// "2.1.332": three dot-separated numbers.
fn is_version(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_from_install_paths() {
        for (path, want) in [
            (
                "/opt/homebrew/Caskroom/claude-code@latest/2.1.332/claude",
                Some("2.1.332"),
            ),
            (
                "/Users/u/.local/share/claude/versions/2.1.340",
                Some("2.1.340"),
            ),
            ("/usr/local/bin/claude", None),
            ("/opt/2.1/claude", None),
            ("/opt/v2.1.3/claude", None),
        ] {
            assert_eq!(version_in_path(Path::new(path)).as_deref(), want, "{path}");
        }
    }

    #[test]
    fn versions_from_its_own_word() {
        for (out, want) in [
            ("2.1.332 (Claude Code)\n", Some("2.1.332")),
            ("  2.2.0\n", Some("2.2.0")),
            ("Claude Code 2.1.332\n", None),
            ("", None),
        ] {
            assert_eq!(version_in_output(out).as_deref(), want, "{out:?}");
        }
    }

    #[test]
    fn says_itself_as_claude_code() {
        let ua = user_agent();
        assert!(
            ua.starts_with("claude-cli/") && ua.ends_with(" (external, cli)"),
            "{ua}"
        );
        assert!(is_version(&version()), "{ua}");
    }
}
