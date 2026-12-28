//! After internal/update/update_test.go:1-70, for releases on GitHub: a
//! fake GitHub on localhost, temp dirs for rush's folder and the rush
//! that's replaced, and a fake brew. Nothing here reaches the network, the
//! real home or the real brew.

use super::*;
use crate::testing::fake_brew;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

type Answer = dyn Fn(&str, &str) -> Option<Vec<u8>> + Send + Sync;

/// A GitHub on localhost that answers each path from answer(path, its own
/// URL), and counts what it's asked. It serves until the test ends.
fn serving(answer: Box<Answer>) -> (String, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let asked = Arc::new(AtomicUsize::new(0));
    let n = asked.clone();
    let base = url.clone();
    std::thread::spawn(move || {
        for conn in l.incoming() {
            let Ok(mut conn) = conn else { continue };
            n.fetch_add(1, Ordering::SeqCst);
            let mut r = BufReader::new(conn.try_clone().unwrap());
            let mut first = String::new();
            let _ = r.read_line(&mut first);
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                    break;
                }
            }
            let path = first.split_whitespace().nth(1).unwrap_or("");
            let (status, body) = match answer(path, &base) {
                Some(b) => ("200 OK", b),
                None => ("404 Not Found", b"not found".to_vec()),
            };
            let _ = write!(
                conn,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = conn.write_all(&body);
        }
    });
    (url, asked)
}

const LATEST: &str = "/repos/0xdeafcafe/rush/releases/latest";

/// GitHub's answer for a release tagged tag, with files names served at
/// /dl/<name>.
fn release_json(base: &str, tag: &str, names: &[String]) -> Vec<u8> {
    let assets: Vec<Value> = names
        .iter()
        .map(|n| json!({"name": n, "browser_download_url": format!("{base}/dl/{n}"), "size": 1}))
        .collect();
    serde_json::to_vec(
        &json!({"tag_name": tag, "name": tag, "prerelease": false, "assets": assets}),
    )
    .unwrap()
}

/// A tar.gz of files as the release workflow's tar makes it (ustar).
fn tar_gz(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut tar = Vec::new();
    for (name, body) in files {
        let mut h = [0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        h[100..108].copy_from_slice(b"0000755\0");
        h[108..116].copy_from_slice(b"0000000\0");
        h[116..124].copy_from_slice(b"0000000\0");
        h[124..136].copy_from_slice(format!("{:011o}\0", body.len()).as_bytes());
        h[136..148].copy_from_slice(b"00000000000\0");
        h[148..156].copy_from_slice(b"        ");
        h[156] = b'0';
        h[257..263].copy_from_slice(b"ustar\0");
        h[263..265].copy_from_slice(b"00");
        let sum: u32 = h.iter().map(|&b| b as u32).sum();
        h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        tar.extend_from_slice(&h);
        tar.extend_from_slice(body);
        tar.resize(tar.len().div_ceil(512) * 512, 0);
    }
    tar.resize(tar.len() + 1024, 0);
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&tar).unwrap();
    gz.finish().unwrap()
}

// The rush kept before an install is the one that was there, still, once the
// new one is renamed over it.
#[test]
fn keep_is_the_way_back() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("rush");
    std::fs::write(&exe, "old").unwrap();
    keep(&exe).unwrap();
    let new = dir.path().join("new");
    std::fs::write(&new, "new").unwrap();
    std::fs::rename(&new, &exe).unwrap();
    assert_eq!(std::fs::read_to_string(prev(&exe)).unwrap(), "old");
    keep(&exe).unwrap(); // and again, over the last one kept
    assert_eq!(
        std::fs::read_to_string(prev(&exe)).unwrap(),
        "new",
        "kept the second time"
    );
}

#[test]
fn newer_than() {
    for (cur, latest, want) in [
        ("0.2.0", "0.2.0", false),
        ("v0.2.0", "0.2.0", false),
        ("0.1.0", "0.2.0", true),
        ("0.2.0", "0.1.9", false),
        ("0.9.0", "0.10.0", true),
        ("1.0.0", "0.10.0", false),
        ("0.2.0-nightly.20261029", "0.2.0", true),
        ("0.2.0-nightly.20261029", "0.1.0", false),
        ("0.2.0", "0.3.0-nightly.20261101", true),
        ("0.2.0-nightly.20261029", "0.2.0-nightly.20261030", true),
        ("0.2.0-nightly.9", "0.2.0-nightly.10", true),
        // The betas, by number: beta.10 after beta.9, a release after both.
        ("0.1.0-beta.3", "0.1.0-beta.4", true),
        ("0.1.0-beta.9", "0.1.0-beta.10", true),
        ("0.1.0-beta.10", "0.1.0-beta.9", false),
        ("0.1.0-beta.10", "0.1.0", true),
        ("v0.1.0-beta.4", "0.1.0-beta.4", false),
        ("0.2.0-alpha.1", "0.2.0-alpha", false),
        ("0.2.0+abc", "0.2.0", false),
        // What isn't semver is never newer: no answer, no nag.
        ("0.2.0", "nightly", false),
        ("0.2", "0.3", false),
        ("0.2.0", "0.3.0.1", false),
        ("0.2.0", "0.3.0-", false),
        ("garbage", "0.3.0", false),
        ("0.2.0", "0.3.é", false),
    ] {
        assert_eq!(newer(cur, latest), want, "newer({cur}, {latest})");
    }
}

#[test]
fn current_from_build() {
    for (v, want) in [
        ("", None),
        ("  ", None),
        ("v", None),
        ("0.2.0", Some("0.2.0")),
        ("v0.2.0", Some("0.2.0")),
        ("0.2.0-nightly.20261029", Some("0.2.0-nightly.20261029")),
    ] {
        assert_eq!(current_from(v).as_deref(), want, "{v:?}");
    }
}

#[test]
fn latest_reads_githubs_answer() {
    let (url, _) = serving(Box::new(|p, base| {
        (p == LATEST).then(|| release_json(base, "v0.3.0", &["a.tar.gz".into()]))
    }));
    let l = fetch(&url).unwrap();
    assert_eq!(l.version, "0.3.0");
    assert_eq!(l.short(), "v0.3.0");
    assert_eq!(
        l.assets,
        [Asset {
            name: "a.tar.gz".into(),
            url: format!("{url}/dl/a.tar.gz"),
        }]
    );
}

#[test]
fn github_failures_say_so() {
    let (url, _) = serving(Box::new(|_, _| None));
    assert_eq!(
        fetch(&url).unwrap_err().0,
        "GitHub has no release of rush yet"
    );

    let (url, _) = serving(Box::new(|_, _| Some(b"{\"tag_name\":\"\"}".to_vec())));
    assert_eq!(
        fetch(&url).unwrap_err().0,
        "GitHub's newest release of rush has no tag"
    );
}

// An answer far bigger than a release isn't read whole.
#[test]
fn big_answer_is_refused() {
    let (url, _) = serving(Box::new(|_, _| {
        Some(format!("\"{}\"", "a".repeat(2 << 20)).into_bytes())
    }));
    assert!(fetch(&url).is_err());
}

/// A host that notes what it's told.
#[derive(Default)]
struct Notes {
    down: bool,
    logs: Mutex<Vec<(String, Value)>>,
    done: Mutex<Vec<Option<String>>>,
}

impl Host for Notes {
    fn log(&self, kind: &str, fields: Value) {
        self.logs.lock().unwrap().push((kind.to_string(), fields));
    }
    fn net_run(&self, _job: &str) -> bool {
        !self.down
    }
    fn net_done(&self, _job: &str, err: Option<&str>) {
        self.done.lock().unwrap().push(err.map(str::to_string));
    }
}

fn at(s: &str) -> Ms {
    rush_core::time::parse_rfc3339(s)
}

#[test]
fn check_asks_once_per_every() {
    let (url, asked) = serving(Box::new(|p, base| {
        (p == LATEST).then(|| release_json(base, "v0.3.0", &[]))
    }));
    let dir = tempfile::tempdir().unwrap();
    // Go's rush keeps its own answer in the same folder; it's left alone.
    let go = r#"{"checked":"2026-10-01T02:00:00+02:00","latest":{"Version":"v0.0.0-20260924103914-d3b737083d4a","Time":"2026-09-24T10:39:14Z"}}"#;
    std::fs::write(dir.path().join("update.json"), go).unwrap();
    let t0 = at("2026-10-01T00:00:00Z");
    let notes = Notes::default();

    let (l, newer) = check_in(dir.path(), &url, "0.2.0", &notes, t0, false);
    assert_eq!(l.version, "0.3.0");
    assert!(newer);
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    assert_eq!(*notes.done.lock().unwrap(), [None]);
    assert_eq!(
        notes.logs.lock().unwrap()[0],
        (
            "update-checked".to_string(),
            json!({"current": "0.2.0", "latest": "0.3.0"})
        )
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("update.json")).unwrap(),
        go
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join(CACHE)).unwrap(),
        format!(r#"{{"checked":{t0},"latest":{{"version":"0.3.0","assets":[]}}}}"#)
    );

    // Within Every, the answer kept is the answer.
    let (l2, newer2) = check_in(dir.path(), &url, "0.3.0", &notes, t0 + 60_000, false);
    assert_eq!(l2, l);
    assert!(!newer2);
    assert_eq!(asked.load(Ordering::SeqCst), 1, "asked again within Every");

    // After it, GitHub is asked again; unless the network is down.
    let down = Notes {
        down: true,
        ..Default::default()
    };
    let later = t0 + EVERY.as_millis() as Ms + 1;
    assert_eq!(
        check_in(dir.path(), &url, "0.2.0", &down, later, false),
        (Release::default(), false)
    );
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    check_in(dir.path(), &url, "0.2.0", &notes, later, false);
    assert_eq!(asked.load(Ordering::SeqCst), 2);
}

/// Asked for (r on Settings › Updates), GitHub is asked again within the
/// hour: a release out since the last look is seen at once, and kept.
#[test]
fn forced_check_asks_again() {
    let tag = Arc::new(Mutex::new("v0.1.0-beta.7".to_string()));
    let t = tag.clone();
    let (url, asked) = serving(Box::new(move |p, base| {
        (p == LATEST).then(|| release_json(base, &t.lock().unwrap(), &[]))
    }));
    let dir = tempfile::tempdir().unwrap();
    let t0 = at("2026-11-05T10:00:00Z");
    let cur = "0.1.0-beta.7";
    let (l, newer) = check_in(dir.path(), &url, cur, &Quiet, t0, false);
    assert_eq!((l.version.as_str(), newer), ("0.1.0-beta.7", false));
    *tag.lock().unwrap() = "v0.1.0-beta.8".into();
    let (l, newer) = check_in(dir.path(), &url, cur, &Quiet, t0 + 60_000, false);
    assert_eq!((l.version.as_str(), newer), ("0.1.0-beta.7", false), "kept");
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    let (l, newer) = check_in(dir.path(), &url, cur, &Quiet, t0 + 120_000, true);
    assert_eq!(
        (l.version.as_str(), newer),
        ("0.1.0-beta.8", true),
        "forced"
    );
    assert_eq!(asked.load(Ordering::SeqCst), 2);
    // What it found is kept for the next look that isn't forced.
    let (l, _) = check_in(dir.path(), &url, cur, &Quiet, t0 + 180_000, false);
    assert_eq!(l.version, "0.1.0-beta.8");
    assert_eq!(asked.load(Ordering::SeqCst), 2);
}

#[test]
fn check_failure_is_logged_not_kept() {
    let (url, _) = serving(Box::new(|_, _| None));
    let dir = tempfile::tempdir().unwrap();
    let notes = Notes::default();
    assert_eq!(
        check_in(dir.path(), &url, "0.2.0", &notes, 1, false),
        (Release::default(), false)
    );
    assert_eq!(
        *notes.done.lock().unwrap(),
        [Some("GitHub has no release of rush yet".to_string())]
    );
    assert!(!dir.path().join(CACHE).exists());
}

#[test]
fn homebrew_is_found_by_its_cellar() {
    for (exe, want) in [
        (
            "/opt/homebrew/Cellar/rush/0.2.0/bin/rush",
            Some("/opt/homebrew/bin/brew"),
        ),
        (
            "/usr/local/Cellar/rush/0.2.0_1/bin/rush",
            Some("/usr/local/bin/brew"),
        ),
        ("/opt/homebrew/bin/rush", None),
        ("/Users/a/.cargo/bin/rush", None),
        ("/opt/homebrew/Cellar/other/1.0/bin/rush", None),
    ] {
        assert_eq!(homebrew(Path::new(exe)), want.map(PathBuf::from), "{exe}");
    }
}

/// A host that keeps the steps it's shown.
#[derive(Default)]
struct Steps(Mutex<Vec<String>>);

impl Host for Steps {
    fn step(&self, what: &str) {
        self.0.lock().unwrap().push(what.to_string());
    }
}

#[test]
fn install_under_homebrew_runs_brew_upgrade() {
    let (url, _) = serving(Box::new(|p, base| {
        (p == LATEST).then(|| release_json(base, "v0.3.0", &[]))
    }));
    let prefix = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let exe = prefix.path().join("Cellar/rush/0.2.0/bin/rush");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, "old").unwrap();
    let ran = prefix.path().join("ran");

    // No brew where it should be.
    assert_eq!(
        install_at(&url, "0.2.0", &exe, state.path(), &Quiet)
            .unwrap_err()
            .0,
        format!(
            "rush was installed with Homebrew, but there's no brew at {}",
            prefix.path().join("bin/brew").display()
        )
    );

    // brew's tap is fetched by name first, then the upgrade doesn't fetch
    // it again; each line brew prints is a step shown.
    fake_brew(prefix.path(), 0, Some("0.3.0"));
    let steps = Steps::default();
    let l = install_at(&url, "0.2.0", &exe, state.path(), &steps).unwrap();
    assert_eq!(l.version, "0.3.0");
    assert_eq!(
        std::fs::read_to_string(&ran).unwrap(),
        "update --quiet noauto=\nupgrade 0xdeafcafe/tap/rush noauto=1\n"
    );
    assert_eq!(
        *steps.0.lock().unwrap(),
        [
            "asking GitHub for the newest rush…",
            "brew update: fetching the tap…",
            "brew upgrade 0xdeafcafe/tap/rush…",
            "==> Upgrading 0xdeafcafe/tap/rush",
        ]
    );
    // brew put it in place: the rush in the Cellar isn't touched here.
    assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old");
    assert!(!prev(&exe).exists());
    assert!(state.path().join(CACHE).exists());

    // brew failing is brew's words, and nothing is kept.
    let state = tempfile::tempdir().unwrap();
    std::fs::remove_file(&ran).unwrap();
    fake_brew(prefix.path(), 1, None);
    assert_eq!(
        install_at(&url, "0.2.0", &exe, state.path(), &Quiet)
            .unwrap_err()
            .0,
        "brew upgrade: ==> Upgrading 0xdeafcafe/tap/rush\nError: no bottle"
    );
    assert!(!state.path().join(CACHE).exists());
}

// A brew whose tap is behind answers the upgrade with success and installs
// nothing: that's said, not taken for an update.
#[test]
fn brew_that_installs_nothing_is_no_update() {
    let prefix = tempfile::tempdir().unwrap();
    let brew = prefix.path().join("bin/brew");
    fake_brew(prefix.path(), 0, None);
    let e = brew_upgrade(&brew, "0.1.0-beta.4", &Quiet).unwrap_err().0;
    assert_eq!(
        e,
        "brew upgrade left rush as it was: brew's tap has no v0.1.0-beta.4 yet · brew said: ==> Upgrading 0xdeafcafe/tap/rush"
    );
    // The version brew installed, with a revision or without.
    std::fs::create_dir_all(prefix.path().join("Cellar/rush/0.1.0-beta.4_1")).unwrap();
    assert!(brew_upgrade(&brew, "0.1.0-beta.4", &Quiet).is_ok());
    assert!(brew_upgrade(&brew, "0.1.0-beta.40", &Quiet).is_err());
}

/// A GitHub serving release v0.3.0 with tgz as this machine's tar.gz and
/// sum as its .sha256.
fn serving_release(tgz: Vec<u8>, sum: String) -> String {
    let name = tarball("0.3.0", target().unwrap_or("none"));
    let sum_name = format!("{name}.sha256");
    let (url, _) = serving(Box::new(move |p, base| {
        if p == LATEST {
            Some(release_json(
                base,
                "v0.3.0",
                &[name.clone(), sum_name.clone()],
            ))
        } else if p == format!("/dl/{name}") {
            Some(tgz.clone())
        } else if p == format!("/dl/{sum_name}") {
            Some(sum.clone().into_bytes())
        } else {
            None
        }
    }));
    url
}

/// The files in dir, by name.
fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn install_replaces_the_running_rush() {
    let tgz = tar_gz(&[
        ("rush", b"new rush"),
        ("LICENSE", b"MIT"),
        ("README.md", b"# rush"),
    ]);
    let name = tarball("0.3.0", target().unwrap_or("none"));
    let sum = format!("{}  {name}\n", hex(&Sha256::digest(&tgz)));
    let url = serving_release(tgz, sum);
    let bin = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let exe = bin.path().join("rush");
    std::fs::write(&exe, "old rush").unwrap();
    let notes = Notes::default();

    let res = install_at(&url, "0.2.0", &exe, state.path(), &notes);
    if target().is_none() {
        assert_eq!(
            res.unwrap_err().0,
            "there's no release of rush built for this machine"
        );
        return;
    }
    assert_eq!(res.unwrap().version, "0.3.0");
    assert_eq!(std::fs::read_to_string(&exe).unwrap(), "new rush");
    assert_eq!(std::fs::read_to_string(prev(&exe)).unwrap(), "old rush");
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&exe).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
    assert_eq!(
        names(bin.path()),
        ["rush", "rush.prev"],
        "nothing left over"
    );
    assert!(notes.logs.lock().unwrap().is_empty());
    let c: Cache =
        serde_json::from_slice(&std::fs::read(state.path().join(CACHE)).unwrap()).unwrap();
    assert_eq!(c.latest.version, "0.3.0");
}

#[test]
fn install_refuses_what_wasnt_released() {
    let Some(target) = target() else { return };
    let name = tarball("0.3.0", target);
    let good = tar_gz(&[("rush", b"new rush")]);
    let sum = format!("{}  {name}\n", hex(&Sha256::digest(&good)));
    let cases: Vec<(Vec<u8>, String, String)> = vec![
        // Not what its checksum says.
        (
            tar_gz(&[("rush", b"evil")]),
            sum.clone(),
            format!("{name} isn't what was released: its sha256 is"),
        ),
        // No rush in it.
        {
            let t = tar_gz(&[("README.md", b"# rush")]);
            let s = hex(&Sha256::digest(&t));
            (t, s, format!("{name}: no rush in it"))
        },
        // Not a tar.gz at all.
        {
            let t = b"<html>".to_vec();
            let s = hex(&Sha256::digest(&t));
            (t, s, format!("{name}: not a tar.gz"))
        },
    ];
    for (tgz, sum, want) in cases {
        let url = serving_release(tgz, sum);
        let bin = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let exe = bin.path().join("rush");
        std::fs::write(&exe, "old rush").unwrap();
        let err = install_at(&url, "0.2.0", &exe, state.path(), &Quiet)
            .unwrap_err()
            .0;
        assert!(err.starts_with(&want), "{err}");
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old rush");
        assert_eq!(names(bin.path()), ["rush"], "nothing left over");
        assert!(!state.path().join(CACHE).exists());
    }

    // A release without this machine's files says which is missing.
    let (url, _) = serving(Box::new(|p, base| {
        (p == LATEST).then(|| release_json(base, "v0.3.0", &[]))
    }));
    let bin = tempfile::tempdir().unwrap();
    let exe = bin.path().join("rush");
    std::fs::write(&exe, "old rush").unwrap();
    assert_eq!(
        install_at(&url, "0.2.0", &exe, bin.path(), &Quiet)
            .unwrap_err()
            .0,
        format!("release v0.3.0 has no {name}")
    );

    // A rush not called rush is left alone.
    let other = bin.path().join("rush-dev");
    std::fs::write(&other, "dev").unwrap();
    let url = serving_release(good, sum);
    assert!(
        install_at(&url, "0.2.0", &other, bin.path(), &Quiet)
            .unwrap_err()
            .0
            .ends_with("isn't called rush, so it's left alone")
    );
}

/// A release that isn't newer than the rush running is never installed:
/// the same one again, an older one, or the release a newer nightly is
/// ahead of; a nightly's own release is newer than it.
#[test]
fn install_refuses_what_isnt_newer() {
    for cur in ["0.3.0", "0.4.0", "0.3.1-nightly.20261030"] {
        let url = serving_release(tar_gz(&[("rush", b"new rush")]), String::new());
        let bin = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let exe = bin.path().join("rush");
        std::fs::write(&exe, "old rush").unwrap();
        assert_eq!(
            install_at(&url, cur, &exe, state.path(), &Quiet)
                .unwrap_err()
                .0,
            format!("rush v{cur} is the newest: v0.3.0 isn't newer"),
        );
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old rush");
        assert_eq!(names(bin.path()), ["rush"], "nothing left over");
        assert!(!state.path().join(CACHE).exists());
    }
    // Under Homebrew too: brew isn't run.
    let (url, _) = serving(Box::new(|p, base| {
        (p == LATEST).then(|| release_json(base, "v0.3.0", &[]))
    }));
    let prefix = tempfile::tempdir().unwrap();
    let exe = prefix.path().join("Cellar/rush/0.3.0/bin/rush");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, "old").unwrap();
    fake_brew(prefix.path(), 0, Some("0.3.0"));
    assert!(install_at(&url, "0.3.0", &exe, prefix.path(), &Quiet).is_err());
    assert!(!prefix.path().join("ran").exists(), "brew ran");
    // The nightly before a release goes on to it.
    assert!(newer("0.3.0-nightly.20261029", "0.3.0"));
}

// What tar itself makes reads too: a PAX header (here for a long name)
// before a file is stepped over.
#[test]
fn archive_reads_what_tar_makes() {
    let Some(tar) = ["/usr/bin/tar", "/bin/tar"]
        .into_iter()
        .find(|p| Path::new(p).exists())
    else {
        return;
    };
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("src");
    std::fs::create_dir(&src).unwrap();
    std::fs::write(src.join("rush"), "the rush").unwrap();
    let long = format!("{}.md", "n".repeat(150));
    std::fs::write(src.join(&long), "long").unwrap();
    let out = d.path().join("a.tar.gz");
    let ok = std::process::Command::new(tar)
        .args(["--format", "pax", "-czf"])
        .arg(&out)
        .arg("-C")
        .arg(&src)
        .args([long.as_str(), "./rush"])
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let b = std::fs::read(&out).unwrap();
    assert_eq!(archive::find(&b, "rush", 1 << 20).unwrap(), b"the rush");
}

#[test]
fn archive_is_bounded() {
    let tgz = tar_gz(&[("rush", &[7u8; 4096])]);
    assert!(archive::find(&tgz, "rush", 1024).is_err());
    assert_eq!(
        archive::find(&tgz, "./rush", 1 << 20).unwrap_err(),
        "no ./rush in it"
    );
}

// ---- notes.rs: what's new between two versions (new in the port) ----

const RELEASES: &str = "/repos/0xdeafcafe/rush/releases?per_page=30";

const NIGHTLY_BODY: &str = "Automated nightly build of fe352415. macOS binaries are ad-hoc or Developer ID signed depending on repository secrets. Not for production use.

## Since the last nightly

- merge: a failed check's lines picked by linetag's net
- merge: rush watch run keeps a live record
";

const BETA8_BODY: &str = "## Since v0.1.0-beta.7

- merge: the Updates page says when it's checking

Install with Homebrew: `brew install 0xdeafcafe/tap/rush`

SHA-256:
```
a4d8cee0  rush-0.1.0-beta.8-aarch64-apple-darwin.tar.gz
```

<!-- Release notes generated using configuration in .github/release.yml -->
## What's Changed
* Add **bold** `code` by @alex in https://github.com/0xdeafcafe/rush/pull/12

## New Contributors
* @bob made their first contribution in https://github.com/0xdeafcafe/rush/pull/13

**Full Changelog**: https://github.com/0xdeafcafe/rush/compare/v0.1.0-beta.7...v0.1.0-beta.8";

/// GitHub's list of the newest releases: a nightly, three betas, a draft
/// and a tag that isn't a version.
fn releases_json() -> Vec<u8> {
    let r = |tag: &str, name: &str, body: &str, draft: bool| {
        json!({
            "tag_name": tag, "name": name, "body": body, "draft": draft,
            "html_url": format!("https://github.com/0xdeafcafe/rush/releases/tag/{tag}"),
            "assets": [],
        })
    };
    serde_json::to_vec(&json!([
        r(
            "nightly",
            "Nightly (0.1.0-nightly.20261105)",
            NIGHTLY_BODY,
            false
        ),
        r("v0.2.0", "rush 0.2.0", "not out yet", true),
        r("v0.1.0-beta.8", "rush 0.1.0-beta.8", BETA8_BODY, false),
        r(
            "v0.1.0-beta.7",
            "rush 0.1.0-beta.7",
            "- merge: seven",
            false
        ),
        r("v0.1.0-beta.6", "rush 0.1.0-beta.6", "- merge: six", false),
        r("odd", "odd", "- not a version", false),
    ]))
    .unwrap()
}

fn serving_releases() -> (String, Arc<AtomicUsize>) {
    serving(Box::new(|p, _| (p == RELEASES).then(releases_json)))
}

fn versions(ns: &[crate::Notes]) -> Vec<&str> {
    ns.iter().map(|n| n.version.as_str()).collect()
}

/// The releases after old up to new, newest first, by semver's order: a
/// nightly sorts before its release, so between betas there's none, and
/// a draft is never among them.
#[test]
fn notes_between_two_versions() {
    let (url, _) = serving_releases();
    for (old, new, want) in [
        (
            "0.1.0-beta.6",
            "0.1.0-beta.8",
            vec!["0.1.0-beta.8", "0.1.0-beta.7"],
        ),
        ("v0.1.0-beta.7", "v0.1.0-beta.8", vec!["0.1.0-beta.8"]),
        ("0.1.0-beta.5", "0.1.0-beta.6", vec!["0.1.0-beta.6"]),
        (
            "0.1.0-nightly.20261104",
            "0.1.0-nightly.20261105",
            vec!["0.1.0-nightly.20261105"],
        ),
        ("0.1.0-beta.8", "0.1.0-beta.8", vec![]),
        ("0.1.0-beta.8", "0.1.0-beta.7", vec![]),
        ("0.1.0", "0.2.0", vec![]),
        ("garbage", "0.1.0-beta.8", vec![]),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let got = notes::between_in(dir.path(), &url, old, new, &Quiet, 1).unwrap();
        assert_eq!(versions(&got), want, "between({old}, {new})");
    }
}

/// One release's notes by version, v or not, or the nightly by its tag.
#[test]
fn notes_of_one_release() {
    let (url, _) = serving_releases();
    let dir = tempfile::tempdir().unwrap();
    for (v, want) in [
        ("0.1.0-beta.7", Some("0.1.0-beta.7")),
        ("v0.1.0-beta.7", Some("0.1.0-beta.7")),
        ("nightly", Some("0.1.0-nightly.20261105")),
        ("0.1.0-nightly.20261105", Some("0.1.0-nightly.20261105")),
        ("0.1.0-nightly.20261101", None),
        ("0.2.0", None),
    ] {
        let got = notes::of_in(dir.path(), &url, v, &Quiet, 1).unwrap();
        assert_eq!(got.as_ref().map(|n| n.version.as_str()), want, "{v}");
    }
    let n = notes::of_in(dir.path(), &url, "0.1.0-beta.8", &Quiet, 1)
        .unwrap()
        .unwrap();
    assert_eq!(n.tag, "v0.1.0-beta.8");
    assert_eq!(
        n.url,
        "https://github.com/0xdeafcafe/rush/releases/tag/v0.1.0-beta.8"
    );
}

/// GitHub is asked once for an hour while it has the version wanted; for
/// one it didn't have, again after five minutes, not at every look.
#[test]
fn notes_are_kept() {
    let (url, asked) = serving_releases();
    let dir = tempfile::tempdir().unwrap();
    let t0 = at("2026-11-05T10:00:00Z");
    let n = |old, new, t| notes::between_in(dir.path(), &url, old, new, &Quiet, t).unwrap();
    assert_eq!(n("0.1.0-beta.7", "0.1.0-beta.8", t0).len(), 1);
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    assert!(dir.path().join(NOTES_CACHE).exists());
    assert_eq!(n("0.1.0-beta.6", "0.1.0-beta.8", t0 + 30 * 60_000).len(), 2);
    assert_eq!(asked.load(Ordering::SeqCst), 1, "kept for an hour");
    // A nightly GitHub no longer has: not asked again straight away.
    assert!(n("0.1.0-nightly.1", "0.1.0-nightly.2", t0 + 60_000).is_empty());
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    assert!(n("0.1.0-nightly.1", "0.1.0-nightly.2", t0 + 6 * 60_000).is_empty());
    assert_eq!(asked.load(Ordering::SeqCst), 2, "after five minutes");
    // Two hours on, asked again.
    n("0.1.0-beta.7", "0.1.0-beta.8", t0 + 2 * 60 * 60_000);
    assert_eq!(asked.load(Ordering::SeqCst), 3);
}

/// A host whose network is down.
struct Offline;

impl Host for Offline {
    fn net_run(&self, _job: &str) -> bool {
        false
    }
}

/// With the network down and nothing kept, it says so; what was kept
/// stands in for an answer it can't get.
#[test]
fn notes_without_the_network() {
    let dir = tempfile::tempdir().unwrap();
    let nowhere = "http://127.0.0.1:9";
    assert_eq!(
        notes::between_in(dir.path(), nowhere, "0.1.0", "0.2.0", &Offline, 1)
            .unwrap_err()
            .0,
        "the network is down"
    );
    let (url, _) = serving_releases();
    notes::between_in(dir.path(), &url, "0.1.0-beta.7", "0.1.0-beta.8", &Quiet, 1).unwrap();
    let later = 3 * 60 * 60_000;
    for host in [&Quiet as &dyn Host, &Offline] {
        let got = notes::between_in(
            dir.path(),
            nowhere,
            "0.1.0-beta.7",
            "0.1.0-beta.8",
            host,
            later,
        )
        .unwrap();
        assert_eq!(versions(&got), ["0.1.0-beta.8"], "kept, GitHub unreachable");
    }
}

/// What notes say, the boilerplate left out.
#[test]
fn tidy_keeps_what_changed() {
    use crate::Item::{Bullet, Heading, Text};
    let b = |s: &str| Bullet(s.into());
    let h = |s: &str| Heading(s.into());
    for (body, want) in [
        (
            NIGHTLY_BODY,
            vec![
                h("Since the last nightly"),
                b("a failed check's lines picked by linetag's net"),
                b("rush watch run keeps a live record"),
            ],
        ),
        (
            BETA8_BODY,
            vec![
                h("Since v0.1.0-beta.7"),
                b("the Updates page says when it's checking"),
                b("Add bold code (#12)"),
            ],
        ),
        // Only GitHub's own lines: nothing.
        (
            "Install with Homebrew: `brew install 0xdeafcafe/tap/rush`\n\nSHA-256:\n```\nabc  x.tar.gz\n```\n\n\n**Full Changelog**: https://github.com/0xdeafcafe/rush/compare/v0.1.0-beta.6...v0.1.0-beta.7",
            vec![],
        ),
        ("", vec![]),
        (
            "Some words.\r\n* one\r\n+ two\r\n-   \r\n# Empty\r\n## Kept\r\n- three",
            vec![
                Text("Some words.".into()),
                b("one"),
                b("two"),
                h("Kept"),
                b("three"),
            ],
        ),
        // A bullet "in" something that isn't a PR keeps its words.
        (
            "- runs in https://example.com/x",
            vec![b("runs in https://example.com/x")],
        ),
    ] {
        assert_eq!(tidy(body), want, "{body:?}");
    }
}

/// For a terminal: each release, what's new in it up to most lines in
/// all, how many more, and its page.
#[test]
fn notes_as_text() {
    let n = |v: &str, body: &str| crate::Notes {
        version: v.into(),
        tag: format!("v{v}"),
        body: body.into(),
        url: format!("https://github.com/0xdeafcafe/rush/releases/tag/v{v}"),
    };
    let ns = [
        n("0.1.0-beta.8", "- one\n- two\n- three"),
        n("0.1.0-beta.7", "- four"),
        n("0.1.0-beta.6", "**Full Changelog**: x"),
    ];
    assert_eq!(
        text(&ns, 2),
        "what's new in v0.1.0-beta.8
  - one
  - two
  … and 1 more
  https://github.com/0xdeafcafe/rush/releases/tag/v0.1.0-beta.8

what's new in v0.1.0-beta.7
  … and 1 more
  https://github.com/0xdeafcafe/rush/releases/tag/v0.1.0-beta.7

what's new in v0.1.0-beta.6
  nothing written down for it
  https://github.com/0xdeafcafe/rush/releases/tag/v0.1.0-beta.6
"
    );
    assert_eq!(text(&[], 10), "");
}

// Each machine downloads the tarball built for it: a Linux arm64 rush never
// takes the Mac's.
#[test]
fn target_is_this_machines_release() {
    let want = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("aarch64-apple-darwin")
    } else if cfg!(all(
        target_os = "linux",
        target_env = "gnu",
        target_arch = "x86_64"
    )) {
        Some("x86_64-unknown-linux-gnu")
    } else if cfg!(all(
        target_os = "linux",
        target_env = "gnu",
        target_arch = "aarch64"
    )) {
        Some("aarch64-unknown-linux-gnu")
    } else {
        None
    };
    assert_eq!(target(), want);
    if let Some(t) = target() {
        let os = if cfg!(target_os = "macos") {
            "darwin"
        } else {
            "linux"
        };
        assert!(
            t.contains(os) && t.starts_with(std::env::consts::ARCH),
            "{t}"
        );
    }
}

/// What the file name in dir says, "" when there is none.
fn inside(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap_or_default()
}

/// As Homebrew leaves the rush it installs.
fn read_only(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o555)).unwrap();
}

// Installed with nobody asking: a newer release is put in place once it
// starts, and nothing is done when none is newer.
#[test]
fn a_release_installs_by_itself() {
    if target().is_none() {
        return;
    }
    let tgz = tar_gz(&[("rush", b"new rush")]);
    let name = tarball("0.3.0", target().unwrap_or("none"));
    let sum = format!("{}  {name}\n", hex(&Sha256::digest(&tgz)));
    let url = serving_release(tgz, sum);
    let (bin, state) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let exe = bin.path().join("rush");
    std::fs::write(&exe, "old rush").unwrap();
    read_only(&exe);
    let run = |cur: &str| {
        let ok = |p: &Path| {
            assert_eq!(p, exe);
            Ok(())
        };
        by_itself_at(&url, cur, &exe, state.path(), &Quiet, now(), &ok)
    };
    for cur in ["0.3.0", "0.4.0-beta.1"] {
        assert!(run(cur).is_none(), "{cur}: not an update");
    }
    assert_eq!(inside(bin.path(), "rush"), "old rush");
    assert_eq!(run("0.2.0").unwrap().unwrap().version, "0.3.0");
    assert_eq!(inside(bin.path(), "rush"), "new rush");
}

// A release that doesn't start here is taken out, the rush before put back
// as it was (its date too, so nothing takes it for another), and that
// release isn't tried again; the one after it is.
#[test]
fn a_release_that_does_not_start_is_undone() {
    if target().is_none() {
        return;
    }
    let tgz = tar_gz(&[("rush", b"broken rush")]);
    let name = tarball("0.3.0", target().unwrap_or("none"));
    let sum = format!("{}  {name}\n", hex(&Sha256::digest(&tgz)));
    let url = serving_release(tgz, sum);
    let (bin, state) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let exe = bin.path().join("rush");
    std::fs::write(&exe, "old rush").unwrap();
    let old = std::time::UNIX_EPOCH + Duration::from_secs(1_790_000_000);
    let f = std::fs::File::options().write(true).open(&exe).unwrap();
    f.set_modified(old).unwrap();
    drop(f);
    read_only(&exe);
    let bad = |p: &Path| match std::fs::read_to_string(p).unwrap().as_str() {
        "broken rush" => Err("killed".to_string()),
        _ => Ok(()),
    };
    let run = || by_itself_at(&url, "0.2.0", &exe, state.path(), &Quiet, now(), &bad);
    let e = run().unwrap().unwrap_err().0;
    assert_eq!(
        e,
        "rush v0.3.0 doesn't start here (killed): the one before is back"
    );
    assert_eq!(inside(bin.path(), "rush"), "old rush");
    let at = std::fs::metadata(&exe).unwrap().modified().unwrap();
    assert_eq!(at, old);
    assert!(run().is_none(), "tried again");
    std::fs::write(state.path().join(UNDONE), "0.2.9").unwrap();
    assert!(run().is_some(), "a release after the bad one is tried");
}

// Under Homebrew the new rush is looked at where brew's opt link has it,
// and an upgrade that leaves none there puts the old one back but may be
// tried again.
#[test]
fn a_brew_upgrade_that_breaks_off_is_put_back() {
    let (url, _) = serving(Box::new(|p, base| {
        (p == LATEST).then(|| release_json(base, "v0.3.0", &[]))
    }));
    let (prefix, state) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let exe = prefix.path().join("Cellar/rush/0.2.0/bin/rush");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, "old").unwrap();
    fake_brew(prefix.path(), 1, None);
    let looked = std::cell::RefCell::new(Vec::new());
    let gone = |p: &Path| {
        looked.borrow_mut().push(p.to_path_buf());
        Err("no such file".to_string())
    };
    let r = by_itself_at(&url, "0.2.0", &exe, state.path(), &Quiet, now(), &gone);
    assert!(r.unwrap().unwrap_err().0.contains("the one before is back"));
    assert_eq!(*looked.borrow(), [prefix.path().join("opt/rush/bin/rush")]);
    assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old");
    assert!(!state.path().join(UNDONE).exists(), "it may work next time");
}

// A brew that's stuck is ended, and says so, rather than waited on for ever.
#[test]
fn a_stuck_brew_is_ended() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let brew = d.path().join("brew");
    std::fs::write(&brew, "#!/bin/sh\nexec tail -f /dev/null\n").unwrap();
    std::fs::set_permissions(&brew, std::fs::Permissions::from_mode(0o755)).unwrap();
    let e = run_brew(&brew, &["update"], &[], &Quiet, Duration::from_millis(50)).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::TimedOut);
    assert!(e.to_string().contains("Homebrew is stuck"), "{e}");
}
