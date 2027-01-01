//! The rush binary: the TUI, `--dump` and `--render`, the host's commands
//! (`host`, `attach`, `view`/`views`, `inbox`, `reload`, `mcp-tools`,
//! `spawn`), `menubar`, `pr`, `watch`, `plugind`, `plugin`, `statusline`,
//! `gate`, `memory`, `feed`, `events`, `serve`, `remote`, `session`
//! (and `session --on`), `push-later` and a plugin's own commands.
//! After Go's cmd/rush/main.go (usage :46, main :71-200, dump :441, render
//! :478), `open` (session.go:795 openHosted), #reload's restart (:290-300)
//! and the lock the rush that leads holds (:239-248, instances.Lock).
//! `on`, `off`, `status`, `update` and `changelog` (new in the port)
//! are install.rs's; `why` (main.go:141,
//! events.go:93 whyCmd, :137 linkedSessions) and `--soak` (main.go:99,
//! profile.go:46 soak) are here.

mod flags;
mod help;
mod hosted;
mod install;
mod memory;
mod monitor;
mod pushlater;
mod serve;
mod session;
mod spawn;

use std::io::Write;
use std::time::Instant;

use rush_core::time::now;
use rush_fleet::Predicates;

/// The version rush was released as: RUSH_VERSION when it was built (the
/// release workflow sets it from the tag, or the workspace's version plus
/// -nightly.YYYYMMDD), else the workspace's version.
const VERSION: &str = match option_env!("RUSH_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

/// The commit it was built from, when RUSH_COMMIT was set.
const COMMIT: Option<&str> = option_env!("RUSH_COMMIT");

/// This rush as the top bar says it: v and its release version, or for
/// one built from source its commit, as Go's go-built rush said it
/// (main.go:37 version), else the workspace's version.
fn version() -> String {
    if let Some(v) = rush_update::current() {
        return format!("v{v}");
    }
    COMMIT
        .filter(|c| !c.is_empty())
        .map_or_else(|| VERSION.to_string(), |c| c.chars().take(7).collect())
}

const USAGE: &str = "rush — a lighter agents view for Claude Code

  rush             open the view
  rush on          make \"claude agents\" open this view (adds one line to your shell rc)
  rush off         give \"claude agents\" back to Claude Code (instant, no shell reload)
  rush status      show whether it is on
  rush update      install the newest rush (brew, or its GitHub release)
  rush changelog   what's new in this rush, or in [version], from its GitHub release
  rush reload      reload every running rush view in place, as #reload does, and
                   move every agent on an older rush onto this one, their work running on
  rush menubar     put rush in the menu bar: usage, what's working, and
                    questions you can answer from their notification
  rush menubar off take it out again
  rush plugin      sandboxed plugins: list, approve, revoke
  rush gate        queue intensive programs agents run: run, status
  rush memory      the memory notes agents keep: list, add, review, tidy
                    (\"rush memory help\")
  rush feed        the feed agents share, once on (\"rush feed help\")
  rush watch       wait on a PR's checks for an agent, without polling (\"rush watch help\")
  rush remind      send a session a message at a time, waking it (\"rush remind help\")
  rush contact-sheet <image>…
                   many images on one captioned WebP, for an agent to look over at once
  rush session     start, send to, stop and list rush-mode sessions without
                    the view (\"rush session help\" for the commands)
  rush open <id> --hosted
                    the view of one rush-mode session alone, full width
                    (--bare: only its conversation, box and its own agents)
  rush serve       this machine's sessions to a browser and to rush elsewhere (docs/remote.md)
  rush events      what rush did and why, newest first (\"rush events -h\")
  rush why <id>    a session's last hour, each event under the one that caused it
  rush efficiency  where your agents' tokens went, and what would save them
                    (\"rush efficiency -h\")
  rush --dump      print what the view sees, for debugging
";

fn main() {
    // The menu bar app is this binary, copied into its bundle: there it
    // runs the app and nothing else.
    if rush_menubar::bundled() {
        if let Err(e) = rush_menubar::app_main() {
            eprintln!("rush: {e}");
            std::process::exit(1);
        }
        return;
    }
    // So is the push-to-talk helper, in a bundle of its own.
    if rush_voice::bundled() {
        if let Err(e) = rush_voice::helper_main() {
            eprintln!("rush: {e}");
            std::process::exit(1);
        }
        return;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    // A command of yours run in a terminal of its own (rush_sys::pty),
    // started by a shell box: before anything else, it only relays.
    if args.first().map(String::as_str) == Some("pty-run") {
        std::process::exit(rush_sys::pty::main(&args[1..]));
    }
    // A view lives long and keeps much: malloc's space-efficient mode
    // holds it in about half the memory (rush_sys::malloc). Not a one-shot
    // --dump or --render: its memory goes as it ends, and the mode costs
    // instructions. Before any thread starts.
    if matches!(args.first().map(String::as_str), None | Some("open")) {
        rush_sys::malloc::space_efficient();
    }
    raise_open_files();
    register();
    // A dry run writes what it would do in rush's folder (DESIGN.md "Dry
    // run").
    if rush_core::dryrun::on() {
        rush_core::dryrun::set_folder(rush_state::dir());
    }
    // The host renames itself: see rush_host::run.
    rush_events::set_process(args.first().map_or("ui", String::as_str));
    let code = run(&args);
    rush_events::flush();
    if code != 0 {
        std::process::exit(code);
    }
}

/// Runs the command args name; its exit status.
fn run(args: &[String]) -> i32 {
    // Asked how a command is used, rush says so and runs nothing.
    if let Some(text) = help::asked(args, |n| rush_plugin::cli_plugins().contains_key(n)) {
        print_quiet(|w| write!(w, "{text}"));
        return 0;
    }
    let reg = rush_core::adapter::global();
    // Not locked: a host's threads write to them while it runs.
    let (mut stdin, mut stdout, mut stderr) =
        (std::io::stdin(), std::io::stdout(), std::io::stderr());
    match args.first().map(String::as_str) {
        Some("attach") => return rush_host::cli::attach_cmd(reg, &args[1..], &mut stderr),
        // rush host run <id>: the detached process a rush-mode session
        // lives in. rush starts it; it is not meant to be run by hand.
        // rush host preflight <id> asks this rush, newly installed,
        // whether it can run the session before the old host stops.
        Some("host") => {
            return rush_host::cli::host_cmd(reg, &args[1..], &mut stdout, &mut stderr);
        }
        Some("view" | "views") => {
            return rush_host::cli::view_cmd(&args[1..], &mut stdin, &mut stdout, &mut stderr);
        }
        // A session's hook after each tool call: not meant to be run by
        // hand.
        Some("inbox") => {
            return rush_host::cli::inbox_cmd(&args[1..], &mut stdin, &mut stdout, &mut stderr);
        }
        Some("reload") => return rush_host::cli::reload_cmd(&mut stdout),
        // rush's own tools, for a session's agent that runs MCP servers as
        // processes: not meant to be run by hand.
        Some("mcp-tools") => {
            return rush_host::agtools::mcp_tools_cmd(reg.clone(), &args[1..], &mut stderr);
        }
        Some("remind" | "reminders") => {
            return rush_host::cli::remind_cmd(&args[1..], &mut stdout, &mut stderr);
        }
        Some("contact-sheet") => {
            return rush_bundled::contextguard::images::sheet_cmd(
                &args[1..],
                &mut stdout,
                &mut stderr,
            );
        }
        _ => {}
    }
    match args.first().map(String::as_str) {
        Some("--version" | "version") => {
            print_quiet(|w| writeln!(w, "{}", version_line(VERSION, COMMIT)));
            return 0;
        }
        Some("--help" | "-h" | "help") => {
            print_quiet(|w| write!(w, "{USAGE}{}", rush_plugin::cmd::plugins_usage()));
            return 0;
        }
        Some("--dump") => {
            dump();
            return 0;
        }
        Some("--render") => {
            render(reg, &args[1..]);
            return 0;
        }
        Some("--soak") => {
            soak(reg, &args[1..]);
            return 0;
        }
        Some("why") => {
            let log = rush_events::path();
            return rush_events::why_cmd(
                &log,
                &args[1..],
                now(),
                &linked_sessions,
                &mut stdout,
                &mut stderr,
            );
        }
        Some("update") => return exit_if(install::self_update(&mut stdout)),
        Some("changelog") => return exit_if(install::changelog(&args[1..], &mut stdout)),
        Some("on") => return exit_if(install::Setup::process().turn_on(&mut stdout)),
        Some("off") => return exit_if(install::Setup::process().turn_off(&mut stdout)),
        Some("status") => {
            install::Setup::process().status(&mut stdout);
            return 0;
        }
        // Its old names still work.
        Some("feed" | "twotter" | "twatter" | "twitter" | "twattr" | "community") => {
            let ctx = rush_room::FeedCtx::new();
            return rush_room::feed_cmd(&ctx, &args[1..], &mut stdin, &mut stdout, &mut stderr);
        }
        // rush pr follow starts this program again as `rush pr follow-run`.
        Some("pr" | "prs") => {
            let mut env = rush_prdrive::cli::Env::from_process();
            env.host = Box::new(PrHost);
            return rush_prdrive::cli::pr_cmd_in(&env, &args[1..], &mut stdout, &mut stderr);
        }
        Some("watch") => return rush_watch::watch_cmd(&args[1..], &mut stdout, &mut stderr),
        Some("efficiency") => {
            let profiles: Vec<_> = reg.all().iter().flat_map(|a| reg.profiles_of(a)).collect();
            return rush_efficiency::efficiency_cmd(
                &profiles,
                &args[1..],
                rush_state::Time::now(),
                &mut stdout,
                &mut stderr,
            );
        }
        Some("events") => {
            let log = rush_events::path();
            return rush_events::events_cmd(&log, &args[1..], now(), &mut stdout, &mut stderr);
        }
        // What a session's stand-in for an agent's program runs: not
        // meant to be run by hand.
        Some("spawn") => return spawn::spawn_cmd(reg, &args[1..]),
        // mem is its short name, as Go's (cmd/rush/main.go:134).
        Some("memory" | "mem") => {
            let ask = memory::cheap_ask(reg);
            return memory::memory_cmd(
                reg,
                &memory::Where::from_process(),
                &args[1..],
                &mut stdin,
                terminal(0),
                &ask,
                &mut stdout,
                &mut stderr,
            );
        }
        Some("menubar") => return exit_if(rush_menubar::cli(&args[1..])),
        Some("serve") => return exit_if(serve::serve_cmd(reg, &args[1..])),
        Some("remote") => return exit_if(serve::remote_cmd(&args[1..], &mut stdout)),
        // rush session --on NAME …: on another machine's serve.
        Some("session" | "sessions")
            if args.get(1).map(String::as_str) == Some("--on") && args.len() > 2 =>
        {
            return serve::session_on(&args[2], &args[3..], &mut stdin, &mut stdout, &mut stderr);
        }
        Some("session" | "sessions") => {
            let env = session::Env::process(reg);
            return session::session_cmd(&env, &args[1..], &mut stdin, &mut stdout, &mut stderr);
        }
        Some("plugin" | "plugins") => {
            let mut read_line = || {
                let mut l = String::new();
                let _ = std::io::stdin().read_line(&mut l);
                l
            };
            let mut io = rush_plugin::cmd::Io {
                out: &mut stdout,
                stdin_terminal: terminal(0),
                read_line: &mut read_line,
            };
            return exit_if(rush_plugin::cmd::plugin_cmd(&args[1..], &mut io));
        }
        Some("gate") => {
            let ctx = rush_gate::Ctx::new(std::sync::Arc::new(GateHost::default()));
            return rush_gate::gate_cmd(&ctx, &args[1..]);
        }
        // A git push the gate's hook held until the branch is quiet.
        Some("push-later") => return pushlater::push_later(&args[1..]),
        // The plugin broker. rush starts it when a plugin is approved; it
        // is not meant to be run by hand.
        Some("plugind") => return exit_if(rush_plugind::run()),
        // Claude Code's statusLine command, set up by /statusline in a
        // session: the session's JSON in, one line out.
        Some("statusline") => {
            return exit_if(rush_bundled::statusline::run(
                std::io::stdin().lock(),
                std::io::stdout().lock(),
            ));
        }
        // rush open <id>: the view of that one session alone.
        Some("open") => return exit_if(open_hosted(reg, &args[1..])),
        Some(other) => {
            // A plugin's own commands: its name, where rush's commands
            // take theirs first.
            if let Some(m) = rush_plugin::cli_plugins().get(other) {
                return rush_plugin::cmd::plugin_cli(
                    other,
                    m,
                    &args[1..],
                    &mut stdout,
                    terminal(1),
                    &mut stderr,
                    terminal(2),
                );
            }
            // Anything else opens the view, as Go's does: its main falls
            // through the commands to it (main.go:231).
        }
        None => {}
    }
    let ssh = std::env::var("RUSH_VIA").as_deref() == Ok("ssh");
    if let Err(e) = lead_lock(rush_ui::lead::follow_env(), ssh) {
        eprintln!("{e}");
        return 1;
    }
    if ssh {
        // Over SSH rush never takes the lock: it leads only while
        // no view holds it, asked every 2 seconds (main.go:252-260).
        rush_ui::lead::follow_while_led(rush_state::instances::led);
    } else if !rush_ui::lead::follow_env() {
        // This one leads, alone.
        keep_serve_quick();
    }
    // rush opened on something (`claude agents <arg>`) doesn't reopen the
    // agent you were last in: what you asked for wins.
    let explicit = !args.is_empty();
    // Sessions start, and are sent to, through rush's hosts.
    let setup = |m: &mut rush_ui::Model| {
        let h = hosted::RushHosts::new(reg.clone());
        rush_ui::screens::session_core::host::set_hosts(m, std::sync::Arc::new(h));
        if explicit {
            rush_ui::screens::session_core::reopen::opened_explicitly(m);
        }
    };
    // Open in this terminal while the view runs, so a click in the menu
    // bar comes back here and not to a new rush; over SSH the menu bar
    // app is the Mac's, not the phone's (main.go:279-283).
    let here = (!ssh).then(rush_menubar::here);
    let ran = rush_ui::run_with(&version(), setup);
    drop(here); // before a reload's exec, which never returns to drop it
    match ran {
        Err(e) => {
            eprintln!("rush: {e}");
            return 1;
        }
        Ok(Some(env)) => reload(&env),
        Ok(None) => {}
    }
    0
}

/// A serve kept running by an older rush is moved onto the priority it
/// should have (rush_remote::service::update_kept), beside the view.
fn keep_serve_quick() {
    let _ = std::thread::Builder::new()
        .name("serve-priority".into())
        .spawn(|| {
            let mut f = serde_json::Map::new();
            match rush_remote::service::update_kept() {
                Ok(false) => return,
                Ok(true) => {}
                Err(e) => {
                    f.insert("err".into(), e.into());
                }
            }
            rush_events::log("serve-priority", f);
        });
}

/// One rush leads at a time on a folder, as it switches logins and
/// restarts sessions for all of them: the one that leads holds the lock
/// (main.go:239-248, instances.Lock). One that follows (RUSH_FOLLOW: a
/// rush that must never lead, e.g. a benchmark or test on a copied home)
/// or runs over SSH (rush serve's) never takes it. Err is what's said when another holds it.
fn lead_lock(follows: bool, ssh: bool) -> Result<(), String> {
    if follows || ssh {
        return Ok(());
    }
    rush_state::instances::lock().map(|_| ()).map_err(|pid| {
        format!(
            "rush is already running (pid {pid}) on {}: one runs at a time, as it switches logins and restarts sessions for all of them. Use that one, or quit it first.",
            rush_state::dir().display()
        )
    })
}

/// #reload: the installed rush in this one's place, the terminal already
/// given back; the sessions' hosts never stopped. It returns only if that
/// couldn't start, having said why (cmd/rush/main.go:290-300).
fn reload(env: &str) {
    use std::os::unix::process::CommandExt;
    let Ok(exe) = rush_sys::selfexe::path() else {
        return;
    };
    let mut f = serde_json::Map::new();
    f.insert("exe".into(), exe.to_string_lossy().into_owned().into());
    rush_events::log("reloading", f.clone());
    rush_events::flush();
    let mut args = std::env::args_os();
    let mut cmd = std::process::Command::new(&exe);
    if let Some(argv0) = args.next() {
        cmd.arg0(argv0);
    }
    cmd.args(args);
    if let Some((k, v)) = env.split_once('=') {
        cmd.env(k, v);
    }
    let err = cmd.exec(); // only returns if it failed
    f.insert("err".into(), err.to_string().into());
    rush_events::log("reload-failed", f);
    eprintln!("rush: #reload couldn't start the installed rush: {err}");
}

/// rush open <id> [--hosted] [--bare]: the view of that one session
/// alone, as an app embedding rush opens it. Without --hosted it is the
/// same view (cmd/rush/session.go:795-818 openHosted). --bare cuts it
/// down to the session's conversation, its box and the agents it started,
/// under a one-line strip, for a small pane in another app (Rust-only).
fn open_hosted(reg: &rush_core::adapter::Registry, args: &[String]) -> Result<(), String> {
    let Open { id, bare } = open_id(args)?;
    let exists = !id.is_empty()
        && !id.contains(['/', '\\'])
        && id != "."
        && id != ".."
        && rush_host::root().join(&id).is_dir();
    if !exists || rush_host::client::read_info(&id).is_err() {
        return Err(format!("session {id} not found"));
    }
    let setup = |m: &mut rush_ui::Model| {
        let h = hosted::RushHosts::new(reg.clone());
        rush_ui::screens::session_core::host::set_hosts(m, std::sync::Arc::new(h));
    };
    rush_ui::run_hosted(&version(), &id, bare, setup).map_err(|e| e.to_string())
}

/// What rush open was asked: the session, and whether its view is bare.
#[derive(Debug, PartialEq, Eq)]
struct Open {
    id: String,
    bare: bool,
}

/// The session id rush open names and its flags, taken as Go's flag
/// package takes them (idAndFlags): --hosted, on whatever it's set to,
/// and --bare (Rust-only), on unless set false.
fn open_id(args: &[String]) -> Result<Open, String> {
    let mut id = String::new();
    let mut bare = false;
    let mut rest = args;
    if let Some(a) = args.first()
        && !a.starts_with('-')
    {
        id = a.clone();
        rest = &args[1..];
    }
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        if a == "--" {
            if id.is_empty() {
                id = it.next().cloned().unwrap_or_default();
            }
            break;
        }
        let Some(flag) = a.strip_prefix("--").or_else(|| a.strip_prefix('-')) else {
            if id.is_empty() {
                id = a.clone();
            }
            break; // the flags end at the first argument
        };
        // As Go's strconv.ParseBool takes it.
        const BOOLS: [&str; 12] = [
            "1", "0", "t", "f", "T", "F", "true", "false", "TRUE", "FALSE", "True", "False",
        ];
        let (name, value) = flag
            .split_once('=')
            .map_or((flag, None), |(n, v)| (n, Some(v)));
        if name != "hosted" && name != "bare" {
            return Err(format!("flag provided but not defined: -{name}"));
        }
        if let Some(v) = value
            && !BOOLS.contains(&v)
        {
            return Err(format!(
                "invalid boolean value {v:?} for -{name}: parse error"
            ));
        }
        if name == "bare" {
            bare = value.is_none_or(|v| ["1", "t", "T", "true", "TRUE", "True"].contains(&v));
        }
    }
    if id.is_empty() {
        return Err("usage: rush session open <id>".into());
    }
    Ok(Open { id, bare })
}

/// Go's exitIf: an error said on stderr, and 1.
fn exit_if(r: Result<(), String>) -> i32 {
    match r {
        Ok(()) => 0,
        Err(e) => {
            // It may be another machine's own words.
            eprintln!("rush: {}", rush_core::text::tame(&e));
            1
        }
    }
}

/// Whether fd is a terminal.
fn terminal(fd: i32) -> bool {
    // SAFETY: isatty only asks.
    unsafe { libc::isatty(fd) == 1 }
}

/// What rush pr asks of rush's host: telling a session something goes
/// through it (host.Deliver, now false).
struct PrHost;

impl rush_prdrive::cli::Host for PrHost {
    fn deliver(&self, session: &str, e: &rush_core::event::Exchange) -> Result<(), String> {
        rush_host::deliver(session, e, false).map_err(|e| e.to_string())
    }
}

/// What the gate asks of the rest of rush: the sessions' files, and the
/// search guard and the watch plugin's word on a Bash call while they're
/// on (gate.go:425), and the context guard's on any of an agent's hooks.
#[derive(Default)]
struct GateHost(rush_gate::FileHost);

impl rush_gate::Host for GateHost {
    fn log_event(&self, id: &str, kind: &str, fields: rush_gate::host::Fields) {
        self.0.log_event(id, kind, fields);
    }
    fn notice(&self, id: &str, text: &str) -> Result<(), String> {
        self.0.notice(id, text)
    }
    fn session_alive(&self, id: &str) -> bool {
        self.0.session_alive(id)
    }
    fn session_name(&self, id: &str) -> Option<String> {
        self.0.session_name(id)
    }
    fn is_agent_program(&self, comm: &str) -> bool {
        self.0.is_agent_program(comm)
    }
    fn search_refusal(&self, command: &str) -> String {
        if !rush_bundled::searchguard::on() {
            return String::new();
        }
        rush_bundled::searchguard::refusal(command).to_string()
    }
    fn context_step(&self, input: &[u8]) -> Option<rush_gate::host::ContextStep> {
        rush_bundled::contextguard::step(input).map(|a| rush_gate::host::ContextStep {
            out: a.out,
            kind: a.kind.into(),
            fields: a.fields,
        })
    }
    fn watch_redirect(
        &self,
        command: &str,
        background: bool,
        timeout: std::time::Duration,
        exe: &str,
    ) -> (String, String) {
        if !rush_bundled::prwatch::on() {
            return (String::new(), String::new());
        }
        rush_watch::hook::redirect(command, background, timeout, exe)
    }
}

/// `rush --version`: rush 0.2.0 (3f2a9c1b7d0e), or without the commit
/// when it isn't known.
fn version_line(version: &str, commit: Option<&str>) -> String {
    match commit.filter(|c| !c.is_empty()) {
        Some(c) => format!("rush {version} ({c})"),
        None => format!("rush {version}"),
    }
}

/// Makes the adapters known: everything after reads agents through the
/// registry, never by name.
fn register() {
    // rush-sys's modules (the tidy-up's worktrees, orphans and leftovers
    // ended, transcripts compressed, a reload) write to rush's events log
    // and ask netwatch, as Go's events.Log and netwatch do: without this
    // what rush did by itself, and why, would go unwritten.
    rush_sys::events::set(rush_sys::events::Hooks {
        log: Box::new(rush_events::log),
        net_run: Box::new(rush_net::netwatch::run),
        net_done: Box::new(|job| rush_net::netwatch::done(job, None)),
    });
    let reg = rush_core::adapter::global();
    // The cards under a session (approvals, questions, a stop with a
    // message) reach the session rush runs through the session's own
    // side.
    rush_ui::screens::session_cards::link(rush_ui::screens::session_core::cards_host::host());
    // At home in ~/.claude, whatever CLAUDE_CONFIG_DIR says: every session
    // the list shows runs there (Go's Profiles, ActiveAccount).
    reg.register(rush_claude::Claude::at(rush_claude::Account::home()));
    // Claude Code's memory notes, which #remember, alt+k and the memory
    // view and review write and tidy.
    rush_ui::screens::projects_machine::memreview::register_keeper(
        "claude",
        std::sync::Arc::new(rush_claude::keeper::NoteKeeper),
    );
    // Its saved logins' plan usage, read for the meters (logins.go:80
    // fetchLoginUsage through the adapter's RefreshLogin).
    rush_ui::screens::bars::fetch::set_login_refresher(|path, cfg, lg, offline| {
        rush_claude::Claude::at(rush_claude::Account::home()).refresh_login(path, cfg, lg, offline)
    });
    // Its logins kept in rush's vault: switching, refreshing, adding and
    // forgetting them (state.Logins, the logins agent's LoginKeeper).
    rush_state::vault::register_keeper(std::sync::Arc::new(rush_claude::Claude::at(
        rush_claude::Account::home(),
    )));
    rush_codex::register();
    rush_codex::hooks::use_command(rush_gate::plugin::codex_hook_command);
    reg.register(rush_pi::Pi::new());
    reg.register(rush_antigravity::Antigravity::new());
    rush_copilot::register(reg);
    rush_ollama::register(reg);
    rush_providers::register(reg);
    rush_acp::register(reg);
    // The models plugins offer, for rush's own small jobs (titles, feed
    // summaries, quick ask, memory): a helper, never an agent.
    rush_plugin_models::register(reg);
    // The plugins that ship inside rush (Go's bundled packages' inits);
    // remote mode's switch installs serve's LaunchAgent.
    rush_bundled::remote::on_switch(rush_remote::plugins::switch_remote);
    rush_bundled::register();
    // The list reads rush's own sessions through the host module.
    // A rush that follows (RUSH_FOLLOW) never starts a lost session's host
    // again.
    rush_fleet::use_hosts(|| {
        Box::new(if rush_ui::lead::follow_env() {
            rush_host::hosts::Sessions::following()
        } else {
            // Over SSH it follows while another view holds the lock.
            rush_host::hosts::Sessions::following_while(rush_ui::lead::others_lead)
        })
    });
}

/// Raises the soft limit on open files to the most allowed. launchd starts
/// programs at 256, and rush watches a folder per project and a file per
/// open transcript: past the limit a watch can't be opened, and that part
/// of the list falls back to being read every few seconds. Go's runtime
/// does the same at startup (os/rlimit.go).
fn raise_open_files() {
    // SAFETY: zeroed is a valid rlimit; getrlimit fills it.
    let mut r: libc::rlimit = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out-pointer.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut r) } != 0 {
        return;
    }
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut want = r.rlim_max;
    // macOS refuses more than kern.maxfilesperproc, even under an
    // unlimited hard limit.
    #[cfg(target_os = "macos")]
    {
        let mut n: libc::c_int = 0;
        let mut size = std::mem::size_of::<libc::c_int>();
        // SAFETY: an int out-buffer of the size given.
        let ok = unsafe {
            libc::sysctlbyname(
                c"kern.maxfilesperproc".as_ptr(),
                (&mut n as *mut libc::c_int).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        } == 0;
        if ok && n > 0 {
            want = want.min(n as libc::rlim_t);
        }
    }
    if want <= r.rlim_cur {
        return;
    }
    r.rlim_cur = want;
    // SAFETY: a valid rlimit.
    unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &r) };
}

/// Prints what the view sees as Go's dump does (main.go:441), so the two
/// diff: each agent, each account, the machine's processes and the
/// machine's totals.
fn dump() {
    let mut l = rush_fleet::Loader::from_state(rush_core::adapter::global().clone());
    let snap = l.load_unsampled(now());
    let t0 = Instant::now();
    l.scan(&snap.agents);
    l.flush();
    let scan = t0.elapsed();
    l.load(now());
    // A second on, the processes' CPU has a baseline (main.go:458).
    std::thread::sleep(std::time::Duration::from_secs(1));
    let mut snap = l.load(now());
    let now = now();
    if let Some(av) = snap.accounts.first_mut()
        && !av.daemon
    {
        // Claude Code's daemon, asked through its socket until its adapter
        // says so itself (Joiner::service_up).
        av.daemon = rush_claude::Account::from_env().daemon_running();
    }
    print_quiet(|w| dump_to(w, &snap, now, scan));
}

/// The dump's lines, written to w; stops at the first write that fails.
fn dump_to(
    w: &mut dyn Write,
    snap: &rush_fleet::Snapshot,
    now: i64,
    scan: std::time::Duration,
) -> std::io::Result<()> {
    for a in &snap.agents {
        writeln!(w, "{}", dump_line(a, now))?;
    }
    for av in &snap.accounts {
        writeln!(w, "{}", account_line(av))?;
    }
    for r in &snap.machine.rows {
        writeln!(w, "{}", proc_line(r))?;
    }
    writeln!(
        w,
        "machine mem={:.0}M cpu={:.1}% spares={} scan={}",
        snap.machine.total_mem as f64 / (1u64 << 20) as f64,
        snap.machine.total_cpu,
        snap.machine.spares,
        go_duration(scan.as_nanos() as i64)
    )
}

/// Writes to stdout through f, stopping quietly where the pipe closed
/// early (`rush --dump | head` ends Go's rush by SIGPIPE, silently, where
/// println! would panic).
fn print_quiet(f: impl FnOnce(&mut dyn Write) -> std::io::Result<()>) {
    let mut out = std::io::stdout().lock();
    if let Err(e) = quiet_on_closed_pipe(f(&mut out).and_then(|()| out.flush())) {
        // Any other failure (a full disk) is said and ends rush with 1.
        eprintln!("rush: {e}");
        std::process::exit(1);
    }
}

/// A closed pipe is the reader having had enough, as `| head` does: not an
/// error. Anything else still is.
fn quiet_on_closed_pipe(r: std::io::Result<()>) -> std::io::Result<()> {
    match r {
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        r => r,
    }
}

/// `account %s daemon=%v live=%d agents=%d spend=$%.2f today=$%.2f` and
/// each window's ` %s=%.0f%%`.
fn account_line(av: &rush_fleet::AccountView) -> String {
    let mut s = format!(
        "account {} daemon={} live={} agents={} spend=${:.2} today=${:.2}",
        av.folder.name, av.daemon, av.live, av.agents, av.spend, av.today
    );
    for w in &av.quota.windows {
        s += &format!(" {}={:.0}%", w.label, w.percent);
    }
    s
}

/// `proc %6d role=%d %-40.40s %5.1f%% %7.0fM n=%d`
fn proc_line(r: &rush_fleet::ProcRow) -> String {
    format!(
        "proc {:>6} role={} {} {:>5.1}% {:>7.0}M n={}",
        r.pid,
        r.role.number(),
        pad40(&r.label),
        r.cpu,
        r.mem as f64 / (1u64 << 20) as f64,
        r.procs
    )
}

/// `%-40.40s`: at most 40 characters, padded to 40.
fn pad40(s: &str) -> String {
    let name: String = s.chars().take(40).collect();
    let pad = 40 - name.chars().count();
    name + &" ".repeat(pad)
}

/// `%-8s %-8s %-40.40s %6.1f%% %7.0fM %8.2f %9s %6s %d prs`
fn dump_line(a: &rush_core::agent::Agent, now: i64) -> String {
    let round = |ms: i64, unit: i64| (ms + unit / 2).div_euclid(unit) * unit;
    format!(
        "{:<8} {:<8} {} {:>6.1}% {:>7.0}M {:>8.2} {:>9} {:>6} {} prs",
        a.job.id,
        a.job.state.as_str(),
        pad40(&a.display_name),
        a.cpu,
        a.mem as f64 / (1u64 << 20) as f64,
        a.spend.cost,
        go_duration(round(a.elapsed(now), 60_000) * 1_000_000),
        go_duration(round(a.age(now), 1000) * 1_000_000),
        a.prs.len(),
    )
}

/// A duration in nanoseconds as Go's time.Duration.String writes it.
fn go_duration(ns: i64) -> String {
    if ns == 0 {
        return "0s".into();
    }
    let neg = ns < 0;
    let u = ns.unsigned_abs();
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    if u < 1_000_000_000 {
        let (unit, div) = if u < 1_000 {
            ("ns", 1)
        } else if u < 1_000_000 {
            ("µs", 1_000)
        } else {
            ("ms", 1_000_000)
        };
        out.push_str(&frac(u, div));
        out.push_str(unit);
        return out;
    }
    let h = u / 3_600_000_000_000;
    let m = u / 60_000_000_000 % 60;
    let s = u % 60_000_000_000;
    if h > 0 {
        out.push_str(&format!("{h}h"));
    }
    if h > 0 || m > 0 {
        out.push_str(&format!("{m}m"));
    }
    out.push_str(&frac(s, 1_000_000_000));
    out.push('s');
    out
}

/// n/div with its fraction, trailing zeros dropped.
fn frac(n: u64, div: u64) -> String {
    let whole = n / div;
    let rest = n % div;
    if rest == 0 {
        return whole.to_string();
    }
    let digits = div.ilog10() as usize;
    let f = format!("{rest:0digits$}");
    format!("{whole}.{}", f.trim_end_matches('0'))
}

/// `rush --render WxH [keys…]`, with rush's hosts set as the TUI's are,
/// so an opened session's hosted agents are found (render.go:39).
fn render(reg: &rush_core::adapter::Registry, args: &[String]) {
    let (mut w, mut h) = (160u16, 45u16);
    if let Some((a, b)) = args.first().and_then(|s| s.split_once('x')) {
        w = a.parse().unwrap_or(w);
        h = b.parse().unwrap_or(h);
    }
    let keys = rush_ui::parse_keys(args.get(1..).unwrap_or(&[]));
    let setup = |m: &mut rush_ui::Model| {
        let h = hosted::RushHosts::new(reg.clone());
        rush_ui::screens::session_core::host::set_hosts(m, std::sync::Arc::new(h));
    };
    let frame = rush_ui::render(&version(), w, h, &keys, setup);
    print_quiet(|o| writeln!(o, "{frame}"));
}

/// The sessions id's config and the others' say it's linked to: the one
/// that started it and the ones it started (events.go:137
/// linkedSessions).
fn linked_sessions(id: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(c) = rush_host::read_config(id)
        && let Some(by) = c.meta.get("spawnedBy").filter(|b| !b.is_empty())
    {
        out.push(by.clone());
    }
    for i in rush_host::list() {
        if i.meta.get("spawnedBy").is_some_and(|b| b == id) {
            out.push(i.id);
        }
    }
    out
}

/// A duration as Go's time.ParseDuration takes the simple ones: 30s,
/// 2m, 1h, 500ms, 1m30s.
fn parse_duration(s: &str) -> Option<std::time::Duration> {
    let mut total = 0f64;
    let mut rest = s;
    if rest.is_empty() {
        return None;
    }
    while !rest.is_empty() {
        let n = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .filter(|&n| n > 0)?;
        let v: f64 = rest[..n].parse().ok()?;
        rest = &rest[n..];
        let u = rest
            .find(|c: char| c.is_ascii_digit() || c == '.')
            .unwrap_or(rest.len());
        let scale = match &rest[..u] {
            "ns" => 1e-9,
            "us" | "µs" => 1e-6,
            "ms" => 1e-3,
            "s" => 1.0,
            "m" => 60.0,
            "h" => 3600.0,
            _ => return None,
        };
        total += v * scale;
        rest = &rest[u..];
    }
    Some(std::time::Duration::from_secs_f64(total))
}

/// rush --soak [D] [WxH]: the whole view run for D (30s) at W×H (200×50)
/// with no terminal against the real agents, then what it cost
/// (profile.go:46 soak). Go's heap, GC and goroutine lines have no
/// counterpart here: threads stand for goroutines.
fn soak(reg: &rush_core::adapter::Registry, args: &[String]) {
    let mut d = std::time::Duration::from_secs(30);
    let (mut w, mut h) = (200u16, 50u16);
    if let Some(v) = args.first().and_then(|a| parse_duration(a)) {
        d = v;
    }
    if let Some((a, b)) = args.get(1).and_then(|s| s.split_once('x')) {
        w = a.parse().unwrap_or(w);
        h = b.parse().unwrap_or(h);
    }
    let setup = |m: &mut rush_ui::Model| {
        let h = hosted::RushHosts::new(reg.clone());
        rush_ui::screens::session_core::host::set_hosts(m, std::sync::Arc::new(h));
    };
    let ru0 = rusage();
    let t0 = Instant::now();
    let out = match rush_ui::soak(&version(), d, w, h, setup) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("rush: {e}");
            return;
        }
    };
    let wall = t0.elapsed();
    let ru = rusage();
    let tv = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    let cpu = tv(ru.ru_utime) + tv(ru.ru_stime) - tv(ru0.ru_utime) - tv(ru0.ru_stime);
    // Bytes on macOS.
    let rss = ru.ru_maxrss as f64;
    let mb = |b: f64| b / (1 << 20) as f64;
    let session = std::env::var("RUSH_RENDER_SELECT").unwrap_or_default();
    print_quiet(|o| {
        writeln!(o, "soak {} at {w}x{h}", go_dur(wall.as_secs_f64()))?;
        writeln!(
            o,
            "  cpu        {} ({:.2}% of one core)",
            go_dur(cpu),
            100.0 * cpu / wall.as_secs_f64()
        )?;
        writeln!(o, "  max rss    {:.1} MB", mb(rss))?;
        writeln!(
            o,
            "  terminal   {:.1} KB written in {} writes",
            out.bytes as f64 / 1024.0,
            out.writes
        )?;
        writeln!(o, "  threads    {}", rush_sys::threads::count())?;
        if !session.trim().is_empty() {
            writeln!(o, "  session    {:?}", session.trim())?;
        }
        Ok(())
    });
}

/// This process's resource use so far.
fn rusage() -> libc::rusage {
    // SAFETY: zeroed is a valid rusage; getrusage fills it.
    let mut r: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out-pointer.
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut r) };
    r
}

/// Seconds as Go prints a duration rounded to the millisecond: 30.002s,
/// 512ms, 1m0.5s (d.Round(time.Millisecond)).
fn go_dur(secs: f64) -> String {
    go_duration((secs * 1000.0).round() as i64 * 1_000_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// --soak's duration, as Go's time.ParseDuration takes it.
    #[test]
    fn soak_durations() {
        use std::time::Duration;
        for (s, want) in [
            ("30s", Some(Duration::from_secs(30))),
            ("2m", Some(Duration::from_secs(120))),
            ("1h", Some(Duration::from_secs(3600))),
            ("500ms", Some(Duration::from_millis(500))),
            ("1m30s", Some(Duration::from_secs(90))),
            ("1.5s", Some(Duration::from_millis(1500))),
            ("", None),
            ("30", None),
            ("s", None),
            ("200x50", None),
        ] {
            assert_eq!(parse_duration(s), want, "{s:?}");
        }
    }

    /// Go's Duration.String, rounded to the millisecond.
    #[test]
    fn soak_go_durations() {
        for (secs, want) in [
            (0.0, "0s"),
            (0.512, "512ms"),
            (3.0, "3s"),
            (30.0021, "30.002s"),
            (30.5, "30.5s"),
            (60.5, "1m0.5s"),
            (3661.0, "1h1m1s"),
        ] {
            assert_eq!(go_dur(secs), want, "{secs}");
        }
    }

    /// A first argument that isn't a command opens the view, as Go's
    /// does (main.go:231): here it gets as far as the lock another rush
    /// holds, where an unknown command would have stopped at once.
    #[test]
    fn an_unknown_argument_opens_the_view() {
        use std::os::fd::AsRawFd;
        let home = tempfile::tempdir().unwrap();
        rush_state::set_thread_dir(Some(home.path().to_path_buf()));
        let ui = rush_state::instances::dir();
        std::fs::create_dir_all(&ui).unwrap();
        let f = std::fs::File::create(ui.join("lock")).unwrap();
        // SAFETY: flock on a descriptor f owns.
        assert_eq!(
            unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        for a in ["bogus", "--bogus", "-v"] {
            assert_eq!(run(&[a.to_string()]), 1, "{a}: not the view");
        }
        // A built-in command ends there: it never goes on to the view,
        // which the held lock would refuse with 1 (main.go:87-102).
        for a in ["--version", "version", "--help"] {
            assert_eq!(run(&[a.to_string()]), 0, "{a}: went on to the view");
        }
        rush_state::set_thread_dir(None);
    }

    /// The usage says what Go's does, word for word (main.go:46).
    #[test]
    fn usage_is_gos() {
        for l in [
            "  rush on          make \"claude agents\" open this view (adds one line to your shell rc)",
            "  rush off         give \"claude agents\" back to Claude Code (instant, no shell reload)",
            "  rush status      show whether it is on",
            "  rush update      install the newest rush (brew, or its GitHub release)",
            "  rush why <id>    a session's last hour, each event under the one that caused it",
        ] {
            assert!(USAGE.contains(l), "{l}");
        }
    }

    #[test]
    fn open_files_are_raised() {
        raise_open_files();
        // SAFETY: as in raise_open_files.
        let mut r: libc::rlimit = unsafe { std::mem::zeroed() };
        // SAFETY: a valid out-pointer.
        assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut r) }, 0);
        assert!(
            r.rlim_cur > 256 || r.rlim_cur == r.rlim_max,
            "{}",
            r.rlim_cur
        );
    }

    #[test]
    fn version_lines() {
        for (v, c, want) in [
            ("0.2.0", Some("3f2a9c1b7d0e"), "rush 0.2.0 (3f2a9c1b7d0e)"),
            ("0.2.0", Some(""), "rush 0.2.0"),
            ("0.1.0", None, "rush 0.1.0"),
        ] {
            assert_eq!(version_line(v, c), want);
        }
    }

    #[test]
    fn go_durations() {
        let cases: &[(i64, &str)] = &[
            (0, "0s"),
            (6_000_000_000, "6s"),
            (18 * 60_000_000_000, "18m0s"),
            (2 * 3_600_000_000_000 + 28 * 60_000_000_000, "2h28m0s"),
            (
                1084 * 3_600_000_000_000 + 44 * 60_000_000_000 + 12_000_000_000,
                "1084h44m12s",
            ),
            (200_078_167, "200.078167ms"),
            (1_500, "1.5µs"),
            (1_500_000_000, "1.5s"),
        ];
        for &(ns, want) in cases {
            assert_eq!(go_duration(ns), want, "{ns}");
        }
    }

    // A pipe closed early (`rush --dump | head`): the dump stops at the
    // write that fails, with its error, and panics nowhere.
    /// Only a closed pipe goes unsaid; a full disk is still an error.
    #[test]
    fn only_a_closed_pipe_is_quiet() {
        use std::io::{Error, ErrorKind};
        assert!(quiet_on_closed_pipe(Err(Error::from(ErrorKind::BrokenPipe))).is_ok());
        assert!(quiet_on_closed_pipe(Ok(())).is_ok());
        assert_eq!(
            quiet_on_closed_pipe(Err(Error::from(ErrorKind::StorageFull)))
                .unwrap_err()
                .kind(),
            ErrorKind::StorageFull
        );
    }

    #[test]
    fn dump_stops_on_a_closed_pipe() {
        struct Closed(usize);
        impl std::io::Write for Closed {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                self.0 += 1;
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let snap = rush_fleet::Snapshot {
            agents: vec![Default::default(), Default::default()],
            ..Default::default()
        };
        let mut w = Closed(0);
        let r = dump_to(&mut w, &snap, 0, Default::default());
        assert_eq!(r.unwrap_err().kind(), std::io::ErrorKind::BrokenPipe);
        assert_eq!(w.0, 1);
    }

    #[test]
    fn dump_lines_line_up() {
        let mut a = rush_core::agent::Agent::default();
        a.job.id = "39f8a973".into();
        a.job.state = rush_core::agent::State::Idle;
        a.display_name = "39f8a973-d4".into();
        a.spend.cost = 0.91;
        let l = dump_line(&a, 0);
        assert_eq!(
            l,
            "39f8a973 idle     39f8a973-d4                                 0.0%       0M     0.91        0s     0s 0 prs"
        );
    }

    #[test]
    fn proc_and_account_lines() {
        let r = rush_fleet::ProcRow {
            pid: 812,
            role: rush_fleet::Role::Daemon,
            label: "daemon".into(),
            cpu: 1.25,
            mem: 48 << 20,
            procs: 3,
            ..Default::default()
        };
        assert_eq!(
            proc_line(&r),
            "proc    812 role=1 daemon                                     1.2%      48M n=3"
        );
        let mut av = rush_fleet::AccountView::default();
        av.folder.name = "default".into();
        av.live = 2;
        av.agents = 9;
        av.spend = 12.345;
        av.quota.windows.push(rush_core::usage::Window {
            label: "5h".into(),
            percent: 41.6,
            ..Default::default()
        });
        assert_eq!(
            account_line(&av),
            "account default daemon=false live=2 agents=9 spend=$12.35 today=$0.00 5h=42%"
        );
    }

    /// rush open's arguments as Go's idAndFlags takes them.
    #[test]
    fn open_takes_an_id_and_hosted() {
        let a = |s: &[&str]| {
            open_id(&s.iter().map(|s| s.to_string()).collect::<Vec<_>>()).map(|o| o.id)
        };
        for (args, want) in [
            (&["s1"][..], Ok("s1")),
            (&["s1", "--hosted"], Ok("s1")),
            (&["--hosted", "s1"], Ok("s1")),
            (&["-hosted=false", "s1"], Ok("s1")),
            (&[], Err("usage: rush session open <id>")),
            (&["--hosted"], Err("usage: rush session open <id>")),
            (
                &["s1", "--wide"],
                Err("flag provided but not defined: -wide"),
            ),
            (
                &["s1", "--hosted=maybe"],
                Err("invalid boolean value \"maybe\" for -hosted: parse error"),
            ),
        ] {
            assert_eq!(
                a(args),
                want.map(str::to_string).map_err(str::to_string),
                "{args:?}"
            );
        }
    }

    /// --bare, after the id or before it, with --hosted or without: on
    /// alone or set true, off when set false or not given.
    #[test]
    fn open_takes_bare() {
        let a = |s: &[&str]| open_id(&s.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let open = |bare| {
            Ok(Open {
                id: "s1".into(),
                bare,
            })
        };
        for (args, want) in [
            (&["s1"][..], open(false)),
            (&["s1", "--hosted"], open(false)),
            (&["s1", "--hosted", "--bare"], open(true)),
            (&["s1", "--bare", "--hosted"], open(true)),
            (&["--hosted", "--bare", "s1"], open(true)),
            (&["-bare", "s1"], open(true)),
            (&["s1", "--bare=true"], open(true)),
            (&["s1", "--bare=1"], open(true)),
            (&["s1", "--bare=false"], open(false)),
            (&["s1", "--bare=0"], open(false)),
            (
                &["--bare"],
                Err("usage: rush session open <id>".to_string()),
            ),
            (
                &["s1", "--bare=maybe"],
                Err("invalid boolean value \"maybe\" for -bare: parse error".to_string()),
            ),
            (
                &["s1", "--barely"],
                Err("flag provided but not defined: -barely".to_string()),
            ),
        ] {
            assert_eq!(a(args), want, "{args:?}");
        }
    }

    /// The rush that leads takes the lock, and says so when another holds
    /// it; one that follows, or runs over SSH, never asks for it, so the
    /// Rust rush runs beside the Go one (main.go:239-248).
    #[test]
    fn only_the_rush_that_leads_takes_the_lock() {
        use std::io::{BufRead, Write};
        let dir = rush_state::instances::dir();
        std::fs::create_dir_all(&dir).unwrap();
        // Another rush (the Go one, say) holds it, in a process of its
        // own: held from this process, a child another test was starting
        // could keep the lock after the test let it go. lockf holds the
        // file's flock until its cat's stdin closes.
        let p = dir.join("lock");
        let mut other = std::process::Command::new("/usr/bin/lockf")
            .args(["-k", "-t", "0"])
            .arg(&p)
            .args(["/bin/sh", "-c", "echo held; exec /bin/cat"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut held = String::new();
        std::io::BufReader::new(other.stdout.take().unwrap())
            .read_line(&mut held)
            .unwrap();
        assert_eq!(held, "held\n");
        std::fs::write(&p, "4242").unwrap();
        let err = lead_lock(false, false).unwrap_err();
        assert_eq!(
            err,
            format!(
                "rush is already running (pid 4242) on {}: one runs at a time, as it switches logins and restarts sessions for all of them. Use that one, or quit it first.",
                rush_state::dir().display()
            )
        );
        assert_eq!(
            lead_lock(true, false),
            Ok(()),
            "a rush that follows takes no lock"
        );
        assert_eq!(lead_lock(false, true), Ok(()), "over SSH it follows too");
        // Let go, the rush that leads takes it and writes its pid.
        let mut stdin = other.stdin.take().unwrap();
        stdin.flush().unwrap();
        drop(stdin);
        assert!(other.wait().unwrap().success());
        assert_eq!(lead_lock(false, false), Ok(()));
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            std::process::id().to_string()
        );
    }

    /// A session that isn't there isn't opened: no view starts.
    #[test]
    fn open_needs_the_session() {
        let reg = rush_core::adapter::Registry::new();
        let s = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            open_hosted(&reg, &s(&["nope"])),
            Err("session nope not found".into())
        );
        assert_eq!(
            open_hosted(&reg, &s(&["../x"])),
            Err("session ../x not found".into())
        );
    }
}

// Every test runs in a throwaway home (rush-testenv).
#[cfg(test)]
rush_testenv::sandboxed!();
