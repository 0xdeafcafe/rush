//! Models that run only when the user asks for them by name (Tier::ByName:
//! those Config.model_tiers holds back; none unless it does). A host keeps which of
//! them its user's newest message named (Config.asked_models), and every
//! way an agent starts another on a model it names is refused unless that
//! one did. An ask lasts through its turn and the ones the agent takes up
//! on its own after it, to the user's next message. The ways: rush's spawn_agent and start_agent, Codex's run_agent, Claude Code's
//! Agent tool, and the shell stand-ins. See docs/native-agents.md.
//!
//! Rust-only.

use rush_core::adapter::others::{by_name, said_as};

use crate::client::read_config;
use crate::wire::Config;

/// How far up a session's parents a user's word is looked for.
const PARENTS: usize = 16;

/// Whether the user wrote c's first message: not another agent handing it
/// a task, nor a predecessor its baton.
pub fn users_prompt(c: &Config) -> bool {
    c.prompt_exchange.is_none()
        && !c.meta.contains_key("startedFrom")
        && !c.meta.contains_key("predecessor")
        && parent(c).is_none()
}

/// The session c is a subagent of.
fn parent(c: &Config) -> Option<&str> {
    c.meta
        .get("spawnedBy")
        .map(String::as_str)
        .filter(|p| !p.is_empty() && *p != "shell")
}

/// Whether the user's newest message named the model held back as name, in
/// session id or in one it works for.
fn asked(id: &str, name: &str) -> bool {
    let mut id = id.to_string();
    for _ in 0..PARENTS {
        let Ok(c) = read_config(&id) else {
            return false;
        };
        if c.asked_models.iter().any(|a| a == name) {
            return true;
        }
        match parent(&c) {
            Some(p) => id = p.to_string(),
            None => return false,
        }
    }
    false
}

/// Why session id may not start an agent on model, for the agent to read;
/// None when it may.
pub fn refusal(id: &str, model: &str) -> Option<String> {
    if model.is_empty() {
        return None;
    }
    let tiers = rush_state::Store::load().config.model_tiers;
    let name = by_name(&tiers, model)?;
    if asked(id, &name) {
        return None;
    }
    let say = said_as(&name);
    let other = if by_name(&tiers, "opus").is_some() {
        "Name another model"
    } else {
        "Use opus"
    };
    Some(format!(
        "Not started: {model} runs only when the user asks for it by name, and their latest message to this session doesn't plainly ask for it. An earlier ask doesn't count, nor does a message that turns {say} down, complains about it or only mentions it. {other}, or leave the model out to run on your own. If they do want it, or asked somewhere this session can't tell it was them (a hook, a channel, another agent's message), ask them to say \"use {say}\" in a message to this session or in answer to a question of yours, then try again."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::dir;
    use crate::testing::Home;

    fn session(id: &str, rest: &str) {
        std::fs::create_dir_all(dir(id)).unwrap();
        std::fs::write(
            dir(id).join("config.json"),
            format!(r#"{{"id":"{id}"{rest}}}"#),
        )
        .unwrap();
    }

    #[test]
    fn refused_until_the_user_names_it() {
        let home = Home::new();
        session("plain001", "");
        // With no config, nothing is held back.
        for model in ["fable", "claude-fable-5-2", "opus", "gpt-6-astra"] {
            assert_eq!(refusal("plain001", model), None, "{model}");
        }
        std::fs::write(
            home.path().join("config.json"),
            r#"{"modelTiers":{"fable":"by-name"}}"#,
        )
        .unwrap();
        session("asked001", r#","askedModels":["fable"]"#);
        session("child001", r#","meta":{"spawnedBy":"asked001"}"#);
        session("child002", r#","meta":{"spawnedBy":"plain001"}"#);
        session("shell001", r#","meta":{"spawnedBy":"shell"}"#);
        for (id, model, refused) in [
            ("plain001", "fable", true),
            ("plain001", "claude-fable-5-2", true),
            ("plain001", "opus", false),
            ("plain001", "", false),
            ("asked001", "fable", false),
            ("asked001", "claude-fable-5-2", false),
            ("child001", "fable", false),
            ("child002", "fable", true),
            ("shell001", "fable", true),
            ("nobody01", "fable", true),
        ] {
            assert_eq!(refusal(id, model).is_some(), refused, "{id} {model}");
        }
        let why = refusal("plain001", "fable").unwrap();
        assert!(
            why.contains("Use opus")
                && why.contains("doesn't plainly ask for it")
                && why.contains(r#"say "use fable" in a message to this session"#)
                // Sessions run for someone with no such page.
                && !why.contains("Settings"),
            "{why}"
        );
        // Settings lets Fable go and holds another back.
        std::fs::write(
            home.path().join("config.json"),
            r#"{"modelTiers":{"fable":"top","opus":"by-name"}}"#,
        )
        .unwrap();
        assert_eq!(refusal("plain001", "claude-fable-5-2"), None);
        let why = refusal("plain001", "claude-opus-5-5").unwrap();
        assert!(why.contains("Name another model"), "{why}");
    }

    #[test]
    fn whose_first_message_it_is() {
        for (config, want) in [
            (r#"{}"#, true),
            (r#"{"meta":{"spawnedBy":"shell"}}"#, true),
            (r#"{"meta":{"spawnedBy":"p"}}"#, false),
            (r#"{"meta":{"predecessor":"p"}}"#, false),
            (r#"{"meta":{"startedFrom":"p"}}"#, false),
            (r#"{"promptExchange":{"ID":"x"}}"#, false),
        ] {
            let c: Config = serde_json::from_str(config).unwrap();
            assert_eq!(users_prompt(&c), want, "{config}");
        }
    }
}
