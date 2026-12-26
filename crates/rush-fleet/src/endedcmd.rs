//! The command lines of processes rush ends on its own, as its log keeps
//! them: short, and without the secrets their arguments may hold. The
//! process is gone once it's ended, so this is all that names it.
//! Rust-only.

use rush_sys::proc::{self, Pid};

use crate::machine::shell_cmd;

/// How much of each command line is kept, in characters.
const LONG: usize = 200;
/// How many processes of a tree are named.
const MOST: usize = 20;

const OUT: &str = "[left out]";

/// Each process of root's tree, root first, as "pid command line": read
/// before it's ended.
pub fn tree_cmds(root: Pid) -> Vec<String> {
    let pids = proc::snapshot().descendants(root);
    pids.into_iter()
        .rev() // the deepest come first
        .take(MOST)
        .map(|pid| format!("{pid} {}", safe_args(&proc::args(pid))))
        .collect()
}

/// A command line on one line, for the log.
pub fn safe_cmd(cmd: &str) -> String {
    safe_args(&[cmd.to_string()])
}

/// args joined, without what follows a name that says it's a secret, a
/// password in an address, or a long run of letters and digits as keys
/// are, cut to LONG.
fn safe_args(args: &[String]) -> String {
    let mut words: Vec<String> = Vec::new();
    let mut skip_next = false;
    for a in args {
        if std::mem::take(&mut skip_next) && !a.starts_with('-') {
            words.push(OUT.into());
            continue;
        }
        let a = shell_cmd(a);
        let all: Vec<&str> = a.split_whitespace().collect();
        // In a script, a secret may be several words: what follows its
        // name is left out up to the next option.
        let mut skipping = false;
        for (i, w) in all.iter().enumerate() {
            if skipping && !w.starts_with('-') {
                continue;
            }
            skipping = false;
            let (w, follows) = safe_word(w, all.get(i + 1).copied());
            words.push(w);
            if follows {
                words.push(OUT.into());
                skipping = true;
            }
        }
        if skipping && all.len() == 1 {
            words.pop();
            skip_next = true;
        }
    }
    let line = words.join(" ");
    match line.char_indices().nth(LONG) {
        Some((i, _)) => format!("{}…", &line[..i]),
        None => line,
    }
}

/// w without its secret, and whether the words after it are one.
fn safe_word(w: &str, next: Option<&str>) -> (String, bool) {
    // NAME=secret, --name=secret, "name":"secret", ?name=secret
    let mut from = 0;
    for (i, c) in w.char_indices() {
        if c == '=' || c == ':' {
            let name = w[from..i].trim_matches(|c: char| !c.is_ascii_alphanumeric());
            if secret_name(name) {
                let rest = w[i + 1..].trim_matches(['"', '\'']);
                // A quote that opens here and closes further on, or
                // nothing yet: the words after are the secret's too.
                let opens = w[i + 1..].starts_with(['"', '\''])
                    && w[i + 1..].matches(['"', '\'']).count() == 1;
                if rest.is_empty() {
                    return (w[..=i].to_string(), next.is_some());
                }
                return (format!("{}{OUT}", &w[..=i]), opens);
            }
        }
        if !(c.is_ascii_alphanumeric() || "_-\"'".contains(c)) {
            from = i + c.len_utf8();
        }
    }
    let bare = w.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    let scheme = ["bearer", "basic"].contains(&bare.to_lowercase().as_str());
    if scheme || w.starts_with('-') && secret_name(bare) {
        return (w.to_string(), true);
    }
    // https://user:password@host
    if let Some((scheme, rest)) = w.split_once("://")
        && let Some((_, host)) = rest.split_once('@')
    {
        return (format!("{scheme}://{OUT}@{host}"), false);
    }
    let key = |s: &str| {
        s.len() >= 20
            && s.bytes().any(|b| b.is_ascii_digit())
            && s.bytes().any(|b| b.is_ascii_alphabetic())
    };
    if w.split(|c: char| !c.is_ascii_alphanumeric()).any(key) {
        return (OUT.into(), false);
    }
    (w.to_string(), false)
}

/// Whether an option or variable named so holds a secret.
fn secret_name(name: &str) -> bool {
    let n = name.to_lowercase();
    ["secret", "token", "passw", "credential", "apikey", "cookie"]
        .iter()
        .any(|s| n.contains(s))
        || n.split(['-', '_'])
            .any(|s| ["key", "auth", "authorization", "pass", "pwd", "pw", "jwt"].contains(&s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_job_and_leaves_secrets_out() {
        const X: &str = "[left out]";
        // An argument list, and what the log keeps of it: S stands for a
        // secret, which is never in it.
        let cases: [(&[&str], String); 16] = [
            (
                &["bash", "/w/.claude/tmp/genloop.sh", "--rounds", "3"],
                "bash /w/.claude/tmp/genloop.sh --rounds 3".into(),
            ),
            (
                &["x", "--token", "S S", "run"],
                format!("x --token {X} run"),
            ),
            (&["x", "--api-key=S", "run"], format!("x --api-key={X} run")),
            (&["x", "--token"], "x --token".into()),
            (
                &["env", "OPENAI_API_KEY=S", "node", "a.js"],
                format!("env OPENAI_API_KEY={X} node a.js"),
            ),
            (
                &["bash", "-c", "PGPASSWORD='S S' psql -h db"],
                format!("bash -c PGPASSWORD={X} {X} -h db"),
            ),
            (
                &["curl", "-H", "Authorization: Bearer S", "https://a.test/x"],
                format!("curl -H Authorization: {X} https://a.test/x"),
            ),
            (
                &["bash", "-c", "curl -H 'X-Auth: S' -s https://a.test"],
                format!("bash -c curl -H 'X-Auth: {X} -s https://a.test"),
            ),
            (
                &["psql", "postgres://me:S@db/x"],
                format!("psql postgres://{X}@db/x"),
            ),
            (
                &["curl", "https://a.test/?token=S"],
                format!("curl https://a.test/?token={X}"),
            ),
            (&["x", "{\"apiKey\":\"S\"}"], format!("x {{\"apiKey\":{X}")),
            (&["x", "sk-S5678901234567890abc"], format!("x {X}")),
            (
                &["x", "--resume", "8c76706f-1c00-4aed-9c6d-7509f3033943"],
                "x --resume 8c76706f-1c00-4aed-9c6d-7509f3033943".into(),
            ),
            (
                &["bash", "-c", "source /s && eval 'pnpm dev' < /dev/null"],
                "bash -c pnpm dev".into(),
            ),
            (&["a\nb\tc"], "a b c".into()),
            (&[], String::new()),
        ];
        for (args, want) in cases {
            let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            let got = safe_args(&args);
            assert_eq!(got, want, "{args:?}");
            let kept = got.replace("X-Auth", "").replace("PGPASSWORD", "");
            assert!(!kept.contains('S'), "a secret in {got}");
        }
        let long = safe_cmd(&"é ".repeat(300));
        assert_eq!(long.chars().count(), LONG + 1, "{long}");
    }

    #[test]
    fn a_tree_by_pid_and_command() {
        let mut c = std::process::Command::new("sleep")
            .arg("61")
            .spawn()
            .unwrap();
        let pid = c.id() as Pid;
        let got = tree_cmds(pid);
        c.kill().unwrap();
        c.wait().unwrap();
        // Just started, it may still show as this test's program.
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].starts_with(&format!("{pid} ")), "{got:?}");
    }
}
