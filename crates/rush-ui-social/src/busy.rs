//! "Keeping this Mac busy": the heavy runs the gate has going and waiting,
//! above the feed at the foot of the Agents list, one a row, the running
//! ones first; nothing while none are. The gate's tickets are read off the
//! UI thread every [`EVERY`] and kept, so a draw never touches the disk.
//! Rust-only; drawn as the dock under it is (dock.rs).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rush_core::text::Line;
use rush_core::time::Ms;
use rush_gate::{Gate, On};

use super::ink::cells;
use crate::frame::Out;
use crate::model::Model;
use crate::style::*;

/// How often the gate is read.
const EVERY: Duration = Duration::from_secs(2);
/// The most rows under the title.
pub const ROWS: usize = 5;

/// One heavy run, going or waiting.
#[derive(Clone, Debug, PartialEq)]
pub struct Build {
    /// What it runs: "cargo test".
    pub what: String,
    /// Its agent's key: RUSH_SESSION, else "pid N".
    pub session: String,
    /// When it started; a waiting one, when it asked.
    pub since: Ms,
    pub doing: Doing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doing {
    Running,
    Paused,
    Waiting(On),
}

/// The runs as last read.
#[derive(Default)]
pub struct Busy {
    pub builds: Vec<Build>,
    reading: bool,
}

fn ms(t: Option<SystemTime>) -> Ms {
    t.and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as Ms)
}

/// The gate's heavy runs: those going, oldest first, then those waiting in
/// the order they go. It reads the disk: never on the UI thread.
pub fn read(gate: &Gate, reserve: f64) -> Vec<Build> {
    if gate.tickets().iter().all(|t| t.command.is_empty()) {
        return Vec::new();
    }
    let (mut running, waiting) = gate.status(reserve);
    running.sort_by_key(|t| t.started);
    let going = running.into_iter().map(|t| {
        let doing = if t.paused() {
            Doing::Paused
        } else {
            Doing::Running
        };
        (t.started.or(t.since), doing, t)
    });
    let held = waiting
        .into_iter()
        .map(|w| (w.ticket.since, Doing::Waiting(w.on), w.ticket));
    going
        .chain(held)
        .filter(|(_, _, t)| !t.command.is_empty())
        .map(|(since, doing, t)| Build {
            what: t.command,
            session: t.session,
            since: ms(since),
            doing,
        })
        .collect()
}

/// Reads the gate off the UI thread, again every [`EVERY`] from then on;
/// asked again, it does nothing.
pub fn watch(m: &mut Model) {
    let b = m.kept::<Busy>();
    if !b.reading {
        b.reading = true;
        poll(m);
    }
}

fn poll(m: &mut Model) {
    m.later(
        || read(&Gate::new(), rush_gate::Plugin::new().reserve()),
        |m, builds| {
            let b = m.kept::<Busy>();
            // Drawn again while any are listed, for their ages.
            let draw = !builds.is_empty() || !b.builds.is_empty();
            b.builds = builds;
            m.after(EVERY, |m| {
                poll(m);
                Out::Idle
            });
            if draw { Out::Draw } else { Out::Idle }
        },
    );
}

/// The block in at most room rows, its title among them, w cells wide: none
/// when nothing heavy runs or the list is too small.
pub fn lines(m: &mut Model, w: usize, room: usize) -> Vec<(Line, String)> {
    let room = room.min(ROWS + 1);
    let builds = m.kept::<Busy>().builds.clone();
    if builds.is_empty() || room < 2 || w < 24 {
        return Vec::new();
    }
    let inner = w - 2; // one column in, one clear of the divider
    let now = m.now;
    let title = " Keeping this Mac busy ";
    let mut out = vec![line([
        sp("──", FAINT),
        spb(title, TEXT),
        sp("─".repeat(w.saturating_sub(3 + cells(title))), FAINT),
    ])];
    let shown = if builds.len() < room {
        builds.len()
    } else {
        room - 2 // the last row counts the rest
    };
    let next = builds
        .iter()
        .position(|b| matches!(b.doing, Doing::Waiting(_)));
    let rows: Vec<(&Build, String)> = builds
        .iter()
        .enumerate()
        .take(shown)
        .map(|(i, b)| {
            let end = match b.doing {
                Doing::Running => age(now - b.since),
                Doing::Paused => "paused".into(),
                Doing::Waiting(on) => {
                    let what = match on {
                        On::Cpu => Some("CPU"),
                        On::Memory => Some("memory"),
                        On::Line => None,
                    };
                    match (next == Some(i), what) {
                        (true, Some(w)) => format!("next, for {w}"),
                        (true, None) => "next".into(),
                        (false, Some(w)) => format!("waiting for {w}"),
                        (false, None) => "waiting its turn".into(),
                    }
                }
            };
            (b, end)
        })
        .collect();
    let what = rows
        .iter()
        .map(|(b, _)| cells(&b.what))
        .max()
        .unwrap_or(0)
        .min((inner / 3).max(6));
    let end = rows.iter().map(|(_, e)| cells(e)).max().unwrap_or(0);
    let who = inner.saturating_sub(what + end + 4).max(4);
    for (b, e) in rows {
        let ink = match b.doing {
            Doing::Waiting(_) => SUB,
            _ => TEXT,
        };
        let name = m
            .agents
            .iter()
            .find(|a| a.job.id == b.session)
            .map_or_else(|| "an agent".to_string(), |a| one_line(&a.display_name));
        let mut row = fit(line([sp(b.what.clone(), ink)]), what);
        row.spans.push(plain("  "));
        join(&mut row, fit(line([sp(name, DIM)]), who));
        row.spans.push(plain("  "));
        row.spans.push(plain(blanks(end - cells(&e))));
        row.spans.push(sp(e, DIM));
        out.push(indent_one(row, inner));
    }
    if shown < builds.len() {
        let more = sp(format!("and {} more", builds.len() - shown), FAINT);
        out.push(indent_one(line([more]), inner));
    }
    out.into_iter().map(|l| (l, String::new())).collect()
}

fn indent_one(row: Line, inner: usize) -> Line {
    let mut l = line([plain(" ")]);
    join(&mut l, fit(row, inner));
    l
}

#[cfg(test)]
mod tests {
    use super::*;
    use rush_gate::{Ask, Cancel, Machine, Rule};
    use std::sync::Arc;
    use std::sync::mpsc::channel;

    /// Ten cores, all the memory, at a load of 40.
    struct Loaded;

    impl Machine for Loaded {
        fn memory(&self) -> (u64, u64) {
            (64 << 30, 64 << 30)
        }
        fn pressure_level(&self) -> i32 {
            1
        }
        fn memory_level(&self) -> i32 {
            90
        }
        fn load(&self) -> f64 {
            40.0
        }
        fn cores(&self) -> usize {
            10
        }
    }

    fn ask(command: &str, session: &str) -> Ask {
        Ask {
            name: "cargo".into(),
            rule: Rule {
                memory: 2 << 30,
                limit: Duration::from_secs(60),
            },
            session: session.into(),
            command: command.into(),
            ..Ask::default()
        }
    }

    #[test]
    fn reads_the_runs_going_then_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let g = Gate::at(dir.path(), Arc::new(Loaded));
        assert_eq!(read(&g, 0.0), Vec::new());
        let get = |a| g.acquire(&Cancel::new(), a, None).unwrap();
        let _a = get(ask("cargo build", "s1"));
        let _b = get(ask("cargo test", "s2"));
        let cancel = Cancel::new();
        let (told, waits) = channel();
        let (g2, c2) = (g.clone(), cancel.clone());
        let h = std::thread::spawn(move || {
            let mut tell = |_| {
                let _ = told.send(());
            };
            g2.acquire(&c2, ask("cargo clippy", "s3"), Some(&mut tell))
                .map(|_| ())
        });
        waits.recv().unwrap();
        let got: Vec<(String, Doing)> = read(&g, 0.0)
            .into_iter()
            .map(|b| (b.what, b.doing))
            .collect();
        assert_eq!(
            got,
            [
                ("cargo build".into(), Doing::Running),
                ("cargo test".into(), Doing::Running),
                ("cargo clippy".into(), Doing::Waiting(On::Cpu)),
            ]
        );
        cancel.cancel();
        assert!(h.join().unwrap().is_err());
    }

    #[test]
    fn draws_at_most_five_rows_and_nothing_when_idle() {
        let mut m = Model::bare("test", crate::register);
        m.now = 600_000;
        assert!(lines(&mut m, 60, 20).is_empty());
        let build = |what: &str, doing| Build {
            what: what.into(),
            session: "pid 1".into(),
            since: 480_000,
            doing,
        };
        let text = |m: &mut Model, room| -> Vec<String> {
            lines(m, 60, room)
                .iter()
                .map(|(l, _)| l.plain().trim_end().to_string())
                .collect()
        };
        m.kept::<Busy>().builds = vec![
            build("cargo test", Doing::Running),
            build("tsc", Doing::Waiting(On::Cpu)),
            build("vite build", Doing::Waiting(On::Memory)),
        ];
        let got = text(&mut m, 20);
        assert!(got[0].starts_with("── Keeping this Mac busy ─"), "{got:?}");
        for (row, what, end) in [
            (1, "cargo test", "2m"),
            (2, "tsc", "next, for CPU"),
            (3, "vite build", "waiting for memory"),
        ] {
            assert!(got[row].starts_with(&format!(" {what}")), "{got:?}");
            assert!(got[row].contains("an agent"), "{got:?}");
            assert!(got[row].ends_with(end), "{got:?}");
        }
        m.kept::<Busy>().builds = vec![build("tsc", Doing::Running); 8];
        let got = text(&mut m, 20);
        assert_eq!(got.len(), 1 + ROWS);
        assert_eq!(got[ROWS].trim(), "and 4 more");
        assert_eq!(text(&mut m, 2)[1].trim(), "and 8 more");
    }
}
