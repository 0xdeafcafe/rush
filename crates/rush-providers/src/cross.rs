//! One provider's models in another's harness, where the provider serves
//! the API that harness speaks: DeepSeek and GLM in Claude Code, on their
//! Anthropic-compatible APIs, and Anthropic, OpenAI, DeepSeek and GLM in
//! Pi. Each is paid for with the provider's key, which Settings ›
//! Providers keeps: per token, but for GLM's, whose endpoints here are
//! its Coding Plan's, which the key draws from (rush's own, after Go).
//!
//! Pairs that would need a translator aren't here: Claude Code speaks only
//! Anthropic's API, which OpenAI doesn't serve, and Codex only OpenAI's
//! Responses API, which no other provider but Ollama does. Ollama's own
//! pairs are in rush-ollama, fitted to a model on this machine.
//!
//! An API you added is pairs of the same kind (apis.rs makes them): in
//! Claude Code when it answers Anthropic's Messages API, in Codex when it
//! answers OpenAI's Responses API, and in Pi for any (Rust-only).
//!
//! Ported from Go's internal/adapters/cross/cross.go:1-232. A pair starts
//! its session through its harness's Driver, found in the registry, as Go
//! calls the claude and pi adapters' Start.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};

use rush_core::adapter::{
    Account, Adapter, AdapterRef, Choice, Choices, Chooser, Conn, ContextWindower, Driver, Feature,
    Features, Follow, HistoryFollower, HistoryReader, Keyed, Kind, Level, Made, PlanRider, Profile,
    Programmer, Provided, QuotaSource, Registry, Result, Rider, Session, Sink, StartOptions,
    Support, TranscriptLocator, Transcripts,
};
use rush_core::event::Event;
use rush_core::time::Ms;
use rush_core::usage::Quota;

use crate::{Getenv, process_env};

/// Claude Code's kind.
pub(crate) const CLAUDE: &str = "claude";
/// Pi's kind.
pub(crate) const PI: &str = "pi";
/// Codex's kind.
pub(crate) const CODEX: &str = "codex";
/// The provider rush names in Codex's config for an API you added, and the
/// variable its key is in.
const CODEX_PROVIDER: &str = "rush-api";
const CODEX_KEY: &str = "RUSH_API_KEY";

/// A provider's models in another's harness.
#[derive(Clone)]
pub struct Pair {
    def: Pair0,
    reg: Registry,
    getenv: Getenv,
    /// rush's folder; None is rush_state's.
    state_dir: Option<PathBuf>,
}

impl std::ops::Deref for Pair {
    type Target = Pair0;
    fn deref(&self) -> &Pair0 {
        &self.def
    }
}

/// A pair as written down, before it knows the registry.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pair0 {
    pub(crate) kind: String,
    pub(crate) name: String,
    /// Whose models, as its agent's kind.
    pub(crate) provider: String,
    /// The provider's name, for an API you added (Rust-only).
    pub(crate) maker: String,
    /// The program that runs them: claude or pi.
    pub(crate) harness: String,
    /// The provider's API, in the harness's words.
    pub(crate) url: String,
    /// Pi: the provider it knows by name (anthropic, openai), or one of
    /// rush's own in models.json, speaking pi_api, with models to offer.
    pub(crate) pi_provider: String,
    pub(crate) pi_api: String,
    /// The provider's models: Pi's models.json, and in Claude Code what
    /// its picker and the agents rush offers name (Rust-only there).
    pub(crate) models: Vec<String>,
    /// Runs the provider on the plan the harness is signed in to (Pi's
    /// own /login), in the harness's own folder, with no key at all.
    pub(crate) plan: bool,
    /// Its key draws from GLM's Coding Plan, whose limits it reads.
    pub(crate) coding_plan: bool,
    /// Claude Code set up as Z.ai's guide says (zai_env), its models'
    /// window 1M (Rust-only).
    pub(crate) zai: bool,
    /// An API you added: what its model holds is known by served, and none
    /// is picked for it (Rust-only).
    pub(crate) added: bool,
    /// What the API said it serves (Rust-only).
    pub(crate) served: Vec<crate::apis::Served>,
}

// ponytail: DeepSeek's and GLM's model ids are as they were named in 2026
// (the Coding Plan serves GLM-5.3 and its Flash only); read the
// provider's /models when they go stale.
fn built_in() -> Vec<Pair0> {
    let s = |v: &[&str]| v.iter().map(|m| m.to_string()).collect();
    vec![
        Pair0 {
            kind: "deepseek-claude".into(),
            name: "DeepSeek in Claude Code".into(),
            provider: "deepseek".into(),
            harness: CLAUDE.into(),
            url: "https://api.deepseek.com/anthropic".into(),
            models: s(&["deepseek-chat", "deepseek-reasoner"]),
            ..Pair0::default()
        },
        Pair0 {
            kind: "glm-claude".into(),
            name: "GLM Coding Plan in Claude Code".into(),
            provider: "glm".into(),
            harness: CLAUDE.into(),
            url: "https://api.z.ai/api/anthropic".into(),
            models: s(&["glm-5.3", "glm-5.3-flash"]),
            coding_plan: true,
            zai: true,
            ..Pair0::default()
        },
        Pair0 {
            kind: "anthropic-pi".into(),
            name: "Anthropic in Pi".into(),
            provider: CLAUDE.into(),
            harness: PI.into(),
            pi_provider: "anthropic".into(),
            ..Pair0::default()
        },
        Pair0 {
            kind: "openai-pi".into(),
            name: "OpenAI in Pi".into(),
            provider: "codex".into(),
            harness: PI.into(),
            pi_provider: "openai".into(),
            ..Pair0::default()
        },
        Pair0 {
            kind: "anthropic-plan-pi".into(),
            name: "Anthropic plan in Pi".into(),
            provider: CLAUDE.into(),
            harness: PI.into(),
            pi_provider: "anthropic".into(),
            plan: true,
            ..Pair0::default()
        },
        Pair0 {
            kind: "openai-plan-pi".into(),
            name: "OpenAI plan in Pi".into(),
            provider: "codex".into(),
            harness: PI.into(),
            pi_provider: "openai-codex".into(),
            plan: true,
            ..Pair0::default()
        },
        Pair0 {
            kind: "deepseek-pi".into(),
            name: "DeepSeek in Pi".into(),
            provider: "deepseek".into(),
            harness: PI.into(),
            url: "https://api.deepseek.com/v1".into(),
            pi_provider: "rush-deepseek".into(),
            pi_api: "openai-completions".into(),
            models: s(&["deepseek-chat", "deepseek-reasoner"]),
            ..Pair0::default()
        },
        Pair0 {
            kind: "glm-pi".into(),
            name: "GLM Coding Plan in Pi".into(),
            provider: "glm".into(),
            harness: PI.into(),
            url: "https://api.z.ai/api/coding/paas/v4".into(),
            pi_provider: "rush-glm".into(),
            pi_api: "openai-completions".into(),
            models: s(&["glm-5.3", "glm-5.3-flash"]),
            coding_plan: true,
            ..Pair0::default()
        },
    ]
}

/// Every provider in a harness it speaks to, knowing what's installed
/// and what runs each harness from reg.
pub fn pairs(reg: &Registry) -> Vec<Pair> {
    pairs_with(reg, process_env(), None)
}

/// pairs, with the environment read through getenv and rush's folder at
/// state_dir: for tests.
pub fn pairs_with(reg: &Registry, getenv: Getenv, state_dir: Option<PathBuf>) -> Vec<Pair> {
    built_in()
        .into_iter()
        .map(|p| Pair::new(p, reg, getenv.clone(), state_dir.clone()))
        .collect()
}

fn err(s: impl Into<String>) -> rush_core::adapter::Error {
    s.into().into()
}

/// The variable Pi reads rush's own providers' keys from.
const PI_KEY: &str = "RUSH_API_KEY";

impl Pair {
    pub(crate) fn new(
        def: Pair0,
        reg: &Registry,
        getenv: Getenv,
        state_dir: Option<PathBuf>,
    ) -> Pair {
        Pair {
            def,
            reg: reg.clone(),
            getenv,
            state_dir,
        }
    }

    /// What the model holds, as the API said; 0 when it didn't.
    fn window_of(&self, model: &str) -> i64 {
        self.served
            .iter()
            .find(|m| m.id == model)
            .map_or(0, |m| m.context)
    }

    /// The harness's folder for the pair: apart from your own, so it reads
    /// none of your plugins, and its sessions never mix with them. On a
    /// plan it's Pi's own, where its /login keeps the sign-in.
    pub fn home(&self) -> String {
        if self.plan {
            return pi_home(&self.getenv);
        }
        let dir = self.state_dir.clone().unwrap_or_else(rush_state::dir);
        dir.join(&self.kind).to_string_lossy().into_owned()
    }

    fn harness_driver(&self) -> Result<AdapterRef> {
        self.reg
            .get(&self.harness)
            .filter(|a| a.driver().is_some())
            .ok_or_else(|| err(format!("rush can't run {}", self.harness)))
    }

    /// The pair's harness adapter, when one is registered.
    fn harness_adapter(&self) -> Option<AdapterRef> {
        self.reg.get(&self.harness)
    }

    /// Runs Pi on the provider's plan its /login signed in to, with the
    /// provider's key variable emptied so a key never pays instead.
    fn start_on_plan(&self, mut o: StartOptions, sink: Arc<dyn Sink>) -> Result<Box<dyn Conn>> {
        if o.profile.dir.is_empty() {
            o.profile.dir = self.home();
        }
        o.api_key.clear();
        o.effort.clear();
        o.binary = self.reg.path(&self.harness);
        o.env.push(format!("{}=", self.reg.key_env(&self.provider)));
        o.flags
            .splice(0..0, ["--provider".into(), self.pi_provider.clone()]);
        let h = self.harness_driver()?;
        h.driver().expect("checked").start(o, sink)
    }

    /// Readies Pi's folder for the pair: the key in the variable Pi reads
    /// for a provider it knows, else a models.json naming rush's own
    /// provider and the variable its key is in. The key itself is never
    /// written down (Go wrote it in models.json).
    pub fn pi_setup(&self, dir: &Path, key: &str) -> std::io::Result<Vec<String>> {
        if self.pi_api.is_empty() {
            return Ok(vec![format!("{}={key}", self.reg.key_env(&self.provider))]);
        }
        let models: Vec<Value> = self
            .models
            .iter()
            .map(|m| {
                let mut v = json!({"id": m, "name": m, "input": ["text"]});
                if let Some(s) = self.served.iter().find(|s| s.id == *m) {
                    if s.context > 0 {
                        v["contextWindow"] = json!(s.context);
                    }
                    if s.images {
                        v["input"] = json!(["text", "image"]);
                    }
                }
                v
            })
            .collect();
        let mut p = json!({
            "baseUrl": self.url, "api": self.pi_api, "apiKey": format!("${PI_KEY}"),
            "models": models,
        });
        if self.added && self.pi_api == "openai-completions" {
            // What only OpenAI's own takes: another server may refuse it.
            p["compat"] = json!({
                "supportsDeveloperRole": false,
                "supportsReasoningEffort": false,
                "supportsStore": false,
            });
        }
        let cfg = json!({"providers": {&self.pi_provider: p}});
        write_private(dir, "models.json", &cfg)?;
        Ok(vec![format!("{PI_KEY}={key}")])
    }
}

/// Codex pointed at an API you added, by overrides of its config.
fn codex_flags(url: &str, model: &str, window: i64) -> Vec<String> {
    // JSON's strings are TOML's.
    let q = |s: &str| Value::from(s).to_string();
    let mut out = vec![
        "-c".to_string(),
        format!("model_provider={}", q(CODEX_PROVIDER)),
        "-c".to_string(),
        format!(
            "model_providers.{CODEX_PROVIDER}={{name={},base_url={},env_key={},wire_api=\"responses\"}}",
            q(CODEX_PROVIDER),
            q(url),
            q(CODEX_KEY)
        ),
        "-c".to_string(),
        format!("model={}", q(model)),
    ];
    if window > 0 {
        out.push("-c".into());
        out.push(format!("model_context_window={window}"));
    }
    out
}

/// Makes dir only you can read.
fn private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// Writes v into dir/name, indented two spaces, through a temporary file
/// only you can read.
pub(crate) fn write_private(dir: &Path, name: &str, v: &Value) -> std::io::Result<()> {
    // Made only you able to read it, as Go's MkdirAll(dir, 0o700); a
    // folder already there is left as it is.
    private_dir(dir)?;
    let mut b = serde_json::to_vec_pretty(v).map_err(std::io::Error::other)?;
    b.push(b'\n');
    let tmp = dir.join(format!("{name}.tmp"));
    {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(&b)?;
    }
    std::fs::rename(tmp, dir.join(name))
}

/// Pi's own folder: PI_CODING_AGENT_DIR, else ~/.pi/agent (Go's pi.Home).
pub fn pi_home(getenv: &Getenv) -> String {
    if let Some(d) = getenv("PI_CODING_AGENT_DIR") {
        return d;
    }
    match crate::home_dir(getenv) {
        Some(h) => Path::new(&h)
            .join(".pi")
            .join("agent")
            .to_string_lossy()
            .into_owned(),
        None => String::new(),
    }
}

/// The models Claude Code names for itself; each goes to the one picked,
/// so none asks the provider for a Claude it hasn't.
const CLAUDE_ALIASES: [&str; 7] = [
    "ANTHROPIC_MODEL",
    "ANTHROPIC_SMALL_FAST_MODEL",
    "CLAUDE_CODE_SUBAGENT_MODEL",
    "ANTHROPIC_DEFAULT_HAIKU_MODEL",
    "ANTHROPIC_DEFAULT_SONNET_MODEL",
    "ANTHROPIC_DEFAULT_OPUS_MODEL",
    "ANTHROPIC_DEFAULT_FABLE_MODEL",
];

/// Points Claude Code at url with key, never your own Anthropic key or
/// login. With no model picked, the provider maps Claude's names to its
/// own.
pub fn claude_env(url: &str, key: &str, model: &str) -> Vec<String> {
    let mut env = vec![
        format!("ANTHROPIC_BASE_URL={url}"),
        format!("ANTHROPIC_AUTH_TOKEN={key}"),
        "ANTHROPIC_API_KEY=".to_string(),
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1".to_string(),
    ];
    if !model.is_empty() {
        env.extend(CLAUDE_ALIASES.iter().map(|a| format!("{a}={model}")));
    }
    env
}

/// GLM's model in Claude Code with its 1M window: glm-5.3 and its Flash
/// as glm-5.3[1m] (Z.ai's guide names them so); any other as it is.
pub fn zai_model(model: &str) -> String {
    if model.starts_with("glm-5") && !model.ends_with("[1m]") {
        format!("{model}[1m]")
    } else {
        model.to_string()
    }
}

/// GLM's main model in Claude Code when none is picked, and the one its
/// background jobs and haiku run on (Z.ai's guide).
pub const ZAI_MAIN: &str = "glm-5.3[1m]";
pub const ZAI_FAST: &str = "glm-5.3-flash[1m]";

/// Claude Code on GLM's Coding Plan, as Z.ai's guide sets it up
/// (docs.z.ai/devpack/tool/claude): claude_env's endpoint and key, opus
/// and sonnet on the model picked (else glm-5.3), haiku and Claude Code's
/// background jobs on Flash, both with their 1M window, a long timeout,
/// and no telemetry. The model picked stays ANTHROPIC_MODEL (Rust-only).
pub fn zai_env(url: &str, key: &str, model: &str) -> Vec<String> {
    let mut env = claude_env(url, key, "");
    let main = if model.is_empty() {
        ZAI_MAIN.to_string()
    } else {
        zai_model(model)
    };
    if !model.is_empty() {
        env.push(format!("ANTHROPIC_MODEL={main}"));
    }
    for a in [
        "ANTHROPIC_DEFAULT_OPUS_MODEL",
        "ANTHROPIC_DEFAULT_SONNET_MODEL",
        "ANTHROPIC_DEFAULT_FABLE_MODEL",
    ] {
        env.push(format!("{a}={main}"));
    }
    for a in [
        "ANTHROPIC_DEFAULT_HAIKU_MODEL",
        "ANTHROPIC_SMALL_FAST_MODEL",
    ] {
        env.push(format!("{a}={ZAI_FAST}"));
    }
    env.extend(
        [
            "API_TIMEOUT_MS=3000000",
            "CLAUDE_CODE_MAX_CONTEXT_TOKENS=1000000",
            "CLAUDE_CODE_AUTO_COMPACT_WINDOW=1000000",
            "DISABLE_TELEMETRY=1",
        ]
        .map(String::from),
    );
    env
}

/// A Z.ai pair's models' window in Claude Code (zai_env sets it).
pub const ZAI_WINDOW: i64 = 1_000_000;

impl ContextWindower for Pair {
    fn context_window(&self, model: &str) -> i64 {
        if self.zai {
            return ZAI_WINDOW;
        }
        self.window_of(model)
    }
}

impl Adapter for Pair {
    fn kind(&self) -> Kind {
        Kind::from(self.kind.as_str())
    }
    fn name(&self) -> String {
        self.name.clone()
    }
    /// The harness's, less the account it would be signed in to: the key
    /// pays, and has no window to show.
    fn features(&self) -> Features {
        let mut out = self.reg.features(&self.harness).unwrap_or_default();
        // Its sessions are in a folder of its own, and the harness's
        // commands and prices are for its own provider. Its history is the
        // harness's, read in that folder (Rust-only: Go found a provider in
        // another's harness by nothing, cross.go saying History No, "not
        // for a provider in another's harness yet", so a finished pair
        // session's conversation left the list with its last turn).
        for f in [Feature::Live, Feature::Commands] {
            out.insert(
                f,
                Support::NO.with("not for a provider in another's harness yet"),
            );
        }
        let no = |s: &str| Support::NO.with(s);
        out.insert(
            Feature::Pricing,
            no("the provider's own prices, which rush doesn't know"),
        );
        out.insert(Feature::Quota, no("paid per token with the API key"));
        out.insert(
            Feature::Switch,
            no("one API key, kept in Models › Providers"),
        );
        out.insert(Feature::SignIn, no("an API key, not a sign-in"));
        out.insert(Feature::Effort, no("as the provider serves it"));
        if self.coding_plan {
            let key = "one Coding Plan key, kept in Models › Providers";
            out.insert(Feature::Quota, Support::YES.with("the GLM Coding Plan's"));
            out.insert(Feature::Pricing, no("the plan's, not per token"));
            out.insert(Feature::Switch, no(key));
            out.insert(Feature::SignIn, no("a Coding Plan key, not a sign-in"));
        }
        if self.plan {
            out.insert(Feature::Quota, no("your plan's, which Pi doesn't report"));
            out.insert(Feature::Switch, no("the one Pi's /login signed in"));
            out.insert(Feature::SignIn, no("Pi's own /login, in Pi"));
        }
        if self.harness == CLAUDE {
            out.insert(
                Feature::Rewind,
                no("provider-specific transcript branching and file rewind are not integrated"),
            );
        }
        out
    }
    fn level(&self) -> Level {
        Level::Preview
    }
    /// rush's own folder for the pair, when its harness is here.
    fn profiles(&self) -> Vec<Profile> {
        if !self.reg.installed(&self.kind) {
            return Vec::new();
        }
        vec![Profile {
            kind: Kind::from(self.kind.as_str()),
            name: self.name.clone(),
            dir: self.home(),
        }]
    }
    /// The harness's: a pair in Claude Code writes Claude Code's
    /// transcripts in the pair's folder, and the pane reads them as they
    /// grow; Pi's sessions rush can't read yet.
    fn claude_transcripts(&self) -> bool {
        self.harness_adapter()
            .is_some_and(|a| a.claude_transcripts())
    }
    rush_core::has!(
        driver: Driver,
        programmer: Programmer,
        rider: Rider,
        provided: Provided,
        plan_rider: PlanRider,
        transcript_locator: TranscriptLocator,
        transcripts: Transcripts,
        history_reader: HistoryReader,
        history_follower: HistoryFollower,
    );
    /// An API you added has no adapter of its own: each of its pairs
    /// answers for its name and its key.
    fn made(&self) -> Option<&dyn Made> {
        self.added.then_some(self as &dyn Made)
    }
    fn keyed(&self) -> Option<&dyn Keyed> {
        self.added.then_some(self as &dyn Keyed)
    }
    /// The pair's own models, with the harness's modes. Pi's models.json
    /// and the session and subagent pickers use the same provider ids.
    fn chooser(&self) -> Option<&dyn Chooser> {
        (!self.models.is_empty()).then_some(self as &dyn Chooser)
    }
    /// Its models' window, where rush sets it (zai_env) or the API says.
    fn context_windower(&self) -> Option<&dyn ContextWindower> {
        (self.zai || !self.served.is_empty()).then_some(self as &dyn ContextWindower)
    }
    /// GLM's Coding Plan's limits, which its key draws from.
    fn quota_source(&self) -> Option<&dyn QuotaSource> {
        self.coding_plan.then_some(self as &dyn QuotaSource)
    }
}

impl Chooser for Pair {
    fn choices(&self) -> Choices {
        let mut c = self.reg.choices_of(&self.harness).unwrap_or_default();
        c.efforts.clear(); // as the provider serves it
        c.models = self
            .models
            .iter()
            .map(|m| Choice {
                id: (*m).to_string(),
                context: if self.zai {
                    ZAI_WINDOW
                } else {
                    self.window_of(m)
                },
                ..Choice::default()
            })
            .collect();
        c
    }
}

impl QuotaSource for Pair {
    /// The Coding Plan's limits, read with the key Models › Providers
    /// keeps. It reads the keychain: never on the UI thread.
    fn quota(&self, _: &Profile, _: &Account) -> Result<Quota> {
        let key = rush_state::vault::api_key(&self.provider);
        if key.is_empty() {
            return Err(err(format!(
                "{} has no {}: add one in Models › Providers",
                self.reg.provider_label(&self.provider),
                self.reg.key_name(&self.provider)
            )));
        }
        rush_acp::glm::Glm::new().plan_quota(&key)
    }
}

impl Made for Pair {
    fn maker(&self) -> String {
        self.maker.clone()
    }
}

impl Keyed for Pair {
    fn key_env(&self) -> String {
        crate::apis::key_env(&self.provider)
    }
}

impl Rider for Pair {
    fn rides(&self) -> Kind {
        Kind::from(self.harness.as_str())
    }
}

impl Provided for Pair {
    fn provider(&self) -> String {
        self.provider.clone()
    }
}

impl PlanRider for Pair {
    fn on_plan(&self) -> bool {
        self.plan
    }
}

impl Programmer for Pair {
    /// The harness's: it runs wherever that's installed.
    fn program(&self) -> (String, Vec<String>) {
        self.reg
            .get(&self.harness)
            .and_then(|a| a.programmer().map(|p| p.program()))
            .unwrap_or_default()
    }
}

impl Driver for Pair {
    /// Runs the harness on the provider's API, with its key.
    fn start(&self, mut o: StartOptions, sink: Arc<dyn Sink>) -> Result<Box<dyn Conn>> {
        if self.plan {
            return self.start_on_plan(o, sink);
        }
        let key = if o.api_key.is_empty() {
            rush_state::vault::api_key(&self.provider)
        } else {
            o.api_key.clone()
        };
        if key.is_empty() {
            return Err(err(format!(
                "{} has no {}: add one in Models › Providers",
                self.reg.provider_label(&self.provider),
                self.reg.key_name(&self.provider)
            )));
        }
        if o.profile.dir.is_empty() {
            o.profile.dir = self.home();
        }
        o.api_key.clear();
        o.effort.clear();
        o.binary = self.reg.path(&self.harness);
        let h = self.harness_driver()?;
        if self.added {
            // It knows none of the harness's own models: the first it has.
            if o.model.is_empty() {
                o.model = self
                    .reg
                    .choices_of(&self.kind)
                    .and_then(|c| c.models.into_iter().next())
                    .map(|m| m.id)
                    .ok_or_else(|| {
                        err(format!(
                            "{} listed no models: add one in Models › Providers",
                            self.maker
                        ))
                    })?;
            }
            // Its folder holds the key, where the harness keeps it.
            private_dir(Path::new(&o.profile.dir))?;
        }
        if self.harness == CODEX {
            let n = self.window_of(&o.model);
            o.flags.splice(0..0, codex_flags(&self.url, &o.model, n));
            o.env.push(format!("{CODEX_KEY}={key}"));
            return h.driver().expect("checked").start(o, sink);
        }
        if self.harness == CLAUDE && self.zai {
            o.env.extend(zai_env(&self.url, &key, &o.model));
            // Its 1M window, as the model's own name says it.
            if !o.model.is_empty() {
                o.model = zai_model(&o.model);
            }
            return h.driver().expect("checked").start(o, sink);
        }
        if self.harness == CLAUDE {
            o.env.extend(claude_env(&self.url, &key, &o.model));
            let n = self.window_of(&o.model);
            if n > 0 {
                o.env.push(format!("CLAUDE_CODE_MAX_CONTEXT_TOKENS={n}"));
                o.env.push(format!("CLAUDE_CODE_AUTO_COMPACT_WINDOW={n}"));
            }
            return h.driver().expect("checked").start(o, sink);
        }
        let mut pair = std::borrow::Cow::Borrowed(self);
        if !self.pi_api.is_empty() && !o.model.is_empty() && !self.models.contains(&o.model) {
            // One you added, that isn't in its list: Pi takes only what its
            // models.json names.
            pair.to_mut().def.models.push(o.model.clone());
        }
        let env = pair.pi_setup(Path::new(&o.profile.dir), &key)?;
        o.env.extend(env);
        if o.model.is_empty()
            && let Some(m) = self.models.first()
        {
            o.model = m.to_string();
        }
        o.flags
            .splice(0..0, ["--provider".into(), self.pi_provider.clone()]);
        h.driver().expect("checked").start(o, sink)
    }
}

/// A pair's sessions live in its own folder, in its harness's formats, so
/// every transcript part is the harness's, said in the pair's profile
/// (whose dir is that folder): located, found again and read back by the
/// same machinery as the harness's own sessions.
impl TranscriptLocator for Pair {
    fn transcript_path(&self, p: &Profile, cwd: &str, sid: &str) -> String {
        self.harness_adapter()
            .and_then(|h| {
                h.transcript_locator()
                    .map(|t| t.transcript_path(p, cwd, sid))
            })
            .unwrap_or_default()
    }
}

impl Transcripts for Pair {
    fn find_transcript(&self, p: &Profile, cwd: &str, sid: &str) -> String {
        self.harness_adapter()
            .and_then(|h| h.transcripts().map(|t| t.find_transcript(p, cwd, sid)))
            .unwrap_or_default()
    }
    fn find_transcripts(&self, p: &Profile, wants: &[(&str, &str)]) -> Vec<String> {
        self.harness_adapter()
            .and_then(|h| h.transcripts().map(|t| t.find_transcripts(p, wants)))
            .unwrap_or_else(|| wants.iter().map(|_| String::new()).collect())
    }
    fn transcripts_dir(&self, p: &Profile) -> String {
        self.harness_adapter()
            .and_then(|h| h.transcripts().map(|t| t.transcripts_dir(p)))
            .unwrap_or_default()
    }
}

impl HistoryReader for Pair {
    fn history(
        &self,
        s: &Session,
        before: Ms,
        most: usize,
        each: &mut dyn FnMut(Vec<Event>) -> bool,
    ) -> Result<()> {
        // The adapter stays: its part is borrowed of it.
        let a = self
            .harness_adapter()
            .ok_or_else(|| err(format!("rush can't run {}", self.harness)))?;
        let h = a
            .history_reader()
            .ok_or_else(|| err(format!("rush can't read {}'s sessions yet", self.harness)))?;
        h.history(s, before, most, each)
    }
}

impl HistoryFollower for Pair {
    fn follow_history(&self, s: &Session) -> Result<Box<dyn Follow>> {
        // The adapter stays: its part is borrowed of it.
        let a = self
            .harness_adapter()
            .ok_or_else(|| err(format!("rush can't run {}", self.harness)))?;
        let h = a
            .history_follower()
            .ok_or_else(|| err(format!("rush can't read {}'s sessions yet", self.harness)))?;
        h.follow_history(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(reg: &Registry, kind: &str) -> Pair {
        pairs_with(reg, Arc::new(|_| None), None)
            .into_iter()
            .find(|p| p.kind == kind)
            .unwrap()
    }

    // Claude Code on another provider goes to its URL with its key, never
    // your own Anthropic key; a model picked stands in for Claude's names.
    #[test]
    fn claude_env_points_at_the_provider() {
        let env = claude_env("https://api.deepseek.com/anthropic", "sk-1", "");
        for want in [
            "ANTHROPIC_BASE_URL=https://api.deepseek.com/anthropic",
            "ANTHROPIC_AUTH_TOKEN=sk-1",
            "ANTHROPIC_API_KEY=",
        ] {
            assert!(env.iter().any(|e| e == want), "missing {want} in {env:?}");
        }
        assert!(
            !env.iter().any(|e| e.starts_with("ANTHROPIC_MODEL=")),
            "with no model picked, the provider maps Claude's names itself"
        );
        assert!(
            claude_env("u", "k", "glm-4.6")
                .contains(&"ANTHROPIC_DEFAULT_OPUS_MODEL=glm-4.6".to_string()),
            "a model picked stands in for opus"
        );
    }

    /// GLM in Claude Code as Z.ai's guide sets it up: with a model picked
    /// and with none, every variable it gets, in order.
    #[test]
    fn glm_in_claude_code_is_set_up_as_zai_says() {
        let base = [
            "ANTHROPIC_BASE_URL=https://api.z.ai/api/anthropic",
            "ANTHROPIC_AUTH_TOKEN=zk",
            "ANTHROPIC_API_KEY=",
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1",
        ];
        let tail = [
            "ANTHROPIC_DEFAULT_HAIKU_MODEL=glm-5.3-flash[1m]",
            "ANTHROPIC_SMALL_FAST_MODEL=glm-5.3-flash[1m]",
            "API_TIMEOUT_MS=3000000",
            "CLAUDE_CODE_MAX_CONTEXT_TOKENS=1000000",
            "CLAUDE_CODE_AUTO_COMPACT_WINDOW=1000000",
            "DISABLE_TELEMETRY=1",
        ];
        for (model, picked, main) in [
            ("", None, "glm-5.3[1m]"),
            ("glm-5.3", Some("glm-5.3[1m]"), "glm-5.3[1m]"),
            ("glm-5.3[1m]", Some("glm-5.3[1m]"), "glm-5.3[1m]"),
            (
                "glm-5.3-flash",
                Some("glm-5.3-flash[1m]"),
                "glm-5.3-flash[1m]",
            ),
        ] {
            let mut want: Vec<String> = base.iter().map(|s| s.to_string()).collect();
            if let Some(p) = picked {
                want.push(format!("ANTHROPIC_MODEL={p}"));
            }
            for a in ["OPUS", "SONNET", "FABLE"] {
                want.push(format!("ANTHROPIC_DEFAULT_{a}_MODEL={main}"));
            }
            want.extend(tail.iter().map(|s| s.to_string()));
            assert_eq!(
                zai_env("https://api.z.ai/api/anthropic", "zk", model),
                want,
                "{model:?}"
            );
        }
        // Only GLM's pair: DeepSeek's keeps claude_env as it was.
        let reg = Registry::new();
        reg.register(rush_claude::Claude::new());
        assert!(pair(&reg, "glm-claude").zai);
        assert!(!pair(&reg, "deepseek-claude").zai);
        // The window rush shows for it is the 1M it runs with.
        reg.register(pair(&reg, "glm-claude"));
        reg.register(pair(&reg, "deepseek-claude"));
        for (k, m, w) in [
            ("glm-claude", "glm-5.3", 1_000_000),
            ("glm-claude", "glm-5.3-flash[1m]", 1_000_000),
            ("deepseek-claude", "deepseek-chat", 200_000),
        ] {
            assert_eq!(reg.context_window(k, m), w, "{k} {m}");
        }
    }

    // A pair's history is its harness's, in the pair's own folder: a
    // finished GLM-in-Claude-Code session keeps a transcript the registry
    // can name and read back, so the list holds its conversation past its
    // last turn (Go found a provider in another's harness by nothing:
    // cross.go's Features said History No).
    #[test]
    fn a_pairs_history_is_its_harnesses() {
        let reg = Registry::new();
        reg.register(rush_claude::Claude::new());
        for p in pairs_with(&reg, Arc::new(|_| None), None) {
            reg.register(p);
        }
        let home = tempfile::tempdir().unwrap();
        let p = Profile {
            kind: Kind::from("glm-claude"),
            name: "GLM in Claude Code".into(),
            dir: home.path().to_string_lossy().into_owned(),
        };
        let (cwd, sid) = (
            "/Users/afr/Source/github.com/0xdeafcafe/rush",
            "d2eea96b-f6e0-4faa-914a-50f811af25d8",
        );
        // Located: the pair's folder, in Claude Code's own layout.
        let want = home
            .path()
            .join("projects/-Users-afr-Source-github-com-0xdeafcafe-rush")
            .join(format!("{sid}.jsonl"))
            .to_string_lossy()
            .into_owned();
        assert_eq!(reg.transcript_path("glm-claude", &p, cwd, sid), want);
        // Read back through the registry's parts, and said to write the
        // harness's transcripts, so the pane follows them as they grow.
        let a = reg.get("glm-claude").unwrap();
        assert!(a.transcripts().is_some());
        assert!(a.history_reader().is_some());
        assert!(a.history_follower().is_some());
        assert!(a.claude_transcripts());
        assert!(reg.supports("glm-claude", Feature::History));
    }

    // Pi reads a provider it knows from the key's variable, and one it
    // doesn't from a models.json that names the variable: never the key.
    #[test]
    fn pi_setup() {
        let reg = Registry::new();
        reg.register(rush_claude::Claude::new());
        let dir = tempfile::tempdir().unwrap();
        let env = pair(&reg, "anthropic-pi")
            .pi_setup(dir.path(), "sk-a")
            .unwrap();
        assert_eq!(env, ["ANTHROPIC_API_KEY=sk-a"]);
        let env = pair(&reg, "deepseek-pi")
            .pi_setup(dir.path(), "sk-d")
            .unwrap();
        assert_eq!(env, ["RUSH_API_KEY=sk-d"]);
        let f = dir.path().join("models.json");
        let b = std::fs::read_to_string(&f).unwrap();
        assert!(
            b.contains("\"rush-deepseek\"")
                && b.contains("$RUSH_API_KEY")
                && !b.contains("sk-d")
                && b.contains("deepseek-chat"),
            "models.json: {b}"
        );
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&f).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "it's {mode:o}");
        }
    }

    #[test]
    fn provider_choices_follow_the_pair_in_both_harnesses() {
        let reg = Registry::new();
        for p in pairs(&reg) {
            reg.register(p);
        }
        for (kind, window) in [
            ("glm-pi", 0),
            ("glm-claude", ZAI_WINDOW),
            ("deepseek-pi", 0),
        ] {
            let choices = reg.choices_of(kind).unwrap();
            assert!(choices.efforts.is_empty());
            assert_eq!(
                choices
                    .models
                    .iter()
                    .map(|m| m.id.as_str())
                    .collect::<Vec<_>>(),
                pair(&reg, kind).models
            );
            assert!(choices.models.iter().all(|m| m.context == window));
        }
        assert!(reg.choices_of("openai-plan-pi").is_none());
    }

    // A pair is its provider in its harness: named so, its harness's
    // features less the account, and found as one of the provider's.
    #[test]
    fn pairs_are_riders() {
        let reg = Registry::new();
        reg.register(rush_claude::Claude::new());
        for p in pairs(&reg) {
            reg.register(p);
        }
        assert_eq!(reg.harness_of("glm-claude").as_str(), "claude");
        assert_eq!(reg.provider_of("glm-claude"), "glm");
        assert!(
            reg.harnesses("deepseek")
                .iter()
                .any(|k| k.as_str() == "deepseek-claude")
        );
        assert_eq!(
            reg.program_of("deepseek-claude"),
            "",
            "a rider has no program of its own"
        );
        let f = reg.features("deepseek-claude").unwrap();
        assert_eq!(f[&Feature::Quota].note, "paid per token with the API key");
        assert_eq!(f[&Feature::Live].is, rush_core::adapter::Has::No);
        assert!(f.contains_key(&Feature::Rewind));
        // A pair in Claude Code is read as Claude Code's transcripts are.
        assert!(reg.reads_as_claude("glm-claude"));
        assert!(reg.reads_as_claude("deepseek-claude"));
        assert!(!reg.reads_as_claude("deepseek-pi"));
        assert!(reg.get("deepseek-claude").unwrap().quota_source().is_none());
        // GLM's key draws from its Coding Plan, whose limits it reads.
        let glm = reg.get("glm-claude").unwrap();
        assert_eq!(glm.name(), "GLM Coding Plan in Claude Code");
        assert!(glm.quota_source().is_some());
        let f = reg.features("glm-claude").unwrap();
        assert_eq!(f[&Feature::Quota].is, rush_core::adapter::Has::Yes);
        assert_eq!(f[&Feature::Quota].note, "the GLM Coding Plan's");
        assert_eq!(pair(&reg, "glm-pi").models, ["glm-5.3", "glm-5.3-flash"]);
        let plan = reg.features("anthropic-plan-pi").unwrap();
        assert_eq!(plan[&Feature::SignIn].note, "Pi's own /login, in Pi");
        assert!(!plan.contains_key(&Feature::Rewind));
        assert!(
            reg.get("openai-plan-pi")
                .unwrap()
                .plan_rider()
                .unwrap()
                .on_plan()
        );
        // Pi isn't registered here: nothing runs a pair in it.
        let e = pair(&reg, "deepseek-pi")
            .start(
                StartOptions {
                    api_key: "sk".into(),
                    profile: Profile {
                        dir: tempfile::tempdir().unwrap().path().to_string_lossy().into(),
                        ..Profile::default()
                    },
                    ..StartOptions::default()
                },
                Arc::new(Nothing),
            )
            .err()
            .unwrap();
        assert_eq!(e.to_string(), "rush can't run pi");
    }

    struct Nothing;
    impl Sink for Nothing {
        fn event(&self, _: rush_core::event::Event) {}
        fn ended(&self, _: Option<rush_core::adapter::Error>) {}
    }

    #[test]
    fn homes() {
        let reg = Registry::new();
        let getenv: Getenv = Arc::new(|k| (k == "HOME").then(|| "/h".to_string()));
        let ps = pairs_with(&reg, getenv, Some(PathBuf::from("/rush")));
        let by = |k: &str| ps.iter().find(|p| p.kind == k).unwrap().home();
        assert_eq!(by("glm-claude"), "/rush/glm-claude");
        assert_eq!(by("openai-plan-pi"), "/h/.pi/agent");
    }
}
