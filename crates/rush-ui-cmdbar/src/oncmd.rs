//! #on starts an agent on another machine's rush (a peer of rush remote
//! add): `#on MACHINE [folder] [agent=KIND] task…`. One POST of what rush
//! session --on MACHINE start sends, never retried; every way it fails
//! puts the command back in the box. `#on MACHINE` alone goes to that
//! machine (heads.rs), and with one picked the box starts agents there
//! with no command at all (Rust-only). Port of internal/ui/oncmd.go (onStart
//! :30, onCommand :60, onBack :115).

use crate::frame::Out;
use crate::frame::editor::Editor;
use crate::frame::keys::KeepBox;
use crate::model::Model;
use rush_ui_base::heads::{Head, HeadStart, Heads, Pick};

/// What #on sends: the folder (the machine's own, ~ by default), the
/// agent, and the task.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StartRequest {
    pub cwd: String,
    pub agent: String,
    pub prompt: String,
    pub model: String,
    pub effort: String,
}

/// Reads #on's argument against the machines kept (onStart): the machine
/// named and what to start there, or what's wrong with it.
pub fn on_start(peers: &[&str], arg: &str) -> Result<(String, StartRequest), String> {
    let arg = arg.trim();
    let (name, rest) = arg.split_once(' ').unwrap_or((arg, ""));
    if name.is_empty() {
        return Err("#on MACHINE [folder] [agent=KIND] task".into());
    }
    let Some(p) = peers.iter().find(|p| p.eq_ignore_ascii_case(name)) else {
        return Err(format!("no machine {name} · #connect adds one"));
    };
    let mut req = StartRequest {
        cwd: "~".into(),
        ..Default::default()
    };
    let mut rest = rest.trim().to_string();
    let first = |r: &str| {
        let (w, after) = r.split_once(' ').unwrap_or((r, ""));
        (w.to_string(), after.trim().to_string())
    };
    let (w, after) = first(&rest);
    if w.starts_with('/') || w == "~" || w.starts_with("~/") {
        req.cwd = w;
        rest = after;
    }
    let (w, after) = first(&rest);
    if let Some(k) = w.strip_prefix("agent=") {
        req.agent = k.to_string();
        rest = after;
    }
    if rest.is_empty() {
        return Err(format!("#on {name}: say what the agent should do"));
    }
    req.prompt = rest;
    Ok((p.to_string(), req))
}

/// Puts draft back in the Agents box if nothing has been typed there
/// since; whether it did (onBack).
pub fn on_back(m: &mut Model, draft: &str) -> bool {
    if !m.input.is_empty() {
        return false;
    }
    m.input.insert_str(draft);
    true
}

/// A start on another machine waiting for its answer (onBusy).
#[derive(Default)]
pub struct OnBusy(pub bool);

const WAITING: &str =
    "a start on another machine is still waiting: wait for it before sending another";

/// #on typed: read against the machines kept, then sent off the UI
/// thread (onCommand).
pub fn on_command(m: &mut Model, arg: &str) -> Out {
    let draft = format!("#on {arg}").trim().to_string();
    if m.kept::<OnBusy>().0 {
        on_back(m, &draft);
        m.flash_err(WAITING);
        return Out::Draw;
    }
    let cfg = match rush_remote::load_config() {
        Ok(c) => c,
        Err(e) => {
            on_back(m, &draft);
            m.fail(&e);
            return Out::Draw;
        }
    };
    // A machine alone goes to it; none is all of them again.
    let word = arg.trim();
    let go = match word.to_lowercase().as_str() {
        "" | "all" => Some(Pick::All),
        "here" => Some(Pick::Here),
        w => cfg
            .peers
            .iter()
            .find(|p| p.name.to_lowercase() == w)
            .map(|p| Pick::Head(p.name.clone())),
    };
    if let Some(p) = go {
        if cfg.peers.is_empty() {
            m.flash_err("no other machine yet · rush remote add NAME URL TOKEN adds one");
            return Out::Draw;
        }
        note_heads(m, heads_of(&cfg));
        m.pick_head(p);
        return Out::Draw;
    }
    let names: Vec<&str> = cfg.peers.iter().map(|p| p.name.as_str()).collect();
    let (name, req) = match on_start(&names, arg) {
        Ok(v) => v,
        Err(e) => {
            on_back(m, &draft);
            m.fail(&e);
            return Out::Draw;
        }
    };
    let draft = Draft::text(&draft);
    start(m, &cfg, &name, req, draft)
}

/// Every machine added, and whether its agents are being followed.
fn heads_of(cfg: &rush_remote::Config) -> (String, Vec<Head>) {
    let here = if cfg.name.is_empty() {
        rush_remote::config::hostname()
    } else {
        cfg.name.clone()
    };
    let heads = cfg
        .peers
        .iter()
        .map(|p| Head {
            name: p.name.clone(),
            up: rush_remote::attach::following(p),
        })
        .collect();
    (here, heads)
}

fn note_heads(m: &mut Model, (here, heads): (String, Vec<Head>)) -> bool {
    let h = m.kept::<Heads>();
    if h.here == here && h.heads == heads {
        return false;
    }
    if let Pick::Head(n) = &h.pick
        && !heads.iter().any(|x| &x.name == n)
    {
        h.pick = Pick::All; // taken away while it was picked
    }
    (h.here, h.heads) = (here, heads);
    true
}

/// When the machines were last read, and whether they're to be read again.
#[derive(Default)]
struct ReadAt(rush_core::time::Ms, bool);

/// Looks again in a while, with nothing else happening: a machine just
/// reached is said to be within seconds, one lost soon after.
fn look_again(m: &mut Model) {
    let Some(up) = m
        .heads()
        .filter(|h| !h.heads.is_empty())
        .map(|h| h.heads.iter().all(|x| x.up))
    else {
        return;
    };
    if m.sender().is_none() || std::mem::replace(&mut m.kept::<ReadAt>().1, true) {
        return;
    }
    let wait = std::time::Duration::from_secs(if up { 10 } else { 2 });
    m.after(wait, |m| {
        let r = m.kept::<ReadAt>();
        (r.0, r.1) = (0, false);
        follow_heads(m);
        Out::Idle
    });
}

/// Opens the agent just started on another machine, once it's a row and
/// unless you've gone on to something else.
fn open_awaited(m: &mut Model) {
    let Some(id) = m.kept::<Awaited>().0.clone() else {
        return;
    };
    let Some(key) = m
        .agents
        .iter()
        .find(|a| !a.peer.is_empty() && a.job.id == id)
        .map(|a| a.key.clone())
    else {
        return;
    };
    m.kept::<Awaited>().0 = None;
    if m.session.is_none() && m.input.is_empty() && !m.on_place() && m.sheet.is_none() {
        super::bar::go_agent(m, &key);
    }
}

/// The machines added, read again with the fleet: off the UI thread, and
/// at most every few seconds.
pub fn follow_heads(m: &mut Model) {
    open_awaited(m);
    // The one picked is asked what it has, once, so the box can say what
    // it starts.
    if let Some(n) = m.picked_head().map(str::to_string)
        && m.sender().is_some()
    {
        let s = m.kept::<Heads>().start(&n);
        if s.agents.is_empty() && !s.asking && s.err.is_empty() {
            super::headsheet::read(m, &n, "");
        }
    }
    if m.ext.calls.hosted_id()(m).is_some() || m.now - m.kept::<ReadAt>().0 < 3_000 {
        return;
    }
    m.kept::<ReadAt>().0 = m.now;
    m.later(
        || rush_remote::load_config().map(|c| heads_of(&c)),
        |m, r| {
            let new = r.is_ok_and(|h| note_heads(m, h));
            look_again(m);
            if !new {
                return Out::Idle;
            }
            m.rebuild();
            Out::Draw
        },
    );
}

/// What's sent, to put back whole if it isn't taken.
#[derive(Clone, Default)]
pub struct Draft(Editor);

impl Draft {
    pub fn text(s: &str) -> Draft {
        let mut e = Editor::default();
        e.insert_str(s);
        Draft(e)
    }

    fn string(&self) -> String {
        self.0.string()
    }

    /// Back in the Agents box if nothing has been typed there since;
    /// whether it went.
    fn back(&self, m: &mut Model) -> bool {
        if !m.input.is_empty() {
            return false;
        }
        m.input = self.0.clone();
        true
    }
}

/// A task sent from the box with a head picked starts there, as its New
/// session sheet has it. What can't be sent stays in the box.
pub fn submit(m: &mut Model, text: &str) -> Out {
    let Some(name) = m.picked_head().map(str::to_string) else {
        return Out::Pass;
    };
    let s = m.heads().and_then(|h| h.start_of(&name)).cloned();
    if !there(m, &name, &s.unwrap_or_default(), text) {
        m.kept::<KeepBox>().0 = true;
    }
    Out::Draw
}

/// Sends text to machine name to start as s; whether it went.
fn there(m: &mut Model, name: &str, s: &HeadStart, text: &str) -> bool {
    if m.kept::<OnBusy>().0 {
        m.flash_err(WAITING);
        return false;
    }
    let cfg = match rush_remote::load_config() {
        Ok(c) => c,
        Err(e) => {
            m.fail(&e);
            return false;
        }
    };
    if !m.imgs.path.is_empty() {
        m.flash_err(IMAGES);
        return false;
    }
    let req = StartRequest {
        cwd: m.head_dir(name),
        agent: s.agent.clone(),
        prompt: text.to_string(),
        model: s.model.clone(),
        effort: s.effort.clone(),
    };
    let draft = Draft(m.input.clone());
    start(m, &cfg, name, req, draft);
    true
}

/// With another machine picked, the commands that say what an agent
/// starts as are about that machine's, never this one's.
pub fn there_first(m: &mut Model, name: &str, arg: &str) -> Out {
    if m.session.is_some() || !matches!(name, "new" | "with" | "use" | "model" | "effort") {
        return Out::Pass;
    }
    let Some(n) = m.picked_head().map(str::to_string) else {
        return Out::Pass;
    };
    let s = m
        .heads()
        .and_then(|h| h.start_of(&n))
        .cloned()
        .unwrap_or_default();
    if !arg.is_empty() && s.agents.is_empty() {
        super::headsheet::read(m, &n, "");
        m.flash_err(&format!(
            "{n} hasn't said what it has yet: try again in a moment"
        ));
        return Out::Draw;
    }
    let (as_, task) = super::headsheet::parse_new(&s, arg);
    let same = (&as_.agent, &as_.model, &as_.effort) == (&s.agent, &s.model, &s.effort);
    if !task.is_empty() && name == "new" {
        // Once, as #new is: what's picked for the next one stays.
        if there(m, &n, &as_, &task) {
            m.input.clear_sent();
        }
        return Out::Draw;
    }
    if !task.is_empty() {
        let w = task.split_whitespace().next().unwrap_or("");
        m.flash_err(&format!("{n} has no harness, model or effort called {w}"));
        return Out::Draw;
    }
    m.input.clear_sent();
    let kind = as_.kind().to_string();
    *m.kept::<Heads>().start(&n) = as_;
    if same {
        return super::headsheet::open(m, &n);
    }
    super::headsheet::read(m, &n, &kind);
    let w = m
        .heads()
        .and_then(|h| h.start_of(&n))
        .map(HeadStart::words)
        .unwrap_or_default();
    m.flash(&format!("the next session on {n} starts as {w}"));
    Out::Draw
}

/// ⌥e takes the next machine; with one picked, what opens the New session
/// sheet opens that machine's.
pub fn keys(m: &mut Model, k: &crate::frame::Press) -> Out {
    let free = m.sheet.is_none() && m.confirm.is_none() && m.session.is_none() && !m.on_place();
    if !free || m.heads().is_none() {
        return Out::Pass;
    }
    match k.s.as_str() {
        "alt+e" => {
            let p = m.kept::<Heads>().next();
            m.pick_head(p);
            Out::Draw
        }
        "alt+m" | "shift+tab" => match m.picked_head().map(str::to_string) {
            Some(n) => super::headsheet::open(m, &n),
            None => Out::Pass,
        },
        _ => Out::Pass,
    }
}

const IMAGES: &str = "images aren't sent to another machine yet: remove them or start here";

/// Starts req on the machine called name (onCommand).
fn start(
    m: &mut Model,
    cfg: &rush_remote::Config,
    name: &str,
    req: StartRequest,
    draft: Draft,
) -> Out {
    let Some(p) = cfg.peer(name) else {
        draft.back(m);
        m.fail(&format!("no machine {name} · #connect adds one"));
        return Out::Draw;
    };
    if !m.imgs.path.is_empty() {
        draft.back(m);
        m.flash_err(IMAGES);
        return Out::Draw;
    }
    m.kept::<OnBusy>().0 = true;
    m.flash(&format!("starting on {}…", p.name));
    let req = rush_remote::StartRequest {
        cwd: req.cwd,
        agent: req.agent,
        prompt: req.prompt,
        model: req.model,
        effort: req.effort,
        ..Default::default()
    };
    m.later(
        move || {
            let r = rush_remote::client::start_on(&p, &req);
            let attached = r.is_ok() && rush_remote::attach::following(&p);
            (p.name, r, attached)
        },
        move |m, (machine, r, attached)| on_done(m, &draft, &machine, r, attached),
    );
    Out::Draw
}

/// An agent started on another machine, opened once the list has it.
#[derive(Default)]
struct Awaited(Option<String>);

/// A start on another machine answered (onCommand's callback): said, and
/// the fleet read again for the new session; failed, the command back in
/// the box if nothing's been typed since.
pub fn on_done(
    m: &mut Model,
    draft: &Draft,
    machine: &str,
    r: Result<rush_remote::Session, String>,
    attached: bool,
) -> Out {
    m.kept::<OnBusy>().0 = false;
    match r {
        Err(e) => {
            let back = draft.back(m);
            if e.contains(rush_remote::client::MAYBE_STARTED) {
                m.fail(&format!("{e} · check the list before sending it again"));
            } else if back {
                m.fail(&format!("{e} · your command is back in the box"));
            } else {
                m.fail(&format!("{e} · your command: {}", draft.string()));
            }
        }
        Ok(s) => {
            let mut text = format!("started {} on {machine}", s.info.name);
            if !attached {
                text.push_str(&format!(" · it lists here once {machine} answers"));
            }
            m.flash(&text);
            m.kept::<Awaited>().0 = Some(rush_remote::attach::local_id(machine, &s.info.id, 0));
            m.kept::<crate::worker::FleetIn>().refresh();
        }
    }
    Out::Draw
}
