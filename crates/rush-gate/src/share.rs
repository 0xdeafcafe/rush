//! The gate shares the machine as an OS would, not as a queue: a run's CPU
//! is lowered as it ages, and runs wait for memory, fairly by agent. Only
//! heavy builds on a loaded machine also take turns for the CPU. The
//! decisions are here, as pure functions; gate.rs and watch.rs do what
//! they say.
//! Ported from internal/gate/share.go:1-162; backfill, estimate and turns
//! are Rust-only.

use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use crate::godur;
use crate::heavy::names_one;
use crate::rules::{GIB, Rule, size};

/// One gated run, waiting or running, as its files have it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ticket {
    /// Its file's name, which sorts by when it was taken.
    pub file: String,
    /// Its holder's.
    pub pid: i32,
    pub name: String,
    /// Its agent: RUSH_SESSION, else the agent's pid.
    pub session: String,
    pub since: Option<SystemTime>,
    /// What it's expected to need.
    pub memory: u64,
    pub running: bool,
    pub state: State,
    /// What a heavy run runs, as heavy::command has it; "" for one that
    /// takes no turns: not said (Go rush's), or inside another run
    /// (Rust-only).
    pub command: String,
    /// Whether it was judged quick as it asked (share::quick), so it takes
    /// no turns (Rust-only).
    pub quick: bool,
    /// When a running one was let in (Rust-only); None of a waiter.
    pub started: Option<SystemTime>,
}

/// What a running ticket's holder last said of its run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub nice: i32,
    /// Bytes its processes hold.
    pub footprint: u64,
    pub paused_at: Option<SystemTime>,
    /// Why it's paused; "" when it isn't.
    pub why: String,
}

impl State {
    /// Whether its run is stopped for memory.
    pub fn paused(&self) -> bool {
        self.paused_at.is_some()
    }
}

impl Ticket {
    pub fn paused(&self) -> bool {
        self.state.paused()
    }
}

/// The waiters in ts in the order they go: the one whose agent has the
/// fewest runs going first, the oldest ticket of those first.
pub fn order(ts: &[Ticket]) -> Vec<Ticket> {
    let mut running: HashMap<&str, usize> = HashMap::new();
    let mut waiting = Vec::new();
    for t in ts {
        if t.running {
            *running.entry(&t.session).or_default() += 1;
        } else {
            waiting.push(t.clone());
        }
    }
    let n = |s: &str| running.get(s).copied().unwrap_or(0);
    waiting.sort_by(|a, b| {
        n(&a.session)
            .cmp(&n(&b.session))
            .then_with(|| a.file.cmp(&b.file))
    });
    waiting
}

/// The memory there is for one more run: what's available, less the
/// reserve, less what the runs going are expected to take yet (their
/// estimate past what they hold now), so starts in a row don't each count
/// the same free memory.
pub fn room(ts: &[Ticket], avail: u64, reserve: u64) -> u64 {
    let mut take = reserve;
    for t in ts {
        if t.running && t.memory > t.state.footprint {
            take = take.saturating_add(t.memory - t.state.footprint);
        }
    }
    avail.saturating_sub(take)
}

/// Whether next may start beside ts: always when nothing gated runs, else
/// when the room covers what it's expected to need.
pub fn admit(next: &Ticket, ts: &[Ticket], avail: u64, reserve: u64) -> bool {
    if ts.iter().any(|t| t.running) {
        return room(ts, avail, reserve) >= next.memory;
    }
    true
}

/// How long the first waiter may wait before nothing more starts ahead of
/// it (Rust-only): past this, a run behind it waits for it to start, so
/// backfilling never starves it.
pub const BACKFILL_FOR: Duration = Duration::from_secs(120);

/// How much smaller than the first waiter's need a run behind it must be
/// to start ahead of it (Rust-only): it may need at most a half.
pub const BACKFILL_SHARE: u64 = 2;

/// Whether a waiter behind the first may start ahead of it, and if not,
/// why (Rust-only).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backfill {
    /// It may start now, ahead of the first.
    Go,
    /// It's the first itself, or the first can start now: the first goes
    /// first.
    FirstGoes,
    /// It needs more than 1/[`BACKFILL_SHARE`] of what the first needs.
    TooBig,
    /// It's small, but the room doesn't cover it.
    NoRoom,
    /// A waiter ahead of it may start ahead of the first too: that one
    /// goes first.
    Behind,
    /// It's small and fits, but the first has waited [`BACKFILL_FOR`] or
    /// more, so nothing more starts ahead of it.
    Held,
}

/// Whether me, a waiter in ts, may start ahead of the first waiter by the
/// fair order: EASY backfilling, as batch schedulers do (Rust-only). The
/// first keeps its place; while it waits for memory, one behind it may go
/// first when it fits in the room now (as admit has it) and needs at most
/// 1/BACKFILL_SHARE of what the first does, until the first has waited
/// BACKFILL_FOR since it took its ticket (a ticket with no time counts as
/// waited that long). Of those that may, the fair order says who goes
/// first.
pub fn backfill(me: &Ticket, ts: &[Ticket], avail: u64, reserve: u64, now: SystemTime) -> Backfill {
    let waiters = order(ts);
    let Some(first) = waiters.first() else {
        return Backfill::FirstGoes;
    };
    if first.file == me.file || admit(first, ts, avail, reserve) {
        return Backfill::FirstGoes;
    }
    let r = room(ts, avail, reserve);
    let small = |t: &Ticket| t.memory.saturating_mul(BACKFILL_SHARE) <= first.memory;
    let fits = |t: &Ticket| small(t) && r >= t.memory;
    if !small(me) {
        return Backfill::TooBig;
    }
    if !fits(me) {
        return Backfill::NoRoom;
    }
    let waited = first
        .since
        .map(|s| now.duration_since(s).unwrap_or_default());
    if waited.is_none_or(|w| w >= BACKFILL_FOR) {
        return Backfill::Held;
    }
    for t in &waiters[1..] {
        if t.file == me.file {
            break;
        }
        if fits(t) {
            return Backfill::Behind;
        }
    }
    Backfill::Go
}

/// What a run is expected to need (Rust-only): the rule's figure, or, once
/// runs of the same command in the same project have been seen, the most
/// the recent ones held and a quarter more, never past the rule's figure.
/// So a command known to be small is taken to be small, and the rule stays
/// the ceiling.
pub fn estimate(rule: u64, peaks: &[u64]) -> u64 {
    match peaks.iter().copied().max() {
        Some(p) if p > 0 => rule.min(p.saturating_add(p / 4)),
        _ => rule,
    }
}

/// The cores each place for a heavy run stands for (Rust-only).
pub const CORES_PER_TURN: usize = 4;

/// A heavy run expected to need no more than this is small: it never
/// waits for a turn, and takes no place (Rust-only). Lint tools' rules
/// expect this much, and history says which commands hold little.
pub const SMALL_RUN: u64 = GIB;

/// A command whose usual run is shorter than this is quick: it never waits
/// for a turn (Rust-only).
pub const QUICK: Duration = Duration::from_secs(45);

/// The longest a run waits for a turn, from when it took its ticket
/// (Rust-only). Agents' shell tools give up after 2 minutes, so a longer
/// wait would end as a cancelled command and a retry that starts over.
pub const TURN_CAP: Duration = Duration::from_secs(90);

/// Whether a run of name with args is quick (Rust-only): by the median of
/// times, how long that very command line's recent runs in its folder took
/// in milliseconds; with none, when it names one package or test file.
pub fn quick<S: AsRef<str>>(times: &[u64], name: &str, args: &[S]) -> bool {
    let mut times = times.to_vec();
    times.sort_unstable();
    match times.get(times.len() / 2) {
        Some(&usual) => Duration::from_millis(usual) < QUICK,
        None => names_one(name, args),
    }
}

/// How many heavy runs go at once on a loaded machine of cores.
pub fn places(cores: usize) -> usize {
    (cores / CORES_PER_TURN).max(1)
}

/// Whether t's run is one that takes turns for the CPU.
pub fn takes_turns(t: &Ticket) -> bool {
    !t.command.is_empty() && !t.quick && t.memory > SMALL_RUN
}

/// The runs going that hold a place: the heavy ones not small, and not
/// paused, as a stopped run uses no CPU.
pub fn going(ts: &[Ticket]) -> impl Iterator<Item = &Ticket> {
    ts.iter()
        .filter(|t| t.running && takes_turns(t) && !t.paused())
}

/// Whether the CPU lets me, a waiter in ts, start on a machine of cores
/// at this load average (Rust-only). Memory is judged apart. It does
/// unless me takes turns, the load is above the cores, [`places`] heavy
/// runs already go, and it has waited less than [`TURN_CAP`] (a ticket
/// with no time counts as waited that long).
pub fn turn_free(me: &Ticket, ts: &[Ticket], load: f64, cores: usize, now: SystemTime) -> bool {
    if !takes_turns(me) || load <= cores as f64 || going(ts).count() < places(cores) {
        return true;
    }
    me.since
        .is_none_or(|s| now.duration_since(s).unwrap_or_default() >= TURN_CAP)
}

/// The nice a run gets once it has run for d: short checks keep the CPU,
/// and a long run makes way for them, though it keeps the CPU no one else
/// wants.
pub fn nice_at(d: Duration) -> i32 {
    let s = Duration::from_secs;
    if d >= s(600) {
        15
    } else if d >= s(120) {
        10
    } else if d >= s(30) {
        5
    } else {
        0
    }
}

/// Pressure levels, as kern.memorystatus_vm_pressure_level has them; 0 is
/// unknown.
pub const PRESSURE_NORMAL: i32 = 1;
pub const PRESSURE_WARN: i32 = 2;
pub const PRESSURE_CRITICAL: i32 = 4;

/// What a holder's watchdog sees of its run each tick.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    /// Running, its time paused left out.
    pub ran: Duration,
    pub footprint: u64,
    /// Whether an agent's program started it; agent_alive whether that's
    /// still running. orphaned is whether it's been handed to launchd, and
    /// session_alive whether its rush session still runs.
    pub has_agent: bool,
    pub agent_alive: bool,
    pub orphaned: bool,
    pub session_alive: bool,
    pub pressure: i32,
    pub paused: bool,
    /// Whether it's the newest-started run going unpaused, and others how
    /// many other runs go unpaused.
    pub newest: bool,
    pub others: usize,
    /// Since any run on the machine was last paused.
    pub since_pause: Duration,
}

/// What the watchdog does to a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Carry,
    Stop,
    Pause,
    Resume,
}

/// How often a holder looks at its run.
pub const TICK: Duration = Duration::from_secs(2);

/// What the watchdog does to a run of r, as l sees it, and why. A run its
/// agent left, or past its time or its memory, is stopped. Under critical
/// memory pressure the newest run going is paused, one a tick and never
/// the last, so the oldest work finishes; back to normal, it goes on.
pub fn judge(r: &Rule, l: &Look) -> (Act, String) {
    if l.has_agent && !l.agent_alive {
        return (Act::Stop, "the agent that started it is gone".into());
    }
    if !l.has_agent && l.orphaned && !l.session_alive {
        return (
            Act::Stop,
            "it was left running with no session to wait on it".into(),
        );
    }
    if !r.limit.is_zero() && l.ran > r.limit {
        return (
            Act::Stop,
            format!("it ran past its {} limit", godur::string(r.limit)),
        );
    }
    if r.memory > 0 && l.footprint > r.cap() {
        return (
            Act::Stop,
            format!(
                "it held {}, past its {} cap (three times the {} it's expected to need)",
                size(l.footprint),
                size(r.cap()),
                size(r.memory)
            ),
        );
    }
    if l.paused && l.pressure <= PRESSURE_NORMAL {
        return (Act::Resume, "memory is back to normal".into());
    }
    if !l.paused
        && l.pressure == PRESSURE_CRITICAL
        && l.newest
        && l.others > 0
        && l.since_pause >= TICK
    {
        return (
            Act::Pause,
            "the machine is critically short of memory".into(),
        );
    }
    (Act::Carry, String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ticket(file: &str, session: &str, running: bool) -> Ticket {
        Ticket {
            file: file.into(),
            session: session.into(),
            running,
            ..Ticket::default()
        }
    }

    // share_test.go TestOrderIsFairByAgent
    #[test]
    fn order_is_fair_by_agent() {
        let ts = [
            ticket("ticket-1", "busy", true),
            ticket("ticket-2", "busy", true),
            ticket("ticket-3", "busy", false),
            ticket("ticket-4", "calm", true),
            ticket("ticket-5", "calm", false),
            ticket("ticket-6", "new", false),
            ticket("ticket-7", "new", false),
        ];
        let got: Vec<String> = order(&ts).into_iter().map(|t| t.file).collect();
        assert_eq!(got, ["ticket-6", "ticket-7", "ticket-5", "ticket-3"]);
    }

    // Rust-only: who waits for a turn.
    #[test]
    fn turns() {
        let now = SystemTime::now();
        let run = |file: &str, session: &str, running: bool, memory: u64| Ticket {
            command: "cargo build".into(),
            memory,
            since: Some(now),
            ..ticket(file, session, running)
        };
        let two = [run("1", "a", true, 2 * GIB), run("2", "b", true, 2 * GIB)];
        let me = run("3", "c", false, 2 * GIB);
        let small = run("3", "c", false, GIB);
        // What a run inside another says: no command.
        let nested = Ticket {
            command: String::new(),
            ..me.clone()
        };
        let waited = |d: Duration| Ticket {
            since: now.checked_sub(d),
            ..me.clone()
        };
        let quick_one = Ticket {
            quick: true,
            ..me.clone()
        };
        let mut paused = two.clone();
        paused[1].state.paused_at = Some(now);
        let mut little = two.clone();
        little[1].memory = GIB;
        type Case<'a> = (&'a str, &'a Ticket, &'a [Ticket], f64, usize, bool);
        let cases: &[Case] = &[
            ("idle machine", &me, &two, 1.0, 10, true),
            ("load at the cores", &me, &two, 10.0, 10, true),
            ("loaded machine", &me, &two, 10.5, 10, false),
            ("loaded, a place free", &me, &two[..1], 40.0, 10, true),
            ("loaded, more cores", &me, &two, 40.0, 16, true),
            ("few cores, one place", &me, &two[..1], 9.0, 2, false),
            ("nothing going", &me, &[], 90.0, 1, true),
            ("small run", &small, &two, 40.0, 10, true),
            ("quick run", &quick_one, &two, 40.0, 10, true),
            ("nested run", &nested, &two, 40.0, 10, true),
            ("a paused run holds no place", &me, &paused, 40.0, 10, true),
            ("a small one holds no place", &me, &little, 40.0, 10, true),
            (
                "cap not reached",
                &waited(TURN_CAP - Duration::from_secs(1)),
                &two,
                40.0,
                10,
                false,
            ),
            (
                "cap reached at 90 s",
                &waited(Duration::from_secs(90)),
                &two,
                40.0,
                10,
                true,
            ),
        ];
        for (name, me, ts, load, cores, want) in cases {
            assert_eq!(turn_free(me, ts, *load, *cores, now), *want, "{name}");
        }
        // Two agents: the one with nothing going is first for the place
        // that frees, though it asked later.
        let ts = [
            run("1", "busy", true, 2 * GIB),
            run("2", "busy", false, 2 * GIB),
            run("3", "calm", false, 2 * GIB),
        ];
        assert!(turn_free(&ts[1], &ts, 40.0, 10, now));
        assert_eq!(order(&ts)[0].session, "calm");
    }

    // Rust-only: which runs are quick.
    #[test]
    fn quick_runs() {
        let cases: &[(&str, &[u64], &str, bool)] = &[
            ("quick by history", &[9_000], "cargo test --workspace", true),
            ("slow by history", &[90_000], "cargo test -p x", false),
            (
                "the usual, not one failure",
                &[200_000, 2_000, 180_000],
                "cargo build",
                false,
            ),
            ("one package", &[], "cargo test -p rush-gate", true),
            (
                "one package, long flag",
                &[],
                "cargo check --package=x",
                true,
            ),
            ("one test target", &[], "cargo test --test api", true),
            ("two packages", &[], "cargo test -p a -p b", false),
            ("whole workspace", &[], "cargo test --workspace", false),
            ("no package named", &[], "cargo build", false),
            ("one go package", &[], "go test ./internal/gate", true),
            ("every go package", &[], "go test ./...", false),
            ("one test file", &[], "vitest run src/a.test.ts", true),
            ("every test", &[], "vitest run", false),
            ("tsc's -p is a config", &[], "tsc -p tsconfig.json", false),
        ];
        for (name, times, cmd, want) in cases {
            let w: Vec<&str> = cmd.split_whitespace().collect();
            assert_eq!(quick(times, w[0], &w[1..]), *want, "{name}");
        }
    }

    // share_test.go TestAdmit
    #[test]
    fn admit_counts_what_runs_will_take() {
        let next = Ticket {
            memory: 4 * GIB,
            ..Ticket::default()
        };
        assert!(admit(&next, &[], 0, 0), "held with nothing running");
        // One running expects 4 GiB and holds 1 of it: 3 more are spoken for.
        let ts = [Ticket {
            running: true,
            memory: 4 * GIB,
            state: State {
                footprint: GIB,
                ..State::default()
            },
            ..Ticket::default()
        }];
        assert!(!admit(&next, &ts, 7 * GIB, GIB));
        assert!(admit(&next, &ts, 8 * GIB, GIB));
        assert_eq!(room(&ts, GIB, 2 * GIB), 0);
    }

    // Rust-only: a small waiter starts ahead of a big first one waiting
    // for memory while it fits, the fair order kept, until the first has
    // waited BACKFILL_FOR.
    #[test]
    fn backfill_past_a_waiting_first() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let ago = |s: u64| Some(now - Duration::from_secs(s));
        // One run of agent "a" holds all it expects; the first waiter,
        // agent "b"'s, needs 4 GiB.
        let base = || {
            vec![
                Ticket {
                    file: "ticket-1".into(),
                    session: "a".into(),
                    running: true,
                    memory: 4 * GIB,
                    state: State {
                        footprint: 4 * GIB,
                        ..State::default()
                    },
                    ..Ticket::default()
                },
                Ticket {
                    file: "ticket-2".into(),
                    session: "b".into(),
                    memory: 4 * GIB,
                    since: ago(10),
                    ..Ticket::default()
                },
            ]
        };
        let waiter = |file: &str, session: &str, memory: u64| Ticket {
            file: file.into(),
            session: session.into(),
            memory,
            since: ago(1),
            ..Ticket::default()
        };
        struct Case {
            name: &'static str,
            avail: u64,
            first_waited: u64,
            behind: Vec<Ticket>,
            me: &'static str,
            want: Backfill,
        }
        let cases = [
            Case {
                name: "small, fits",
                avail: 3 * GIB,
                first_waited: 10,
                behind: vec![waiter("ticket-3", "c", GIB)],
                me: "ticket-3",
                want: Backfill::Go,
            },
            Case {
                name: "small, doesn't fit",
                avail: GIB,
                first_waited: 10,
                behind: vec![waiter("ticket-3", "c", 3 * GIB / 2)],
                me: "ticket-3",
                want: Backfill::NoRoom,
            },
            Case {
                name: "fits, but not small next to the first",
                avail: 3 * GIB,
                first_waited: 10,
                behind: vec![waiter("ticket-3", "c", 3 * GIB)],
                me: "ticket-3",
                want: Backfill::TooBig,
            },
            Case {
                name: "half the first's is small",
                avail: 3 * GIB,
                first_waited: 10,
                behind: vec![waiter("ticket-3", "c", 2 * GIB)],
                me: "ticket-3",
                want: Backfill::Go,
            },
            Case {
                name: "the first has waited past the limit",
                avail: 3 * GIB,
                first_waited: BACKFILL_FOR.as_secs(),
                behind: vec![waiter("ticket-3", "c", GIB)],
                me: "ticket-3",
                want: Backfill::Held,
            },
            Case {
                name: "the first can start",
                avail: 8 * GIB,
                first_waited: 10,
                behind: vec![waiter("ticket-3", "c", GIB)],
                me: "ticket-3",
                want: Backfill::FirstGoes,
            },
            Case {
                name: "the first itself",
                avail: GIB,
                first_waited: 10,
                behind: vec![],
                me: "ticket-2",
                want: Backfill::FirstGoes,
            },
            // "a" has a run going, "c" none: c's goes first, though later.
            Case {
                name: "fair by agent: the busier agent's waits",
                avail: 3 * GIB,
                first_waited: 10,
                behind: vec![waiter("ticket-3", "a", GIB), waiter("ticket-4", "c", GIB)],
                me: "ticket-3",
                want: Backfill::Behind,
            },
            Case {
                name: "fair by agent: the calmer agent's goes",
                avail: 3 * GIB,
                first_waited: 10,
                behind: vec![waiter("ticket-3", "a", GIB), waiter("ticket-4", "c", GIB)],
                me: "ticket-4",
                want: Backfill::Go,
            },
            Case {
                name: "one ahead that doesn't fit doesn't hold it",
                avail: 3 * GIB / 2,
                first_waited: 10,
                behind: vec![
                    waiter("ticket-3", "c", 2 * GIB),
                    waiter("ticket-4", "d", GIB),
                ],
                me: "ticket-4",
                want: Backfill::Go,
            },
        ];
        for c in cases {
            let mut ts = base();
            ts[1].since = ago(c.first_waited);
            ts.extend(c.behind);
            let me = ts.iter().find(|t| t.file == c.me).unwrap().clone();
            assert_eq!(backfill(&me, &ts, c.avail, 0, now), c.want, "{}", c.name);
        }
        // A first waiter with no time counts as waited long: nothing jumps it.
        let mut ts = base();
        ts[1].since = None;
        ts.push(waiter("ticket-3", "c", GIB));
        assert_eq!(backfill(&ts[2], &ts, 3 * GIB, 0, now), Backfill::Held);
    }

    // Rust-only: the recent peak, and a quarter more, under the rule's.
    #[test]
    fn estimates() {
        for (rule, peaks, want) in [
            (4 * GIB, &[][..], 4 * GIB),
            (4 * GIB, &[0][..], 4 * GIB),
            (4 * GIB, &[GIB / 2, 400 << 20][..], 5 * GIB / 8),
            (4 * GIB, &[GIB, 4 * GIB][..], 4 * GIB),
            (4 * GIB, &[8 * GIB][..], 4 * GIB),
        ] {
            assert_eq!(estimate(rule, peaks), want, "{peaks:?}");
        }
    }

    // share_test.go TestNiceAt
    #[test]
    fn nice_with_age() {
        let s = Duration::from_secs;
        for (d, want) in [
            (s(0), 0),
            (s(29), 0),
            (s(30), 5),
            (s(119), 5),
            (s(120), 10),
            (s(540), 10),
            (s(600), 15),
            (s(3 * 3600), 15),
        ] {
            assert_eq!(nice_at(d), want, "{d:?}");
        }
    }

    // share_test.go TestJudge
    #[test]
    fn judge_runs() {
        let r = Rule {
            memory: 2 * GIB,
            limit: Duration::from_secs(30 * 60),
        };
        let ok = Look {
            ran: Duration::from_secs(60),
            footprint: GIB,
            has_agent: true,
            agent_alive: true,
            pressure: PRESSURE_NORMAL,
            newest: true,
            others: 1,
            since_pause: Duration::from_secs(3600),
            ..Look::default()
        };
        type Change = fn(&mut Look);
        let cases: &[(&str, Change, Act)] = &[
            ("healthy", |_| {}, Act::Carry),
            ("agent gone", |l| l.agent_alive = false, Act::Stop),
            (
                "orphaned, no session",
                |l| {
                    l.has_agent = false;
                    l.orphaned = true
                },
                Act::Stop,
            ),
            (
                "orphaned, session lives",
                |l| {
                    l.has_agent = false;
                    l.orphaned = true;
                    l.session_alive = true
                },
                Act::Carry,
            ),
            (
                "orphaned under a live agent",
                |l| l.orphaned = true,
                Act::Carry,
            ),
            (
                "past its time",
                |l| l.ran = Duration::from_secs(31 * 60),
                Act::Stop,
            ),
            ("past its cap", |l| l.footprint = 6 * GIB + 1, Act::Stop),
            ("at its cap", |l| l.footprint = 6 * GIB, Act::Carry),
            (
                "critical, newest",
                |l| l.pressure = PRESSURE_CRITICAL,
                Act::Pause,
            ),
            (
                "critical, not newest",
                |l| {
                    l.pressure = PRESSURE_CRITICAL;
                    l.newest = false
                },
                Act::Carry,
            ),
            (
                "critical, the last going",
                |l| {
                    l.pressure = PRESSURE_CRITICAL;
                    l.others = 0
                },
                Act::Carry,
            ),
            (
                "critical, one paused this tick",
                |l| {
                    l.pressure = PRESSURE_CRITICAL;
                    l.since_pause = Duration::from_secs(1)
                },
                Act::Carry,
            ),
            (
                "warning, paused",
                |l| {
                    l.pressure = PRESSURE_WARN;
                    l.paused = true
                },
                Act::Carry,
            ),
            ("normal, paused", |l| l.paused = true, Act::Resume),
            (
                "critical, paused",
                |l| {
                    l.pressure = PRESSURE_CRITICAL;
                    l.paused = true
                },
                Act::Carry,
            ),
        ];
        for (name, change, want) in cases {
            let mut l = ok.clone();
            change(&mut l);
            let (got, why) = judge(&r, &l);
            assert_eq!(got, *want, "{name}: {why}");
        }
        let (_, why) = judge(
            &r,
            &Look {
                ran: Duration::from_secs(31 * 60),
                ..ok.clone()
            },
        );
        assert_eq!(why, "it ran past its 30m0s limit");
        let (_, why) = judge(
            &r,
            &Look {
                footprint: 7 * GIB,
                ..ok
            },
        );
        assert_eq!(
            why,
            "it held 7.0 GiB, past its 6.0 GiB cap (three times the 2.0 GiB it's expected to need)"
        );
    }
}
