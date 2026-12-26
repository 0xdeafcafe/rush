//! The running rush as a file to start again. An install removes the old
//! rush before it writes the new one (go install does; a package manager
//! may too), so a rush started in that gap fails with "no such file or
//! directory", or starts half a file. path waits out the gap.
//!
//! Ported from internal/selfexe/selfexe.go:1-49.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// How long path waits for an install to finish writing rush.
pub const SETTLE: Duration = Duration::from_secs(3);

/// std::env::current_exe, or the rush installed over it since.
pub fn exe() -> std::io::Result<PathBuf> {
    std::env::current_exe().map(replaced)
}

/// Linux says "<path> (deleted)" of a running program another file has
/// taken the place of: that file, where there's one to start.
fn replaced(exe: PathBuf) -> PathBuf {
    let path = exe.as_os_str().as_bytes().strip_suffix(b" (deleted)");
    let runs = |p: &&Path| {
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    match path.map(|p| Path::new(OsStr::from_bytes(p))).filter(runs) {
        Some(p) if !exe.exists() => p.to_path_buf(),
        _ => exe,
    }
}

/// [`exe`] once the file there can be started: until it's there and has
/// stopped growing, for up to SETTLE.
pub fn path() -> std::io::Result<PathBuf> {
    let exe = exe()?;
    wait(&exe, SETTLE)?;
    Ok(exe)
}

/// The running rush, links resolved, as hooks and other files that
/// outlive this rush name it: one Homebrew installed is named by its opt
/// link (see [`installed`]), which a `brew upgrade` keeps. None when the
/// running program can't be found.
pub fn resolved() -> Option<PathBuf> {
    exe().ok().map(named)
}

/// The rush process pid runs, named as [`resolved`] names this one; None
/// when that can't be told.
pub fn of_pid(pid: i64) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    #[cfg(not(target_os = "linux"))]
    let exe = {
        let mut b = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        // SAFETY: b is as long as the call is told.
        let n = unsafe { libc::proc_pidpath(pid as i32, b.as_mut_ptr().cast(), b.len() as u32) };
        if n <= 0 {
            return None;
        }
        PathBuf::from(OsStr::from_bytes(&b[..n as usize]))
    };
    Some(named(replaced(exe)))
}

fn named(exe: PathBuf) -> PathBuf {
    installed(&std::fs::canonicalize(&exe).unwrap_or(exe))
}

/// exe (links resolved) as its installer keeps naming it. Homebrew puts
/// each version in a folder of its own, <prefix>/Cellar/<name>/<version>,
/// and removes it once a newer one is in, so a hook naming that folder
/// stops working at the next upgrade; <prefix>/opt/<name> always links
/// the installed version. A version an upgrade has since removed is
/// named by the opt link too: that is what's installed now. Anything
/// else, or an opt link to another version still there, is exe itself.
pub fn installed(exe: &Path) -> PathBuf {
    let s = exe.to_string_lossy();
    if let Some(i) = s.rfind("/Cellar/") {
        let (prefix, rest) = (&s[..i], &s[i + "/Cellar/".len()..]);
        let mut parts = rest.splitn(3, '/');
        if let (Some(name), Some(_version), Some(inside)) =
            (parts.next(), parts.next(), parts.next())
        {
            let opt = PathBuf::from(format!("{prefix}/opt/{name}/{inside}"));
            if std::fs::canonicalize(&opt).is_ok_and(|p| p == exe || !exe.exists()) {
                return opt;
            }
        }
    }
    exe.to_path_buf()
}

/// Blocks until the file at exe is there and not being written, for up to
/// settle. A file last written a while ago is settled at once.
pub fn wait(exe: &Path, settle: Duration) -> std::io::Result<()> {
    const TICK: Duration = Duration::from_millis(50);
    let deadline = Instant::now() + settle;
    let mut last: Option<(u64, SystemTime)> = None;
    loop {
        let got = std::fs::metadata(exe).and_then(|m| Ok((m.len(), m.modified()?)));
        if let Ok((size, at)) = &got {
            let old = SystemTime::now()
                .duration_since(*at)
                .is_ok_and(|d| d > Duration::from_secs(1));
            if old || last == Some((*size, *at)) {
                return Ok(());
            }
        }
        last = got.as_ref().ok().copied();
        if Instant::now() > deadline {
            return match got {
                Err(e) => Err(std::io::Error::new(
                    e.kind(),
                    format!(
                        "rush isn't at {} (is it being installed?): {e}",
                        exe.display()
                    ),
                )),
                Ok(_) => Ok(()),
            };
        }
        std::thread::sleep(TICK);
    }
}

/// Whether the rush at exe starts: --version, within most. macOS scans a
/// new program as it's first run, which can take several seconds.
pub fn starts(exe: &Path, most: Duration) -> Result<(), String> {
    let mut child = std::process::Command::new(exe)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) if s.success() => return Ok(()),
            Ok(Some(s)) => {
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    let _ = std::io::Read::read_to_string(&mut e, &mut err);
                }
                return Err(format!("{s}: {}", err.trim()));
            }
            Ok(None) if start.elapsed() > most => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("--version didn't answer in {}s", most.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Only a rush that's there to start stands in for one that's gone.
    #[test]
    fn a_replaced_rush_is_found() {
        let d = tempfile::tempdir().unwrap();
        let rush = d.path().join("rush");
        let gone = d.path().join("rush (deleted)");
        let mode = |m| std::fs::set_permissions(&rush, std::fs::Permissions::from_mode(m)).unwrap();
        assert_eq!(replaced(gone.clone()), gone, "nothing took its place");
        std::fs::write(&rush, "new").unwrap();
        mode(0o644);
        assert_eq!(replaced(gone.clone()), gone, "not one to start");
        mode(0o755);
        assert_eq!(replaced(gone.clone()), rush);
        assert_eq!(replaced(rush.clone()), rush);
        std::fs::write(&gone, "a file really called that").unwrap();
        assert_eq!(replaced(gone.clone()), gone);
    }

    /// Set in the copy of this test program a_running_rush_finds_the_next
    /// runs.
    const STAND_IN: &str = "SELFEXE_TEST_STAND_IN";

    /// Says where it's installed once its stdin closes. Run as an ordinary
    /// test it does nothing.
    #[test]
    fn stand_in() {
        if std::env::var_os(STAND_IN).is_some() {
            let _ = std::io::Read::read_to_end(&mut std::io::stdin(), &mut Vec::new());
            println!("\nat {}", resolved().unwrap().display());
            println!(
                "pid at {}",
                of_pid(std::process::id() as i64).unwrap().display()
            );
        }
    }

    // A program running as an install puts another in its place finds that.
    #[test]
    fn a_running_rush_finds_the_next() {
        use std::process::{Command, Stdio};
        let d = tempfile::tempdir().unwrap();
        let dir = std::fs::canonicalize(d.path()).unwrap();
        let (rush, new) = (dir.join("rush"), dir.join("new"));
        // Copied by another process: a test starting a program while this
        // one had the copy open to write would keep it from running.
        for to in [&rush, &new] {
            let cp = Command::new("cp")
                .args([&std::env::current_exe().unwrap(), to])
                .status();
            assert!(cp.unwrap().success());
        }
        let child = Command::new(&rush)
            .args(["selfexe::tests::stand_in", "--exact", "--nocapture"])
            .env(STAND_IN, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        std::fs::rename(&new, &rush).unwrap();
        let out = child.wait_with_output().unwrap(); // closes its stdin
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        let at = rush.display();
        assert!(
            said.contains(&format!("\nat {at}\npid at {at}\n")),
            "{said}"
        );
    }

    // A Homebrew rush is named by its opt link, which outlives an
    // upgrade; anything else, or an opt link to another version, is left.
    #[test]
    fn installed_names_homebrews_opt_link() {
        let d = tempfile::tempdir().unwrap();
        let prefix = std::fs::canonicalize(d.path()).unwrap();
        let keg = prefix.join("Cellar/rush/1.2.3/bin");
        std::fs::create_dir_all(&keg).unwrap();
        std::fs::write(keg.join("rush"), "rush").unwrap();
        std::fs::create_dir_all(prefix.join("opt")).unwrap();
        std::os::unix::fs::symlink("../Cellar/rush/1.2.3", prefix.join("opt/rush")).unwrap();
        assert_eq!(
            installed(&keg.join("rush")),
            prefix.join("opt/rush/bin/rush")
        );

        // The opt link moved on to another version: this one is left as is.
        let old = prefix.join("Cellar/rush/1.2.2/bin");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("rush"), "rush").unwrap();
        assert_eq!(installed(&old.join("rush")), old.join("rush"));

        // A version the upgrade removed: what's installed now is the opt link.
        let gone = prefix.join("Cellar/rush/1.2.1/bin/rush");
        assert_eq!(installed(&gone), prefix.join("opt/rush/bin/rush"));

        // Not Homebrew's.
        let cargo = prefix.join("cargo/bin/rush");
        assert_eq!(installed(&cargo), cargo);
    }

    // selfexe_test.go TestWaitOutlastsAnInstall: a rush removed by an
    // install and written again a moment later is waited for, not failed
    // on.
    #[test]
    fn wait_outlasts_an_install() {
        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join("rush");
        let e2 = exe.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            std::fs::write(e2, "new").unwrap();
        });
        wait(&exe, SETTLE).unwrap();
        assert!(exe.exists(), "returned before the file was back");
        t.join().unwrap();
    }

    // selfexe_test.go TestWaitGivesUpOnAMissingRush
    #[test]
    fn wait_gives_up_on_a_missing_rush() {
        let d = tempfile::tempdir().unwrap();
        let e = wait(&d.path().join("rush"), Duration::from_millis(100)).unwrap_err();
        assert!(e.to_string().contains("is it being installed?"), "{e}");
    }

    // selfexe_test.go TestWaitIsInstantOnASettledRush
    #[test]
    fn wait_is_instant_on_a_settled_rush() {
        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join("rush");
        std::fs::write(&exe, "old").unwrap();
        let old = SystemTime::now() - Duration::from_secs(3600);
        std::fs::File::options()
            .write(true)
            .open(&exe)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let start = Instant::now();
        wait(&exe, SETTLE).unwrap();
        assert!(
            start.elapsed() < Duration::from_millis(20),
            "a settled rush took {:?}",
            start.elapsed()
        );
    }
}
