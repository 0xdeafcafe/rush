//! Who agy is signed in as on this machine, and how much of its plan is
//! used, as agy itself says: `agy login --status` and `agy usage --json`.
//! Where agy keeps its sign-in (a file over ssh, else the keychain or
//! secret service) is its own business: rush never opens it. Rust-only.

use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rush_core::time::{now, parse_rfc3339};
use rush_core::usage::{Quota, Source, Window};
use serde::Deserialize;

use crate::stream::nd;

/// How agy's sign-in stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    /// Signed in: the Google account's email and how, when agy says.
    In {
        email: String,
        method: String,
    },
    Out,
    /// It didn't answer, or is too old to be asked.
    Unknown,
}

/// What a signed-out agy's row says.
pub(crate) const SIGNED_OUT: &str = "not signed in to Google";

static STATUS: Mutex<Option<(Instant, String, Status)>> = Mutex::new(None);

/// How agy at bin is signed in, asked at most every two seconds.
pub(crate) fn status(bin: &str) -> Status {
    let mut kept = STATUS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, b, s)) = kept.as_ref()
        && b == bin
        && at.elapsed() < Duration::from_secs(2)
    {
        return s.clone();
    }
    let mut cmd = Command::new(bin);
    cmd.args(["login", "--status"]);
    let s = rush_sys::cmd::combined_within(&mut cmd, Duration::from_secs(20))
        .map(|o| parse_status(&String::from_utf8_lossy(&o.out)))
        .unwrap_or(Status::Unknown);
    *kept = Some((Instant::now(), bin.to_string(), s.clone()));
    s
}

/// What `agy login --status` printed: "Signed in as you@example.com (Google
/// OAuth)." or "Error: not signed in; run 'agy login' to sign in".
fn parse_status(text: &str) -> Status {
    for l in text.lines().map(str::trim) {
        if let Some(who) = l.strip_prefix("Signed in") {
            let who = who.trim_end_matches('.').trim();
            let (email, method) = who.split_once(" (").unwrap_or((who, ""));
            return Status::In {
                email: email.trim_start_matches("as ").trim().into(),
                method: method.trim_end_matches(')').into(),
            };
        }
        if l.contains("not signed in") || l.contains("not logged in") {
            return Status::Out;
        }
    }
    Status::Unknown
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Said {
    #[serde(deserialize_with = "nd")]
    command: Ran,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Ran {
    #[serde(deserialize_with = "nd")]
    data: Usage,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Usage {
    #[serde(deserialize_with = "nd")]
    groups: Vec<Group>,
}

/// Models that share a limit.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Group {
    #[serde(deserialize_with = "nd")]
    name: String,
    #[serde(deserialize_with = "nd")]
    buckets: Vec<Bucket>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Bucket {
    #[serde(deserialize_with = "nd")]
    id: String,
    /// "weekly".
    #[serde(deserialize_with = "nd")]
    window: String,
    /// Left out when agy has no number for it.
    remaining_fraction: Option<f64>,
    #[serde(deserialize_with = "nd")]
    reset_time: String,
}

/// What `agy usage --json` says of the plan's limits.
pub(crate) fn quota(bin: &str) -> Result<Quota, String> {
    if bin.is_empty() {
        return Err("Antigravity CLI is not installed".into());
    }
    let mut cmd = Command::new(bin);
    cmd.args(["usage", "--json"]);
    let o = rush_sys::cmd::output_within(&mut cmd, Duration::from_secs(20))
        .map_err(|e| format!("agy usage: {e}"))?;
    if !o.ok() {
        return Err(match status(bin) {
            Status::Out => format!("{SIGNED_OUT}: sign in again"),
            _ => "agy couldn't read its limits from Google".into(),
        });
    }
    parse_usage(&o.out).ok_or_else(|| "agy's limits couldn't be read".into())
}

fn parse_usage(b: &[u8]) -> Option<Quota> {
    let said: Said = serde_json::from_slice(b).ok()?;
    let groups = said.command.data.groups;
    let many = groups.len() > 1;
    let mut q = Quota {
        fetched_at: now(),
        source: Source::Fetched,
        ..Quota::default()
    };
    for g in &groups {
        let whose = g.name.trim_end_matches(" Models");
        for b in &g.buckets {
            let Some(left) = b.remaining_fraction else {
                continue;
            };
            let (label, span) = match b.window.as_str() {
                "weekly" => ("7d", 7 * 24),
                "daily" => ("24h", 24),
                "five_hour" | "5h" => ("5h", 5),
                w => (w, 0),
            };
            q.windows.push(Window {
                id: b.id.clone(),
                label: if many {
                    format!("{whose} {label}")
                } else {
                    label.into()
                },
                name: format!("{} {}", g.name, b.window),
                span: Duration::from_secs(span * 3600),
                percent: ((1.0 - left) * 100.0).clamp(0.0, 100.0),
                resets_at: parse_rfc3339(&b.reset_time),
                ..Window::default()
            });
        }
    }
    Some(q)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_as_agy_says_it() {
        for (said, want) in [
            (
                "Signed in as you@example.com (Google OAuth).\n",
                Status::In {
                    email: "you@example.com".into(),
                    method: "Google OAuth".into(),
                },
            ),
            (
                "W0101 19:12 composite_token_storage.go:1000] Failed to load stored token from keyring\nSigned in.\n",
                Status::In {
                    email: String::new(),
                    method: String::new(),
                },
            ),
            (
                "Error: not signed in; run 'agy login' to sign in\n",
                Status::Out,
            ),
            ("Error: unknown command \"login\"\n", Status::Unknown),
            ("", Status::Unknown),
        ] {
            assert_eq!(parse_status(said), want, "{said}");
        }
    }

    #[test]
    fn limits_as_agy_says_them() {
        let one = br#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-weekly","window":"weekly","remaining_fraction":0.75,"reset_time":"2027-01-08T18:22:05Z"},{"id":"unmetered","window":"weekly"}]}]}}}"#;
        let q = parse_usage(one).unwrap();
        assert_eq!(q.windows.len(), 1, "one with no number left out");
        let w = &q.windows[0];
        assert_eq!((w.label.as_str(), w.percent), ("7d", 25.0));
        assert_eq!(w.span, Duration::from_secs(7 * 24 * 3600));
        assert_eq!(w.resets_at, parse_rfc3339("2027-01-08T18:22:05Z"));
        let two = br#"{"command":{"data":{"groups":[{"name":"Gemini Models","buckets":[{"window":"weekly","remaining_fraction":1}]},{"name":"Claude Models","buckets":[{"window":"5h","remaining_fraction":0}]}]}}}"#;
        let labels: Vec<String> = parse_usage(two)
            .unwrap()
            .windows
            .into_iter()
            .map(|w| format!("{} {}", w.label, w.percent))
            .collect();
        assert_eq!(labels, ["Gemini 7d 0", "Claude 5h 100"]);
        assert!(parse_usage(b"Please sign in").is_none());
    }
}
