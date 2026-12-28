//! Notifications: when a session on this machine or a peer comes to need
//! you, finishes, or fails. And the session list as a stream, so the web
//! app needn't poll.
//!
//! After Go's internal/remote/watch.go (attention :41, with ebc71a57's
//! rule that a turn leaving work running in the background isn't finished
//! :46; Watch :57) and stream.go (sessionsStream :17).

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::time::{Duration, Instant};

use rush_core::failure;
use rush_host::Info;
use rush_host::server::AUTH_STOPPED;
use serde_json::json;

use crate::client::peer_sessions;
use crate::ctx::Ctx;
use crate::expose::fields;
use crate::http::{Request, Response};
use crate::push::{Notice, Problem};
use crate::rows::{self, Sent};
use crate::server::{Server, Session, sse, sse_headers};

const LIMITED: &str = "stopped at its usage limit";

/// The problem with its account that stopped a session, if that's why.
fn problem(i: &Info) -> Option<Problem> {
    let why = if let Some(l) = &i.limit {
        match l.window.as_str() {
            "" => "usage limit reached".to_string(),
            w => format!("usage limit reached ({})", w.replace('_', " ")),
        }
    } else {
        let said = i.error.strip_prefix(AUTH_STOPPED).unwrap_or(&i.error);
        let kind = failure::kind_of(said);
        if said.len() == i.error.len()
            && !matches!(kind, failure::Kind::Auth | failure::Kind::Limit)
        {
            return None;
        }
        said.to_string()
    };
    Some(Problem {
        key: format!("{}/{}/{why}", i.kind, i.account),
        why,
    })
}

/// What about a session is worth a notification.
pub fn attention(i: &Info) -> &'static str {
    if !i.needs.is_empty() || i.decisions.is_some() {
        "needs you"
    } else if !i.error.is_empty() || i.lost {
        "stopped with an error"
    } else if i.limit.is_some() {
        // Its turn ended there, but nothing's finished. Rust-only: Go
        // said it had.
        LIMITED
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

/// How long a session stopped by a problem with its account waits for
/// others the same one stops.
const GATHER: Duration = Duration::from_secs(45);

/// How long more sessions stopped by a problem already told of aren't.
const SAID_FOR: Duration = Duration::from_secs(30 * 60);

/// Sessions stopped by a problem with their account, gathered so that
/// however many it stops is one notice; the Mac's own alerts do the same
/// (rush-ui-session-core's finish.rs). Rust-only.
#[derive(Default)]
pub struct Gather(HashMap<String, Stopped>);

struct Stopped {
    /// When the first came, or when it was told of.
    at: Instant,
    told: bool,
    /// Those to tell of; once told, all it stopped.
    who: Vec<Notice>,
}

impl Gather {
    /// What to send now, of `new` and what waited long enough by `now`.
    pub fn pass(&mut self, new: Vec<Notice>, now: Instant, seen: &Seen) -> Vec<Notice> {
        let since = |at: Instant| now.saturating_duration_since(at);
        self.0.retain(|_, s| !s.told || since(s.at) < SAID_FOR);
        let mut out = Vec::new();
        for n in new {
            let Some(p) = &n.problem else {
                out.push(n);
                continue;
            };
            let s = self.0.entry(p.key.clone()).or_insert_with(|| Stopped {
                at: now,
                told: false,
                who: Vec::new(),
            });
            s.who.retain(|w| w.tag != n.tag);
            s.who.push(n);
        }
        self.0.retain(|key, s| {
            if s.told || since(s.at) < GATHER {
                return true;
            }
            // One going again by now isn't told of.
            s.who.retain(|n| seen.stands(n));
            let Some(first) = s.who.first() else {
                return false;
            };
            out.push(match s.who.len() {
                1 => first.clone(),
                n => Notice {
                    title: format!("{n} agents stopped"),
                    body: first.problem.as_ref().map_or("", |p| &p.why).into(),
                    url: "/".into(),
                    tag: format!("stopped/{key}"),
                    about: first.about.clone(),
                    ..Notice::default()
                },
            });
            (s.at, s.told) = (now, true);
            true
        });
        out
    }

    /// Takes back what waits, for you've come to the machine.
    pub fn back(&mut self) -> Vec<Notice> {
        let mut out = Vec::new();
        self.0.retain(|_, s| {
            if !s.told {
                out.append(&mut s.who);
            }
            s.told
        });
        out
    }

    /// A session it stopped finishing says its account works again: the
    /// problem coming back is news.
    pub fn over(&mut self, new: &[Notice]) {
        let done = |t: &str| new.iter().any(|n| n.about == "finished" && n.tag == t);
        self.0
            .retain(|_, s| !s.told || !s.who.iter().any(|n| done(&n.tag)));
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
                    problem: (a == LIMITED || a == "stopped with an error")
                        .then(|| problem(&s.info))
                        .flatten(),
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
        let mut gather = Gather::default();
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
            gather.over(&new);
            let mut news = if here { gather.back() } else { Vec::new() };
            news.extend(new);
            let now = held.pass(news, here, &seen);
            for n in gather.pass(now, Instant::now(), &seen) {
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

    /// One problem with an account is one notice however many it stops,
    /// and said again only once the account has worked in between.
    #[test]
    fn one_problem_is_told_once() {
        const OUT: &str = "log in to continue: token has expired";
        let list = |stopped: &[(&str, &str)], done: &str| {
            let l = ["a", "b", "c", "d"].map(|id| {
                s(id, |i| {
                    if let Some((_, e)) = stopped.iter().find(|(n, _)| *n == id) {
                        i.state = "idle".into();
                        i.idle_since = Time::from_ms(1_000_000);
                        match *e {
                            "limit" => i.limit = Some(Default::default()),
                            e => i.error = e.into(),
                        }
                    } else if done == id {
                        i.state = "idle".into();
                        i.idle_since = Time::from_ms(2_000_000);
                    }
                })
            });
            vec![("mac".to_string(), l.into())]
        };
        type Step<'a> = (u64, &'a [(&'a str, &'a str)], &'a str, &'a [&'a str]);
        let cases: &[(&str, &[Step])] = &[
            (
                "gathered, then quiet",
                &[
                    (4, &[("a", OUT)], "", &[]),
                    (31, &[("a", OUT), ("b", OUT)], "", &[]),
                    (
                        49,
                        &[("a", OUT), ("b", OUT)],
                        "",
                        &["2 agents stopped: token has expired"],
                    ),
                    (400, &[("a", OUT), ("b", OUT), ("c", OUT)], "", &[]),
                    (500, &[("a", OUT), ("b", OUT), ("c", OUT)], "", &[]),
                ],
            ),
            (
                "one alone keeps its name",
                &[
                    (4, &[("a", OUT)], "", &[]),
                    (49, &[("a", OUT)], "", &["na: mac · stopped with an error"]),
                ],
            ),
            (
                "one going again isn't counted",
                &[
                    (4, &[("a", OUT), ("b", OUT)], "", &[]),
                    (49, &[("b", OUT)], "", &["nb: mac · stopped with an error"]),
                ],
            ),
            (
                "its own error is said at once, a limit is gathered",
                &[
                    (
                        4,
                        &[("a", "bad request"), ("b", "limit"), ("c", "limit")],
                        "",
                        &["na: mac · stopped with an error"],
                    ),
                    (
                        49,
                        &[("a", "bad request"), ("b", "limit"), ("c", "limit")],
                        "",
                        &["2 agents stopped: usage limit reached"],
                    ),
                ],
            ),
            (
                "back after the account worked",
                &[
                    (4, &[("a", OUT)], "", &[]),
                    (49, &[("a", OUT)], "", &["na: mac · stopped with an error"]),
                    (60, &[], "", &[]),
                    (64, &[], "a", &["na: mac · finished"]),
                    (68, &[("b", OUT)], "a", &[]),
                    (
                        113,
                        &[("b", OUT)],
                        "a",
                        &["nb: mac · stopped with an error"],
                    ),
                ],
            ),
        ];
        for (what, steps) in cases {
            let start = Instant::now();
            let (mut seen, mut gather) = (Seen::new(), Gather::default());
            seen.look(&list(&[], ""));
            for (at, stopped, done, want) in *steps {
                let new = seen.look(&list(stopped, done));
                gather.over(&new);
                let got: Vec<String> = gather
                    .pass(new, start + Duration::from_secs(*at), &seen)
                    .into_iter()
                    .map(|n| format!("{}: {}", n.title, n.body))
                    .collect();
                assert_eq!(got, *want, "{what}, at {at}s");
            }
        }
    }

    /// Coming back to the machine takes back what waits to be told.
    #[test]
    fn what_waits_is_taken_back() {
        let mut seen = Seen::new();
        let list = |e: &str| vec![("mac".to_string(), vec![s("a", |i| i.error = e.into())])];
        seen.look(&list(""));
        let new = seen.look(&list("log in to continue: 401"));
        let (mut gather, start) = (Gather::default(), Instant::now());
        assert!(gather.pass(new, start, &seen).is_empty());
        assert_eq!(gather.back().len(), 1);
        assert!(gather.pass(vec![], start + GATHER, &seen).is_empty());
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
