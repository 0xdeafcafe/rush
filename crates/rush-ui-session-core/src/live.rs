//! A session rush hosts, live: one connection to its host, to the session
//! showing, opened as it's shown and let go as it goes; what the host says
//! taken into the conversation a batch at a time. After Go's
//! internal/ui/rushmode.go (syncHost :2003, dropHost :2078, onHostOpen
//! :2136, next :1958, onHostLines :2192, applyHostLine :1937), the host's
//! info as convo/model.go:474 takes it (a model switched mid-session),
//! and sleep_host.go (parkHost :21, reconnectSleeping :65,
//! resolveHostClose :149, openSavedHost :172): a host that goes to sleep
//! lets its socket go and the conversation stays; a message wakes it. A
//! stopped one shown has its host's info read from disk, with no socket.
//!
//! The connection's lines are read on a worker thread of its own and
//! come to the UI on a lane of one (DESIGN.md "Threads"): the next batch
//! is read while the UI applies the last, and a flood never holds up
//! typing. Go waits up to 3 s on connecting for the replay to come in
//! whole (takeReplay); here the replay's batches are drawn as they land,
//! at most every 250 ms (frame/framehold.rs).
//!
//! Once reached, the host's info is read again (a host that just
//! restarted has written its own start by then), and the conversation is
//! the transcript up to where the host's replay begins, then the replay:
//! a session that took over an existing conversation shows it, and a
//! long one whose replay was trimmed shows all of it. Its end is read
//! first; the whole of it after, off the UI thread, with the host's lines
//! that came meanwhile put on top (rushmode.go:1832-1858 openHost,
//! twopass.go:187-260 hostPre, preFor, base, tail; :78-120 onWhole,
//! takeWhole; :366-397 readWholeHost; rushmode.go:2208 the lines kept).
//! A split pane's session that reports an error is news, not a failure
//! (rushmode.go:2096-2104). A control request's answer goes to whoever
//! asked (asksheets.go:41 onReply); a count of the context is kept, with
//! what it holds the session never used (convo/model.go:496, slim.go);
//! a rewind's message goes back in the box once its host is reached
//! again (rushmode.go:2156).

//!
//! Another machine's session (Rust-only) has no transcript here to open
//! on. Its last messages are asked for beside the dial (`Hosts::end`) and
//! shown at once, at the bottom; the whole of it, which comes from its
//! start, is put together on the link's own thread ([`Coming`]) and takes
//! their place once it's all in, nothing on screen moving.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rush_convo::{Decode, Session, history_from, history_start};
use rush_core::adapter::{self, AdapterRef, Profile, Registry, migrated};
use rush_core::time::Ms;

use super::host::{Link, Said, Unreached, hosts};
use super::{Core, agent, conn, core, open_key, queue};
use crate::frame::Out;
use crate::model::Model;
use crate::session::Pos;
use crate::worker::Note;

/// After each reading of the list: the link follows the session showing,
/// and queues whose agent went idle go.
pub fn on_fleet(m: &mut Model) {
    sync(m);
    queue::flush(m);
}

/// Keeps one connection open, to the hosted session showing, and lets it
/// go when the Session moves on (syncHost). A host that closed is dialled
/// again once another process runs the session, or at once when it let
/// this one go while running on (resolve_close).
pub fn sync(m: &mut Model) {
    if m.kept
        .peek::<rush_ui_list_extras::grid::InTile>()
        .is_some_and(|t| t.0)
    {
        return; // a tile's Session drawn as the open one: not the one showing
    }
    let open = showing(m);
    let linked = crate::sess::state(m).linked.clone();
    // A tile's kept Session keeps its connection (gridPark): it's let go
    // when the tile is (grid::close).
    if !linked.is_empty()
        && open.as_deref() != Some(linked.as_str())
        && !m.tiles.contains_key(&linked)
    {
        drop_link(m, &linked);
    }
    if open.as_deref() != Some(core(m).saved.as_str()) {
        core(m).saved.clear();
    }
    let Some(key) = open else {
        return;
    };
    let Some(a) = agent(m, &key).cloned() else {
        return;
    };
    let h = hosts(m);
    if !h.hosts(&a) {
        return;
    }
    let pid = rush_ui_base::heads::host_pid(&a);
    if pid == 0 {
        read_saved(m, &key, a, h);
        return;
    }
    let c = conn(m, &key);
    if c.link.is_some() {
        // A tile's kept Session taken in (gridAdopt): its connection is
        // the showing one's now.
        crate::sess::state(m).linked = key;
        return;
    }
    if c.dialing || c.dialed_pid == pid {
        return;
    }
    c.dialing = true;
    c.dialed_pid = pid;
    let reg = m.reg.clone();
    early(m, &key, &a);
    rush_draw::perf_note(|| format!("live dial {key}"));
    m.later(
        move || {
            // A host asleep has let its socket go: its saved info, not a
            // dial that can only fail (openHost's info.Sleeping,
            // rushmode.go:1870).
            if let Some(i) = h.saved(&a).filter(|i| i.sleeping) {
                return Err(Dial::Asleep(Box::new(i)));
            }
            let link = h.open(&a).map_err(Dial::Unreached)?;
            rush_draw::perf_note(|| "live dialled".into());
            // Read once it's reached: what came before its replay.
            let mut pre = read_pre(&reg, &a, rush_core::time::now());
            rush_draw::perf_note(|| format!("live pre found {}", pre.path));
            let sess = pre.tail();
            rush_draw::perf_note(|| {
                format!("live pre tail turns={} at={:?}", sess.turns.len(), pre.at)
            });
            Ok((link, Some((pre, sess))))
        },
        move |m, r: Result<Dialed, Dial>| match r {
            Ok((l, pre)) => opened_with(m, &key, Ok(l), pre),
            Err(Dial::Unreached(Unreached::Stopped(info))) => {
                // Its host had gone, its socket left behind: a stopped
                // session, shown as read_saved shows one. Not dialled
                // again until another process runs it.
                let c = conn(m, &key);
                c.dialing = false;
                if c.link.is_some() {
                    return Out::Idle;
                }
                c.unreached.clear();
                let Some(info) = info else {
                    return Out::Draw;
                };
                c.sleeping = info.sleeping;
                if let Some(v) = view_of(m, &key) {
                    take_info(&mut v.sess.info, &info);
                }
                conn(m, &key).info = *info;
                Out::Draw
            }
            Err(Dial::Unreached(Unreached::Silent(e))) => {
                conn(m, &key).dialing = false;
                unreached(m, &key, "not-answering", &e)
            }
            Err(Dial::Unreached(Unreached::Failed(e))) => opened_with(m, &key, Err(e), None),
            Err(Dial::Asleep(info)) => {
                let c = conn(m, &key);
                c.dialing = false;
                if c.link.is_some() {
                    return Out::Idle;
                }
                c.sleeping = true;
                c.info = *info;
                Out::Draw
            }
        },
    );
}

/// Rust-only: a live session's transcript end, read beside the dial so
/// what's there shows at once rather than "connecting…" while a busy
/// host answers and what came before its replay is read. Only taken
/// while the view has nothing and the host isn't reached yet; the host's
/// own conversation replaces it once its replay is in (take). One read
/// ahead as the list moved (list_extras/predict.rs) is taken at once.
fn early(m: &mut Model, key: &str, a: &rush_core::agent::Agent) {
    // With no loop (tests, --render) the dial is done at once: nothing to
    // wait on.
    if m.sender().is_none() || view_of(m, key).is_none_or(|v| !v.sess.turns.is_empty()) {
        return;
    }
    if let Some(s) = rush_ui_list_extras::predict::take_early(m, key, a.pid) {
        rush_draw::perf_note(|| format!("live early turns={} ahead", s.turns.len()));
        let _ = took_early(m, key, Some(s));
        return;
    }
    let reg = m.reg.clone();
    let a = a.clone();
    let key = key.to_string();
    if !a.peer.is_empty() {
        let h = hosts(m);
        m.later(
            move || {
                let mut s = Session::new();
                let mut now = rush_core::time::now();
                for l in h.end(&a)? {
                    apply_said(&mut s, l, &mut now, &mut String::new());
                }
                s.partial = true;
                (!s.turns.is_empty()).then_some(s)
            },
            move |m, s: Option<Session>| took_end(m, &key, s),
        );
        return;
    }
    m.later(
        move || {
            let s = read_early(&reg, &a, rush_core::time::now()).map(|(s, ..)| s);
            rush_draw::perf_note(|| {
                format!(
                    "live early turns={}",
                    s.as_ref().map_or(0, |s| s.turns.len())
                )
            });
            s
        },
        move |m, s: Option<Session>| took_early(m, &key, s),
    );
}

/// Live session a's transcript end up to now, as `early` shows it, the
/// transcript it was read from and that file as it was just before; None
/// with nothing to show. Reads the disk.
pub fn read_early(
    reg: &Registry,
    a: &rush_core::agent::Agent,
    now: Ms,
) -> Option<(Session, String, Option<std::fs::Metadata>)> {
    let mut p = read_pre(reg, a, now);
    if !p.any() {
        // Not resumed: what the transcript holds is all the replay's.
        let id = &a.job.id;
        let info = rush_host::read_info(id).ok();
        let mut cfg = rush_host::read_config(id).ok().unwrap_or_default();
        cfg.resume = true;
        let path = if a.job.transcript_path.is_empty() {
            a.history.clone()
        } else {
            a.job.transcript_path.clone()
        };
        p = pre_for(reg, info.as_ref(), Some(&cfg), path, a.acct.clone(), now);
    }
    if let Some((ad, src, _)) = &p.other {
        // Read only the tail while the host connects. A harness without
        // a bounded reader waits for the host instead of replaying twice.
        let reader = reg.session_reader(ad.kind().as_str(), |a| a.tail_reader().is_some())?;
        let path = src.transcript.clone();
        let was = std::fs::metadata(&path).ok();
        let (evs, cut) = reader
            .tail_reader()?
            .history_tail(src, PRE_TAIL as i64)
            .ok()?;
        let mut s = Session::new();
        rush_convo::reading::apply_events(&mut s, &evs, false);
        s.partial = cut;
        return (!s.turns.is_empty()).then_some((s, path, was));
    }
    if !p.any() {
        return None;
    }
    // Its end up to now, not just what came before the replay.
    p.before = now + 60_000;
    p.at = None;
    let was = std::fs::metadata(&p.path).ok();
    let s = p.tail();
    (!s.turns.is_empty()).then_some((s, p.path, was))
}

/// The last messages of another machine's session: shown unless the whole
/// of it got here first.
fn took_end(m: &mut Model, key: &str, s: Option<Session>) -> Out {
    let Some(mut s) = s else { return Out::Idle };
    let Some(v) = view_of(m, key) else {
        return Out::Idle;
    };
    // Not over what's all in; over the start of one cut short, yes.
    if !v.sess.turns.is_empty() && !v.sess.partial {
        return Out::Idle;
    }
    s.info = std::mem::take(&mut v.sess.info);
    v.sess = s;
    v.read = true;
    v.pos = Pos::End;
    m.answered(); // "connecting to …" goes now
    Out::Draw
}

/// Another machine's conversation as it comes, from its start: put
/// together here, on the link's thread, until all of it is in.
#[derive(Default)]
struct Coming {
    sess: Session,
    /// Some of the conversation has come.
    heard: bool,
    now: Ms,
    model: String,
}

impl Coming {
    /// Takes a batch: what of it the view needs now (the host's info,
    /// errors, answers to what it asked), and, once all is in, what came
    /// after; true then. All is in when it's said to be, or, from a rush
    /// that doesn't say, at the info that ends a host's replay.
    fn add(&mut self, batch: Vec<Said>) -> (Vec<Said>, bool) {
        let mut out = Vec::new();
        let mut lines = batch.into_iter();
        for s in lines.by_ref() {
            match s {
                Said::Ready => {
                    out.extend(lines);
                    return (out, true);
                }
                Said::Info(_) => {
                    apply_said(&mut self.sess, s.clone(), &mut self.now, &mut self.model);
                    out.push(s);
                    if self.heard {
                        out.extend(lines);
                        return (out, true);
                    }
                }
                Said::Error(_) | Said::Reply { .. } | Said::Context(_) => out.push(s),
                s => {
                    self.heard |= !matches!(s, Said::Stamp(_));
                    apply_said(&mut self.sess, s, &mut self.now, &mut self.model);
                }
            }
        }
        (out, false)
    }
}

/// All of another machine's conversation is in: it takes the place of its
/// last messages, or of what the view had from before the link was
/// dialled again, where it was scrolled to staying put. Cut short (not
/// all), it's shown only where there was nothing: the last messages are
/// worth more than the first.
fn took_coming(m: &mut Model, key: &str, r#gen: u64, mut whole: Session, all: bool) -> Out {
    let now = m.now;
    let c = conn(m, key);
    if c.link_gen != r#gen || !std::mem::take(&mut c.coming) {
        return Out::Idle;
    }
    let Some(v) = view_of(m, key) else {
        return Out::Idle;
    };
    if all || v.sess.turns.is_empty() {
        whole.partial = !all;
        v.take_whole(whole);
    }
    v.read = true;
    let Some(v) = [m.session.as_ref(), m.pane.as_ref()]
        .into_iter()
        .flatten()
        .chain(m.tiles.values())
        .find(|v| v.key == key)
    else {
        return Out::Draw;
    };
    if let Some(c) = m.kept.get::<Core>().conns.get_mut(key) {
        c.out.settle(&v.sess, c.base.info.queue.len(), now);
    }
    m.answered();
    Out::Draw
}

/// A live session's transcript end read (early): shown while its host
/// hasn't said anything yet.
fn took_early(m: &mut Model, key: &str, s: Option<Session>) -> Out {
    let Some(s) = s else { return Out::Idle };
    let linked = conn(m, key).link.is_some();
    let Some(v) = view_of(m, key) else {
        return Out::Idle;
    };
    if !matches!(v.source, crate::session::Source::Hosted) {
        return Out::Idle;
    }
    if linked {
        // Reached first, but nothing from it yet: its conversation
        // goes behind the end until its replay is in.
        if v.read {
            return Out::Idle;
        }
        let behind = std::mem::replace(&mut v.sess, s);
        v.read = true;
        v.pos = Pos::End;
        let c = conn(m, key);
        c.shadow = Some(behind);
        c.shadow_until = Some(std::time::Instant::now() + REPLAY_MOST);
        return Out::Draw;
    }
    if !v.sess.turns.is_empty() {
        return Out::Idle;
    }
    v.sess = s;
    v.read = true;
    v.pos = Pos::End;
    conn(m, key).early = true;
    m.answered(); // "connecting to …" goes now
    Out::Draw
}

/// A stopped rush session shown: its host's info as it was left, read
/// once off the UI thread, with no socket and no wake (openSavedHost,
/// sleep_host.go:172-190). The header's state word (idle while its host
/// sleeps, rushmode.go:2861) and the box's mode (rushmode.go:3725) read
/// it.
fn read_saved(
    m: &mut Model,
    key: &str,
    a: rush_core::agent::Agent,
    h: Arc<dyn super::host::Hosts>,
) {
    if core(m).saved == key {
        return;
    }
    let c = conn(m, key);
    if c.link.is_some() || c.dialing {
        return;
    }
    core(m).saved = key.to_string();
    let key = key.to_string();
    m.later(
        move || h.saved(&a),
        move |m, info: Option<super::host::Info>| {
            let Some(info) = info else {
                return Out::Idle;
            };
            let c = conn(m, &key);
            if c.link.is_some() {
                return Out::Idle; // reached since: its host's word is newer
            }
            c.sleeping = info.sleeping;
            // The conversation keeps it too, as Go's c.sess.Info = info:
            // its permission mode on the Overview.
            if let Some(v) = view_of(m, &key) {
                take_info(&mut v.sess.info, &info);
            }
            conn(m, &key).info = info;
            Out::Draw
        },
    );
}

pub use crate::sess::showing;

/// The view of session key on screen: opened, beside the list, or a
/// tile's kept open.
fn view_of<'a>(m: &'a mut Model, key: &str) -> Option<&'a mut crate::session::SessionView> {
    [m.session.as_mut(), m.pane.as_mut()]
        .into_iter()
        .flatten()
        .chain(m.tiles.values_mut())
        .find(|v| v.key == key)
}

/// Lets go of session key's connection (dropHost): its worker stops.
pub fn drop_link(m: &mut Model, key: &str) {
    let c = conn(m, key);
    c.stop.store(true, Ordering::Relaxed);
    c.dialed_pid = 0;
    c.early = false;
    c.shadow = None;
    c.shadow_until = None;
    if let Some(l) = c.link.take() {
        l.close();
    }
    let s = crate::sess::state(m);
    if s.linked == key {
        s.linked.clear();
    }
}

/// A connection made, or not (onHostOpen): the conversation is the
/// host's from now on, its transcript no longer followed.
pub fn opened(m: &mut Model, key: &str, r: Result<Arc<dyn Link>, String>) -> Out {
    opened_with(m, key, r, None)
}

/// opened, the conversation starting from pre's: what its transcript
/// held before the host's replay, read up to where it begins.
pub fn opened_with(
    m: &mut Model,
    key: &str,
    r: Result<Arc<dyn Link>, String>,
    pre: Option<(Pre, Session)>,
) -> Out {
    open_link(m, key, r, pre, false)
}

/// opened_with; carried, the conversation on screen stays the view's and
/// the host's lines go on after it (carryHostView): a host woken from a
/// sleep this view watched replays only what came since it woke.
fn open_link(
    m: &mut Model,
    key: &str,
    r: Result<Arc<dyn Link>, String>,
    pre: Option<(Pre, Session)>,
    carry: bool,
) -> Out {
    conn(m, key).dialing = false;
    let link = match r {
        Ok(l) => l,
        Err(e) => return unreached(m, key, "failed", &e),
    };
    conn(m, key).unreached.clear();
    // Woken, it's the same connection (carryHostView keeps backShown);
    // dialled afresh, an away that ended opens its back sheet again.
    let c = conn(m, key);
    if !c.sleeping {
        c.back_shown = false;
    }
    c.sleeping = false;
    if showing(m).as_deref() != Some(key) && !m.tiles.contains_key(key) {
        link.close(); // opened too late: the Session has moved on
        return Out::Idle;
    }
    let core = core(m);
    core.link_gen += 1;
    let r#gen = core.link_gen;
    crate::sess::state(m).linked = key.to_string();
    let stop = Arc::new(AtomicBool::new(false));
    let c = conn(m, key);
    c.link = Some(link.clone());
    c.link_gen = r#gen;
    c.stop = stop.clone();
    c.since.clear();
    let (pre, sess) = pre.map_or((None, Session::new()), |(p, s)| (Some(p), s));
    // Its end only: the whole of it is read next, the host's lines kept
    // meanwhile to put on top (onReplay's keep).
    let whole = pre.filter(|p| !carry && sess.partial && p.any());
    c.keep = whole.is_some();
    let early =
        std::mem::take(&mut c.early) && view_of(m, key).is_some_and(|v| !v.sess.turns.is_empty());
    let elsewhere = m.sender().is_some() && agent(m, key).is_some_and(|a| !a.peer.is_empty());
    let c = conn(m, key);
    c.shadow = None;
    c.shadow_until = None;
    // Its stream starts over from the top each time, woken or not.
    c.coming = elsewhere;
    if c.coming {
        // What it shows stays until the whole of it is in.
        if let Some(v) = view_of(m, key) {
            v.tail = None;
            v.err.clear();
        }
    } else if carry {
        // The conversation stays as it is; the host's lines go on after it.
        if let Some(v) = view_of(m, key) {
            v.tail = None;
            v.err.clear();
        }
    } else if early {
        // The transcript's end stays on screen while the host's own
        // conversation comes in behind it.
        c.shadow = Some(sess);
        c.shadow_until = Some(std::time::Instant::now() + REPLAY_MOST);
        if let Some(v) = view_of(m, key) {
            v.tail = None;
            v.err.clear();
        }
    } else if let Some(v) = view_of(m, key) {
        v.tail = None; // its worker stops with its handle
        v.sess = sess;
        v.read = false;
        v.err.clear();
        v.pos = Pos::End;
    }
    follow(m, key, link, r#gen, stop.clone());
    // A rewind's message back in the box, and the box given the keys
    // (onHostOpen's m.rewound, paneFocus = true): one beside the list is
    // opened, as focusing the pane is here.
    if let Some(d) = super::core(m).rewound.remove(key) {
        conn(m, key).input.set(&d);
        if m.session.as_ref().is_none_or(|v| v.key != key)
            && m.pane.as_ref().is_some_and(|v| v.key == key)
            && let Some(i) = m.agents.iter().position(|a| a.key == key)
        {
            m.open(i);
        }
    }
    branches(m, key);
    rush_draw::perf_note(|| format!("live opened whole={}", whole.is_some()));
    if let Some(pre) = whole {
        let key = key.to_string();
        m.later(
            move || {
                let w = pre.whole(Some(stop));
                rush_draw::perf_note(|| format!("live whole read turns={}", w.turns.len()));
                w
            },
            move |m, whole| took_whole(m, &key, r#gen, whole),
        );
    }
    Out::Draw
}

/// Session key's host couldn't be opened, for reason (a word) with raw
/// error err: said in plain words where the session is, the raw error
/// logged (session-open-failed) for `rush why`. Dialled again at the
/// next reading, as Go's syncHost does once onHostOpen has cleared
/// hostOpening; said and logged once until it's reached or fails some
/// other way. Rust-only: Go said "couldn't open the session: <error>"
/// on the line under the box, whatever was open.
fn unreached(m: &mut Model, key: &str, reason: &str, err: &str) -> Out {
    conn(m, key).dialed_pid = 0;
    let Some(a) = agent(m, key).cloned() else {
        return Out::Draw;
    };
    let say = unreached_words(&crate::style::one_line(&a.display_name), &a.job.id, reason);
    let c = conn(m, key);
    if c.unreached == say {
        return Out::Draw;
    }
    c.unreached = say.clone();
    hosts(m).open_failed(&a, reason, err);
    // On the line under the box only when it's this session's box;
    // otherwise on the session itself (the pane says it) and in #log.
    if open_key(m).as_deref() == Some(key) {
        m.fail(&say);
    } else {
        m.noted(&say);
    }
    Out::Draw
}

/// What's said when agent name's host (session id) couldn't be opened,
/// for reason.
pub fn unreached_words(name: &str, id: &str, reason: &str) -> String {
    if reason == "not-answering" {
        format!("couldn't reach {name}: its host is running but not answering. rush keeps trying")
    } else {
        format!("couldn't reach {name}'s host. rush why {id} has the error")
    }
}

/// Reads the paths session key's rewinds left, off the UI thread, for
/// /rewind to offer (rewindsheet.go:100-105).
fn branches(m: &mut Model, key: &str) {
    let Some(a) = agent(m, key).cloned() else {
        return;
    };
    let h = hosts(m);
    let key = key.to_string();
    m.later(
        move || h.branches(&a),
        move |m, b| {
            conn(m, &key).branches = b;
            Out::Idle
        },
    );
}

/// The whole transcript before the replay, read: the host's lines that
/// came while it was read go on top, and it takes the end's place, what
/// was picked or scrolled to staying put (onWhole, takeWhole).
pub fn took_whole(m: &mut Model, key: &str, r#gen: u64, whole: Session) -> Out {
    let t0 = std::time::Instant::now();
    let out = took_whole_now(m, key, r#gen, whole);
    rush_draw::perf_note(|| format!("live took whole us={}", t0.elapsed().as_micros()));
    out
}

fn took_whole_now(m: &mut Model, key: &str, r#gen: u64, mut whole: Session) -> Out {
    let started = m.now;
    let core = m.kept.get::<Core>();
    let Some(c) = core
        .conns
        .get_mut(key)
        .filter(|c| c.link_gen == r#gen && c.keep)
    else {
        return Out::Idle;
    };
    if c.stop.load(Ordering::Relaxed) {
        return Out::Idle; // let go while it read: it gave up part way
    }
    c.keep = false;
    let since = std::mem::take(&mut c.since);
    let mut model = String::new();
    let mut now = started;
    for s in since {
        apply_said(&mut whole, s, &mut now, &mut model);
    }
    if let Some(sh) = c.shadow.as_mut() {
        // Still behind the transcript's end: the whole takes the shadow's
        // place, and shows when the replay is in.
        whole.info = std::mem::take(&mut sh.info);
        *sh = whole;
        return Out::Idle;
    }
    let Some(v) = view_of(m, key) else {
        return Out::Idle;
    };
    if !v.sess.partial {
        return Out::Idle;
    }
    v.take_whole(whole);
    Out::Draw
}

/// One thing the host said, into a conversation (applyHostLine); the
/// model as the host's info last said it, for a switch mid-session. What
/// isn't the conversation's (the info's queue, errors) the caller takes.
fn apply_said(s: &mut Session, said: Said, now: &mut Ms, model: &mut String) {
    match said {
        Said::Event(ev) => s.apply(&ev, *now),
        Said::Stamp(t) => *now = t,
        Said::Sent {
            exchange: Some(e), ..
        } => s.sent_exchange(&e, *now),
        Said::Sent { text, images, .. } => {
            s.sent(text, images.into_iter().map(Into::into).collect(), *now)
        }
        Said::Answered(id) => s.settle(&id),
        Said::Info(i) => {
            if !i.model.is_empty() && i.model != *model {
                s.model = i.model.clone();
            }
            take_info(&mut s.info, &i);
            model.clone_from(&i.model);
        }
        Said::Ready | Said::Error(_) | Said::Reply { .. } | Said::Context(_) => {}
    }
}

/// Why a host wasn't reached: asleep (its saved info), or the dial failed.
enum Dial {
    Asleep(Box<super::host::Info>),
    Unreached(Unreached),
}

/// A host reached, and what its conversation held before its replay.
type Dialed = (Arc<dyn Link>, Option<(Pre, Session)>);

/// How much of a transcript's end a hosted session opens on: a few turns,
/// read in milliseconds; the rest after (tailBytes).
pub const PRE_TAIL: u64 = 2 << 20;

/// The longest the transcript's end shown early stays in front of the
/// host's conversation coming in (Go's replayMost, rushmode.go:1899).
const REPLAY_MOST: std::time::Duration = std::time::Duration::from_secs(3);

/// What a hosted session's conversation held before its host's replay,
/// and where to read it (hostPre): its transcript up to `before`, or
/// another agent's history through its adapter.
#[derive(Clone, Default)]
pub struct Pre {
    pub path: String,
    pub before: Ms,
    /// The transcript it forked from, read when its own has nothing yet.
    pub fork: String,
    decode: Option<Decode>,
    /// Another agent's: its adapter, its session, and up to when.
    other: Option<(AdapterRef, Box<adapter::Session>, Ms)>,
    /// Where its end was read from; None until it has been.
    at: Option<u64>,
}

/// What session a's host's files say came before its replay, read now:
/// its info again, as it is once reached, and its config.
fn read_pre(reg: &Registry, a: &rush_core::agent::Agent, now: Ms) -> Pre {
    let id = &a.job.id;
    let info = rush_host::read_info(id).ok();
    let cfg = rush_host::read_config(id).ok();
    let mut path = if a.job.transcript_path.is_empty() {
        a.history.clone()
    } else {
        a.job.transcript_path.clone()
    };
    if info
        .as_ref()
        .is_some_and(|i| i.session_id != a.job.session_id)
    {
        path.clear(); // the list may still point at a branch left by rewind
    }
    pre_for(reg, info.as_ref(), cfg.as_ref(), path, a.acct.clone(), now)
}

/// How a hosted session with this info and config reads what came before
/// its replay (preFor): nothing unless it resumed a conversation or its
/// replay was trimmed.
pub fn pre_for(
    reg: &Registry,
    info: Option<&rush_host::Info>,
    cfg: Option<&rush_host::Config>,
    mut path: String,
    mut acct: Profile,
    now: Ms,
) -> Pre {
    let mut p = Pre::default();
    if acct.dir.is_empty()
        && let Some(c) = cfg
    {
        // Live rows for other harnesses may only carry an account name;
        // their saved config owns the folder their history is in.
        acct.dir.clone_from(&c.account.dir);
    }
    if let Some(i) = info
        && !i.session_id.is_empty()
        && !i.cwd.is_empty()
    {
        // The list may not have caught up with a rewind yet, and a
        // session that moved to a worktree keeps its transcript where it
        // started: it's looked for, not just named from its cwd.
        let found = reg.find_transcript(migrated(&i.kind).as_str(), &acct, &i.cwd, &i.session_id);
        if !found.is_empty() {
            path = found;
        }
    }
    let trimmed = info.is_some_and(|i| !i.replay_from.is_zero());
    let resume = cfg.is_some_and(|c| c.resume || trimmed);
    if let Some(i) = info {
        let kind = migrated(&i.kind);
        if !reg.reads_as_claude(kind.as_str()) {
            if resume
                && let Some(ad) =
                    reg.session_reader(kind.as_str(), |a| a.history_reader().is_some())
            {
                let started = if trimmed { i.replay_from } else { i.started_at };
                let s = adapter::Session {
                    kind: kind.clone(),
                    id: i.session_id.clone(),
                    transcript: path,
                    profile: Profile {
                        kind,
                        dir: acct.dir.clone(),
                        ..Profile::default()
                    },
                    ..adapter::Session::default()
                };
                p.other = Some((ad, Box::new(s), started.to_ms()));
            }
            return p;
        }
    }
    if !resume || path.is_empty() {
        return p;
    }
    let kind = info.map_or_else(|| migrated(""), |i| migrated(&i.kind));
    p.decode = crate::session::decoder(reg, kind.as_str());
    p.before = now;
    if let Some(i) = info
        && !i.started_at.is_zero()
    {
        p.before = [i.started_at, i.rewound_at, i.replay_from]
            .into_iter()
            .filter(|t| !t.is_zero())
            .map(|t| t.to_ms())
            .max()
            .unwrap_or(now);
    }
    if let Some(c) = cfg.filter(|c| !c.from.is_empty())
        && let Some(dir) = Path::new(&path).parent()
    {
        p.fork = dir
            .join(format!("{}.jsonl", c.from))
            .to_string_lossy()
            .into_owned();
    }
    p.path = path;
    p
}

impl Pre {
    /// Whether anything came before the replay to read.
    pub fn any(&self) -> bool {
        self.other.is_some() || !self.path.is_empty() && self.decode.is_some()
    }

    /// The conversation's end before the replay: the last PRE_TAIL bytes
    /// of its transcript before `before`, Partial when that left some out
    /// (tail). Reads the disk.
    pub fn tail(&mut self) -> Session {
        if let Some((ad, s, before)) = &self.other {
            if let Some(r) = ad.history_tail_before_reader()
                && let Ok((evs, cut)) = r.history_tail_before(s, PRE_TAIL as i64, *before)
            {
                let mut out = Session::new();
                for ev in &evs {
                    out.apply(ev, 0);
                }
                out.partial = cut;
                return out;
            }
            return self.whole(None);
        }
        let Some(decode) = self.decode.clone().filter(|_| !self.path.is_empty()) else {
            return Session::new();
        };
        let at = *self
            .at
            .get_or_insert_with(|| history_start(Path::new(&self.path), self.before, PRE_TAIL));
        let s = history_from(&self.path, self.before, at, None, decode);
        if s.turns.is_empty() && at == 0 && !self.fork.is_empty() {
            self.path = std::mem::take(&mut self.fork);
            self.at = None;
            return self.tail();
        }
        s
    }

    /// All of it before the replay, read off the UI thread; it gives up
    /// once stop is set (readWholeHost).
    pub fn whole(&self, stop: Option<Arc<AtomicBool>>) -> Session {
        if let Some((ad, s, before)) = &self.other {
            let mut out = Session::new();
            if let Some(r) = ad.history_reader()
                && let Ok(evs) = adapter::read_history(r, s, *before)
            {
                for ev in &evs {
                    out.apply(ev, 0);
                }
            }
            return out;
        }
        let Some(decode) = self.decode.clone().filter(|_| !self.path.is_empty()) else {
            return Session::new();
        };
        history_from(&self.path, self.before, 0, stop, decode)
    }
}

/// Reads the host's lines on a worker of their own. It never waits for
/// the UI: what it reads while the UI is busy gathers in a [`Gathered`],
/// and the UI takes all of it at its next turn, so the host's socket
/// keeps draining through a burst and the host never has to let the
/// connection go. With no loop (tests, `rush --render`) what the link has
/// is taken here and now.
fn follow(m: &mut Model, key: &str, link: Arc<dyn Link>, r#gen: u64, stop: Arc<AtomicBool>) {
    let Some(tx) = m.sender() else {
        // A one-shot render has no event loop. The first info closes
        // the replay. Waiting for the host to disconnect hangs --render
        // on every live session, including ones with active children.
        link.follow(&mut |batch| {
            let replayed = batch.iter().any(|line| matches!(line, Said::Info(_)));
            take(m, key, r#gen, batch, false);
            !replayed
        });
        return;
    };
    // One message waiting at most, and the one being handled: a send never
    // waits (see Gathered::post).
    let tx = tx.lane(2);
    let key = key.to_string();
    let mut coming = conn(m, &key).coming.then(Coming::default);
    let spawned = std::thread::Builder::new()
        .name("rush-host-lines".into())
        .spawn(move || {
            let g = Arc::new(Gathered {
                tx,
                key,
                r#gen,
                q: Mutex::new(Queue::default()),
            });
            link.follow(&mut |batch| {
                if stop.load(Ordering::Relaxed) {
                    return false;
                }
                let Some(c) = coming.as_mut() else {
                    return g.add(batch, false);
                };
                let (now, ended) = c.add(batch);
                if ended && let Some(c) = coming.take() {
                    g.whole(c.sess, true);
                }
                now.is_empty() || g.add(now, false)
            });
            // Gone before it was all in.
            if let Some(c) = coming.take()
                && !stop.load(Ordering::Relaxed)
            {
                g.whole(c.sess, false);
            }
            if !stop.load(Ordering::Relaxed) {
                g.add(Vec::new(), true);
            }
        });
    if spawned.is_err() {
        m.fail("couldn't start a thread for the session");
    }
}

/// The most the UI takes of a link's lines in one turn: a burst gathered
/// while it drew is taken over a few turns, keys handled between them.
const TAKE_MAX: usize = 4096;

/// What a link's follower has read that the UI hasn't taken yet.
struct Gathered {
    tx: rush_draw::Sender<Note>,
    key: String,
    r#gen: u64,
    q: Mutex<Queue>,
}

#[derive(Default)]
struct Queue {
    /// Another machine's conversation, and whether it's all of it:
    /// before what's said.
    whole: Option<(Box<Session>, bool)>,
    said: VecDeque<Said>,
    /// The host has gone: said once all of `said` is taken.
    closed: bool,
    /// A message to take it is on its way to the UI.
    posted: bool,
}

impl Gathered {
    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.q.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Adds what the follower read; the UI is told unless it has been
    /// already. False once the loop has ended.
    fn add(self: &Arc<Self>, batch: Vec<Said>, closed: bool) -> bool {
        let mut q = self.lock();
        q.said.extend(batch);
        q.closed |= closed;
        if q.posted {
            return true;
        }
        q.posted = true;
        drop(q);
        self.post(false)
    }

    /// Hands the UI another machine's conversation, now it's all in, or
    /// what came of it.
    fn whole(self: &Arc<Self>, s: Session, all: bool) {
        self.lock().whole = Some((Box::new(s), all));
        self.add(Vec::new(), false);
    }

    /// Sends the UI a message to take what's gathered. The lane holds two
    /// and only one is ever waiting, so it never waits; from the UI thread
    /// (more left after a turn) it's tried, never waited for.
    fn post(self: &Arc<Self>, ui: bool) -> bool {
        let g = self.clone();
        let note = Note::Apply(Box::new(move |m: &mut Model| g.take(m)));
        if ui {
            return self.tx.try_send(note).is_ok();
        }
        self.tx.send(note)
    }

    /// The UI's turn: takes up to TAKE_MAX of what's gathered, and asks
    /// for another turn for the rest.
    fn take(self: &Arc<Self>, m: &mut Model) -> Out {
        let whole = self.lock().whole.take();
        let shown = whole.map(|(s, all)| took_coming(m, &self.key, self.r#gen, *s, all));
        let (batch, closed, more) = {
            let mut q = self.lock();
            let n = q.said.len().min(TAKE_MAX);
            let batch: Vec<Said> = q.said.drain(..n).collect();
            let more = !q.said.is_empty();
            let closed = q.closed && !more;
            q.closed &= more;
            q.posted = more;
            (batch, closed, more)
        };
        if more && !self.post(true) {
            self.lock().posted = false;
        }
        if batch.is_empty() && !closed {
            return shown.unwrap_or(Out::Idle);
        }
        take(m, &self.key, self.r#gen, batch, closed)
    }
}

/// Takes a batch of the host's lines into the conversation (onHostLines);
/// closed, the host has gone. A batch from a connection let go is
/// dropped.
pub fn take(m: &mut Model, key: &str, r#gen: u64, batch: Vec<Said>, closed: bool) -> Out {
    let t0 = std::time::Instant::now();
    let n = batch.len();
    let out = take_batch(m, key, r#gen, batch, closed);
    rush_draw::perf_note(|| format!("live batch n={n} us={}", t0.elapsed().as_micros()));
    out
}

fn take_batch(m: &mut Model, key: &str, r#gen: u64, batch: Vec<Said>, closed: bool) -> Out {
    let started = m.now;
    let Some(v) = [m.session.as_mut(), m.pane.as_mut()]
        .into_iter()
        .flatten()
        .chain(m.tiles.values_mut())
        .find(|v| v.key == key)
    else {
        return Out::Idle;
    };
    let core = m.kept.get::<Core>();
    let Some(c) = core.conns.get_mut(key).filter(|c| c.link_gen == r#gen) else {
        return Out::Idle;
    };
    let mut now = started;
    let mut errs = Vec::new();
    let mut replies = Vec::new();
    let mut counted = false;
    let mut replayed = false;
    if c.keep {
        // For the whole transcript being read to take in too.
        c.since.extend(batch.iter().cloned());
    }
    {
        // Behind the transcript's end shown early, or the view's own.
        let sess = c.shadow.as_mut().unwrap_or(&mut v.sess);
        for s in batch {
            match s {
                // A model switched mid-session comes only as the host's info:
                // the agent's init said the one it started on.
                Said::Info(i) => {
                    let mut model = c.base.info.model.clone();
                    apply_said(sess, Said::Info(i.clone()), &mut now, &mut model);
                    c.base.info = i;
                    replayed = true; // the info that ends the replay
                }
                Said::Error(e) => errs.push(e),
                Said::Reply { id, body } => replies.push((id, body)),
                Said::Context(u) => {
                    c.base.context = Some(u);
                    counted = true;
                }
                s => apply_said(sess, s, &mut now, &mut String::new()),
            }
        }
    }
    if c.shadow.is_some()
        && (replayed
            || closed
            || c.shadow_until
                .is_some_and(|t| std::time::Instant::now() >= t))
        && let Some(sh) = c.shadow.take()
    {
        // The replay's in: the host's conversation takes the early end's
        // place, where it was scrolled to staying put.
        c.shadow_until = None;
        let info = sh.info.clone();
        v.take_whole(sh);
        v.sess.info = info;
    }
    // Still on its way, the view says so: nothing yet isn't nothing said.
    v.read |= !c.coming;
    let sess = c.shadow.as_ref().unwrap_or(&v.sess);
    c.out.settle(sess, c.info.queue.len(), started);
    if counted && let Some(u) = &c.context {
        // What it carries and has never used, as the count stands now
        // (Unused: worked out once a count, not each frame).
        c.unused = Some(super::unused::unused(sess, u));
    }
    let asleep = closed && c.info.sleeping;
    if closed {
        c.link = None;
        c.sleeping = asleep;
        let s = crate::sess::state(m);
        if s.linked == key {
            s.linked.clear();
        }
    }
    if !errs.is_empty() {
        let shown = showing(m).as_deref() == Some(key);
        let name = agent(m, key).map_or("a session".to_string(), |a| a.display_name.clone());
        for e in errs {
            if shown {
                m.fail(&e); // the session on screen: its error is yours to see now
            } else {
                // A split pane's session: news, as it isn't the one you're on.
                m.news(&format!("{name} reported an error: {e}"), "");
            }
        }
    }
    if closed && !asleep {
        resolve_close(m, key);
    }
    // Each answer to whoever asked; another rush's isn't ours (onReply).
    for (id, body) in replies {
        if let Some(done) = conn(m, key).asks.remove(&id) {
            done(m, body);
        }
    }
    // Started for a command: it runs now its host has said what it is.
    if replayed
        && !closed
        && let Some(then) = conn(m, key).on_up.take()
    {
        then.run(m, key);
    }
    rush_ui_cmdbar::awaycmd::back_from_away(m, key);
    Out::Draw
}

/// What the conversation keeps of the host's info: how it began, for
/// the card it opens on (convo/model.go:483 s.Info = ev.Info).
pub fn take_info(to: &mut rush_convo::Info, info: &super::host::Info) {
    let i = &*info.began;
    to.id.clone_from(&i.id);
    to.kind.clone_from(&i.kind);
    to.effort.clone_from(&i.effort);
    to.permission_mode.clone_from(&info.permission_mode);
    to.started_at = i.started_at;
    to.started_by.clone_from(&i.started_by);
    to.spawned_by.clone_from(&i.spawned_by);
    to.started_from.clone_from(&i.started_from);
    if !i.temp_dir.is_empty() {
        to.temp_dir.clone_from(&i.temp_dir);
    }
    if !i.cwd.is_empty() {
        to.cwd.clone_from(&i.cwd);
    }
    if !info.model.is_empty() {
        to.model.clone_from(&info.model);
    }
}

/// The connection closed with no word of sleep: the info may have lost
/// the race with the end of the socket, so the host's info on disk says
/// (resolveHostClose). Asleep, the conversation stays as it is (parkHost);
/// else the session is read from disk again, as any other is.
fn resolve_close(m: &mut Model, key: &str) {
    let Some(a) = agent(m, key).cloned() else {
        return;
    };
    let h = hosts(m);
    conn(m, key).waking = true; // the box keeps what's typed till it's known
    let key = key.to_string();
    m.later(
        move || {
            let asleep = h.sleeping(&a);
            // Still answering: it let this client go (one too far behind,
            // in a flood, is let go to reconnect and be replayed), not
            // stopped.
            let answers = !asleep && h.dial(&a).map(|l| l.close()).is_ok();
            (asleep, answers)
        },
        move |m, (asleep, answers)| {
            let c = conn(m, &key);
            c.waking = false;
            if asleep {
                c.sleeping = true;
                return Out::Idle;
            }
            // dropHost: let go; one still answering is dialled again (Go's
            // syncHost dials once m.host is nil), else the session is read
            // as a stopped one until another process runs it.
            let pid = c.dialed_pid;
            drop_link(m, &key);
            if !answers {
                conn(m, &key).dialed_pid = pid;
            }
            // A tile's kept Session whose host has gone: the tile is drawn
            // as the Wall draws one again (onHostLines' closed tile).
            if showing(m).as_deref() != Some(key.as_str()) && m.tiles.remove(&key).is_some() {
                return Out::Draw;
            }
            // dropHost: read as any other session is, from its transcript.
            if m.pane.as_ref().is_some_and(|v| v.key == key) && open_key(m).is_none() {
                m.pane = None; // read again as the list now has it
                return Out::Draw;
            }
            if open_key(m).as_deref() == Some(key.as_str())
                && let Some(i) = m.agents.iter().position(|a| a.key == key)
            {
                let pos = m.session.as_ref().map(|v| v.pos);
                m.open(i);
                if let (Some(v), Some(p)) = (m.session.as_mut(), pos) {
                    v.pos = p;
                }
                sync(m);
            }
            Out::Draw
        },
    );
}

/// A host woken, and what its conversation held before its replay, read
/// in the wake's worker as a dial reads it (sync).
pub type Woken = (Arc<dyn Link>, Option<(Pre, Session)>);

/// link, a's host just woken, with what came before its replay: read
/// once it's reached, off the UI thread. Reads the disk.
pub fn read_woken(reg: &Registry, a: &rush_core::agent::Agent, link: Arc<dyn Link>) -> Woken {
    let mut pre = read_pre(reg, a, rush_core::time::now());
    let sess = pre.tail();
    (link, Some((pre, sess)))
}

/// A sleeping host being woken: the transcript the view of session key
/// follows is let go now, so the message sent can't come from it as well
/// as from the woken host's replay, which goes on after what's shown.
pub fn hold(m: &mut Model, key: &str) {
    if let Some(v) = view_of(m, key) {
        v.tail = None; // its worker stops with its handle
    }
}

/// The conversation on screen for session key stays there when its host
/// is next reached, the host's own put together behind it until its
/// replay is in (opened_with's shadow): for a host started again or woken
/// while the view shows what it said before.
pub fn keep_shown(m: &mut Model, key: &str) {
    let shown = view_of(m, key).is_some_and(|v| !v.sess.turns.is_empty());
    conn(m, key).early = shown;
}

/// What a message to a sleeping host does once it's tried to wake it
/// (reconnectSleeping's result): connected, the link is the session's
/// from now on and what was sent went over it, the conversation on screen
/// kept; not, what was sent is put back in the box when it's empty.
pub fn woke(m: &mut Model, key: &str, r: Result<Woken, String>, text: String) -> Out {
    conn(m, key).waking = false;
    match r {
        Ok((link, pre)) => {
            if open_key(m).as_deref() != Some(key) {
                link.close(); // the Session moved on while it woke
                return Out::Idle;
            }
            if let Some(a) = agent(m, key) {
                conn(m, key).dialed_pid = rush_ui_base::heads::host_pid(a);
            }
            // Woken from a sleep (parkHost, or read asleep from disk): what's
            // on screen is all of it up to the sleep, and the woken host
            // replays only what came since (carryHostView). A host that let
            // this rush go and runs on replays all it has: what's on screen
            // stays while that, after what came before its replay, is put
            // together behind it. Never a blank pane.
            let carry = conn(m, key).sleeping;
            if !carry {
                keep_shown(m, key);
            }
            open_link(m, key, Ok(link), pre, carry)
        }
        Err(e) => {
            let c = conn(m, key);
            c.out.failed();
            if c.input.is_empty() {
                c.input.insert_str(&text);
            }
            m.fail(&e);
            Out::Draw
        }
    }
}
