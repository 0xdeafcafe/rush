//! The agents a session can hand work to: runners (a provider in the
//! harness it's set to run in, as rush's stand-ins host it), the picks
//! spawn_agent names, the subagent types a Claude Code session runs
//! itself, and the words that tell a session of them.
//!
//! Ported from internal/host/agents.go and agent.go:772-782 (skillRoots).

use std::collections::{BTreeMap, HashSet};

use rush_core::adapter::others::{BY_NAME_NOTE, by_name};
use rush_core::adapter::{AdapterRef, Choice, Registry, Spawnable};
use rush_core::wire::RawJson;
use rush_state::Config as Settings;

use crate::agentmatch::clean_name;
use crate::kind::{installed, sign_in_if_out};

/// An agent a session can hand work to from its shell, as rush's
/// stand-ins host it: a provider in the harness it's set to run in.
#[derive(Clone, Debug, Default)]
pub struct Runner {
    pub k: String,
    pub prov: String,
    /// Its harness's, where Settings signs it in: "Codex".
    pub name: String,
    /// `codex exec "<task>"`, RUSH_AGENT= before one riding another's
    /// harness.
    pub cmd: String,
    /// How a model is picked: "-m", or "VAR=" set before the command.
    pub flag: String,
    pub models: Vec<Choice>,
    /// Signed in, or has its key.
    pub ready: bool,
    /// Its cell of Models › Config (provider id), in its harness.
    pub cell: String,
}

/// The agents a session led by harness leader can hand work to. The
/// leader's own harness runs what its row of Models › Config lets it,
/// on the models it may call there; every other installed provider runs in
/// the harness it's set to run in (its ★), when that harness is on, on the
/// models its cell there allows. One that can't run yet is still one, not
/// ready, so asked for by name it's known and the user told to sign it in.
/// Config is read on each call, so a change in Settings reaches a session
/// already running.
pub fn runners(reg: &Registry, leader: &str) -> Vec<Runner> {
    runners_of(reg, leader, false)
}

/// The agents start_agent can start as sessions of their own: runners,
/// and with them the agents no stand-in hosts from a shell, which rush
/// still runs as a session (Claude Code), with no command. Not in Go,
/// whose start_agent took spawn_agent's list.
pub fn session_runners(reg: &Registry, leader: &str) -> Vec<Runner> {
    runners_of(reg, leader, true)
}

fn runners_of(reg: &Registry, leader: &str, sessions: bool) -> Vec<Runner> {
    let all = installed(reg);
    crate::kind::tell_state(reg); // the routes below read it
    let cfg = rush_state::Store::load().config;
    let mut out = Vec::new();
    for a in all {
        let k = a.kind().as_str().to_string();
        let prov = reg.provider_of(&k);
        if reg.key_only(&k) && !cfg.has_api_key(&prov) {
            continue; // no key to pay with
        }
        let Some(cell) = takes(reg, &cfg, leader, &k, &prov) else {
            continue;
        };
        let base = match a.rider() {
            Some(r) => match reg.get(r.rides().as_str()) {
                Some(b) => b,
                None => continue,
            },
            None => a.clone(),
        };
        let sp = base.spawnable();
        if sp.is_none() && !sessions {
            continue; // no stand-in hosts it
        }
        let mut r = new_runner(reg, &a, &base, sp, &k, &prov);
        if !cell.is_empty() {
            let h = reg.harness_of(&k);
            r.models.retain(|c| cfg.calls(&cell, h.as_str(), &c.id));
        }
        // The native tools, MCP catalogue and shell instructions all take
        // their descriptions from these choices, after the cell's filter.
        if !cfg.model_guides.is_empty() {
            for c in &mut r.models {
                if let Some(g) = cfg.model_guides.get(&guide_key(reg, &prov, &c.id)) {
                    if !g.tags.is_empty() {
                        c.note = format!("User tags: {}", g.tags.join(", "));
                    }
                    if !g.cache.is_empty() {
                        if !c.note.is_empty() {
                            c.note = format!("{}. ", c.note.trim_end_matches('.'));
                        }
                        c.note += &format!("Cache and waits: {}", g.cache);
                    }
                }
            }
        }
        // One run only when the user asks for it says that, and nothing of
        // what it's good at.
        for c in &mut r.models {
            if by_name(&cfg.model_tiers, &c.id).is_some() {
                c.note = BY_NAME_NOTE.into();
            }
        }
        r.cell = cell;
        out.push(r);
    }
    out
}

/// One key across harnesses. Claude Code offers short names where Pi
/// can list the corresponding versioned id. Keep older versions distinct.
pub fn guide_key(reg: &Registry, provider: &str, model: &str) -> String {
    if provider == "claude" && model.starts_with("claude-") {
        let name = reg.model_name(provider, model);
        if let Some(alias) = reg.choices_of(provider).and_then(|choices| {
            choices
                .models
                .into_iter()
                .find(|c| plain_model(&c.id) && reg.model_name(provider, &c.id) == name)
        }) {
            return format!("{provider}/{}", alias.id);
        }
    }
    format!("{provider}/{model}")
}

/// Agent a as a runner: base its harness, sp the stand-in that hosts it
/// (none for one run only as a session), and the models it offers, its
/// own first.
fn new_runner(
    reg: &Registry,
    a: &AdapterRef,
    base: &AdapterRef,
    sp: Option<&dyn Spawnable>,
    k: &str,
    prov: &str,
) -> Runner {
    let mut r = Runner {
        k: k.into(),
        prov: prov.into(),
        name: base.name(),
        ..Runner::default()
    };
    let snap = a.runner_snapshot();
    if let Some(s) = snap {
        (r.models, r.ready) = s.runner_snapshot();
    } else {
        r.ready = signed_in(reg, base) && has_key(reg, a);
    }
    if let Some(sp) = sp {
        (r.cmd, r.flag) = sp.spawn_command();
        if k != base.kind().as_str() {
            r.cmd = format!("RUSH_AGENT={k} {}", r.cmd);
        }
    }
    if snap.is_none() {
        r.models = reg.choices_of(k).map(|c| c.models).unwrap_or_default();
    }
    // Its own models first: one riding another harness (Ollama in Codex)
    // has other models than that harness's account offers.
    let lister = if a.model_lister().is_some() { a } else { base };
    if let Some(ml) = lister.model_lister()
        && snap.is_none()
        && r.models.is_empty()
        && let Some(p) = reg.profiles_of(lister).first()
    {
        r.models = ml.list_models(p);
    }
    if r.models.is_empty() {
        r.models = local_models(reg, prov)
            .into_iter()
            .map(|id| Choice {
                id,
                ..Choice::default()
            })
            .collect();
    }
    r
}

/// Whether a session led by leader hands work to agent k, and the Config
/// cell (provider id) it runs as. In the leader's own harness, that's the
/// leader's row; a provider the leader's row runs is run only there. Any
/// other provider runs in the harness it's set to run in, its key in its
/// own, when that harness is on.
pub fn takes(reg: &Registry, cfg: &Settings, leader: &str, k: &str, prov: &str) -> Option<String> {
    let h = reg.harness_of(k);
    if !leader.is_empty() && h.as_str() == leader {
        let cell = leader_cell(reg, cfg, leader, k, prov);
        if !cell.is_empty() || k == leader {
            return (!cell.is_empty()).then_some(cell);
        }
        // Another provider riding the leader's harness on its own
        // endpoint (GLM in Claude Code) that the leader's row doesn't run:
        // offered as any other provider is, where it's set to run, since
        // the leader's own subagents can't reach its endpoint (Rust-only).
    } else if !leader.is_empty() && leader_runs(reg, cfg, leader, prov) {
        return None;
    }
    if !cfg.harness_on(h.as_str()) {
        return None;
    }
    if reg
        .kind_for(prov, &cfg.harness_for(prov))
        .is_some_and(|w| w.as_str() == k)
    {
        return Some(prov.to_string());
    }
    if reg.split(prov) {
        let key = rush_core::adapter::key_of(prov);
        if reg
            .kind_for(prov, &cfg.harness_for(&key))
            .is_some_and(|w| w.as_str() == k)
        {
            return Some(key);
        }
    }
    None
}

/// The plan and key ids of provider prov.
fn ids_of(reg: &Registry, prov: &str) -> Vec<String> {
    let mut ids = vec![prov.to_string()];
    if reg.split(prov) {
        ids.push(rush_core::adapter::key_of(prov));
    }
    ids
}

/// Whether leader's row of Config runs provider prov, by its plan or its
/// key, in leader itself.
fn leader_runs(reg: &Registry, cfg: &Settings, leader: &str, prov: &str) -> bool {
    ids_of(reg, prov).iter().any(|id| {
        let (ck, _, _) = reg.compat(id, leader);
        !ck.is_empty() && cfg.cell_on(id, leader)
    })
}

/// The provider id agent k runs as in leader's row of Config, when it's
/// that harness's and the cell is on: its plan, else its key; "" when the
/// leader may not run it.
pub fn leader_cell(reg: &Registry, cfg: &Settings, leader: &str, k: &str, prov: &str) -> String {
    if reg.harness_of(k).as_str() != leader {
        return String::new();
    }
    for id in ids_of(reg, prov) {
        let (ck, _, _) = reg.compat(&id, leader);
        if ck.as_str() == k && cfg.cell_on(&id, leader) {
            return id;
        }
    }
    String::new()
}

/// Tells a session which agents it can start from its shell, for a harness
/// that takes no MCP tools (Pi): the rest have spawn_agent. "" when
/// there's none to tell of. leader is the harness leading it.
pub fn agents_prompt(reg: &Registry, leader: &str) -> String {
    let lines: Vec<String> = runners(reg, leader)
        .iter()
        .map(|r| runner_line(reg, r))
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "You can hand work to other agents by running them from your shell; rush hosts each one, signed in, and shows it to the user as your subagent, and its output comes back as the program's own:\n{}\nWhen the user asks for one by name (\"an ollama lane\"), run that line as given; a model named on its own, or by part of its name, is the line whose list has it, run with that model. Pick one by what the work needs: a cheaper or local model for routine work, another provider for a second opinion. Treat them as you treat your own subagent types: if one fails to start, use another and tell the user; never debug its sign-in or setup.",
        lines.join("\n")
    )
}

/// One runner's line of agents_prompt. Whether it's signed in isn't
/// said: the prompt is cached word for word, and sign-ins come and go
/// between starts; a run of one that isn't says so itself.
fn runner_line(reg: &Registry, r: &Runner) -> String {
    let ids: Vec<String> = r
        .models
        .iter()
        .map(|c| {
            if c.note.is_empty() {
                return c.id.clone();
            }
            // What it's for, so "a cheap one" finds one.
            let mut ch = c.note.chars();
            let first = ch
                .next()
                .map(|f| f.to_lowercase().to_string())
                .unwrap_or_default();
            let rest = ch.as_str();
            format!(
                "{} ({first}{})",
                c.id,
                rest.strip_suffix('.').unwrap_or(rest)
            )
        })
        .collect();
    let what = if !ids.is_empty() {
        format!("one of {}", ids.join(", "))
    } else if r.prov == "ollama" {
        "<a model from `ollama list`>".to_string()
    } else {
        "<model>".to_string()
    };
    let mut pick = format!(", {} {what}", r.flag);
    if r.flag.ends_with('=') {
        // A variable, set before the command.
        pick = format!(", {}<model> before it", r.flag);
        if what != "<model>" {
            pick += &format!(", {what}");
        }
    }
    format!(
        "- {}: {}'s models in {}, `{}`{pick}",
        r.prov,
        reg.provider_label(&r.prov),
        reg.harness_label(&r.k),
        r.cmd
    )
}

/// Tells a session that has rush's tools how to reach other agents.
pub const TOOLS_NOTE: &str = "An agent or model the user names (\"have <name> do it\", \"use <name> for that\", \"a codex lane\"), of any provider, is one rush's spawn_agent tool starts: start it with that tool, in the background when you have other work meanwhile, not from your shell. An agent the user wants as a session of its own in the list, not your subagent (\"start a new session to…\"), is started with rush's start_agent tool.";

/// Tells a session with agent_defs how to reach them, and the rest.
pub const AGENTS_NOTE: &str = "An agent or model the user names (\"have <name> do it\", \"use <name> for that\") is one of your subagent types, started with the Agent tool; any other, such as another provider's model (Codex's astra or sol, Kimi, GLM), is started with rush's spawn_agent tool, which finds it by its model or harness name too; never by message or from your shell. An agent the user wants as a session of its own in the list, not your subagent (\"start a new session to…\"), is started with rush's start_agent tool.";

/// Claude Code's native subagents have their own cache. A child rush
/// hosts runs a new main conversation instead. Use the hook's precedence.
pub fn claude_sub_cache(choice: &str, env: &[String]) -> &'static str {
    let ttl = rush_gate::host::subagent_ttl(&|key| {
        if key == "CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL" && matches!(choice, "5m" | "1h") {
            return Some(choice.into());
        }
        env.iter()
            .rev()
            .filter_map(|e| e.split_once('='))
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.to_string())
            .or_else(|| std::env::var(key).ok())
    });
    if ttl == rush_core::subcache::LONG {
        "1h"
    } else {
        "5m"
    }
}

/// Shared even by harnesses without native subagent tools.
pub fn delegation_prompt(claude_cache: &str) -> String {
    format!(
        "When delegating, give each subagent one job in one area of the code: what done looks like, where to look, the rules that apply, how to check it and what to send back. When it reports, it's finished: start a fresh one with a short brief for the next job rather than sending it on, as every message re-sends all it has read; follow up only on the same work, while its context is under about 100k tokens. Run only as many at once as have separate work, on files that don't overlap. Name each by its work in 3 to 6 words. Match the model to the job, whoever makes it: a quick one to search, extract and make mechanical edits, a workhorse for most code, a top one for hard design and judgement, and another maker's to review what yours wrote. Another maker's model starts with nothing but your prompt. Match the user's tags to the task unless they named a model. Read what comes back as a claim to check, not a fact. Give subagents work they can finish without waiting. Keep long waits and CI with the lead using background completion notifications. Don't spawn an agent just to wait or poll. Claude Code typically caches the main conversation for 1h and native subagents for {claude_cache}. A child hosted by rush has its own main conversation. Treat unknown cache windows as short."
    )
}

/// Carry the user's note into the worker's own prompt as well as its
/// description in the lead's catalogue.
pub(crate) fn append_cache_note(
    prompt: &mut String,
    cfg: &Settings,
    reg: &Registry,
    provider: &str,
    model: &str,
) {
    if !cfg.model_guides.is_empty()
        && let Some(g) = cfg.model_guides.get(&guide_key(reg, provider, model))
        && !g.cache.is_empty()
    {
        prompt.push_str(&format!(
            " User advice for {model} on caching and waits: {}",
            g.cache
        ));
    }
}

/// A subagent's that does the work itself.
pub const WORK_PROMPT: &str = "Do the task you're given, fully and carefully, then report what you did and what you found: short, with the details the one who asked needs to carry on.";

/// An agent a session can start: a runner on one of its models, by the
/// name the session calls it.
#[derive(Clone, Debug, Default)]
pub struct Pick {
    pub name: String,
    pub desc: String,
    pub r: Runner,
    /// "" for its own default.
    pub model: String,
}

/// The agents a session led by harness leader can start, each named once;
/// with no leader, every provider's.
pub fn picks(reg: &Registry, leader: &str) -> Vec<Pick> {
    picks_of(&runners(reg, leader))
}

/// The agents start_agent can start, each named once: picks, and the
/// agents run only as sessions (session_runners).
pub fn session_picks(reg: &Registry, leader: &str) -> Vec<Pick> {
    picks_of(&session_runners(reg, leader))
}

/// The agents of all (session_picks) that spawn_agent's list (picks)
/// hasn't, a line each as catalogue_of writes them, for start_agent's
/// description; "" when there are none.
pub fn start_catalogue_of(reg: &Registry, all: Vec<Pick>, spawned: &[Pick]) -> String {
    let kinds: HashSet<&str> = spawned.iter().map(|p| p.r.k.as_str()).collect();
    let rest: Vec<Pick> = all
        .into_iter()
        .filter(|p| !kinds.contains(p.r.k.as_str()))
        .collect();
    catalogue_of(reg, rest, &|_| false)
}

/// picks of the runners rs.
pub fn picks_of(rs: &[Runner]) -> Vec<Pick> {
    let mut out = Vec::new();
    let mut taken = HashSet::new();
    for r in rs {
        let default = [Choice::default()];
        let models: &[Choice] = if r.models.is_empty() {
            &default // its own default
        } else {
            &r.models
        };
        for (i, c) in models.iter().enumerate() {
            let mut name = def_name(r, &c.id, &taken);
            // A first model with no short name of its own goes by its
            // provider's: kimi, glm, not kimi-code-k3 (Rust-only).
            let prov = clean_name(&r.prov);
            if i == 0
                && !c.id.is_empty()
                && !plain_model(&name)
                && plain_model(&prov)
                && !taken.contains(&prov)
            {
                name = prov;
            }
            taken.insert(name.clone());
            let note = if c.note.is_empty() {
                "A capable general agent"
            } else {
                &c.note
            };
            let desc = format!("{}.", note.strip_suffix('.').unwrap_or(note));
            let mut ch = desc.chars();
            let desc = match ch.next() {
                Some(f) => f.to_uppercase().collect::<String>() + ch.as_str(),
                None => desc,
            };
            out.push(Pick {
                name,
                desc,
                r: r.clone(),
                model: c.id.clone(),
            });
        }
    }
    out
}

/// The subagent types (--agents) a Claude Code session of kind session
/// runs itself: its own models, by name. Every other agent is
/// spawn_agent's.
pub fn agent_defs(
    reg: &Registry,
    session: &str,
    settings: &Settings,
    cache: &str,
) -> BTreeMap<String, RawJson> {
    let mut defs = BTreeMap::new();
    for p in picks(reg, reg.harness_of(session).as_str()) {
        if !own_def(&p, session) {
            continue;
        }
        let mut prompt = format!(
            "{WORK_PROMPT} Your native subagent prompt cache is typically {cache}. Hand pending checks back to the lead with their IDs unless asked to see them through."
        );
        append_cache_note(&mut prompt, settings, reg, &p.r.prov, &p.model);
        let v = serde_json::json!({"description": p.desc, "model": p.model, "prompt": prompt});
        if let Ok(b) = RawJson::new(&v.to_string()) {
            defs.insert(p.name, b);
        }
    }
    defs
}

/// Whether p is one of session's own subagent types. Not whether it's
/// signed in: the session runs them on its own sign-in, and the list is
/// part of the prompt its provider caches word for word.
pub(crate) fn own_def(p: &Pick, session: &str) -> bool {
    p.r.k == session && p.r.prov == session && plain_model(&p.model)
}

/// The agents spawn_agent can start, a line each, for its description:
/// own (the session's own subagent types) named apart. Whether each is
/// signed in isn't said: the description is cached word for word, and
/// spawn_agent says so of one that isn't when it's asked for it.
pub fn catalogue_of(reg: &Registry, picks: Vec<Pick>, own: &dyn Fn(&Pick) -> bool) -> String {
    let mut lines = Vec::new();
    let mut owned = Vec::new();
    for p in picks {
        if own(&p) {
            owned.push(p.name);
            continue;
        }
        let mut line = format!("- {}", p.name);
        if !p.model.is_empty() && p.model != p.name {
            line += &format!(" ({})", p.model);
        }
        line += &format!(
            ": {} {} in {}.",
            p.desc,
            reg.provider_label(&p.r.prov),
            reg.harness_label(&p.r.k)
        );
        lines.push(line);
    }
    if !owned.is_empty() {
        lines.push(format!(
            "Your own models ({}) aren't listed: they're your subagent types, for your Agent tool.",
            owned.join(", ")
        ));
    }
    lines.join("\n")
}

/// What an agent on model is called: the model's own short name (astra for
/// gpt-6-astra) when that's free, else its whole id, else the agent's with
/// it; the agent's own for its default.
pub fn def_name(r: &Runner, model: &str, taken: &HashSet<String>) -> String {
    let tries: Vec<String> = if model.is_empty() {
        vec![clean_name(&r.k)]
    } else {
        let short = &model[model.rfind('-').map_or(0, |i| i + 1)..];
        let mut t = vec![clean_name(model), clean_name(&format!("{}-{model}", r.k))];
        if plain_model(short) && short.len() >= 3 {
            t.insert(0, short.to_string());
        }
        t
    };
    for n in &tries {
        if !n.is_empty() && !taken.contains(n) {
            return n.clone();
        }
    }
    tries.last().cloned().unwrap_or_default()
}

/// Whether id is letters alone: a name, not a version.
pub fn plain_model(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_lowercase())
}

/// Whether a's first profile can run now, rush signing it in with the
/// sign-in it keeps when it's out.
fn signed_in(reg: &Registry, a: &AdapterRef) -> bool {
    match reg.profiles_of(a).first() {
        None => true,
        Some(p) => sign_in_if_out(reg, a.kind().as_str(), p).is_ok(),
    }
}

/// Whether a finds the key its own program keeps, when it runs on one.
fn has_key(reg: &Registry, a: &AdapterRef) -> bool {
    let Some(kc) = a.key_checker() else {
        return true;
    };
    match reg.profiles_of(a).first() {
        None => true,
        Some(p) => kc.check_key(p).is_ok(),
    }
}

/// The models provider prov has on this machine, as its own agent's
/// Summarizer lists them (Ollama's), else none.
fn local_models(reg: &Registry, prov: &str) -> Vec<String> {
    reg.get(prov)
        .and_then(|a| a.summarizer().and_then(|s| s.summary_models().ok()))
        .unwrap_or_default()
}

/// The folders of skills the first installed agent that shares its own
/// has in cwd (Claude Code's), for an agent that doesn't read them itself.
pub fn skill_roots(reg: &Registry, cwd: &str) -> Vec<String> {
    for a in installed(reg) {
        if let Some(sr) = a.skill_rooter() {
            let ps = reg.profiles_of(&a);
            return ps
                .first()
                .map(|p| sr.skill_roots(p, cwd))
                .unwrap_or_default();
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(k: &str, models: &[(&str, &str)], ready: bool) -> Runner {
        Runner {
            k: k.into(),
            prov: k.into(),
            name: k.into(),
            cmd: format!("{k} exec \"<task>\""),
            flag: "-m".into(),
            models: models
                .iter()
                .map(|(id, note)| Choice {
                    id: (*id).into(),
                    note: (*note).into(),
                    ..Default::default()
                })
                .collect(),
            ready,
            ..Default::default()
        }
    }

    #[test]
    fn def_names_short_then_whole() {
        let codex = r("codex", &[], true);
        let mut taken = HashSet::new();
        let a = def_name(&codex, "gpt-6-astra", &taken);
        assert_eq!(a, "astra");
        taken.insert(a);
        // Taken: the whole id.
        assert_eq!(def_name(&codex, "gpt-7-astra", &taken), "gpt-7-astra");
        // A version isn't a name.
        assert_eq!(def_name(&codex, "gpt-6.1", &taken), "gpt-6-1");
        assert_eq!(def_name(&codex, "", &taken), "codex");
    }

    #[test]
    fn picks_describe_each_model() {
        let ps = picks_of(&[
            r(
                "claude",
                &[("opus", "the deepest thinker."), ("haiku", "")],
                true,
            ),
            r("codex", &[], false),
        ]);
        let got: Vec<(&str, &str, &str)> = ps
            .iter()
            .map(|p| (p.name.as_str(), p.model.as_str(), p.desc.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("opus", "opus", "The deepest thinker."),
                ("haiku", "haiku", "A capable general agent."),
                ("codex", "", "A capable general agent."),
            ]
        );
        assert!(own_def(&ps[0], "claude") && !own_def(&ps[2], "codex"));
    }

    /// start_agent lists the agents spawn_agent's list leaves out (Claude
    /// Code, run only as a session), and only those.
    #[test]
    fn start_catalogue_adds_session_agents() {
        let reg = Registry::new();
        let claude = r("claude", &[("opus", "The deepest thinker.")], true);
        let codex = r("codex", &[("gpt-6-astra", "")], true);
        let all = picks_of(&[codex.clone(), claude]);
        let spawned = picks_of(&[codex]);
        let got = start_catalogue_of(&reg, all, &spawned);
        assert!(got.starts_with("- opus: The deepest thinker."), "{got}");
        assert!(!got.contains("astra"), "{got}");
        assert_eq!(start_catalogue_of(&reg, spawned.clone(), &spawned), "");
    }

    /// What goes into a cached prompt or tool list is the same word for
    /// word however sign-ins stand when it's built: each part built twice,
    /// once with every agent signed in and once with none.
    #[test]
    fn cached_parts_ignore_sign_ins() {
        let reg = Registry::new();
        let runners = |ready: bool| {
            vec![
                r(
                    "claude",
                    &[("opus", "The deepest thinker."), ("haiku", "")],
                    ready,
                ),
                r(
                    "codex",
                    &[("gpt-6-astra", "Frontier."), ("gpt-6-sol", "")],
                    ready,
                ),
                r("ollama", &[], ready),
            ]
        };
        let lines = |ready: bool| -> Vec<String> {
            runners(ready)
                .iter()
                .map(|x| runner_line(&reg, x))
                .collect()
        };
        assert_eq!(lines(true), lines(false), "runner lines");
        let own = |p: &Pick| own_def(p, "claude");
        let cat = |ready: bool| catalogue_of(&reg, picks_of(&runners(ready)), &own);
        assert_eq!(cat(true), cat(false), "spawn_agent's catalogue");
        assert!(!cat(false).contains("Not available"), "{}", cat(false));
        let defs = |ready: bool| -> Vec<String> {
            picks_of(&runners(ready))
                .into_iter()
                .filter(|p| own_def(p, "claude"))
                .map(|p| p.name)
                .collect()
        };
        assert_eq!(defs(true), defs(false), "the session's own subagent types");
        assert_eq!(defs(false), ["opus", "haiku"]);
    }

    #[test]
    fn runner_lines_say_how_to_run_it() {
        let reg = Registry::new();
        let mut v = r("vibe", &[("devstral", "Fast and cheap.")], false);
        v.flag = "VIBE_MODEL=".into();
        let l = runner_line(&reg, &v);
        assert!(
            l.ends_with(", VIBE_MODEL=<model> before it, one of devstral (fast and cheap)"),
            "{l}"
        );
        let o = r("ollama", &[], true);
        assert!(
            runner_line(&reg, &o)
                .ends_with("`ollama exec \"<task>\"`, -m <a model from `ollama list`>"),
            "{}",
            runner_line(&reg, &o)
        );
    }

    /// A Claude Code session on a fresh config is told its own models as
    /// its subagent types (agent_defs), as Go's was: with none, a model
    /// the user names by its kind (a Haiku subagent) falls back to
    /// general-purpose.
    #[test]
    fn a_claude_session_on_a_fresh_config_has_its_own_models() {
        use std::os::unix::fs::PermissionsExt;
        let _home = crate::testing::Home::new();
        let bin = rush_testenv::root().join("bin").join("claude");
        std::fs::write(&bin, "#!/bin/sh\necho 2.1.0\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let reg = Registry::new();
        reg.register(rush_claude::Claude::at(rush_claude::Account::home()));
        let defs = agent_defs(&reg, "claude", &rush_state::Store::load().config, "5m");
        let names: Vec<&str> = defs.keys().map(String::as_str).collect();
        assert_eq!(names, ["fable", "haiku", "opus", "sonnet"]);
        // Fable is described as Claude Code does. Held back, it's there for
        // when the user names it, and says no more.
        let what = |settings: &str, name: &str| -> String {
            std::fs::write(_home.path().join("config.json"), settings).unwrap();
            let defs = agent_defs(&reg, "claude", &rush_state::Store::load().config, "5m");
            let v: serde_json::Value = serde_json::from_str(defs[name].get()).unwrap();
            v["description"].as_str().unwrap().to_string()
        };
        let by_name = "Only when the user asks for it by name.";
        assert!(what("{}", "fable").contains("most capable model"));
        let held = r#"{"modelTiers":{"fable":"by-name"}}"#;
        assert_eq!(what(held, "fable"), by_name);
        let tagged =
            r#"{"modelTiers":{"fable":"by-name"},"modelGuides":{"claude/fable":{"tags":["UI"]}}}"#;
        assert_eq!(what(tagged, "fable"), by_name);
        let moved = r#"{"modelTiers":{"fable":"top","opus":"by-name"}}"#;
        assert!(what(moved, "fable").contains("most capable model"));
        assert_eq!(what(moved, "opus"), by_name);
        for (settings, says) in [("{}", false), (held, true)] {
            std::fs::write(_home.path().join("config.json"), settings).unwrap();
            let shell = agents_prompt(&reg, "pi");
            assert_eq!(
                shell.contains("fable (only when the user asks for it by name)"),
                says,
                "{shell}"
            );
        }
    }

    #[test]
    fn cache_guidance_follows_the_hook_and_explicit_settings() {
        for (choice, env, expected) in [
            ("", "ENABLE_PROMPT_CACHING_1H=0", "5m"),
            ("", "ENABLE_PROMPT_CACHING_1H=1", "1h"),
            ("5m", "CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL=1h", "5m"),
            ("1h", "CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL=5m", "1h"),
        ] {
            let ttl = claude_sub_cache(
                choice,
                &["CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL=".into(), env.into()],
            );
            assert_eq!(ttl, expected);
            let note = delegation_prompt(ttl);
            assert!(note.contains(&format!("native subagents for {expected}")));
            assert!(note.contains("long waits and CI with the lead"));
        }
    }

    /// GLM's Coding Plan in Claude Code runs on GLM's endpoint, which a
    /// Claude Code session's own subagents can't reach: it's offered to a
    /// Claude Code session as to any other, by GLM's models' names, when
    /// its key is kept, though GLM is set to run in ZCode (not here).
    #[test]
    fn glm_in_claude_code_is_offered_to_every_harness() {
        use std::os::unix::fs::PermissionsExt;
        let home = crate::testing::Home::new();
        let bin = rush_testenv::root().join("bin").join("claude");
        std::fs::write(&bin, "#!/bin/sh\necho 2.1.0\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(home.path().join("config.json"), r#"{"apiKeys":["glm"],"modelGuides":{"glm/glm-5.3":{"tags":["UI","3D art"],"cache":"avoid long waits"},"claude/sonnet":{"tags":["routine code"],"cache":"return CI to lead"}}}"#).unwrap();
        let reg = Registry::new();
        reg.register(rush_claude::Claude::at(rush_claude::Account::home()));
        reg.register(rush_acp::glm::Glm::new());
        rush_providers::register(&reg);
        assert_eq!(
            guide_key(&reg, "claude", "claude-sonnet-5-5"),
            "claude/sonnet"
        );
        assert_eq!(
            guide_key(&reg, "claude", "claude-sonnet-5"),
            "claude/claude-sonnet-5"
        );
        let defs = agent_defs(&reg, "claude", &rush_state::Store::load().config, "5m");
        assert!(defs["sonnet"].get().contains("User tags: routine code"));
        let def: serde_json::Value = serde_json::from_str(defs["sonnet"].get()).unwrap();
        let prompt = def["prompt"].as_str().unwrap();
        assert!(prompt.contains("typically 5m") && prompt.contains("return CI to lead"));
        assert!(!defs["opus"].get().contains("routine code"));
        for leader in ["claude", "codex", "kimi", "pi"] {
            let offers = crate::native::offers(&reg, leader);
            let description = "User tags: UI, 3D art. Cache and waits: avoid long waits";
            let types = crate::native::others_of(&offers);
            assert!(
                types
                    .iter()
                    .any(|a| a.name == "glm" && a.description.contains(description))
            );
            assert!(crate::native::catalogue(&offers).contains(description));
            assert!(agents_prompt(&reg, leader).contains("user tags: UI, 3D art"));
            let ps = picks(&reg, leader);
            let glm: Vec<(&str, &str)> = ps
                .iter()
                .filter(|p| p.r.prov == "glm")
                .map(|p| (p.name.as_str(), p.model.as_str()))
                .collect();
            assert_eq!(
                glm,
                [("glm", "glm-5.3"), ("flash", "glm-5.3-flash")],
                "{leader}"
            );
            for (q, model) in [
                ("glm", "glm-5.3"),
                ("glm-5.3", "glm-5.3"),
                ("glm 5.3 flash", "glm-5.3-flash"),
            ] {
                let (p, m) = crate::agentmatch::find(&reg, &ps, q, "")
                    .unwrap_or_else(|| panic!("{leader}: {q} in {ps:?}"));
                assert_eq!(
                    (p.r.k.as_str(), p.model.as_str(), m.as_str()),
                    ("glm-claude", model, ""),
                    "{leader}: {q}"
                );
            }
        }
        // As Claude Code's own subagent types it's rush's to answer, not
        // one of the session's own.
        let names: Vec<String> = crate::native::others_of(&crate::native::offers(&reg, "claude"))
            .into_iter()
            .map(|o| o.name)
            .collect();
        assert!(names.iter().any(|n| n == "glm"), "{names:?}");
        assert!(!names.iter().any(|n| n == "opus"), "{names:?}");
    }
}
