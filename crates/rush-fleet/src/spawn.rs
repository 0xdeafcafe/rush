//! Agents that sessions ran from their shells, listed with the session
//! that ran them rather than as rows of their own. Port of
//! internal/fleet/fleet.go:1586-1797 (spawn, foldSpawns, hostedSpawns,
//! addSpend, lookForAskers, promptNeedle, wrote). Folding a run that asks
//! you something into its parent, the parent asking for it (the row on
//! top, however deep the run), a run's row saying it waits on you or how
//! it ended, and a spawn opened as a session of its own staying a row,
//! are Rust-only: there's no Go for them.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};

use rush_core::agent::{Agent, State};
use rush_core::time::{Ms, now, parse_rfc3339};
use rush_sys::proc::{Pid, Table};

use crate::hosted::HostInfo;
use crate::loader::Loader;
use crate::machine::{ran_by, spawn_of};
use crate::predicates::Predicates;

/// How far back a finished headless run is looked for in the sessions
/// that may have run it, and how long before it began its command may
/// have been written.
const ASK_FOR: Ms = 30 * 24 * 3_600_000;
const ASKED_BEFORE: Ms = 10 * 60_000;

/// How long a run a rush session started stays a row under it once
/// it's done, saying how it ended (Rust-only).
const ENDED_SHOWN: Ms = 60_000;

/// A headless run not seen running, and the sessions that may have run
/// it: those working when it began, less other runs like it.
pub(crate) struct Asking {
    key: String,
    needle: String,
    from: Ms,
    to: Ms,
    keys: Vec<String>,
    paths: Vec<String>,
}

/// What a run folded out of the list is priced from (scan_targets).
fn fold_target(a: &Agent) -> Option<(String, rush_core::adapter::SpendTarget)> {
    Some((a.acct.kind.as_str().to_string(), Loader::target(a)?))
}

/// A session another started (spawn_agent), working, as a row under the
/// one that started it, as that one's own subagent runs are: what it was
/// asked, and its agent. Its transcript is read for the Wall only when
/// it's the parent's own agent's, which the Wall reads it as. Not in Go,
/// whose list counted these runs but drew none.
fn run_tile(a: &Agent, parent: &Agent) -> rush_core::agent::SubagentTile {
    let same = a.kind == parent.kind;
    rush_core::agent::SubagentTile {
        id: a.job.id.clone(),
        kind: a.kind.as_str().to_string(),
        description: a.job.name.clone(),
        path: if same {
            a.job.transcript_path.clone()
        } else {
            String::new()
        },
        depth: 1,
        mod_time: a.job.mod_time,
        born: a.job.created_at,
        ..Default::default()
    }
}

/// What a run folded into its parent asks you (Rust-only: Go left an
/// asking run a row of its own, beside its parent).
struct Ask {
    who: String,
    needs: String,
    at: Ms,
    seen: bool,
    /// It can be answered now: its host runs, or it waits on decisions.
    live: bool,
    /// The rush session it runs as, when rush hosts it and it runs.
    host: String,
}

impl Ask {
    /// a's ask, its agent's name agent: named as everywhere else
    /// (rush_core::agent::sub_name).
    fn of(a: &Agent, agent: &str) -> Ask {
        let task = if a.job.name.trim().is_empty() {
            &a.display_name
        } else {
            &a.job.name
        };
        let name = rush_core::agent::sub_name(agent, task);
        Ask {
            who: if agent.trim().is_empty() && task.trim().is_empty() {
                name
            } else {
                format!("subagent {name}")
            },
            needs: rush_core::tool::one_line(&a.job.needs).to_string(),
            at: a.job.updated_at,
            seen: a.seen,
            live: a.pid != 0 || a.decides,
            host: if a.rush && a.pid != 0 {
                a.job.id.clone()
            } else {
                String::new()
            },
        }
    }

    /// Marks parent p as asking you for it: blocked, saying who asks
    /// what, and seen only once you've looked at p since it asked. One
    /// asking something of its own says that. A live one asking makes p
    /// need you with p's own host asleep too: it's the subagent that
    /// waits (subs.asking). Says whether p's ask is now this one's to
    /// answer on its own host: its tile is then marked so (sub_asker).
    fn through(self, p: &mut Agent, ov: &rush_state::Overlay) -> bool {
        if self.live {
            p.subs.asking += 1;
        }
        if p.job.state == State::Blocked && !p.checking {
            return false;
        }
        let looked = ov.seen.get(&p.key).is_some_and(|t| self.at <= t.to_ms());
        p.job.state = State::Blocked;
        p.checking = false;
        p.job.needs = if self.needs.is_empty() {
            format!("{} needs you", self.who)
        } else {
            format!("{} asks: {}", self.who, self.needs)
        };
        p.job.updated_at = p.job.updated_at.max(self.at);
        p.seen = self.seen || looked;
        !self.host.is_empty()
    }
}

/// Whether run a is still going: in a turn, waiting on an answer its host
/// is there to take, or with work of its own in the background. One that
/// ended on decisions, or on a question with its host gone, has given its
/// answer: it kept its session working for good (Rust-only).
fn at_work(a: &Agent) -> bool {
    match a.job.state {
        State::Blocked => a.at_work || a.pid != 0 && !a.decides,
        _ => a.job.live() || a.busy(),
    }
}

/// Counts what a run it folds in cost with its own.
fn add_spend(a: &mut Agent, cost: f64, today: f64) {
    a.spend.cost += cost;
    a.spend.today += today;
}

impl Loader {
    /// Links the rush sessions an agent's shell ran (rush spawn) to the
    /// session that ran them, when that's a rush session too; one run by
    /// another is found by its process, while it runs.
    pub(crate) fn hosted_spawns(
        &mut self,
        hosted: &[HostInfo],
        agents: &[Agent],
        mut spawned: Vec<(String, Pid)>,
    ) -> Vec<(String, Pid)> {
        let by_id: HashMap<&str, &Agent> = agents
            .iter()
            .filter(|a| a.rush)
            .map(|a| (a.job.id.as_str(), a))
            .collect();
        for info in hosted {
            let meta = |k: &str| info.meta.get(k).map(String::as_str);
            let Some(a) = by_id.get(info.id.as_str()) else {
                continue;
            };
            // One started beside another is a row of its own, its ask
            // its row's: never folded into it, as an older reading may
            // have (Rust-only).
            if let Some(from) = meta("startedFrom").filter(|s| !s.is_empty())
                && let Some(p) = by_id.get(from)
                && self.links.get(&a.key) == Some(&p.key)
            {
                let k = a.key.clone();
                self.unlink(&k);
            }
            let Some(by) = rush_core::agent::subagent_of(meta("spawnedBy"), meta("startedFrom"))
            else {
                continue;
            };
            if let Some(p) = by_id.get(by) {
                let (k, pk) = (a.key.clone(), p.key.clone());
                self.link(&k, &pk, "spawnedBy");
            } else if a.pid != 0 {
                spawned.push((a.key.clone(), a.pid));
            }
        }
        spawned
    }

    /// Takes the agents sessions' shells ran out of the list, each counted
    /// with the subagents of the session that ran it. One running is found
    /// by its process being under that session's; one finished, by that
    /// having been seen before. spawned are those left out already.
    pub(crate) fn fold_spawns(
        &mut self,
        tab: Option<&Table>,
        mut agents: Vec<Agent>,
        mut spawned: Vec<(String, Pid)>,
        parents: &mut HashSet<Pid>,
    ) -> Vec<Agent> {
        let mut by_key: HashMap<String, usize> = HashMap::new();
        let mut by_pid: HashMap<Pid, usize> = HashMap::new();
        let mut pids: Vec<Pid> = vec![0; agents.len()];
        {
            let mut progs = self.prog_procs(tab);
            for (i, a) in agents.iter().enumerate() {
                by_key.insert(a.key.clone(), i);
                let mut pid = a.pid;
                // Another agent's session says no process: a codex exec
                // quiet for a while is listed as past while it still runs.
                if pid == 0 && (a.interactive && !a.past || a.headless) && !a.remote && !a.rush {
                    pid = progs.proc_of(a.kind.as_str(), a.job.created_at);
                }
                if pid != 0 {
                    pids[i] = pid;
                    by_pid.insert(pid, i);
                    parents.insert(pid);
                }
            }
        }
        for (i, a) in agents.iter().enumerate() {
            if a.headless && pids[i] != 0 && spawn_of(tab, pids[i], parents) != 0 {
                spawned.push((a.key.clone(), pids[i]));
            }
        }
        self.look_for_askers(&agents);
        let mut gone: HashMap<String, usize> = HashMap::new(); // by key, the session each ran under
        for (key, pid) in &spawned {
            if let Some(p) = ran_by(tab, *pid, &by_pid) {
                agents[p].subs.direct += 1;
                agents[p].subs.spawned += 1;
                gone.insert(key.clone(), p);
                let pk = agents[p].key.clone();
                self.link(key, &pk, "process");
            }
        }
        let mut keep = vec![true; agents.len()];
        let mut folded = Vec::new();
        // Where each folds, worked out before anything is: the session it
        // ran under (by its process, or a link), and the row that's left
        // at the top of that, so what a run its run started asks reaches
        // the row you see whatever order they're read in (Rust-only; Go
        // folded one level, in the list's order). One opened as a session
        // of its own (Handle::unfold) stays a row.
        let up: Vec<Option<(usize, bool)>> = (0..agents.len())
            .map(|i| {
                let a = &agents[i];
                if a.rush && self.unfolded.contains(&a.job.id) {
                    return None;
                }
                if let Some(&p) = gone.get(&a.key) {
                    return Some((p, true));
                }
                // ponytail: a spawn's own spawns fold into it, and out of
                // sight once it has folded too; one under a run its shell
                // ran stays a row. One a rush session started (spawnedBy)
                // may still be at work.
                match self.links.get(&a.key).and_then(|pk| by_key.get(pk)) {
                    Some(&p) if p != i && !gone.contains_key(&agents[p].key) => Some((p, false)),
                    _ => None,
                }
            })
            .collect();
        let top = |mut i: usize| {
            for _ in 0..up.len() {
                match up[i] {
                    Some((p, _)) => i = p,
                    None => break,
                }
            }
            i
        };
        // What each asks you, as it was read: one asking you something
        // folds too, the row it folds into asking for it (Rust-only; Go
        // kept it a row of its own). Decisions a run ended on aren't
        // yours: they're its answer to the agent that started it, which
        // has them already.
        let names: Vec<String> = agents
            .iter()
            .map(|a| {
                self.reg
                    .get(a.kind.as_str())
                    .map(|x| x.name())
                    .unwrap_or_default()
            })
            .collect();
        // A run a rush session started that's done asks nothing of you
        // whatever it last said, a usage limit's "continue?" among them:
        // the session that started it was told how it ended, and it's
        // that session's to deal with (Rust-only).
        let asks: Vec<Option<Ask>> = agents
            .iter()
            .zip(&names)
            .zip(&up)
            .map(|((a, n), u)| {
                let started = matches!(u, Some((_, false)));
                let done = started && a.pid == 0;
                (a.job.state == State::Blocked && !a.checking && !a.decides && !done)
                    .then(|| Ask::of(a, n))
            })
            .collect();
        // The rows a run they started, or one it started, waits on you
        // through: their tiles say so.
        let mut waits = vec![false; agents.len()];
        for (i, ask) in asks.iter().enumerate() {
            if ask.is_none() {
                continue;
            }
            let mut j = i;
            for _ in 0..up.len() {
                waits[j] = true;
                match up[j] {
                    Some((p, _)) => j = p,
                    None => break,
                }
            }
        }
        // Which are at work: in a turn, or with work of their own still
        // going in the background, or with a run below them that is. A run
        // between turns while its command runs isn't over, and neither is
        // the session that waits for it (Rust-only: a run was counted only
        // in a turn, and one of a run's own never reached the row on top,
        // so a session with five at work sat in Finished).
        let mut working = vec![false; agents.len()];
        for (i, a) in agents.iter().enumerate() {
            if !at_work(a) {
                continue;
            }
            let mut j = i;
            for _ in 0..=up.len() {
                working[j] = true;
                match up[j] {
                    Some((p, _)) => j = p,
                    None => break,
                }
            }
        }
        let depth = |mut i: usize| {
            let mut n = 0;
            while let Some((p, _)) = up[i]
                && n < up.len()
            {
                i = p;
                n += 1;
            }
            n as i64
        };
        let at = now();
        let mut asks = asks;
        for i in 0..agents.len() {
            let Some((p, by_proc)) = up[i] else {
                continue;
            };
            let r = top(i);
            let a = &agents[i];
            let ask = asks[i].take();
            let (cost, today, live) = (a.spend.cost, a.spend.today, working[i]);
            folded.extend(fold_target(a));
            // Run from its shell, it has no tile but while it asks; one a
            // rush session started has one while it works, and a moment
            // after it's done, saying how it ended.
            let ended = (!by_proc && !live && ask.is_none() && at - a.job.updated_at < ENDED_SHOWN)
                .then(|| {
                    if a.spend.halt.is_some() {
                        "failed"
                    } else {
                        "done"
                    }
                });
            let mut tile = (live || ask.is_some() || ended.is_some()).then(|| {
                let mut tl = run_tile(a, &agents[r]);
                tl.waits = waits[i];
                tl.depth = depth(i);
                tl.ended = ended.unwrap_or_default().to_string();
                tl
            });
            add_spend(&mut agents[r], cost, today);
            if !by_proc {
                agents[p].subs.spawned += 1;
            }
            // The row on top asks for it; its tile says where its ask is
            // answered, when that's now its (sub_asker).
            let answered_here =
                ask.is_some_and(|ask| ask.through(&mut agents[r], &self.store().overlay));
            keep[i] = false;
            if by_proc && !answered_here {
                // Its parent counted it already, by its process; the row
                // on top hears of it when that's another.
                if live && r != p {
                    agents[r].subs.nested += 1;
                }
                continue;
            }
            // A row under the one on top, however deep it runs: the run
            // that started it has no row of its own to show it under. Its
            // session is busy, not your turn, while it works.
            if let Some(mut t) = tile.take() {
                t.asking = answered_here;
                if live && r == p && !by_proc {
                    agents[r].subs.direct += 1;
                } else if live && r != p {
                    agents[r].subs.nested += 1;
                }
                agents[r].subagents.push(t);
            }
        }
        let mut k = keep.into_iter();
        agents.retain(|_| k.next().unwrap_or(true));
        self.folded = folded;
        agents
    }

    /// Looks, in the background, for the sessions that ran the headless
    /// runs not seen running, by their prompts in those sessions'
    /// transcripts shortly before they began: each is linked when found,
    /// and folded by the next load. Each run is looked for once.
    /// ponytail: matches the prompt's opening words, so a prompt fed from a
    /// file isn't found; the UI links those when their session is opened.
    fn look_for_askers(&mut self, agents: &[Agent]) {
        let t = now();
        let mut want = Vec::new();
        for a in agents {
            let needle = prompt_needle(&a.job.name);
            if !a.headless
                || a.remote
                || self.asked_before(&a.key)
                || needle.is_empty()
                || a.job.created_at == 0
                || t - a.job.created_at > ASK_FOR
            {
                continue;
            }
            if self.links.contains_key(&a.key) {
                continue; // linked, or looked for before
            }
            self.mark_asked(&a.key);
            let mut w = Asking {
                key: a.key.clone(),
                needle: needle.to_string(),
                from: a.job.created_at - ASKED_BEFORE,
                to: a.job.created_at + 5_000,
                keys: Vec::new(),
                paths: Vec::new(),
            };
            for p in agents {
                let path = if p.job.transcript_path.is_empty() {
                    &p.history
                } else {
                    &p.job.transcript_path
                };
                if p.key != a.key
                    && (!p.headless || p.kind != a.kind)
                    && !p.job.name.starts_with(needle)
                    && !path.is_empty()
                    && p.job.created_at <= w.to
                    && p.job.updated_at >= w.from
                {
                    w.keys.push(p.key.clone());
                    w.paths.push(path.clone());
                }
            }
            want.push(w);
        }
        if want.is_empty() {
            return;
        }
        let h = self.handle();
        let work = move || {
            for w in &want {
                let parent = w
                    .paths
                    .iter()
                    .position(|p| wrote(p, w.needle.as_bytes(), w.from, w.to))
                    .map(|j| w.keys[j].clone())
                    .unwrap_or_default(); // none: not looked for again
                h.link_found(&w.key, &parent);
            }
        };
        if self.ask_inline {
            work();
        } else {
            let _ = std::thread::Builder::new()
                .name("rush-askers".into())
                .spawn(work);
        }
    }
}

/// The opening of a prompt as a transcript would hold it, up to anything
/// JSON would escape; empty when that's too short to tell by.
pub(crate) fn prompt_needle(prompt: &str) -> &str {
    let n = prompt
        .find(['"', '\\', '<', '>', '&', '…'])
        .unwrap_or(prompt.len())
        .min(48);
    if n < 20 {
        return "";
    }
    // At most 48 bytes, cut on a character's edge.
    let mut n = n;
    while !prompt.is_char_boundary(n) {
        n -= 1;
    }
    &prompt[..n]
}

/// Whether a transcript has a line holding needle stamped between from
/// and to.
pub(crate) fn wrote(path: &str, needle: &[u8], from: Ms, to: Ms) -> bool {
    let Ok(f) = std::fs::File::open(path) else {
        return false;
    };
    const MARK: &[u8] = b"\"timestamp\":\"";
    let mut r = BufReader::with_capacity(64 << 10, f);
    let mut line = Vec::new();
    loop {
        line.clear();
        match r.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return false,
            Ok(_) => {}
        }
        if line.len() > 64 << 20 || memchr::memmem::find(&line, needle).is_none() {
            continue;
        }
        let Some(i) = memchr::memmem::find(&line, MARK) else {
            continue;
        };
        let rest = &line[i + MARK.len()..];
        let Some(j) = rest.iter().position(|&c| c == b'"') else {
            continue;
        };
        let Ok(ts) = std::str::from_utf8(&rest[..j]) else {
            continue;
        };
        let t = parse_rfc3339(ts);
        if t != 0 && t >= from && t <= to {
            return true;
        }
    }
}
