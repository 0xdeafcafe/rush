//! What on the screen a click takes besides the rows and tabs: whatever is
//! drawn as a key or a button does what it says. They're found on the frame
//! as drawn, so where one is and where it's clicked can't differ, and tried
//! after everything that takes a click itself. The pointer lights the one
//! it's on. Rust-only.

use rush_core::text::{Line, Mods, width};
use rush_draw::{Button, MouseKind};

use super::{Mouse, Out, Press};
use crate::model::Model;
use crate::style::{ORANGE, YELLOW, light_cells};

#[derive(Clone, Debug, PartialEq)]
pub enum Tap {
    Key(String),
    Command(String),
    /// A column's name: the rows sorted by it.
    Sort(&'static str),
    /// The machine whose agents the list shows.
    Head(crate::heads::Pick),
    /// The rows below the list's last.
    More,
    /// The picked agent, by its preview.
    Open,
}

#[derive(Clone, Debug)]
struct Spot {
    y: usize,
    from: usize,
    to: usize,
    tap: Tap,
}

impl Spot {
    fn has(&self, x: usize, y: usize) -> bool {
        y == self.y && (self.from..self.to).contains(&x)
    }
}

#[derive(Default)]
pub struct Taps {
    spots: Vec<Spot>,
    /// Where the pointer is.
    at: Option<(usize, usize)>,
}

impl Taps {
    fn under(&self) -> Option<&Spot> {
        let (x, y) = self.at?;
        self.spots.iter().find(|s| s.has(x, y))
    }
}

/// The columns a click on a column's name sorts by, as sort_by has them.
const COLUMNS: [(&str, &str); 7] = [
    ("AGENTS", "name"),
    ("CPU", "cpu"),
    ("RAM", "ram"),
    ("TOKENS", "tokens"),
    ("WORK", "work"),
    ("COST", "cost"),
    ("TIME", "time"),
];

/// What a key drawn as `s` does when clicked: "ctrl+n", "shift+← · #view
/// split" (its first), "#pin". None for one that's many ("↑↓") or that
/// ends rush.
fn named(s: &str) -> Option<Tap> {
    let s = s.split(" · ").next()?.trim();
    if s.len() > 1 && s.starts_with('#') {
        return Some(Tap::Command(s.into()));
    }
    let mut k = s.replace('⌥', "alt+");
    if k.matches(['↑', '↓', '←', '→']).count() > 1 {
        return None;
    }
    for (a, name) in [("↑", "up"), ("↓", "down"), ("←", "left"), ("→", "right")] {
        k = k.replace(a, name);
    }
    if matches!(k.as_str(), "ctrl+c" | "q" | "ctrl+d") {
        return None;
    }
    Press::of(&k).map(|_| Tap::Key(k))
}

/// The keys in a row of them, each as far as what it says goes.
fn keys_in(l: &Line, y: usize, out: &mut Vec<Spot>) {
    let mut x = 0;
    let mut open: Option<Spot> = None;
    for s in &l.spans {
        let w = s.width();
        let t: &str = &s.text;
        let key = s
            .style
            .mods
            .contains(Mods::BOLD)
            .then(|| named(t))
            .flatten();
        let ends = key.is_some() || t.trim() == "·" || t.contains(['│', '┃']) || t.contains("   ");
        if ends && let Some(p) = open.take() {
            out.push(p);
        }
        if let Some(tap) = key {
            open = Some(Spot {
                y,
                from: x,
                to: x + w,
                tap,
            });
        } else if let Some(p) = open.as_mut() {
            // Not the blanks after its last word.
            if !t.trim().is_empty() {
                p.to = x + width(t.trim_end());
            }
        }
        x += w;
    }
    out.extend(open);
}

/// The cells `what` is at in l.
fn cells(l: &str, what: &str) -> Option<(usize, usize)> {
    let from = width(&l[..l.find(what)?]);
    Some((from, from + width(what)))
}

impl Model {
    /// Finds them on the frame drawn, and lights the one under the pointer.
    pub(crate) fn find_taps(&mut self, out: &mut [Line]) {
        let covered = self.sheet.is_some()
            || self.confirm.is_some()
            || self.help
            || self.ext.calls.bar_open()(self)
            || self.ext.calls.key_help_open()(self);
        let mut spots = Vec::new();
        if !covered {
            self.taps_on(out, &mut spots);
        }
        let taps = self.kept::<Taps>();
        taps.spots = spots;
        if let Some(s) = taps.under().cloned()
            && let Some(l) = out.get_mut(s.y)
        {
            *l = light_cells(l, s.from, s.to);
        }
    }

    fn taps_on(&self, out: &[Line], spots: &mut Vec<Spot>) {
        let Some(foot) = out.len().checked_sub(1) else {
            return;
        };
        keys_in(&out[foot], foot, spots);
        let list = !self.on_place();
        let rule = self.top_h().saturating_sub(1);
        if rule < foot {
            spots.extend(
                self.head_rule(self.w)
                    .1
                    .into_iter()
                    .map(|(from, to, p)| Spot {
                        y: rule,
                        from,
                        to,
                        tap: Tap::Head(p),
                    }),
            );
        }
        for (y, l) in out.iter().enumerate().take(self.top_h().min(foot)) {
            if let Some((a, _)) = cells(&l.plain(), "[ ]") {
                for (from, k) in [(a.saturating_sub(1), "["), (a + 2, "]")] {
                    spots.push(Spot {
                        y,
                        from,
                        to: from + 2,
                        tap: Tap::Key(k.into()),
                    });
                }
            }
            let mut x = 0;
            for s in &l.spans {
                let w = s.width();
                if list && s.style.fg == YELLOW && s.text.starts_with("● ") {
                    spots.push(Spot {
                        y,
                        from: x,
                        to: x + w,
                        tap: Tap::Key("ctrl+n".into()),
                    });
                }
                x += w;
            }
        }
        let (lw, pw) = crate::split::widths(self);
        let beside = lw > 0 && pw > 0;
        if !list || (self.session.is_some() && !beside) {
            return;
        }
        let wide = if beside { lw } else { self.w };
        let mut whole = |y: usize, tap: Tap| {
            spots.push(Spot {
                y,
                from: 0,
                to: wide,
                tap,
            });
        };
        let mut rows = Vec::new();
        for (y, l) in out.iter().enumerate().take(foot).skip(self.top_h()) {
            let text = l.plain();
            if y < self.list_top {
                if !text.starts_with("  AGENTS") {
                    continue;
                }
                for (name, by) in COLUMNS {
                    if let Some((a, b)) = cells(&text, name).filter(|c| c.1 <= wide) {
                        rows.push(Spot {
                            y,
                            from: a.saturating_sub(1),
                            to: b + 1,
                            tap: Tap::Sort(by),
                        });
                    }
                }
            } else if self
                .row_keys
                .get(y - self.list_top)
                .is_some_and(|k| !k.is_empty())
            {
                // The row's own.
            } else if text.starts_with("  ↓ ") && text.contains(" more lines") {
                whole(y, Tap::More);
            } else if text.starts_with(" ○ ") {
                // Getting started: a step, its key at its end.
                let key = l.spans.iter().rev().find(|s| s.style.fg == ORANGE);
                if let Some(t) = key.and_then(|s| named(&s.text)) {
                    whole(y, t);
                }
            } else if text.starts_with(" # ") {
                keys_in(l, y, &mut rows);
            } else if !beside
                && ["  ╭", "  │", "  ├", "  ╰"]
                    .iter()
                    .any(|p| text.starts_with(p))
            {
                whole(y, Tap::Open);
            }
        }
        spots.extend(rows);
    }

    /// The mouse once everything else has had it, and what came of that.
    pub(crate) fn tapped(&mut self, e: &Mouse, o: Out) -> Out {
        let (x, y) = (e.x as usize, e.y as usize);
        let taps = self.kept::<Taps>();
        match e.kind {
            MouseKind::Moved => {
                let was = taps.under().map(|s| (s.y, s.from));
                taps.at = Some((x, y));
                if was != taps.under().map(|s| (s.y, s.from)) && !o.used() {
                    return Out::Draw;
                }
                o
            }
            MouseKind::Down(Button::Left) if matches!(o, Out::Pass | Out::Idle) => {
                match taps.spots.iter().find(|s| s.has(x, y)) {
                    Some(s) => {
                        let tap = s.tap.clone();
                        self.tap(tap)
                    }
                    None => o,
                }
            }
            _ => o,
        }
    }

    fn tap(&mut self, t: Tap) -> Out {
        match t {
            Tap::Key(k) => self.press(&k),
            Tap::Command(c) => {
                // What's in the box is a draft, not this.
                let draft = std::mem::take(&mut self.input);
                let o = self.command(&c);
                if self.input.text.is_empty() {
                    self.input = draft;
                }
                o
            }
            Tap::Head(p) => {
                self.pick_head(p);
                Out::Draw
            }
            Tap::Sort(by) => {
                self.cfg.sort_by = by.into();
                crate::config::save(self, "couldn't keep the order", move |c| {
                    c.sort_by = by.into();
                });
                self.rebuild();
                Out::Draw
            }
            Tap::More => {
                for _ in 0..4 {
                    self.wheel(false);
                }
                Out::Draw
            }
            Tap::Open => {
                if let Some(i) = self.selected() {
                    self.open(i);
                }
                Out::Draw
            }
        }
    }

    /// Whether a click where the pointer is would do something: a row, a
    /// tab or one of these.
    pub fn points(&self) -> bool {
        !self.hover.is_empty()
            || self.top_hover.is_some()
            || self
                .kept
                .peek::<Taps>()
                .is_some_and(|t| t.under().is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_drawn_are_keys_pressed() {
        for (s, want) in [
            ("ctrl+n", Some(Tap::Key("ctrl+n".into()))),
            ("⌥2", Some(Tap::Key("alt+2".into()))),
            ("shift+← · #view split", Some(Tap::Key("shift+left".into()))),
            ("#pin", Some(Tap::Command("#pin".into()))),
            ("#", Some(Tap::Key("#".into()))),
            ("↑↓", None),
            ("ctrl+c", None),
            ("words here", None),
        ] {
            assert_eq!(named(s), want, "{s}");
        }
    }

    #[test]
    fn a_key_takes_a_click_on_what_it_says_too() {
        let l = crate::style::keys(&[("enter", "open"), ("↑↓", "choose"), ("f1", "more")]);
        let mut got = Vec::new();
        keys_in(&l, 3, &mut got);
        let text = l.plain();
        let said: Vec<(String, Tap)> = got
            .iter()
            .map(|s| {
                let t = text.chars().skip(s.from).take(s.to - s.from).collect();
                (t, s.tap.clone())
            })
            .collect();
        assert_eq!(
            said,
            [
                ("enter open".to_string(), Tap::Key("enter".into())),
                ("f1 more".to_string(), Tap::Key("f1".into())),
            ]
        );
    }
}
