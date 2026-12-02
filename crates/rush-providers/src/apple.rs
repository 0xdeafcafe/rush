//! Apple's on-device model (Apple Intelligence's Foundation Model) in Pi,
//! for chat. `fm serve`, the command macOS 27 ships, serves it on a
//! Chat Completions API; Pi runs on it from a config folder of rush's own
//! whose models.json names a provider "apple" at that server, as Ollama in
//! Pi does (rush-ollama's pi.rs).
//!
//! Chat only: fm's server hands back the model's tool calls as text, never
//! as tool_calls, so Pi runs with its tools off, and with a short system
//! prompt of rush's, since the model holds 4,096 tokens in all. Pi isn't
//! told that window: it keeps 4,096 tokens spare on every request, which
//! would leave the answer one. No Go original: new in the Rust port.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use rush_core::adapter::{
    Adapter, Conn, ContextWindower, Discoverer, Driver, Feature, Features, HistoryReader, Kind,
    Level, Made, Orphans, Pricer, Profile, Programmer, Registry, Result, Rider, Session, Sink,
    StartOptions, Support, TailReader,
};
use rush_core::agent::TokenUsage;
use rush_core::event::Event;
use rush_core::time::Ms;

use crate::cross::write_private;

/// Its kind, which is its provider's too: Apple.
pub const KIND: &str = "apple";
/// Pi's kind, which it rides.
const PI: &str = "pi";
/// The provider rush names in Pi's models.json.
pub const PI_PROVIDER: &str = "apple";
/// The one model fm serves.
pub const MODEL: &str = "system";
/// How many tokens the model holds, prompt and answer together.
pub const WINDOW: i64 = 4096;
/// The most Pi may ask it to write: what's left of the window once Pi's
/// prompt, rush's and a short conversation are in.
const MAX_TOKENS: i64 = 2048;
/// Where rush's fm serve listens, on 127.0.0.1: fm's own example port.
pub const PORT: u16 = 1976;
/// What fm's /health says first.
const HEALTH: &str = "fm serve is running";
/// How long fm serve has to answer once started.
const START_FOR: Duration = Duration::from_secs(20);

/// Pi's system prompt for it: Pi's own describes tools it hasn't, and
/// would take an eighth of the window.
pub const SYSTEM_PROMPT: &str = "You are a helpful assistant, running on Apple's on-device model \
through Pi. You can't read files, run commands or browse: answer from what you're told, and say \
so when you'd need more. Keep answers short.";

/// Pi's flags for a chat: no tools (fm can't call them), and none of the
/// project's AGENTS.md or skills, which would fill the window.
pub fn pi_flags() -> Vec<String> {
    [
        "--provider",
        PI_PROVIDER,
        "--no-tools",
        "--no-context-files",
        "--no-skills",
        "--system-prompt",
        SYSTEM_PROMPT,
    ]
    .map(String::from)
    .to_vec()
}

/// Pi's models.json: one provider, fm's server at base, with its one
/// model. No contextWindow (see the module's note); free, text only.
pub fn pi_config(base: &str) -> Value {
    json!({"providers": {PI_PROVIDER: {
        "baseUrl": format!("{base}/v1"), "api": "openai-completions", "apiKey": "fm",
        "compat": {
            "supportsDeveloperRole": false,
            "supportsReasoningEffort": false,
            "supportsStore": false,
        },
        "models": [{
            "id": MODEL,
            "name": "Apple on-device",
            "reasoning": false,
            "input": ["text"],
            "maxTokens": MAX_TOKENS,
            "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0},
        }],
    }}})
}

/// What fm's /health says of the model: Ok when it's there to use, else
/// why not, in words.
pub fn health_of(body: &str) -> std::result::Result<(), String> {
    let v: Value = serde_json::from_str(body).map_err(|_| not_fm())?;
    if v["status"].as_str() != Some(HEALTH) {
        return Err(not_fm());
    }
    let ok = v["models"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|m| m["name"] == MODEL && m["available"] == true);
    if ok {
        return Ok(());
    }
    Err(
        "Apple's on-device model can't be used yet: check that Apple Intelligence is on in \
         System Settings › Apple Intelligence & Siri, and that you've agreed to its terms \
         (`fm license`)"
            .into(),
    )
}

fn not_fm() -> String {
    format!("something other than fm serve is on port {PORT}")
}

fn err(s: impl Into<String>) -> rush_core::adapter::Error {
    s.into().into()
}

/// Apple's on-device model in Pi.
#[derive(Clone)]
pub struct Apple {
    reg: Registry,
    /// rush's folder; None is rush_state's.
    state_dir: Option<std::path::PathBuf>,
    /// One start of fm serve at a time.
    starting: Arc<Mutex<()>>,
}

impl Apple {
    pub fn new(reg: Registry) -> Apple {
        Apple::with(reg, None)
    }

    /// With rush's folder at state_dir: for tests.
    pub fn with(reg: Registry, state_dir: Option<std::path::PathBuf>) -> Apple {
        Apple {
            reg,
            state_dir,
            starting: Arc::default(),
        }
    }

    /// The PI_CODING_AGENT_DIR its sessions keep to.
    pub fn home(&self) -> String {
        let dir = self.state_dir.clone().unwrap_or_else(rush_state::dir);
        dir.join(KIND).to_string_lossy().into_owned()
    }

    fn base() -> String {
        format!("http://127.0.0.1:{PORT}")
    }

    fn pi(&self) -> Option<rush_core::adapter::AdapterRef> {
        self.reg.get(PI)
    }

    /// fm's /health: None when nothing answers.
    fn health() -> Option<std::result::Result<(), String>> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(3)))
            .http_status_as_error(false)
            .build()
            .into();
        let mut res = agent.get(format!("{}/health", Apple::base())).call().ok()?;
        let body = res
            .body_mut()
            .with_config()
            .limit(1 << 16)
            .read_to_string()
            .unwrap_or_default();
        Some(health_of(&body))
    }

    /// fm serve on PORT, started when nothing answers there. It outlives
    /// the session, as Ollama's server does, so the next starts at once.
    fn serve(&self) -> Result<()> {
        let _one = self.starting.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(h) = Apple::health() {
            return h.map_err(err);
        }
        let fm = self.reg.path(KIND);
        let fm = if fm.is_empty() {
            rush_core::adapter::find("fm", &["/usr/bin".into()])
                .ok_or_else(|| err("Apple's on-device model needs macOS 27 or later (fm)"))?
        } else {
            fm
        };
        let mut cmd = Command::new(fm);
        cmd.args(["serve", "--host", "127.0.0.1", "--port", &PORT.to_string()])
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        {
            // Out of rush's process group, so a ^C to rush leaves it be.
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| err(format!("start fm serve: {e}")))?;
        let until = Instant::now() + START_FOR;
        loop {
            if let Some(h) = Apple::health() {
                // Reaped when it ends, so it never lingers as a zombie.
                std::thread::spawn(move || child.wait());
                return h.map_err(err);
            }
            if let Ok(Some(s)) = child.try_wait() {
                return Err(err(format!("fm serve exited before it was ready: {s}")));
            }
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err(format!(
                    "fm serve started but didn't answer at {}",
                    Apple::base()
                )));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

/// Pi's features, less what a chat on a small model in rush's own folder
/// hasn't.
fn features() -> Features {
    use Feature::*;
    let yes = Support::YES;
    let no = Support::NO;
    Features::from([
        (Run, yes.clone()),
        (Prompt, yes.clone()),
        (Resume, yes.clone()),
        (
            Fork,
            yes.clone().with("the whole session, not from a message"),
        ),
        (Interrupt, yes.clone()),
        (Context, yes.clone().with("how full its 4,096 tokens are")),
        (HandoffIn, yes.clone()),
        (
            Live,
            yes.clone()
                .with("sessions written to in the last two minutes"),
        ),
        (History, yes.clone()),
        (Pricing, yes.with("free: it runs on this Mac")),
        (Model, no.clone().with("Apple's one on-device model")),
        (Images, no.clone().with("text only")),
        (Mcp, no.clone().with("chat only: fm can't call tools")),
        (
            Compact,
            no.clone()
                .with("Pi isn't told the window; a long chat ends in an error"),
        ),
        (Effort, no.clone().with("the model doesn't think first")),
        (Modes, no.clone().with("it has no tools to ask about")),
        (Quota, no.clone().with("no limits but this Mac's")),
        (Switch, no.clone().with("no accounts, only this Mac")),
        (SignIn, no.with("nothing to sign in to")),
    ])
}

impl Adapter for Apple {
    fn kind(&self) -> Kind {
        Kind::from(KIND)
    }
    fn name(&self) -> String {
        "Apple in Pi".into()
    }
    fn features(&self) -> Features {
        features()
    }
    fn level(&self) -> Level {
        Level::Preview
    }
    /// rush's own Pi folder for it, when fm and pi are both here.
    fn profiles(&self) -> Vec<Profile> {
        if !self.reg.installed(KIND) {
            return Vec::new();
        }
        vec![Profile {
            kind: Kind::from(KIND),
            name: "Apple in Pi".into(),
            dir: self.home(),
        }]
    }
    rush_core::has!(
        programmer: Programmer,
        rider: Rider,
        made: Made,
        pricer: Pricer,
        driver: Driver,
        discoverer: Discoverer,
        history_reader: HistoryReader,
        tail_reader: TailReader,
        orphans: Orphans,
        context_windower: ContextWindower,
    );
}

impl Programmer for Apple {
    /// fm, which it needs beside Pi: macOS 27's, in /usr/bin.
    fn program(&self) -> (String, Vec<String>) {
        ("fm".into(), vec!["/usr/bin".into()])
    }
}

impl Rider for Apple {
    /// Pi: its sessions are pi's.
    fn rides(&self) -> Kind {
        Kind::from(PI)
    }
}

impl Made for Apple {
    fn maker(&self) -> String {
        "Apple".into()
    }
}

impl Pricer for Apple {
    /// Nothing: the model runs here.
    fn cost(&self, _model: &str, _u: &TokenUsage) -> Option<f64> {
        Some(0.0)
    }
}

impl ContextWindower for Apple {
    fn context_window(&self, _model: &str) -> i64 {
        WINDOW
    }
}

/// o, readied for Pi on fm's server: rush's folder, the one model, Pi's
/// flags for a chat, and none of what a coding session is handed (rush's
/// prompt, MCP servers, subagents), which it couldn't use and the window
/// couldn't hold.
pub fn pi_options(mut o: StartOptions, home: &str, pi: &str) -> StartOptions {
    if o.profile.dir.is_empty() {
        o.profile.dir = home.to_string();
    }
    o.model = MODEL.into();
    o.effort.clear();
    o.prompt.clear();
    o.tools.clear();
    o.agents.clear();
    o.flags.splice(0..0, pi_flags());
    // The host hands over the adapter's own program, which is fm.
    o.binary = pi.to_string();
    o
}

impl Driver for Apple {
    /// Starts fm serve if it isn't up, writes Pi's models.json for it,
    /// then runs Pi on it.
    fn start(&self, o: StartOptions, sink: Arc<dyn Sink>) -> Result<Box<dyn Conn>> {
        let h = self
            .pi()
            .filter(|a| a.driver().is_some())
            .ok_or_else(|| err(format!("rush can't run {PI}")))?;
        self.serve()?;
        let o = pi_options(o, &self.home(), &self.reg.path(PI));
        write_private(
            Path::new(&o.profile.dir),
            "models.json",
            &pi_config(&Apple::base()),
        )?;
        h.driver().expect("checked").start(o, sink)
    }
}

/// The harness's sessions as ours.
fn ours(mut ss: Vec<Session>) -> Vec<Session> {
    for s in &mut ss {
        s.kind = Kind::from(KIND);
        s.profile.kind = Kind::from(KIND);
    }
    ss
}

fn no_history() -> rush_core::adapter::Error {
    err(format!("rush can't read {PI}'s history"))
}

impl Discoverer for Apple {
    /// The sessions Pi wrote to lately in rush's folder.
    fn live(&self, p: &Profile) -> Vec<Session> {
        ours(
            self.pi()
                .and_then(|a| a.discoverer().map(|d| d.live(p)))
                .unwrap_or_default(),
        )
    }
    /// Every session in rush's folder.
    fn past(&self, p: &Profile) -> Vec<Session> {
        ours(
            self.pi()
                .and_then(|a| a.discoverer().map(|d| d.past(p)))
                .unwrap_or_default(),
        )
    }
}

impl HistoryReader for Apple {
    /// A session read back, as Pi's own are.
    fn history(
        &self,
        s: &Session,
        before: Ms,
        most: usize,
        each: &mut dyn FnMut(Vec<Event>) -> bool,
    ) -> Result<()> {
        let a = self.pi().ok_or_else(no_history)?;
        let r = a.history_reader().ok_or_else(no_history)?;
        r.history(s, before, most, each)
    }
}

impl TailReader for Apple {
    /// A session's end, as Pi's own are read.
    fn history_tail(&self, s: &Session, most: i64) -> Result<(Vec<Event>, bool)> {
        let a = self.pi().ok_or_else(no_history)?;
        let r = a.tail_reader().ok_or_else(no_history)?;
        r.history_tail(s, most)
    }
}

impl Orphans for Apple {
    /// Its sessions are pi's.
    fn runs_session(&self, args: &[String], session_id: &str) -> bool {
        self.pi()
            .and_then(|a| a.orphans().map(|o| o.runs_session(args, session_id)))
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_point_at_fm_without_a_window() {
        let v = pi_config("http://127.0.0.1:1976");
        let p = &v["providers"]["apple"];
        assert_eq!(p["baseUrl"], "http://127.0.0.1:1976/v1");
        assert_eq!(p["api"], "openai-completions");
        assert_eq!(p["compat"]["supportsDeveloperRole"], false);
        let m = &p["models"][0];
        assert_eq!(m["id"], "system");
        assert_eq!(m["input"], json!(["text"]));
        assert!(
            m.get("contextWindow").is_none(),
            "Pi keeps 4096 tokens spare: told the window, it asks for one"
        );
        assert!(m["maxTokens"].as_i64().unwrap() < WINDOW);
    }

    #[test]
    fn health_says_why_not() {
        let up =
            r#"{"status":"fm serve is running","models":[{"name":"system","available":true}]}"#;
        let off =
            r#"{"status":"fm serve is running","models":[{"name":"system","available":false}]}"#;
        let cases: [(&str, Option<&str>); 4] = [
            (up, None),
            (off, Some("Apple Intelligence is on")),
            (r#"{"status":"ok"}"#, Some("other than fm serve")),
            ("<html>", Some("other than fm serve")),
        ];
        for (body, want) in cases {
            match (health_of(body), want) {
                (Ok(()), None) => {}
                (Err(e), Some(w)) => assert!(e.contains(w), "{body}: {e}"),
                (got, _) => panic!("{body}: {got:?}"),
            }
        }
    }

    #[test]
    fn pi_runs_it_as_a_chat() {
        let o = StartOptions {
            model: "sonnet".into(),
            effort: "high".into(),
            prompt: "rush's long guidance".into(),
            flags: vec!["--verbose".into()],
            binary: "/usr/bin/fm".into(),
            ..StartOptions::default()
        };
        let o = pi_options(o, "/state/apple", "/bin/pi");
        assert_eq!(o.profile.dir, "/state/apple");
        assert_eq!(o.model, "system");
        assert_eq!(o.binary, "/bin/pi");
        assert!(o.effort.is_empty() && o.prompt.is_empty());
        for f in [
            "--no-tools",
            "--no-context-files",
            "--no-skills",
            "--system-prompt",
        ] {
            assert!(o.flags.iter().any(|x| x == f), "{f}");
        }
        assert_eq!(o.flags[..2], ["--provider", "apple"]);
        assert_eq!(o.flags.last().unwrap(), "--verbose");
    }

    #[test]
    fn is_apple_in_pi() {
        let reg = Registry::new();
        reg.register(Apple::new(reg.clone()));
        assert_eq!(reg.harness_of(KIND).as_str(), PI);
        assert_eq!(reg.provider_of(KIND), KIND);
        assert_eq!(reg.provider_label(KIND), "Apple");
        assert!(reg.providers().contains(&KIND.to_string()));
        assert!(!reg.providers().contains(&PI.to_string()));
    }
}
