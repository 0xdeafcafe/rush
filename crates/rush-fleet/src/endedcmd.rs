//! What rush's log says of the processes it ends on its own: enough to name
//! the job and whose it was, once it's gone. An argument may hold a token
//! or a key in any shape, so no argument's value is ever kept: only the
//! program, an interpreter's script (a file that exists), the names of the
//! options and the folder the job works in. Rust-only.

use std::path::Path;

use rush_sys::proc::{self, Pid};
use serde_json::{Value, json};

/// How much of each line is kept, in characters.
const LONG: usize = 200;
/// How many processes of a tree are named.
const MOST: usize = 20;
/// The longest an option's name may be.
const OPTION: usize = 40;

const SHELLS: [&str; 6] = ["bash", "sh", "zsh", "dash", "ksh", "fish"];
/// The others that run a script, by name without a version.
const INTERPRETERS: [&str; 9] = [
    "python",
    "node",
    "deno",
    "bun",
    "ruby",
    "perl",
    "php",
    "lua",
    "osascript",
];

/// The job at root, for the log: its folder, and a line for each of its
/// processes, root first. Read before it's ended.
pub fn job(root: Pid) -> Value {
    let pids = proc::snapshot().descendants(root);
    let cmds: Vec<String> = pids
        .into_iter()
        .rev() // the deepest come first
        .take(MOST)
        .map(|pid| format!("{pid} {}", line_of(pid)))
        .collect();
    json!({"pid": root, "cwd": proc::cwd(root), "cmds": cmds})
}

/// What process pid runs, without its arguments' values.
pub fn line_of(pid: Pid) -> String {
    // As the kernel has it: a process may write anything over its own
    // first argument.
    let program = rush_sys::selfexe::of_pid(pid.into())
        .map(|p| p.to_string_lossy().into_owned())
        .or_else(|| proc::comm(pid))
        .unwrap_or_default();
    let cwd = proc::cwd(pid).unwrap_or_default();
    let args = proc::args(pid);
    line(&program, args.get(1..).unwrap_or_default(), |a| {
        cwd.join(a).is_file()
    })
}

/// program with the names of the options in args, and its script when it's
/// an interpreter: the first argument that's a file.
fn line(program: &str, args: &[String], is_file: impl Fn(&str) -> bool) -> String {
    let name = Path::new(program).file_name().unwrap_or_default();
    let name = name.to_string_lossy();
    let name = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    let shell = SHELLS.contains(&name);
    let mut script = !shell && !INTERPRETERS.contains(&name); // none to look for
    let mut out = program.to_string();
    for a in args {
        if a == "--" && script {
            break; // no options after it
        }
        if !a.starts_with('-') {
            if !script && is_file(a) {
                script = true;
                out += &format!(" {a}");
            }
            continue;
        }
        let Some(o) = option(a) else { continue };
        let code = match o.as_str() {
            "-c" => true,
            "-e" | "-E" | "-p" | "--eval" | "--print" => !shell,
            // A shell's may be one of several letters: -lc.
            _ => shell && !a.starts_with("--") && a.len() < 8 && a.contains('c'),
        };
        if !script && code {
            let o = if shell { "-c" } else { &o };
            return format!("{program} {o} [script left out]");
        }
        out += &format!(" {o}");
    }
    match out.char_indices().nth(LONG) {
        Some((i, _)) => format!("{}…", &out[..i]),
        None => out,
    }
}

/// The name of option a without its value; None when it isn't like one. Of
/// a short one only the letter is sure to be its name: -pVALUE.
fn option(a: &str) -> Option<String> {
    let Some(long) = a.strip_prefix("--") else {
        let c = a[1..].chars().next().filter(char::is_ascii_alphabetic)?;
        return Some(format!("-{c}"));
    };
    let name = long.split('=').next().unwrap_or_default();
    let like_one = name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.len() <= OPTION
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    like_one.then(|| format!("--{name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_arguments_value_is_kept() {
        // A secret in each shape, in every place an argument has.
        let shapes = [
            "hunter2",
            "sk-ant-oat01-Zq9_x",
            "Zq9 with spaces",
            "/Zq9/like+a/path==",
            "Zq9=Zq9:Zq9",
            "-----BEGIN Zq9",
            "ключ",
            "'Zq9'\n\"Zq9",
        ];
        // The program, its arguments with S for the secret, and the line.
        let cases: [(&str, &[&str], &str); 24] = [
            ("/bin/x", &["S"], "/bin/x"),
            ("/bin/x", &["--token", "S", "run"], "/bin/x --token"),
            ("/bin/x", &["--token=S"], "/bin/x --token"),
            ("/bin/x", &["-t", "S"], "/bin/x -t"),
            ("/bin/x", &["-pS"], "/bin/x -p"),
            ("/bin/x", &["-p=S"], "/bin/x -p"),
            ("/bin/x", &["--S=1", "--a_b=S", "--S/"], "/bin/x"),
            ("/bin/x", &["--", "--S", "-S"], "/bin/x"),
            ("/bin/x", &["https://me:S@a.test/?k=S#S"], "/bin/x"),
            ("/bin/x", &["-H", "Authorization: Bearer S"], "/bin/x -H"),
            ("/bin/x", &["{\"apiKey\":\"S\"}"], "/bin/x"),
            (
                "/usr/bin/env",
                &["KEY=S", "node", "/w/a.js"],
                "/usr/bin/env",
            ),
            ("/bin/x", &["KEY=S", "S=S"], "/bin/x"),
            ("/bin/x", &["/w/a.sh"], "/bin/x"),
            (
                "/bin/bash",
                &["/w/a.sh", "--rounds", "3", "--token", "S", "S"],
                "/bin/bash /w/a.sh --rounds --token",
            ),
            (
                "/bin/bash",
                &["S", "KEY=S", "/w/a.sh", "/w/b.sh"],
                "/bin/bash /w/a.sh",
            ),
            (
                "/bin/sh",
                &["-c", "KEY=S curl -H 'X: S' S", "/w/a.sh", "S"],
                "/bin/sh -c [script left out]",
            ),
            ("/bin/zsh", &["-lc", "S"], "/bin/zsh -c [script left out]"),
            (
                "/usr/bin/python3.11",
                &["-u", "-cS"],
                "/usr/bin/python3.11 -c [script left out]",
            ),
            (
                "/usr/bin/node",
                &["--import", "S", "-e", "S"],
                "/usr/bin/node -e [script left out]",
            ),
            (
                "/usr/bin/node",
                &["--eval=S"],
                "/usr/bin/node --eval [script left out]",
            ),
            (
                "/usr/bin/node",
                &["--import", "S", "/w/a.js", "-e", "S"],
                "/usr/bin/node --import /w/a.js -e",
            ),
            ("/usr/bin/deno", &["eval", "S"], "/usr/bin/deno"),
            ("", &["S"], ""),
        ];
        for s in shapes {
            for (program, args, want) in cases {
                // An option's name is all that's kept of one, so a secret
                // that could be a name is only tried elsewhere.
                let named = option(&format!("--{s}")).is_some();
                if named && args.iter().any(|a| a.starts_with("--S=")) {
                    continue;
                }
                let args: Vec<String> = args.iter().map(|a| a.replace('S', s)).collect();
                let got = line(program, &args, |a| a.starts_with("/w/"));
                assert_eq!(got, want, "{args:?}");
                for part in ["hunter2", "Zq9", "BEGIN", "ключ"] {
                    assert!(!got.contains(part), "{part} in {got}");
                }
            }
        }
    }

    #[test]
    fn long_lines_and_names_are_cut() {
        let many = vec!["--rounds".to_string(); 100];
        assert_eq!(line("x", &many, |_| false).chars().count(), LONG + 1);
        let name = |n| format!("--{}", "a".repeat(n));
        assert_eq!(option(&name(OPTION)), Some(name(OPTION)));
        assert_eq!(option(&name(OPTION + 1)), None);
        assert_eq!(option("-"), None);
    }

    #[test]
    fn a_job_says_where_it_works() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().canonicalize().unwrap();
        std::fs::write(dir.join("job.sh"), "read x; exit").unwrap();
        let mut c = std::process::Command::new("bash")
            .args(["job.sh", "--token", "hunter2"])
            .current_dir(&dir)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let got = job(c.id() as Pid);
        drop(c.stdin.take());
        c.wait().unwrap();
        assert_eq!(got["cwd"], json!(dir));
        let cmd = got["cmds"][0].as_str().unwrap();
        assert!(cmd.starts_with(&format!("{} ", c.id())), "{got}");
        assert!(cmd.ends_with("bash job.sh --token"), "{got}");
    }
}
