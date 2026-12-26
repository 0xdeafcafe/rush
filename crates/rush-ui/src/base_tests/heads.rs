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
        "studio's own agents and keys",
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
    for said in ["ON STUDIO", "not connected", "○ studio offline"] {
        assert!(has(&f, said), "{said}:\n{}", f.join("\n"));
    }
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

/// Each row says its machine once: a tag among all of them, nothing where
/// the rule says it already, and never "@studio" after its name too.
#[test]
fn a_row_says_its_machine_once() {
    let mut m = two();
    m.agents[1].display_name = "nightly backup check @studio".into();
    m.rebuild();
    let y = m.top_h();
    let rows = |m: &mut Model| screen(m)[y..].join("\n");
    let f = rows(&mut m);
    assert!(
        f.contains("nightly backup check") && !f.contains("@studio"),
        "{f}"
    );
    assert!(f.contains(" studio "), "the tag:\n{f}");
    m.pick_head(Pick::Head("studio".into()));
    let f = rows(&mut m);
    let list = &f[..f.find('╭').expect("the box")];
    assert!(!list.contains("studio"), "said by the rule:\n{list}");
}

/// Harnesses, models and keys on screen are always this machine's: no
/// switch there, and with another picked, whose they are is said.
#[test]
fn settings_are_this_machines() {
    use crate::frame::places::PlaceId;
    let mut m = two();
    let y = m.top_h() - 1;
    m.set_place(PlaceId::Harnesses);
    assert!(!screen(&mut m)[y].contains("studio"));
    m.pick_head(Pick::Head("studio".into()));
    let l = screen(&mut m)[y].clone();
    assert!(
        l.contains("this is macbook's") && !l.contains("ON STUDIO"),
        "{l}"
    );
}

/// ⌥e goes round the machines, and with no room for the switch its one
/// word does the same.
#[test]
fn every_machine_is_a_key_or_a_click_away() {
    let mut m = two();
    let next = |m: &mut Model| {
        m.press("alt+e");
        m.kept::<Heads>().pick.clone()
    };
    let studio = Pick::Head("studio".into());
    assert_eq!(next(&mut m), Pick::Here);
    assert_eq!(next(&mut m), studio);
    assert_eq!(next(&mut m), Pick::All);
    m.w = 24;
    let l = screen(&mut m)[m.top_h() - 1].clone();
    assert!(l.contains("All ▾"), "{l}");
    assert_eq!(click(&mut m, "All"), Out::Draw);
    assert_eq!(m.kept::<Heads>().pick, Pick::Here);
}

fn with_studio() -> Model {
    use rush_ui_base::heads::{ThereAgent, ThereChoices, ThereDefaults, ThereModel};
    let mut m = two();
    m.pick_head(Pick::Head("studio".into()));
    let s = m.kept::<Heads>().start("studio");
    s.agents = vec![
        ThereAgent {
            kind: "claude".into(),
            name: "Claude Code".into(),
            default: true,
        },
        ThereAgent {
            kind: "codex".into(),
            name: "Codex".into(),
            default: false,
        },
    ];
    s.choices.insert(
        "claude".into(),
        ThereChoices {
            models: vec![
                ThereModel {
                    id: "opus".into(),
                    name: "Opus".into(),
                    ..ThereModel::default()
                },
                ThereModel {
                    id: "haiku".into(),
                    name: "Haiku".into(),
                    ..ThereModel::default()
                },
            ],
            efforts: vec!["low".into(), "high".into()],
            defaults: ThereDefaults {
                model: "opus".into(),
                effort: String::new(),
            },
        },
    );
    m
}

/// With another machine picked, what picks a model is about that one's:
/// the box says it, and its sheet has its folders, harnesses and models.
#[test]
fn the_next_agent_there_is_picked_from_what_it_has() {
    let mut m = with_studio();
    let f = screen(&mut m);
    assert!(has(&f, "Claude Code · Opus ▾"), "{}", f.join("\n"));
    m.press("shift+tab");
    let f = screen(&mut m);
    for said in [
        "New session on studio",
        "/srv/backups",
        "Claude Code",
        "Opus",
    ] {
        assert!(has(&f, said), "{said}:\n{}", f.join("\n"));
    }
    m.press("right"); // the model after
    m.press("esc");
    let f = screen(&mut m);
    assert!(has(&f, "Claude Code · Haiku ▾"), "{}", f.join("\n"));
    m.command("#with codex/gpt-9 ");
    let s = m.kept::<Heads>().start("studio").clone();
    assert_eq!((&s.agent[..], &s.model[..]), ("codex", "gpt-9"));
}

#[test]
fn new_there_is_read_against_what_it_has() {
    use rush_ui_cmdbar::headsheet::parse_new;
    let mut m = with_studio();
    let mut s = m.kept::<Heads>().start("studio").clone();
    for kind in ["acme-pi", "acme-claude", "zed-other"] {
        s.agents.push(rush_ui_base::heads::ThereAgent {
            kind: kind.into(),
            name: kind.into(),
            default: false,
        });
    }
    for (arg, agent, model, effort, task) in [
        ("fix the tests", "", "", "", "fix the tests"),
        ("codex fix it", "codex", "", "", "fix it"),
        (
            "claude-code haiku high fix it",
            "claude",
            "haiku",
            "high",
            "fix it",
        ),
        ("claude/new-one fix it", "claude", "new-one", "", "fix it"),
        ("haiku", "", "haiku", "", ""),
        (
            "acme/acme-large say hello",
            "acme-claude",
            "acme-large",
            "",
            "say hello",
        ),
        ("Anthropic/opus hi", "claude", "opus", "", "hi"),
        ("openai/gpt-9 hi", "codex", "gpt-9", "", "hi"),
        ("zed/z1 hi", "zed-other", "z1", "", "hi"),
        // Neither is one: a path and a word are the task's.
        ("src/main.rs is broken", "", "", "", "src/main.rs is broken"),
        ("acme/ is a folder", "", "", "", "acme/ is a folder"),
    ] {
        let (h, t) = parse_new(&s, arg);
        assert_eq!(
            (&h.agent[..], &h.model[..], &h.effort[..], &t[..]),
            (agent, model, effort, task),
            "{arg}"
        );
    }
}

/// The folder a task is for doesn't move while it's being typed.
#[test]
fn the_folder_stays_while_typing() {
    let mut m = with_studio();
    screen(&mut m);
    m.press("f");
    let mut b = agent("c", "another", "studio", "/x/remote-cwd/studio/srv/web");
    b.job.updated_at = NOW;
    m.agents.push(b);
    m.roots.push(String::new());
    m.rebuild();
    m.sel.clear();
    screen(&mut m);
    assert_eq!(m.head_dir("studio"), "/srv/backups");
}
