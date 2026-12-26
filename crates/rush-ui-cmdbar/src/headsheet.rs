//! The New session sheet for another machine (⌥m, shift+tab, or a click on
//! the box's edge, with it picked): the folder, the agent, its model and
//! its effort, all from that machine's own rush, never this one's. What's
//! picked stays for the next one there. Also `#new` with a machine picked,
//! read against the same. Rust-only.

use std::time::Duration;

use rush_core::text::Line;
use rush_ui_base::heads::{HeadStart, Heads, ThereAgent, ThereChoices};

use crate::frame::overlayclick::MouseEv;
use crate::frame::picker::round_move;
use crate::frame::sheet::{Sheet, sheet_row, sheet_title, window};
use crate::frame::{Out, Press};
use crate::model::Model;
use crate::style::*;

const FOLDER: usize = 0;
const AGENT: usize = 1;
const MODEL: usize = 2;
const EFFORT: usize = 3;

/// The longest that machine is waited for.
const WAIT: Duration = Duration::from_secs(10);

/// What a machine says it has: its agents, and one's choices.
type Has = Result<(Vec<ThereAgent>, String, ThereChoices), String>;

/// Asks machine n what it has, off the UI: its agents, and what agent
/// kind (its default when empty) can be started with.
pub fn read(m: &mut Model, n: &str, kind: &str) {
    let (name, want) = (n.to_string(), kind.to_string());
    m.kept::<Heads>().start(n).asking = true;
    m.later(
        move || -> Has {
            let p = rush_remote::load_config()?
                .peer(&name)
                .ok_or_else(|| format!("no machine {name}"))?;
            let agents: Vec<ThereAgent> = rush_remote::client::peer_get(&p, "/api/agents", WAIT)?;
            let kind = if want.is_empty() {
                agents
                    .iter()
                    .find(|a| a.default)
                    .or(agents.first())
                    .map(|a| a.kind.clone())
                    .unwrap_or_default()
            } else {
                want
            };
            if kind.is_empty() || !kind.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                return Ok((agents, String::new(), ThereChoices::default()));
            }
            let c =
                rush_remote::client::peer_get(&p, &format!("/api/agents/{kind}/choices"), WAIT)?;
            Ok((agents, kind, c))
        },
        {
            let name = n.to_string();
            move |m, r: Has| {
                let s = m.kept::<Heads>().start(&name);
                s.asking = false;
                match r {
                    Ok((agents, kind, c)) => {
                        s.err.clear();
                        s.agents = agents;
                        if !kind.is_empty() {
                            s.choices.insert(kind, c);
                        }
                    }
                    Err(e) => s.err = e,
                }
                Out::Draw
            }
        },
    );
}

/// Opens the sheet for machine n, asking it again what it has.
pub fn open(m: &mut Model, n: &str) -> Out {
    let kind = m.kept::<Heads>().start(n).agent.clone();
    read(m, n, &kind);
    m.open_sheet(Box::new(HeadSheet {
        name: n.to_string(),
        row: MODEL,
        open: false,
        typed: String::new(),
        sel: 0,
        hits: Vec::new(),
    }));
    Out::Draw
}

struct Hit {
    y: usize,
    row: usize,
    pick: Option<usize>,
}

pub struct HeadSheet {
    name: String,
    row: usize,
    /// The row's list, or the folder's box, is open.
    open: bool,
    typed: String,
    sel: usize,
    hits: Vec<Hit>,
}

/// One of a list's lines: what it stands for, and how it reads.
struct Item {
    id: String,
    word: String,
    note: String,
}

impl HeadSheet {
    fn start<'a>(&self, m: &'a Model) -> Option<&'a HeadStart> {
        m.heads()?.start_of(&self.name)
    }

    /// The row's list, narrowed by what's typed. A model typed whole that
    /// the machine doesn't list is offered as it is.
    fn items(&self, m: &Model) -> Vec<Item> {
        let q = self.typed.trim().to_lowercase();
        let mut out: Vec<Item> = Vec::new();
        match self.row {
            FOLDER => {
                let mut dirs: Vec<(i64, String)> = Vec::new();
                for a in m.agents.iter().filter(|a| a.peer == self.name) {
                    let Some(d) = rush_ui_base::heads::there(a) else {
                        continue;
                    };
                    match dirs.iter_mut().find(|x| x.1 == d) {
                        Some(x) => x.0 = x.0.max(a.job.updated_at),
                        None => dirs.push((a.job.updated_at, d)),
                    }
                }
                dirs.sort_by_key(|x| -x.0);
                out.extend(dirs.into_iter().map(|(_, d)| Item {
                    id: d.clone(),
                    word: d,
                    note: String::new(),
                }));
                out.push(Item {
                    id: "~".into(),
                    word: "~".into(),
                    note: "its home folder".into(),
                });
            }
            AGENT => {
                for a in self.start(m).into_iter().flat_map(|s| &s.agents) {
                    out.push(Item {
                        id: a.kind.clone(),
                        word: a.name.clone(),
                        note: if a.default {
                            "its default".into()
                        } else {
                            String::new()
                        },
                    });
                }
            }
            MODEL => {
                for x in self
                    .start(m)
                    .and_then(HeadStart::there)
                    .into_iter()
                    .flat_map(|c| &c.models)
                {
                    out.push(Item {
                        id: x.id.clone(),
                        word: if x.name.is_empty() {
                            x.id.clone()
                        } else {
                            x.name.clone()
                        },
                        note: x.note.clone(),
                    });
                }
            }
            _ => {}
        }
        if !q.is_empty() {
            out.retain(|i| format!("{} {}", i.word, i.id).to_lowercase().contains(&q));
            let t = self.typed.trim();
            let whole = match self.row {
                FOLDER => t.starts_with('/') || t.starts_with("~/"),
                MODEL => !t.contains(char::is_whitespace),
                _ => false,
            };
            if whole && !out.iter().any(|i| i.id == t) {
                out.push(Item {
                    id: t.into(),
                    word: t.into(),
                    note: "as typed".into(),
                });
            }
        }
        out
    }

    fn take(&mut self, m: &mut Model, id: String) {
        let s = m.kept::<Heads>().start(&self.name);
        match self.row {
            FOLDER => s.dir = id,
            AGENT => {
                if s.kind() != id {
                    // Another agent has its own models and efforts.
                    (s.model, s.effort) = (String::new(), String::new());
                }
                s.agent = id.clone();
                if !s.choices.contains_key(&id) {
                    read(m, &self.name.clone(), &id);
                }
            }
            MODEL => s.model = id,
            _ => {}
        }
        self.open = false;
        self.typed.clear();
        self.sel = 0;
    }

    /// ← and → on a row: the one before or after.
    fn step(&mut self, m: &mut Model, d: isize) {
        if self.row == EFFORT {
            let name = self.name.clone();
            let Some(s) = self.start(m) else { return };
            let all: Vec<String> = std::iter::once(String::new())
                .chain(s.there().into_iter().flat_map(|c| c.efforts.clone()))
                .collect();
            let i = all.iter().position(|e| *e == s.effort).unwrap_or(0);
            let next = all[round_move(i, d, all.len())].clone();
            m.kept::<Heads>().start(&name).effort = next;
            return;
        }
        let items = self.items(m);
        if items.is_empty() {
            return;
        }
        let now = self.now(m);
        let i = items.iter().position(|i| i.id == now);
        let next = match i {
            Some(i) => round_move(i, d, items.len()),
            None => 0,
        };
        let id = items[next].id.clone();
        self.take(m, id);
    }

    /// The id the row stands at.
    fn now(&self, m: &Model) -> String {
        let s = self.start(m);
        match self.row {
            FOLDER => m.head_dir(&self.name),
            AGENT => s.map(|s| s.kind().to_string()).unwrap_or_default(),
            MODEL => s
                .map(|s| match s.model.as_str() {
                    "" => s.there().map(|c| c.defaults.model.clone()),
                    x => Some(x.to_string()),
                })
                .unwrap_or_default()
                .unwrap_or_default(),
            _ => String::new(),
        }
    }

    fn open_list(&mut self, m: &Model) {
        self.open = true;
        self.typed.clear();
        let now = self.now(m);
        self.sel = self.items(m).iter().position(|i| i.id == now).unwrap_or(0);
    }

    fn go(&mut self, m: &mut Model) -> Out {
        if m.input.is_empty() {
            return Out::Close;
        }
        // Closed first: the box's own enter sends it, to this machine.
        m.sheet = None;
        m.submit()
    }
}

impl Sheet for HeadSheet {
    fn width(&self, m: &Model) -> usize {
        64.max(84.min(m.w.saturating_sub(6)))
    }

    fn body(&mut self, m: &Model, w: usize, h: usize) -> Vec<Line> {
        self.hits.clear();
        let none = HeadStart::default();
        let s = self.start(m).unwrap_or(&none);
        let mut out = vec![
            sheet_title(&format!("New session on {}", self.name), "", w),
            Line::new(),
        ];
        if !s.err.is_empty() {
            for l in wrap(&format!("{} can't be asked: {}", self.name, s.err), w) {
                out.push(line([sp(l, RED)]));
            }
            out.push(Line::new());
        }
        let waiting = s.asking && s.agents.is_empty();
        let effort = s.effort_word();
        let has_effort = s.there().is_some_and(|c| !c.efforts.is_empty());
        let rows: Vec<(usize, &str, String)> = vec![
            (FOLDER, "folder", m.head_dir(&self.name)),
            (AGENT, "harness", s.agent_word()),
            (MODEL, "model", s.model_word()),
            (EFFORT, "effort", effort.to_string()),
        ];
        for (r, label, v) in rows {
            if r == EFFORT && !has_effort {
                self.row = self.row.min(MODEL);
                continue;
            }
            let v = if !v.is_empty() {
                spb(v, TEXT)
            } else if waiting {
                sp(format!("asking {}…", self.name), DIM)
            } else {
                sp("its default", DIM)
            };
            self.hits.push(Hit {
                y: out.len(),
                row: r,
                pick: None,
            });
            let l = line([
                sp(fit_str(label, 10), DIM),
                sp("‹ ", FAINT),
                v,
                sp(" ›", FAINT),
            ]);
            out.push(sheet_row(l, self.row == r && !self.open, w));
        }
        if self.open {
            out.push(Line::new());
            let say = match self.row {
                FOLDER => "find, or type a path there ",
                MODEL => "find, or type any model's id ",
                _ => "find ",
            };
            out.push(line([
                plain("  "),
                sp(say, DIM),
                sp(self.typed.clone(), TEXT),
                sp("▏", ORANGE),
            ]));
            let items = self.items(m);
            self.sel = self.sel.min(items.len().saturating_sub(1));
            let room = if h > 0 {
                3.max(h.saturating_sub(out.len() + 3))
            } else {
                items.len()
            };
            let (from, to) = window(items.len(), self.sel, room);
            for (i, it) in items.iter().enumerate().take(to).skip(from) {
                self.hits.push(Hit {
                    y: out.len(),
                    row: self.row,
                    pick: Some(i),
                });
                let mut l = line([plain("  "), sp(it.word.clone(), TEXT)]);
                if !it.note.is_empty() {
                    l.spans.push(sp(format!("  {}", it.note), FAINT));
                }
                out.push(sheet_row(l, i == self.sel, w));
            }
            if items.is_empty() {
                out.push(line([plain("  "), sp("nothing matches", FAINT)]));
            }
        }
        out.push(Line::new());
        let act = if m.input.is_empty() {
            "done"
        } else {
            "start it there"
        };
        let keys: &[(&str, &str)] = if self.open {
            &[
                ("type", "find"),
                ("↑↓", "move"),
                ("enter", "pick"),
                ("esc", "back"),
            ]
        } else {
            &[
                ("↑↓", "row"),
                ("←→", "change"),
                ("space", "the list"),
                ("enter", act),
                ("esc", "cancel"),
            ]
        };
        out.extend(rush_ui_accounts::bits::keys_controls(w, keys));
        out.into_iter().map(|l| fit(l, w)).collect()
    }

    fn key(&mut self, m: &mut Model, k: &Press) -> Out {
        let s = k.s.as_str();
        if self.open {
            let n = self.items(m).len();
            match s {
                "esc" => self.open = false,
                "up" if n > 0 => self.sel = round_move(self.sel, -1, n),
                "down" if n > 0 => self.sel = round_move(self.sel, 1, n),
                "enter" => {
                    let it = self.items(m).into_iter().nth(self.sel);
                    if let Some(it) = it {
                        self.take(m, it.id);
                    }
                }
                "backspace" => {
                    self.typed.pop();
                    self.sel = 0;
                }
                "space" => {}
                _ if s.chars().count() == 1 => {
                    self.typed.push_str(s);
                    self.sel = 0;
                }
                _ => {}
            }
            return Out::Draw;
        }
        let n = if self
            .start(m)
            .and_then(HeadStart::there)
            .is_some_and(|c| !c.efforts.is_empty())
        {
            4
        } else {
            3
        };
        match s {
            "esc" => return Out::Close,
            "up" | "shift+tab" => self.row = round_move(self.row, -1, n),
            "down" | "tab" => self.row = round_move(self.row, 1, n),
            "left" => self.step(m, -1),
            "right" => self.step(m, 1),
            "space" if self.row != EFFORT => self.open_list(m),
            "enter" => return self.go(m),
            // Typing narrows the row's list at once.
            _ if s.chars().count() == 1 && self.row != EFFORT => {
                self.open_list(m);
                self.typed = s.to_string();
                self.sel = 0;
            }
            _ => {}
        }
        Out::Draw
    }

    fn paste(&mut self, _m: &mut Model, text: &str) -> Out {
        if self.open {
            self.typed.push_str(text.trim());
            self.sel = 0;
        }
        Out::Draw
    }

    fn mouse(&mut self, m: &mut Model, ev: MouseEv, x: i32, y: i32) -> Out {
        if ev != MouseEv::Press {
            return Out::Pass;
        }
        let hit = self
            .hits
            .iter()
            .find(|h| h.y as i32 == y)
            .map(|h| (h.row, h.pick));
        match hit {
            Some((_, Some(i))) => {
                self.sel = i;
                if let Some(it) = self.items(m).into_iter().nth(i) {
                    self.take(m, it.id);
                }
            }
            Some((r, None)) => {
                self.row = r;
                // ‹ is the one before; the rest of an effort the next, of
                // any other its list.
                if (12..14).contains(&x) {
                    self.step(m, -1);
                } else if r == EFFORT {
                    self.step(m, 1);
                } else {
                    self.open_list(m);
                }
            }
            None => return Out::Pass,
        }
        Out::Draw
    }
}

/// `#new` on machine n: its words read against what n has. The first may
/// be a harness of its, or HARNESS/MODEL with any model; then a model of
/// it, then an effort; the rest is the task.
pub fn parse_new(s: &HeadStart, arg: &str) -> (HeadStart, String) {
    let mut out = s.clone();
    let mut rest = arg.trim();
    let mut word = |f: &mut dyn FnMut(&str) -> bool| {
        let w = rest.split_whitespace().next().unwrap_or("");
        if !w.is_empty() && f(w) {
            rest = rest[w.len()..].trim_start();
        }
    };
    let find = |w: &str| {
        s.agents
            .iter()
            .find(|a| {
                a.kind.eq_ignore_ascii_case(w) || a.name.replace(' ', "-").eq_ignore_ascii_case(w)
            })
            .map(|a| a.kind.clone())
    };
    // PROVIDER/MODEL as #new has it here: the first of its harnesses that
    // runs that provider's models (headsheet's own order: Claude Code,
    // Codex, Pi, then any).
    let provider = |p: &str| {
        let own = match p.to_ascii_lowercase().as_str() {
            "anthropic" => find("claude"),
            "openai" => find("codex"),
            _ => None,
        };
        own.or_else(|| {
            ["claude", "codex", "pi"]
                .iter()
                .find_map(|h| find(&format!("{p}-{h}")))
        })
        .or_else(|| {
            let from = format!("{}-", p.to_ascii_lowercase());
            s.agents
                .iter()
                .find(|a| !p.is_empty() && a.kind.to_ascii_lowercase().starts_with(&from))
                .map(|a| a.kind.clone())
        })
    };
    word(&mut |w| {
        let (a, model) = match (find(w), w.split_once('/')) {
            (Some(a), _) => (Some(a), ""),
            (None, Some((a, model))) if !model.is_empty() => {
                (find(a).or_else(|| provider(a)), model)
            }
            _ => (None, ""),
        };
        let Some(a) = a else { return false };
        if a != out.kind() {
            out.effort.clear();
        }
        (out.agent, out.model) = (a, model.to_string());
        true
    });
    let there = out.there().cloned().unwrap_or_default();
    word(&mut |w| {
        let hit = there
            .models
            .iter()
            .find(|x| x.id.eq_ignore_ascii_case(w) || x.name.eq_ignore_ascii_case(w));
        if let Some(x) = hit {
            out.model.clone_from(&x.id);
        }
        hit.is_some()
    });
    word(&mut |w| {
        let hit = there.efforts.iter().find(|e| e.eq_ignore_ascii_case(w));
        if let Some(e) = hit {
            out.effort.clone_from(e);
        }
        hit.is_some()
    });
    (out, rest.to_string())
}
