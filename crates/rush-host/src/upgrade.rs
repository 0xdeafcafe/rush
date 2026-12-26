//! Moving a host onto a newer rush without stopping its agent. Rust-only:
//! Go's host restarted, and its agent with it.
//!
//! The host, in the middle of a turn or not, holds its agent's session
//! between two of its lines (the adapter's [`rush_core::adapter::Upgrader`]), writes what
//! the next build needs to take it up ([`Kept`]: its info, the replay, the
//! agent's files and process) beside the session, keeps its socket and the
//! agent's pipes open across an exec, and execs the installed rush as
//! `rush host adopt <id> <state>`. The process stays: its pid, its agent
//! (its child still, the same process, same pipes, same conversation),
//! and the socket clients reach it on. Its clients' connections close with
//! the exec, and they dial again and are replayed as after any other let
//! go. The new build reads the state, takes the agent up through its
//! adapter's [`rush_core::adapter::Adopter`], and serves on.
//!
//! First it asks the installed rush (`rush host can-upgrade <id>`) whether
//! it can take this session's agent up: a rush from before this, or one
//! whose adapter can't, says no, and the host stays where it is, its agent
//! untouched, and says so (Info.upgrade). It never stops the agent to
//! move.
//!
//! Asked for one session ([`ask_tree`]: `rush session rehost`, u in the
//! close question, #rehost), the session and every agent it spawned,
//! theirs too, move the same way onto the installed rush, stale or not:
//! rush restarts under them and their agents run on.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rush_core::adapter::{Registry, Upgrade};
use rush_state::Time;
use serde::{Deserialize, Serialize};

use crate::events::log_event;
use crate::op::Op;
use crate::paths::dir;
use crate::wire::{BinStamp, Info};

/// The line `rush host can-upgrade` prints when it can.
pub const ADOPT_OK: &str = r#"{"ok":true,"adopts":true}"#;

/// What the host passes to itself across the exec.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// The rush it ran before.
    pub from: BinStamp,
    /// Its socket's listener, by number, open across the exec.
    pub listen: i32,
    /// Its agent, running; None when none was.
    pub agent: Option<Upgrade>,
    pub info: Info,
    pub began: bool,
    pub turn: i64,
    pub untold: String,
    pub start_cwd: String,
    /// The replay, each line as the ring keeps it (packed), base64.
    pub ring: Vec<String>,
    /// The session's slash commands and its context, as last said.
    pub commands: String,
    pub context: String,
    /// The turn under way, and what runs beside it.
    pub mid: Mid,
}

/// What a host remembers of a turn under way and of what its agent runs
/// beside it, so a move in the middle of them loses none of it. A rush from
/// before this passes none, and moves only between turns.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mid {
    pub turn_ev: String,
    pub turn_began: Time,
    /// The agent took the turn up on its own.
    pub woke: bool,
    /// Something sent hasn't been answered; and a turn runs.
    pub waiting: bool,
    pub in_turn: bool,
    pub last_said: String,
    pub last_step: String,
    pub healed: bool,
    pub after_ask: bool,
    pub go_now: usize,
    pub pics: HashMap<String, String>,
    pub task_start: HashMap<String, Time>,
    pub not_asked: HashSet<String>,
    /// The tool calls open, with the message that made each; and the
    /// commands the turn waits on, with when each began.
    pub open: HashMap<String, String>,
    pub waits_on: HashMap<String, (String, i64)>,
    pub nudged: HashMap<String, Time>,
    pub owed: String,
    pub check_in_held: String,
    pub edited: Vec<String>,
}

/// Where a host writes what it passes on: in the session's own folder,
/// readable by its owner only.
pub fn state_path(id: &str) -> PathBuf {
    dir(id).join("upgrade.json")
}

impl Kept {
    /// Writes k where the next build reads it.
    pub fn write(&self, path: &Path) -> std::io::Result<()> {
        let b = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        crate::json::write_private(path, &b)
    }

    /// Reads what the build before passed on, and removes it: it's read
    /// once.
    pub fn take(path: &Path) -> Result<Kept, String> {
        let b = std::fs::read(path)
            .map_err(|e| format!("open {}: {}", path.display(), crate::reload::os_err(&e)))?;
        let _ = std::fs::remove_file(path);
        serde_json::from_slice(&b).map_err(|e| e.to_string())
    }
}

/// A line as base64.
pub fn enc(b: &[u8]) -> String {
    STANDARD.encode(b)
}

/// A base64 line back; empty when it isn't one.
pub fn dec(s: &str) -> Vec<u8> {
    STANDARD.decode(s).unwrap_or_default()
}

/// Whether this rush can take session id's agent up as it runs: what
/// preflight asks, and its agent's adapter takes sessions up.
pub fn can_adopt_here(reg: &Registry, id: &str) -> Result<(), String> {
    crate::reload::preflight_here(reg, id)?;
    let cfg = crate::client::read_config(id).map_err(|e| e.to_string())?;
    let kind = rush_core::adapter::migrated(&cfg.kind);
    match reg.get(kind.as_str()) {
        Some(a) if a.adopter().is_some() => Ok(()),
        Some(a) => Err(format!(
            "{} can't be moved onto another rush while it runs",
            a.name()
        )),
        None => Err("rush doesn't know its agent".into()),
    }
}

/// Whether reg's adapter for kind takes sessions up: a host on it says it
/// upgrades (Info.upgrades).
pub fn adopts(reg: &Registry, kind: &str) -> bool {
    let kind = rush_core::adapter::migrated(kind);
    reg.get(kind.as_str())
        .is_some_and(|a| a.adopter().is_some())
}

/// Asks the rush at exe whether it can take session id's agent up. A rush
/// from before upgrades answers with its usage: no.
pub fn can_adopt(exe: &Path, id: &str) -> Result<(), String> {
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["host", "can-upgrade", id]);
    let out = match rush_sys::cmd::combined_within(&mut cmd, Duration::from_secs(5)) {
        Err(rush_sys::cmd::Error::Timeout) => return Err("it didn't answer in 5s".into()),
        Err(e) => return Err(e.to_string()),
        Ok(o) => o,
    };
    let text = String::from_utf8_lossy(&out.out).into_owned();
    if out.ok() && text.contains(ADOPT_OK) {
        return Ok(());
    }
    if text.contains("usage: rush host run") {
        return Err("the installed rush can't take a session up as it runs".into());
    }
    let last = crate::client::last_line(&text).trim().to_string();
    let last = last.strip_prefix("rush: ").unwrap_or(&last).to_string();
    if !last.is_empty() {
        return Err(last);
    }
    Err(out.err_text())
}

/// Asks session id's host to move onto the rush at exe, as soon as nothing
/// would be lost by it, in the middle of a turn too. It's the session's
/// info as it was asked, for [`went`].
pub fn ask(id: &str, exe: &Path) -> crate::client::Result<Info> {
    let was = crate::client::read_info_file(id)?;
    let c = crate::client::Client::dial(id)?;
    let mut o = Op::named("upgrade");
    o.exe = exe.to_string_lossy().into_owned();
    c.send_op(o)?;
    c.close();
    Ok(was)
}

/// How long [`went`] waits for hosts to move.
const WENT_WITHIN: Duration = Duration::from_secs(15);

/// Waits for the hosts asked between turns to move onto the rush at exe,
/// was as [`ask`] said: for each whether it did, or why it stays. One
/// still at it in the end hasn't.
pub fn went(was: &[Info], exe: &Path) -> Vec<Result<bool, String>> {
    let want = BinStamp::of(exe);
    let end = Instant::now() + WENT_WITHIN;
    let one = |was: &Info| loop {
        let i = crate::client::read_info(&was.id).map_err(|e| e.to_string())?;
        if i.state == "stopped" {
            return Err("its host ended".into());
        }
        if i.updated_at != was.updated_at {
            if let Some(why) = i.upgrade.strip_prefix("failed: ") {
                return Err(why.into());
            }
            if i.upgrade.is_empty() && i.exe == want {
                return Ok(true);
            }
        }
        if Instant::now() > end {
            return if i.upgrade == "due" {
                Ok(false)
            } else {
                Err("it didn't get onto this rush".into())
            };
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    was.iter().map(one).collect()
}

/// Why info's host stays on the rush it runs, asked to move onto the one
/// at exe; None when it moves. One in exe's own folder takes what's there,
/// older or not: it was put there. From another folder a host moves only
/// onto a newer rush, and only once it can be told where that is
/// (Info.upgrades_to).
pub fn why_stays(i: &Info, exe: &Path) -> Option<String> {
    if let Some(why) = why_not(i) {
        return Some(why.into());
    }
    let elsewhere = rush_sys::selfexe::of_pid(i.host_pid).is_some_and(|p| p != exe);
    if elsewhere && i.exe.mod_.after(BinStamp::of(exe).mod_) {
        return Some(NEWER.into());
    }
    (elsewhere && !i.upgrades_to)
        .then(|| "its rush is too old to move to one in another folder · /restart it".into())
}

/// Sessions staying on the rush they run, each with why.
pub type Left = Vec<(String, String)>;

/// Why a host on a newer rush than the one asking stays.
pub const NEWER: &str = "it runs a newer rush than this one";

/// Why info's host can't be asked to move, in a few words; None when it
/// can: alive, awake, on this machine, and of a build that moves in place.
pub fn why_not(i: &Info) -> Option<&'static str> {
    if i.is_remote() {
        Some("it runs on another machine")
    } else if i.state == "stopped" {
        Some("it isn't running")
    } else if i.sleeping {
        Some("it's asleep · it wakes on the installed rush")
    } else if !i.upgrades {
        Some("its rush can't move in place · /restart it")
    } else {
        None
    }
}

/// Session id and every session it spawned, theirs too (Meta spawnedBy),
/// out of infos: id first, then each generation, each once. Empty when
/// infos hasn't id.
pub fn tree<'a>(infos: &'a [Info], id: &str) -> Vec<&'a Info> {
    let Some(root) = infos.iter().find(|i| i.id == id) else {
        return Vec::new();
    };
    let mut seen: HashSet<&str> = HashSet::from([root.id.as_str()]);
    let mut out = vec![root];
    let mut at = 0;
    while at < out.len() {
        let parent = out[at].id.as_str();
        for i in infos {
            if i.meta.get("spawnedBy").is_some_and(|b| b == parent) && seen.insert(i.id.as_str()) {
                out.push(i);
            }
        }
        at += 1;
    }
    out
}

/// What [`ask_tree`] asked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rehost {
    /// The sessions asked to move, the one named first when it was.
    pub asked: Vec<String>,
    /// How many of those were between turns, and have moved.
    pub now: usize,
    /// The ones left where they are.
    pub left: Left,
}

/// Asks session id's host and those of every agent it spawned, theirs
/// too, to move onto the installed rush in place, stale or not: each as
/// soon as it can, its agent running on (the same process, pipes and
/// conversation). It waits for those that move now. by says who asked,
/// for the events. Rust-only.
pub fn ask_tree(id: &str, by: &str) -> Result<Rehost, String> {
    let infos = crate::client::list();
    let tree = tree(&infos, id);
    if tree.is_empty() {
        return Err(format!("session {id} not found"));
    }
    let exe = crate::reload::installed_exe().map_err(|e| e.to_string())?;
    let mut r = Rehost::default();
    let mut now = Vec::new();
    for i in tree {
        let why = why_stays(i, &exe).or_else(|| match crate::client::read_config(&i.id) {
            Ok(c) if c.owner == 0 => None,
            Ok(_) => Some("its host ends with the program that started it".into()),
            Err(e) => Some(e.to_string()),
        });
        if let Some(why) = why {
            r.left.push((i.id.clone(), why));
            continue;
        }
        if rush_core::dryrun::would("upgrade-host", &i.id, "asked to restart its rush") {
            continue;
        }
        match ask(&i.id, &exe) {
            Ok(was) if i.quiet() => now.push(was),
            Ok(_) => {}
            Err(e) => {
                let err = e.to_string();
                log_event(&i.id, "upgrade-ask-failed", serde_json::json!({"err": err}));
                r.left.push((i.id.clone(), err));
                continue;
            }
        }
        log_event(
            &i.id,
            "rehost-asked",
            serde_json::json!({"by": by, "root": id, "quiet": i.quiet()}),
        );
        r.asked.push(i.id.clone());
    }
    for (was, went) in now.iter().zip(went(&now, &exe)) {
        match went {
            Ok(moved) => r.now += usize::from(moved),
            Err(why) => {
                r.asked.retain(|id| *id != was.id);
                r.left.push((was.id.clone(), why));
            }
        }
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    // A session's tree: itself, then what it spawned, generation by
    // generation, each once, whatever order the list has them in.
    #[test]
    fn a_tree_is_the_session_and_all_it_spawned() {
        let s = |id: &str, by: &str| Info {
            id: id.into(),
            meta: if by.is_empty() {
                BTreeMap::new()
            } else {
                BTreeMap::from([("spawnedBy".to_string(), by.to_string())])
            },
            ..Info::default()
        };
        let beside = Info {
            meta: BTreeMap::from([("startedFrom".to_string(), "p".to_string())]),
            ..s("b", "")
        };
        let list = vec![
            s("g", "c1"),
            s("c1", "p"),
            s("p", ""),
            s("c2", "p"),
            s("o", ""),
            s("oc", "o"),
            beside,
            s("loop", "g"),
            s("g", "c2"), // listed twice: once
        ];
        let cases: &[(&str, &[&str])] = &[
            ("p", &["p", "c1", "c2", "g", "loop"]),
            ("c1", &["c1", "g", "loop"]),
            ("o", &["o", "oc"]),
            ("loop", &["loop"]),
            ("b", &["b"]),
            ("none", &[]),
        ];
        for (id, want) in cases {
            let got: Vec<&str> = tree(&list, id).iter().map(|i| i.id.as_str()).collect();
            assert_eq!(got, *want, "{id}");
        }
    }

    // Why a host is left where it is, or none when it's asked.
    #[test]
    fn says_why_a_host_isnt_asked() {
        let up = Info {
            upgrades: true,
            state: "idle".into(),
            ..Info::default()
        };
        let with = |f: fn(&mut Info)| {
            let mut i = up.clone();
            f(&mut i);
            i
        };
        let cases: Vec<(Info, Option<&str>)> = vec![
            (up.clone(), None),
            (with(|i| i.state = "working".into()), None),
            (
                with(|i| i.upgrades = false),
                Some("its rush can't move in place · /restart it"),
            ),
            (
                with(|i| i.remote = "mac".into()),
                Some("it runs on another machine"),
            ),
            (
                with(|i| i.state = "stopped".into()),
                Some("it isn't running"),
            ),
            (
                with(|i| i.sleeping = true),
                Some("it's asleep · it wakes on the installed rush"),
            ),
        ];
        for (i, want) in &cases {
            assert_eq!(why_not(i), *want, "{i:?}");
        }
    }

    // From another folder a host moves only onto a newer rush, and only
    // once it takes the rush's path; in its own folder, onto what's there.
    #[test]
    fn says_why_a_host_stays_on_its_own_rush() {
        let d = tempfile::tempdir().unwrap();
        let other = d.path().join("rush");
        std::fs::write(&other, "rush").unwrap();
        let own = rush_sys::selfexe::resolved().unwrap();
        let host = |to: bool, secs: i64| Info {
            upgrades: true,
            upgrades_to: to,
            state: "working".into(),
            host_pid: std::process::id() as i64,
            exe: BinStamp {
                mod_: rush_state::Time::from_unix(secs, 0),
                size: 1,
            },
            ..Info::default()
        };
        let (old, new) = (1_700_000_000, 4_000_000_000);
        assert_eq!(why_stays(&host(true, old), &other), None);
        let why = why_stays(&host(false, old), &other).unwrap();
        assert!(why.contains("too old to move"), "{why}");
        for to in [true, false] {
            assert_eq!(why_stays(&host(to, new), &other).unwrap(), NEWER);
            assert_eq!(why_stays(&host(to, new), &own), None);
            assert_eq!(why_stays(&host(to, old), &own), None);
        }
    }

    // What a host passes on reads back as it was written, once.
    #[test]
    fn kept_round_trips_once() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("upgrade.json");
        let mut fds = BTreeMap::new();
        fds.insert("stdin".to_string(), 7);
        fds.insert("stdout".to_string(), 8);
        let k = Kept {
            from: BinStamp {
                mod_: rush_state::Time::from_unix(1_800_000_000, 0),
                size: 42,
            },
            listen: 5,
            agent: Some(Upgrade {
                pid: 1234,
                fds,
                unread: b"{\"type\":\"partial".to_vec(),
                state: serde_json::json!({"sid": "s1", "seq": 9}),
            }),
            info: Info {
                id: "u1".into(),
                state: "idle".into(),
                turn: 3,
                queue: vec!["next".into()],
                ..Info::default()
            },
            began: true,
            turn: 3,
            untold: String::new(),
            start_cwd: "/w".into(),
            ring: vec![enc(b"\x00line one"), enc(b"{\"type\":\"x\"}")],
            commands: enc(b"{\"type\":\"commands\"}"),
            context: String::new(),
            mid: Mid {
                turn_ev: "ev".into(),
                waits_on: HashMap::from([("c1".into(), ("cargo test".into(), 5))]),
                ..Mid::default()
            },
        };
        k.write(&p).unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let back = Kept::take(&p).unwrap();
        assert_eq!(back, k);
        assert_eq!(dec(&back.ring[0]), b"\x00line one");
        assert!(!p.exists(), "read twice");
        assert!(Kept::take(&p).unwrap_err().contains("no such file"));
    }

    // A rush that can't answer, or answers no, keeps the host where it is.
    #[test]
    fn asks_the_installed_rush() {
        let d = tempfile::tempdir().unwrap();
        let script = |name: &str, body: &str| {
            let p = d.path().join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body}")).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        can_adopt(&script("ok", &format!("echo '{ADOPT_OK}'\n")), "x").unwrap();
        let old = script(
            "old",
            "echo 'rush: usage: rush host run <id>' >&2; exit 1\n",
        );
        assert!(can_adopt(&old, "x").unwrap_err().contains("can't take"));
        let no = script("no", "echo 'rush: Kimi can'\\''t be moved' >&2; exit 1\n");
        assert_eq!(can_adopt(&no, "x").unwrap_err(), "Kimi can't be moved");
    }

    #[test]
    fn only_a_local_awake_upgrading_host_moves() {
        let i = Info {
            upgrades: true,
            state: "working".into(),
            ..Info::default()
        };
        assert!(
            why_not(&i).is_none(),
            "mid-turn: asked, it moves once the turn ends"
        );
        assert!(
            why_not(&Info {
                upgrades: false,
                ..i.clone()
            })
            .is_some()
        );
        assert!(
            why_not(&Info {
                remote: "mac".into(),
                ..i.clone()
            })
            .is_some()
        );
        assert!(
            why_not(&Info {
                sleeping: true,
                ..i.clone()
            })
            .is_some()
        );
    }
}
