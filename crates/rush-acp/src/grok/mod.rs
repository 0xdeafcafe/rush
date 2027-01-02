//! xAI's Grok CLI as a rush adapter: `grok agent stdio` over ACP, in
//! ~/.grok, on the sign-in the CLI itself keeps and renews. What Grok says
//! beyond ACP (its tools' own names, its subagents' updates, background
//! tasks, questions and plans) is read in [`live`]; who is signed in and
//! what's left of the plan in [`account`].

mod account;
pub(crate) mod live;
#[cfg(test)]
mod tests;

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use rush_core::adapter::{
    self, Adapter, Authenticator, Choice, Choices, Chooser, Conn, ContextWindower, DefaultModeler,
    Driver, Feature, Features, Kind, Level, LoginHinter, Made, ModelLister, ModelNamer, Once,
    OnceReader, Pricer, Profile, Programmer, Published, Publisher, Sink, Spawnable, StartOptions,
    Support,
};
use rush_core::agent::TokenUsage;
use serde::Deserialize;

use crate::agent::{Agent, installed};
use crate::protocol::Mode;
use crate::rpc::Error;
use crate::util::{env, home_dir, path_str};

/// Grok's kind.
pub const KIND: &str = "grok";

/// The mode in which rush allows every ask itself.
const YOLO: &str = "yolo";

/// Grok's own models, newest first: what each is, and its prices in US
/// dollars per million tokens (input, cached input, output).
/// From docs.x.ai, January 2027, which doubles them for a prompt of 200,000
/// tokens or more.
const MODELS: [(&str, &str, [f64; 3]); 3] = [
    (
        "grok-4.7",
        "the most capable Grok, for complex coding and knowledge work",
        [2.0, 0.5, 6.0],
    ),
    ("grok-4.6", "the one before Grok 4.7", [2.0, 0.5, 6.0]),
    ("grok-4.5", "an older Grok", [2.0, 0.3, 6.0]),
];

/// The context the CLI gives each of its own models.
const WINDOW: i64 = 256_000;

/// Grok CLI: what ACP gives it, and Grok's account, models and prices.
#[derive(Clone)]
pub struct Grok {
    pub agent: Agent,
}

impl Default for Grok {
    fn default() -> Self {
        Grok::new()
    }
}

impl Grok {
    pub fn new() -> Grok {
        let flags = [
            ("-p", "prompt"),
            ("--single", "prompt"),
            ("-m", "model"),
            ("--model", "model"),
            ("--cwd", "cwd"),
            ("--output-format", "=text"),
        ];
        Grok {
            agent: Agent {
                id: Kind::from(KIND),
                title: "Grok".into(),
                company: "xAI".into(),
                command: "grok".into(),
                args: vec!["agent".into(), "stdio".into()],
                home: ".grok".into(),
                once: r#"grok -p "<task>""#.into(),
                model: "-m".into(),
                flags: flags
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
                creds: vec![account::CREDS_FILE.into()],
                keys: vec![account::KEY_ENV.into()],
                sign_in: "run grok login, or set XAI_API_KEY".into(),
                approves: Some(Mode {
                    id: YOLO.into(),
                    name: "Always approve".into(),
                    description: "approves everything; never asks.".into(),
                }),
                publ: Published {
                    update: vec!["update".into()],
                    ..Published::default()
                },
                ..Agent::default()
            },
        }
    }

    /// p's folder, or Grok's home when p has none.
    fn dir(p: &Profile) -> String {
        if p.dir.is_empty() {
            grok_home()
        } else {
            p.dir.clone()
        }
    }

    /// The CLI, run on p's folder.
    fn command(&self, p: &Profile) -> adapter::Result<Command> {
        let bin = adapter::global().path(KIND);
        if bin.is_empty() {
            return Err(Box::new(Error::other("Grok CLI is not installed")));
        }
        let mut cmd = Command::new(bin);
        cmd.env("GROK_HOME", Grok::dir(p));
        Ok(cmd)
    }
}

/// GROK_HOME, else the home folder's .grok.
pub fn grok_home() -> String {
    let h = env("GROK_HOME");
    if !h.is_empty() {
        return h;
    }
    path_str(&Path::new(&home_dir()).join(".grok"))
}

/// The prices of model, or of the model an id with a suffix names:
/// "grok-4.7-low" is Grok 4.7 thinking briefly.
fn prices(model: &str) -> Option<[f64; 3]> {
    MODELS
        .iter()
        .find(|(id, ..)| {
            model
                .strip_prefix(id)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
        })
        .map(|(_, _, p)| *p)
}

impl Adapter for Grok {
    fn kind(&self) -> Kind {
        self.agent.id.clone()
    }
    fn name(&self) -> String {
        self.agent.title.clone()
    }
    fn features(&self) -> Features {
        let y = |n: &str| Support::YES.with(n);
        let mut out = self.agent.all_features();
        for (f, s) in [
            (
                Feature::SignIn,
                y("native terminal login; no account swapping"),
            ),
            (
                Feature::Quota,
                y("the plan's weekly allowance, as grok usage reads it"),
            ),
            (Feature::Pricing, y("xAI's list prices")),
            (Feature::Compact, y("its own /compact")),
            (Feature::Plan, y("its plan mode, approved in rush")),
            (Feature::Effort, y("low to extra high")),
            (Feature::Subagents, y("their steps shown under the call")),
            (
                Feature::Background,
                y("background shells and subagents, ended as Grok says"),
            ),
            (
                Feature::History,
                Support::NO
                    .with("Grok keeps it in a database of its own; a resumed session replays it"),
            ),
        ] {
            out.insert(f, s);
        }
        out
    }
    fn level(&self) -> Level {
        Level::Tested
    }
    fn profiles(&self) -> Vec<Profile> {
        if !installed(&self.agent.id) {
            return Vec::new();
        }
        vec![Profile {
            kind: self.agent.id.clone(),
            name: self.agent.title.clone(),
            dir: grok_home(),
        }]
    }
    rush_core::has!(
        driver: Driver,
        once_reader: OnceReader,
        spawnable: Spawnable,
        key_checker: KeyChecker,
        programmer: Programmer,
        made: Made,
        publisher: Publisher,
        login_hinter: LoginHinter,
        chooser: Chooser,
        model_lister: ModelLister,
        model_namer: ModelNamer,
        default_modeler: DefaultModeler,
        context_windower: ContextWindower,
        pricer: Pricer,
        authenticator: Authenticator,
        account_summary_reader: AccountSummaryReader,
        quota_source: QuotaSource,
    );
}

impl Driver for Grok {
    fn start(&self, mut o: StartOptions, sink: Arc<dyn Sink>) -> adapter::Result<Box<dyn Conn>> {
        if !o.profile.dir.is_empty() {
            o.env.push(format!("GROK_HOME={}", o.profile.dir));
        }
        Ok(Box::new(self.agent.run(o, sink, false)?))
    }
}

impl OnceReader for Grok {
    fn read_once(&self, args: &[String]) -> Option<Once> {
        self.agent.once_of(args)
    }
}

impl Spawnable for Grok {
    fn spawn_command(&self) -> (String, String) {
        (self.agent.once.clone(), self.agent.model.clone())
    }
}

impl Programmer for Grok {
    fn program(&self) -> (String, Vec<String>) {
        (
            self.agent.command.clone(),
            vec![".grok/bin".into(), ".local/bin".into()],
        )
    }
}

impl Made for Grok {
    fn maker(&self) -> String {
        self.agent.company.clone()
    }
}

impl Publisher for Grok {
    fn published(&self) -> Published {
        self.agent.publ.clone()
    }
}

impl LoginHinter for Grok {
    fn login_hint(&self) -> String {
        "run `grok login` in a terminal".into()
    }
}

impl Chooser for Grok {
    // The levels and modes session/new advertises, and rush's own yolo; a
    // running session's list wins.
    fn choices(&self) -> Choices {
        let c = |id: &str, note: &str| Choice {
            id: id.into(),
            note: note.into(),
            context: 0,
        };
        Choices {
            models: own_models(),
            efforts: vec![
                c("low", "thinks briefly; quick for simple tasks."),
                c("medium", "thinks a little longer."),
                c("high", "thinks carefully; Grok's default."),
                c("xhigh", "thinks the longest; not on Grok 4.5."),
            ],
            modes: vec![
                c("default", "asks before tools run."),
                c(
                    "plan",
                    "reads and plans, then asks you to approve the plan.",
                ),
                c("ask", "answers questions; changes nothing."),
                c(YOLO, "approves everything; never asks."),
            ],
        }
    }
}

fn own_models() -> Vec<Choice> {
    MODELS
        .iter()
        .map(|(id, note, _)| Choice {
            id: id.to_string(),
            note: note.to_string(),
            context: WINDOW,
        })
        .collect()
}

impl ModelLister for Grok {
    /// Grok's own models of those the CLI last read for the account. It
    /// offers other companies' too, which rush runs through their own
    /// harnesses. The models rush knows until the CLI has read any.
    fn list_models(&self, p: &Profile) -> Vec<Choice> {
        #[derive(Deserialize, Default)]
        #[serde(default, rename_all = "camelCase")]
        struct M {
            name: String,
            supports_agent: bool,
            context_token_limit: i64,
            client_display_name: String,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Cache {
            models: std::collections::BTreeMap<String, M>,
        }
        let path = Path::new(&Grok::dir(p)).join("agent-host/models_cache.json");
        let cache: Cache = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let out: Vec<Choice> = cache
            .models
            .into_values()
            .filter(|m| m.supports_agent && m.name.starts_with("grok-"))
            .map(|m| Choice {
                note: MODELS
                    .iter()
                    .find(|(id, ..)| *id == m.name)
                    .map_or(m.client_display_name, |(_, note, _)| note.to_string()),
                id: m.name,
                context: m.context_token_limit,
            })
            .collect();
        if out.is_empty() { own_models() } else { out }
    }
}

impl ModelNamer for Grok {
    fn model_name(&self, id: &str) -> String {
        match id.strip_prefix("grok-") {
            Some(v) => format!("Grok {v}"),
            None => id.to_string(),
        }
    }
}

impl DefaultModeler for Grok {
    fn default_model(&self) -> String {
        MODELS[0].0.into()
    }
}

impl ContextWindower for Grok {
    fn context_window(&self, model: &str) -> i64 {
        if prices(model).is_some() { WINDOW } else { 0 }
    }
}

/// What u cost at list price, in dollars; 0 for a model with none. A turn's
/// tokens are those of all its requests, so which of them were long isn't
/// known: each is priced as a short one.
pub(crate) fn cost(model: &str, u: &TokenUsage) -> f64 {
    let [input, cached, output] = prices(model).unwrap_or_default();
    (u.input as f64 * input + u.cache_read as f64 * cached + u.output as f64 * output) / 1e6
}

impl Pricer for Grok {
    fn cost(&self, model: &str, u: &TokenUsage) -> Option<f64> {
        prices(model).map(|_| cost(model, u))
    }
}

impl Authenticator for Grok {
    fn sign_in_command(&self, p: &Profile) -> adapter::Result<Command> {
        let mut cmd = self.command(p)?;
        cmd.arg("login");
        Ok(cmd)
    }
    fn sign_out_command(&self, p: &Profile) -> Option<adapter::Result<Command>> {
        Some(self.command(p).map(|mut cmd| {
            cmd.arg("logout");
            cmd
        }))
    }
}
