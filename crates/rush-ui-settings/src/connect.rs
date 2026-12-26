//! #connect, and Settings › Remote › Other machines: adds another
//! machine's rush by the link its Pair a device shows, and takes one away.
//! Its agents then list here, and start from here, while they run there.
//! Rust-only.

use std::rc::Rc;

use rush_core::text::Line;
use rush_remote::Ctx;
use rush_remote::connect::{connect, connect_signed, disconnect, parse_link};
use rush_remote::oidc;

use super::State;
use super::form::{Section, Setting};
use crate::frame::sheet::{Sheet, sheet_title, text_field};
use crate::frame::{Out, Press};
use crate::model::Model;
use crate::style::*;

/// A machine added, as last read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Machine {
    pub name: String,
    pub url: String,
    /// Its agents are being followed now.
    pub up: bool,
}

/// Asks for a machine's link; the code by itself when the link had none.
pub struct ConnectSheet {
    /// What's typed: the link, then the code once at has the address.
    #[doc(hidden)]
    pub text: Vec<char>,
    #[doc(hidden)]
    pub at: String,
    #[doc(hidden)]
    pub busy: bool,
    #[doc(hidden)]
    pub err: String,
    /// The address that signs you in with your own provider too: enter
    /// with no code does. Most have none, and it's never said.
    #[doc(hidden)]
    pub signs_in: String,
    /// The site your browser is on for it, and the page there.
    #[doc(hidden)]
    pub site: (String, String),
    /// Ends the wait for your browser, as the sheet goes.
    going: Going,
}

/// A wait for the browser, ended when it's dropped.
struct Going(Ctx);

impl Drop for Going {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// #connect [link]: adds the machine it's for, or asks for it.
pub fn command(m: &mut Model, arg: &str) -> Out {
    open(m);
    if let Some(s) = m.sheet_as::<ConnectSheet>()
        && !arg.trim().is_empty()
    {
        s.text = arg.trim().chars().collect();
        send(m);
    }
    Out::Draw
}

pub fn open(m: &mut Model) {
    m.open_sheet(Box::new(ConnectSheet {
        text: Vec::new(),
        at: String::new(),
        busy: false,
        err: String::new(),
        signs_in: String::new(),
        site: Default::default(),
        going: Going(Ctx::new()),
    }));
}

/// Takes what's typed: asks for the code when there's none yet, else signs
/// in there, off the UI.
fn send(m: &mut Model) {
    let Some(s) = m.sheet_as::<ConnectSheet>() else {
        return;
    };
    let next = s.take();
    go(m, next);
}

/// What enter does next.
enum Next {
    /// Nothing to send yet.
    Wait,
    /// An address by itself: whether it has a provider is asked meanwhile.
    Look(String),
    Code(String, String),
    /// Your browser, at the address's provider.
    Browser(String, Ctx),
}

fn go(m: &mut Model, next: Next) {
    match next {
        Next::Wait => {}
        Next::Look(at) => {
            // With no loop (tests, --render) nothing is asked of anyone.
            if m.sender().is_some() {
                m.later(
                    move || oidc::has(&at).then_some(at),
                    |m, at| match (m.sheet_as::<ConnectSheet>(), at) {
                        (Some(s), Some(at)) => {
                            s.signs_in = at;
                            Out::Draw
                        }
                        _ => Out::Idle,
                    },
                );
            }
        }
        Next::Code(at, code) => m.later(
            move || {
                let r = connect(&at, &code);
                (at, r)
            },
            |m, (at, r)| came(m, &at, r),
        ),
        Next::Browser(at, ctx) => m.later(
            move || {
                let r = oidc::start(&at);
                (at, ctx, r)
            },
            |m, (at, ctx, r)| match r {
                // Closed meanwhile: no browser opens.
                _ if ctx.done() => Out::Idle,
                Ok(Some(asked)) => {
                    if let Some(s) = m.sheet_as::<ConnectSheet>() {
                        s.site = (asked.site(), asked.page.clone());
                    }
                    crate::plugins::open_url(&asked.page);
                    m.later(
                        move || {
                            let r = asked.wait(&ctx).and_then(|got| connect_signed(&at, got));
                            (at, ctx, r)
                        },
                        |m, (at, ctx, r)| {
                            if ctx.done() && r.is_err() {
                                return Out::Idle;
                            }
                            came(m, &at, r)
                        },
                    );
                    Out::Draw
                }
                Ok(None) => came(m, &at, Err("it needs the code shown there".into())),
                Err(e) => came(m, &at, Err(e)),
            },
        ),
    }
}

fn came(m: &mut Model, at: &str, r: Result<(String, bool), String>) -> Out {
    super::remote::changed(m);
    match r {
        Ok((name, left)) => {
            if m.sheet_as::<ConnectSheet>().is_some() {
                m.sheet = None;
            }
            if left {
                m.flash(&format!(
                    "connected to {name} · its Devices still list this machine's earlier sign-in: unpair it there"
                ));
            } else {
                m.flash(&format!(
                    "connected to {name} · its agents list here in a moment · ctrl+] e shows only its"
                ));
            }
        }
        Err(e) => match m.sheet_as::<ConnectSheet>() {
            // The address stays: a code works once, so only it is asked
            // for again.
            Some(s) => {
                (s.busy, s.at, s.err) = (false, at.into(), e);
                s.site = Default::default();
            }
            None => m.flash_err(&format!("not connected: {e}")),
        },
    }
    Out::Draw
}

impl ConnectSheet {
    fn take(&mut self) -> Next {
        if self.busy {
            return Next::Wait;
        }
        let typed: String = self.text.iter().collect();
        let (at, code) = if self.at.is_empty() || typed.contains("://") {
            parse_link(&typed)
        } else {
            (self.at.clone(), parse_link(&format!("x {typed}")).1)
        };
        self.err.clear();
        if at.is_empty() {
            self.err = "paste the link first".into();
            return Next::Wait;
        }
        self.at.clone_from(&at);
        self.text.clear();
        if !code.is_empty() {
            self.busy = true;
            return Next::Code(at, code);
        }
        // Only what was offered: never a browser out of nowhere.
        if typed.is_empty() && self.signs_in == at {
            self.busy = true;
            return Next::Browser(at, self.going.0.clone());
        }
        Next::Look(at)
    }
}

impl Sheet for ConnectSheet {
    fn width(&self, _m: &Model) -> usize {
        72
    }

    fn body(&mut self, _m: &Model, w: usize, _h: usize) -> Vec<Line> {
        let mut out = vec![
            sheet_title("Connect a machine", "its agents here, running there", w),
            Line::new(),
        ];
        for s in [
            "On the other machine, in rush: Settings › Remote › Pair a device, then ctrl+y copies its link.",
            "It works once, and that machine can end it under Devices.",
        ] {
            out.extend(wrap(s, w).into_iter().map(|l| line([sp(l, DIM)])));
        }
        out.push(Line::new());
        let (label, hint) = if self.at.is_empty() {
            ("link  ", "paste it here")
        } else {
            out.push(line([sp("at    ", SUB), plain(self.at.clone())]));
            if !self.signs_in.is_empty() && self.signs_in == self.at {
                ("code  ", "or press enter to sign in in your browser")
            } else {
                ("code  ", "the code shown there")
            }
        };
        if !self.site.0.is_empty() {
            out.push(line([sp(
                format!("sign in at {} in your browser…", self.site.0),
                DIM,
            )]));
        } else if self.busy {
            out.push(line([sp("signing in…", DIM)]));
        } else {
            let mut l = line([sp(label, SUB)]);
            join(
                &mut l,
                text_field(&self.text, self.text.len(), true, hint, w.saturating_sub(6)),
            );
            out.push(l);
        }
        if !self.err.is_empty() {
            out.push(Line::new());
            out.extend(wrap(&self.err, w).into_iter().map(|l| line([sp(l, RED)])));
        }
        out.push(Line::new());
        out.push(if self.site.0.is_empty() {
            keys_fit(w, &[("enter", "connect"), ("esc", "close")])
        } else {
            keys_fit(w, &[("ctrl+y", "copy the page's link"), ("esc", "stop")])
        });
        out
    }

    fn key(&mut self, m: &mut Model, k: &Press) -> Out {
        match k.s.as_str() {
            "esc" | "ctrl+c" => return Out::Close,
            "enter" => {
                // The sheet is out of the model while it has the key.
                let next = self.take();
                go(m, next);
            }
            "ctrl+y" if !self.site.1.is_empty() => m.copy_text(self.site.1.clone()),
            "backspace" if !self.busy => {
                if self.text.pop().is_none() {
                    // Back to the address, to put it right.
                    self.text = std::mem::take(&mut self.at).chars().collect();
                }
            }
            "ctrl+u" if !self.busy => self.text.clear(),
            _ => match k.text() {
                Some(c) if !self.busy && !c.is_control() => self.text.push(c),
                _ => return Out::Idle,
            },
        }
        Out::Draw
    }

    fn paste(&mut self, _m: &mut Model, text: &str) -> Out {
        if !self.busy {
            self.text
                .extend(text.trim().chars().filter(|c| !c.is_control()));
        }
        Out::Draw
    }
}

/// The machines added, each with x twice to take it away, and a way to add
/// one.
pub fn section(all: &[Machine], going: &str, attach: Setting) -> Section {
    let mut rows: Vec<Setting> = all.iter().map(|p| row(p, going)).collect();
    rows.push(Setting {
        label: "Connect a machine".into(),
        value: "by the link its Pair a device shows".into(),
        about: Some(Rc::new(|| {
            (
                "Connect a machine".into(),
                "Its agents list in this rush beside your own, and you start, read and answer them from here while they run there. On the Agents screen, ctrl+] e shows one machine's. #connect does it from anywhere.".into(),
                String::new(),
            )
        })),
        key: Some(Rc::new(|m, s| {
            if s != "enter" {
                return Out::Pass;
            }
            open(m);
            Out::Draw
        })),
        keys: vec!["enter".into(), "connect one".into()],
        ..Setting::default()
    });
    if !all.is_empty() {
        rows.push(attach);
    }
    Section {
        title: "Other machines".into(),
        note: "their agents in this rush · x takes one away".into(),
        rows,
        ..Section::default()
    }
}

fn row(p: &Machine, going: &str) -> Setting {
    let said = if going == p.name {
        line([sp("x again to take it away", RED)])
    } else if p.up {
        line([sp("● connected", GREEN)])
    } else {
        line([sp("○ not answering", ORANGE)])
    };
    let (about, name) = (p.clone(), p.name.clone());
    Setting {
        label: p.name.clone(),
        value: said.plain(),
        styled: said,
        about: Some(Rc::new(move || {
            (
                about.name.clone(),
                format!(
                    "Another machine's rush, at {}. Taken away, its agents run on there and no longer list here.",
                    about.url
                ),
                String::new(),
            )
        })),
        key: Some(Rc::new(move |m, s| {
            let st = &mut m.kept::<State>().remote;
            if s != "x" {
                st.unpairing.clear();
                return Out::Pass;
            }
            if st.unpairing != name {
                st.unpairing.clone_from(&name);
                return Out::Draw;
            }
            st.unpairing.clear();
            let name = name.clone();
            m.later(
                {
                    let name = name.clone();
                    move || disconnect(&name)
                },
                move |m, r| {
                    let (left, err) = match r {
                        Ok(left) => (left, None),
                        Err(e) => (None, Some(e)),
                    };
                    let said = match left {
                        Some(l) => format!("{name} is taken away · {l}"),
                        None => format!("{name} is taken away, and this rush signed out of it"),
                    };
                    super::remote::done(m, said, err)
                },
            );
            Out::Draw
        })),
        keys: vec!["x".into(), "take it away".into()],
        ..Setting::default()
    }
}
