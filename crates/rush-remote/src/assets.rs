//! What a conversation shows besides its words: the pictures in it, and the
//! files its agent made. A conversation sent slim (slim.rs) has each
//! picture's place and size but not the picture, megabytes of it: that's
//! kept here, by what it is, and fetched when it's on screen. Rust-only.

use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::http::Response;
use crate::server::fail;

/// The most pictures kept take, and how long one nobody asks for stays:
/// each is made again from its transcript when the conversation is read.
const KEPT_MOST: u64 = 300 << 20;
const KEPT_FOR: Duration = Duration::from_secs(7 * 86_400);
/// Kept pictures are cleaned up each time this much more has been kept.
const SWEEP_EVERY: u64 = 40 << 20;

/// The biggest file sent to look at.
const FILE_MOST: u64 = 24 << 20;

fn kept() -> PathBuf {
    rush_state::cache_path("serve-pictures")
}

/// Keeps picture p (an event's, its bytes in Data) and says in it how to
/// ask for it (Ref), how big it is, and how wide and tall when that can be
/// told, so its place on screen doesn't move as it comes. Data goes.
pub(crate) fn put_by(p: &mut Value) {
    let Some(o) = p.as_object_mut() else { return };
    let Some(Value::String(data)) = o.remove("Data") else {
        return;
    };
    if data.is_empty() {
        return;
    }
    if let Some((w, h)) = size_of_encoded(&data) {
        o.insert("Width".into(), json!(w));
        o.insert("Height".into(), json!(h));
    }
    o.insert("Bytes".into(), json!(data.len() / 4 * 3));
    let name = name_of(&data);
    if keep(&kept(), &name, &data).is_ok() {
        o.insert("Ref".into(), json!(name));
    }
}

fn name_of(data: &str) -> String {
    Sha256::digest(data.as_bytes())
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn keep(dir: &Path, name: &str, data: &str) -> Result<(), String> {
    let path = dir.join(name);
    if path.exists() {
        return Ok(());
    }
    let b = STANDARD.decode(data).map_err(|e| e.to_string())?;
    if kind_of(&b).is_none() {
        return Err("not a picture".into());
    }
    crate::config::write_private(&path, &b)?;
    static SINCE: AtomicU64 = AtomicU64::new(SWEEP_EVERY);
    if SINCE.fetch_add(b.len() as u64, Ordering::Relaxed) >= SWEEP_EVERY {
        SINCE.store(0, Ordering::Relaxed);
        sweep(dir, KEPT_MOST, SystemTime::now());
    }
    Ok(())
}

/// Lets go of the pictures kept too long, then the oldest while they take
/// more than most.
fn sweep(dir: &Path, most: u64, now: SystemTime) {
    let mut l: Vec<(SystemTime, u64, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            m.is_file()
                .then(|| Some((m.modified().ok()?, m.len(), e.path())))?
        })
        .collect();
    l.sort_by_key(|x| std::cmp::Reverse(x.0));
    let mut total = 0;
    for (at, n, p) in l {
        total += n;
        if total > most || now.duration_since(at).is_ok_and(|d| d > KEPT_FOR) {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// The picture kept as name.
pub(crate) fn picture(name: &str) -> Response {
    if name.len() != 32 || !name.bytes().all(|b| b.is_ascii_hexdigit()) {
        return fail(404, "no such picture");
    }
    let path = kept().join(name);
    let Ok(b) = std::fs::read(&path) else {
        return fail(404, "that picture has gone: open the conversation again");
    };
    // Asked for, it's kept from now.
    if let Ok(f) = std::fs::File::options().write(true).open(&path) {
        let _ = f.set_modified(SystemTime::now());
    }
    match kind_of(&b) {
        // By what it is, so what's under a name never changes.
        Some(k) => sent(b, k, "private, max-age=31536000, immutable"),
        None => fail(404, "no such picture"),
    }
}

fn sent(b: Vec<u8>, kind: &str, cache: &str) -> Response {
    let mut r = Response::new(200, b);
    r.set("Content-Type", kind);
    r.set("Cache-Control", cache);
    r.set("X-Content-Type-Options", "nosniff");
    // Never run as a page of this address: a file can say anything.
    r.set("Content-Security-Policy", "sandbox; default-src 'none'");
    r
}

/// A file session info's agent has, to look at: one in the folder it works
/// in, or in the folder kept for it ($RUSH_KEEP). Nothing hidden (.env,
/// .git), nothing a link leads out of there to, and none of rush's own.
pub(crate) fn file(info: &rush_host::Info, asked: &str) -> Response {
    match open(&roots_of(info), &info.cwd, asked) {
        Ok(b) => {
            let kind = kind_of(&b).unwrap_or(if std::str::from_utf8(&b).is_ok() {
                "text/plain; charset=utf-8"
            } else {
                "application/octet-stream"
            });
            sent(b, kind, "no-store")
        }
        Err((code, e)) => fail(code, e),
    }
}

/// Where the files of info's session that can be looked at are: the folder
/// it works in, then the one kept for it.
fn roots_of(info: &rush_host::Info) -> [Option<PathBuf>; 2] {
    [
        Some(PathBuf::from(&info.cwd)),
        rush_host::keep::keep_dir(&info.id),
    ]
}

/// roots as they really are, each but those too wide to be a session's own:
/// the whole disk, a home folder, or, for the first (where it works),
/// rush's own folder.
fn real_roots(roots: &[Option<PathBuf>]) -> Vec<(usize, PathBuf)> {
    let own = rush_state::dir().canonicalize().ok();
    roots
        .iter()
        .enumerate()
        .filter_map(|(i, r)| Some((i, r.as_ref()?.canonicalize().ok()?)))
        .filter(|(i, root)| {
            root.components().count() >= 3
                && Some(root) != home().as_ref()
                && !(*i == 0
                    && own
                        .as_ref()
                        .is_some_and(|o| root.starts_with(o) || o.starts_with(root)))
        })
        .collect()
}

/// Which of roots holds real with nothing hidden on the way, and its path
/// from there.
fn within(roots: &[(usize, PathBuf)], real: &Path) -> Option<(usize, PathBuf)> {
    roots.iter().find_map(|(i, root)| {
        let rest = real.strip_prefix(root).ok()?;
        let hidden = rest
            .components()
            .any(|c| c.as_os_str().to_string_lossy().starts_with('.'));
        (!hidden).then(|| (*i, rest.to_path_buf()))
    })
}

fn open(roots: &[Option<PathBuf>], cwd: &str, asked: &str) -> Result<Vec<u8>, (u16, &'static str)> {
    const NONE: (u16, &str) = (404, "that file isn't there");
    const NO: (u16, &str) = (
        403,
        "only files in the session's own folders can be looked at",
    );
    if asked.is_empty() || asked.contains('\0') || cwd.is_empty() {
        return Err(NONE);
    }
    let path = Path::new(cwd).join(asked);
    if path.components().any(|c| c == Component::ParentDir) {
        return Err(NO);
    }
    // What's refused is told apart from what's missing only inside the
    // folders: outside, not even whether it's there is said.
    let real = path.canonicalize().map_err(|_| NO)?;
    if within(&real_roots(roots), &real).is_none() {
        return Err(NO);
    }
    let m = std::fs::metadata(&real).map_err(|_| NONE)?;
    if !m.is_file() {
        return Err((400, "that isn't a file"));
    }
    if m.len() > FILE_MOST {
        return Err((413, "that file is too big to look at from here"));
    }
    std::fs::read(&real).map_err(|_| NONE)
}

/// How many files a list has, and how far the kept folder is walked for
/// them: it can hold whole builds.
#[derive(Clone, Copy)]
struct Bounds {
    files: usize,
    looked: usize,
    deep: usize,
    time: Duration,
}

const BOUNDS: Bounds = Bounds {
    files: 400,
    looked: 20_000,
    deep: 6,
    time: Duration::from_millis(700),
};

/// Folders of what a tool made for itself, never of what was made to look
/// at: by name, and by what's in them.
const SKIPPED: [&str; 8] = [
    "node_modules",
    "target",
    "DerivedData",
    "__pycache__",
    "CMakeFiles",
    "venv",
    "Pods",
    "Caches",
];
const SKIPPED_WITH: [&str; 5] = [
    "CACHEDIR.TAG",
    "ModuleCache.noindex",
    "CompilationCache.noindex",
    "pyvenv.cfg",
    ".git",
];

/// The files session info's agent made that can be looked at: those it
/// wrote where it works, as its host noted them, and what's in the folder
/// kept for it. Newest first; `cut` says there are more. By the same rules
/// as [`file`], which shows each of them.
pub(crate) fn files(info: &rush_host::Info) -> Value {
    let wrote = std::fs::read(rush_host::paths::dir(&info.id).join(rush_host::work::FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| {
            let l = v.get("files")?.get("paths")?.as_array()?.clone();
            Some(
                l.iter()
                    .filter_map(|p| p.as_str().map(PathBuf::from))
                    .collect(),
            )
        })
        .unwrap_or_default();
    list(&roots_of(info), &info.cwd, wrote, BOUNDS)
}

struct Found {
    path: PathBuf,
    root: usize,
    rest: PathBuf,
    bytes: u64,
    modified: SystemTime,
}

fn list(roots: &[Option<PathBuf>], cwd: &str, wrote: Vec<PathBuf>, most: Bounds) -> Value {
    let real = real_roots(roots);
    let end = std::time::Instant::now() + most.time;
    let mut cut = false;
    let mut out: std::collections::BTreeMap<PathBuf, Found> = std::collections::BTreeMap::new();
    let mut take = |path: PathBuf, m: &std::fs::Metadata| {
        if let Some((root, rest)) = within(&real, &path) {
            out.insert(
                path.clone(),
                Found {
                    path,
                    root,
                    rest,
                    bytes: m.len(),
                    modified: m.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                },
            );
        }
    };
    for p in wrote {
        if let Ok(p) = Path::new(cwd).join(p).canonicalize()
            && let Ok(m) = std::fs::metadata(&p)
            && m.is_file()
        {
            take(p, &m);
        }
    }
    // Folder by folder, the nearest first, so what's cut is the deepest.
    let mut next: std::collections::VecDeque<(PathBuf, usize)> = real
        .iter()
        .filter(|(i, _)| *i == 1)
        .map(|(_, r)| (r.clone(), 0))
        .collect();
    let mut looked = 0;
    while let Some((dir, deep)) = next.pop_front() {
        if looked >= most.looked || std::time::Instant::now() >= end {
            cut = true;
            break;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut rd = rd.flatten();
        let l: Vec<_> = rd.by_ref().take(most.looked - looked).collect();
        looked += l.len();
        cut |= rd.next().is_some();
        if deep > 0
            && l.iter().any(|e| {
                let n = e.file_name();
                SKIPPED_WITH.iter().any(|s| *s == n)
            })
        {
            continue;
        }
        for e in l {
            let name = e.file_name().to_string_lossy().into_owned();
            // A link's own metadata: one is never followed.
            let Ok(m) = e.metadata() else { continue };
            if name.starts_with('.') || m.is_symlink() {
                continue;
            }
            if m.is_file() {
                take(e.path(), &m);
            } else if m.is_dir() && !SKIPPED.contains(&name.as_str()) && !package(&name) {
                if deep < most.deep {
                    next.push_back((e.path(), deep + 1));
                } else {
                    cut = true;
                }
            }
        }
    }
    let mut l: Vec<Found> = out.into_values().collect();
    l.sort_by(|a, b| b.modified.cmp(&a.modified).then(a.path.cmp(&b.path)));
    cut |= l.len() > most.files;
    l.truncate(most.files);
    let files: Vec<Value> = l.iter().map(said).collect();
    json!({ "files": files, "cut": cut })
}

/// A folder that's one thing to look at from outside: an app, a project.
fn package(name: &str) -> bool {
    let ext = name.rsplit_once('.').map_or("", |(_, x)| x);
    matches!(
        ext,
        "app" | "framework" | "bundle" | "xcodeproj" | "xcassets" | "dSYM" | "xctest" | "noindex"
    )
}

fn said(f: &Found) -> Value {
    let words = |p: &Path| p.to_string_lossy().into_owned();
    let kind = type_of(&f.path);
    let mut v = json!({
        "path": words(&f.path),
        "name": f.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        "folder": f.rest.parent().map(words).unwrap_or_default(),
        "root": if f.root == 0 { "project" } else { "kept" },
        "bytes": f.bytes,
        "modified": f.modified.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64),
        "type": kind,
    });
    if f.bytes > FILE_MOST {
        v["big"] = json!(true); // listed, but too big to be sent
    }
    if kind == "image"
        && let Some((w, h)) = head(&f.path).and_then(|b| size_of(&b))
    {
        v["width"] = json!(w);
        v["height"] = json!(h);
    }
    v
}

/// The start of a file, enough for what a picture says of its size.
fn head(p: &Path) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let mut b = Vec::new();
    std::fs::File::open(p)
        .ok()?
        .take(64 << 10)
        .read_to_end(&mut b)
        .ok()?;
    Some(b)
}

/// What a file is to look at, by its name.
fn type_of(p: &Path) -> &'static str {
    let ext = p
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" | "svg" | "bmp" | "tif" | "tiff"
        | "ico" => "image",
        "md" | "mdx" | "markdown" | "txt" | "rtf" | "pdf" | "doc" | "docx" | "pages" | "rst"
        | "adoc" | "tex" => "document",
        "html" | "htm" => "page",
        "json" | "jsonl" | "csv" | "tsv" | "xml" | "yaml" | "yml" | "toml" | "sql" | "db"
        | "sqlite" | "parquet" | "xlsx" | "xls" | "plist" | "log" | "ndjson" => "data",
        "mp4" | "mov" | "m4v" | "webm" | "mkv" | "avi" => "video",
        "mp3" | "wav" | "m4a" | "aac" | "flac" | "ogg" => "audio",
        "zip" | "gz" | "tgz" | "tar" | "bz2" | "xz" | "zst" | "7z" | "dmg" | "pkg" | "ipa"
        | "rar" => "archive",
        "rs" | "swift" | "go" | "py" | "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "c" | "h"
        | "cc" | "cpp" | "hpp" | "m" | "mm" | "java" | "kt" | "rb" | "php" | "sh" | "bash"
        | "zsh" | "fish" | "ps1" | "css" | "scss" | "less" | "vue" | "svelte" | "lua" | "zig"
        | "cs" | "scala" | "pl" | "r" | "dart" | "ex" | "exs" | "hs" | "ml" | "wgsl" | "glsl"
        | "metal" | "hlsl" | "proto" | "graphql" | "diff" | "patch" | "ipynb" | "tf" => "code",
        _ => "other",
    }
}

fn home() -> Option<PathBuf> {
    PathBuf::from(std::env::var_os("HOME")?).canonicalize().ok()
}

/// What kind of picture b is, by its first bytes; None when it's none.
fn kind_of(b: &[u8]) -> Option<&'static str> {
    Some(match b {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [0xFF, 0xD8, 0xFF, ..] => "image/jpeg",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => "image/webp",
        _ => return None,
    })
}

/// How wide and tall a picture is, from the start of it in base64.
fn size_of_encoded(data: &str) -> Option<(u32, u32)> {
    // A photo's JPEG says it past its camera's notes and its thumbnail.
    let n = data.len().min(256 << 10) / 4 * 4;
    let b = STANDARD.decode(data.as_bytes().get(..n)?).ok()?;
    size_of(&b)
}

fn size_of(b: &[u8]) -> Option<(u32, u32)> {
    let be16 = |i: usize| Some(u32::from(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?])));
    let le16 = |i: usize| Some(u32::from(u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?])));
    let (w, h) = match kind_of(b)? {
        "image/png" => (be16(16)? << 16 | be16(18)?, be16(20)? << 16 | be16(22)?),
        "image/gif" => (le16(6)?, le16(8)?),
        "image/jpeg" => {
            let mut i = 2;
            loop {
                if *b.get(i)? != 0xFF {
                    return None;
                }
                let m = *b.get(i + 1)?;
                match m {
                    0xFF => i += 1,
                    0xC0..=0xCF if !matches!(m, 0xC4 | 0xC8 | 0xCC) => {
                        break (be16(i + 7)?, be16(i + 5)?);
                    }
                    0x01 | 0xD0..=0xD9 => i += 2,
                    _ => i += 2 + be16(i + 2)? as usize,
                }
            }
        }
        _ => return None,
    };
    (w > 0 && h > 0 && w < 65_536 && h < 65_536).then_some((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PNG's head, w by h, padded to be some bytes long.
    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut b = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10, 0, 0, 0, 13];
        b.extend_from_slice(b"IHDR");
        b.extend_from_slice(&w.to_be_bytes());
        b.extend_from_slice(&h.to_be_bytes());
        b.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0]);
        b
    }

    #[test]
    fn a_pictures_size_is_read_from_its_head() {
        let jpeg = [
            &[0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 1, 2][..],
            &[0xFF, 0xC4, 0, 3, 9],
            &[0xFF, 0xC2, 0, 11, 8, 0x01, 0x2C, 0x02, 0x58, 3],
        ]
        .concat();
        let cases = [
            ("png", png(1200, 800), Some((1200, 800))),
            ("jpeg", jpeg.clone(), Some((600, 300))),
            ("gif", b"GIF89a\x40\x01\xF0\x00".to_vec(), Some((320, 240))),
            ("cut short", jpeg[..12].to_vec(), None),
            ("no width", png(0, 5), None),
            ("words", b"hello there".to_vec(), None),
        ];
        for (name, b, want) in cases {
            assert_eq!(size_of(&b), want, "{name}");
        }
    }

    #[test]
    fn a_picture_is_kept_and_told_by_its_ref() {
        let mut p =
            json!({"MediaType": "image/png", "Path": "", "Data": STANDARD.encode(png(40, 30))});
        put_by(&mut p);
        assert!(p.get("Data").is_none());
        assert_eq!(
            (p["Width"].as_u64(), p["Height"].as_u64()),
            (Some(40), Some(30))
        );
        let r = picture(p["Ref"].as_str().unwrap());
        assert_eq!((r.status, r.get("Content-Type")), (200, "image/png"));
        for bad in ["", "../../../state.json", &"g".repeat(32), &"a".repeat(32)] {
            assert_eq!(picture(bad).status, 404, "{bad}");
        }
        // One that isn't a picture has nothing to ask for.
        let mut p = json!({"MediaType": "image/png", "Data": STANDARD.encode(b"<html>")});
        put_by(&mut p);
        assert!(p.get("Ref").is_none() && p.get("Data").is_none());
    }

    #[test]
    fn the_oldest_pictures_go_first() {
        let d = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        for (n, days) in [("new", 0), ("mid", 1), ("old", 2), ("ancient", 9)] {
            let p = d.path().join(n);
            std::fs::write(&p, [0u8; 100]).unwrap();
            let f = std::fs::File::options().write(true).open(&p).unwrap();
            f.set_modified(now - Duration::from_secs(days * 86_400))
                .unwrap();
        }
        let left = || {
            let mut l: Vec<String> = std::fs::read_dir(d.path())
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            l.sort();
            l
        };
        sweep(d.path(), 1000, now);
        assert_eq!(left(), ["mid", "new", "old"]);
        sweep(d.path(), 250, now);
        assert_eq!(left(), ["mid", "new"]);
    }

    #[test]
    fn only_files_in_the_sessions_folders_are_sent() {
        let d = tempfile::tempdir().unwrap();
        let (cwd, keep, out) = (
            d.path().join("w/project"),
            d.path().join("w/keep"),
            d.path().join("w/other"),
        );
        for p in [&cwd, &keep, &out, &cwd.join("docs"), &cwd.join(".git")] {
            std::fs::create_dir_all(p).unwrap();
        }
        for p in [
            cwd.join("docs/a.md"),
            cwd.join(".env"),
            cwd.join(".git/config"),
            keep.join("shot.png"),
            out.join("secret"),
        ] {
            std::fs::write(p, "x").unwrap();
        }
        std::os::unix::fs::symlink(out.join("secret"), cwd.join("link")).unwrap();
        std::os::unix::fs::symlink(cwd.join(".env"), cwd.join("plain")).unwrap();
        let roots = [Some(cwd.clone()), Some(keep.clone())];
        let c = cwd.to_string_lossy().into_owned();
        let full = |p: &Path| p.to_string_lossy().into_owned();
        let cases = [
            ("docs/a.md".to_string(), 200),
            (full(&cwd.join("docs/a.md")), 200),
            (full(&keep.join("shot.png")), 200),
            ("docs".into(), 400),
            (".env".into(), 403),
            ("plain".into(), 403),
            (".git/config".into(), 403),
            ("link".into(), 403),
            ("../other/secret".into(), 403),
            (full(&out.join("secret")), 403),
            ("/etc/hosts".into(), 403),
            ("/etc/not-there".into(), 403),
            (String::new(), 404),
        ];
        for (p, want) in cases {
            let got = open(&roots, &c, &p).map_or_else(|e| e.0, |_| 200);
            assert_eq!(got, want, "{p}");
        }
        assert!(open(&[Some("/".into())], "/", "etc/hosts").is_err());
    }

    /// A session's two folders under d, with what's in them.
    fn folders(d: &Path) -> (PathBuf, [Option<PathBuf>; 2]) {
        let (cwd, keep, out) = (d.join("w/project"), d.join("w/keep"), d.join("w/other"));
        for p in [
            &cwd.join("src"),
            &cwd.join(".git"),
            &keep.join("shots/dark"),
            &keep.join(".hidden"),
            &keep.join("node_modules/x"),
            &keep.join("dd/Build"),
            &keep.join("dd/ModuleCache.noindex"),
            &keep.join("Thing.app"),
            &out,
        ] {
            std::fs::create_dir_all(p).unwrap();
        }
        std::fs::write(keep.join("shots/dark/list.png"), png(1200, 800)).unwrap();
        for p in [
            cwd.join("src/main.rs"),
            cwd.join("src/untouched.rs"),
            cwd.join(".env"),
            keep.join("report.md"),
            keep.join(".secret"),
            keep.join(".hidden/a.txt"),
            keep.join("node_modules/x/i.js"),
            keep.join("dd/Build/out.log"),
            keep.join("Thing.app/Info.plist"),
            out.join("secret.txt"),
        ] {
            std::fs::write(p, "words").unwrap();
        }
        std::os::unix::fs::symlink(out.join("secret.txt"), keep.join("link.txt")).unwrap();
        std::os::unix::fs::symlink(&out, keep.join("linked")).unwrap();
        (cwd.clone(), [Some(cwd), Some(keep)])
    }

    fn names(v: &Value) -> Vec<String> {
        let mut l: Vec<String> = v["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                let s = |k: &str| f[k].as_str().unwrap().to_string();
                format!("{}:{}/{} {}", s("root"), s("folder"), s("name"), s("type"))
            })
            .collect();
        l.sort();
        l
    }

    #[test]
    fn the_files_it_made_are_listed_and_each_can_be_opened() {
        let d = tempfile::tempdir().unwrap();
        let (cwd, roots) = folders(d.path());
        let c = cwd.to_string_lossy().into_owned();
        let wrote = [
            "src/main.rs",
            ".env",
            "src/gone.rs",
            "../other/secret.txt",
            "src",
        ]
        .map(PathBuf::from)
        .to_vec();
        let v = list(&roots, &c, wrote, BOUNDS);
        assert_eq!(
            names(&v),
            [
                "kept:/report.md document",
                "kept:shots/dark/list.png image",
                "project:src/main.rs code",
            ]
        );
        assert_eq!(v["cut"], false);
        for f in v["files"].as_array().unwrap() {
            assert!(
                open(&roots, &c, f["path"].as_str().unwrap()).is_ok(),
                "{f} can't be opened"
            );
            if f["type"] == "image" {
                assert_eq!(
                    (f["width"].as_u64(), f["height"].as_u64()),
                    (Some(1200), Some(800))
                );
            }
        }
    }

    #[test]
    fn a_long_list_says_its_cut_and_keeps_the_newest() {
        let d = tempfile::tempdir().unwrap();
        let keep = d.path().join("w/keep");
        std::fs::create_dir_all(keep.join("a/b/c")).unwrap();
        let now = SystemTime::now();
        for n in 0..12u64 {
            let p = keep.join(format!("{n:02}.txt"));
            std::fs::write(&p, "x").unwrap();
            let f = std::fs::File::options().write(true).open(&p).unwrap();
            f.set_modified(now - Duration::from_secs(60 * n)).unwrap();
        }
        std::fs::write(keep.join("a/b/c/deep.txt"), "x").unwrap();
        let old = std::fs::File::options()
            .write(true)
            .open(keep.join("a/b/c/deep.txt"))
            .unwrap();
        old.set_modified(now - Duration::from_secs(86_400)).unwrap();
        let roots = [None, Some(keep)];
        let get = |most: Bounds| list(&roots, "", Vec::new(), most);
        let some = Bounds {
            time: Duration::from_secs(60),
            ..BOUNDS
        };
        let cases = [
            ("all of it", some, 13, false),
            ("as many as asked", Bounds { files: 5, ..some }, 5, true),
            ("not so deep", Bounds { deep: 2, ..some }, 12, true),
            (
                "no time",
                Bounds {
                    time: Duration::ZERO,
                    ..some
                },
                0,
                true,
            ),
        ];
        for (what, most, n, cut) in cases {
            let v = get(most);
            assert_eq!(v["files"].as_array().unwrap().len(), n, "{what}");
            assert_eq!(v["cut"], cut, "{what}");
        }
        let v = get(Bounds { files: 2, ..some });
        assert_eq!(v["files"][0]["name"], "00.txt");
        assert_eq!(v["files"][1]["name"], "01.txt");
        // Looking stops, wherever it had got to.
        let v = get(Bounds { looked: 4, ..some });
        assert!(v["files"].as_array().unwrap().len() <= 4 && v["cut"] == true);
    }
}
