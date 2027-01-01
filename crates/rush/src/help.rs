//! `--help` and `-h` after any of rush's commands: that command's usage is
//! printed and nothing is run, whatever else was given. Most commands take
//! their arguments by hand, and some take none, so one that looked for the
//! flag itself would be one that could forget to. Rust-only.

/// What answers for a command asked how it's used.
enum Usage {
    /// Its lines in rush's own usage are all there is to say.
    Lines,
    /// Words of its own.
    Words(&'static str),
    /// Words of its own, put together.
    Made(fn() -> String),
}

use Usage::{Lines, Made, Words};

/// Every command rush has, by each name it answers to, with its usage.
/// Those "run by rush" are in no list a person reads.
const COMMANDS: &[(&[&str], Usage)] = &[
    (&["on"], Lines),
    (&["off"], Lines),
    (&["status"], Lines),
    (&["update"], Lines),
    (&["changelog"], Words(crate::install::CHANGELOG_USAGE)),
    (&["reload"], Lines),
    (&["menubar"], Lines),
    (&["open"], Lines),
    (&["--dump"], Lines),
    (&["plugin", "plugins"], Made(rush_plugin::cmd::usage)),
    (&["gate"], Words(rush_gate::GATE_USAGE)),
    (&["memory", "mem"], Words(rush_memory::USAGE)),
    (
        &[
            "feed",
            "twotter",
            "twatter",
            "twitter",
            "twattr",
            "community",
        ],
        Words(rush_room::FEED_USAGE),
    ),
    (&["watch"], Words(rush_watch::WATCH_USAGE)),
    (&["pr", "prs"], Made(rush_prdrive::help)),
    (
        &["remind", "reminders"],
        Words(rush_host::cli::REMIND_USAGE),
    ),
    (&["view", "views"], Words(rush_host::viewwords::VIEW_USAGE)),
    (
        &["contact-sheet"],
        Words(rush_bundled::contextguard::images::SHEET_USAGE),
    ),
    (&["session", "sessions"], Words(crate::session::USAGE)),
    (&["serve", "remote"], Words(crate::serve::REMOTE_USAGE)),
    (&["events"], Words(rush_events::EVENTS_USAGE)),
    (&["why"], Words(rush_events::WHY_USAGE)),
    (&["efficiency"], Words(rush_efficiency::report::USAGE)),
    (&["version", "--version"], Words("usage: rush version")),
    (
        &["attach"],
        Words("usage: rush attach <id>\n\na background session's own screen, in this terminal"),
    ),
    (
        &["push-later"],
        Words(
            "usage: rush push-later [git push's arguments]\n       rush push-later --now\n\nholds a git push until the branch has had no new one for a while; --now sends this branch's held push",
        ),
    ),
    (
        &["--render"],
        Words(
            "usage: rush --render WxH [keys…]\n\nprints the view as it looks after the keys, for debugging",
        ),
    ),
    (
        &["--soak"],
        Words(
            "usage: rush --soak [30s] [WxH]\n\nruns the view with no terminal for that long and prints what it cost, for debugging",
        ),
    ),
    (
        &["host"],
        Words("usage: rush host run <id>\n\nthe process a session lives in; run by rush"),
    ),
    (
        &["inbox"],
        Words("usage: rush inbox <dir>\n\na session's hook after each tool call; run by rush"),
    ),
    (
        &["mcp-tools"],
        Words(
            "usage: rush mcp-tools [--session <id>]\n\nrush's own tools over stdio, for a session's agent; run by rush",
        ),
    ),
    (
        &["plugind"],
        Words("usage: rush plugind\n\nthe process plugins run under; run by rush"),
    ),
    (
        &["statusline"],
        Words(
            "usage: rush statusline\n\nClaude Code's status line, from the session's JSON on stdin; run by Claude Code",
        ),
    ),
];

/// The commands whose arguments are another program's command line from the
/// first word on: a --help there is for that program.
const ANOTHERS: &[&str] = &["spawn", "pty-run"];

/// What to print in place of running args, when they ask how a command is
/// used: None when they don't, or when it's a plugin's command, which its
/// plugin's words answer (rush_plugin::cmd::plugin_cli).
pub fn asked(args: &[String], plugins: impl FnOnce(&str) -> bool) -> Option<String> {
    let name = args.first()?.as_str();
    if ANOTHERS.contains(&name) || !own(args).iter().any(|a| is_help(a)) {
        return None;
    }
    let text = match COMMANDS.iter().find(|(names, _)| names.contains(&name)) {
        Some((_, Lines)) => format!("usage:\n{}", lines_of(name)),
        Some((_, Words(w))) => w.to_string(),
        Some((_, Made(f))) => f(),
        None if plugins(name) => return None,
        // No command of rush's: what it has.
        None => format!("{}{}", crate::USAGE, rush_plugin::cmd::plugins_usage()),
    };
    Some(format!("{}\n", text.trim_end()))
}

fn is_help(a: &str) -> bool {
    matches!(a, "-h" | "--help")
}

/// The arguments that are the command's own: none after a `--`, nor those
/// of a program the gate is to run.
fn own(args: &[String]) -> &[String] {
    let args = args.split(|a| a == "--").next().unwrap_or_default();
    let of = |i: usize| args.get(i).map_or("", String::as_str);
    if of(0) != "gate" {
        return args;
    }
    match of(1) {
        "shim" => &args[..args.len().min(3).min(2 + usize::from(is_help(of(2))))],
        "run" => {
            let mut i = 2;
            while matches!(of(i), "--name" | "--dir") {
                i += 2;
            }
            &args[..args.len().min(i + 1)]
        }
        _ => args,
    }
}

/// The lines rush's usage has for name.
fn lines_of(name: &str) -> String {
    let mut out = String::new();
    let mut its = false;
    for l in crate::USAGE.lines() {
        if let Some(rest) = l.strip_prefix("  rush ") {
            its = rest.split_whitespace().next() == Some(name);
        }
        if its {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    /// Every command main.rs runs, by the names its match has.
    fn run_by_main() -> Vec<String> {
        let src = include_str!("main.rs");
        let from = src.find("\nfn run(").expect("run");
        let body = &src[from..];
        let body = &body[..body.find("\n}\n").expect("its end")];
        let mut out = Vec::new();
        for (i, _) in body.match_indices("Some(\"") {
            let arm = &body[i + 5..];
            let arm = &arm[..arm.find(')').expect("closed")];
            out.extend(
                arm.split('|')
                    .map(|n| n.trim().trim_matches('"').to_string()),
            );
        }
        assert!(out.len() > 40, "{out:?}");
        out
    }

    /// Each command rush has answers --help and -h with its usage, first
    /// or after other arguments, and is never run for it.
    #[test]
    fn every_command_says_how_its_used() {
        for name in run_by_main() {
            if matches!(name.as_str(), "--help" | "-h" | "help" | "--on" | "ssh") {
                continue;
            }
            if ANOTHERS.contains(&name.as_str()) {
                continue;
            }
            assert!(
                COMMANDS.iter().any(|(n, _)| n.contains(&name.as_str())),
                "rush {name} has no usage in help.rs"
            );
            for more in ["--help", "-h", "one --help", "one two -h --three"] {
                let got = asked(&args(&format!("{name} {more}")), |_| false)
                    .unwrap_or_else(|| panic!("rush {name} {more} runs it"));
                assert!(got.contains("rush"), "rush {name} {more}: {got:?}");
                assert!(got.lines().count() > 0 && got.len() > 10, "rush {name}");
            }
            assert_eq!(asked(&args(&name), |_| false), None, "rush {name}");
            assert_eq!(asked(&args(&format!("{name} one")), |_| false), None);
        }
    }

    /// A command told of only in rush's own usage has its lines there.
    #[test]
    fn a_commands_lines() {
        for (names, u) in COMMANDS {
            if matches!(u, Lines) {
                assert!(!lines_of(names[0]).is_empty(), "{names:?}");
            }
        }
        let got = asked(&args("reload --help"), |_| false).unwrap();
        assert!(
            got.starts_with("usage:\n  rush reload      reload every running rush view"),
            "{got}"
        );
        assert!(
            !got.contains("menubar") && !got.contains("changelog"),
            "{got}"
        );
        assert_eq!(got.lines().count(), 3, "{got}");
    }

    /// A --help in another program's command line is that program's.
    #[test]
    fn another_programs_help_is_its_own() {
        for (a, want) in [
            ("spawn claude --help", false),
            ("gate shim cargo --help", false),
            ("gate shim cargo test -h", false),
            ("gate run cargo --help", false),
            ("gate run --name n cargo -h", false),
            ("gate run --name n -- cargo -h", false),
            ("gate hold --ready f --pid 1 -- x --help", false),
            ("session send s1 -- --help", false),
            ("gate shim --help", true),
            ("gate run --help", true),
            ("gate run --name n --help", true),
            ("gate status --help", true),
            ("session stop s1 --help", true),
            ("session --on box stop s1 --help", true),
            ("remote remove box -h", true),
        ] {
            assert_eq!(asked(&args(a), |_| false).is_some(), want, "rush {a}");
        }
    }

    /// A name rush doesn't have says what rush has; a plugin's is left to
    /// the plugin's words.
    #[test]
    fn a_name_rush_doesnt_have() {
        let got = asked(&args("relaod --help"), |_| false).unwrap();
        assert!(
            got.starts_with(crate::USAGE.lines().next().unwrap()),
            "{got}"
        );
        assert_eq!(asked(&args("queue send --help"), |n| n == "queue"), None);
    }
}
