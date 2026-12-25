//! Every model rush can run, offered to a session as its own harness's
//! subagent types: what an adapter is handed to register them (OtherAgent)
//! and to answer a call for one (Delegate), and the tiers a model sits in.
//! See docs/native-agents.md.
//!
//! Rust-only: Go's sessions reached other agents through spawn_agent and
//! their shell alone.

use std::collections::BTreeMap;
use std::sync::Arc;

/// One model rush offers a session as one of its harness's own subagent
/// types: by its plain name ("kimi", "astra", "top"), with what it's good
/// for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OtherAgent {
    pub name: String,
    pub description: String,
}

/// A call for one of the OtherAgents, as the harness made it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DelegateCall {
    /// The type named: a model ("kimi") or a tier ("quick long-context").
    pub agent: String,
    /// The task, whole.
    pub prompt: String,
    /// What it's doing, in a few words: its name in rush's lists. "" for
    /// one its prompt names.
    pub task: String,
    /// Return at once; the answer comes as a message when it's done.
    pub background: bool,
    /// The harness's id for the call, so rush draws the run under it.
    pub step: String,
}

/// Runs an OtherAgent for a session: rush starts the model on its own
/// harness as the session's child and gives back its final answer (or,
/// in the background, its id and how its answer will come). It blocks
/// until then; an adapter calls it off its reader thread.
pub trait Delegate: Send + Sync {
    fn run(&self, call: DelegateCall) -> Result<String, String>;

    /// Why the session may not start a subagent of its own harness on
    /// model, for the agent to read: it runs only when the user asks for
    /// it by name (Tier::ByName) and they haven't. None when it may.
    /// Quick: a hook waits on it.
    fn refuses(&self, _model: &str) -> Option<String> {
        None
    }
}

/// A Delegate as StartOptions holds it.
pub type DelegateRef = Arc<dyn Delegate>;

/// How capable and costly a model is, for picking one by the work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tier {
    /// Hard reasoning, design, final review.
    Top,
    /// Most coding.
    #[default]
    Workhorse,
    /// Search, summaries, mechanical edits.
    Quick,
    /// No tier an agent can name, and in none of them: a model that runs
    /// only when the user asks for it by name.
    ByName,
}

impl Tier {
    /// Where Models › Config can put a model, in the order it goes round.
    pub const PLACES: [Tier; 4] = [Tier::Top, Tier::Workhorse, Tier::Quick, Tier::ByName];

    pub const ALL: [Tier; 3] = [Tier::Top, Tier::Workhorse, Tier::Quick];

    /// Its name, as an agent names it.
    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Top => "top",
            Tier::Workhorse => "workhorse",
            Tier::Quick => "quick",
            Tier::ByName => "by-name",
        }
    }

    /// The tier a word names; None for any other word.
    pub fn parse(s: &str) -> Option<Tier> {
        Tier::PLACES
            .into_iter()
            .find(|t| t.as_str().eq_ignore_ascii_case(s.trim()))
    }

    /// What it's for, in a few words.
    pub fn what(self) -> &'static str {
        match self {
            Tier::Top => "hard reasoning, design and final review",
            Tier::Workhorse => "most coding work",
            Tier::Quick => "search, summaries and mechanical edits",
            Tier::ByName => "what the user asks for by name",
        }
    }
}

/// What a model is besides its tier.
pub const LONG_CONTEXT: &str = "long-context";
pub const VISION: &str = "vision";
pub const CHEAP: &str = "cheap";
/// Every trait, in the order they're said.
pub const TRAITS: [&str; 3] = [LONG_CONTEXT, VISION, CHEAP];

/// A model's tier and traits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Placement {
    pub tier: Tier,
    pub traits: Vec<&'static str>,
}

impl Placement {
    pub fn has(&self, t: &str) -> bool {
        self.traits.contains(&t)
    }
}

// The words a model's id is known by, kept beside the model lists rush
// knows: a model added to a harness's list falls into a tier by its family
// name, and a workhorse when its name says nothing. Models › Config can
// move any model to another tier (Config.model_tiers).
const TOP_WORDS: &[&str] = &[
    "opus", "astra", "fable", "mythos", "large", "reasoner", "max", "pro", "ultra",
];
const QUICK_WORDS: &[&str] = &[
    "haiku",
    "luna",
    "flash",
    "mini",
    "nano",
    "small",
    "lite",
    "highspeed",
    "devstral",
    "fast",
    "air",
];
const VISION_WORDS: &[&str] = &[
    "opus", "sonnet", "haiku", "fable", "mythos", "gpt", "gemini", "grok", "vision", "vl",
];
const LONG_WORDS: &[&str] = &["1m", "gemini", "long"];
/// A window this long or longer is long context.
pub const LONG_WINDOW: i64 = 500_000;

/// The tier and traits of model id, whose window (0 when unknown) its
/// lister said; local says it runs on this machine, which costs nothing.
pub fn place(id: &str, context: i64, local: bool) -> Placement {
    let words = id_words(id);
    let any = |list: &[&str]| words.iter().any(|w| list.contains(&w.as_str()));
    let tier = if any(TOP_WORDS) {
        Tier::Top
    } else if any(QUICK_WORDS) || local {
        Tier::Quick
    } else {
        Tier::Workhorse
    };
    let mut traits = Vec::new();
    if context >= LONG_WINDOW || any(LONG_WORDS) {
        traits.push(LONG_CONTEXT);
    }
    if any(VISION_WORDS) {
        traits.push(VISION);
    }
    if local || (tier == Tier::Quick && any(QUICK_WORDS)) {
        traits.push(CHEAP);
    }
    Placement { tier, traits }
}

/// What an agent is told a Tier::ByName model is for, in place of what it
/// does well.
pub const BY_NAME_NOTE: &str = "Only when the user asks for it by name";

/// id without the window it's asked for with: opus for opus[1m].
fn bare(id: &str) -> &str {
    id.split('[').next().unwrap_or(id).trim()
}

/// The name that holds model id back until the user says it, when it runs
/// only then: the entry of tiers (Config.model_tiers) that says so. None
/// for any other model, so for all of them unless the user's config holds
/// one back. An entry for a plain name
/// ("fable") covers the ids of that family ("claude-fable-5-2"); one for
/// the id itself wins over it.
pub fn by_name(tiers: &BTreeMap<String, String>, id: &str) -> Option<String> {
    let b = bare(id).to_lowercase();
    let set = |k: &str| tiers.get(k).and_then(|t| Tier::parse(t));
    if let Some(t) = set(id).or_else(|| set(&b)) {
        return (t == Tier::ByName).then_some(b);
    }
    let words = id_words(&b);
    let (w, t) = words
        .into_iter()
        .filter(|w| w.chars().all(|c| c.is_ascii_lowercase()))
        .find_map(|w| set(&w).map(|t| (w, t)))?;
    (t == Tier::ByName).then_some(w)
}

/// The word a name by_name gave is said by: fable for claude-fable-5-2,
/// astra for gpt-6-astra.
pub fn said_as(name: &str) -> String {
    id_words(bare(name))
        .into_iter()
        .rev()
        .find(|w| w.starts_with(|c: char| c.is_ascii_alphabetic()))
        .unwrap_or_else(|| name.to_string())
}

/// The by-name models text names, as by_name names them, by their word
/// (said_as), each with whether it asks for that model: "no fable" names
/// it and doesn't (asked.rs).
pub fn names_said(tiers: &BTreeMap<String, String>, text: &str) -> Vec<(String, bool)> {
    let said = id_words(text);
    let has = |w: &str| {
        said.iter()
            .any(|s| s == w || s.trim_end_matches(|c: char| c.is_ascii_digit()) == w)
    };
    let mut names: Vec<String> = Vec::new();
    for (k, t) in tiers {
        let k = bare(k).to_lowercase();
        if Tier::parse(t) == Some(Tier::ByName) && !names.contains(&k) {
            names.push(k);
        }
    }
    names
        .into_iter()
        .map(|n| (said_as(&n), n))
        .filter(|(word, _)| has(word))
        .map(|(word, n)| (n, super::asked::asks(text, &word)))
        .collect()
}

/// id's words, lower case: split at anything but letters and digits, and
/// letters apart from digits ("k3" stays whole, "gpt-6-luna" is gpt, 6,
/// luna).
fn id_words(id: &str) -> Vec<String> {
    id.to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// A tier an agent names, with the traits it asks for: "quick",
/// "quick long-context", "top-vision". None when q names no tier first.
pub fn tier_query(q: &str) -> Option<(Tier, Vec<&'static str>)> {
    let q = q.trim().to_lowercase();
    let mut rest = q.as_str();
    let tier = Tier::ALL.into_iter().find(|t| {
        let n = t.as_str();
        match rest.strip_prefix(n) {
            Some(r) if r.is_empty() || r.starts_with([' ', '-', '_', '·', ',']) => {
                rest = r;
                true
            }
            _ => false,
        }
    })?;
    let rest: String = rest
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
        .collect();
    let words: Vec<&str> = rest.split_whitespace().collect();
    let mut traits = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let w = words[i];
        let t = match w {
            "long" => {
                if words.get(i + 1) == Some(&"context") {
                    i += 1;
                }
                Some(LONG_CONTEXT)
            }
            "vision" | "images" | "image" => Some(VISION),
            "cheap" | "cheaper" | "cheapest" => Some(CHEAP),
            _ => None,
        };
        // A word that's no trait makes it no tier: "top secret" names an
        // agent, not the top tier.
        let t = t?;
        if !traits.contains(&t) {
            traits.push(t);
        }
        i += 1;
    }
    Some((tier, traits))
}

/// A tier and traits as a type's name: "top", "quick-long-context".
pub fn tier_name(tier: Tier, traits: &[&str]) -> String {
    let mut n = tier.as_str().to_string();
    for t in traits {
        n.push('-');
        n.push_str(t);
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_fall_into_tiers_by_their_family() {
        for (id, ctx, local, tier, traits) in [
            ("opus", 0, false, Tier::Top, vec![VISION]),
            (
                "claude-opus-5-5[1m]",
                0,
                false,
                Tier::Top,
                vec![LONG_CONTEXT, VISION],
            ),
            ("sonnet", 0, false, Tier::Workhorse, vec![VISION]),
            ("haiku", 0, false, Tier::Quick, vec![VISION, CHEAP]),
            ("gpt-6-astra", 0, false, Tier::Top, vec![VISION]),
            ("gpt-6.2-sol", 0, false, Tier::Workhorse, vec![VISION]),
            ("gpt-6-luna", 0, false, Tier::Quick, vec![VISION, CHEAP]),
            ("kimi-code/k3", 0, false, Tier::Workhorse, vec![]),
            ("kimi-code/k3-256k", 0, false, Tier::Workhorse, vec![]),
            ("glm-5.3", 0, false, Tier::Workhorse, vec![]),
            ("glm-5.3-flash", 0, false, Tier::Quick, vec![CHEAP]),
            ("grok-4.7", 256_000, false, Tier::Workhorse, vec![VISION]),
            ("devstral", 0, false, Tier::Quick, vec![CHEAP]),
            ("mistral-medium-3.5", 0, false, Tier::Workhorse, vec![]),
            ("qwen3-coder:30b", 0, true, Tier::Quick, vec![CHEAP]),
            (
                "some-new-model",
                1_000_000,
                false,
                Tier::Workhorse,
                vec![LONG_CONTEXT],
            ),
        ] {
            let p = place(id, ctx, local);
            assert_eq!((p.tier, p.traits), (tier, traits), "{id}");
        }
    }

    fn tiers(v: &[(&str, &str)]) -> BTreeMap<String, String> {
        v.iter()
            .map(|(k, t)| (k.to_string(), t.to_string()))
            .collect()
    }

    /// A model runs only when asked for by name where the config says so,
    /// by every id it has. With no config, none does.
    #[test]
    fn some_models_run_only_by_name() {
        let held = tiers(&[("fable", "by-name")]);
        let moved = tiers(&[
            ("fable", "top"),
            ("opus", "by-name"),
            ("gpt-6-astra", "by-name"),
            ("claude-opus-5-1", "workhorse"),
        ]);
        for (set, id, want) in [
            (&tiers(&[]), "fable", None),
            (&tiers(&[]), "claude-fable-5-2", None),
            (&tiers(&[]), "gpt-6-astra", None),
            (&held, "fable", Some("fable")),
            (&held, "fable[1m]", Some("fable")),
            (&held, "claude-fable-5-2", Some("fable")),
            (&held, "us.anthropic.claude-fable-5-1-v1:0", Some("fable")),
            (&held, "opus", None),
            (&held, "", None),
            (&moved, "fable", None),
            (&moved, "claude-fable-5-2", None),
            (&moved, "opus[1m]", Some("opus")),
            (&moved, "claude-opus-5-5", Some("opus")),
            (&moved, "claude-opus-5-1", None),
            (&moved, "gpt-6-astra", Some("gpt-6-astra")),
            (&moved, "gpt-6-sol", None),
        ] {
            assert_eq!(by_name(set, id).as_deref(), want, "{id}");
        }
        assert_eq!(Tier::parse("by-name"), Some(Tier::ByName));
        assert_eq!(tier_query("by-name"), None);
    }

    /// A message names a by-name model by its word, whatever is around it,
    /// and asks for it only when it says to use it.
    #[test]
    fn a_message_names_a_model_by_its_word() {
        let held = tiers(&[("fable", "by-name")]);
        let astra = tiers(&[("fable", "by-name"), ("gpt-6-astra", "by-name")]);
        let moved = tiers(&[("fable", "top")]);
        for (set, text, want) in [
            (&tiers(&[]), "have Fable review it", vec![]),
            (&held, "have Fable review it", vec![("fable", true)]),
            (&held, "use claude-fable-5-2.", vec![("fable", true)]),
            (&held, "fable5.2 please", vec![("fable", true)]),
            (&held, "no fable", vec![("fable", false)]),
            (&held, "old fables and affable people", vec![]),
            (&held, "use astra", vec![]),
            (
                &astra,
                "use astra, not Fable",
                vec![("fable", false), ("gpt-6-astra", true)],
            ),
            (&moved, "have Fable review it", vec![]),
        ] {
            let got = names_said(set, text);
            let got: Vec<(&str, bool)> = got.iter().map(|(n, a)| (n.as_str(), *a)).collect();
            assert_eq!(got, want, "{text}");
        }
    }

    #[test]
    fn tiers_are_named_with_or_without_traits() {
        for (q, want) in [
            ("top", Some((Tier::Top, vec![]))),
            ("Quick", Some((Tier::Quick, vec![]))),
            (
                "quick long-context",
                Some((Tier::Quick, vec![LONG_CONTEXT])),
            ),
            (
                "quick-long-context",
                Some((Tier::Quick, vec![LONG_CONTEXT])),
            ),
            (
                "workhorse long context",
                Some((Tier::Workhorse, vec![LONG_CONTEXT])),
            ),
            ("top vision cheap", Some((Tier::Top, vec![VISION, CHEAP]))),
            ("top · vision", Some((Tier::Top, vec![VISION]))),
            ("top secret", None),
            ("topaz", None),
            ("kimi", None),
            ("", None),
        ] {
            assert_eq!(tier_query(q), want, "{q}");
        }
        assert_eq!(
            tier_name(Tier::Quick, &[LONG_CONTEXT]),
            "quick-long-context"
        );
        assert_eq!(
            tier_query(&tier_name(Tier::Top, &[VISION])),
            Some((Tier::Top, vec![VISION]))
        );
    }
}
