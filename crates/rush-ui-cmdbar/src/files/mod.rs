//! #files and the Overview's Browse files (Rust-only). Sheet controls
//! follow internal/ui/sheet.go:79-114, file actions linkmenu.go:144.

mod preview;
mod scan;
mod tab;

pub use tab::{Group, lines, open_at, regroup};

use std::sync::Arc;

use rush_core::text::Line;
use rush_ui_plugin_ui::{settled, sheet_do};

use self::preview::Preview;
use self::scan::{File, Found, Kind};
use super::linkmenu::{LinkAct, do_act};
use crate::frame::overlayclick::MouseEv;
use crate::frame::sheet::{sheet_row, sheet_tabs, sheet_title, window};
use crate::frame::{Out, Press, Sheet};
use crate::model::Model;
use crate::style::*;

pub(super) fn command(m: &mut Model, arg: &str) -> Out {
    match arg {
        "all" => open(m, None),
        "" => {
            let key = m
                .session
                .as_ref()
                .map(|s| s.key.clone())
                .or_else(|| m.selected().map(|i| m.agents[i].key.clone()));
            open(m, key.as_deref())
        }
        _ => {
            m.flash_err("use #files or #files all");
            Out::Draw
        }
    }
}

/// None gathers every local agent in the list.
pub fn open(m: &mut Model, key: Option<&str>) -> Out {
    open_on(m, key, None)
}

/// open, on the file at want when it's among them.
fn open_on(m: &mut Model, key: Option<&str>, want: Option<std::path::PathBuf>) -> Out {
    let title = if let Some(key) = key {
        let Some(a) = m.agents.iter().find(|a| a.key == key) else {
            m.flash_err("agent no longer listed");
            return Out::Draw;
        };
        if a.remote || !a.peer.is_empty() {
            m.flash_err("files are available on the agent's own machine");
            return Out::Draw;
        }
        a.display_name.clone()
    } else {
        "All local agents".into()
    };
    let mut s = Files {
        key: key.map(str::to_owned),
        title,
        want,
        ..Default::default()
    };
    s.refresh(m);
    m.open_sheet(Box::new(s));
    Out::Draw
}

const TABS: &[&str] = &["All", "Images", "Videos", "Markdown", "Other"];

#[derive(Default)]
struct Files {
    key: Option<String>,
    title: String,
    reading: Option<Arc<()>>,
    /// The file to pick once they're read.
    want: Option<std::path::PathBuf>,
    found: Found,
    shown: Vec<usize>,
    tab: usize,
    query: String,
    typing: bool,
    cur: usize,
    big: bool,
    preview: Preview,
    first: usize,
    list_w: usize,
    list_h: usize,
    row_h: usize,
    page: usize,
    content_h: usize,
}

fn clean(s: &str) -> String {
    s.replace(char::is_control, " ")
}

impl File {
    fn tab(&self) -> usize {
        match self.kind {
            Kind::Image => 1,
            Kind::Video => 2,
            Kind::Markdown => 3,
            _ => 4,
        }
    }

    fn name(&self) -> String {
        clean(&self.path.file_name().unwrap_or_default().to_string_lossy())
    }

    fn meta(&self, m: &Model) -> String {
        let size = if self.size < 1024 {
            format!("{} B", self.size)
        } else {
            disk(self.size as i64)
        };
        format!(
            "{} · {size} · {}",
            age((m.now - self.at).max(0)),
            clean(&self.source)
        )
    }

    fn row(&self, picked: bool, w: usize) -> Line {
        let color = match self.kind {
            Kind::Image => BLUE,
            Kind::Video | Kind::Audio => QUEUE,
            Kind::Markdown => GREEN,
            _ => YELLOW,
        };
        let ext = self
            .path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_uppercase();
        let row = sheet_row(
            line([
                spb(fit_str(&ext, 5), color),
                plain(" "),
                sp(self.name(), if picked { TEXT } else { SUB }),
            ]),
            picked,
            w,
        );
        fit(row, w)
    }
}

impl Files {
    fn refresh(&mut self, m: &mut Model) {
        if self.reading.is_some() {
            return;
        }
        let agents = m
            .agents
            .iter()
            .filter(|a| {
                a.peer.is_empty() && !a.remote && self.key.as_ref().is_none_or(|k| k == &a.key)
            })
            .map(|a| {
                let tmp = crate::sess::peek_conn(m, &a.key)
                    .map(|c| c.info.began.temp_dir.clone())
                    .unwrap_or_default();
                (a.clone(), tmp)
            })
            .collect();
        let reg = m.reg.clone();
        let all = self.key.is_none();
        let id = Arc::new(());
        self.reading = Some(id.clone());
        sheet_do(m, move || (id, scan::scan(reg, agents, all)), Self::loaded);
        let _ = settled(self, m, Self::loaded);
    }

    fn loaded(&mut self, _: &mut Model, (id, found): (Arc<()>, Found)) -> Out {
        if !self.reading.as_ref().is_some_and(|r| Arc::ptr_eq(r, &id)) {
            return Out::Idle;
        }
        self.reading = None;
        let selected = self
            .want
            .take()
            .or_else(|| self.current().map(|f| f.path.clone()));
        self.found = found;
        self.filter();
        if let Some(path) = selected
            && let Some(i) = self
                .shown
                .iter()
                .position(|&i| self.found.files[i].path == path)
        {
            self.cur = i;
        }
        self.preview = Preview::default();
        Out::Draw
    }

    fn filter(&mut self) {
        let query = self.query.to_lowercase();
        self.shown = self
            .found
            .files
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                (self.tab == 0 || self.tab == f.tab())
                    && (query.is_empty()
                        || f.path.to_string_lossy().to_lowercase().contains(&query)
                        || f.source.to_lowercase().contains(&query))
            })
            .map(|(i, _)| i)
            .collect();
        self.cur = 0;
    }

    fn current(&self) -> Option<&File> {
        self.shown.get(self.cur).map(|&i| &self.found.files[i])
    }

    fn step(&mut self, n: isize) {
        self.cur = self
            .cur
            .saturating_add_signed(n)
            .min(self.shown.len().saturating_sub(1));
    }

    fn content(&mut self, m: &Model, w: usize, h: usize) -> Vec<Line> {
        self.content_h = h;
        if self.shown.is_empty() {
            self.list_h = 0;
            let hint = if self.reading.is_some() {
                "Looking through scratch and kept folders…"
            } else if self.found.files.is_empty() {
                "No previewable files yet · r refreshes"
            } else {
                "No matches · try another tab or search"
            };
            let mut empty = vec![line([sp(hint, DIM)])];
            empty.resize(h, Line::new());
            return empty;
        }
        let split = !self.big && w >= 76;
        self.row_h = if split { 2 } else { 1 };
        self.list_w = if split { (w * 2 / 5).min(52) } else { w };
        self.list_h = if self.big {
            0
        } else if split {
            h
        } else {
            (h / 3).clamp(1, 5).min(self.shown.len())
        };
        let (from, to) = window(self.shown.len(), self.cur, self.list_h / self.row_h);
        self.first = from;
        let mut out = Vec::new();
        for j in from..to {
            let f = &self.found.files[self.shown[j]];
            out.push(f.row(j == self.cur, self.list_w));
            if split {
                out.push(fit(
                    line([plain("        "), sp(f.meta(m), DIM)]),
                    self.list_w,
                ));
            }
        }
        out.resize(self.list_h, Line::new());
        let (pw, ph) = if split {
            (w - self.list_w - 3, h)
        } else {
            (w, h - self.list_h)
        };
        let i = self.shown[self.cur];
        let f = &self.found.files[i];
        let mut pane = vec![line([
            spb(f.name(), TEXT),
            sp(format!("  {}", f.meta(m)), DIM),
        ])];
        self.page = ph.saturating_sub(1);
        if self.page > 0 {
            pane.extend(self.preview.draw(m, f, i, pw, self.page));
        }
        pane.resize(ph, Line::new());
        if split {
            for (l, r) in out.iter_mut().zip(pane) {
                *l = pad(std::mem::take(l), self.list_w);
                l.spans.push(sp(" │ ", FAINT));
                join(l, fit(r, pw));
            }
        } else {
            out.extend(pane);
        }
        out
    }
}

impl Sheet for Files {
    fn width(&self, m: &Model) -> usize {
        m.w.saturating_sub(6).min(160)
    }

    fn body(&mut self, m: &Model, w: usize, h: usize) -> Vec<Line> {
        let n = self.shown.len();
        let status = if self.reading.is_some() {
            " · scanning…"
        } else if self.found.partial {
            " · partial scan"
        } else {
            ""
        };
        let mut out = vec![
            sheet_title(
                "Agent files",
                &format!(
                    "{} of {n}{status}  ·  {}",
                    (self.cur + 1).min(n),
                    clean(&self.title)
                ),
                w,
            ),
            if self.typing || !self.query.is_empty() {
                line([
                    sp(format!("{}  /  ", TABS[self.tab]), ORANGE),
                    sp(self.query.as_str(), TEXT),
                    sp(if self.typing { "▏" } else { "  ·  / edit" }, DIM),
                ])
            } else {
                sheet_tabs(
                    if w >= 62 {
                        TABS
                    } else {
                        &["All", "Img", "Vid", "MD", "Etc"]
                    },
                    self.tab,
                )
            },
            line([sp("─".repeat(w), FAINT)]),
        ];
        out.extend(self.content(m, w, h.saturating_sub(6).max(2)));
        let path = self
            .current()
            .map(|f| tidy_fit(&tildify(&clean(&f.path.to_string_lossy())), w))
            .unwrap_or_default();
        out.push(line([sp(path, DIM)]));
        out.push(keys_fit(
            w,
            &[
                ("↑↓", "select"),
                ("v", if self.big { "list" } else { "expand" }),
                ("pgup/down", "scroll"),
                ("space", "Quick Look"),
                (
                    "enter",
                    if self
                        .current()
                        .is_some_and(|f| matches!(f.kind, Kind::Video | Kind::Audio))
                    {
                        "play"
                    } else {
                        "open"
                    },
                ),
            ],
        ));
        out.push(if self.typing {
            keys_fit(w, &[("enter", "apply"), ("esc", "clear")])
        } else {
            keys_fit(
                w,
                &[
                    ("/", "find"),
                    ("r", "refresh"),
                    ("c", "copy path"),
                    ("f", "reveal"),
                    (
                        "esc",
                        if !self.query.is_empty() {
                            "clear"
                        } else if self.big {
                            "list"
                        } else {
                            "close"
                        },
                    ),
                ],
            )
        });
        out.into_iter().take(h).map(|l| fit(l, w)).collect()
    }

    fn key(&mut self, m: &mut Model, k: &Press) -> Out {
        let s = k.s.as_str();
        if self.typing {
            match s {
                "esc" => {
                    self.typing = false;
                    self.query.clear();
                }
                "enter" => {
                    self.typing = false;
                    return Out::Draw;
                }
                "backspace" => {
                    self.query.pop();
                }
                "space" => self.query.push(' '),
                _ if s.chars().count() == 1 => self.query.push_str(s),
                _ => return Out::Idle,
            }
            self.filter();
            return Out::Draw;
        }
        match s {
            "esc" if !self.query.is_empty() => {
                self.query.clear();
                self.filter();
            }
            "esc" if self.big => self.big = false,
            "esc" => return Out::Close,
            "/" => self.typing = true,
            "r" => self.refresh(m),
            "v" => self.big = !self.big,
            "up" | "k" => self.step(-1),
            "down" | "j" => self.step(1),
            "home" => self.cur = 0,
            "end" => self.cur = self.shown.len().saturating_sub(1),
            "pgdown" => self.preview.scroll = self.preview.scroll.saturating_add(self.page),
            "pgup" => self.preview.scroll = self.preview.scroll.saturating_sub(self.page),
            "[" | "left" | "shift+tab" | "]" | "right" | "tab" => {
                let d = if matches!(s, "[" | "left" | "shift+tab") {
                    TABS.len() - 1
                } else {
                    1
                };
                self.tab = (self.tab + d) % TABS.len();
                self.filter();
            }
            "enter" | "space" | " " | "f" | "c" => {
                let Some(file) = self.current() else {
                    return Out::Idle;
                };
                let Some(path) = file.path.to_str() else {
                    m.flash_err("file path is not UTF-8");
                    return Out::Draw;
                };
                let act = match s {
                    "enter" => LinkAct::Open(path.into()),
                    "f" => LinkAct::Reveal(path.into()),
                    "c" => LinkAct::CopyPath(path.into()),
                    _ => LinkAct::QuickLook(path.into()),
                };
                return do_act(m, &act);
            }
            _ => return Out::Idle,
        }
        Out::Draw
    }

    fn paste(&mut self, _: &mut Model, text: &str) -> Out {
        self.typing = true;
        self.query.push_str(&clean(text.trim()));
        self.filter();
        Out::Draw
    }

    fn mouse(&mut self, _: &mut Model, ev: MouseEv, x: i32, y: i32) -> Out {
        let (x, y) = (x as usize, y as usize);
        let list = x < self.list_w && (3..3 + self.list_h).contains(&y);
        match ev {
            MouseEv::Press if list => {
                let i = self.first + (y - 3) / self.row_h;
                if i < self.shown.len() && (y - 3) / self.row_h < self.list_h / self.row_h {
                    self.cur = i;
                }
            }
            // A preview is content, even if the text looks like a key
            // hint or lines up with the selection in the left column.
            MouseEv::Press if (3..3 + self.content_h).contains(&y) => return Out::Idle,
            MouseEv::WheelUp if list => self.step(-1),
            MouseEv::WheelDown if list => self.step(1),
            MouseEv::WheelUp => self.preview.scroll = self.preview.scroll.saturating_sub(3),
            MouseEv::WheelDown => self.preview.scroll = self.preview.scroll.saturating_add(3),
            _ => return Out::Pass,
        }
        Out::Draw
    }
}
