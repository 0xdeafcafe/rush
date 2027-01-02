//! Grok's account as its own CLI tells it: who is signed in (grok whoami)
//! and what's left of the plan (grok usage). Both are asked of the CLI, which
//! keeps its token and renews it; rush only looks at whether there is one.

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use rush_core::adapter::{
    self, Account, AccountSummary, AccountSummaryReader, KeyChecker, Profile, QuotaSource,
};
use rush_core::time::{Ms, now, parse_rfc3339};
use rush_core::usage::{Quota, SEVEN_DAY, Source, Window};
use serde::Deserialize;

use super::Grok;
use crate::rpc::Error;
use crate::util::env;

/// Where Grok keeps its sign-in, in its home.
pub(super) const CREDS_FILE: &str = "auth.json";

/// The xAI API key Grok runs on when nobody is signed in.
pub(super) const KEY_ENV: &str = "XAI_API_KEY";

/// How long Grok has to say who is signed in, and to read the plan, for
/// which it starts its background service.
const WHOAMI_WITHIN: Duration = Duration::from_secs(20);
const USAGE_WITHIN: Duration = Duration::from_secs(45);

fn fail(text: impl Into<String>) -> adapter::Error {
    Box::new(Error::other(text))
}

/// Whether Grok's sign-in file holds a credential. Nothing of it is kept.
fn signed_in(dir: &str) -> bool {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Entry {
        key: String,
        refresh_token: String,
    }
    std::fs::read(Path::new(dir).join(CREDS_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<HashMap<String, Entry>>(&b).ok())
        .is_some_and(|m| {
            m.values()
                .any(|e| !e.key.is_empty() || !e.refresh_token.is_empty())
        })
}

/// What cmd prints, run within limit.
fn says(mut cmd: Command, limit: Duration) -> Result<Vec<u8>, String> {
    let name = cmd
        .get_args()
        .next()
        .map(|a| a.to_string_lossy().into_owned())
        .unwrap_or_default();
    let out =
        rush_sys::cmd::output_within(&mut cmd, limit).map_err(|e| format!("grok {name}: {e}"))?;
    Ok(out.out)
}

/// grok whoami --format json, as an account.
pub(super) fn summary_of(body: &[u8]) -> Option<AccountSummary> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct User {
        email: Option<String>,
    }
    #[derive(Deserialize, Default)]
    #[serde(default, rename_all = "camelCase")]
    struct R {
        is_authenticated: bool,
        user_info: Option<User>,
    }
    let r: R = serde_json::from_slice(body).ok()?;
    if !r.is_authenticated {
        return Some(AccountSummary {
            status: "not signed in".into(),
            ..AccountSummary::default()
        });
    }
    Some(AccountSummary {
        signed_in: true,
        status: "signed in".into(),
        method: "Grok sign-in".into(),
        email: r.user_info.and_then(|u| u.email).unwrap_or_default(),
        ..AccountSummary::default()
    })
}

/// grok usage --json, as a quota.
pub(super) fn quota_of(body: &[u8], now: Ms) -> Result<Quota, String> {
    #[derive(Deserialize, Default)]
    #[serde(default, rename_all = "camelCase")]
    struct Spent {
        used_cents: f64,
    }
    #[derive(Deserialize, Default)]
    #[serde(default, rename_all = "camelCase")]
    struct R {
        status: String,
        plan: Option<String>,
        period: Option<String>,
        used_percent: Option<f64>,
        resets_at: Option<String>,
        pay_as_you_go: Option<Spent>,
    }
    let r: R = serde_json::from_slice(body).map_err(|e| format!("grok usage: {e}"))?;
    if r.status != "ok" {
        return Err("Grok couldn't read the plan's usage".into());
    }
    let mut q = Quota {
        plan: r.plan.unwrap_or_default(),
        fetched_at: now,
        source: Source::Fetched,
        ..Quota::default()
    };
    if let Some(percent) = r.used_percent {
        const DAY: u64 = 24 * 60 * 60;
        let period = r.period.unwrap_or_default();
        let (id, label, days) = match period.as_str() {
            "weekly" => (SEVEN_DAY, "7d", 7),
            "daily" => ("day", "1d", 1),
            "monthly" => ("month", "month", 30),
            _ => ("plan", "plan", 0),
        };
        q.windows.push(Window {
            id: id.into(),
            label: label.into(),
            name: if period.is_empty() {
                "plan".into()
            } else {
                period
            },
            span: Duration::from_secs(days * DAY),
            percent,
            resets_at: r.resets_at.as_deref().map_or(0, parse_rfc3339),
            ..Window::default()
        });
    }
    if let Some(p) = r.pay_as_you_go.filter(|p| p.used_cents > 0.0) {
        q.balance = format!("${:.2} beyond the plan", p.used_cents / 100.0);
    }
    Ok(q)
}

impl KeyChecker for Grok {
    /// Looks for a credential without starting Grok or asking anyone.
    fn check_key(&self, p: &Profile) -> adapter::Result<()> {
        if signed_in(&Grok::dir(p)) || !env(KEY_ENV).is_empty() {
            return Ok(());
        }
        Err(fail(
            "Grok isn't signed in: open Sign in, or set XAI_API_KEY",
        ))
    }
}

impl AccountSummaryReader for Grok {
    fn account_summary(&self, p: &Profile) -> AccountSummary {
        if !signed_in(&Grok::dir(p)) {
            if !env(KEY_ENV).is_empty() {
                return AccountSummary {
                    signed_in: true,
                    status: "API key".into(),
                    method: format!("{KEY_ENV} in the environment"),
                    ..AccountSummary::default()
                };
            }
            return AccountSummary {
                status: "not signed in".into(),
                ..AccountSummary::default()
            };
        }
        let asked = self
            .command(p)
            .map_err(|e| e.to_string())
            .and_then(|mut cmd| {
                cmd.args(["whoami", "--format", "json"]);
                says(cmd, WHOAMI_WITHIN)
            });
        let (got, why) = match asked {
            Ok(b) => (summary_of(&b), String::new()),
            Err(e) => (None, e),
        };
        got.unwrap_or_else(|| AccountSummary {
            signed_in: true,
            status: "credentials available".into(),
            method: "Grok sign-in".into(),
            note: if why.is_empty() {
                "Grok didn't say whose account it is".into()
            } else {
                why
            },
            ..AccountSummary::default()
        })
    }
}

impl QuotaSource for Grok {
    /// The plan's allowance, which asking spends nothing of.
    fn quota(&self, p: &Profile, _: &Account) -> adapter::Result<Quota> {
        if !signed_in(&Grok::dir(p)) {
            return Err(fail("Grok isn't signed in: run grok login"));
        }
        let mut cmd = self.command(p)?;
        cmd.args(["usage", "--json"]);
        let out = says(cmd, USAGE_WITHIN).map_err(fail)?;
        quota_of(&out, now()).map_err(fail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grok ended at its time limit says so in plain words.
    #[test]
    fn ended_at_its_limit_it_took_too_long() {
        let mut cmd = Command::new("sleep");
        cmd.arg("30");
        let e = says(cmd, Duration::from_millis(50)).unwrap_err();
        assert_eq!(e, "grok 30: took too long");
    }
}
