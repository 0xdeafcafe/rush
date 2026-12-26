//! #on starts an agent on another machine's rush (a peer of rush remote
//! add): `#on MACHINE [folder] [agent=KIND] task…`. One POST of what rush
//! session --on MACHINE start sends, never retried; every way it fails
//! puts the command back in the box. `#on MACHINE` alone goes to that
//! machine (heads.rs), and with one picked the box starts agents there
//! with no command at all (Rust-only). Port of internal/ui/oncmd.go (onStart
//! :30, onCommand :60, onBack :115).

use crate::frame::Out;
use crate::model::Model;
use rush_ui_base::heads::{Head, Heads, Pick};

/// What #on sends: the folder (the machine's own, ~ by default), the
/// agent, and the task.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StartRequest {
    pub cwd: String,
    pub agent: String,
    pub prompt: String,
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
        return Err(format!("no machine {name} · rush remote add it first"));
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

/// #on typed: read against the machines kept, then sent off the UI
/// thread (onCommand).
pub fn on_command(m: &mut Model, arg: &str) -> Out {
    let draft = format!("#on {arg}").trim().to_string();
    if m.kept::<OnBusy>().0 {
        on_back(m, &draft);
        m.flash_err(
            "a start on another machine is still waiting: wait for it before sending another",
        );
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
            up: rush_remote::client::attached(&p.name),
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

/// When the machines were last read.
#[derive(Default)]
struct ReadAt(rush_core::time::Ms);

/// The machines added, read again with the fleet: off the UI thread, and
/// at most every few seconds.
pub fn follow_heads(m: &mut Model) {
    if m.ext.calls.hosted_id()(m).is_some() || m.now - m.kept::<ReadAt>().0 < 3_000 {
        return;
    }
    m.kept::<ReadAt>().0 = m.now;
    m.later(
        || rush_remote::load_config().map(|c| heads_of(&c)),
        |m, r| {
            if !r.is_ok_and(|h| note_heads(m, h)) {
                return Out::Idle;
            }
            m.rebuild();
            Out::Draw
        },
    );
}

/// A task sent from the box with a head picked starts there, in the
/// project last worked in on it.
pub fn submit(m: &mut Model, text: &str) -> Out {
    let Some(name) = m.picked_head().map(str::to_string) else {
        return Out::Pass;
    };
    let draft = m.input.string();
    let cfg = match rush_remote::load_config() {
        Ok(c) => c,
        Err(e) => {
            m.fail(&e);
            return Out::Draw;
        }
    };
    let req = StartRequest {
        cwd: m.head_dir(&name),
        agent: String::new(),
        prompt: text.to_string(),
    };
    start(m, &cfg, &name, req, draft)
}

/// Starts req on the machine called name (onCommand).
fn start(
    m: &mut Model,
    cfg: &rush_remote::Config,
    name: &str,
    req: StartRequest,
    draft: String,
) -> Out {
    let Some(p) = cfg.peer(name) else {
        on_back(m, &draft);
        m.fail(&format!("no machine {name} · rush remote add it first"));
        return Out::Draw;
    };
    if !m.imgs.path.is_empty() {
        on_back(m, &draft);
        m.flash_err("images aren't sent to another machine yet: remove them or start here");
        return Out::Draw;
    }
    let note = if crate::accounts::peek(m).start_over.is_some() {
        " · your start options aren't used there"
    } else {
        ""
    };
    m.kept::<OnBusy>().0 = true;
    m.flash(&format!("starting on {}…", p.name));
    let req = rush_remote::StartRequest {
        cwd: req.cwd,
        agent: req.agent,
        prompt: req.prompt,
        ..Default::default()
    };
    m.later(
        move || {
            let r = rush_remote::client::start_on(&p, &req);
            let attached = r.is_ok() && rush_remote::client::attached(&p.name);
            (p.name, r, attached)
        },
        move |m, (machine, r, attached)| on_done(m, &draft, note, &machine, r, attached),
    );
    Out::Draw
}

/// A start on another machine answered (onCommand's callback): said, and
/// the fleet read again for the new session; failed, the command back in
/// the box if nothing's been typed since.
pub fn on_done(
    m: &mut Model,
    draft: &str,
    note: &str,
    machine: &str,
    r: Result<rush_remote::Session, String>,
    attached: bool,
) -> Out {
    m.kept::<OnBusy>().0 = false;
    match r {
        Err(e) => {
            let back = on_back(m, draft);
            if e.contains(rush_remote::client::MAYBE_STARTED) {
                m.fail(&format!("{e} · check the list before sending it again"));
            } else if back {
                m.fail(&format!("{e} · your command is back in the box"));
            } else {
                m.fail(&format!("{e} · your command: {draft}"));
            }
        }
        Ok(s) => {
            let mut text = format!("started {} on {machine}{note}", s.info.name);
            if !attached {
                text.push_str(&format!(" · rush remote attach {machine} shows it here"));
            }
            m.flash(&text);
            m.kept::<crate::worker::FleetIn>().refresh();
        }
    }
    Out::Draw
}
