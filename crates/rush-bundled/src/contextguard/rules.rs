//! The context guard's rules, as pure functions over what it keeps of a
//! session: each agent's reads, the files it was told were too big to
//! read whole, and its last shell command's run of identical failures.
//! The hook (hook.rs) reads the disk and the clock; nothing here does.
//! Rust-only: Go rush has no context guard.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// Below this many bytes a file is read again without a word: refusing
/// costs about what reading does.
pub const SMALL_FILE: u64 = 2 * 1024;
/// A whole read of a text file past this many bytes is refused once.
pub const BIG_FILE_BYTES: u64 = 48 * 1024;
/// A whole read of a text file past this many lines is refused once.
pub const BIG_FILE_LINES: u64 = 1000;
/// How many lines a read with no limit gets (Claude Code's Read).
pub const READ_LINES: u64 = 2000;
/// How many identical failures in a row before the next run is refused.
pub const REPEATS: u32 = 3;
/// How much of a failure's output, from its end, says whether two
/// failures were the same.
const TAIL_LINES: usize = 12;
/// Images an agent looks at before it's pointed to a contact sheet, and
/// again for every as many more.
pub const SHEET_AFTER: u32 = 8;
/// Image reads under way at once, this one too, that count as a batch.
pub const BATCH: usize = 3;
/// An image costing fewer tokens than this is read again without a word.
pub const SMALL_IMAGE_TOKENS: u64 = 256;
/// A read under way this long (seconds) is taken as never finished.
pub const LOOKING_FOR: u64 = 120;
/// A subagent whose context holds more than this many tokens isn't sent
/// another message: each one re-sends all of it.
pub const LANE_CAP: u64 = 150_000;
/// The model an Agent call that names none is given.
pub const AGENT_MODEL: &str = "sonnet";

/// Which rules are on, and their numbers as set (Settings › Usage ›
/// Context guard): each the constant above unless set otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rules {
    pub reread: bool,
    pub big_read: bool,
    pub repeat: bool,
    pub squeeze: bool,
    /// Below this many bytes a file is read again without a word.
    pub small_file: u64,
    /// A whole read past this many lines, or bytes, is refused once.
    pub big_lines: u64,
    pub big_bytes: u64,
    /// Identical failures in a row before the next run is refused.
    pub repeats: u32,
    /// Output past this many lines is cut to its first and last
    /// keep_lines (squeeze's CAP_LINES, KEEP_LINES).
    pub cap_lines: usize,
    pub keep_lines: usize,
    /// And output past this many bytes, to a third of them at each end
    /// (squeeze's CAP_BYTES).
    pub cap_bytes: usize,
    /// A message to a subagent past this many tokens of context is
    /// refused; 0: never.
    pub lane_cap: u64,
    /// An Agent call that names no model, of a Claude type with no model of
    /// its own, is given AGENT_MODEL.
    pub agent_model: bool,
    /// Images read as a smaller WebP copy, and pointed to a contact sheet.
    pub images: bool,
    /// The most visual tokens a copy costs (images::TOKENS).
    pub image_tokens: u32,
    /// Images looked at before the agent is pointed to a contact sheet.
    pub sheet_after: u32,
}

impl Rules {
    /// Every rule on, at its usual numbers.
    pub const ALL: Rules = Rules {
        reread: true,
        big_read: true,
        repeat: true,
        squeeze: true,
        small_file: SMALL_FILE,
        big_lines: BIG_FILE_LINES,
        big_bytes: BIG_FILE_BYTES,
        repeats: REPEATS,
        cap_lines: crate::contextguard::squeeze::CAP_LINES,
        keep_lines: crate::contextguard::squeeze::KEEP_LINES,
        cap_bytes: crate::contextguard::squeeze::CAP_BYTES,
        lane_cap: LANE_CAP,
        agent_model: true,
        images: true,
        image_tokens: crate::contextguard::images::TOKENS,
        sheet_after: SHEET_AFTER,
    };

    /// Every rule off.
    pub const NONE: Rules = Rules {
        reread: false,
        big_read: false,
        repeat: false,
        squeeze: false,
        images: false,
        lane_cap: 0,
        agent_model: false,
        ..Rules::ALL
    };

    pub fn any(&self) -> bool {
        self.reread
            || self.big_read
            || self.repeat
            || self.squeeze
            || self.images
            || self.lane_cap > 0
            || self.agent_model
    }
}

/// What the guard keeps of a session, by agent: "main", or a subagent's
/// id.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub agents: BTreeMap<String, Agent>,
}

/// What it keeps of one agent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Agent {
    /// The files it read and hasn't edited since, by path.
    pub reads: BTreeMap<String, Seen>,
    /// The files it was told once not to read whole.
    pub warned: BTreeSet<String>,
    /// Its last shell command's run of identical failures.
    pub bash: Option<Streak>,
    /// The images it looked at, by path (the original's, when it was shown
    /// a copy).
    pub images: BTreeMap<String, Looked>,
    /// Its image reads under way, by tool_use_id.
    pub looking: BTreeMap<String, Looking>,
    /// Images it looked at since its context last started over, and how
    /// many it had when it was last pointed to a contact sheet.
    pub looked: u32,
    pub nudged: u32,
    /// Whether the reads under way now were pointed to one already.
    pub batch_nudged: bool,
    /// The image it was last given a smaller copy of: asked for again
    /// straight after, it's read as it is.
    pub last_shrunk: String,
}

/// An image an agent looked at.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Looked {
    pub file: FileStat,
    /// When, as the agent's clock says it.
    pub at: String,
    /// Whether it saw it as it is, not a copy.
    pub full: bool,
    /// The tokens what it saw cost.
    pub tokens: u64,
}

/// An image read under way.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Looking {
    /// The image asked for.
    pub path: String,
    /// Whether it's being shown a copy.
    pub shrunk: bool,
    /// What it costs.
    pub tokens: u64,
    /// When it started, in seconds since 1970.
    pub since: u64,
}

/// What the guard says of an image read, before it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageStep {
    Refused(Refusal),
    /// Let through: with the copy in place of the image or not, and a
    /// word pointing to a contact sheet ("" for none).
    Read {
        shrink: bool,
        nudge: String,
    },
}

/// A read: the lines it covered, and the file as it was.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Seen {
    /// The first line read, from 1.
    pub start: u64,
    /// The line after the last read; None when it read to the end.
    pub end: Option<u64>,
    pub file: FileStat,
    /// When, as the agent's clock says it (14:03:12).
    pub at: String,
}

/// A file as the disk has it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileStat {
    pub size: u64,
    /// Its modification time, in nanoseconds since 1970.
    pub mtime: i128,
    /// Its lines and its content's hash, when it was cheap to read.
    pub lines: Option<u64>,
    pub hash: Option<u64>,
    /// Whether it's text: no NUL in its first bytes, and not an image, a
    /// PDF or a notebook.
    pub text: bool,
}

impl FileStat {
    /// Whether other is the same file, unchanged: same size and time, and
    /// the same content where both were hashed.
    pub fn same(&self, other: &FileStat) -> bool {
        self.size == other.size
            && self.mtime == other.mtime
            && match (self.hash, other.hash) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            }
    }
}

/// A shell command that failed the same way, again and again.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Streak {
    pub command: String,
    pub exit: String,
    pub tail: String,
    pub count: u32,
    /// Whether its next run was refused already.
    pub refused: bool,
}

/// How a shell call ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    /// It failed: its exit ("1", or "error" when none was said) and its
    /// output's end, normalised.
    Failed {
        exit: String,
        tail: String,
    },
    /// You stopped it: says nothing about the command.
    Interrupted,
}

/// A refused call: which rule, and what the agent is told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub rule: &'static str,
    pub why: String,
}

/// The lines a read asks for: from start (1-based) to end (exclusive),
/// None for the file's end. With no limit it gets READ_LINES lines, which
/// is the end when the file has no more.
pub fn span(offset: Option<u64>, limit: Option<u64>, lines: Option<u64>) -> (u64, Option<u64>) {
    let start = offset.filter(|&o| o > 0).unwrap_or(1);
    let end = start + limit.filter(|&l| l > 0).unwrap_or(READ_LINES);
    match lines {
        // The file ends inside the read.
        Some(n) if n < end => (start, None),
        _ => (start, Some(end)),
    }
}

/// Whether a read of (start, end) holds all of the asked (start, end).
pub fn covers(had: (u64, Option<u64>), asked: (u64, Option<u64>)) -> bool {
    had.0 <= asked.0
        && match (had.1, asked.1) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(h), Some(a)) => a <= h,
        }
}

fn lines_label(start: u64, end: Option<u64>) -> String {
    match end {
        None if start <= 1 => "all of it".into(),
        None => format!("lines {start} to the end"),
        Some(e) => format!("lines {start}-{}", e.saturating_sub(1)),
    }
}

/// What the guard says of a Read of path, before it runs: refused, or let
/// through (None). file is the file now; a refusal to read it whole is
/// given once per file, so the agent's asking again reads it.
pub fn read(
    agent: &mut Agent,
    rules: Rules,
    path: &str,
    offset: Option<u64>,
    limit: Option<u64>,
    file: &FileStat,
) -> Option<Refusal> {
    if !file.text {
        return None;
    }
    let whole = offset.is_none_or(|o| o <= 1) && limit.is_none_or(|l| l == 0);
    if rules.reread
        && file.size >= rules.small_file
        && let Some(seen) = agent.reads.get(path)
        && seen.file.same(file)
        && covers(
            (seen.start, seen.end),
            span(offset, limit, file.lines.or(seen.file.lines)),
        )
    {
        return Some(Refusal {
            rule: "reread",
            why: format!(
                "context-guard: {path} is unchanged since you read it at {} ({}). Use what that read gave you; \
                 it's still in your context. Once the file changes, or you edit it, it can be read again.",
                seen.at,
                lines_label(seen.start, seen.end)
            ),
        });
    }
    if rules.big_read && whole && !agent.warned.contains(path) {
        let big_bytes = file.size > rules.big_bytes;
        let big_lines = file.lines.is_some_and(|n| n > rules.big_lines);
        if big_bytes || big_lines {
            agent.warned.insert(path.to_string());
            let size = match file.lines {
                Some(n) => format!("{n} lines, {} KB", file.size.div_ceil(1024)),
                None => format!("{} KB", file.size.div_ceil(1024)),
            };
            return Some(Refusal {
                rule: "big-read",
                why: format!(
                    "context-guard: {path} is {size}: read whole, all of it stays in your context. \
                     Find the part you need first (`rg -n <pattern> {path}`), then read it with offset and limit. \
                     If you do need all of it, ask again: the next whole read goes through."
                ),
            });
        }
    }
    None
}

/// What the guard says of a Read of the image at path, before it runs: a
/// re-read refused, or let through, as a smaller copy where one is made
/// (copy: its tokens), with a word on contact sheets once the agent has
/// looked at many, or reads several at once. tokens is what the image
/// costs as it is; id the read's tool_use_id; now in seconds.
#[allow(clippy::too_many_arguments)]
pub fn image(
    agent: &mut Agent,
    rules: Rules,
    path: &str,
    file: &FileStat,
    tokens: u64,
    copy: Option<u64>,
    id: &str,
    now: u64,
) -> ImageStep {
    agent
        .looking
        .retain(|_, l| now.saturating_sub(l.since) < LOOKING_FOR);
    if agent.looking.is_empty() {
        agent.batch_nudged = false;
    }
    let had = agent.images.get(path).filter(|s| s.file.same(file));
    // Shown a copy, and asking again straight after: it wants it as it is.
    let insist = had.is_some_and(|s| !s.full) && agent.last_shrunk == path;
    if rules.reread
        && !insist
        && let Some(seen) = had
        && seen.tokens.max(tokens) >= SMALL_IMAGE_TOKENS
    {
        return ImageStep::Refused(Refusal {
            rule: "reread",
            why: format!(
                "context-guard: {path} is unchanged since you looked at it at {}. The image is still in your context: \
                 look back at it there rather than paying for it again. Once it changes, it can be read again.",
                seen.at
            ),
        });
    }
    let shrink = rules.images && copy.is_some() && !insist;
    agent.last_shrunk = if shrink {
        path.to_string()
    } else {
        String::new()
    };
    let others = agent.looking.len();
    agent.looking.insert(
        id.to_string(),
        Looking {
            path: path.to_string(),
            shrunk: shrink,
            tokens: if shrink {
                copy.unwrap_or(tokens)
            } else {
                tokens
            },
            since: now,
        },
    );
    let mut nudge = String::new();
    if rules.images {
        let count = agent.looked + others as u32 + 1;
        if others + 1 >= BATCH && !agent.batch_nudged {
            agent.batch_nudged = true;
            agent.nudged = count;
            nudge = sheet_nudge(&format!("that's {} images read at once", others + 1));
        } else if count > rules.sheet_after && count >= agent.nudged + rules.sheet_after {
            agent.nudged = count;
            nudge = sheet_nudge(&format!(
                "that's {count} images you've looked at in this conversation"
            ));
        }
    }
    ImageStep::Read { shrink, nudge }
}

/// The word pointing an agent to a contact sheet: a nudge, not a refusal.
pub fn sheet_nudge(what: &str) -> String {
    format!(
        "context-guard: {what}. Each one stays in your context and is sent again with every request. To look over \
         several, put them on one contact sheet: mcp__rush__contact_sheet with their paths (or `rush contact-sheet \
         <image>…` in a shell) gives one image with each captioned by its file name, for about what one screenshot \
         costs. Read an image alone when you need its detail."
    )
}

/// Takes note of an image read that went through: id's, else one of path
/// as it is.
pub fn image_done(agent: &mut Agent, path: &str, id: &str, file: FileStat, tokens: u64, at: &str) {
    let l = agent.looking.remove(id);
    if agent.looking.is_empty() {
        agent.batch_nudged = false;
    }
    agent.looked += 1;
    let (path, full, tokens) = match l {
        Some(l) => (l.path, !l.shrunk, l.tokens),
        None => (path.to_string(), true, tokens),
    };
    agent.images.insert(
        path,
        Looked {
            file,
            at: at.to_string(),
            full,
            tokens,
        },
    );
}

/// The image a read under way was asked for, when it was shown a copy
/// or not.
pub fn image_asked(agent: &Agent, id: &str) -> Option<String> {
    agent.looking.get(id).map(|l| l.path.clone())
}

/// Takes note of a Read of path that went through.
pub fn read_done(
    agent: &mut Agent,
    path: &str,
    offset: Option<u64>,
    limit: Option<u64>,
    file: FileStat,
    at: &str,
) {
    if !file.text {
        return;
    }
    let (start, end) = span(offset, limit, file.lines);
    // A smaller read inside one the agent already has adds nothing.
    if let Some(s) = agent.reads.get(path)
        && s.file.same(&file)
        && covers((s.start, s.end), (start, end))
    {
        return;
    }
    agent.reads.insert(
        path.to_string(),
        Seen {
            start,
            end,
            file,
            at: at.to_string(),
        },
    );
}

/// The agent changed path (or tried to): its earlier read no longer
/// stands, and its failing command may now go differently.
pub fn edited(agent: &mut Agent, path: &str) {
    agent.reads.remove(path);
    agent.images.remove(path);
    agent.bash = None;
}

/// The agent's context was compacted or cleared: it no longer has what it
/// read.
pub fn forgot(agent: &mut Agent) {
    agent.reads.clear();
    agent.images.clear();
    agent.last_shrunk.clear();
    agent.looked = 0;
    agent.nudged = 0;
}

/// A command as it's compared: its words, single spaced.
pub fn normalise_command(command: &str) -> String {
    command.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What the guard says of a shell call, before it runs.
pub fn bash(agent: &mut Agent, rules: Rules, command: &str) -> Option<Refusal> {
    if !rules.repeat {
        return None;
    }
    let cmd = normalise_command(command);
    let s = agent.bash.as_mut()?;
    if s.command != cmd || s.count < rules.repeats {
        return None;
    }
    if s.refused {
        // Asked again straight after: the agent knows something changed
        // that rush can't see.
        agent.bash = None;
        return None;
    }
    s.refused = true;
    let exit = if s.exit == "error" {
        "an error".to_string()
    } else {
        format!("exit {}", s.exit)
    };
    Some(Refusal {
        rule: "repeat-fail",
        why: format!(
            "context-guard: this command failed the same way {} times in a row ({exit}, the same output), with no edit \
             in between. Running it again will fail again: change something first (the code, the command, its \
             inputs), or read its output above. If something changed that rush can't see, run it again.",
            s.count
        ),
    })
}

/// Takes note of how a shell call ended.
pub fn bash_done(agent: &mut Agent, command: &str, outcome: Outcome) {
    let cmd = normalise_command(command);
    match outcome {
        Outcome::Interrupted => {}
        Outcome::Ok => agent.bash = None,
        Outcome::Failed { exit, tail } => match agent.bash.as_mut() {
            Some(s) if s.command == cmd && s.exit == exit && s.tail == tail => {
                s.count += 1;
                s.refused = false;
            }
            _ => {
                agent.bash = Some(Streak {
                    command: cmd,
                    exit,
                    tail,
                    count: 1,
                    refused: false,
                })
            }
        },
    }
}

/// How a failed shell call ended, from the error its harness gave: Claude
/// Code's starts "Exit code N".
pub fn failure(error: &str) -> Outcome {
    let text = crate::contextguard::squeeze::strip_ansi(error);
    let mut exit = "error".to_string();
    let mut body = text.as_str();
    if let Some(first) = text.lines().next()
        && let Some(n) = first.trim().strip_prefix("Exit code ")
        && n.trim().parse::<i64>().is_ok()
    {
        exit = n.trim().to_string();
        body = &text[first.len()..];
    }
    Outcome::Failed {
        exit,
        tail: tail(body),
    }
}

/// The end of a command's output, so two failures that differ only in
/// timings, ids or temporary names compare the same: its last lines, digits
/// as 0, spaces single.
pub fn tail(output: &str) -> String {
    let lines: Vec<&str> = output.lines().filter(|l| !l.trim().is_empty()).collect();
    let from = lines.len().saturating_sub(TAIL_LINES);
    lines[from..]
        .iter()
        .map(|l| {
            let mut out = String::with_capacity(l.len());
            let mut digit = false;
            for c in l.split_whitespace().collect::<Vec<_>>().join(" ").chars() {
                if c.is_ascii_digit() {
                    if !digit {
                        out.push('0');
                    }
                    digit = true;
                } else {
                    digit = false;
                    out.push(c);
                }
            }
            out
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// What the guard says of a message to a subagent (agent: its name or
/// id) whose context holds tokens: refused past the cap, as each message
/// re-sends all of it; None to let it through, or when it isn't known (0).
pub fn lane(rules: Rules, agent: &str, tokens: u64) -> Option<Refusal> {
    if rules.lane_cap == 0 || tokens <= rules.lane_cap {
        return None;
    }
    Some(Refusal {
        rule: "lane-cap",
        why: format!(
            "context-guard: {agent} is at {}k context; every resume re-sends all of it. Start a fresh agent \
             with a short brief instead.",
            (tokens + 500) / 1000
        ),
    })
}

/// How many tokens a Claude Code transcript's newest request sent (its
/// input, cache writes and cache reads), from the transcript's end; None
/// when no request in it says. A first line cut short is passed over.
pub fn context_tokens(transcript: &str) -> Option<u64> {
    for line in transcript.lines().rev() {
        if !line.contains("\"usage\"") || !line.contains("\"assistant\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if v["type"] != "assistant" {
            continue;
        }
        let u = &v["message"]["usage"];
        if !u.is_object() {
            continue;
        }
        let n = |k: &str| u[k].as_u64().unwrap_or(0);
        return Some(
            n("input_tokens") + n("cache_creation_input_tokens") + n("cache_read_input_tokens"),
        );
    }
    None
}

/// What a subagent type is to the model rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentType {
    /// One of Claude Code's own, or a definition of yours, that names no
    /// model: it would run on the session's.
    Unset,
    /// A definition that names its own model, a model's own type (opus,
    /// sonnet, haiku, fable…), or one that isn't Claude's (rush's other
    /// models, a plugin's): left as it is.
    Own,
}

/// Claude Code's own subagent types that run on the session's model.
pub const UNSET_TYPES: &[&str] = &["", "general-purpose", "Plan", "claude"];

/// The types that are a model, or run on a model of their own: never
/// given another.
pub const MODEL_TYPES: &[&str] = &["opus", "opus-1m", "fable", "sonnet", "haiku", "Explore"];

/// The model the guard gives an Agent call (its tool_input) that names
/// none, when its type (as the hook found it) runs on the session's: None
/// to leave it as it is.
pub fn agent_model(
    rules: Rules,
    input: &serde_json::Value,
    kind: AgentType,
) -> Option<&'static str> {
    if !rules.agent_model || kind != AgentType::Unset {
        return None;
    }
    let model = input.get("model").and_then(|m| m.as_str()).unwrap_or("");
    if !model.trim().is_empty() {
        return None;
    }
    let t = input
        .get("subagent_type")
        .and_then(|t| t.as_str())
        .unwrap_or("");
    if MODEL_TYPES.contains(&t) {
        return None;
    }
    Some(AGENT_MODEL)
}

/// Whether an agent definition (its .md, frontmatter first) names a model
/// of its own: "inherit", or none, runs on the session's.
pub fn names_model(def: &str) -> bool {
    let mut lines = def.lines();
    if lines.next().map(str::trim) != Some("---") {
        return false;
    }
    for l in lines {
        let l = l.trim();
        if l == "---" {
            break;
        }
        if let Some(v) = l.strip_prefix("model:") {
            let v = v.trim().trim_matches(['"', '\'']);
            return !v.is_empty() && v != "inherit";
        }
    }
    false
}

/// The tool_use id of the newest Agent call in a transcript that named its
/// run name; None when there's none.
pub fn call_named(transcript: &str, name: &str) -> Option<String> {
    let quoted = serde_json::to_string(name).ok()?;
    for line in transcript.lines().rev() {
        if !line.contains("\"tool_use\"") || !line.contains(&quoted) {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let Some(blocks) = v["message"]["content"].as_array() else {
            continue;
        };
        for b in blocks.iter().rev() {
            if b["type"] == "tool_use"
                && (b["name"] == "Agent" || b["name"] == "Task")
                && b["input"]["name"] == name
                && let Some(id) = b["id"].as_str()
            {
                return Some(id.to_string());
            }
        }
    }
    None
}

/// The name the Agent call with tool_use id call gave its run; None when
/// it gave none.
pub fn call_name(transcript: &str, call: &str) -> Option<String> {
    let quoted = serde_json::to_string(call).ok()?;
    for line in transcript.lines().rev() {
        if !line.contains("\"tool_use\"") || !line.contains(&quoted) {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        for b in v["message"]["content"].as_array().into_iter().flatten() {
            if b["type"] == "tool_use"
                && b["id"] == call
                && let Some(n) = b["input"]["name"].as_str().filter(|n| !n.is_empty())
            {
                return Some(n.to_string());
            }
        }
    }
    None
}

const MID_TURN: &str = "The user sent a new message while you were working:";

/// What a transcript line says as the user, if it is a real user message:
/// its text, or what a tool result carries after Claude Code's "The user
/// sent a new message while you were working:". A plain tool result is not.
fn user_text(v: &serde_json::Value) -> Option<String> {
    if v["type"] != "user" {
        return None;
    }
    let mut out = String::new();
    let mut add = |s: &str| {
        out.push_str(s);
        out.push('\n');
    };
    match &v["message"]["content"] {
        serde_json::Value::String(s) => add(s),
        serde_json::Value::Array(blocks) => {
            for b in blocks {
                if b["type"] == "text" {
                    add(b["text"].as_str().unwrap_or(""));
                } else if b["type"] == "tool_result" {
                    let mut text = String::new();
                    match &b["content"] {
                        serde_json::Value::String(s) => text.push_str(s),
                        serde_json::Value::Array(inner) => {
                            for i in inner {
                                text.push_str(i["text"].as_str().unwrap_or(""));
                                text.push('\n');
                            }
                        }
                        _ => {}
                    }
                    if let Some((_, said)) = text.split_once(MID_TURN) {
                        add(said);
                    }
                }
            }
        }
        _ => {}
    }
    (!out.trim().is_empty()).then_some(out)
}

/// Whether the newest real user message in a transcript's tail names any
/// of names (an agent id or a run name; empty ones don't count). Older
/// messages don't count; a first line cut short is passed over.
pub fn user_named(transcript: &str, names: &[String]) -> bool {
    for line in transcript.lines().rev() {
        if !line.contains("\"user\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if let Some(t) = user_text(&v) {
            return names
                .iter()
                .any(|n| !n.is_empty() && t.contains(n.as_str()));
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines a read covers: its first, and the one after its last.
    type Span = (u64, Option<u64>);
    /// A big-read case: what, the file, offset, limit, the rule refusing.
    type BigCase = (
        &'static str,
        FileStat,
        Option<u64>,
        Option<u64>,
        Option<&'static str>,
    );

    fn file(size: u64, mtime: i128, lines: Option<u64>) -> FileStat {
        FileStat {
            size,
            mtime,
            lines,
            hash: Some(size ^ 7),
            text: true,
        }
    }

    #[test]
    fn spans() {
        // offset, limit, the file's lines; the lines read.
        type Case = (Option<u64>, Option<u64>, Option<u64>, Span);
        let cases: &[Case] = &[
            (None, None, Some(100), (1, None)),
            (None, None, Some(5000), (1, Some(2001))),
            (None, None, None, (1, Some(2001))),
            (Some(0), Some(0), Some(10), (1, None)),
            (Some(10), Some(20), Some(100), (10, Some(30))),
            (Some(90), Some(20), Some(100), (90, None)),
            (Some(10), None, Some(100), (10, None)),
        ];
        for &(o, l, n, want) in cases {
            assert_eq!(span(o, l, n), want, "span({o:?}, {l:?}, {n:?})");
        }
    }

    #[test]
    fn coverage() {
        let cases: &[(Span, Span, bool)] = &[
            ((1, None), (1, None), true),
            ((1, None), (50, Some(60)), true),
            ((1, Some(100)), (1, Some(100)), true),
            ((1, Some(100)), (10, Some(50)), true),
            ((1, Some(100)), (10, Some(101)), false),
            ((10, Some(100)), (1, Some(50)), false),
            ((1, Some(100)), (1, None), false),
        ];
        for &(had, asked, want) in cases {
            assert_eq!(covers(had, asked), want, "covers({had:?}, {asked:?})");
        }
    }

    /// One step of a re-read story: a read asked (offset, limit) of the file
    /// as it is, whether it's refused, and whether it then went through.
    struct Step {
        what: &'static str,
        offset: Option<u64>,
        limit: Option<u64>,
        file: FileStat,
        edit_first: bool,
        forget_first: bool,
        refused: Option<&'static str>,
    }

    fn step(what: &'static str, file: FileStat, refused: Option<&'static str>) -> Step {
        Step {
            what,
            offset: None,
            limit: None,
            file,
            edit_first: false,
            forget_first: false,
            refused,
        }
    }

    #[test]
    fn rereads() {
        let f = file(10_000, 1, Some(300));
        let stories: Vec<(&str, Vec<Step>)> = vec![
            (
                "unchanged whole file read again",
                vec![
                    step("first", f.clone(), None),
                    step("again", f.clone(), Some("reread")),
                ],
            ),
            (
                "a part of a file read whole",
                vec![
                    step("whole", f.clone(), None),
                    Step {
                        offset: Some(20),
                        limit: Some(40),
                        ..step("part", f.clone(), Some("reread"))
                    },
                ],
            ),
            (
                "more than the part read before",
                vec![
                    Step {
                        offset: Some(20),
                        limit: Some(40),
                        ..step("part", f.clone(), None)
                    },
                    Step {
                        offset: Some(20),
                        limit: Some(80),
                        ..step("more", f.clone(), None)
                    },
                    Step {
                        offset: Some(30),
                        limit: Some(10),
                        ..step("inside the more", f.clone(), Some("reread"))
                    },
                ],
            ),
            (
                "changed on disk",
                vec![
                    step("first", f.clone(), None),
                    step("touched", file(10_000, 2, Some(300)), None),
                ],
            ),
            (
                "same size and time, other content",
                vec![
                    step("first", f.clone(), None),
                    step(
                        "rewritten",
                        FileStat {
                            hash: Some(1),
                            ..f.clone()
                        },
                        None,
                    ),
                ],
            ),
            (
                "edited by the agent",
                vec![
                    step("first", f.clone(), None),
                    Step {
                        edit_first: true,
                        ..step("after its edit", f.clone(), None)
                    },
                ],
            ),
            (
                "after a compaction",
                vec![
                    step("first", f.clone(), None),
                    Step {
                        forget_first: true,
                        ..step("after compact", f.clone(), None)
                    },
                ],
            ),
            (
                "small files go through",
                vec![
                    step("first", file(1500, 1, Some(40)), None),
                    step("again", file(1500, 1, Some(40)), None),
                ],
            ),
            (
                "not text",
                vec![
                    step(
                        "image",
                        FileStat {
                            text: false,
                            ..f.clone()
                        },
                        None,
                    ),
                    step(
                        "image again",
                        FileStat {
                            text: false,
                            ..f.clone()
                        },
                        None,
                    ),
                ],
            ),
        ];
        for (story, steps) in stories {
            let mut a = Agent::default();
            for s in steps {
                if s.edit_first {
                    edited(&mut a, "/w/f.rs");
                }
                if s.forget_first {
                    forgot(&mut a);
                }
                let got = read(&mut a, Rules::ALL, "/w/f.rs", s.offset, s.limit, &s.file);
                assert_eq!(
                    got.as_ref().map(|r| r.rule),
                    s.refused,
                    "{story}: {}: {got:?}",
                    s.what
                );
                if got.is_none() {
                    read_done(&mut a, "/w/f.rs", s.offset, s.limit, s.file, "14:03:12");
                }
            }
        }
    }

    #[test]
    fn reread_says_when() {
        let mut a = Agent::default();
        let f = file(10_000, 1, Some(300));
        read_done(&mut a, "/w/f.rs", None, None, f.clone(), "14:03:12");
        let r = read(&mut a, Rules::ALL, "/w/f.rs", None, None, &f).unwrap();
        assert_eq!(
            r.why,
            "context-guard: /w/f.rs is unchanged since you read it at 14:03:12 (all of it). Use what that read gave \
             you; it's still in your context. Once the file changes, or you edit it, it can be read again."
        );
        let off = Rules {
            reread: false,
            ..Rules::ALL
        };
        assert_eq!(read(&mut a, off, "/w/f.rs", None, None, &f), None);
    }

    #[test]
    fn big_reads() {
        let cases: Vec<BigCase> = vec![
            (
                "many lines",
                file(40_000, 1, Some(1500)),
                None,
                None,
                Some("big-read"),
            ),
            (
                "many bytes",
                file(200_000, 1, None),
                None,
                None,
                Some("big-read"),
            ),
            ("small", file(40_000, 1, Some(900)), None, None, None),
            (
                "a part",
                file(200_000, 1, Some(5000)),
                Some(1),
                Some(100),
                None,
            ),
            (
                "from an offset",
                file(200_000, 1, Some(5000)),
                Some(200),
                None,
                None,
            ),
            (
                "a PDF",
                FileStat {
                    text: false,
                    ..file(900_000, 1, None)
                },
                None,
                None,
                None,
            ),
        ];
        for (what, f, o, l, want) in cases {
            let mut a = Agent::default();
            let got = read(&mut a, Rules::ALL, "/w/big.log", o, l, &f);
            assert_eq!(got.as_ref().map(|r| r.rule), want, "{what}: {got:?}");
            // Asked again, it goes through.
            assert_eq!(
                read(&mut a, Rules::ALL, "/w/big.log", o, l, &f),
                None,
                "{what} again"
            );
        }
        let mut a = Agent::default();
        let r = read(
            &mut a,
            Rules::ALL,
            "/w/big.log",
            None,
            None,
            &file(40_000, 1, Some(1500)),
        )
        .unwrap();
        assert_eq!(
            r.why,
            "context-guard: /w/big.log is 1500 lines, 40 KB: read whole, all of it stays in your context. Find the \
             part you need first (`rg -n <pattern> /w/big.log`), then read it with offset and limit. If you do need \
             all of it, ask again: the next whole read goes through."
        );
    }

    fn failed(exit: &str, tail: &str) -> Outcome {
        Outcome::Failed {
            exit: exit.into(),
            tail: tail.into(),
        }
    }

    enum Ev {
        Run(&'static str, Outcome),
        Edit,
        Ask(&'static str, bool),
    }

    #[test]
    fn repeat_failures() {
        use Ev::*;
        let f = || failed("1", "error: x");
        let stories: Vec<(&str, Vec<Ev>)> = vec![
            (
                "three the same, the fourth refused, the fifth goes",
                vec![
                    Run("cargo test", f()),
                    Run("cargo  test", f()),
                    Ask("cargo test", false),
                    Run("cargo test\n", f()),
                    Ask("cargo test", true),
                    Ask("cargo   test", false),
                ],
            ),
            (
                "an edit between",
                vec![
                    Run("cargo test", f()),
                    Run("cargo test", f()),
                    Edit,
                    Run("cargo test", f()),
                    Ask("cargo test", false),
                ],
            ),
            (
                "a different output",
                vec![
                    Run("cargo test", f()),
                    Run("cargo test", failed("1", "error: y")),
                    Run("cargo test", f()),
                    Ask("cargo test", false),
                ],
            ),
            (
                "a different exit",
                vec![
                    Run("make", failed("2", "x")),
                    Run("make", failed("1", "x")),
                    Run("make", failed("1", "x")),
                    Ask("make", false),
                ],
            ),
            (
                "another command between",
                vec![
                    Run("cargo test", f()),
                    Run("cargo test", f()),
                    Run("ls", Outcome::Ok),
                    Run("cargo test", f()),
                    Ask("cargo test", false),
                ],
            ),
            (
                "an interrupt counts for nothing",
                vec![
                    Run("cargo test", f()),
                    Run("cargo test", f()),
                    Run("cargo test", Outcome::Interrupted),
                    Run("cargo test", f()),
                    Ask("ls", false),
                    Ask("cargo test", true),
                ],
            ),
            (
                "a success clears it",
                vec![
                    Run("cargo test", f()),
                    Run("cargo test", f()),
                    Run("cargo test", Outcome::Ok),
                    Run("cargo test", f()),
                    Ask("cargo test", false),
                ],
            ),
        ];
        for (story, evs) in stories {
            let mut a = Agent::default();
            for (i, e) in evs.into_iter().enumerate() {
                match e {
                    Run(c, o) => bash_done(&mut a, c, o),
                    Edit => edited(&mut a, "/w/x.rs"),
                    Ask(c, want) => {
                        let got = bash(&mut a, Rules::ALL, c);
                        assert_eq!(got.is_some(), want, "{story}: step {i}: {got:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn failures_and_tails() {
        let cases: &[(&str, Outcome)] = &[
            (
                "Exit code 101\nerror: test failed, to rerun pass `--lib`",
                failed("101", "error: test failed, to rerun pass `--lib`"),
            ),
            (
                "Exit code 1\n\x1b[31mFAILED\x1b[0m in 0.53s (pid 4411)",
                failed("1", "FAILED in 0.0s (pid 0)"),
            ),
            (
                "command not found: foo",
                failed("error", "command not found: foo"),
            ),
        ];
        for (error, want) in cases {
            assert_eq!(&failure(error), want, "failure({error:?})");
        }
        // Timings and ids don't make two failures different.
        assert_eq!(
            failure("Exit code 1\ntest result: FAILED. 3 passed; 1 failed; finished in 1.20s"),
            failure("Exit code 1\ntest result: FAILED. 3 passed; 1 failed; finished in 0.97s")
        );
    }
    #[test]
    fn numbers_as_set() {
        // The smallest file a re-read is refused for: size, the setting,
        // refused.
        let cases: &[(u64, u64, bool)] = &[
            (2 * 1024, SMALL_FILE, true),
            (2 * 1024 - 1, SMALL_FILE, false),
            (1024, 1024, true),
            (6 * 1024, 8 * 1024, false),
        ];
        for &(size, small_file, want) in cases {
            let rules = Rules {
                small_file,
                ..Rules::ALL
            };
            let f = file(size, 1, Some(10));
            let mut a = Agent::default();
            read_done(&mut a, "/w/f.rs", None, None, f.clone(), "14:03:12");
            let got = read(&mut a, rules, "/w/f.rs", None, None, &f);
            assert_eq!(got.is_some(), want, "{size} under {small_file}: {got:?}");
        }
        // What counts as huge: the file's lines and bytes, the setting's.
        let cases: &[(u64, u64, u64, u64, bool)] = &[
            (1001, 4096, BIG_FILE_LINES, BIG_FILE_BYTES, true),
            (1000, 4096, BIG_FILE_LINES, BIG_FILE_BYTES, false),
            (600, 4096, 500, 24 * 1024, true),
            (1500, 60 * 1024, 2000, 96 * 1024, false),
            (100, 30 * 1024, 500, 24 * 1024, true),
        ];
        for &(lines, size, big_lines, big_bytes, want) in cases {
            let rules = Rules {
                big_lines,
                big_bytes,
                ..Rules::ALL
            };
            let mut a = Agent::default();
            let got = read(
                &mut a,
                rules,
                "/w/big.log",
                None,
                None,
                &file(size, 1, Some(lines)),
            );
            assert_eq!(got.is_some(), want, "{lines} lines, {size} B: {got:?}");
        }
        // Failures in a row before the next run is refused: the setting,
        // the failures, refused.
        let cases: &[(u32, u32, bool)] = &[
            (3, 3, true),
            (3, 2, false),
            (2, 2, true),
            (5, 4, false),
            (5, 5, true),
        ];
        for &(repeats, runs, want) in cases {
            let rules = Rules {
                repeats,
                ..Rules::ALL
            };
            let mut a = Agent::default();
            for _ in 0..runs {
                bash_done(&mut a, "cargo test", failed("1", "boom"));
            }
            let got = bash(&mut a, rules, "cargo test");
            assert_eq!(got.is_some(), want, "{repeats} set, {runs} failed: {got:?}");
        }
    }

    /// An image's reads in a row: whether each is refused, shown a copy,
    /// or as it is.
    #[test]
    fn image_rereads() {
        #[derive(Debug, PartialEq)]
        enum Got {
            Refused,
            Copy,
            Whole,
        }
        let img = FileStat {
            size: 900_000,
            mtime: 1,
            text: false,
            ..FileStat::default()
        };
        let changed = FileStat {
            mtime: 2,
            ..img.clone()
        };
        // What happens between reads: (the file, a copy's tokens, what it
        // gets).
        type Case = (&'static str, Vec<(FileStat, Option<u64>, Got)>);
        let cases: Vec<Case> = vec![
            (
                "copy, then asked again, then refused",
                vec![
                    (img.clone(), Some(1568), Got::Copy),
                    (img.clone(), Some(1568), Got::Whole),
                    (img.clone(), Some(1568), Got::Refused),
                ],
            ),
            (
                "no copy: refused the second time",
                vec![
                    (img.clone(), None, Got::Whole),
                    (img.clone(), None, Got::Refused),
                ],
            ),
            (
                "changed since: read again",
                vec![
                    (img.clone(), Some(1568), Got::Copy),
                    (changed.clone(), Some(1568), Got::Copy),
                    (changed.clone(), Some(1568), Got::Whole),
                    (changed.clone(), Some(1568), Got::Refused),
                ],
            ),
        ];
        for (what, reads) in cases {
            let mut a = Agent::default();
            for (i, (file, copy, want)) in reads.into_iter().enumerate() {
                let id = format!("t{i}");
                let got = match image(&mut a, Rules::ALL, "/s.png", &file, 4784, copy, &id, 100) {
                    ImageStep::Refused(r) => {
                        assert!(
                            r.why
                                .contains("is unchanged since you looked at it at 14:03:12"),
                            "{}",
                            r.why
                        );
                        Got::Refused
                    }
                    ImageStep::Read { shrink: true, .. } => Got::Copy,
                    ImageStep::Read { shrink: false, .. } => Got::Whole,
                };
                assert_eq!(got, want, "{what}: read {}", i + 1);
                if got != Got::Refused {
                    image_done(&mut a, "/copy.webp", &id, file, 4784, "14:03:12");
                }
            }
        }
        // A tiny image is never refused; a compaction forgets them all.
        let mut a = Agent::default();
        for i in 0..3 {
            let id = format!("t{i}");
            let got = image(&mut a, Rules::ALL, "/i.png", &img, 20, None, &id, 100);
            assert_eq!(
                got,
                ImageStep::Read {
                    shrink: false,
                    nudge: String::new()
                }
            );
            image_done(&mut a, "/i.png", &id, img.clone(), 20, "14:03:12");
        }
        image(&mut a, Rules::ALL, "/s.png", &img, 4784, None, "x", 100);
        image_done(&mut a, "/s.png", "x", img.clone(), 4784, "14:03:12");
        forgot(&mut a);
        assert!(matches!(
            image(&mut a, Rules::ALL, "/s.png", &img, 4784, None, "y", 100),
            ImageStep::Read { .. }
        ));
        // A read under way that never finished is let go of.
        let mut a = Agent::default();
        image(&mut a, Rules::ALL, "/a.png", &img, 20, None, "a", 100);
        image(&mut a, Rules::ALL, "/b.png", &img, 20, None, "b", 100);
        let ImageStep::Read { nudge, .. } = image(
            &mut a,
            Rules::ALL,
            "/c.png",
            &img,
            20,
            None,
            "c",
            100 + LOOKING_FOR,
        ) else {
            panic!("refused");
        };
        assert_eq!(nudge, "", "the two before are long gone");
    }

    #[test]
    fn lanes_past_the_cap() {
        // The cap, the lane's tokens; the words of the refusal, or None.
        let cases: &[(u64, u64, Option<&str>)] = &[
            (LANE_CAP, 0, None),
            (LANE_CAP, 120_000, None),
            (LANE_CAP, 150_000, None),
            (
                LANE_CAP,
                150_001,
                Some(
                    "context-guard: lane-a is at 150k context; every resume re-sends all of it. Start a fresh \
                     agent with a short brief instead.",
                ),
            ),
            (
                100_000,
                231_600,
                Some(
                    "context-guard: lane-a is at 232k context; every resume re-sends all of it. Start a fresh \
                     agent with a short brief instead.",
                ),
            ),
            (250_000, 231_600, None),
            // Off.
            (0, 900_000, None),
        ];
        for &(cap, tokens, want) in cases {
            let rules = Rules {
                lane_cap: cap,
                ..Rules::ALL
            };
            let got = lane(rules, "lane-a", tokens);
            assert_eq!(got.as_ref().map(|r| r.why.as_str()), want, "{cap} {tokens}");
            if let Some(r) = got {
                assert_eq!(r.rule, "lane-cap");
            }
        }
    }

    #[test]
    fn context_from_a_transcript() {
        let a = |i: u64, cw: u64, cr: u64| {
            format!(
                r#"{{"type":"assistant","message":{{"usage":{{"input_tokens":{i},"cache_creation_input_tokens":{cw},"cache_read_input_tokens":{cr},"output_tokens":9}}}}}}"#
            )
        };
        let user = r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"\"usage\" assistant"}]}}"#;
        let cases: Vec<(&str, String, Option<u64>)> = vec![
            ("empty", String::new(), None),
            ("one request", a(2, 300, 1000), Some(1302)),
            (
                "the newest request counts",
                [a(1, 1, 1), a(5, 0, 200_000)].join("\n"),
                Some(200_005),
            ),
            (
                "a tool result after it says nothing",
                [a(5, 0, 200_000), user.into()].join("\n"),
                Some(200_005),
            ),
            (
                "a first line cut short is passed over",
                r#"x","type":"assistant","message":{"usage":{"input_tokens":3}}}"#.to_string()
                    + "\n"
                    + user,
                None,
            ),
        ];
        for (what, text, want) in cases {
            assert_eq!(context_tokens(&text), want, "{what}");
        }
    }

    #[test]
    fn agent_models() {
        use serde_json::json;
        // The call's input, its type as the hook found it, the rules; the
        // model it's given.
        let off = Rules {
            agent_model: false,
            ..Rules::ALL
        };
        let cases: Vec<(&str, serde_json::Value, AgentType, Rules, Option<&str>)> = vec![
            (
                "general-purpose, no model",
                json!({"subagent_type": "general-purpose", "prompt": "x"}),
                AgentType::Unset,
                Rules::ALL,
                Some("sonnet"),
            ),
            (
                "no type at all",
                json!({"prompt": "x"}),
                AgentType::Unset,
                Rules::ALL,
                Some("sonnet"),
            ),
            (
                "an empty model is none",
                json!({"subagent_type": "Plan", "model": " "}),
                AgentType::Unset,
                Rules::ALL,
                Some("sonnet"),
            ),
            (
                "a model asked for is kept",
                json!({"subagent_type": "general-purpose", "model": "opus"}),
                AgentType::Unset,
                Rules::ALL,
                None,
            ),
            (
                "opus",
                json!({"subagent_type": "opus"}),
                AgentType::Unset,
                Rules::ALL,
                None,
            ),
            (
                "fable",
                json!({"subagent_type": "fable"}),
                AgentType::Unset,
                Rules::ALL,
                None,
            ),
            (
                "opus-1m",
                json!({"subagent_type": "opus-1m"}),
                AgentType::Unset,
                Rules::ALL,
                None,
            ),
            (
                "haiku stays cheaper",
                json!({"subagent_type": "haiku"}),
                AgentType::Unset,
                Rules::ALL,
                None,
            ),
            (
                "not Claude's, or a definition with its own model",
                json!({"subagent_type": "sol"}),
                AgentType::Own,
                Rules::ALL,
                None,
            ),
            (
                "switched off",
                json!({"subagent_type": "general-purpose"}),
                AgentType::Unset,
                off,
                None,
            ),
        ];
        for (what, input, kind, rules, want) in cases {
            assert_eq!(agent_model(rules, &input, kind), want, "{what}");
        }
    }

    #[test]
    fn definitions_that_name_a_model() {
        let cases: &[(&str, bool)] = &[
            ("---\nname: a\nmodel: opus\n---\nbody", true),
            ("---\nname: a\nmodel: \"sonnet\"\n---\n", true),
            ("---\nname: a\nmodel: inherit\n---\n", false),
            ("---\nname: a\nmodel:\n---\n", false),
            ("---\nname: a\n---\nmodel: opus in the body\n", false),
            ("no frontmatter\nmodel: opus\n", false),
            ("", false),
        ];
        for (def, want) in cases {
            assert_eq!(names_model(def), *want, "{def:?}");
        }
    }

    #[test]
    fn calls_by_name() {
        let call = |id: &str, tool: &str, name: &str| {
            format!(
                r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"{id}","name":"{tool}","input":{{"name":"{name}","prompt":"go"}}}}]}}}}"#
            )
        };
        let t = [
            call("t1", "Agent", "lane-a"),
            call("t2", "Agent", "lane-b"),
            call("t3", "Bash", "lane-c"),
            call("t4", "Task", "lane-a"),
        ]
        .join("\n");
        let cases: &[(&str, Option<&str>)] = &[
            ("lane-a", Some("t4")),
            ("lane-b", Some("t2")),
            ("lane-c", None),
            ("lane", None),
        ];
        for (name, want) in cases {
            assert_eq!(call_named(&t, name).as_deref(), *want, "{name}");
        }
    }
}
