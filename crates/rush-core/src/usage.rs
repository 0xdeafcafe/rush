//! What agents spend: tokens, and the quota windows an account has left.
//! It knows no provider; adapters fill it in. After Go's
//! internal/agent/usage: tokens.go, quota.go, reading.go, cache.go,
//! context.go and start.go.
//!
//! Times are Unix milliseconds (0 is unknown, Go's zero time), written as
//! Go writes them, so the quota file Go keeps reads and writes the same.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::time::{self, Ms};
use crate::wire;

/// Tokens by kind (Go's usage.TokenUsage). Providers without a prompt
/// cache leave the cache fields zero.
pub use crate::agent::TokenUsage;

/// TokenUsage as Go writes it: every field, by its Go name.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct TokenUsageWire {
    #[serde(rename = "Input")]
    input: i64,
    #[serde(rename = "Output")]
    output: i64,
    #[serde(rename = "CacheRead")]
    cache_read: i64,
    #[serde(rename = "CacheWrite5m")]
    cache_write_5m: i64,
    #[serde(rename = "CacheWrite1h")]
    cache_write_1h: i64,
    #[serde(rename = "Reasoning")]
    reasoning: i64,
}

impl Serialize for TokenUsage {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        TokenUsageWire {
            input: self.input,
            output: self.output,
            cache_read: self.cache_read,
            cache_write_5m: self.cache_write_5m,
            cache_write_1h: self.cache_write_1h,
            reasoning: self.reasoning,
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for TokenUsage {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<TokenUsage, D::Error> {
        let w = Option::<TokenUsageWire>::deserialize(d)?.unwrap_or_default();
        Ok(TokenUsage {
            input: w.input,
            output: w.output,
            cache_read: w.cache_read,
            cache_write_5m: w.cache_write_5m,
            cache_write_1h: w.cache_write_1h,
            reasoning: w.reasoning,
        })
    }
}

/// A reading's Problem when its sign-in has expired, one rush may be able
/// to refresh.
pub const EXPIRED: &str = "sign-in expired";

/// How old a reading may get before it's read again. Every rush process
/// and session shares them, so however many are open an account is asked
/// once in that time.
pub const EVERY: Duration = Duration::from_secs(5 * 60);

/// How far ahead rush looks for an account filling up: past the next
/// reading, and the turns already under way on it when it switches.
pub const LEAD: Duration = Duration::from_secs(2 * 5 * 60);

/// What reading other agents' limits is called where rush shows what
/// waits on the network.
pub const JOB: &str = "Other agents' limits";

const HOUR_MS: f64 = 3_600_000.0;

/// How far a failed read in a row backs off at most: past the first,
/// each waits twice as long as the last (backoff).
pub const BACKOFF_MOST: Duration = Duration::from_secs(60 * 60);

/// How long after its nth failed read in a row an account is read again:
/// EVERY, then twice that each time, at most BACKOFF_MOST; nothing before
/// the first. Rust-only: Go asked again every EVERY however often it
/// failed, from every process.
pub fn backoff(failures: i64) -> Duration {
    if failures <= 0 {
        return Duration::ZERO;
    }
    let doublings = (failures - 1).min(8) as u32;
    (EVERY * 2u32.pow(doublings)).min(BACKOFF_MOST)
}

/// How long one read of an account's limits may take, every request it
/// makes together: Go's cache.go gave its fetch a 30-second context.
pub const DEADLINE: Duration = Duration::from_secs(30);

thread_local! {
    /// When this thread's read of an account's limits must be done by;
    /// 0 while it isn't reading one.
    static DEADLINE_BY: std::cell::Cell<Ms> = const { std::cell::Cell::new(0) };
}

/// This thread's read of an account's limits under way, its deadline set
/// until it drops: what Go's context carried down to each request. The
/// requests it makes ask [`within`] how long they may wait.
#[must_use]
pub struct Deadline {
    was: Ms,
}

impl Deadline {
    /// A deadline d from now, or the one already set when that's sooner.
    pub fn start(d: Duration) -> Deadline {
        let by = time::now().saturating_add(d.as_millis() as Ms);
        let was = DEADLINE_BY.with(|c| c.get());
        let by = if was != 0 { was.min(by) } else { by };
        DEADLINE_BY.with(|c| c.set(by));
        Deadline { was }
    }
}

impl Drop for Deadline {
    fn drop(&mut self) {
        DEADLINE_BY.with(|c| c.set(self.was));
    }
}

/// How long a request may wait: cap, or what's left of this thread's
/// Deadline when that's less. Never zero, as a zero timeout is none to
/// some clients: past the deadline it's a millisecond.
pub fn within(cap: Duration) -> Duration {
    let by = DEADLINE_BY.with(|c| c.get());
    if by == 0 {
        return cap;
    }
    let left = Duration::from_millis((by - time::now()).max(1) as u64);
    cap.min(left)
}

/// Where a window's use turns from fine to worth watching, and to nearly
/// out: one pair for every screen and the menu bar. Rust-only: Go
/// coloured the same percentage at 50/80 in some meters, 60/85 in others
/// and 70/90 in the menu bar.
pub const WARN_AT: f64 = 60.0;
pub const HIGH_AT: f64 = 85.0;

/// How full a window is, for a screen to colour its own way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Low,
    Warn,
    High,
}

/// A window's use, pct percent, as a Level.
pub fn level(pct: f64) -> Level {
    if pct >= HIGH_AT {
        Level::High
    } else if pct >= WARN_AT {
        Level::Warn
    } else {
        Level::Low
    }
}

/// Claude's 5-hour and weekly windows, by Anthropic's names for them.
pub const FIVE_HOUR: &str = "five_hour";
pub const SEVEN_DAY: &str = "seven_day";

/// What a screen says where a plan without a 5-hour limit would have its
/// 5-hour meter.
pub const NO_FIVE_HOUR: &str = "no 5-hour limit";

/// One limit an account's plan puts on it: Claude's five hours or week,
/// Codex's primary or secondary, Copilot's month of premium requests.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Window {
    /// The provider's name for it: "five_hour", "seven_day_opus", "primary".
    #[serde(rename = "ID")]
    pub id: String,
    /// Short, for a meter: "5h", "7d", "Opus 7d", "month".
    pub label: String,
    /// In words: "5-hour", "weekly", "Opus weekly", "premium requests".
    pub name: String,
    /// How long it runs; zero when the provider doesn't say.
    #[serde(with = "wire::duration")]
    pub span: Duration,
    /// How much of it is used, 0–100. It is always set, from used and limit
    /// when the provider counts instead.
    #[serde(with = "wire::float")]
    pub percent: f64,
    /// When the provider counts: 212 of 300 requests.
    #[serde(with = "wire::float")]
    pub used: f64,
    #[serde(with = "wire::float")]
    pub limit: f64,
    #[serde(with = "wire::time")]
    pub resets_at: Ms,
    pub scope: Scope,
    /// How fast it's been filling lately, in percent an hour, from the
    /// reading before (follow); zero until there's one.
    #[serde(with = "wire::float", skip_serializing_if = "is_zero")]
    pub burn: f64,
}

fn is_zero(f: &f64) -> bool {
    *f == 0.0
}

impl Window {
    /// How fast it fills, in percent an hour: its recent burn, or its
    /// average since it began when that's faster.
    pub fn rate(&self, now: Ms) -> f64 {
        let mut r = self.burn;
        if !self.span.is_zero() && self.resets_at != 0 {
            let gone = self.span.as_millis() as i64 - (self.resets_at - now);
            if gone >= 10 * 60_000 {
                r = r.max(self.percent / (gone as f64 / HOUR_MS));
            }
        }
        r
    }

    /// How much of lead it can still fill in, in ms: none of it past its
    /// reset, when what's left is gone anyway.
    fn ahead(&self, lead: Duration, now: Ms) -> i64 {
        let lead = lead.as_millis() as i64;
        if self.resets_at == 0 {
            return lead;
        }
        0.max(lead.min(self.resets_at - now))
    }
}

/// Which models a window limits. The default Scope limits them all.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Scope {
    /// Matched as substrings of a model's id, so "opus" covers every Opus.
    #[serde(with = "wire::nullvec")]
    pub models: Vec<String>,
}

impl Scope {
    /// Whether the window limits model. An empty model is any.
    pub fn covers(&self, model: &str) -> bool {
        if self.models.is_empty() || model.is_empty() {
            return true;
        }
        let model = model.to_lowercase();
        self.models
            .iter()
            .any(|m| model.contains(&m.to_lowercase()))
    }
}

/// Where a reading came from. On the wire it is its number.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Source {
    /// The agent's own cache of it.
    #[default]
    Cached,
    /// Asked of the provider by rush.
    Fetched,
    /// Reported by a session as it ran.
    Live,
}

impl Serialize for Source {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u8(*self as u8)
    }
}

impl<'de> Deserialize<'de> for Source {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Source, D::Error> {
        Ok(match Option::<i64>::deserialize(d)?.unwrap_or(0) {
            1 => Source::Fetched,
            2 => Source::Live,
            _ => Source::Cached,
        })
    }
}

/// How what a session spends is paid for: "plan", "overage" or "metered"
/// on the wire. Go keeps it a string, so any other word reads as Other.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Billing {
    /// None said.
    #[default]
    Unknown,
    /// Out of a subscription's allowance: its windows fill, and nothing
    /// more is charged.
    Plan,
    /// Past the allowance and paid for by use: Claude's extra usage,
    /// Codex's credits.
    Overage,
    /// An API key: every token is paid for.
    Metered,
    /// A word rush doesn't know, kept as it was.
    Other(String),
}

impl Billing {
    pub fn as_str(&self) -> &str {
        match self {
            Billing::Unknown => "",
            Billing::Plan => "plan",
            Billing::Overage => "overage",
            Billing::Metered => "metered",
            Billing::Other(s) => s,
        }
    }

    pub fn from_word(s: &str) -> Billing {
        match s {
            "" => Billing::Unknown,
            "plan" => Billing::Plan,
            "overage" => Billing::Overage,
            "metered" => Billing::Metered,
            s => Billing::Other(s.to_string()),
        }
    }
}

impl Serialize for Billing {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Billing {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Billing, D::Error> {
        Ok(Billing::from_word(
            &Option::<String>::deserialize(d)?.unwrap_or_default(),
        ))
    }
}

/// An account's limits as last read. An account belongs to one provider,
/// but any number of agents and sessions can spend it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Quota {
    /// The key it is kept under: "claude:login:<uuid>", "codex:chatgpt:<id>".
    pub account: String,
    /// Who the account is, when the reading says.
    pub email: String,
    pub plan: String,
    /// What's left on a pay-as-you-go account, in its own currency and
    /// words: "¥110.00 left". Such an account has no windows.
    pub balance: String,
    #[serde(with = "wire::nullvec")]
    pub windows: Vec<Window>,
    #[serde(with = "wire::time")]
    pub fetched_at: Ms,
    pub source: Source,
    /// Why there is no fresh reading: not signed in, expired, rate-limited.
    pub problem: String,
    /// The limit resets the account has earned; None when its provider has
    /// none, or didn't say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets: Option<Resets>,
    /// What pays once its windows fill, Codex's credits; None when the
    /// reading doesn't say, as a partial update may not. Rust-only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credits: Option<Credits>,
    /// Reads that failed in a row since the last good one, and when the
    /// last of them did: the next waits backoff(failures) after it, in
    /// every process. Rust-only.
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub failures: i64,
    #[serde(with = "wire::time", skip_serializing_if = "is_zero_i64")]
    pub failed_at: Ms,
}

fn is_zero_i64(n: &i64) -> bool {
    *n == 0
}

/// Credits bought for use past a plan's windows: with some on hand (or
/// unlimited), a full window doesn't stop the account, they pay.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Credits {
    /// Whether any are left to spend.
    pub on_hand: bool,
    pub unlimited: bool,
    /// What's left, in the provider's words: "65,988 credits"; "" when
    /// it didn't say.
    pub balance: String,
}

impl Credits {
    /// Whether they pay past a full window.
    pub fn pay(&self) -> bool {
        self.on_hand || self.unlimited
    }
}

/// An account's earned limit resets: each one, spent, resets the limits
/// it's for at once. Credits has the details the provider gave, which may
/// be fewer than Available.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Resets {
    pub available: i64,
    #[serde(skip_serializing_if = "Vec::is_empty", with = "wire::nullvec")]
    pub credits: Vec<ResetCredit>,
}

/// One earned reset.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct ResetCredit {
    #[serde(rename = "ID")]
    pub id: String,
    pub title: String,
    pub about: String,
    #[serde(with = "wire::time")]
    pub granted: Ms,
    /// Zero when it doesn't.
    #[serde(with = "wire::time")]
    pub expires: Ms,
}

impl Quota {
    /// Whether a window that limits model fills within lead: 99% full
    /// already, or full before then, and before it resets, as fast as it
    /// fills. A window that has reset since the reading is empty
    /// (Rust-only: Go read it as full until the next reading).
    pub fn nearly_out(&self, model: &str, lead: Duration, now: Ms) -> bool {
        self.since(now).windows.iter().any(|w| {
            w.scope.covers(model)
                && (w.percent >= 99.0
                    || w.percent + w.rate(now) * (w.ahead(lead, now) as f64 / HOUR_MS) >= 100.0)
        })
    }

    /// Whether credits on hand pay once its windows fill.
    pub fn credits_pay(&self) -> bool {
        self.credits.as_ref().is_some_and(Credits::pay)
    }

    /// Whether it can take work for model within lead: its windows have
    /// room, or credits pay past them.
    pub fn room(&self, model: &str, lead: Duration, now: Ms) -> bool {
        self.credits_pay() || !self.nearly_out(model, lead, now)
    }

    /// How full the tightest window for model gets before nearly_out says
    /// so: 99%, or sooner the faster it fills.
    pub fn switch_point(&self, model: &str, lead: Duration, now: Ms) -> f64 {
        let w = self.since(now).tightest(model).unwrap_or_default();
        let fill = w.rate(now) * (w.ahead(lead, now) as f64 / HOUR_MS);
        (100.0 - fill).clamp(0.0, 99.0)
    }

    /// The fullest window that limits model: the one that stops it first.
    /// None when no window limits it.
    pub fn tightest(&self, model: &str) -> Option<Window> {
        let mut out: Option<&Window> = None;
        for c in &self.windows {
            if c.scope.covers(model) && out.is_none_or(|w| c.percent > w.percent) {
                out = Some(c);
            }
        }
        out.cloned()
    }

    /// How full the tightest window for model is, 0–100.
    pub fn used(&self, model: &str) -> f64 {
        self.tightest(model).map_or(0.0, |w| w.percent)
    }

    /// Its longest window that limits every model: the one whose room has
    /// to last, a week for most plans (Claude's seven_day, Codex's
    /// secondary, Copilot's month). The runaway guard paces it.
    pub fn weekly(&self) -> Option<&Window> {
        let mut out: Option<&Window> = None;
        for w in &self.windows {
            if w.scope.models.is_empty() && out.is_none_or(|o| w.span > o.span) {
                out = Some(w);
            }
        }
        out
    }

    /// The window called id, if the reading has it.
    pub fn window(&self, id: &str) -> Option<&Window> {
        self.windows.iter().find(|w| w.id == id)
    }

    /// Whether it's a Claude plan without a 5-hour limit, as Anthropic's
    /// top plan is: its weekly window read and no 5-hour one. Rush's
    /// decisions need nothing of it, as they go by the windows there are;
    /// a screen that has a place for the 5-hour meter says NO_FIVE_HOUR.
    pub fn no_five_hour(&self) -> bool {
        self.window(FIVE_HOUR).is_none() && self.window(SEVEN_DAY).is_some()
    }

    /// Empties the windows that have reset since the reading was made:
    /// nothing has been used of them yet, as far as the reading knows, and
    /// the pace it was used at is the last window's, not this one's.
    pub fn since(&self, now: Ms) -> Quota {
        let mut q = self.clone();
        for w in &mut q.windows {
            if w.resets_at != 0 && now > w.resets_at {
                w.percent = 0.0;
                w.used = 0.0;
                w.burn = 0.0;
                w.resets_at = 0;
            }
        }
        q
    }
}

/// `next` with each window's recent burn worked out from `prev`, an earlier
/// reading of the same account at least EVERY before it: percents are
/// whole, so one step a minute apart reads as 60% an hour.
pub fn follow(prev: &Quota, next: &Quota) -> Quota {
    let dt = next.fetched_at - prev.fetched_at;
    let mut next = next.clone();
    for w in &mut next.windows {
        match prev.window(&w.id) {
            None => {}                                                   // new
            Some(p) if w.percent < p.percent => {}                       // reset since
            Some(p) if dt < EVERY.as_millis() as i64 => w.burn = p.burn, // too close together to tell
            Some(p) => w.burn = (p.burn + (w.percent - p.percent) / (dt as f64 / HOUR_MS)) / 2.0,
        }
    }
    next
}

/// One reading of an account's plan: who the account is, and how much of
/// its limits it has used.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Reading {
    /// The signed-in account's own id.
    #[serde(rename = "AccountID")]
    pub account_id: String,
    pub email: String,
    pub org: String,
    pub plan: String,
    /// What else the provider says of the account.
    pub role: String,
    pub billing: String,
    pub org_type: String,
    /// Whether use past its limits is billed.
    pub extra: bool,
    #[serde(with = "wire::nullvec")]
    pub windows: Vec<Window>,
    #[serde(with = "wire::time")]
    pub fetched_at: Ms,
    /// Why no fresh reading: not signed in, expired, rate-limited.
    pub problem: String,
    /// Asked of the provider by rush, not the agent's own cache.
    pub fetched: bool,
    /// The limits on one model alone that stopped a session and haven't
    /// reset yet: no window says how full those are. Rust-only.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub out: Vec<ModelOut>,
}

/// A model an account is out of, until its limit resets.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct ModelOut {
    /// In lower case, matched as part of a model's id, so "opus" covers
    /// every Opus.
    pub model: String,
    #[serde(with = "wire::time")]
    pub until: Ms,
}

impl Reading {
    /// Whether the account is out of model alone.
    pub fn out_for(&self, model: &str) -> bool {
        let m = model.to_lowercase();
        self.out
            .iter()
            .any(|o| o.model == m || !o.model.is_empty() && m.contains(&o.model))
    }

    /// The reading's limits, kept under key.
    pub fn quota(&self, key: &str) -> Quota {
        Quota {
            account: key.to_string(),
            plan: self.plan.clone(),
            windows: self.windows.clone(),
            fetched_at: self.fetched_at,
            problem: self.problem.clone(),
            source: if self.fetched {
                Source::Fetched
            } else {
                Source::Cached
            },
            ..Quota::default()
        }
    }

    /// Empties the windows that have reset since the reading was made.
    pub fn since(&self, now: Ms) -> Reading {
        let mut r = self.clone();
        if !r.windows.is_empty() {
            r.windows = Quota {
                windows: std::mem::take(&mut r.windows),
                ..Quota::default()
            }
            .since(now)
            .windows;
        }
        r.out.retain(|o| o.until > now);
        r
    }
}

// ---- The shared file of readings (Go's usage/cache.go) ----

/// Whether the network is up for a job, and what came of it: Go's
/// netwatch, which rush shows as what waits on the network. A refresh asks
/// before it reads, and says how it went.
pub trait Network {
    /// Whether job may go out now; false while the network is down.
    fn run(&self, job: &str) -> bool;
    /// How job went: None when it worked.
    fn done(&self, job: &str, err: Option<&str>);
}

/// A Network that is always up and keeps no record.
pub struct Online;

impl Network for Online {
    fn run(&self, _: &str) -> bool {
        true
    }
    fn done(&self, _: &str, _: Option<&str>) {}
}

/// The readings kept at path, by key.
pub fn load(path: &Path) -> BTreeMap<String, Quota> {
    fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Keeps q under key, unless the reading there is newer.
pub fn record(path: &Path, key: &str, q: &Quota) -> io::Result<()> {
    update(path, |all| {
        let mut q = q.clone();
        if let Some(old) = all.get(key) {
            if q.fetched_at <= old.fetched_at {
                return false;
            }
            // A reading that doesn't say keeps what the last said of its
            // credits.
            if q.credits.is_none() {
                q.credits.clone_from(&old.credits);
            }
        }
        all.insert(key.to_string(), q);
        true
    })
}

/// Keeps a failed read of key beside its last reading: why, and one more
/// failure in a row as of at, so every process backs off from it. Left
/// alone when a newer reading than failed's has come in meanwhile.
fn record_failure(path: &Path, key: &str, failed: &Quota, at: Ms) -> io::Result<()> {
    update(path, |all| {
        let k = all.entry(key.to_string()).or_insert_with(|| failed.clone());
        if k.fetched_at > failed.fetched_at {
            return false;
        }
        k.problem.clone_from(&failed.problem);
        k.failures = failed.failures;
        k.failed_at = at;
        true
    })
}

/// Changes the readings at path under the lock; change says whether it
/// changed them, and they're written only then.
fn update(
    path: &Path,
    change: impl FnOnce(&mut BTreeMap<String, Quota>) -> bool,
) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    mkdir_private(dir)?;
    let _lock = lock(&with_suffix(path, ".lock"));
    let mut all = load(path);
    if !change(&mut all) {
        return Ok(());
    }
    let b = serde_json::to_vec(&all).map_err(io::Error::other)?;
    // As Go's os.CreateTemp: a new file only its owner reads, as the
    // readings name accounts.
    let tmp = dir.join(format!(
        ".quotas-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    let mut o = OpenOptions::new();
    o.write(true).create_new(true);
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let written = o.open(&tmp).and_then(|mut f| f.write_all(&b));
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    fs::rename(&tmp, path)
}

/// The reading kept under key, read again with fetch when it's older than
/// EVERY; offline never reads. One process reads at a time, and the others
/// find its reading. A failed read keeps the last reading, with why in
/// problem, kept in the file with the failure so that every process waits
/// backoff(failures) before asking again; fetch has DEADLINE to do it in
/// (its requests ask within).
pub fn refresh(
    path: &Path,
    key: &str,
    offline: bool,
    net: &dyn Network,
    fetch: impl FnOnce() -> Result<Quota, String>,
) -> Quota {
    let _lock = (!offline).then(|| {
        use sha2::Digest as _;
        let sum = sha2::Sha256::digest(key.as_bytes());
        let hex: String = sum[..8].iter().map(|b| format!("{b:02x}")).collect();
        lock(&with_suffix(path, ".locks").join(hex))
    });
    let mut q = load(path).remove(key).unwrap_or_default();
    let now = time::now();
    let backing_off = now - q.failed_at < backoff(q.failures).as_millis() as i64;
    if offline || backing_off || now - q.fetched_at < EVERY.as_millis() as i64 {
        return q;
    }
    if !net.run(JOB) {
        return q; // the network's down: the last reading, until it's back
    }
    let got = {
        let _deadline = Deadline::start(DEADLINE);
        fetch()
    };
    net.done(JOB, got.as_ref().err().map(String::as_str));
    match got {
        Err(e) => {
            // Trouble with the sign-in isn't backed off: it's put right by
            // signing in, and the next look should find that at once.
            if sign_in_problem(&e) {
                q.failures = 0;
            } else {
                q.failures += 1;
            }
            q.problem = said(e);
            q.failed_at = time::now();
            let _ = record_failure(path, key, &q, q.failed_at);
            q
        }
        Ok(mut got) => {
            if got.fetched_at == 0 {
                got.fetched_at = time::now();
            }
            if got.account.is_empty() {
                got.account = key.to_string();
            }
            let _ = record(path, key, &got);
            got
        }
    }
}

/// What a read that ran into its time limit says, whoever was asked.
pub const TOO_LONG: &str = "took too long, will try again";

/// Why a read failed, for a person: one that ran out of time says just
/// that, not which call of which program it was in, or how it was ended.
fn said(e: String) -> String {
    const LATE: [&str; 4] = [
        "took too long",             // a program rush ended (rush_sys::cmd)
        "no answer in time",         // a program asked over a pipe
        "context deadline exceeded", // as Go says it
        "timed out",
    ];
    let low = e.to_ascii_lowercase();
    if LATE.iter().any(|w| low.contains(w)) {
        return TOO_LONG.into();
    }
    e
}

/// Whether a failed read's why is about the sign-in ("not signed in",
/// "signed in as another account", "sign in again"): put right by signing
/// in, not by waiting, so it isn't backed off.
pub fn sign_in_problem(e: &str) -> bool {
    let e = e.to_ascii_lowercase();
    ["sign in", "signed in", "sign-in", "log in", "logged in"]
        .iter()
        .any(|w| e.contains(w))
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

fn mkdir_private(dir: &Path) -> io::Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}

/// An exclusive lock on the file at path (flock, as Go's), held until
/// dropped; without one it holds nothing.
fn lock(path: &Path) -> Option<File> {
    mkdir_private(path.parent()?).ok()?;
    let mut o = OpenOptions::new();
    o.create(true).truncate(false).read(true).write(true);
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let f = o.open(path).ok()?;
    let _ = f.lock();
    Some(f)
}

// ---- What fills a context window (Go's usage/context.go) ----

/// What fills a session's context window, part by part, as its agent
/// counts it. Its JSON is what clients have always read: the names are
/// Claude Code's /context answer's, the first agent that gave one.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Context {
    #[serde(rename = "categories", with = "wire::nullvec")]
    pub parts: Vec<ContextPart>,
    #[serde(rename = "totalTokens")]
    pub total: i64,
    #[serde(rename = "maxTokens")]
    pub max: i64,
    #[serde(with = "wire::float")]
    pub percentage: f64,
    pub model: String,
    /// The fill at which the agent summarises the conversation, when
    /// auto_compact is on.
    #[serde(rename = "autoCompactThreshold")]
    pub auto_compact_at: i64,
    #[serde(rename = "isAutoCompactEnabled")]
    pub auto_compact: bool,
    #[serde(rename = "memoryFiles", with = "wire::nullvec")]
    pub memory_files: Vec<ContextFile>,
    #[serde(rename = "mcpTools", with = "wire::nullvec")]
    pub mcp_tools: Vec<ContextMcpTool>,
    #[serde(with = "wire::nullvec")]
    pub agents: Vec<ContextAgent>,
    pub skills: ContextSkills,
    #[serde(rename = "messageBreakdown")]
    pub messages: ContextMessages,
    /// When it was counted.
    #[serde(with = "wire::time")]
    pub at: Ms,
}

/// One part of the window. Kind is used, deferred (tools loaded on demand,
/// not in the window), buffer (kept free for auto-compact) or free.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextPart {
    pub name: String,
    pub tokens: i64,
    pub kind: String,
    #[serde(rename = "isDeferred")]
    pub deferred: bool,
}

/// A memory file the agent loaded.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextFile {
    pub path: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub tokens: i64,
}

/// One MCP server's tool.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextMcpTool {
    pub name: String,
    #[serde(rename = "serverName")]
    pub server: String,
    pub tokens: i64,
    #[serde(rename = "isLoaded")]
    pub is_loaded: bool,
}

/// A subagent the model is told it can start.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextAgent {
    #[serde(rename = "agentType")]
    pub kind: String,
    pub source: String,
    pub tokens: i64,
}

/// The skills the model is told of.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextSkills {
    #[serde(rename = "totalSkills")]
    pub total: i64,
    #[serde(rename = "includedSkills")]
    pub included: i64,
    pub tokens: i64,
    #[serde(rename = "skillFrontmatter", with = "wire::nullvec")]
    pub each: Vec<ContextSkill>,
}

/// One of them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextSkill {
    pub name: String,
    pub source: String,
    pub tokens: i64,
}

/// The conversation's share, by what it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextMessages {
    #[serde(rename = "toolCallTokens")]
    pub tool_calls: i64,
    #[serde(rename = "toolResultTokens")]
    pub tool_results: i64,
    #[serde(rename = "attachmentTokens")]
    pub attachments: i64,
    #[serde(rename = "assistantMessageTokens")]
    pub assistant: i64,
    #[serde(rename = "userMessageTokens")]
    pub user: i64,
    #[serde(rename = "toolCallsByType", with = "wire::nullvec")]
    pub by_tool: Vec<ContextToolUses>,
}

/// One tool's calls and results.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextToolUses {
    pub name: String,
    #[serde(rename = "callTokens")]
    pub calls: i64,
    #[serde(rename = "resultTokens")]
    pub results: i64,
}

// ---- What a session started with (Go's usage/start.go) ----

/// What a session was given when its agent last started: the tools and MCP
/// servers it said it had, the parts of the prompt rush added, and, once it
/// has counted, the agent's own totals by category. The agent's own base
/// prompt isn't in it: rush never sees that text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Start {
    /// When it started, as written: Go's local time kept as it wrote it.
    pub at: wire::Stamp,
    #[serde(skip_serializing_if = "Vec::is_empty", with = "wire::nullvec")]
    pub tools: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty", with = "wire::nullvec")]
    pub servers: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty", with = "wire::nullvec")]
    pub sections: Vec<Section>,
    /// The agent's totals by category at its first count, the conversation
    /// and free space left out; None until it has counted. (Go writes an
    /// empty count as none, and so does this.)
    #[serde(skip_serializing_if = "no_parts")]
    pub parts: Option<BTreeMap<String, i64>>,
}

fn no_parts(p: &Option<BTreeMap<String, i64>>) -> bool {
    p.as_ref().is_none_or(|m| m.is_empty())
}

/// One part of the prompt rush adds, by name, and its size estimated at
/// CHARS_PER_TOKEN.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Section {
    pub name: String,
    pub tokens: i64,
}

/// How many characters make a token, roughly, for text rush adds that no
/// agent has counted.
pub const CHARS_PER_TOKEN: f64 = 3.5;

/// text's size in tokens at CHARS_PER_TOKEN.
pub fn estimate(text: &str) -> i64 {
    (text.len() as f64 / CHARS_PER_TOKEN + 0.5) as i64
}

/// A count's categories as a Start keeps them: what's used, less the
/// conversation, which grows by itself between starts.
pub fn parts_of(u: &Context) -> BTreeMap<String, i64> {
    let mut out = BTreeMap::new();
    for p in &u.parts {
        if p.deferred
            || p.kind == "deferred"
            || p.kind == "buffer"
            || p.kind == "free"
            || p.name == "Messages"
        {
            continue;
        }
        *out.entry(p.name.clone()).or_insert(0) += p.tokens;
    }
    out
}

/// What differs between two starts of a session.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Change {
    pub at: wire::Stamp,
    #[serde(
        rename = "toolsAdded",
        skip_serializing_if = "Vec::is_empty",
        with = "wire::nullvec"
    )]
    pub tools_added: Vec<String>,
    #[serde(
        rename = "toolsRemoved",
        skip_serializing_if = "Vec::is_empty",
        with = "wire::nullvec"
    )]
    pub tools_removed: Vec<String>,
    #[serde(
        rename = "serversAdded",
        skip_serializing_if = "Vec::is_empty",
        with = "wire::nullvec"
    )]
    pub servers_added: Vec<String>,
    #[serde(
        rename = "serversRemoved",
        skip_serializing_if = "Vec::is_empty",
        with = "wire::nullvec"
    )]
    pub servers_removed: Vec<String>,
    /// rush's prompt sections added (was 0, now set), removed (now 0) or
    /// changed in size, estimated.
    #[serde(skip_serializing_if = "Vec::is_empty", with = "wire::nullvec")]
    pub sections: Vec<Delta>,
    /// The agent's own categories that changed, as it counted them; only
    /// when both starts were counted.
    #[serde(skip_serializing_if = "Vec::is_empty", with = "wire::nullvec")]
    pub parts: Vec<Delta>,
}

/// One thing's size before and after, in tokens; gone or added say it
/// wasn't there on one side.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Delta {
    pub name: String,
    pub was: i64,
    pub now: i64,
    #[serde(skip_serializing_if = "is_false")]
    pub added: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub gone: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl Delta {
    /// now less was.
    pub fn change(&self) -> i64 {
        self.now - self.was
    }
}

impl Change {
    /// Whether nothing changed.
    pub fn is_empty(&self) -> bool {
        self.tools_added.is_empty()
            && self.tools_removed.is_empty()
            && self.servers_added.is_empty()
            && self.servers_removed.is_empty()
            && self.sections.is_empty()
            && self.parts.is_empty()
    }
}

/// What changed from was to now; None when nothing did. Tools are only
/// compared when both starts said theirs, and categories when both were
/// counted, so a start the agent hadn't yet described isn't read as
/// everything removed.
pub fn diff(was: Option<&Start>, now: Option<&Start>) -> Option<Change> {
    let (was, now) = (was?, now?);
    let mut c = Change {
        at: now.at.clone(),
        ..Change::default()
    };
    if !was.tools.is_empty() && !now.tools.is_empty() {
        (c.tools_added, c.tools_removed) = set_diff(&was.tools, &now.tools);
        (c.servers_added, c.servers_removed) = set_diff(&was.servers, &now.servers);
    }
    let sum = |ss: &[Section]| {
        let mut m = BTreeMap::new();
        for s in ss {
            *m.entry(s.name.clone()).or_insert(0) += s.tokens;
        }
        m
    };
    c.sections = deltas(&sum(&was.sections), &sum(&now.sections), true);
    if let (Some(w), Some(n)) = (&was.parts, &now.parts) {
        c.parts = deltas(w, n, false);
    }
    (!c.is_empty()).then_some(c)
}

/// What's in now and not was, and in was and not now, sorted.
fn set_diff(was: &[String], now: &[String]) -> (Vec<String>, Vec<String>) {
    let mut added: Vec<String> = Vec::new();
    for n in now {
        if !was.contains(n) && !added.contains(n) {
            added.push(n.clone());
        }
    }
    let mut removed: Vec<String> = Vec::new();
    for w in was {
        if !now.contains(w) && !removed.contains(w) {
            removed.push(w.clone());
        }
    }
    added.sort();
    removed.sort();
    (added, removed)
}

/// The names whose size changed, added or went, sorted by how much they
/// moved, most first. A part that's 0 on one side and absent on the other
/// hasn't changed; keep_zero keeps a section with no text as added or gone,
/// while a category at 0 counts as absent.
fn deltas(was: &BTreeMap<String, i64>, now: &BTreeMap<String, i64>, keep_zero: bool) -> Vec<Delta> {
    let mut out = Vec::new();
    for (n, &t) in now {
        match was.get(n) {
            None if t > 0 || keep_zero => out.push(Delta {
                name: n.clone(),
                now: t,
                added: true,
                ..Delta::default()
            }),
            Some(&w) if w != t => out.push(Delta {
                name: n.clone(),
                was: w,
                now: t,
                ..Delta::default()
            }),
            _ => {}
        }
    }
    for (n, &w) in was {
        if !now.contains_key(n) && (w > 0 || keep_zero) {
            out.push(Delta {
                name: n.clone(),
                was: w,
                gone: true,
                ..Delta::default()
            });
        }
    }
    out.sort_by(|a, b| {
        b.change()
            .abs()
            .cmp(&a.change().abs())
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 3_600_000;
    const MINUTE: i64 = 60_000;

    #[test]
    fn tightest_follows_the_model() {
        let q = Quota {
            windows: vec![
                Window {
                    id: "five_hour".into(),
                    percent: 40.0,
                    ..Window::default()
                },
                Window {
                    id: "seven_day".into(),
                    percent: 55.0,
                    ..Window::default()
                },
                Window {
                    id: "seven_day_opus".into(),
                    percent: 90.0,
                    scope: Scope {
                        models: vec!["opus".into()],
                    },
                    ..Window::default()
                },
            ],
            ..Quota::default()
        };
        for (model, want) in [
            ("claude-opus-5-5[1m]", "seven_day_opus"),
            ("claude-sonnet-5", "seven_day"),
            ("", "seven_day_opus"), // any model: the fullest of all
        ] {
            assert_eq!(
                q.tightest(model).map(|w| w.id),
                Some(want.to_string()),
                "{model}"
            );
        }
        assert_eq!(q.used("claude-sonnet-5"), 55.0);
    }

    #[test]
    fn tightest_with_no_windows() {
        assert!(Quota::default().tightest("gpt-5").is_none());
    }

    #[test]
    fn since_empties_reset_windows() {
        let now = 1_790_510_400_000;
        let q = Quota {
            windows: vec![
                Window {
                    id: "five_hour".into(),
                    percent: 80.0,
                    resets_at: now - MINUTE,
                    burn: 30.0,
                    ..Window::default()
                },
                Window {
                    id: "seven_day".into(),
                    percent: 30.0,
                    resets_at: now + HOUR,
                    ..Window::default()
                },
            ],
            ..Quota::default()
        };
        let got = q.since(now);
        let w = got.window("five_hour").unwrap();
        assert!(
            w.percent == 0.0 && w.resets_at == 0 && w.burn == 0.0,
            "{w:?}"
        );
        assert_eq!(got.window("seven_day").unwrap().percent, 30.0);
        assert_eq!(
            q.window("five_hour").unwrap().percent,
            80.0,
            "since changed the reading"
        );
    }

    fn week(now: Ms, pct: f64, ago: i64, resets_in: i64) -> Quota {
        Quota {
            fetched_at: now - ago,
            windows: vec![Window {
                id: "seven_day".into(),
                percent: pct,
                span: Duration::from_secs(7 * 24 * 3600),
                resets_at: now + resets_in,
                ..Window::default()
            }],
            ..Quota::default()
        }
    }

    #[test]
    fn switches_as_it_fills() {
        let now = time::now();
        // A week six days in: well under 1% an hour on average.
        let read = |pct, ago| week(now, pct, ago, 24 * HOUR);
        // Slow: it runs to 99%.
        let slow = follow(&read(96.9, 30 * MINUTE), &read(97.0, 0));
        assert!(!slow.nearly_out("", LEAD, now), "switched at 97%");
        let sp = slow.switch_point("", LEAD, now);
        assert!((97.0..=99.0).contains(&sp), "slow switch point {sp}");
        assert!(
            read(99.0, 0).nearly_out("", LEAD, now),
            "99% isn't nearly out"
        );
        // Fast: 30% in 10 minutes, so 85% won't last the lead.
        let fast = follow(&read(55.0, 10 * MINUTE), &read(85.0, 0));
        assert!(fast.nearly_out("", LEAD, now));
        // A reset since the last reading isn't a burn.
        let w = &follow(&read(90.0, 10 * MINUTE), &read(2.0, 0)).windows[0];
        assert_eq!(w.burn, 0.0, "burn across a reset");
    }

    #[test]
    fn a_week_about_to_reset_isnt_nearly_out() {
        let now = time::now();
        // One whole percent a minute apart is rounding, not 60% an hour.
        let q = follow(&week(now, 91.0, MINUTE, HOUR), &week(now, 92.0, 0, HOUR));
        assert!(
            !q.nearly_out("", LEAD, now),
            "a 1% step a minute apart switched"
        );
        // Filling fast, but it resets before it would fill.
        let mut five = Quota {
            fetched_at: now,
            windows: vec![Window {
                id: "five_hour".into(),
                percent: 85.0,
                span: Duration::from_secs(5 * 3600),
                resets_at: now + 3 * MINUTE,
                burn: 120.0,
                ..Window::default()
            }],
            ..Quota::default()
        };
        assert!(
            !five.nearly_out("", LEAD, now),
            "85% resetting in 3 minutes"
        );
        five.windows[0].resets_at = now + HOUR;
        assert!(
            five.nearly_out("", LEAD, now),
            "85% at 120%/h for the next hour"
        );
    }

    #[test]
    fn refresh_reads_once_in_a_while() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("quotas.json");
        let reads = std::cell::Cell::new(0);
        let fetch = || {
            reads.set(reads.get() + 1);
            Ok(Quota {
                windows: vec![Window {
                    id: "primary".into(),
                    percent: 30.0,
                    ..Window::default()
                }],
                ..Quota::default()
            })
        };
        let q = refresh(&path, "codex:a", false, &Online, fetch);
        assert!(reads.get() == 1 && q.used("") == 30.0 && q.account == "codex:a");
        assert_ne!(q.fetched_at, 0);
        let q = refresh(&path, "codex:a", false, &Online, fetch);
        assert!(
            reads.get() == 1 && q.used("") == 30.0,
            "a fresh reading was read again"
        );
        let q = refresh(&path, "codex:b", true, &Online, fetch);
        assert!(reads.get() == 1 && q.windows.is_empty(), "offline read");

        // An older reading doesn't replace a newer one.
        let mut old = load(&path).remove("codex:a").unwrap();
        old.fetched_at = time::now() - HOUR;
        record(&path, "codex:a", &old).unwrap();
        assert_ne!(load(&path)["codex:a"].fetched_at, old.fetched_at);

        // A reading that doesn't say of its credits keeps what the last
        // said; one that does replaces it.
        let mut paid = load(&path).remove("codex:a").unwrap();
        paid.fetched_at += 1;
        paid.credits = Some(Credits {
            on_hand: true,
            balance: "65,988 credits".into(),
            ..Credits::default()
        });
        record(&path, "codex:a", &paid).unwrap();
        let mut partial = paid.clone();
        partial.fetched_at += 1;
        partial.credits = None;
        record(&path, "codex:a", &partial).unwrap();
        assert_eq!(load(&path)["codex:a"].credits, paid.credits);
        let mut spent = partial.clone();
        spent.fetched_at += 1;
        spent.credits = Some(Credits::default());
        record(&path, "codex:a", &spent).unwrap();
        assert!(!load(&path)["codex:a"].credits_pay());
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "the readings are only their owner's");
        }

        let failed = refresh(&dir.path().join("q.json"), "x", false, &Online, || {
            Err("signed out".into())
        });
        assert_eq!(failed.problem, "signed out");
    }

    #[test]
    fn sign_in_trouble_isnt_backed_off() {
        for (e, want) in [
            ("not signed in", true),
            ("not signed in with Google", true),
            (
                "rush's sign-in for it is another account's; sign in again",
                true,
            ),
            ("Not logged in", true),
            ("usage request returned 500", false),
            ("request timed out", false),
        ] {
            assert_eq!(sign_in_problem(e), want, "{e}");
        }
    }

    /// A provider's read ended at its time limit says so in plain words,
    /// beside the older reading; any other failure is said as it came.
    #[test]
    fn a_read_out_of_time_says_so() {
        struct Up;
        impl Network for Up {
            fn run(&self, _: &str) -> bool {
                true
            }
            fn done(&self, _: &str, _: Option<&str>) {}
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("quotas.json");
        let hour_ago = time::now() - 3_600_000;
        for (key, e, want) in [
            ("grok", "grok usage: took too long", TOO_LONG),
            ("antigravity", "agy usage: took too long", TOO_LONG),
            (
                "codex",
                "codex: account/rateLimits/read got no answer in time",
                TOO_LONG,
            ),
            ("acp", "context deadline exceeded", TOO_LONG),
            ("http", "request timed out", TOO_LONG),
            (
                "other",
                "usage request returned 500",
                "usage request returned 500",
            ),
            ("out", "not signed in", "not signed in"),
        ] {
            let old = Quota {
                fetched_at: hour_ago,
                windows: vec![Window {
                    percent: 63.0,
                    ..Window::default()
                }],
                ..Quota::default()
            };
            record(&path, key, &old).unwrap();
            let q = refresh(&path, key, false, &Up, || Err(e.into()));
            assert_eq!(q.problem, want, "{key}");
            assert_eq!(
                (q.fetched_at, q.windows[0].percent),
                (hour_ago, 63.0),
                "{key}: the older reading stays"
            );
            assert_eq!(load(&path)[key].problem, want, "{key}: for every window");
        }
    }

    #[test]
    fn backoff_doubles_to_an_hour() {
        let m = |n: u64| Duration::from_secs(n * 60);
        for (failures, want) in [
            (0, Duration::ZERO),
            (1, m(5)),
            (2, m(10)),
            (3, m(20)),
            (4, m(40)),
            (5, m(60)),
            (40, m(60)),
        ] {
            assert_eq!(backoff(failures), want, "{failures}");
        }
    }

    // A failed read is kept in the file with when it failed, so every
    // process waits before asking again, longer each time; a good one
    // clears it.
    #[test]
    fn refresh_backs_off_failed_reads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("quotas.json");
        let fail = || Err::<Quota, String>("usage request returned 500".into());
        let q = refresh(&path, "k", false, &Online, fail);
        assert_eq!(
            (q.problem.as_str(), q.failures),
            ("usage request returned 500", 1)
        );
        let kept = &load(&path)["k"];
        assert_eq!(
            (kept.problem.as_str(), kept.failures),
            (q.problem.as_str(), 1)
        );
        assert_ne!(kept.failed_at, 0);
        let q = refresh(&path, "k", false, &Online, || {
            panic!("asked while backing off")
        });
        assert_eq!(
            q.problem, "usage request returned 500",
            "why is shown meanwhile"
        );
        // As though the first failure was 6 minutes ago: the 5 minutes
        // are up, and the second failure waits 10.
        let set_failed_at = |at: Ms| {
            let mut all = load(&path);
            all.get_mut("k").unwrap().failed_at = at;
            fs::write(&path, serde_json::to_vec(&all).unwrap()).unwrap();
        };
        set_failed_at(time::now() - 6 * MINUTE);
        assert_eq!(refresh(&path, "k", false, &Online, fail).failures, 2);
        set_failed_at(time::now() - 6 * MINUTE);
        refresh(&path, "k", false, &Online, || {
            panic!("asked within 10 minutes")
        });
        set_failed_at(time::now() - 11 * MINUTE);
        let q = refresh(&path, "k", false, &Online, || {
            Ok(Quota {
                windows: vec![Window {
                    id: "primary".into(),
                    percent: 10.0,
                    ..Window::default()
                }],
                ..Quota::default()
            })
        });
        assert!(q.problem.is_empty() && q.failures == 0);
        let kept = &load(&path)["k"];
        assert_eq!(
            (kept.failures, kept.failed_at, kept.problem.as_str()),
            (0, 0, "")
        );
    }

    // A fetch's requests wait no longer than what's left of its deadline,
    // and outside one, as long as they would.
    #[test]
    fn requests_keep_to_the_deadline() {
        let cap = Duration::from_secs(15);
        assert_eq!(within(cap), cap, "no deadline");
        {
            let _d = Deadline::start(Duration::from_secs(5));
            let left = within(cap);
            assert!(left <= Duration::from_secs(5) && left > Duration::from_secs(4));
            {
                let _later = Deadline::start(Duration::from_secs(60));
                assert!(
                    within(cap) <= Duration::from_secs(5),
                    "a later one kept the sooner"
                );
            }
            assert!(within(cap) <= Duration::from_secs(5));
            let _past = Deadline::start(Duration::ZERO);
            assert_eq!(
                within(cap),
                Duration::from_millis(1),
                "past it, a millisecond"
            );
        }
        assert_eq!(within(cap), cap, "dropped");
    }

    #[test]
    fn levels() {
        for (pct, want) in [
            (0.0, Level::Low),
            (59.9, Level::Low),
            (60.0, Level::Warn),
            (84.9, Level::Warn),
            (85.0, Level::High),
            (120.0, Level::High),
        ] {
            assert_eq!(level(pct), want, "{pct}");
        }
    }

    // A window that has reset since its reading isn't nearly out, however
    // full it read.
    // Credits on hand are room past a full window; spent ones aren't.
    #[test]
    fn credits_are_room_past_a_full_window() {
        let now = time::now();
        let full = week(now, 100.0, 0, HOUR);
        for (credits, room) in [
            (None, false),
            (Some(Credits::default()), false),
            (
                Some(Credits {
                    on_hand: true,
                    ..Credits::default()
                }),
                true,
            ),
            (
                Some(Credits {
                    unlimited: true,
                    ..Credits::default()
                }),
                true,
            ),
        ] {
            let q = Quota {
                credits: credits.clone(),
                ..full.clone()
            };
            assert!(q.nearly_out("", LEAD, now), "{credits:?}");
            assert_eq!(q.room("", LEAD, now), room, "{credits:?}");
        }
        assert!(week(now, 10.0, 0, HOUR).room("", LEAD, now));
    }

    #[test]
    fn out_of_one_model_until_it_resets() {
        let now = time::now();
        let out = |model: &str| ModelOut {
            model: model.into(),
            until: now + HOUR,
        };
        let r = Reading {
            out: vec![out("opus"), out("own-model")],
            ..Reading::default()
        };
        for (model, want) in [
            ("claude-opus-5-6", true),
            ("Opus", true),
            ("own-model", true),
            ("claude-sonnet-5", false),
            ("", false),
        ] {
            assert_eq!(r.out_for(model), want, "{model:?}");
            assert!(!r.clone().since(now + HOUR).out_for(model), "{model:?}");
        }
        assert!(r.since(now).out_for("opus"));
    }

    #[test]
    fn a_reset_window_isnt_nearly_out() {
        let now = time::now();
        let q = week(now, 100.0, HOUR, -MINUTE);
        assert!(!q.nearly_out("", LEAD, now));
        assert_eq!(q.switch_point("", LEAD, now), 99.0);
    }

    #[test]
    fn refresh_waits_for_the_network() {
        struct Down;
        impl Network for Down {
            fn run(&self, job: &str) -> bool {
                assert_eq!(job, JOB);
                false
            }
            fn done(&self, _: &str, _: Option<&str>) {
                panic!("nothing went out");
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let q = refresh(&dir.path().join("q.json"), "k", false, &Down, || {
            panic!("read while the network is down")
        });
        assert_eq!(q, Quota::default());
    }

    #[test]
    fn diff_says_what_changed_between_starts() {
        let s = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let sec = |n: &str, t| Section {
            name: n.into(),
            tokens: t,
        };
        let parts = |v: &[(&str, i64)]| Some(v.iter().map(|(k, n)| (k.to_string(), *n)).collect());
        let was = Start {
            tools: s(&["Bash", "Read", "mcp__old__a"]),
            servers: s(&["old"]),
            sections: vec![sec("rush's task list", 300), sec("plugin hex", 120)],
            parts: parts(&[("System tools", 12000), ("MCP tools", 800), ("Skills", 500)]),
            ..Start::default()
        };
        let now = Start {
            tools: s(&["Bash", "Read", "mcp__ts__def", "mcp__ts__refs"]),
            servers: s(&["ts"]),
            sections: vec![sec("rush's task list", 340), sec("plugin ts", 900)],
            parts: parts(&[("System tools", 12000), ("MCP tools", 2400), ("Skills", 0)]),
            ..Start::default()
        };
        let c = diff(Some(&was), Some(&now)).expect("no change found");
        assert_eq!(c.tools_added, s(&["mcp__ts__def", "mcp__ts__refs"]));
        assert_eq!(c.tools_removed, s(&["mcp__old__a"]));
        assert_eq!(c.servers_added, s(&["ts"]));
        assert_eq!(c.servers_removed, s(&["old"]));
        // Biggest move first: the new plugin, the old one, then the task list.
        let d = |n: &str, was, now, added, gone| Delta {
            name: n.into(),
            was,
            now,
            added,
            gone,
        };
        assert_eq!(
            c.sections,
            [
                d("plugin ts", 0, 900, true, false),
                d("plugin hex", 120, 0, false, true),
                d("rush's task list", 300, 340, false, false)
            ]
        );
        // System tools held; Skills went to 0, which is a change, not a removal.
        assert_eq!(
            c.parts,
            [
                d("MCP tools", 800, 2400, false, false),
                d("Skills", 500, 0, false, false)
            ]
        );
    }

    #[test]
    fn diff_compares_only_what_both_starts_knew() {
        let sec = vec![Section {
            name: "a".into(),
            tokens: 10,
        }];
        let memory = Some(BTreeMap::from([("Memory".to_string(), 100)]));
        let was = Start {
            tools: vec!["Bash".into()],
            sections: sec.clone(),
            parts: memory.clone(),
            ..Start::default()
        };
        // Not yet told its tools, not yet counted: neither reads as removed.
        let bare = Start {
            sections: sec.clone(),
            ..Start::default()
        };
        assert_eq!(diff(Some(&was), Some(&bare)), None);
        let first = Start {
            tools: vec!["Bash".into()],
            ..Start::default()
        };
        assert_eq!(diff(None, Some(&first)), None);
        assert_eq!(diff(Some(&was), Some(&was.clone())), None);
    }

    #[test]
    fn parts_of_leaves_out_the_conversation_and_free_space() {
        let p = |name: &str, tokens, kind: &str, deferred| ContextPart {
            name: name.into(),
            tokens,
            kind: kind.into(),
            deferred,
        };
        let u = Context {
            parts: vec![
                p("System prompt", 3000, "", false),
                p("Messages", 40000, "", false),
                p("MCP tools", 900, "", true),
                p("Autocompact buffer", 33000, "buffer", false),
                p("Free space", 100000, "free", false),
            ],
            ..Context::default()
        };
        assert_eq!(
            parts_of(&u),
            BTreeMap::from([("System prompt".to_string(), 3000)])
        );
        assert_eq!(estimate("1234567"), 2);
    }

    /// What Go's jsonx writes for these, byte for byte.
    #[test]
    fn writes_as_go_does() {
        let at = 1_790_510_400_000;
        let all = BTreeMap::from([(
            "k".to_string(),
            Quota {
                account: "k".into(),
                fetched_at: at,
                windows: vec![Window {
                    id: "w".into(),
                    burn: 1.5,
                    ..Window::default()
                }],
                resets: Some(Resets {
                    available: 1,
                    credits: vec![ResetCredit {
                        id: "r".into(),
                        granted: at,
                        ..ResetCredit::default()
                    }],
                }),
                ..Quota::default()
            },
        )]);
        let start = Start {
            at: at.into(),
            parts: Some(BTreeMap::from([("b".to_string(), 1), ("a".to_string(), 2)])),
            ..Start::default()
        };
        let change = Change {
            parts: vec![Delta {
                name: "x".into(),
                gone: true,
                ..Delta::default()
            }],
            ..Change::default()
        };
        for (got, want) in [
            (
                serde_json::to_string(&all).unwrap(),
                r#"{"k":{"Account":"k","Email":"","Plan":"","Balance":"","Windows":[{"ID":"w","Label":"","Name":"","Span":0,"Percent":0,"Used":0,"Limit":0,"ResetsAt":"0001-01-01T00:00:00Z","Scope":{"Models":null},"Burn":1.5}],"FetchedAt":"2026-09-27T12:00:00Z","Source":0,"Problem":"","Resets":{"Available":1,"Credits":[{"ID":"r","Title":"","About":"","Granted":"2026-09-27T12:00:00Z","Expires":"0001-01-01T00:00:00Z"}]}}}"#,
            ),
            (
                serde_json::to_string(&start).unwrap(),
                r#"{"at":"2026-09-27T12:00:00Z","parts":{"a":2,"b":1}}"#,
            ),
            (
                serde_json::to_string(&Context::default()).unwrap(),
                r#"{"categories":null,"totalTokens":0,"maxTokens":0,"percentage":0,"model":"","autoCompactThreshold":0,"isAutoCompactEnabled":false,"memoryFiles":null,"mcpTools":null,"agents":null,"skills":{"totalSkills":0,"includedSkills":0,"tokens":0,"skillFrontmatter":null},"messageBreakdown":{"toolCallTokens":0,"toolResultTokens":0,"attachmentTokens":0,"assistantMessageTokens":0,"userMessageTokens":0,"toolCallsByType":null},"at":"0001-01-01T00:00:00Z"}"#,
            ),
            (
                serde_json::to_string(&change).unwrap(),
                r#"{"at":"0001-01-01T00:00:00Z","parts":[{"name":"x","was":0,"now":0,"gone":true}]}"#,
            ),
        ] {
            assert_eq!(got, want);
        }
        let back: BTreeMap<String, Quota> =
            serde_json::from_str(&serde_json::to_string(&all).unwrap()).unwrap();
        assert_eq!(back, all);
    }
}
