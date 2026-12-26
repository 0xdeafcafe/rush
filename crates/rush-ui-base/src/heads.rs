//! The machines this rush is a screen for: this one, and each head, a rush
//! on another machine whose agents run there. The rule under the header
//! says which the list shows and changes it; on a head, that rule, the box
//! and the agents' rows are in the head's colour and say its name, so
//! where a thing would happen is never a guess. Rust-only.

use rush_core::agent::Agent;
use rush_core::text::{Color, Line, Mods, width};

use crate::list::project_tint;
use crate::model::Model;
use crate::style::{BLUE, DIM, FAINT, RED, SUB, TAB_ON_FG, TEXT, line, sp, spb};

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

    /// The head what's on screen is on: the opened Session's, else the one
    /// picked.
    pub fn on_head(&self) -> Option<&str> {
        if self.session.is_some() {
            return self
                .focused()
                .map(|i| self.agents[i].peer.as_str())
                .filter(|p| !p.is_empty());
        }
        self.picked_head()
    }

    /// Where a new agent on head n starts: the project last worked in
    /// there, else its home.
    pub fn head_dir(&self, n: &str) -> String {
        self.agents
            .iter()
            .filter(|a| a.peer == n)
            .max_by_key(|a| a.job.updated_at)
            .and_then(there)
            .unwrap_or_else(|| "~".into())
    }

    pub fn pick_head(&mut self, p: Pick) {
        if let Pick::Head(n) = &p
            && self
                .heads()
                .and_then(|h| h.heads.iter().find(|h| &h.name == n))
                .is_some_and(|h| !h.up)
        {
            let say = format!("{n} isn't connected: its agents show here once it is");
            self.flash_err(&say);
        }
        self.kept::<Heads>().pick = p;
        self.scroll = 0;
        self.rebuild();
        if self.selected().is_none()
            && let Some(k) = self.order.first().map(|&i| self.agents[i].key.clone())
        {
            self.select(k);
        }
    }

    /// The rule under the header, w wide, and what a click on it picks.
    pub(crate) fn head_rule(&self, w: usize) -> (Line, Vec<(usize, usize, Pick)>) {
        let Some(h) = self.heads() else {
            return (line([sp("─".repeat(w), FAINT)]), Vec::new());
        };
        let on = self.on_head();
        let (bar, tint) = match on {
            Some(n) => ("━", head_tint(n)),
            None => ("─", FAINT),
        };
        let mut l = line([sp(bar.repeat(2), tint)]);
        if let Some(n) = on {
            let mut tag = spb(format!(" ON {} ", n.to_uppercase()), TAB_ON_FG);
            tag.style.bg = tint;
            l.spans.push(tag);
            let up = h.heads.iter().any(|x| x.name == n && x.up);
            let long = if up {
                " not on this machine ".to_string()
            } else {
                " not connected ".to_string()
            };
            if w > 100 || !up {
                l.spans.push(sp(long, if up { SUB } else { RED }));
            }
        }
        // The switch, at the right.
        let mut picks = vec![
            ("All".to_string(), Pick::All, true),
            (h.here.clone(), Pick::Here, true),
        ];
        picks.extend(
            h.heads
                .iter()
                .map(|x| (x.name.clone(), Pick::Head(x.name.clone()), x.up)),
        );
        let len: usize = picks.iter().map(|p| width(&p.0) + 2).sum::<usize>() + picks.len() - 1;
        let gap = w.saturating_sub(l.width() + len + 2);
        if gap == 0 {
            // No room for the switch: #on NAME has it still.
            let rest = w.saturating_sub(l.width());
            l.spans.push(sp(bar.repeat(rest), tint));
            return (crate::style::fit(l, w), Vec::new());
        }
        l.spans.push(sp(bar.repeat(gap), tint));
        let mut hits = Vec::new();
        for (i, (name, p, up)) in picks.into_iter().enumerate() {
            if i > 0 {
                l.spans.push(sp("·", FAINT));
            }
            let from = l.width();
            let mut s = sp(format!(" {name} "), if up { DIM } else { FAINT });
            if p == h.pick {
                s = spb(format!(" {name} "), TEXT);
                s.style.mods = s.style.mods.with(Mods::UNDERLINE);
                if let Pick::Head(n) = &p {
                    s.style.fg = head_tint(n);
                }
            }
            l.spans.push(s);
            hits.push((from, l.width(), p));
        }
        l.spans
            .push(sp(bar.repeat(w.saturating_sub(l.width())), tint));
        (l, hits)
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
