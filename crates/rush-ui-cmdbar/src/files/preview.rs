//! #files previews (Rust-only), after internal/ui/linkmenu.go:136.
//! Draw only the selection. A burst of arrow keys leaves at most one
//! decode running and skips straight to the last pick when it finishes.

use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use rush_core::text::Line;
use rush_ui_session_cards::pictures;

use super::scan::{File, Kind};
use crate::frame::Out;
use crate::model::Model;
use crate::style::*;
use crate::worker::Note;

#[derive(Default)]
pub(super) struct Preview {
    busy: bool,
    wanted: Option<(usize, usize, usize)>,
    rows: Vec<Line>,
    id: Arc<()>,
    pub scroll: usize,
}

impl Preview {
    pub fn draw(&mut self, m: &Model, file: &File, index: usize, w: usize, h: usize) -> Vec<Line> {
        let key = (index, w, h);
        if self.wanted != Some(key) && !self.busy {
            self.wanted = Some(key);
            self.scroll = 0;
            self.rows.clear();
            let path = file.path.clone();
            let kind = file.kind;
            let sharp = pictures::sharp();
            if let Some(tx) = m.sender() {
                let id = self.id.clone();
                self.busy = std::thread::Builder::new()
                    .name("rush-file-preview".into())
                    .spawn(move || {
                        let rows = render(&path, kind, w, h, sharp, true);
                        tx.lane(1).send(Note::Apply(Box::new(move |m| {
                            let Some(s) = m.sheet_as::<super::Files>() else {
                                return Out::Idle;
                            };
                            if !Arc::ptr_eq(&id, &s.preview.id) {
                                return Out::Idle;
                            }
                            s.preview.busy = false;
                            s.preview.rows = rows;
                            Out::Draw
                        })));
                    })
                    .is_ok();
            } else {
                self.rows = rush_core::offui::off(|| render(&path, kind, w, h, sharp, false));
            }
        }
        if self.busy {
            return vec![line([sp("Loading preview…", DIM)])];
        }
        if self.rows.is_empty() {
            let hint = match file.kind {
                Kind::Video | Kind::Audio => "▶  Enter to play",
                _ => "Space for Quick Look",
            };
            return vec![line([sp(hint, BLUE)])];
        }
        self.scroll = self.scroll.min(self.rows.len().saturating_sub(h));
        let mut rows: Vec<_> = self
            .rows
            .iter()
            .skip(self.scroll)
            .take(h)
            .cloned()
            .collect();
        if !matches!(file.kind, Kind::Markdown | Kind::Text) {
            let x = w.saturating_sub(rows[0].width()) / 2;
            let y = h.saturating_sub(rows.len()) / 2;
            for row in &mut rows {
                row.spans.insert(0, plain(" ".repeat(x)));
            }
            rows.splice(..0, std::iter::repeat_with(Line::new).take(y));
        }
        rows
    }
}

fn render(path: &Path, kind: Kind, w: usize, h: usize, sharp: bool, live: bool) -> Vec<Line> {
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return vec![line([sp("File gone · r refreshes", DIM)])];
    }
    match kind {
        Kind::Text | Kind::Markdown => return text(path, kind, w),
        Kind::Image => {
            let rows = pictures::file_picture(&path.to_string_lossy(), w, h, sharp);
            if !rows.is_empty() {
                return rows;
            }
        }
        Kind::Audio => return Vec::new(),
        _ => {}
    }
    // The system supplies a still for movies, PDFs and formats the
    // image decoder doesn't know. The poster lives only for this read.
    if live
        && cfg!(target_os = "macos")
        && let Ok(dir) = tempfile::tempdir()
        && std::process::Command::new("/usr/bin/qlmanage")
            .args(["-t", "-s", "1280", "-o"])
            .arg(dir.path())
            .arg(path)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        && let Ok(mut files) = std::fs::read_dir(dir.path())
        && let Some(Ok(poster)) = files.next()
    {
        return pictures::file_picture(&poster.path().to_string_lossy(), w, h, sharp);
    }
    Vec::new()
}

fn text(path: &Path, kind: Kind, w: usize) -> Vec<Line> {
    const LIMIT: u64 = 64 * 1024;
    let mut buf = Vec::new();
    if std::fs::File::open(path)
        .and_then(|f| f.take(LIMIT + 1).read_to_end(&mut buf))
        .is_err()
        || buf.contains(&0)
    {
        return Vec::new();
    }
    let more = buf.len() as u64 > LIMIT;
    buf.truncate(LIMIT as usize);
    let mut text = String::from_utf8_lossy(&buf).replace('\t', "    ");
    text.retain(|c| c == '\n' || !c.is_control());
    let mut rows = if kind == Kind::Markdown {
        rush_convo::render::markdown_lines(&text, w)
    } else {
        wrap(&text, w)
            .into_iter()
            .map(|s| line([sp(s, SUB)]))
            .collect()
    };
    if more {
        rows.push(line([sp("First 64 KiB · enter opens the full file", DIM)]));
    }
    rows
}
