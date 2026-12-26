//! The machines the screen is for (rush-ui-base heads.rs): which the list
//! shows, and that a head picked is said wherever something would happen
//! on it.

use rush_core::agent::{Agent, State};
use rush_core::text::Line;
use rush_draw::{Button, KeyMods, MouseKind};

use crate::frame::{Mouse, Out};
use crate::model::Model;
use rush_ui_base::heads::{Head, Heads, Pick, head_tint};

const NOW: i64 = 1_793_190_896_789;

fn agent(id: &str, name: &str, peer: &str, cwd: &str) -> Agent {
    let mut a = Agent {
        key: format!("default/{id}"),
        display_name: name.into(),
        repo: cwd.into(),
        branch: "main".into(),
        pid: 7,
        interactive: true,
        peer: peer.into(),
        ..Agent::default()
    };
    a.job.id = id.into();
    a.job.state = State::Working;
    a.job.cwd = cwd.into();
    a.job.updated_at = NOW - 60_000;
    a
}

fn two() -> Model {
    let mut m = crate::new_model("0.1.0");
    (m.clock, m.now, m.w, m.h) = (Some(NOW), NOW, 120, 36);
    m.agents = vec![
        agent("a", "tidy the docs", "", "/src/docs"),
        agent(
            "b",
            "nightly backup check",
            "studio",
            "/x/remote-cwd/studio/srv/backups/.claude/worktrees/1f",
        ),
    ];
    m.roots = m.agents.iter().map(|a| a.repo.clone()).collect();
    let h = m.kept::<Heads>();
    h.here = "macbook".into();
    h.heads = vec![Head {
        name: "studio".into(),
        up: true,
    }];
    m.rebuild();
    m
}

fn screen(m: &mut Model) -> Vec<String> {
    m.frame().iter().map(Line::plain).collect()
}

fn has(f: &[String], s: &str) -> bool {
    f.iter().any(|l| l.contains(s))
}

fn click(m: &mut Model, on: &str) -> Out {
    let y = m.top_h() - 1;
    let l = &screen(m)[y];
    let at = l.find(on).unwrap_or_else(|| panic!("no {on:?} in {l}"));
    let x = rush_core::text::width(&l[..at]) as u16;
    m.mouse_event(&Mouse {
        kind: MouseKind::Down(Button::Left),
        x,
        y: y as u16,
        mods: KeyMods::NONE,
    })
}

#[test]
fn a_head_picked_is_said_everywhere() {
    let mut m = two();
    let f = screen(&mut m);
    assert!(has(&f, "tidy the docs") && has(&f, "nightly backup check"));
    assert!(!has(&f, "ON STUDIO"), "all of them is no one machine");

    assert_eq!(click(&mut m, "studio"), Out::Draw);
    let f = screen(&mut m);
    assert!(!has(&f, "tidy the docs") && has(&f, "nightly backup check"));
    for said in [
        "ON STUDIO",
        "not on this machine",
        "new agent on  studio  in /srv/backups",
        "describe a task for studio",
    ] {
        assert!(has(&f, said), "{said}:\n{}", f.join("\n"));
    }
    // The box's edge is the head's colour, not rush's own.
    let rows = m.frame();
    let edge = rows
        .iter()
        .rev()
        .find(|l| l.plain().starts_with('╰'))
        .unwrap();
    assert_eq!(edge.spans[0].style.fg, head_tint("studio"));

    assert_eq!(click(&mut m, "macbook"), Out::Draw);
    let f = screen(&mut m);
    assert!(has(&f, "tidy the docs") && !has(&f, "nightly backup check"));
    assert!(!has(&f, "ON STUDIO") && has(&f, "new agent in"));
}

#[test]
fn one_not_connected_says_so() {
    let mut m = two();
    m.kept::<Heads>().heads[0].up = false;
    m.pick_head(Pick::Head("studio".into()));
    let f = screen(&mut m);
    assert!(
        has(&f, "ON STUDIO") && has(&f, "not connected"),
        "{}",
        f.join("\n")
    );
}

/// With no other machine there's no switch, and nothing looks different.
#[test]
fn alone_the_rule_is_a_rule() {
    let mut m = two();
    m.kept::<Heads>().heads.clear();
    let y = m.top_h() - 1;
    assert_eq!(screen(&mut m)[y], "─".repeat(120));
}

/// A stopped agent on another machine has nothing on this disk: its
/// conversation is asked of that machine, and its folder is the one it has
/// there.
#[test]
fn a_heads_stopped_agent_is_read_there() {
    use rush_ui_base::heads::host_pid;
    use rush_ui_base::session::Source;
    let mut m = two();
    m.agents[1].rush = true;
    m.agents[1].pid = 0;
    m.agents[1].job.state = State::Stopped;
    assert_ne!(host_pid(&m.agents[1]), 0);
    let v = m.read_view(1, false).expect("a view of it");
    assert!(matches!(v.source, Source::Hosted));
    assert_eq!(
        rush_ui_base::frame::location::folder(&m.agents[1], "", None, 60),
        "1f"
    );
    // One here that stopped is still read from its files.
    m.agents[0].pid = 0;
    assert_eq!(host_pid(&m.agents[0]), 0);
    m.agents[1].repo.clear();
    let l = rush_ui_base::frame::location::summary(&m.agents[1], "");
    assert_eq!(l, "/srv/backups/.claude/worktrees/1f");
}
