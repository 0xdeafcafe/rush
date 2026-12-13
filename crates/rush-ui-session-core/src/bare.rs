//! A bare hosted view's rows over its conversation (`rush open <id>
//! --bare`, Rust-only): for a small pane in another app, which wants
//! rush for its agents and little else. A strip names the session and
//! how it stands, and counts the agents it started; under it those
//! agents a row each: what each was asked and how it stands, the one open
//! marked. Folded (as it opens) the rows that matter now come first
//! (waiting on you, then working) and only a few show; ctrl+6 shows them
//! all as a tree, and folds them again. A click on a row opens that run
//! on the conversation's page (openrun.rs), as alt+up/down does, where
//! its box answers it; a click on the open one closes it. Each agent's
//! questions are cards in the session, as in any view (cards_host.rs).
//!
//! Its own chrome is plain ASCII and the block elements (U+2580-U+259F):
//! the apps that embed it may lack emoji and symbol fonts.

use rush_convo::Subagent;
use rush_core::text::{Color, Line};
use rush_core::time::Ms;
use rush_draw::{Button, MouseKind};
use rush_fleet::Predicates;

use super::subname::sub_task;
use super::subview::runs_of;
use crate::frame::{Mouse, Out};
use crate::model::Model;
use crate::spawns::SPAWN_PREFIX;
use crate::style::*;

/// What a bare view keeps between frames.
#[derive(Default)]
pub struct Bare {
    /// Every agent shows, as a tree, not only those that matter now.
    pub all: bool,
    /// What each row over the conversation opens, by screen row as last
    /// drawn: a run's id, MORE for the row that unfolds them, "" for
    /// none (the strip).
    rows: Vec<String>,
    /// ctrl+6 would change what shows: there are more agents than show,
    /// or every one is shown.
    folds: bool,
}

/// The row that says how many more there are: a click unfolds them.
const MORE: &str = "\u{0}more";

/// How a run stands, as its row says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stand {
    /// It waits on you: a question or an approval.
    NeedsYou,
    Working,
    Done,
    Failed,
    Stopped,
}

impl Stand {
    /// Its word and colour.
    fn word(self) -> (&'static str, Color) {
        match self {
            Stand::NeedsYou => ("needs you", YELLOW),
            Stand::Working => ("working", ORANGE),
            Stand::Done => ("done", DIM),
            Stand::Failed => ("failed", RED),
            Stand::Stopped => ("stopped", DIM),
        }
    }

    /// Whether it matters now: it waits on you or works.
    fn matters(self) -> bool {
        matches!(self, Stand::NeedsYou | Stand::Working)
    }
}

/// One of the session's agents, as its row shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentRow {
    pub id: String,
    pub name: String,
    /// 0 for one the session started, more for one a run started.
    pub depth: usize,
    pub stand: Stand,
    pub born: Ms,
}

/// How a run that no longer works ended, from the word its host or task
/// gave ("" for done).
fn ended(word: &str) -> Stand {
    let w = word.to_ascii_lowercase();
    if w.contains("fail") || w.contains("error") {
        Stand::Failed
    } else if w.contains("stop") || w.contains("kill") || w.contains("cancel") {
        Stand::Stopped
    } else {
        Stand::Done
    }
}

/// The agents session key started, in the order its runs are kept: those
/// listed beside its transcript, the agents rush hosted for it, then
/// those only a task says (Runs::subs).
pub fn agents(m: &Model, key: &str) -> Vec<AgentRow> {
    let Some(v) = m.session.as_ref().filter(|v| v.key == key) else {
        return Vec::new();
    };
    let Some(r) = runs_of(m, key) else {
        return Vec::new();
    };
    let s = &v.sess;
    let jobs = s.subagent_jobs();
    r.subs
        .iter()
        .map(|sa: &Subagent| {
            let (word, live) = r.state(s, sa, &jobs, m.now);
            let spawn = sa
                .id
                .strip_prefix(SPAWN_PREFIX)
                .and_then(|step| r.spawns.get(step));
            let asks = spawn.is_some_and(|x| !x.needs.is_empty() || !x.asking.is_empty());
            let waits = live && r.stats.get(&sa.id).is_some_and(|st| st.waiting);
            let stand = if asks || waits {
                Stand::NeedsYou
            } else if live {
                Stand::Working
            } else {
                ended(&word)
            };
            let name = spawn
                .map(|x| x.title.clone())
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| sub_task(sa));
            AgentRow {
                id: sa.id.clone(),
                name: one_line(&name),
                depth: (sa.depth.max(1) - 1) as usize,
                stand,
                born: sa.born,
            }
        })
        .collect()
}

/// The rows to show of agents, at most cap: folded, those that matter
/// first (waiting on you, then working), then the newest; all, as the
/// tree they're kept in. Their indices, and how many are left out: from
/// a cap of two, a row of the cap is kept to say how many.
pub fn pick(agents: &[AgentRow], cap: usize, all: bool) -> (Vec<usize>, usize) {
    let mut order: Vec<usize> = (0..agents.len()).collect();
    if !all {
        let rank = |s: Stand| match s {
            Stand::NeedsYou => 0,
            Stand::Working => 1,
            _ => 2,
        };
        // Newest first within each rank: the latest started is kept last.
        order.reverse();
        order.sort_by_key(|&i| rank(agents[i].stand));
    }
    if order.len() <= cap {
        return (order, 0);
    }
    // The last row says how many more there are; with one row the strip's
    // count says it.
    let keep = if cap >= 2 { cap - 1 } else { cap };
    let left = order.len() - keep;
    order.truncate(keep);
    (order, left)
}

/// How many agent rows show on a screen h tall: a few folded, so the
/// conversation keeps the most of a small pane; up to half of it with
/// every one shown.
pub fn cap(h: usize, all: bool) -> usize {
    let folded = match h {
        0..12 => 1,
        12..20 => 2,
        _ => 3,
    };
    if all { (h / 2).max(folded) } else { folded }
}

/// l cut or padded to exactly w cells, with nothing added where it's cut
/// (fit's … isn't in every font the view is embedded with).
fn cut(l: Line, w: usize) -> Line {
    if l.width() > w {
        rush_draw::truncate_line(&l, w, "")
    } else {
        pad(l, w)
    }
}

/// left and right on one row w wide, apart; left alone, cut, when they
/// don't both fit (paint's spread, without its …).
fn apart(left: Line, right: Line, w: usize) -> Line {
    let gap = w as isize - left.width() as isize - right.width() as isize;
    if gap < 1 {
        return cut(left, w);
    }
    let mut out = left;
    out.spans.push(plain(blanks(gap as usize)));
    join(&mut out, right);
    cut(out, w)
}

/// s cut to w cells, "..." saying it was.
fn cut_str(s: &str, w: usize) -> String {
    rush_draw::truncate(s, w, "...").into_owned()
}

/// The open session's state as the strip says it, as the Session's
/// header would (session.rs header): needs you, stopped mid-turn,
/// working and for how long, idle, stopped.
fn state(m: &Model) -> (String, Color) {
    let Some(v) = m.session.as_ref() else {
        return ("opening".into(), DIM);
    };
    let Some(a) = m.agents.iter().find(|a| a.key == v.key) else {
        return ("gone".into(), DIM);
    };
    if a.needs_you() && !a.at_work {
        ("needs you".into(), YELLOW)
    } else if a.halted() {
        ("stopped mid-turn".into(), RED)
    } else if a.job.live() {
        let mut s = String::from("working");
        if let Some(t) = v.sess.live()
            && !t.left_open(m.now, v.o.between_turns)
            && t.start > 0
            && m.now > t.start
        {
            s.push(' ');
            s.push_str(&dur(m.now - t.start));
        }
        (s, ORANGE)
    } else if a.pid != 0 {
        ("idle".into(), DIM)
    } else {
        ("stopped".into(), DIM)
    }
}

/// The strip, w wide: the session's name and how it stands, and on the
/// right how many agents it started and how many of them work or wait
/// on you.
fn strip(m: &Model, rows: &[AgentRow], w: usize) -> Line {
    let name = m
        .session
        .as_ref()
        .and_then(|v| m.agents.iter().find(|a| a.key == v.key))
        .or_else(|| m.agents.first())
        .map(|a| one_line(&a.display_name))
        .filter(|n| !n.is_empty())
        .or_else(|| m.ext.calls.hosted_id()(m).map(str::to_string))
        .unwrap_or_default();
    let (said, colour) = state(m);
    let mut right = Line::new();
    if !rows.is_empty() {
        let n = rows.len();
        let working = rows.iter().filter(|r| r.stand == Stand::Working).count();
        let waiting = rows.iter().filter(|r| r.stand == Stand::NeedsYou).count();
        if waiting > 0 {
            right.spans.push(spb(format!("{waiting} need you"), YELLOW));
            right.spans.push(plain("  "));
        }
        if working > 0 {
            right.spans.push(sp(format!("{working} working"), ORANGE));
            right.spans.push(plain("  "));
        }
        let word = if n == 1 { "agent" } else { "agents" };
        right.spans.push(sp(format!("{n} {word} "), DIM));
    }
    // The name gives way first, down to a few cells; then the counts go.
    let room = w.saturating_sub(right.width() + width_of(&said) + 4);
    let room = if room < 8 {
        right = Line::new();
        w.saturating_sub(width_of(&said) + 4)
    } else {
        room
    };
    let left = line([
        plain(" "),
        spb(cut_str(&name, room.max(4)), BRIGHT),
        plain("  "),
        sp(said, colour),
    ]);
    on_ground(apart(left, right, w), w, CHROME_BG)
}

fn width_of(s: &str) -> usize {
    rush_core::text::width(s)
}

/// Agent row r, w wide: a mark when it's the one open, how it stands as
/// a sign, what it was asked (indented under the run that started it
/// when shown as a tree), and how it stands in a word on the right.
fn agent_line(m: &Model, r: &AgentRow, open: bool, tree: bool, w: usize) -> Line {
    let (word, colour) = r.stand.word();
    let sign = match r.stand {
        Stand::NeedsYou => spb("!", YELLOW),
        // The block elements' quarters going round, while it works.
        Stand::Working => sp(["▖", "▘", "▝", "▗"][m.tick % 4], ORANGE),
        Stand::Failed => spb("x", RED),
        Stand::Stopped => sp("-", DIM),
        Stand::Done => plain(" "),
    };
    let mut said = word.to_string();
    if r.stand == Stand::Working && r.born > 0 && m.now > r.born {
        said.push(' ');
        said.push_str(&dur(m.now - r.born));
    }
    let indent = if tree {
        "  ".repeat(r.depth.min(4))
    } else {
        String::new()
    };
    let lead = if open { sp("▌", SUB) } else { plain(" ") };
    let ink = if open {
        BRIGHT
    } else if r.stand.matters() {
        TEXT
    } else {
        DIM
    };
    let room = w.saturating_sub(4 + indent.len() + width_of(&said) + 2);
    let left = line([
        lead,
        sign,
        plain(" "),
        plain(indent),
        sp(cut_str(&r.name, room.max(4)), ink),
    ]);
    let right = line([sp(said, colour), plain(" ")]);
    apart(left, right, w)
}

/// The rows over a bare view's conversation, w wide on a screen h tall:
/// the strip, then the session's agents (Calls bare_top).
pub fn top(m: &mut Model, w: usize, h: usize) -> Vec<Line> {
    let key = m.session.as_ref().map(|v| v.key.clone());
    let rows = key.as_deref().map(|k| agents(m, k)).unwrap_or_default();
    let all = m.kept.peek::<Bare>().is_some_and(|b| b.all);
    let open = key
        .as_deref()
        .and_then(|k| super::openrun::open_id(m, k))
        .unwrap_or_default();
    let mut out = vec![strip(m, &rows, w)];
    let mut ids = vec![String::new()];
    let (shown, left) = pick(&rows, cap(h, all), all);
    for &i in &shown {
        let r = &rows[i];
        out.push(agent_line(m, r, r.id == open, all, w));
        ids.push(r.id.clone());
    }
    if left > 0 && shown.len() < cap(h, all) {
        let what = if all { "" } else { "  ctrl+6 shows all" };
        out.push(cut(
            line([
                plain("   "),
                sp(format!("+{left} more"), DIM),
                sp(what, FAINT),
            ]),
            w,
        ));
        ids.push(MORE.into());
    }
    let b = m.kept::<Bare>();
    b.rows = ids;
    b.folds = left > 0 || (all && rows.len() > cap(h, false));
    out
}

/// ctrl+6 in a bare view: every agent shown, or only those that matter
/// now.
pub fn toggle(m: &mut Model) -> Out {
    let b = m.kept::<Bare>();
    b.all = !b.all;
    Out::Draw
}

/// What ctrl+6 does now, for the row of keys: None when it would change
/// nothing.
pub fn toggle_word(m: &Model) -> Option<&'static str> {
    let b = m.kept.peek::<Bare>()?;
    b.folds
        .then_some(if b.all { "fewer agents" } else { "all agents" })
}

/// The pointer over a bare view's strip and agents: a click on an agent
/// opens its run (or closes it, when it's the one open), one on the row
/// of how many more unfolds them; nothing else there is anything's, the
/// Session's header least of all, which isn't drawn.
pub fn mouse(m: &mut Model, e: &Mouse) -> Out {
    if !m.ext.calls.hosted_bare.is_some_and(|f| f(m)) || m.on_place() {
        return Out::Pass;
    }
    if m.confirm.is_some() || m.sheet.is_some() {
        return Out::Pass;
    }
    let y = e.y as usize;
    let Some(rows) = m.kept.peek::<Bare>().map(|b| &b.rows) else {
        return Out::Pass;
    };
    if y >= rows.len() {
        return Out::Pass;
    }
    if e.kind != MouseKind::Down(Button::Left) {
        return Out::Idle;
    }
    let id = rows[y].clone();
    if id == MORE {
        return toggle(m);
    }
    let Some(key) = super::open_key(m) else {
        return Out::Idle;
    };
    if id.is_empty() {
        return Out::Idle;
    }
    if super::openrun::open_id(m, &key).as_deref() == Some(id.as_str()) {
        super::subview::go_back(m, &key);
    } else {
        let from = m
            .session
            .as_ref()
            .map(|v| v.sel.clone())
            .unwrap_or_default();
        super::subview::pick_from(m, &key, &id, &from);
    }
    Out::Draw
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, depth: usize, stand: Stand) -> AgentRow {
        AgentRow {
            id: id.into(),
            name: format!("task {id}"),
            depth,
            stand,
            born: 0,
        }
    }

    /// Folded, those waiting on you and working come first, the newest
    /// next; all, the tree as kept. Past the cap the last row is how
    /// many more.
    #[test]
    fn it_picks_what_matters_first() {
        let rows = vec![
            row("a", 0, Stand::Done),
            row("b", 0, Stand::Working),
            row("c", 1, Stand::Done),
            row("d", 0, Stand::NeedsYou),
            row("e", 0, Stand::Failed),
        ];
        let ids = |(ix, left): (Vec<usize>, usize)| {
            (
                ix.iter().map(|&i| rows[i].id.as_str()).collect::<Vec<_>>(),
                left,
            )
        };
        assert_eq!(ids(pick(&rows, 3, false)), (vec!["d", "b"], 3));
        assert_eq!(
            ids(pick(&rows, 5, false)),
            (vec!["d", "b", "e", "c", "a"], 0)
        );
        assert_eq!(
            ids(pick(&rows, 9, true)),
            (vec!["a", "b", "c", "d", "e"], 0)
        );
        assert_eq!(ids(pick(&rows, 4, true)), (vec!["a", "b", "c"], 2));
        assert_eq!(ids(pick(&rows, 1, false)), (vec!["d"], 4));
        assert_eq!(ids(pick(&[], 3, false)), (vec![], 0));
    }

    /// A small pane keeps its rows for the conversation: one or two agent
    /// rows folded, half the screen at most with all shown.
    #[test]
    fn a_small_pane_shows_few() {
        for (h, all, want) in [
            (10, false, 1),
            (14, false, 2),
            (30, false, 3),
            (14, true, 7),
            (10, true, 5),
            (40, true, 20),
        ] {
            assert_eq!(cap(h, all), want, "{h} {all}");
        }
    }

    /// How a run ended, from its host's or task's word.
    #[test]
    fn it_reads_how_a_run_ended() {
        for (w, want) in [
            ("", Stand::Done),
            ("completed", Stand::Done),
            ("failed", Stand::Failed),
            ("error", Stand::Failed),
            ("stopped", Stand::Stopped),
            ("killed", Stand::Stopped),
        ] {
            assert_eq!(ended(w), want, "{w:?}");
        }
    }
}
