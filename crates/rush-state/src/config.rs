//! config.json: rush's settings, in the shape Go rush writes them. Fields
//! keep Go's order and names, and are left out exactly where Go's
//! omitempty and omitzero leave them out.
//!
//! Ported from internal/state/state.go:67-612 (Config, SignIn, Onboarding,
//! Dispatch, Start, Overlay's neighbours), :961-980 (Shows, StackPercent,
//! Everywhere), dispatch.go (OwnAgent), routes.go (StartOn, SetStartOn),
//! apikeys.go:42-57 (MarkAPIKey, HasAPIKey), vault.go:66-103 (Login,
//! Folder, home).

use crate::agents;
use crate::json::{RawJson, is_default, is_false, is_zero_f64, is_zero_i64, lenient};
use crate::profiles::{FolderRule, LOGINS_KIND, Profile};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Duration;

/// User guidance for choosing a subagent. Cache notes describe how to
/// plan work, independent of the harness's actual cache settings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelGuide {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cache: String,
}

impl ModelGuide {
    /// Commas separate tags so a tag can be several words.
    pub fn set_tags(&mut self, text: &str) {
        self.tags.clear();
        for part in text.split(',') {
            let tag = part.split_whitespace().collect::<Vec<_>>().join(" ");
            if !tag.is_empty() && !self.tags.iter().any(|t| t.eq_ignore_ascii_case(&tag)) {
                self.tags.push(tag);
            }
        }
    }
}

/// An API you added: its models run in every harness that speaks one of
/// the ways it answers. Its key is in the vault, under its id.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Api {
    /// One word: what sessions, #new and the vault call it.
    pub id: String,
    pub name: String,
    /// As you gave it.
    pub url: String,
    /// Where it answers Anthropic's Messages API, "/v1/messages" left off;
    /// empty when it doesn't.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub messages: String,
    /// OpenAI's Responses API, "/responses" left off.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub responses: String,
    /// OpenAI's Chat Completions, "/chat/completions" left off.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub chat: String,
    /// It asks for no key, as one on your own network may not.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub keyless: bool,
}

/// rush's settings: config.json.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// The feed agents share: #feed on|off, default off. Its old name,
    /// kept so the setting survives.
    #[serde(
        rename = "twatter",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub feed: bool,
    /// Turns the views agents draw off: the panel hides them and agents
    /// are not told of the view tool. Off by default (views are on).
    #[serde(
        rename = "viewsOff",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub views_off: bool,
    /// How little free disk, in GB, has rush offer to start a cleanup
    /// agent: 0 is 20, -1 never. CleanupRAMMinutes is how long the memory
    /// may be under pressure before it offers: 0 is 15, -1 never.
    #[serde(
        rename = "cleanupDiskGB",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub cleanup_disk_gb: i64,
    #[serde(
        rename = "cleanupRAMMinutes",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub cleanup_ram_minutes: i64,
    /// How little free disk, in GB, is dire: with a cleanup's plan
    /// unanswered and you away for 30 minutes, rush itself removes what's
    /// rebuilt and loses no work. 0 is the lower of 5G and 2% of the disk,
    /// -1 never. Rust-only.
    #[serde(
        rename = "cleanupDireGB",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub cleanup_dire_gb: i64,
    /// The disk engine's switch (Rust-only): Settings › Disk's "Clean on
    /// its own when disk is low". Off until turned on.
    #[serde(
        rename = "disk",
        deserialize_with = "lenient",
        skip_serializing_if = "is_default"
    )]
    pub disk: Disk,
    /// Hides the conversation overview rail; narrow panes hide it automatically.
    #[serde(
        rename = "hideMinimap",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub hide_minimap: bool,
    /// The agents pinned as tiles beside the Session, by key, and GridBelow
    /// whether they sit under it instead.
    #[serde(
        rename = "grid",
        deserialize_with = "lenient",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub grid: Vec<String>,
    /// Old configs: every tile under.
    #[serde(
        rename = "gridBelow",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub grid_below: bool,
    /// The tiles in the row under the Session; the rest are beside it.
    #[serde(
        rename = "gridBelowKeys",
        deserialize_with = "lenient",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub grid_below_keys: Vec<String>,
    /// How much of the pane the tiles take.
    #[serde(
        rename = "gridShare",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_f64"
    )]
    pub grid_share: f64,
    /// Draws pictures in coloured blocks even where the terminal could
    /// show them sharp.
    #[serde(
        rename = "pixelPictures",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub pixel_pictures: bool,
    /// The user's explicit #compact choice. Empty keeps native harness
    /// compaction; never an automatic override.
    #[serde(
        rename = "compactKind",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub compact_kind: String,
    #[serde(
        rename = "compactModel",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub compact_model: String,
    /// The Ollama decision model #compact prunes with when it's the
    /// default (CompactKind "ollama-prune"). Experimental.
    #[serde(
        rename = "pruneModel",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub prune_model: String,
    /// The providers whose API key rush keeps in the vault.
    #[serde(
        rename = "apiKeys",
        deserialize_with = "lenient",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub api_keys: Vec<String>,
    /// The APIs you added in Models › Providers, each a provider like
    /// rush's own (Rust-only).
    #[serde(
        rename = "apis",
        deserialize_with = "lenient",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub apis: Vec<Api>,
    /// Models you added, by provider: offered wherever its own are, before
    /// rush knows of them (Rust-only).
    #[serde(
        rename = "moreModels",
        deserialize_with = "lenient",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub more_models: BTreeMap<String, Vec<String>>,
    /// The Claude config folders an older rush was given: ~/.claude and
    /// ~/.claude-*. Everything is in ~/.claude now; the others are only
    /// read to take their sign-ins and past sessions in, once, and dropped
    /// after. ~/.claude's entry stays: its name is what its sessions, names
    /// and hosted agents are kept under.
    #[serde(
        rename = "accounts",
        deserialize_with = "lenient",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub folders: Vec<Folder>,
    /// Set once the older folders' sign-ins were taken in as logins.
    #[serde(
        rename = "foldersImported",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub folders_imported: bool,
    /// Named the folder new sessions started in, before accounts became
    /// logins; cleared once logins are found.
    #[serde(
        rename = "active",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub active: String,
    /// The Claude accounts ~/.claude can be signed in as; their sign-ins
    /// are in the vault, not here.
    #[serde(
        rename = "logins",
        deserialize_with = "lenient",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub logins: Vec<Login>,
    /// The accounts of agents other than Claude Code that rush keeps,
    /// several to an agent; their credentials are elsewhere.
    #[serde(
        rename = "signIns",
        deserialize_with = "lenient",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub sign_ins: Vec<SignIn>,
    /// The account an agent runs on where rush picks it: a SignIn's ID, by kind.
    #[serde(
        rename = "using",
        deserialize_with = "lenient",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub using: BTreeMap<String, String>,
    /// The profiles you made, and the folders that picked one, from before
    /// Models › Config replaced them: read once, to move the default one
    /// in (move_profiles_in), then kept only for older rushes.
    #[serde(
        rename = "profiles",
        deserialize_with = "lenient",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub old_profiles: Vec<Profile>,
    /// The profile new sessions get.
    #[serde(
        rename = "defaultProfile",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub default_profile: String,
    #[serde(
        rename = "folderRules",
        deserialize_with = "lenient",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub old_folder_rules: Vec<FolderRule>,
    /// Set once OldProfiles' default was moved in.
    #[serde(
        rename = "profilesMovedIn",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub profiles_moved_in: bool,
    /// The harnesses switched off in Models › Config: rush starts no
    /// session in them.
    #[serde(
        rename = "harnessesOff",
        deserialize_with = "lenient",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub harnesses_off: Vec<String>,
    /// The models a provider may call in a harness, by CellKey; a cell not
    /// in it may call all of them.
    #[serde(
        rename = "cellModels",
        deserialize_with = "lenient",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub cell_models: BTreeMap<String, Vec<String>>,
    /// What rush does when the account in use runs out: "" moves to
    /// another account of the provider, "wait" waits for the reset, "next"
    /// moves on to the next provider with room.
    #[serde(
        rename = "atLimit",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub at_limit: String,
    /// The runaway guard (Rust-only): every part off until set.
    #[serde(
        rename = "guard",
        deserialize_with = "lenient",
        skip_serializing_if = "is_default"
    )]
    pub guard: Guard,
    /// Keeping idle sessions' prompt caches warm (Rust-only): on until
    /// turned off.
    #[serde(
        rename = "cacheKeep",
        deserialize_with = "lenient",
        skip_serializing_if = "is_default"
    )]
    pub cache_keep: CacheKeep,
    /// How long a harness's subagents' prompt cache lives, by harness
    /// kind: "5m" or "1h"; absent is automatic, the harness's own
    /// (Feature::SubagentCache). Read as a session starts.
    #[serde(
        rename = "subagentCache",
        deserialize_with = "lenient",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub subagent_cache: BTreeMap<String, String>,
    /// Handing routine subagent work to a cheaper model (Rust-only):
    /// off until turned on. See [`CheapSubagents`].
    #[serde(
        rename = "cheapSubagents",
        deserialize_with = "lenient",
        skip_serializing_if = "is_default"
    )]
    pub cheap_subagents: CheapSubagents,
    /// Emeritus (Rust-only): a session near the end of its context hands
    /// over to a fresh one on a baton it writes. Off until turned on. See
    /// [`Emeritus`] and docs/emeritus.md.
    #[serde(
        rename = "emeritus",
        deserialize_with = "lenient",
        skip_serializing_if = "is_default"
    )]
    pub emeritus: Emeritus,
    /// The harness each provider runs in, by provider, where it isn't its
    /// usual one: "ollama": "pi" runs Ollama in Pi.
    #[serde(
        rename = "runsIn",
        deserialize_with = "lenient",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub runs_in: BTreeMap<String, String>,
    /// The harnesses you use each provider in besides its default.
    #[serde(
        rename = "harnesses",
        deserialize_with = "lenient",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub harnesses: BTreeMap<String, Vec<String>>,
    /// Models moved to another tier than their name puts them in, by model
    /// id: "glm-5.3": "top"; "by-name" for one agents start only when the
    /// user asks for it. Models › Config's t moves one (Rust-only;
    /// docs/native-agents.md).
    #[serde(
        rename = "modelTiers",
        deserialize_with = "lenient",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub model_tiers: BTreeMap<String, String>,
    /// By provider/model, shared by every harness and billing method.
    #[serde(
        rename = "modelGuides",
        deserialize_with = "lenient",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub model_guides: BTreeMap<String, ModelGuide>,
    /// Set once an older config's profiles were fitted to built-in ones.
    #[serde(
        rename = "builtinProfiles",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub builtin_profiles: bool,
    /// What rush does when the account in use is nearly out: "" (or
    /// "account") switches to another account of the same agent; "agent"
    /// does that, then starts new sessions on the next agent in AgentOrder
    /// once every account of it is out; "off" stays.
    #[serde(
        rename = "switchOnLimit",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub switch_on_limit: String,
    /// The agents new sessions move on to, in turn, when SwitchOnLimit is
    /// "agent". Installed agents not in it come after, by name.
    #[serde(
        rename = "agentOrder",
        deserialize_with = "lenient",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub agent_order: Vec<String>,
    /// SwitchOnLimit "off" as rushes before it read it: kept in step with it.
    #[serde(
        rename = "stayOnAccount",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub stay_on_account: bool,
    #[serde(rename = "groupBy", deserialize_with = "lenient")]
    pub group_by: String,
    /// Splits each section of the list further: "project" (and empty) by
    /// the repository agents work in, "none" not at all.
    #[serde(
        rename = "splitBy",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub split_by: String,
    /// How the Agents list is drawn: "rail" (and empty) or "classic".
    #[serde(
        rename = "listLook",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub list_look: String,
    #[serde(
        rename = "folds",
        deserialize_with = "lenient",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub folds: BTreeMap<String, bool>,
    #[serde(rename = "dispatch", deserialize_with = "lenient")]
    pub dispatch: Dispatch,
    #[serde(
        rename = "quiet",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub quiet: bool,
    #[serde(
        rename = "dockLines",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub dock_lines: i64,
    /// The agent list's share of a split screen, 0.25 to 0.5; zero means
    /// rush's own choice.
    #[serde(
        rename = "sideWidth",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_f64"
    )]
    pub side_width: f64,
    /// The column right of the conversation's width in columns; zero
    /// means rush's own choice (never under 44).
    #[serde(
        rename = "columnWidth",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub column_width: i64,
    /// The layout you picked: "split", "agent" or "list". Empty asks, the
    /// first time rush opens.
    #[serde(
        rename = "view",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub view: String,
    /// Keeps a wide screen to the list alone.
    #[serde(
        rename = "listOnly",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub list_only: bool,
    /// How a Session opens from Agents alone: the whole screen rather than
    /// beside the list.
    #[serde(
        rename = "chatFull",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub chat_full: bool,
    /// What enter does on an agent in the list: "rename" or "open". Empty
    /// asks, the first time.
    #[serde(
        rename = "enterOn",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub enter_on: String,
    #[serde(
        rename = "sortBy",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub sort_by: String,
    /// The share of the screen, in percent, at or under which the list's
    /// rows take two lines; see stack_percent.
    #[serde(
        rename = "stackAt",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub stack_at: i64,
    /// The agents list's figures you've turned off.
    #[serde(
        rename = "hideColumns",
        deserialize_with = "lenient",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub hide_columns: Vec<String>,
    #[serde(rename = "hibernate", deserialize_with = "lenient")]
    pub hibernate: Hibernate,
    /// How long a headless session's host waits idle before it sleeps.
    #[serde(
        rename = "rest",
        deserialize_with = "lenient",
        skip_serializing_if = "is_default"
    )]
    pub rest: Rest,
    /// What rush sets in every agent's own settings, each in its own words.
    #[serde(
        rename = "everywhere",
        deserialize_with = "lenient",
        skip_serializing_if = "is_default"
    )]
    pub everywhere: Everywhere,
    /// How long a stopped agent stays in the list's Active section; 0 is
    /// the default (5), negative off.
    #[serde(
        rename = "activeMinutes",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub active_minutes: i64,
    /// Bound the list's Just left: 0 is the default (2 hours, 10),
    /// negative minutes off.
    #[serde(
        rename = "justLeftMinutes",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub just_left_minutes: i64,
    #[serde(
        rename = "justLeftCount",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub just_left_count: i64,
    /// How recently rush must have closed for the next one to open the
    /// agent session it had open again; 0 is the default (30), negative
    /// off.
    #[serde(
        rename = "reopenMinutes",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub reopen_minutes: i64,
    /// How long an agent must have been done and untouched before its
    /// worktree and temp work are removed; 0 is the default, negative off.
    #[serde(
        rename = "cleanupHours",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub cleanup_hours: i64,
    /// By project, whether a session started from the box gets a git
    /// worktree of its own. A project not in it does.
    #[serde(
        rename = "ownWorktrees",
        deserialize_with = "lenient",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub own_worktrees: BTreeMap<String, bool>,
    #[serde(
        rename = "keepOrphans",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub keep_orphans: bool,
    #[serde(
        rename = "restartOnInstall",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub restart_on_install: bool,
    /// A new release is installed by itself, by rush serve; else it's said
    /// and waits for you. Rust-only.
    #[serde(
        rename = "installUpdates",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub install_updates: bool,
    #[serde(
        rename = "trimRunningTmp",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub trim_running_tmp: bool,
    /// Keeps rush's scratch (its tmp, repos' .claude/worktrees, build
    /// targets) out of Spotlight and Time Machine (rush-fleet's
    /// disk::quiet). Unset is on. Rust-only.
    #[serde(
        rename = "quietScratch",
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub quiet_scratch: Option<bool>,
    /// The same for the checkouts themselves; off unless opted in.
    /// Rust-only.
    #[serde(
        rename = "quietProjects",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub quiet_projects: bool,
    /// Picks the lines of a failed CI job that say why with linetag's
    /// hand-weighted net instead of keywords (rush watch, rush pr
    /// follow). Rush-only; off by default.
    #[serde(
        rename = "linetagPicks",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub linetag_picks: bool,
    #[serde(
        rename = "keepTranscriptsPlain",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub keep_transcripts_plain: bool,
    /// How see-through an agent's second line in the list is.
    #[serde(
        rename = "subLine",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub sub_line: String,
    #[serde(
        rename = "hideLogo",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub hide_logo: bool,
    #[serde(
        rename = "colorBlind",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub color_blind: bool,
    /// "dark" or "light", or, empty, whatever the terminal says.
    #[serde(
        rename = "theme",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub theme: String,
    #[serde(
        rename = "showWhitespace",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub show_whitespace: bool,
    /// Whether text dragged over goes to the clipboard as the drag ends.
    /// Unset is on.
    #[serde(
        rename = "copyOnSelect",
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub copy_on_select: Option<bool>,
    #[serde(
        rename = "searchTranscriptsOnKey",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub search_transcripts_on_key: bool,
    #[serde(
        rename = "enterSendsCommand",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub enter_sends_command: bool,
    /// The output of a shell block the agent asked for (```sh send)
    /// waits for → send instead of going to it by itself as it ends.
    /// holdShortOutput, which held short output before, is read as it.
    #[serde(
        rename = "holdAskedOutput",
        alias = "holdShortOutput",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub hold_asked_output: bool,
    /// Shell boxes and `!` commands run in a terminal of their own (a
    /// pseudo-terminal), so sudo and the like can ask for a password.
    /// Rust-only.
    #[serde(
        rename = "shellTerminal",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub shell_terminal: bool,
    /// A password such a command asks for is typed in its box, masked.
    /// Rust-only.
    #[serde(
        rename = "shellPasswords",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub shell_passwords: bool,
    /// The key that opens or closes a picked conversation row: "enter",
    /// "space", or empty for either.
    #[serde(
        rename = "rowKey",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub row_key: String,
    #[serde(
        rename = "menuBar",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub menu_bar: bool,
    #[serde(
        rename = "menuBarAsked",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub menu_bar_asked: bool,
    /// How far a new user has got.
    #[serde(rename = "onboarding", deserialize_with = "lenient")]
    pub onboarding: Onboarding,
    /// Lets rush's advisor look over your agents' figures now and then.
    #[serde(
        rename = "advisor",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub advisor: bool,
    /// How the Session's conversation is shown, for every session until
    /// it's changed: "" or "normal", "chat", "code", "orchestrator"; one
    /// it no longer has ("catch-up", "trail", "live") reads as normal.
    #[serde(
        rename = "convoView",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub convo_view: String,
    /// Whether rush suggests the conversation view that fits when you come
    /// back to a session or a turn ends: "" (off), "suggest", or "switch"
    /// (switch when you come back). New in the Rust port.
    #[serde(
        rename = "viewSuggest",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub view_suggest: String,
    /// Where a run (a subagent, a workflow) opened from the conversation
    /// shows: "" beside the conversation where its column fits, else
    /// framed under its step; "peek" always framed under its step. New in
    /// the Rust port.
    #[serde(
        rename = "runsOpen",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub runs_open: String,

    /// The microphone push-to-talk hears (the apple voice plugin), by
    /// CoreAudio's id for it; empty is the Mac's input. New in the Rust
    /// port.
    #[serde(
        rename = "microphone",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub microphone: String,
}

/// How long a session's host waits idle before it sleeps, freeing its
/// agent's process: the conversation stays and the next message starts it
/// again. 0 keeps rush's own wait (30 minutes for a session you started,
/// 5 for a spawned one).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rest {
    /// For a session you started.
    #[serde(
        rename = "afterSeconds",
        deserialize_with = "lenient",
        skip_serializing_if = "is_default"
    )]
    pub after_seconds: i64,
    /// For a session another agent spawned.
    #[serde(
        rename = "spawnedAfterSeconds",
        deserialize_with = "lenient",
        skip_serializing_if = "is_default"
    )]
    pub spawned_after_seconds: i64,
}

/// The disk engine's switch (rush-fleet's disk module), Rust-only.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Disk {
    /// Clean on its own when disk is low: the engine runs every 15
    /// minutes under 50 GB free, every 3 under 20 GB. Off by default.
    #[serde(
        rename = "auto",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub auto: bool,
    /// The clean plugins' own auto-clean and git-clean's worktree idle
    /// days were taken in, once: auto turned on if either plugin had it,
    /// the days made the worktree rule's.
    #[serde(
        rename = "pluginsTakenIn",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub plugins_taken_in: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hibernate {
    #[serde(rename = "afterMinutes", deserialize_with = "lenient")]
    pub after_minutes: i64,
}

/// What rush keeps set in every agent that has it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Everywhere {
    /// Whether agents credit themselves in the commits and pull requests
    /// they make: "on", "off", or "" to leave each as it's set.
    #[serde(
        rename = "attribution",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub attribution: String,
}

/// An account of an agent other than Claude Code: who it is, and what
/// rush calls it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SignIn {
    #[serde(rename = "kind", deserialize_with = "lenient")]
    pub kind: String,
    /// The agent's own id for the account.
    #[serde(rename = "id", deserialize_with = "lenient")]
    pub id: String,
    #[serde(rename = "name", deserialize_with = "lenient")]
    pub name: String,
    #[serde(
        rename = "email",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub email: String,
    #[serde(
        rename = "plan",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub plan: String,
}

/// What rush has taught you so far.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Onboarding {
    #[serde(
        rename = "steps",
        deserialize_with = "lenient",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub steps: Vec<String>,
    /// The optional bundled plugins rush has asked you about: each once.
    #[serde(
        rename = "plugins",
        deserialize_with = "lenient",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub plugins: Vec<String>,
    #[serde(
        rename = "tips",
        deserialize_with = "lenient",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub tips: Vec<String>,
    #[serde(
        rename = "hidden",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub hidden: bool,
}

/// How new sessions start: which coding agent, model, effort and
/// permission mode. Empty means Claude Code's own default.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Dispatch {
    /// The agent new sessions run: empty is Claude Code.
    #[serde(
        rename = "kind",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub kind: String,
    #[serde(
        rename = "agent",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub agent: String,
    #[serde(
        rename = "model",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub model: String,
    #[serde(
        rename = "effort",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub effort: String,
    #[serde(
        rename = "permission",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub permission: String,
    /// Where new Claude sessions run: "" for rush mode, "daemon" for Claude
    /// Code's background service.
    #[serde(
        rename = "runIn",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub run_in: String,
    /// What rush-mode sessions do when a usage limit stops them: "" asks
    /// once per session, "auto" continues at the reset, "off" waits.
    #[serde(
        rename = "onLimit",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub on_limit: String,
    /// Starts rush-mode sessions without Claude Code's non-essential
    /// network traffic. Unset is on: quick_start.
    #[serde(
        rename = "lean",
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub lean: Option<bool>,
    /// What new sessions of the agents other than the built-in one start
    /// with, by kind; the built-in's are Model, Effort and Permission above.
    #[serde(
        rename = "starts",
        deserialize_with = "lenient",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub starts: BTreeMap<String, Start>,
    /// The effort and permissions every harness starts with, and ByHarness
    /// what one harness changes from it. Their Model is unused.
    #[serde(
        rename = "every",
        deserialize_with = "lenient",
        skip_serializing_if = "is_default"
    )]
    pub every: Start,
    #[serde(
        rename = "byHarness",
        deserialize_with = "lenient",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub by_harness: BTreeMap<String, Start>,
    /// Set once each route's own effort and permissions were moved into
    /// ByHarness (move_harness_starts).
    #[serde(
        rename = "harnessStarts",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub harness_starts: bool,
}

/// The model, effort and permission mode a new session starts with; empty
/// is the agent's own default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Start {
    #[serde(
        rename = "model",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub model: String,
    #[serde(
        rename = "effort",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub effort: String,
    #[serde(
        rename = "mode",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub mode: String,
}

impl Start {
    fn is_empty(&self) -> bool {
        self.model.is_empty() && self.effort.is_empty() && self.mode.is_empty()
    }
}

/// One Claude Code account rush can sign ~/.claude in as. Every session
/// shares ~/.claude; what differs between accounts is only the sign-in,
/// which rush keeps in its vault and puts in place when you switch.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Login {
    #[serde(rename = "name", deserialize_with = "lenient")]
    pub name: String,
    /// The account's uuid.
    #[serde(rename = "id", deserialize_with = "lenient")]
    pub id: String,
    #[serde(
        rename = "email",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub email: String,
    #[serde(
        rename = "org",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub org: String,
    /// The oauthAccount block Claude Code keeps beside the sign-in in its
    /// state file: who the account is, not a secret. Kept as written.
    #[serde(rename = "profile", skip_serializing_if = "Option::is_none")]
    pub profile: Option<RawJson>,
    /// A team or someone else's account: rush never switches to it on its
    /// own, only when you pick it. (Go's omitempty never leaves a bool out.)
    #[serde(rename = "borrowed", deserialize_with = "lenient")]
    pub borrowed: bool,
}

impl Login {
    /// Where the login's usage readings are kept.
    pub fn usage_key(&self) -> String {
        format!("login:{}", self.id)
    }
}

/// A Claude Code config folder an older rush was given.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Folder {
    #[serde(rename = "name", deserialize_with = "lenient")]
    pub name: String,
    #[serde(rename = "configDir", deserialize_with = "lenient")]
    pub config_dir: String,
}

/// The logins agent's own home (~/.claude), as its adapter says.
fn home() -> Folder {
    match agents::get(LOGINS_KIND).and_then(|a| a.home.clone()) {
        Some((name, dir)) => Folder {
            name,
            config_dir: dir,
        },
        None => Folder::default(),
    }
}

/// The runaway guard as set (Rust-only): its pace check, the cap on
/// agents working at once, and what's stricter while you're away; each
/// off until set. A number left 0 is its default.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Guard {
    #[serde(
        rename = "pace",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub pace: bool,
    /// Warns past this many times an account's fair share: 0 is 1.5.
    #[serde(
        rename = "paceWarn",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_f64"
    )]
    pub pace_warn: f64,
    /// Holds or moves work past this many: 0 is 2.
    #[serde(
        rename = "paceTrip",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_f64"
    )]
    pub pace_trip: f64,
    /// At most this many agents working at once: 0 is no cap.
    #[serde(
        rename = "cap",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub cap: i64,
    #[serde(
        rename = "away",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub away: bool,
    /// Away after this many minutes with no keys: 0 is 20.
    #[serde(
        rename = "awayMinutes",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub away_minutes: i64,
    /// At most this many agents working at once while away: 0 is 2.
    #[serde(
        rename = "awayCap",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub away_cap: i64,
    /// A session moves to another account at most once in this many
    /// hours: 0 is 6.
    #[serde(
        rename = "moveHours",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub move_hours: i64,
    /// How many hours a day you use the accounts: a week's room is
    /// spread over those, not round the clock. 0 is 12.
    #[serde(
        rename = "paceHours",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub pace_hours: i64,
}

impl Guard {
    pub fn day_hours(&self) -> i64 {
        if self.pace_hours > 0 {
            self.pace_hours.min(24)
        } else {
            15
        }
    }
    pub fn warn(&self) -> f64 {
        if self.pace_warn > 0.0 {
            self.pace_warn
        } else {
            1.5
        }
    }
    pub fn trip(&self) -> f64 {
        if self.pace_trip > 0.0 {
            self.pace_trip
        } else {
            2.0
        }
    }
    pub fn away_after_minutes(&self) -> i64 {
        if self.away_minutes > 0 {
            self.away_minutes
        } else {
            20
        }
    }
    pub fn cap_away(&self) -> i64 {
        if self.away_cap > 0 { self.away_cap } else { 2 }
    }
    pub fn move_gap_hours(&self) -> i64 {
        if self.move_hours > 0 {
            self.move_hours
        } else {
            6
        }
    }

    /// The guard's settings as rush-core's plan takes them.
    pub fn settings(&self) -> rush_core::guard::Settings {
        use rush_core::guard::{AwayCfg, PaceCfg, Settings};
        const MIN: i64 = 60_000;
        Settings {
            pace: self.pace.then(|| PaceCfg {
                warn: self.warn(),
                trip: self.trip(),
                release: (self.warn() - 0.3).clamp(1.0, self.trip()),
                day: self.day_hours() * 60 * MIN,
                ..PaceCfg::default()
            }),
            cap: self.cap.max(0) as usize,
            away: self.away.then(|| AwayCfg {
                after: self.away_after_minutes() * MIN,
                cap: self.cap_away().max(1) as usize,
            }),
            move_gap: self.move_gap_hours() * 60 * MIN,
        }
    }
}

/// Keeping idle sessions' prompt caches warm, as set (Rust-only): on
/// until turned off, for every harness that can or for some. A number
/// left 0 is its default. See rush_core::cachekeep.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CacheKeep {
    /// On unless turned off: only "on": false is written. A config from
    /// before it was on by default, which says nothing, is on now.
    #[serde(
        rename = "on",
        deserialize_with = "lenient",
        skip_serializing_if = "is_true"
    )]
    pub on: bool,
    /// Kept this many minutes after a session goes idle: 0 is 15.
    #[serde(
        rename = "minutes",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub minutes: i64,
    /// A harness set apart from the rest, by kind: true keeps its caches
    /// warm, false never does.
    #[serde(
        rename = "harnesses",
        deserialize_with = "lenient",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub harnesses: BTreeMap<String, bool>,
    /// No bump, nor step-in for a subagent, for a context smaller than
    /// this many tokens: 0 is 20,000.
    #[serde(
        rename = "minTokens",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub min_tokens: i64,
    /// The most bumps (or a subagent's step-ins) one wait may take: 0 is
    /// auto, half a rewrite (5 for a 5-minute cache, 9 for an hour's).
    #[serde(
        rename = "refreshes",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub refreshes: i64,
    /// Waiting subagents' caches kept too, apart from idle sessions': on
    /// unless turned off (only false is written).
    #[serde(
        rename = "subagents",
        deserialize_with = "lenient",
        skip_serializing_if = "is_true"
    )]
    pub subagents: bool,
    /// A subagent's command that took longer than its cache lives, last
    /// time, starts in the background: on unless turned off.
    #[serde(
        rename = "ahead",
        deserialize_with = "lenient",
        skip_serializing_if = "is_true"
    )]
    pub ahead: bool,
    /// A main conversation whose cache would lapse once it has been idle
    /// this many minutes is compacted instead: 0 never.
    #[serde(
        rename = "compactAfter",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub compact_after: i64,
}

impl Default for CacheKeep {
    fn default() -> Self {
        CacheKeep {
            on: true,
            minutes: 0,
            harnesses: BTreeMap::new(),
            min_tokens: 0,
            refreshes: 0,
            subagents: true,
            ahead: true,
            compact_after: 0,
        }
    }
}

fn is_true(b: &bool) -> bool {
    *b
}

/// Settings › Usage › Cheaper model for routine subagents. Off until
/// turned on; then rush's system prompt tells the agent to pass the cheaper
/// model when it starts a subagent for routine work ("on"), or, where the
/// harness lets rush, every subagent that names no model of its own starts
/// on it ("all"). Rust-only.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CheapSubagents {
    /// "" is off; MODE_ON or MODE_ALL.
    #[serde(
        rename = "mode",
        deserialize_with = "lenient",
        skip_serializing_if = "String::is_empty"
    )]
    pub mode: String,
    /// The model chosen for a harness kind; absent is the first its
    /// cheaper models list offers (Registry::cheaper_models).
    #[serde(
        rename = "models",
        deserialize_with = "lenient",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub models: BTreeMap<String, String>,
}

/// Settings for Emeritus, the handover near the end of a context
/// (docs/emeritus.md). One threshold for main agents and subagents alike:
/// [`Emeritus::threshold`]. The host measures it, not the agent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Emeritus {
    /// Whether rush nudges a session to hand over and offers it the
    /// retire tool. Off until turned on.
    #[serde(
        rename = "on",
        deserialize_with = "lenient",
        skip_serializing_if = "is_false"
    )]
    pub on: bool,
    /// The context, in tokens, past which a session is nudged: 0 is
    /// [`EMERITUS_TOKENS`].
    #[serde(
        rename = "tokens",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub tokens: i64,
    /// The share of the model's window, in percent, past which it is
    /// nudged when that comes first: 0 is [`EMERITUS_PERCENT`].
    #[serde(
        rename = "percent",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub percent: i64,
    /// The most handovers in a row: a session that many handovers down
    /// its chain isn't nudged again. 0 is [`EMERITUS_DEPTH`].
    #[serde(
        rename = "depth",
        deserialize_with = "lenient",
        skip_serializing_if = "is_zero_i64"
    )]
    pub depth: i64,
}

/// The most handovers in a row, unless set: each baton loses a little of
/// what the agent knew (the lab's successors came within one hidden check
/// of the original), so a long chain drifts. Three handovers is four
/// contexts' work on one task.
pub const EMERITUS_DEPTH: i64 = 3;

/// The context past which a session hands over, unless set: the lab at
/// ~300k found each call's re-read of the context dominating there
/// (docs/emeritus.md, "Lab tests").
pub const EMERITUS_TOKENS: i64 = 300_000;

/// The share of the window past which a session hands over, when that is
/// smaller than [`EMERITUS_TOKENS`]: a 200k window's 140k.
pub const EMERITUS_PERCENT: i64 = 70;

impl Emeritus {
    /// The context, in tokens, past which a session whose model has a
    /// window of window tokens is nudged: the token threshold, or the
    /// window's share if that's smaller. A window not known (0 or less)
    /// leaves the token threshold.
    pub fn threshold(&self, window: i64) -> i64 {
        let tokens = if self.tokens > 0 {
            self.tokens
        } else {
            EMERITUS_TOKENS
        };
        let percent = if self.percent > 0 {
            self.percent.min(100)
        } else {
            EMERITUS_PERCENT
        };
        if window <= 0 {
            return tokens;
        }
        tokens.min(window.saturating_mul(percent) / 100)
    }

    /// Whether a session with context tokens of a window-token model is
    /// past the threshold, with Emeritus on.
    pub fn due(&self, context: i64, window: i64) -> bool {
        self.on && context > 0 && context >= self.threshold(window)
    }

    /// The most handovers in a row.
    pub fn depth(&self) -> i64 {
        if self.depth > 0 {
            self.depth
        } else {
            EMERITUS_DEPTH
        }
    }

    /// Whether a session lineage handovers down its chain has reached the
    /// cap: it isn't nudged to hand over again.
    pub fn capped(&self, lineage: i64) -> bool {
        lineage >= self.depth()
    }
}

/// Routine subagent work goes to the cheaper model, by the agent's choice.
pub const CHEAP_MODE_ON: &str = "on";
/// Every subagent that names no model of its own starts on it.
pub const CHEAP_MODE_ALL: &str = "all";

impl CheapSubagents {
    /// The model for harness kind, given the ones it offers (cheapest
    /// step down first): the one chosen if it is still offered, else the
    /// first; None when it offers none or the setting is off.
    pub fn model_for(&self, kind: &str, offered: &[String]) -> Option<String> {
        if self.mode.is_empty() {
            return None;
        }
        self.models
            .get(kind)
            .filter(|m| offered.contains(m))
            .or(offered.first())
            .cloned()
    }
}

impl CacheKeep {
    pub fn keep_minutes(&self) -> i64 {
        if self.minutes > 0 { self.minutes } else { 15 }
    }

    /// The smallest context worth keeping, in tokens.
    pub fn min_context(&self) -> i64 {
        if self.min_tokens > 0 {
            self.min_tokens
        } else {
            20_000
        }
    }

    /// Whether sessions of harness kind have their caches kept.
    pub fn on_for(&self, kind: &str) -> bool {
        self.harnesses.get(kind).copied().unwrap_or(self.on)
    }

    /// Whether sessions of harness kind have their waiting subagents'
    /// caches kept: their own switch, and never where the harness's own
    /// says off.
    pub fn subagents_on_for(&self, kind: &str) -> bool {
        self.subagents && self.harnesses.get(kind).copied().unwrap_or(true)
    }

    /// Whether a subagent's known-slow command, in a session of harness
    /// kind, starts in the background.
    pub fn ahead_for(&self, kind: &str) -> bool {
        self.ahead && self.subagents_on_for(kind)
    }

    /// As rush-core's decide takes it.
    pub fn settings(&self) -> rush_core::cachekeep::Settings {
        rush_core::cachekeep::Settings {
            keep_for: self.keep_minutes() * 60_000,
            min_context: self.min_context(),
            max_bumps: self.refreshes.clamp(0, 99) as u32,
            compact_after: self.compact_after.max(0) * 60_000,
        }
    }
}

/// What SwitchOnLimit can be.
pub const ON_LIMIT_ACCOUNT: &str = ""; // another account of the same agent
pub const ON_LIMIT_AGENT: &str = "agent"; // then the next agent
pub const ON_LIMIT_OFF: &str = "off";

/// How long done work waits before it's cleaned up.
pub const DEFAULT_CLEANUP: Duration = Duration::from_secs(3 * 3600);

/// How full, in percent, the login in use may get before rush switches to
/// another.
pub const SWITCH_AT: f64 = 95.0;

impl Config {
    /// Brings a config written by an older rush up to date. It only adds
    /// and renames: nothing an older rush reads is taken away.
    pub fn migrate(&mut self) {
        if self.stay_on_account && self.switch_on_limit.is_empty() {
            self.switch_on_limit = ON_LIMIT_OFF.into();
        }
        if self.group_by == "repo" || self.group_by == "folder" {
            // Grouping by repository became a split inside the status
            // sections: see SplitBy.
            self.group_by = "status".into();
            self.split_by.clear();
        }
        if self.group_by == "account" {
            // Folders are gone; sessions group by the agent they run.
            self.group_by = "agent".into();
        }
        if self.dispatch.kind.is_empty() {
            self.dispatch.kind = agents::migrated(""); // migration: no kind was Claude Code
        }
        self.migrate_profiles();
        self.migrate_key_harness();
        self.move_profiles_in();
        self.dispatch.move_harness_starts();
    }

    /// Whether rush's scratch is kept out of Spotlight and Time Machine:
    /// see quiet_scratch.
    pub fn quiets_scratch(&self) -> bool {
        self.quiet_scratch.unwrap_or(true)
    }

    /// Whether a drag copies as it ends: see copy_on_select.
    pub fn copies_on_select(&self) -> bool {
        self.copy_on_select.unwrap_or(true)
    }

    /// Sets what rush does when an account is nearly out.
    pub fn set_switch_on_limit(&mut self, v: &str) {
        self.switch_on_limit = v.into();
        self.stay_on_account = v == ON_LIMIT_OFF;
    }

    /// The agent new sessions run: its kind.
    pub fn default_agent(&self) -> String {
        if self.dispatch.kind.is_empty() {
            return LOGINS_KIND.into(); // a config made here, not read: nothing's been chosen
        }
        self.dispatch.kind.clone()
    }

    /// Records an account of another agent, named name (or after its
    /// email) when it's new, and returns what it's called.
    pub fn note_sign_in(&mut self, mut s: SignIn, name: &str) -> SignIn {
        if let Some(old) = self
            .sign_ins
            .iter_mut()
            .find(|o| o.kind == s.kind && o.id == s.id)
        {
            s.name = old.name.clone();
            if s.email.is_empty() {
                s.email = old.email.clone();
            }
            if s.plan.is_empty() {
                s.plan = old.plan.clone();
            }
            *old = s.clone();
            return s;
        }
        let mut name = name.to_string();
        if name.is_empty() {
            name = s.email.split('@').next().unwrap_or("").to_string();
        }
        if name.is_empty() {
            name = s.id.clone();
        }
        s.name = name.clone();
        let mut n = 2;
        while self.sign_in_named(&s.kind, &s.name) {
            s.name = format!("{name}-{n}");
            n += 1;
        }
        self.sign_ins.push(s.clone());
        s
    }

    fn sign_in_named(&self, kind: &str, name: &str) -> bool {
        self.sign_ins
            .iter()
            .any(|s| s.kind == kind && s.name.to_lowercase() == name.to_lowercase())
    }

    /// The accounts rush keeps for agent kind.
    pub fn sign_ins_of(&self, kind: &str) -> Vec<SignIn> {
        self.sign_ins
            .iter()
            .filter(|s| s.kind == kind)
            .cloned()
            .collect()
    }

    /// Drops an account of another agent.
    pub fn forget_sign_in(&mut self, kind: &str, id: &str) {
        self.sign_ins.retain(|s| s.kind != kind || s.id != id);
        if self.using.get(kind).is_some_and(|u| u == id) {
            self.using.remove(kind);
        }
    }

    /// Whether a session started from the box in project (a main checkout)
    /// gets its own worktree: yes unless turned off for it.
    pub fn own_worktree(&self, project: &str) -> bool {
        self.own_worktrees.get(project).copied().unwrap_or(true)
    }

    /// Keeps layout v ("split", "agent" or "list") for next time. Agents
    /// alone and the Session alone both leave the list without a Session
    /// beside it; the Session alone also opens every Session that way.
    pub fn set_view(&mut self, v: &str) {
        self.view = v.into();
        self.list_only = v != "split";
        self.chat_full = v == "agent";
    }

    /// How long done work waits before it's cleaned up; zero means never.
    pub fn cleanup_after(&self) -> Duration {
        match self.cleanup_hours {
            h if h < 0 => Duration::ZERO,
            h if h > 0 => Duration::from_secs((h as u64).saturating_mul(3600)),
            _ => DEFAULT_CLEANUP,
        }
    }

    /// The folders besides ~/.claude an older rush was given, whose
    /// sign-ins and past sessions are still to be taken in.
    pub fn old_folders(&self) -> Vec<Folder> {
        let root = home().config_dir;
        self.folders
            .iter()
            .filter(|a| !a.config_dir.is_empty() && a.config_dir != root)
            .cloned()
            .collect()
    }

    /// ~/.claude's entry in Folders, if it has one: what's kept when the
    /// older folders are dropped.
    pub fn root_folder(&self) -> Vec<Folder> {
        let root = home().config_dir;
        self.folders
            .iter()
            .find(|a| a.config_dir == root)
            .map(|a| vec![a.clone()])
            .unwrap_or_default()
    }

    /// Where every session runs: ~/.claude, signed in as whichever login
    /// is in use.
    pub fn active_account(&self) -> Folder {
        let mut root = home();
        for a in &self.folders {
            if a.config_dir == root.config_dir && !a.name.is_empty() {
                root.name = a.name.clone();
            }
        }
        root
    }

    /// The saved login with id.
    pub fn login(&self, id: &str) -> Option<Login> {
        self.logins.iter().find(|l| l.id == id).cloned()
    }

    /// Records who a login is, adding it named after name (or its email)
    /// when it's new; it reports whether anything changed.
    pub fn note_login(&mut self, mut l: Login, name: &str) -> bool {
        if let Some(old) = self.logins.iter_mut().find(|o| o.id == l.id) {
            let same_profile = old.profile.as_ref().map(|p| p.get()).unwrap_or("")
                == l.profile.as_ref().map(|p| p.get()).unwrap_or("");
            if old.email == l.email && old.org == l.org && same_profile {
                return false;
            }
            l.name = old.name.clone();
            *old = l;
            return true;
        }
        let mut name = name.to_string();
        if name.is_empty() {
            name = l.email.split('@').next().unwrap_or("").to_string();
        }
        if name.is_empty() {
            name = "account".into();
        }
        l.name = name.clone();
        let mut n = 2;
        while self.logins.iter().any(|x| x.name == l.name) {
            l.name = format!("{name}-{n}");
            n += 1;
        }
        self.logins.push(l);
        true
    }

    /// Whether the agents list shows column col.
    pub fn shows(&self, col: &str) -> bool {
        !self.hide_columns.iter().any(|c| c == col)
    }

    /// StackAt with its default: 42, and 0 when turned off.
    pub fn stack_percent(&self) -> i64 {
        match self.stack_at {
            s if s < 0 => 0,
            0 => 42,
            s => s,
        }
    }

    /// Says whether rush keeps an API key for provider p.
    pub fn mark_api_key(&mut self, p: &str, has: bool) {
        self.api_keys.retain(|x| x != p);
        if has {
            self.api_keys.push(p.into());
            for a in self.apis.iter_mut().filter(|a| a.id == p) {
                a.keyless = false;
            }
        }
    }

    /// Adds model id to provider p's, first; false when it's there already.
    pub fn add_model(&mut self, p: &str, id: &str) -> bool {
        let ms = self.more_models.entry(p.into()).or_default();
        if ms.iter().any(|m| m == id) {
            return false;
        }
        ms.insert(0, id.into());
        true
    }

    /// Takes a model you added away again.
    pub fn drop_model(&mut self, p: &str, id: &str) {
        if let Some(ms) = self.more_models.get_mut(p) {
            ms.retain(|m| m != id);
            if ms.is_empty() {
                self.more_models.remove(p);
            }
        }
    }

    /// Keeps a, in the place of the one of its id.
    pub fn put_api(&mut self, a: Api) {
        match self.apis.iter_mut().find(|x| x.id == a.id) {
            Some(x) => *x = a,
            None => self.apis.push(a),
        }
    }

    /// Forgets the API id, its key's mark and the models added to it.
    pub fn drop_api(&mut self, id: &str) {
        self.apis.retain(|a| a.id != id);
        self.mark_api_key(id, false);
        self.more_models.remove(id);
    }

    /// Whether provider p has an API key: one rush keeps, or one in its
    /// variable.
    pub fn has_api_key(&self, p: &str) -> bool {
        if self.api_keys.iter().any(|x| x == p) {
            return true;
        }
        let e = agents::key_env(p);
        !e.is_empty() && std::env::var_os(&e).is_some_and(|v| !v.is_empty())
    }
}

impl Dispatch {
    /// Whether rush-mode sessions start lean: on unless turned off.
    pub fn quick_start(&self) -> bool {
        self.lean.unwrap_or(true)
    }

    /// What a new session of agent kind starts with.
    pub fn start_for(&self, kind: &str) -> Start {
        if kind == LOGINS_KIND {
            return Start {
                model: self.model.clone(),
                effort: self.effort.clone(),
                mode: self.permission.clone(),
            };
        }
        self.starts.get(kind).cloned().unwrap_or_default()
    }

    /// Sets what new sessions of agent kind start with.
    pub fn set_start_for(&mut self, kind: &str, s: Start) {
        if kind == LOGINS_KIND {
            self.model = s.model;
            self.effort = s.effort;
            self.permission = s.mode;
            return;
        }
        if s.is_empty() {
            self.starts.remove(kind);
            return;
        }
        self.starts.insert(kind.into(), s);
    }

    pub fn flags(&self) -> Vec<String> {
        let mut f = Vec::new();
        for (flag, v) in [
            ("--agent", &self.agent),
            ("--model", &self.model),
            ("--effort", &self.effort),
            ("--permission-mode", &self.permission),
        ] {
            if !v.is_empty() {
                f.push(flag.to_string());
                f.push(v.clone());
            }
        }
        f
    }

    /// Whether new sessions run the logins agent's own agent, not one of
    /// the definitions it can start as.
    pub fn own_agent(&self) -> bool {
        if self.agent.is_empty() {
            return true;
        }
        agents::get(LOGINS_KIND)
            .and_then(|a| a.builtin_def.clone())
            .is_some_and(|d| d == self.agent)
    }

    // Each route (a provider in a harness) has its own defaults: the
    // model, effort and mode its new sessions start with. Almost every
    // route is one agent kind of its own (Ollama in Pi is ollama-pi), so
    // it keeps them by kind. Only a split provider's key in its own
    // harness shares a kind with the plan (Claude Code on Anthropic's
    // key), so it keeps them under the key's id, and starts from the
    // plan's until set.

    /// What a new session on provider id, run by agent k, starts with.
    pub fn start_on(&self, id: &str, k: &str) -> Start {
        if key_in_own(id, k)
            && let Some(s) = self.starts.get(id)
        {
            return s.clone();
        }
        self.start_for(k)
    }

    /// Sets what new sessions on provider id, run by agent k, start with.
    pub fn set_start_on(&mut self, id: &str, k: &str, s: Start) {
        if !key_in_own(id, k) {
            self.set_start_for(k, s);
            return;
        }
        self.starts.insert(id.into(), s);
    }
}

/// Whether id is a split provider's key, run by its own program rather
/// than a rider.
fn key_in_own(id: &str, k: &str) -> bool {
    let (p, key) = agents::billed(id);
    key && k == p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_guides_round_trip() {
        for raw in [
            r#"{}"#,
            r#"{"modelGuides":{"codex/gpt-6.3-astra":{"tags":["UI","3D art"]}}}"#,
            r#"{"modelGuides":{"claude/sonnet":{"cache":"main 1h, subagents 5m"}}}"#,
        ] {
            let config: Config = serde_json::from_str(raw).unwrap();
            let encoded = serde_json::to_value(&config).unwrap();
            let expected: serde_json::Value = serde_json::from_str(raw).unwrap();
            assert_eq!(encoded.get("modelGuides"), expected.get("modelGuides"));
        }
    }

    // The disk engine's switch: off and unsaid until set, kept under
    // "disk" as "auto", and read back as written.
    #[test]
    fn disk_switch_in_config() {
        for (json, auto, taken_in) in [
            ("{}", false, false),
            (r#"{"disk":{"auto":true}}"#, true, false),
            (r#"{"disk":{"pluginsTakenIn":true}}"#, false, true),
            (
                r#"{"disk":{"auto":true,"pluginsTakenIn":true}}"#,
                true,
                true,
            ),
        ] {
            let c: Config = serde_json::from_str(json).unwrap();
            assert_eq!(
                (c.disk.auto, c.disk.plugins_taken_in),
                (auto, taken_in),
                "{json}"
            );
            let want: serde_json::Value = serde_json::from_str(json).unwrap();
            let got = serde_json::to_value(&c).unwrap();
            assert_eq!(got.get("disk"), want.get("disk"), "{json}");
        }
    }

    // Emeritus is off until turned on and says nothing until set; its
    // threshold is 300k tokens or 70% of the window, whichever comes
    // first, one rule for main agents and subagents alike.
    #[test]
    fn emeritus_threshold() {
        let j = serde_json::to_string(&Config::default()).unwrap();
        assert!(!j.contains("emeritus"), "{j}");
        let on = Emeritus {
            on: true,
            ..Emeritus::default()
        };
        let with = |tokens: i64, percent: i64| Emeritus {
            on: true,
            tokens,
            percent,
            ..Emeritus::default()
        };
        let cases: &[(&str, Emeritus, i64, i64)] = &[
            (
                "1M window: the token threshold",
                on.clone(),
                1_000_000,
                300_000,
            ),
            ("200k window: 70% of it", on.clone(), 200_000, 140_000),
            ("unknown window", on.clone(), 0, 300_000),
            ("set lower", with(150_000, 0), 1_000_000, 150_000),
            ("set share", with(0, 50), 400_000, 200_000),
            (
                "a share past 100 is the window",
                with(900_000, 250),
                500_000,
                500_000,
            ),
        ];
        for (name, e, window, want) in cases {
            assert_eq!(e.threshold(*window), *want, "{name}");
        }
        let due: &[(&str, Emeritus, i64, i64, bool)] = &[
            ("past it", on.clone(), 300_000, 1_000_000, true),
            ("short of it", on.clone(), 299_999, 1_000_000, false),
            ("past 70% of 200k", on.clone(), 140_000, 200_000, true),
            ("off", Emeritus::default(), 900_000, 1_000_000, false),
            ("no context known", on.clone(), 0, 0, false),
        ];
        for (name, e, ctx, window, want) in due {
            assert_eq!(e.due(*ctx, *window), *want, "{name}");
        }
        let capped: &[(&str, i64, i64, bool)] = &[
            ("started afresh", 0, 0, false),
            ("two down, the default cap", 0, 2, false),
            ("three down, the default cap", 0, 3, true),
            ("one down, capped at one", 1, 1, true),
            ("five down, capped at ten", 10, 5, false),
        ];
        for (name, depth, lineage, want) in capped {
            let e = Emeritus {
                depth: *depth,
                ..on.clone()
            };
            assert_eq!(e.capped(*lineage), *want, "{name}");
        }
        let c = Config {
            emeritus: with(250_000, 0),
            ..Config::default()
        };
        let j = serde_json::to_string(&c).unwrap();
        assert!(
            j.contains(r#""emeritus":{"on":true,"tokens":250000}"#),
            "{j}"
        );
        let back: Config = serde_json::from_str(&j).unwrap();
        assert_eq!(back, c);
    }

    // Cheaper subagents are off until turned on, and a config that never
    // set them says nothing; the model is the chosen one while it is
    // offered, else the first offered.
    #[test]
    fn cheap_subagents_are_kept_and_off_by_default() {
        let j = serde_json::to_string(&Config::default()).unwrap();
        assert!(!j.contains("cheapSubagents"), "{j}");
        let mut c = Config::default();
        c.cheap_subagents.mode = CHEAP_MODE_ON.into();
        c.cheap_subagents
            .models
            .insert("claude".into(), "haiku".into());
        let j = serde_json::to_string(&c).unwrap();
        assert!(
            j.contains(r#""cheapSubagents":{"mode":"on","models":{"claude":"haiku"}}"#),
            "{j}"
        );
        let back: Config = serde_json::from_str(&j).unwrap();
        assert_eq!(back, c);
        let offered = ["sonnet".to_string(), "haiku".to_string()];
        let s = &c.cheap_subagents;
        assert_eq!(s.model_for("claude", &offered).as_deref(), Some("haiku"));
        assert_eq!(s.model_for("codex", &offered).as_deref(), Some("sonnet"));
        assert_eq!(s.model_for("claude", &[]), None);
        assert_eq!(
            CheapSubagents::default().model_for("claude", &offered),
            None
        );
    }

    // The conversation's view is kept as convoView, and left out while it's
    // Normal (""), so a config that never changed it reads as before.
    #[test]
    fn the_conversation_view_is_kept() {
        let j = serde_json::to_string(&Config::default()).unwrap();
        assert!(!j.contains("convoView"), "{j}");
        let c = Config {
            convo_view: "orchestrator".into(),
            ..Config::default()
        };
        let b = crate::json::to_vec(&c).unwrap();
        let s = String::from_utf8(b.clone()).unwrap();
        assert!(s.contains(r#""convoView":"orchestrator""#), "{s}");
        let back: Config = crate::json::from_slice(&b).unwrap();
        assert_eq!(back.convo_view, "orchestrator");
    }

    #[test]
    fn the_cache_and_its_knobs_as_set() {
        use rush_core::cachekeep::Settings;
        // A config that says nothing is today's rule.
        let c: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(c.cache_keep.settings(), Settings::default());
        assert!(c.cache_keep.subagents_on_for("claude"));
        assert!(c.cache_keep.ahead_for("claude"));
        let j = serde_json::to_string(&c).unwrap();
        assert!(!j.contains("cacheKeep"), "{j}");
        // config.json's cacheKeep: what decide gets, and the subagents'
        // switches for claude.
        let cases: &[(&str, Settings, bool, bool)] = &[
            (
                r#"{"minTokens":50000,"refreshes":3}"#,
                Settings {
                    min_context: 50_000,
                    max_bumps: 3,
                    ..Settings::default()
                },
                true,
                true,
            ),
            (
                r#"{"minutes":120,"compactAfter":60}"#,
                Settings {
                    keep_for: 120 * 60_000,
                    compact_after: 60 * 60_000,
                    ..Settings::default()
                },
                true,
                true,
            ),
            (r#"{"subagents":false}"#, Settings::default(), false, false),
            (r#"{"ahead":false}"#, Settings::default(), true, false),
            (
                r#"{"on":false,"harnesses":{"claude":false}}"#,
                Settings::default(),
                false,
                false,
            ),
            (r#"{"on":false}"#, Settings::default(), true, true),
        ];
        for (j, want, subs, ahead) in cases {
            let k: CacheKeep = serde_json::from_str(j).unwrap();
            assert_eq!(&k.settings(), want, "{j}");
            assert_eq!(k.subagents_on_for("claude"), *subs, "{j}");
            assert_eq!(k.ahead_for("claude"), *ahead, "{j}");
            // Written back, it reads the same.
            let back: CacheKeep =
                serde_json::from_str(&serde_json::to_string(&k).unwrap()).unwrap();
            assert_eq!(back, k, "{j}");
        }
    }

    #[test]
    fn the_guard_is_off_until_set() {
        let c = Config::default();
        assert!(!c.guard.settings().on());
        let j = serde_json::to_string(&c).unwrap();
        assert!(!j.contains("guard"), "{j}");
        let c: Config =
            serde_json::from_str(r#"{"guard":{"pace":true,"cap":4,"away":true}}"#).unwrap();
        let s = c.guard.settings();
        let p = s.pace.unwrap();
        assert_eq!((p.warn, p.trip, p.release), (1.5, 2.0, 1.2));
        assert_eq!(s.cap, 4);
        let a = s.away.unwrap();
        assert_eq!((a.after, a.cap), (20 * 60_000, 2));
        assert_eq!(s.move_gap, 6 * 3_600_000);
        let j = serde_json::to_string(&c).unwrap();
        assert!(
            j.contains(r#""guard":{"pace":true,"cap":4,"away":true}"#),
            "{j}"
        );
    }

    // Quick start is on until it's turned off, and turning it off sticks.
    #[test]
    fn quick_start_is_on_unless_turned_off() {
        for (j, want) in [
            ("{}", true),
            (r#"{"lean":true}"#, true),
            (r#"{"lean":false}"#, false),
        ] {
            let d: Dispatch = crate::json::from_slice(j.as_bytes()).unwrap();
            assert_eq!(d.quick_start(), want, "{j}");
        }
        let b = crate::json::to_vec(&Dispatch {
            lean: Some(false),
            ..Dispatch::default()
        })
        .unwrap();
        let d: Dispatch = crate::json::from_slice(&b).unwrap();
        assert!(!d.quick_start(), "turned off, saved, read back on");
    }

    // A split provider's key in its own harness keeps its own defaults,
    // starting from the plan's; every other route keeps them by its agent.
    #[test]
    fn start_on() {
        crate::agents::fake::register_fakes();
        let mut d = Dispatch::default();
        d.set_start_on(
            "ps",
            "ps",
            Start {
                model: "big".into(),
                ..Start::default()
            },
        );
        assert_eq!(
            d.start_on("ps-key", "ps").model,
            "big",
            "the key starts from the plan's"
        );
        d.set_start_on(
            "ps-key",
            "ps",
            Start {
                model: "small".into(),
                ..Start::default()
            },
        );
        assert_eq!(d.start_on("ps-key", "ps").model, "small");
        assert_eq!(
            d.start_on("ps", "ps").model,
            "big",
            "plan and key share defaults"
        );
        d.set_start_on(
            "ps-key",
            "ps-pb",
            Start {
                effort: "high".into(),
                ..Start::default()
            },
        );
        assert_eq!(
            d.start_for("ps-pb").effort,
            "high",
            "a rider's defaults are its agent's"
        );
    }

    // A second account with the same name is numbered; forgetting drops
    // only the one named.
    #[test]
    fn sign_ins() {
        let mut c = Config::default();
        c.note_sign_in(
            SignIn {
                kind: "codex".into(),
                id: "acct-1".into(),
                email: "me@example.com".into(),
                ..SignIn::default()
            },
            "",
        );
        let got = c.note_sign_in(
            SignIn {
                kind: "codex".into(),
                id: "acct-2".into(),
                email: "Me@example.org".into(),
                ..SignIn::default()
            },
            "",
        );
        assert_eq!(got.name, "Me-2");
        c.forget_sign_in("codex", "acct-1");
        assert_eq!(c.sign_ins_of("codex").len(), 1);
        assert!(c.note_login(
            Login {
                id: "a".into(),
                email: "x@y".into(),
                ..Login::default()
            },
            ""
        ));
        assert!(!c.note_login(
            Login {
                id: "a".into(),
                email: "x@y".into(),
                ..Login::default()
            },
            ""
        ));
        assert!(c.note_login(
            Login {
                id: "b".into(),
                email: "x@z".into(),
                ..Login::default()
            },
            ""
        ));
        assert_eq!(c.logins[1].name, "x-2");
    }
}
