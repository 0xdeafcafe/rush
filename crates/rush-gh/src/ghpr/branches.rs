//! Pull requests by branch: a session works on one branch, and its pull
//! request is the one GitHub has for it, whichever agent made it. One gh pr
//! list per repository covers every session in it: asked in the
//! background, kept here for the process, and asked again at most every
//! BRANCH_EVERY while something reads it, or at once on refresh.
//!
//! Ported from internal/ghpr/branches.go.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rush_core::time::Ms;
use serde::Deserialize;

use super::{Error, Gh, RawChk, check, gh_err, lock, null_or};
use crate::rfc3339::{de_time, null_default};

/// Status is a pull request as a session needs it, found by its branch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub number: u64,
    pub title: String,
    pub url: String,
    /// its head branch
    pub branch: String,
    /// open, draft, merged or closed
    pub state: String,
    /// checks is how its checks went, all told: pass, fail or pending; ""
    /// when it has none. failing names the first that failed.
    pub checks: String,
    pub failing: String,
    /// review is approved or changes (requested); "" while neither.
    pub review: String,
    /// the commit GitHub has at its head
    pub head_oid: String,
    /// when it was merged; 0 when it wasn't
    pub merged_at: Ms,
}

impl Status {
    /// merged is a pull request merged, squashed or not.
    pub fn merged(&self) -> bool {
        self.state == "merged"
    }

    /// open is a pull request still open, draft or not.
    pub fn open(&self) -> bool {
        self.state == "open" || self.state == "draft"
    }
}

/// BRANCH_EVERY is how often, at most, a repository's pull requests are
/// asked again while they're read.
pub const BRANCH_EVERY: Duration = Duration::from_secs(60);

/// QUIET_EVERY is how often they're asked again when nothing says they'd
/// have changed: gh can't say (none installed, not on GitHub, signed out),
/// the session that reads them is quiet, or you can't push there and have
/// no pull request open.
pub const QUIET_EVERY: Duration = Duration::from_secs(600);

/// branch_fields are what gh is asked for of each pull request by branch.
const BRANCH_FIELDS: &str = "number,title,state,headRefName,headRefOid,isDraft,statusCheckRollup,reviewDecision,mergedAt,url";

/// Pull requests by head branch, shared with every reader.
pub type ByBranch = Arc<HashMap<String, Status>>;

/// BranchRepo is what GitHub last said of one repository's pull requests.
#[derive(Default)]
pub(crate) struct BranchRepo {
    /// when it was last asked; None before
    at: Option<Instant>,
    by: Option<ByBranch>,
    /// why it couldn't say, last time: no gh, not GitHub, signed out
    err: String,
    asking: bool,
    /// GitHub says you can't push to it.
    read_only: bool,
}

impl Gh {
    /// by_branch is root's pull requests by head branch, as GitHub last
    /// said them; it never waits on GitHub. ok is false until GitHub has
    /// answered once, and while gh can't (not installed, not on GitHub,
    /// signed out). An answer older than BRANCH_EVERY is asked for again in
    /// the background, or one older than QUIET_EVERY where that will do.
    pub fn by_branch(&self, root: &str) -> (Option<ByBranch>, bool) {
        self.read(root, "", true)
    }

    /// read is by_branch for a session on branch, which is active when it
    /// works or did lately.
    fn read(&self, root: &str, branch: &str, active: bool) -> (Option<ByBranch>, bool) {
        if root.is_empty() {
            return (None, false);
        }
        let mut repos = lock(&self.inner.branches);
        let r = repos.entry(root.to_string()).or_default();
        // Yours may be open where you can't push: it came from a fork.
        let open = || {
            let by = r.by.as_ref();
            by.and_then(|by| by.get(branch)).is_some_and(Status::open)
        };
        let every = if active && r.err.is_empty() && (!r.read_only || open()) {
            BRANCH_EVERY
        } else {
            QUIET_EVERY
        };
        if !r.asking && r.at.is_none_or(|at| at.elapsed() >= every) {
            self.ask(root, r);
        }
        (r.by.clone(), r.by.is_some() && r.err.is_empty())
    }

    /// for_branch is the pull request GitHub has for branch in root, as
    /// last said. active is whether what reads it works or did lately: it's
    /// asked again each BRANCH_EVERY then, else each QUIET_EVERY.
    pub fn for_branch(&self, root: &str, branch: &str, active: bool) -> Option<Status> {
        if branch.is_empty() {
            return None;
        }
        let (by, _) = self.read(root, branch, active);
        by?.get(branch).cloned()
    }

    /// refresh asks GitHub again about root's pull requests now, in the
    /// background, however recently it was: on demand, as when a session's
    /// pull request is opened or merged from rush.
    pub fn refresh(&self, root: &str) {
        if root.is_empty() {
            return;
        }
        let mut repos = lock(&self.inner.branches);
        let r = repos.entry(root.to_string()).or_default();
        if !r.asking {
            self.ask(root, r);
        }
    }

    /// look_branches asks GitHub about root's pull requests and waits for
    /// the answer, keeping it for by_branch too; one fresher than
    /// BRANCH_EVERY is used as it is. For what runs off the UI and must know
    /// now: git-clean.
    pub fn look_branches(&self, root: &str) -> Result<ByBranch, Error> {
        {
            let repos = lock(&self.inner.branches);
            if let Some(r) = repos.get(root)
                && let Some(by) = &r.by
                && r.err.is_empty()
                && r.at.is_some_and(|at| at.elapsed() < BRANCH_EVERY)
            {
                return Ok(by.clone());
            }
        }
        let got = self.list_branches(root).map(Arc::new);
        self.keep(root, got.clone());
        got
    }

    /// ask asks GitHub in the background. Called with branches held.
    fn ask(&self, root: &str, r: &mut BranchRepo) {
        let gh = self.clone();
        let root = root.to_string();
        // Refused a thread, it's asked at the next look.
        let asked = rush_core::threads::start("gh-branches", move || {
            // A runner that panics still lets go of asking, or root would
            // never be asked again (Go's goroutine would take the process
            // down instead).
            let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _pass = gh.inner.gate.enter();
                let got = gh.list_branches(&root).map(Arc::new);
                if got.is_ok() {
                    let read_only = !gh.named(&root).push;
                    lock(&gh.inner.branches)
                        .entry(root.clone())
                        .or_default()
                        .read_only = read_only;
                }
                got
            }))
            .unwrap_or_else(|_| Err(Error::Gh("gh panicked".into())));
            gh.keep(&root, got);
        });
        r.asking = asked.is_ok();
    }

    /// keep takes in GitHub's answer for root. One that failed keeps what it
    /// said before, and is asked again after QUIET_EVERY.
    fn keep(&self, root: &str, got: Result<ByBranch, Error>) {
        {
            let mut repos = lock(&self.inner.branches);
            let r = repos.entry(root.to_string()).or_default();
            r.asking = false;
            r.at = Some(Instant::now());
            r.err.clear();
            match got {
                Ok(by) => r.by = Some(by),
                Err(e) => r.err = e.to_string(),
            }
        }
        let changed = lock(&self.inner.changed).clone();
        if let Some(f) = changed {
            f(root);
        }
    }

    /// list_branches asks gh for root's last hundred pull requests, of any
    /// state, by head branch.
    fn list_branches(&self, root: &str) -> Result<HashMap<String, Status>, Error> {
        let out = self
            .gh(
                root,
                &[
                    "pr",
                    "list",
                    "--state",
                    "all",
                    "--limit",
                    "100",
                    "--json",
                    BRANCH_FIELDS,
                ],
            )
            .map_err(gh_err)?;
        parse_branches(&out)
    }
}

#[cfg(test)]
impl Gh {
    /// Makes root's last answer older by d.
    pub(crate) fn make_older(&self, root: &str, d: Duration) {
        if let Some(r) = lock(&self.inner.branches).get_mut(root) {
            r.at = r.at.and_then(|at| at.checked_sub(d));
        }
    }

    /// Whether root is being asked about now.
    pub(crate) fn asking(&self, root: &str) -> bool {
        lock(&self.inner.branches)
            .get(root)
            .is_some_and(|r| r.asking)
    }
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RawBranchPR {
    #[serde(deserialize_with = "null_default")]
    number: u64,
    #[serde(deserialize_with = "null_default")]
    title: String,
    #[serde(deserialize_with = "null_default")]
    url: String,
    #[serde(deserialize_with = "null_default")]
    state: String,
    #[serde(deserialize_with = "null_default")]
    is_draft: bool,
    #[serde(deserialize_with = "null_default")]
    head_ref_name: String,
    #[serde(deserialize_with = "null_default")]
    head_ref_oid: String,
    #[serde(rename = "reviewDecision", deserialize_with = "null_default")]
    decision: String,
    #[serde(rename = "statusCheckRollup", deserialize_with = "null_default")]
    rollup: Vec<RawChk>,
    #[serde(deserialize_with = "de_time")]
    merged_at: Ms,
}

/// parse_branches reads gh pr list's JSON as pull requests by head branch.
/// A branch with several keeps the one that matters most: open, then
/// merged, then closed; the newest of those.
pub fn parse_branches(b: &[u8]) -> Result<HashMap<String, Status>, Error> {
    let raw: Vec<RawBranchPR> = null_or(b)?;
    let mut by: HashMap<String, Status> = HashMap::with_capacity(raw.len());
    for r in raw {
        let mut s = Status {
            number: r.number,
            title: r.title,
            url: r.url,
            branch: r.head_ref_name,
            head_oid: r.head_ref_oid,
            merged_at: r.merged_at,
            ..Default::default()
        };
        s.state = match r.state.as_str() {
            "MERGED" => "merged",
            "CLOSED" => "closed",
            _ if r.is_draft => "draft",
            _ => "open",
        }
        .into();
        s.review = match r.decision.as_str() {
            "APPROVED" => "approved",
            "CHANGES_REQUESTED" => "changes",
            _ => "",
        }
        .into();
        for c in r.rollup.iter().map(check) {
            if c.state == "failed" {
                if s.checks != "fail" {
                    s.checks = "fail".into();
                    s.failing = c.name;
                }
            } else if c.state == "pending" && s.checks != "fail" {
                s.checks = "pending".into();
            } else if s.checks.is_empty() {
                s.checks = "pass".into();
            }
        }
        if let Some(was) = by.get(&s.branch)
            && !matters(&s, was)
        {
            continue;
        }
        by.insert(s.branch.clone(), s);
    }
    Ok(by)
}

/// matters is whether a matters more than b for their branch: open beats
/// merged beats closed, then the newer.
fn matters(a: &Status, b: &Status) -> bool {
    let rank = |s: &Status| {
        if s.open() {
            2
        } else if s.merged() {
            1
        } else {
            0
        }
    };
    if rank(a) != rank(b) {
        return rank(a) > rank(b);
    }
    a.number > b.number
}
