//! Files for #files (Rust-only). The agent's folders follow
//! internal/fleet/temp.go:tempDirs and internal/ui/overviewsections.go:75.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use rush_core::adapter::Registry;
use rush_core::agent::Agent;
use rush_core::time::Ms;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Image,
    Video,
    Markdown,
    Text,
    Document,
    Audio,
}

impl Kind {
    fn of(path: &Path) -> Option<Self> {
        Some(
            match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" | "avif" | "svg" | "bmp"
                | "tif" | "tiff" | "ico" => Self::Image,
                "mp4" | "mov" | "webm" | "m4v" | "mkv" | "avi" | "mpg" | "mpeg" => Self::Video,
                "md" | "mdx" | "markdown" => Self::Markdown,
                "txt" | "log" | "csv" | "tsv" | "json" | "jsonl" | "yaml" | "yml" | "toml"
                | "xml" | "html" | "htm" | "diff" | "patch" => Self::Text,
                "pdf" | "doc" | "docx" | "ppt" | "pptx" | "xls" | "xlsx" | "rtf" | "pages"
                | "key" | "numbers" => Self::Document,
                "mp3" | "m4a" | "wav" | "flac" | "ogg" | "aac" => Self::Audio,
                _ => return None,
            },
        )
    }
}

pub(super) struct File {
    pub path: PathBuf,
    pub source: String,
    pub kind: Kind,
    pub size: u64,
    pub at: Ms,
}

#[derive(Default)]
pub(super) struct Found {
    pub files: Vec<File>,
    pub partial: bool,
}

fn roots(reg: &Registry, a: &Agent, began: &str) -> Vec<(PathBuf, &'static str)> {
    let mut out = Vec::new();
    if a.rush && !a.job.id.is_empty() {
        let link = rush_fleet::host_root().join(&a.job.id).join("keep");
        if let Ok(kept) = fs::read_link(link)
            && kept.parent().and_then(Path::parent)
                == Some(rush_state::dir().join("keep").as_path())
            && kept.file_name().is_some_and(|id| id == a.job.id.as_str())
        {
            out.push((kept, "Kept"));
        }
    }
    if !began.is_empty() {
        out.push((began.into(), "Scratch"));
    }
    // The list's last measurement may predate the first file.
    for d in rush_fleet::temp_dirs(reg, a).iter().chain(&a.scratch) {
        out.push((PathBuf::from(&d.path), "Scratch"));
    }
    out.extend(a.left.iter().map(|l| (PathBuf::from(&l.path), "Temp")));
    out
}

fn record(files: &mut Vec<File>, path: PathBuf, source: &str) {
    let Some(kind) = Kind::of(&path) else { return };
    let Ok(meta) = path.symlink_metadata() else {
        return;
    };
    if !meta.is_file() {
        return;
    }
    let at = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |t| t.as_millis() as Ms);
    let source = source.to_string();
    files.push(File {
        path,
        source,
        kind,
        size: meta.len(),
        at,
    });
}

/// Visit the tops of all the folders before descending into any build.
/// Keep work bounded even in a checkout or a folder full of logs.
pub(super) fn scan(reg: Registry, agents: Vec<(Agent, String)>, all: bool) -> Found {
    let mut found = Found::default();
    let mut seen = HashSet::new();
    let mut queue = VecDeque::new();
    let mut system = vec![rush_state::system_tmp()];
    if let Ok(path) = std::env::temp_dir().canonicalize() {
        system.push(path);
    }
    let scratch = rush_state::scratch_roots();
    'agents: for (a, began) in agents {
        for (path, label) in roots(&reg, &a, &began) {
            if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
                continue;
            }
            // A shell write is a guess. Only take the exact path recorded,
            // and only inside system temp. Never walk a shared root.
            if label == "Temp"
                && !path.starts_with("/tmp")
                && !path.starts_with("/var/folders")
                && !system.iter().any(|root| path.starts_with(root))
            {
                continue;
            }
            let Ok(meta) = path.symlink_metadata() else {
                continue;
            };
            if meta.is_symlink() {
                continue;
            }
            let Ok(path) = path.canonicalize() else {
                continue;
            };
            if path.parent().is_none()
                || system.contains(&path)
                || scratch.contains(&path)
                || path == Path::new("/tmp")
                || path == Path::new("/private/tmp")
            {
                continue;
            }
            if label == "Temp"
                && (!system.iter().any(|root| path.starts_with(root))
                    || scratch.iter().any(|root| path.starts_with(root)))
            {
                continue;
            }
            if !seen.insert(path.clone()) {
                continue;
            }
            if found.files.len() >= 5000 {
                found.partial = true;
                break 'agents;
            }
            let source = if all {
                format!("{label} · {}", a.display_name)
            } else {
                label.into()
            };
            if meta.is_dir() {
                queue.push_back((path, source));
            } else if meta.is_file() {
                record(&mut found.files, path, &source);
            }
        }
    }
    let mut left = 100_000;
    'walk: while let Some((dir, source)) = queue.pop_front() {
        let Ok(entries) = fs::read_dir(dir) else {
            found.partial = true;
            continue;
        };
        for entry in entries.flatten() {
            if left == 0 || found.files.len() >= 5000 {
                found.partial = true;
                break 'walk;
            }
            left -= 1;
            let Ok(ty) = entry.file_type() else { continue };
            let path = entry.path();
            if ty.is_dir() {
                if matches!(
                    entry.file_name().to_str(),
                    Some(".git" | ".cache" | "target" | "node_modules" | ".venv" | "__pycache__")
                ) {
                    continue;
                }
                if seen.insert(path.clone()) {
                    queue.push_back((path, source.clone()));
                }
            } else if ty.is_file() && !seen.contains(&path) {
                record(&mut found.files, path, &source);
            }
        }
    }
    found
        .files
        .sort_unstable_by(|a, b| b.at.cmp(&a.at).then_with(|| a.path.cmp(&b.path)));
    found
}
