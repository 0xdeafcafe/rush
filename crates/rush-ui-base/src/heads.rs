//! The machines this rush is a screen for: this one, and each head, a rush
//! on another machine whose agents run there. The rule under the header
//! says which the list shows and changes it; on a head, that rule, the box
//! and the agents' rows are in the head's colour and say its name, so
//! where a thing would happen is never a guess. Rust-only.

use std::collections::HashMap;

use rush_core::agent::Agent;
use rush_core::text::{Color, Line, Mods};

use serde::Deserialize;

use crate::frame::PlaceId;
use crate::list::project_tint;
use crate::model::Model;
use crate::style::{BLUE, DIM, FAINT, RED, SUB, TAB_ON_FG, TEXT, fit, line, sp, spb};

/// What the list shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Pick {
    #[default]
    All,
    /// Only what runs on this machine.
    Here,
    Head(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Head {
    pub name: String,
    /// Its agents are being followed: the list has them as they are now.
    pub up: bool,
}

#[derive(Default)]
pub struct Heads {
    /// This machine's own name.
    pub here: String,
    pub heads: Vec<Head>,
    pub pick: Pick,
    /// What the next agent on each head starts as, by its name.
    starts: HashMap<String, HeadStart>,
}

/// An agent a head can start (its serve's /api/agents).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ThereAgent {
    pub kind: String,
    pub name: String,
    /// The one it starts when none is named.
    pub default: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ThereModel {
    pub id: String,
    pub name: String,
    pub note: String,
}

/// What one of its agents starts with when nothing's picked.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ThereDefaults {
    pub model: String,
    pub effort: String,
}

/// What one of its agents can be started with (/api/agents/KIND/choices).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ThereChoices {
    pub models: Vec<ThereModel>,
    pub efforts: Vec<String>,
    pub defaults: ThereDefaults,
}

/// What the next agent on a head starts as. What's empty is as that
/// machine has it.
#[derive(Clone, Debug, Default)]
pub struct HeadStart {
    pub dir: String,
    /// The folder shown when typing began: it doesn't move under a task
    /// being written, whatever its agents do meanwhile.
    pub shown: String,
    pub agent: String,
    pub model: String,
    pub effort: String,
    /// What it said it has, by agent for the choices.
    pub agents: Vec<ThereAgent>,
    pub choices: HashMap<String, ThereChoices>,
    pub asking: bool,
    /// Why it couldn't be asked.
    pub err: String,
}

impl HeadStart {
    /// The agent it would start: the one picked, else that machine's own.
    pub fn kind(&self) -> &str {
        if !self.agent.is_empty() {
            return &self.agent;
        }
        self.agents
            .iter()
            .find(|a| a.default)
            .or(self.agents.first())
            .map_or("", |a| &a.kind)
    }

    pub fn agent_word(&self) -> String {
        let k = self.kind();
        self.agents
            .iter()
            .find(|a| a.kind == k)
            .map_or_else(|| k.to_string(), |a| a.name.clone())
    }

    pub fn there(&self) -> Option<&ThereChoices> {
        self.choices.get(self.kind())
    }

    /// The model it would start on, in words: "" when it hasn't said.
    pub fn model_word(&self) -> String {
        let c = self.there();
        let id = match (&self.model, c) {
            (m, _) if !m.is_empty() => m.as_str(),
            (_, Some(c)) => c.defaults.model.as_str(),
            _ => "",
        };
        c.and_then(|c| c.models.iter().find(|x| x.id == id))
            .filter(|x| !x.name.is_empty())
            .map_or_else(|| id.to_string(), |x| x.name.clone())
    }

    /// The effort it would think with; "" when neither says.
    pub fn effort_word(&self) -> &str {
        if !self.effort.is_empty() {
            return &self.effort;
        }
        self.there().map_or("", |c| &c.defaults.effort)
    }

    /// What it starts as, for the box's edge: "Claude Code · Opus · high".
    pub fn words(&self) -> String {
        if self.agents.is_empty() {
            return if self.err.is_empty() {
                String::new()
            } else {
                "can't be asked what it has".into()
            };
        }
        [
            self.agent_word(),
            self.model_word(),
            self.effort_word().into(),
        ]
        .into_iter()
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
    }
}

impl Heads {
    /// What the next agent on head n starts as.
    pub fn start(&mut self, n: &str) -> &mut HeadStart {
        self.starts.entry(n.to_string()).or_default()
    }

    pub fn start_of(&self, n: &str) -> Option<&HeadStart> {
        self.starts.get(n)
    }

    /// Every pick there is, as the switch has them.
    pub fn picks(&self) -> Vec<Pick> {
        let mut out = vec![Pick::All, Pick::Here];
        out.extend(self.heads.iter().map(|h| Pick::Head(h.name.clone())));
        out
    }

    /// The pick after the one there is, round again at the end.
    pub fn next(&self) -> Pick {
        let all = self.picks();
        let i = all.iter().position(|p| *p == self.pick).unwrap_or(0);
        all[(i + 1) % all.len()].clone()
    }
}

/// An agent's name as its row says it: with the machine it's on said by
/// the row or the rule already, not by its name too.
pub fn row_name(a: &Agent) -> &str {
    let n = a.display_name.as_str();
    if a.peer.is_empty() {
        return n;
    }
    n.strip_suffix(a.peer.as_str())
        .and_then(|n| n.strip_suffix(" @"))
        .unwrap_or(n)
}

/// A head's colour: never rush's own orange, which is this machine's.
pub fn head_tint(name: &str) -> Color {
    match project_tint(name) {
        TEXT => BLUE,
        c => c,
    }
}

/// The folder an agent on a head is in, as that machine has it: here it's
/// shown under a folder of rush's own that nothing can enter.
pub fn there(a: &Agent) -> Option<String> {
    let mark = format!("/remote-cwd/{}", a.peer);
    let (_, dir) = a.job.cwd.split_once(&mark)?;
    // A new agent starts in the project, not in another's worktree.
    let dir = dir.split("/.claude/worktrees/").next().unwrap_or(dir);
    (!a.peer.is_empty() && dir.starts_with('/')).then(|| dir.to_string())
}

/// The folder an agent is in, as you'd say it: another machine's by its own
/// path there, never by the stand-in's here.
pub fn dir_of<'a>(a: &'a Agent, cwd: &'a str) -> &'a str {
    if a.peer.is_empty() {
        return cwd;
    }
    cwd.split_once("/remote-cwd/")
        .and_then(|(_, r)| r.strip_prefix(a.peer.as_str()))
        .filter(|d| d.starts_with('/'))
        .unwrap_or(cwd)
}

/// The process a's conversation is asked of; 0 when none runs and it's
/// read from its files. One on another machine has no files here: it's
/// asked of that machine whether it runs or not.
pub fn host_pid(a: &Agent) -> i32 {
    match a.pid {
        0 if !a.peer.is_empty() => -1,
        p => p,
    }
}

impl Model {
    pub fn heads(&self) -> Option<&Heads> {
        self.kept.peek::<Heads>().filter(|h| !h.heads.is_empty())
    }

    /// The head picked, if one is.
    pub fn picked_head(&self) -> Option<&str> {
        match &self.heads()?.pick {
            Pick::Head(n) => Some(n),
            _ => None,
        }
    }

    /// The machine session key runs on, when that isn't this one: as its row
    /// has it, else as its key says (an attach names every one of a
    /// machine's `@machine/…`), so one whose row has gone from the list is
    /// still never taken for this machine's.
    pub fn peer_of(&self, key: &str) -> Option<String> {
        let p = match self.agents.iter().find(|a| a.key == key) {
            Some(a) => a.peer.as_str(),
            None => key.strip_prefix('@')?.split_once("/a:")?.0,
        };
        (!p.is_empty()).then(|| p.to_string())
    }

    /// Says what isn't done here for session key, as it's on another
    /// machine; false when it's this one's.
    pub fn elsewhere(&mut self, key: &str, what: &str) -> bool {
        let Some(there) = self.peer_of(key) else {
            return false;
        };
        self.flash_err(&format!("{what} on {there}: open rush there"));
        true
    }

    /// The head what's on screen is on: the opened Session's, else the one
    /// picked.
    pub fn on_head(&self) -> Option<&str> {
        if let Some(v) = &self.session {
            return self
                .agents
                .iter()
                .find(|a| a.key == v.key)
                .map(|a| a.peer.as_str())
                .filter(|p| !p.is_empty());
        }
        self.picked_head()
    }

    /// Where a new agent on head n starts: the folder picked for it, else
    /// the picked agent's project there, else the one last worked in, else
    /// its home.
    pub fn head_dir(&self, n: &str) -> String {
        if let Some(s) = self.heads().and_then(|h| h.start_of(n)) {
            if !s.dir.is_empty() {
                return s.dir.clone();
            }
            if !self.input.is_empty() && !s.shown.is_empty() {
                return s.shown.clone();
            }
        }
        self.selected()
            .map(|i| &self.agents[i])
            .filter(|a| a.peer == n)
            .and_then(there)
            .or_else(|| {
                self.agents
                    .iter()
                    .filter(|a| a.peer == n)
                    .max_by_key(|a| a.job.updated_at)
                    .and_then(there)
            })
            .unwrap_or_else(|| "~".into())
    }

    /// head_dir, kept as it is from when typing begins.
    pub fn head_dir_shown(&mut self, n: &str) -> String {
        let d = self.head_dir(n);
        self.kept::<Heads>().start(n).shown.clone_from(&d);
        d
    }

    pub fn pick_head(&mut self, p: Pick) {
        if let Pick::Head(n) = &p
            && self
                .heads()
                .and_then(|h| h.heads.iter().find(|h| &h.name == n))
                .is_some_and(|h| !h.up)
        {
            let say = format!("{n} is offline: its agents show here once it's connected");
            self.flash_err(&say);
        }
        self.kept::<Heads>().pick = p;
        // A conversation on a machine that's not shown any more goes with
        // its list: what's on screen is one machine's.
        if let Some(v) = &self.session
            && self
                .agents
                .iter()
                .any(|a| a.key == v.key && !shows(self, a))
        {
            self.close();
        }
        self.scroll = 0;
        self.rebuild();
        if self.selected().is_none()
            && let Some(k) = self.order.first().map(|&i| self.agents[i].key.clone())
        {
            self.select(k);
        }
    }

    /// The rule under the header, w wide, and what a click on it picks.
    /// The switch is where agents are: Projects, Harnesses and Settings
    /// are always this machine's, and with a head picked they say so.
    pub(crate) fn head_rule(&self, w: usize) -> (Line, Vec<(usize, usize, Pick)>) {
        let plain = || (line([sp("─".repeat(w), FAINT)]), Vec::new());
        let Some(h) = self.heads() else {
            return plain();
        };
        if self.place != PlaceId::Agents {
            if self.picked_head().is_none() {
                return plain();
            }
            let mut l = line([
                sp("──", FAINT),
                sp(
                    format!(" this is {}'s, not the other machine's ", h.here),
                    DIM,
                ),
            ]);
            l.spans
                .push(sp("─".repeat(w.saturating_sub(l.width())), FAINT));
            return (fit(l, w), Vec::new());
        }
        let on = self.on_head();
        let (bar, tint) = match on {
            Some(n) => ("━", head_tint(n)),
            None => ("─", FAINT),
        };
        let mut l = line([sp(bar.repeat(2), tint)]);
        let mut hits = Vec::new();
        if let Some(n) = on {
            let mut tag = spb(format!(" ON {} ", n.to_uppercase()), TAB_ON_FG);
            tag.style.bg = tint;
            l.spans.push(tag);
            let up = h.heads.iter().any(|x| x.name == n && x.up);
            if !up {
                l.spans.push(sp(" not connected ", RED));
            } else if w > 100 {
                l.spans.push(sp(" not on this machine ", SUB));
            }
        }
        // The switch, at the right; with no room for all of it, the one
        // picked, and a click takes the next.
        let picks = h.picks();
        let entry = |p: &Pick| self.pick_words(h, p);
        let words: Vec<Line> = picks.iter().map(entry).collect();
        let len: usize = words.iter().map(Line::width).sum::<usize>() + picks.len() - 1;
        let (words, picks) = if l.width() + len + 3 <= w {
            (words, picks)
        } else {
            let mut one = entry(&h.pick);
            one.spans.push(sp("▾ ", DIM));
            (vec![one], vec![h.next()])
        };
        let len: usize = words.iter().map(Line::width).sum::<usize>() + picks.len() - 1;
        let gap = w.saturating_sub(l.width() + len + 2);
        l.spans.push(sp(bar.repeat(gap), tint));
        for (i, (word, p)) in words.into_iter().zip(picks).enumerate() {
            if i > 0 {
                l.spans.push(sp("·", FAINT));
            }
            let from = l.width();
            crate::style::join(&mut l, word);
            hits.push((from, l.width(), p));
        }
        l.spans
            .push(sp(bar.repeat(w.saturating_sub(l.width())), tint));
        (fit(l, w), hits)
    }

    /// One of the switch's words: the one picked filled in, and a head with
    /// a dot that says whether it's connected.
    fn pick_words(&self, h: &Heads, p: &Pick) -> Line {
        let picked = *p == h.pick;
        let (name, tint, up) = match p {
            Pick::All => ("All".to_string(), TEXT, None),
            Pick::Here => (h.here.clone(), TEXT, None),
            Pick::Head(n) => {
                let up = h.heads.iter().any(|x| &x.name == n && x.up);
                (n.clone(), head_tint(n), Some(up))
            }
        };
        let mut l = line([sp(" ", DIM)]);
        match up {
            Some(true) => l.spans.push(sp("● ", tint)),
            Some(false) => l.spans.push(sp("○ ", RED)),
            None => {}
        }
        l.spans.push(if picked {
            spb(name, tint)
        } else {
            sp(name, DIM)
        });
        if up == Some(false) {
            l.spans.push(sp(" offline", RED));
        }
        l.spans.push(sp(" ", DIM));
        if picked {
            for x in &mut l.spans {
                x.style.bg = crate::style::SEL_BG;
                x.style.mods = x.style.mods.with(Mods::UNDERLINE);
            }
        }
        l
    }
}

/// Whether the list shows a, by the machine picked.
pub fn shows(m: &Model, a: &Agent) -> bool {
    match m.heads().map(|h| &h.pick) {
        None | Some(Pick::All) => true,
        Some(Pick::Here) => a.peer.is_empty(),
        Some(Pick::Head(n)) => &a.peer == n,
    }
}
