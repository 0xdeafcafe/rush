//! Notifications: when a session on this machine or a peer comes to need
//! you, finishes, or fails. And the session list as a stream, so the web
//! app needn't poll.
//!
//! After Go's internal/remote/watch.go (attention :41, with ebc71a57's
//! rule that a turn leaving work running in the background isn't finished
//! :46; Watch :57) and stream.go (sessionsStream :17).

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::time::Duration;

use rush_host::Info;
use serde_json::json;

use crate::client::peer_sessions;
use crate::ctx::Ctx;
use crate::expose::fields;
use crate::http::{Request, Response};
use crate::push::Notice;
use crate::rows::{self, Sent};
use crate::server::{Server, Session, sse, sse_headers};

/// What about a session is worth a notification.
pub fn attention(i: &Info) -> &'static str {
    if !i.needs.is_empty() || i.decisions.is_some() {
        "needs you"
    } else if !i.error.is_empty() || i.lost {
        "stopped with an error"
    } else if i.state == "idle" && !i.idle_since.is_zero() && i.background.is_empty() {
        // Not while what it started in the background still runs.
        "finished"
    } else {
        ""
    }
}

/// Go's url.PathEscape, for a machine's name in a link.
fn path_escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~$&+,;=:@!'()*".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// What the watch has seen of each session: machine/id → its attention,
/// and when it went idle.
#[derive(Default)]
pub struct Seen {
    marks: HashMap<String, String>,
    first: bool,
}

/// This long without a key or the mouse, and you've left the machine.
const LEFT_AFTER: Duration = Duration::from_secs(120);

/// Whether you're at this machine: its screen unlocked, and a key or the
/// mouse used lately. Never where it can't tell, as on Linux: there every
/// notice is sent.
fn at_machine(since_input: Option<Duration>, locked: Option<bool>) -> bool {
    since_input.is_some_and(|d| d < LEFT_AFTER) && locked != Some(true)
}

/// What the phone wasn't told because you were at this machine, which tells
/// you itself. Rust-only.
#[derive(Default)]
pub struct Held(Vec<Notice>);

impl Held {
    /// What to send now, of what's new and what was held. Once you've left,
    /// that's what still waits on you or stands failed: one that finished
    /// while you were here isn't news by then.
    pub fn pass(&mut self, new: Vec<Notice>, here: bool, seen: &Seen) -> Vec<Notice> {
        // A session's newest notice is the one that counts.
        self.0
            .retain(|h| seen.stands(h) && !new.iter().any(|n| n.tag == h.tag));
        if here {
            self.0
                .extend(new.into_iter().filter(|n| n.about != "finished"));
            return Vec::new();
        }
        let mut out = std::mem::take(&mut self.0);
        out.extend(new);
        out
    }
}

/// The sessions with a run below them, however deep, that's at work.
fn busy(l: &[Session]) -> HashSet<&str> {
    let above: HashMap<&str, &str> = l
        .iter()
        .filter_map(|s| {
            let by = s.info.meta.get("spawnedBy").filter(|b| !b.is_empty())?;
            Some((s.info.id.as_str(), by.as_str()))
        })
        .collect();
    let mut out = HashSet::new();
    for s in l {
        if !s.alive || !matches!(s.info.state.as_str(), "working" | "starting") {
            continue;
        }
        let mut at = s.info.id.as_str();
        // Each once: ones that say they started each other end here too.
        while let Some(up) = above.get(at) {
            if !out.insert(*up) {
                break;
            }
            at = up;
        }
    }
    out
}

impl Seen {
    pub fn new() -> Seen {
        Seen {
            marks: HashMap::new(),
            first: true,
        }
    }

    /// Whether what n says of its session is so still.
    fn stands(&self, n: &Notice) -> bool {
        self.marks.get(&n.tag) == Some(&n.about)
    }

    /// The notices one look at lists (machine → sessions) makes. What it
    /// saw first is taken as already known.
    pub fn look(&mut self, lists: &[(String, Vec<Session>)]) -> Vec<Notice> {
        let mut out = Vec::new();
        for (m, l) in lists {
            let busy = busy(l);
            for s in l {
                // Another machine's, attached here: that machine is asked
                // itself, and one agent was two alerts.
                if !s.info.remote.is_empty() {
                    continue;
                }
                // A run's end is told to the session that started it. All
                // it can want of you is an answer.
                let m_ = |k: &str| s.info.meta.get(k).map(String::as_str);
                let run = rush_core::agent::subagent_of(m_("spawnedBy"), m_("startedFrom"));
                let a = match run {
                    Some(_) if s.alive && !s.info.needs.is_empty() => "needs you",
                    Some(_) => "",
                    // Its own turn is over, not what it put others to.
                    None => match attention(&s.info) {
                        "finished" if busy.contains(s.info.id.as_str()) => "",
                        a => a,
                    },
                };
                let key = format!("{m}/{}", s.info.id);
                let mut mark = a.to_string();
                if a == "finished" {
                    mark.push_str(&s.info.idle_since.to_string());
                }
                let was = self.marks.insert(key.clone(), mark.clone());
                if self.first
                    || (was.is_none() && a == "finished")
                    || was.as_deref() == Some(&mark)
                    || a.is_empty()
                {
                    continue;
                }
                let title = if s.info.name.is_empty() {
                    s.info.id.clone()
                } else {
                    s.info.name.clone()
                };
                out.push(Notice {
                    title,
                    body: format!("{m} · {a}"),
                    url: format!("/#/s/{}/{}", path_escape(m), s.info.id),
                    tag: key,
                    machine: m.clone(),
                    session: s.info.id.clone(),
                    about: a.into(),
                });
            }
        }
        self.first = false;
        out
    }
}

impl Server {
    /// Notifies, until ctx ends, when a session on this machine or a peer
    /// comes to need you, finishes, or fails. It looks every few seconds.
    /// While you're at this machine they're held (Held).
    pub fn watch(&self, ctx: &Ctx) {
        let Some(push) = &self.push else {
            return;
        };
        let mut seen = Seen::new();
        let mut held = Held::default();
        loop {
            let marks = rows::marks();
            let mut mine = self.sessions();
            mine.retain(|s| !marks.hid(&s.info.id));
            let mut lists = vec![(self.config.name.clone(), mine)];
            for p in &self.peers() {
                if let Ok(l) = peer_sessions(p) {
                    lists.push((p.name.clone(), l));
                }
            }
            let new = seen.look(&lists);
            let here = at_machine(
                rush_sys::idle::since_input(),
                rush_sys::idle::screen_locked(),
            );
            if here && push.subscribed() > 0 {
                for n in &new {
                    rush_events::log(
                        "push-held",
                        fields(
                            json!({ "tag": n.tag, "body": n.body, "why": "you're at this machine" }),
                        ),
                    );
                }
            }
            for n in held.pass(new, here, &seen) {
                push.send(&n);
            }
            // Not kept while it sleeps: every session's info, a thousand
            // and more, 2-3 MB (tests/listing.rs).
            drop(lists);
            // Polls lists; a host-pushed feed if 4s is too slow.
            if !ctx.sleep(Duration::from_secs(4)) {
                return;
            }
        }
    }

    /// The session list as Server-Sent Events: {"sessions":[…]} at once and
    /// whenever the list changes, and a keepalive comment every 15s. A
    /// browser's stream starts with {"me":ID}, the device it's signed in as.
    /// ?rows=1 sends rows.rs's instead, the iPhone app's list, and after the
    /// first only what's changed: a phone needn't hear every session ever
    /// started each time one of them works.
    pub(crate) fn sessions_stream(&self, r: &Request, cookie: Option<String>) -> Response {
        let me = cookie.and_then(|c| self.devs.web(&c)).map(|d| d.id);
        let ctx = r.ctx.clone();
        let slim = r.query_get("rows").as_deref() == Some("1");
        let mut resp = Response::stream(
            200,
            Box::new(move |w: &mut dyn Write| {
                if let Some(id) = me {
                    sse(
                        w,
                        Some(&serde_json::to_vec(&json!({ "me": id })).unwrap_or_default()),
                    );
                }
                // Reads the folder each second per stream.
                let mut l = rush_host::Lister::default();
                let mut last: Vec<u8> = Vec::new();
                let mut sent = Sent::default();
                let mut n = 0u64;
                if slim {
                    loop {
                        let (marks, now) = (rows::marks(), rush_state::Time::now().to_ms());
                        let rows = rows::list(&l.list_shared(), rows::up, &marks, now);
                        let ok = match sent.next(rows) {
                            Some(b) => {
                                n = 0;
                                sse(w, Some(&b))
                            }
                            // A message, not a comment: the browser can
                            // tell a machine that's gone quiet by it.
                            None if n % 15 == 14 => sse(w, Some(b"{}")),
                            None => true,
                        };
                        if !ok || !ctx.sleep(Duration::from_secs(1)) {
                            return;
                        }
                        n += 1;
                    }
                }
                loop {
                    let out: Vec<Session> = l
                        .list()
                        .into_iter()
                        .map(|info| {
                            let alive = rows::up(&info);
                            Session { info, alive }
                        })
                        .collect();
                    let ok = match serde_json::to_vec(&json!({ "sessions": out })) {
                        Ok(b) if b != last => {
                            n = 0;
                            let ok = sse(w, Some(&b));
                            last = b;
                            ok
                        }
                        _ if n % 15 == 14 => sse(w, None),
                        _ => true,
                    };
                    if !ok || !ctx.sleep(Duration::from_secs(1)) {
                        return;
                    }
                    n += 1;
                }
            }),
        );
        sse_headers(&mut resp);
        resp
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rush_host::Task;
    use rush_state::Time;

    fn s(id: &str, f: impl FnOnce(&mut Info)) -> Session {
        let mut info = Info {
            id: id.into(),
            name: format!("n{id}"),
            state: "working".into(),
            ..Info::default()
        };
        f(&mut info);
        Session { info, alive: true }
    }

    #[test]
    fn you_are_at_a_machine_you_use() {
        let secs = |n| Some(Duration::from_secs(n));
        for (input, locked, want) in [
            (secs(5), Some(false), true),
            (secs(5), None, true),
            (secs(5), Some(true), false),
            (secs(120), Some(false), false),
            (None, None, false),
        ] {
            assert_eq!(at_machine(input, locked), want, "{input:?} {locked:?}");
        }
    }

    /// The phone isn't told while you're at the machine; once you leave it's
    /// told what still waits, once.
    #[test]
    fn notices_are_held_while_you_are_here() {
        let look = |seen: &mut Seen, asks: &str, done: bool| {
            seen.look(&[(
                "mac".to_string(),
                vec![
                    s("a", |i| i.needs = asks.into()),
                    s("b", |i| {
                        if done {
                            i.state = "idle".into();
                            i.idle_since = Time::from_ms(1_000_000);
                        }
                    }),
                ],
            )])
        };
        let tags = |l: Vec<Notice>| l.into_iter().map(|n| n.tag).collect::<Vec<_>>();
        for (answered, want) in [(false, vec!["mac/a"]), (true, vec![])] {
            let (mut seen, mut held) = (Seen::new(), Held::default());
            look(&mut seen, "", false);
            let new = look(&mut seen, "permission", true);
            assert_eq!(new.len(), 2);
            assert!(held.pass(new, true, &seen).is_empty(), "you're here");
            let new = look(&mut seen, if answered { "" } else { "permission" }, true);
            assert_eq!(tags(held.pass(new, false, &seen)), want);
            assert!(held.pass(vec![], false, &seen).is_empty(), "told once");
        }
        // Away all along: both, at once.
        let (mut seen, mut held) = (Seen::new(), Held::default());
        look(&mut seen, "", false);
        let new = look(&mut seen, "permission", true);
        assert_eq!(tags(held.pass(new, false, &seen)), ["mac/a", "mac/b"]);
    }

    /// An attached session is told of once, as its own machine's.
    #[test]
    fn an_attached_session_is_told_of_once() {
        let lists = |needs: &str| {
            vec![
                (
                    "mac".to_string(),
                    vec![s("l1", |i| {
                        i.remote = "box".into();
                        i.remote_id = "r1".into();
                        i.needs = needs.into();
                    })],
                ),
                ("box".to_string(), vec![s("r1", |i| i.needs = needs.into())]),
            ]
        };
        let mut seen = Seen::new();
        assert!(seen.look(&lists("")).is_empty());
        let got: Vec<String> = seen
            .look(&lists("permission"))
            .into_iter()
            .map(|n| n.tag)
            .collect();
        assert_eq!(got, ["box/r1"]);
    }

    /// Idle with work still running in the background isn't finished, so
    /// it isn't pushed as finished until that work is done (ebc71a57).
    #[test]
    fn attention_waits_for_background_work() {
        let mut i = Info {
            state: "idle".into(),
            idle_since: Time::now(),
            background: vec![Task {
                id: "wf".into(),
                kind: "local_workflow".into(),
                label: "port".into(),
                ..Task::default()
            }],
            ..Info::default()
        };
        assert_eq!(attention(&i), "");
        i.background.clear();
        assert_eq!(attention(&i), "finished");
        i.needs = "permission".into();
        assert_eq!(attention(&i), "needs you");
        i.needs.clear();
        i.lost = true;
        assert_eq!(attention(&i), "stopped with an error");
    }

    #[test]
    fn a_run_notifies_only_for_an_answer() {
        let run = |f: fn(&mut Info)| {
            vec![(
                "mac".to_string(),
                vec![s("r", |i| {
                    i.meta.insert("spawnedBy".into(), "p".into());
                    f(i);
                })],
            )]
        };
        for (what, f, want) in [
            (
                "finished",
                (|i| {
                    i.state = "idle".into();
                    i.idle_since = Time::from_ms(1_000_000);
                }) as fn(&mut Info),
                0,
            ),
            ("failed", |i| i.error = "x".into(), 0),
            ("decisions", |i| i.decisions = Some(Default::default()), 0),
            ("approval", |i| i.needs = "approval".into(), 1),
        ] {
            let mut seen = Seen::new();
            seen.look(&run(|_| {}));
            assert_eq!(seen.look(&run(f)).len(), want, "{what}");
        }
    }

    #[test]
    fn notices_only_what_changed() {
        let mut seen = Seen::new();
        let at = Time::from_ms(1_000_000);
        let first = vec![(
            "mac".to_string(),
            vec![s("a", |_| {}), s("b", |i| i.needs = "x".into())],
        )];
        assert!(seen.look(&first).is_empty(), "what it saw first is known");
        let next = vec![(
            "mac".to_string(),
            vec![
                s("a", |i| {
                    i.state = "idle".into();
                    i.idle_since = at;
                }),
                s("b", |i| i.needs = "x".into()),
                // New and already finished: not news.
                s("c", |i| {
                    i.state = "idle".into();
                    i.idle_since = at;
                }),
            ],
        )];
        let got = seen.look(&next);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].title, "na");
        assert_eq!(got[0].body, "mac · finished");
        assert_eq!(got[0].url, "/#/s/mac/a");
        assert_eq!(got[0].tag, "mac/a");
        assert!(seen.look(&next).is_empty());
        assert_eq!(path_escape("my mac/x"), "my%20mac%2Fx");
    }
}
