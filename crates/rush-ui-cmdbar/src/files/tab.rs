//! A session's Files tab: what it made, in its kept and scratch folders,
//! grouped by type, by folder or by when, each with what it is, how big and
//! how old. Enter shows one in #files, with its preview. Rust-only.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rush_core::text::Line;
use rush_core::time::Ms;

use super::scan::{self, File, Found, Kind};
use super::{clean, open_on};
use crate::frame::Out;
use crate::model::Model;
use crate::paint::{dim, faint, text};
use crate::style::*;

/// How long a reading of them is shown before they're read again.
const READ_EVERY: Ms = 10_000;
/// How many of a group show; the rest are said, and in #files.
const SHOWN: usize = 12;
const DAY: Ms = 86_400_000;

/// What the files are grouped by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Group {
    #[default]
    Type,
    Folder,
    Recent,
}

impl Group {
    pub const ALL: [Group; 3] = [Group::Type, Group::Folder, Group::Recent];

    pub fn word(self) -> &'static str {
        match self {
            Group::Type => "Type",
            Group::Folder => "Folder",
            Group::Recent => "Recent",
        }
    }
}

/// Each session's files as last read, and how they're grouped.
#[derive(Default)]
struct Read {
    by: HashMap<String, (Ms, Found)>,
    reading: HashSet<String>,
    group: Group,
}

/// Groups them by g from now on.
pub fn regroup(m: &mut Model, g: Group) {
    m.kept::<Read>().group = g;
}

/// Shows session key's file at path in #files, with its preview.
pub fn open_at(m: &mut Model, key: &str, path: &str) -> Out {
    open_on(m, Some(key), Some(PathBuf::from(path)))
}

/// Reads session key's files off the UI thread when it's due.
fn refresh(m: &mut Model, key: &str) {
    let now = m.now;
    let r = m.kept::<Read>();
    if r.reading.contains(key) || r.by.get(key).is_some_and(|(at, _)| now - at < READ_EVERY) {
        return;
    }
    let Some(a) = m.agents.iter().find(|a| a.key == key).cloned() else {
        return;
    };
    if a.remote || !a.peer.is_empty() {
        return;
    }
    let tmp = crate::sess::peek_conn(m, key)
        .map(|c| c.info.began.temp_dir.clone())
        .unwrap_or_default();
    let reg = m.reg.clone();
    m.kept::<Read>().reading.insert(key.to_string());
    let k = key.to_string();
    m.later(
        move || scan::scan(reg, vec![(a, tmp)], false),
        move |m: &mut Model, found: Found| {
            let now = m.now;
            let r = m.kept::<Read>();
            r.reading.remove(&k);
            r.by.insert(k, (now, found));
            Out::Draw
        },
    );
}

/// A file's group under g, and where the group goes among them.
fn place(f: &File, g: Group, now: Ms) -> (i64, String) {
    match g {
        Group::Type => {
            let (n, word) = match f.kind {
                Kind::Image => (0, "Pictures"),
                Kind::Video => (1, "Videos"),
                Kind::Audio => (2, "Sound"),
                Kind::Document => (3, "Documents"),
                Kind::Markdown => (4, "Notes"),
                Kind::Text => (5, "Text and data"),
            };
            (n, word.into())
        }
        Group::Folder => {
            let d = f.path.parent().unwrap_or(Path::new(""));
            // The folder with its newest file first: they come newest first.
            (0, clean(&tildify(&d.to_string_lossy())))
        }
        Group::Recent => match (now - f.at) / DAY {
            i64::MIN..=0 => (0, "Today".into()),
            1 => (1, "Yesterday".into()),
            2..=6 => (2, "This week".into()),
            _ => (3, "Earlier".into()),
        },
    }
}

fn row(f: &File, g: Group, now: Ms, w: usize) -> Line {
    let (mark, color) = match f.kind {
        Kind::Image => ("▣", BLUE),
        Kind::Video => ("▶", QUEUE),
        Kind::Audio => ("♪", QUEUE),
        Kind::Document => ("▤", YELLOW),
        Kind::Markdown => ("¶", GREEN),
        Kind::Text => ("≡", SUB),
    };
    let ext = f.path.extension().unwrap_or_default().to_string_lossy();
    let mut l = line([
        plain("    "),
        sp(mark, color),
        plain("  "),
        text(f.name()),
        plain("  "),
        dim(ext.to_ascii_lowercase()),
    ]);
    // Its folder is the heading, grouped by it.
    if g != Group::Folder
        && let Some(d) = f.path.parent().and_then(Path::file_name)
    {
        l.spans
            .push(faint(format!("  {}", clean(&d.to_string_lossy()))));
    }
    let size = if f.size < 1024 {
        format!("{} B", f.size)
    } else {
        disk(f.size as i64)
    };
    let right = line([dim(format!("{size:>6}  {:>4}  ", age((now - f.at).max(0))))]);
    let gap = w.saturating_sub(l.width() + right.width()).max(1);
    let mut l = fit(l, w.saturating_sub(right.width() + 1));
    l.spans.push(plain(" ".repeat(gap)));
    l.spans.extend(right.spans);
    fit(l, w)
}

/// The Files tab of session key, w wide: each row, and what picks it
/// ("fg:<group>" a grouping, "file:<path>" a file, "go:files" them all).
pub fn lines(m: &mut Model, key: &str, w: usize) -> Vec<(Line, String)> {
    refresh(m, key);
    let now = m.now;
    let sel = m
        .session
        .as_ref()
        .map(|v| v.sel.clone())
        .unwrap_or_default();
    let r = m.kept::<Read>();
    let g = r.group;
    let mut out = vec![(Line::new(), String::new())];
    for x in Group::ALL {
        let r = format!("fg:{}", x.word());
        let mark = if x == g { "●" } else { "○" };
        let style = if x == g || sel == r { TEXT } else { SUB };
        out.push((
            line([
                plain("    "),
                sp(mark, if x == g { BLUE } else { DIM }),
                plain(" "),
                sp(format!("By {}", x.word().to_lowercase()), style),
            ]),
            r,
        ));
    }
    let Some((_, found)) = r.by.get(key) else {
        let hint = if r.reading.contains(key) {
            "    Looking through its folders…"
        } else {
            "    Its files are on its own machine"
        };
        out.push((Line::new(), String::new()));
        out.push((line([dim(hint)]), String::new()));
        return out;
    };
    if found.files.is_empty() {
        out.push((Line::new(), String::new()));
        out.push((
            line([dim(
                "    Nothing yet · pictures, documents and notes it makes show here",
            )]),
            String::new(),
        ));
        return out;
    }
    let mut groups: Vec<(i64, String, Vec<&File>)> = Vec::new();
    for f in &found.files {
        let (n, word) = place(f, g, now);
        match groups.iter_mut().find(|x| x.1 == word) {
            Some(x) => x.2.push(f),
            None => groups.push((n, word, vec![f])),
        }
    }
    groups.sort_by_key(|x| x.0);
    for (_, word, files) in groups {
        out.push((Line::new(), String::new()));
        out.push((
            line([
                plain("  "),
                spb(word, TEXT),
                dim(format!("  {}", files.len())),
            ]),
            String::new(),
        ));
        for f in files.iter().take(SHOWN) {
            out.push((
                row(f, g, now, w),
                format!("file:{}", f.path.to_string_lossy()),
            ));
        }
        if files.len() > SHOWN {
            out.push((
                line([dim(format!(
                    "    + {} more · enter shows them all",
                    files.len() - SHOWN
                ))]),
                "go:files".into(),
            ));
        }
    }
    if found.partial {
        out.push((
            line([dim("    More are there than were read")]),
            String::new(),
        ));
    }
    out
}
