//! Moving a limited session to another login, with whole hosts in this
//! process: an agent that says the limit error while its login is out, the
//! plans a stand-in for Anthropic answers with, and the readings kept as
//! rush-claude keeps them.

use std::collections::BTreeMap;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rush_claude::oauth::OauthError;
use rush_claude::usage::{self as plans, Usage, Window};
use rush_core::adapter::{
    self, Adapter, Conn, Driver, Features, Input, Kind, Level, Profile, Registry, Sink,
    StartOptions,
};
use rush_core::event::{self, Event};
use rush_core::time::{Ms, now};
use rush_core::usage::Reading;
use rush_state::vault::{FoundLogins, LimitHit, LoginKeeper};
use rush_state::{Config as Rush, Login, Store};
use serde_json::Value;

use super::super::{Hooks, LIMIT_CONTINUE};
use crate::client::{Client, read_info};
use crate::testing::Home;
use crate::wire::{Config, Info};

const MIN: Ms = 60_000;
const HOUR: Ms = 60 * MIN;
const DAY: Ms = 24 * HOUR;

/// What a session that pays with a token of its own starts with; its plan
/// is "token"'s.
const TOKEN: &str = "CLAUDE_CODE_OAUTH_TOKEN=t";

/// What Anthropic says of a login, and what a session on it gets.
#[derive(Clone, Default)]
struct Plan {
    /// Percent used of its 5 hours and its week.
    used: (f64, f64),
    /// The limit that stops its sessions.
    limit: Option<&'static str>,
    /// Why asking for its plan fails.
    refused: Option<OauthError>,
}

/// Three logins or more: which is in use, their plans, what was done.
#[derive(Default)]
struct World {
    using: Mutex<String>,
    plans: Mutex<BTreeMap<String, Plan>>,
    did: Mutex<Vec<String>>,
}

impl World {
    fn set(&self, id: &str, used: (f64, f64), limit: Option<&'static str>) {
        self.plans.lock().unwrap().insert(
            id.into(),
            Plan {
                used,
                limit,
                refused: None,
            },
        );
    }
    fn refuse(&self, id: &str, e: OauthError) {
        self.plans
            .lock()
            .unwrap()
            .entry(id.into())
            .or_default()
            .refused = Some(e);
    }
    fn plan(&self, id: &str) -> Plan {
        self.plans
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .unwrap_or_default()
    }
    fn did(&self, what: &str) -> Vec<String> {
        let d = self.did.lock().unwrap();
        d.iter()
            .filter_map(|s| s.strip_prefix(what))
            .map(str::to_string)
            .collect()
    }
}

fn resets() -> Ms {
    (now() / DAY + 3) * DAY
}

fn usage(p: &Plan, at: Ms) -> Usage {
    let w = |percent, resets_at| Window {
        present: true,
        percent,
        resets_at,
    };
    Usage {
        five_hour: w(p.used.0, at + 2 * HOUR),
        seven_day: w(p.used.1, resets()),
        fetched_at: at,
        fetched: true,
        ..Usage::default()
    }
}

impl LoginKeeper for World {
    fn find_logins(&self, _: &Rush) -> FoundLogins {
        FoundLogins::default()
    }
    fn refresh_login(&self, path: &str, _: &Rush, l: &Login, offline: bool) -> Reading {
        plans::refresh_usage_for(path.as_ref(), &l.usage_key(), offline, || {
            self.did.lock().unwrap().push(format!("read {}", l.id));
            let p = self.plan(&l.id);
            match p.refused.clone() {
                Some(e) => Err(e),
                None => Ok(usage(&p, now())),
            }
        })
        .reading()
    }
    fn renew_login(&self, _: &Rush, _: &Login) -> Result<(), String> {
        Ok(())
    }
    fn using_login(&self, _: &Rush) -> String {
        self.using.lock().unwrap().clone()
    }
    fn ran_out(&self, path: &str, id: &str, hit: &LimitHit) {
        plans::record_out(path.as_ref(), id, hit).unwrap();
    }
    fn use_login(&self, _: &Rush, l: &Login) -> std::io::Result<()> {
        self.did.lock().unwrap().push(format!("use {}", l.id));
        *self.using.lock().unwrap() = l.id.clone();
        Ok(())
    }
    fn adopt_login(&self, _: &Profile) -> std::io::Result<Login> {
        Ok(Login::default())
    }
    fn forget_login(&self, _: &str) -> std::io::Result<()> {
        Ok(())
    }
}

/// Claude Code as this needs it: it runs on the login in use as it starts,
/// and each message ends its turn, on a limit while its login has one.
struct Agent(Arc<World>);

impl Adapter for Agent {
    fn kind(&self) -> Kind {
        "claude".into()
    }
    fn name(&self) -> String {
        "Agent".into()
    }
    fn features(&self) -> Features {
        crate::fake::Fake::default().features()
    }
    fn level(&self) -> Level {
        Level::Preview
    }
    fn profiles(&self) -> Vec<Profile> {
        Vec::new()
    }
    rush_core::has!(driver: Driver);
}

impl Driver for Agent {
    fn start(&self, o: StartOptions, sink: Arc<dyn Sink>) -> adapter::Result<Box<dyn Conn>> {
        sink.event(Event::Init(Box::new(event::Init {
            session_id: o.session_id.clone(),
            model: "claude-opus-5-6".into(),
            ..Default::default()
        })));
        let own_pay = o.env.iter().any(|e| e == TOKEN);
        let login = if own_pay {
            "token".into()
        } else {
            self.0.using.lock().unwrap().clone()
        };
        Ok(Box::new(Run {
            world: self.0.clone(),
            login,
            own_pay,
            sink,
        }))
    }
}

struct Run {
    world: Arc<World>,
    login: String,
    own_pay: bool,
    sink: Arc<dyn Sink>,
}

impl Conn for Run {
    fn send(&self, input: Input) -> adapter::Result<()> {
        let how = if input.text == LIMIT_CONTINUE {
            "carried on"
        } else {
            "sent"
        };
        let line = format!("{how} on {}", self.login);
        self.world.did.lock().unwrap().push(line);
        let mut end = event::TurnEnd {
            reason: "done".into(),
            text: format!("answered on {}", self.login),
            turns: 1,
            ..Default::default()
        };
        if let Some(w) = self.world.plan(&self.login).limit {
            self.sink.event(Event::Limited(event::Limited {
                window: w.into(),
                resets_at: resets(),
            }));
            end.reason = "error".into();
            end.err = "You've hit your limit".into();
        }
        self.sink.event(Event::TurnEnd(end));
        Ok(())
    }
    fn answer(&self, _: &str, _: &str) -> adapter::Result<()> {
        Ok(())
    }
    fn interrupt(&self) -> adapter::Result<()> {
        Ok(())
    }
    fn set_model(&self, _: &str) -> adapter::Result<()> {
        Ok(())
    }
    fn set_mode(&self, _: &str) -> adapter::Result<()> {
        Ok(())
    }
    fn close(&self) -> adapter::Result<()> {
        self.sink.ended(None);
        Ok(())
    }
    fn homed(&self) -> Option<&dyn adapter::Homed> {
        Some(self)
    }
}

impl adapter::Homed for Run {
    fn home(&self) -> String {
        format!("/homes/{}", self.login)
    }
    fn moved(&self) -> bool {
        false
    }
    fn login(&self) -> String {
        if self.own_pay {
            return String::new();
        }
        self.login.clone()
    }
    fn own_pay(&self) -> bool {
        self.own_pay
    }
}

/// A rush folder with logins ids, the first in use, and its hosts, stopped
/// when dropped.
struct Rig {
    world: Arc<World>,
    hosts: Mutex<Vec<String>>,
    view: Mutex<Option<View>>,
    home: Home,
}

/// A process that stands in for an open view, ended when dropped.
struct View(Child);

impl Drop for View {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Rig {
    fn new(ids: &[&str]) -> Rig {
        let home = Home::new();
        let mut s = Store::default();
        s.config.logins = ids
            .iter()
            .map(|id| Login {
                id: (*id).into(),
                name: (*id).into(),
                ..Login::default()
            })
            .collect();
        s.save_config().unwrap();
        let world = Arc::new(World::default());
        *world.using.lock().unwrap() = ids[0].into();
        Rig {
            world,
            hosts: Mutex::default(),
            view: Mutex::default(),
            home,
        }
    }

    fn configure(&self, f: impl FnOnce(&mut Rush)) {
        let mut s = Store::load();
        f(&mut s.config);
        s.save_config().unwrap();
    }

    fn start(&self, id: &str, f: impl FnOnce(&mut Config)) {
        let reg = Registry::new();
        reg.register(Agent(self.world.clone()));
        let mut c = Config {
            id: id.into(),
            session_id: format!("{id}-conversation"),
            kind: "claude".into(),
            cwd: self.home.path().to_string_lossy().into_owned(),
            ..Config::default()
        };
        f(&mut c);
        let hooks = Hooks {
            keeper: Some(self.world.clone()),
            ..Hooks::quiet()
        };
        crate::fake::spawn_with(reg, hooks, c).unwrap();
        self.hosts.lock().unwrap().push(id.into());
    }

    fn send(&self, id: &str) {
        let c = Client::dial(id).unwrap();
        c.send("go on").unwrap();
        c.close();
    }

    /// Waits until ok says so of session id, as its host last wrote it.
    fn until(&self, id: &str, what: &str, ok: impl Fn(&Info) -> bool) -> Info {
        let w = rush_sys::fswait::Watcher::new();
        w.watch(&[&crate::paths::dir(id), &rush_state::dir()]);
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let i = read_info(id).unwrap_or_default();
            if ok(&i) {
                return i;
            }
            assert!(
                Instant::now() < deadline,
                "{id} never {what}: {} {:?} on {}; {:?}",
                i.detail,
                i.limit,
                i.login,
                self.world.did.lock().unwrap()
            );
            w.wait(None, Some(Duration::from_millis(200)));
        }
    }

    fn answered_on(&self, id: &str, login: &str) {
        let want = format!("answered on {login}");
        self.until(id, &want, |i| i.detail == want && i.limit.is_none());
    }

    /// Session id's events of kind.
    fn events(&self, id: &str, kind: &str) -> Vec<Value> {
        crate::events::flush();
        std::fs::read_to_string(crate::paths::events_path(id))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|v| v["kind"] == kind)
            .collect()
    }

    /// Waits until session id has said, once, that no login has room.
    fn gave_up(&self, id: &str) -> Value {
        self.until(id, "gave up", |_| {
            !self.events(id, "limit-no-login").is_empty()
        });
        let mut e = self.events(id, "limit-no-login");
        assert_eq!(e.len(), 1, "{e:?}");
        e.remove(0)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        for id in self.hosts.lock().unwrap().iter() {
            if let Ok(c) = Client::dial(id) {
                let _ = c.stop();
                c.close();
            }
        }
    }
}

// A out, so to B; B out a moment later, so to C; C out: it stops there and
// says so once. Two sessions stopped together switch it once and both
// carry on. What Anthropic says is behind each time, as it can be: out by
// the error, 97% by the reading.
#[test]
fn login_after_login_until_none_has_room() {
    let r = Rig::new(&["a", "b", "c"]);
    let w = &r.world;
    w.set("a", (20.0, 97.0), Some("seven_day"));
    w.set("b", (0.0, 40.0), None);
    w.set("c", (0.0, 10.0), None);
    r.configure(|c| c.logins[2].borrowed = true);
    r.start("one", |_| {});
    r.start("two", |_| {});
    r.send("one");
    r.send("two");
    r.answered_on("one", "b");
    r.answered_on("two", "b");
    assert_eq!(w.did("use "), ["b"], "switched once for both");
    assert_eq!(w.did("carried on on "), ["b", "b"], "each once");

    r.configure(|c| c.logins[2].borrowed = false);
    w.set("b", (30.0, 97.0), Some("five_hour"));
    r.send("one");
    r.answered_on("one", "c");
    assert_eq!(w.did("use "), ["b", "c"], "no wait after the last switch");

    w.set("c", (0.0, 94.0), Some("seven_day"));
    r.send("one");
    r.gave_up("one");
    let i = r.until("one", "stopped", |i| i.limit.is_some());
    assert_eq!((i.state.as_str(), i.login.as_str()), ("idle", "c"));
    assert_eq!(w.did("use "), ["b", "c"], "never back to one that's out");
    assert_eq!(w.did("carried on on "), ["b", "b", "c"], "one turn a move");
}

// The one a limit stopped is told to carry on, and only it.
#[test]
fn only_what_a_limit_stopped_carries_on() {
    let r = Rig::new(&["a", "b"]);
    let w = &r.world;
    w.set("a", (0.0, 50.0), None);
    w.set("b", (0.0, 10.0), None);
    r.start("rests", |_| {});
    r.send("rests");
    r.answered_on("rests", "a");
    w.set("a", (0.0, 100.0), Some("seven_day"));
    r.start("stopped", |_| {});
    r.send("stopped");
    r.answered_on("stopped", "b");
    assert_eq!(w.did("carried on on "), ["b"]);
    assert_eq!(read_info("rests").unwrap().login, "a", "left where it is");
    assert!(
        crate::paths::moved_path().exists(),
        "it moves as it next starts"
    );
}

// A limit that's one model's leaves the login in for the others, and still
// isn't gone back to by a session on that model.
#[test]
fn one_models_limit() {
    let r = Rig::new(&["a", "b"]);
    let w = &r.world;
    w.set("a", (0.0, 30.0), Some("seven_day_opus"));
    w.set("b", (0.0, 40.0), Some("seven_day_opus"));
    r.start("opus", |_| {});
    r.send("opus");
    r.gave_up("opus");
    assert_eq!(w.did("use "), ["b"]);
    let how: Vec<_> = r.events("opus", "relogin");
    assert!(how.len() == 1 && how[0]["how"] == "relogin", "{how:?}");
    let kept = plans::load_fetched_usage(&rush_state::dir().join("usage.json"));
    for id in ["a", "b"] {
        let u = &kept[&plans::login_key(id)].usage;
        assert!(u.seven_day.percent < 50.0, "{id} out for all: {u:?}");
        assert!(u.reading().out_for("claude-opus-5-5"));
        assert!(!u.reading().out_for("claude-sonnet-5"));
    }
}

// A view that moves them all to a login leaves the ones a limit stopped on
// a model it's out of: told, each would only stop again.
#[test]
fn one_out_of_its_model_isnt_told_to_carry_on() {
    let r = Rig::new(&["a"]);
    let w = &r.world;
    w.set("a", (0.0, 30.0), Some("seven_day_opus"));
    r.start("opus", |_| {});
    r.send("opus");
    r.gave_up("opus");
    assert_eq!(w.did("sent on ").len(), 1);
    let c = Store::load().config;
    let root = c.active_account().name;
    let kept = plans::load_fetched_usage(&rush_state::dir().join("usage.json"));
    let a = kept[&plans::login_key("a")].usage.reading();
    let told = crate::relogin::relogin_hosts(&root, &c, &BTreeMap::new(), &a, |_| Err("no".into()));
    assert_eq!(told, (0, 0));
    crate::events::flush();
    let how = r.events("opus", "relogin");
    assert!(how.len() == 1 && how[0]["how"] == "none", "{how:?}");
    assert_eq!(w.did("carried on on "), [""; 0]);
}

/// How a case of picks sets up its readings.
type Setup = fn(&Rig);

// Which login it goes to, or none, from readings made fresh as it's asked.
#[test]
fn picks_by_the_views_rules() {
    let cases: [(&str, Setup, &str); 8] = [
        ("one with room", |_| {}, "b"),
        (
            "its sign-in revoked, though read lately with room",
            |r| {
                keep_reading("b", (0.0, 5.0), 20 * MIN);
                r.world.refuse("b", OauthError::Revoked);
            },
            "c",
        ),
        (
            "refused with a 403, though read lately with room",
            |r| {
                keep_reading("b", (0.0, 5.0), 20 * MIN);
                let e = OauthError::Other("usage request returned 403".into());
                r.world.refuse("b", e);
            },
            "c",
        ),
        (
            "kept as full, by a reading its reset is past",
            |r| {
                keep_reading("b", (100.0, 100.0), 9 * DAY);
                r.world.set("b", (0.0, 0.0), None);
            },
            "b",
        ),
        (
            "kept as having room by a reading hours old, and full by now",
            |r| {
                keep_reading("b", (0.0, 5.0), 3 * HOUR);
                r.world.set("b", (0.0, 100.0), None);
            },
            "c",
        ),
        (
            "borrowed",
            |r| r.configure(|c| c.logins[1].borrowed = true),
            "c",
        ),
        (
            "past the guard's pace",
            |r| {
                r.configure(|c| c.guard.pace = true);
                let t = now();
                let week = [(120, 1.0), (60, 20.0), (10, 35.0)];
                let mut h = rush_core::guard::History::default();
                for (ago, used) in week {
                    let at = t - ago * MIN;
                    let s = rush_core::guard::Sample(at, used, resets());
                    h.note("claude:b", s, at);
                }
                h.save(&rush_state::dir().join(rush_core::guard::FILE))
                    .unwrap();
                r.world.set("b", (0.0, 40.0), None);
            },
            "c",
        ),
        (
            "both out",
            |r| {
                r.world.set("b", (100.0, 10.0), None);
                r.world.set("c", (0.0, 100.0), None);
            },
            "",
        ),
    ];
    for (name, setup, want) in cases {
        let r = Rig::new(&["a", "b", "c"]);
        r.world.set("a", (0.0, 100.0), Some("seven_day"));
        // b is the one to spend first: the same week, more of it left.
        r.world.set("b", (0.0, 5.0), None);
        r.world.set("c", (0.0, 60.0), None);
        setup(&r);
        r.start("s", |_| {});
        r.send("s");
        if want.is_empty() {
            r.gave_up("s");
            assert!(r.world.did("use ").is_empty(), "{name}: switched");
        } else {
            r.answered_on("s", want);
            assert_eq!(r.world.did("use "), [want], "{name}");
        }
    }
}

/// Keeps a reading of login id made ago.
fn keep_reading(id: &str, used: (f64, f64), ago: Ms) {
    let p = Plan {
        used,
        ..Plan::default()
    };
    let at = now() - ago;
    let mut u = usage(&p, at);
    if ago > DAY {
        u.seven_day.resets_at = at + DAY;
    }
    let path = rush_state::dir().join("usage.json");
    plans::record_usage(&path, &plans::login_key(id), u).unwrap();
}

// Another session switched it already: this one only carries on.
#[test]
fn already_switched_it_only_carries_on() {
    let r = Rig::new(&["a", "b"]);
    r.world.set("a", (0.0, 100.0), Some("seven_day"));
    keep_reading("b", (0.0, 10.0), MIN);
    r.start("s", |_| {});
    let held = super::one_at_a_time().unwrap();
    r.send("s");
    r.until("s", "stopped", |i| i.limit.is_some());
    *r.world.using.lock().unwrap() = "b".into();
    drop(held);
    r.answered_on("s", "b");
    assert!(r.world.did("use ").is_empty(), "switched again");
    assert_eq!(r.events("s", "limit-carry-on").len(), 1);
}

// Left as it is: nothing asked of Anthropic, nothing switched, though the
// login it ran on is kept as out for whoever looks.
#[test]
fn left_to_wait_or_to_the_view() {
    type Case = (&'static str, fn(&Rig));
    let cases: [Case; 3] = [
        ("the profile waits", |r| {
            r.configure(|c| c.at_limit = rush_state::setup::AT_LIMIT_WAIT.into())
        }),
        ("switching is off", |r| {
            // As a config from before profiles says it.
            r.configure(|c| {
                c.builtin_profiles = false;
                c.profiles_moved_in = false;
                c.set_switch_on_limit("off");
            });
        }),
        ("a view leads", |r| {
            let d = rush_state::instances::dir();
            std::fs::create_dir_all(&d).unwrap();
            let view = View(Command::new("sleep").arg("60").spawn().unwrap());
            let pid = view.0.id().to_string();
            std::fs::write(d.join("lock"), &pid).unwrap();
            std::fs::write(d.join(&pid), "sleep\x0060").unwrap();
            r.until("s", "has a view", |_| rush_state::instances::led());
            *r.view.lock().unwrap() = Some(view);
        }),
    ];
    for (name, setup) in cases {
        let r = Rig::new(&["a", "b"]);
        r.world.set("a", (0.0, 50.0), Some("seven_day"));
        r.world.set("b", (0.0, 5.0), None);
        setup(&r);
        r.start("s", |_| {});
        // Once it has the lock, whatever the first turn started is over.
        r.send("s");
        r.until("s", "stopped", |i| i.limit.is_some());
        r.send("s");
        r.until("s", "stopped again", |i| i.turn == 2 && i.limit.is_some());
        let path = rush_state::dir().join("usage.json");
        r.until("s", "kept as out", |_| {
            plans::load_fetched_usage(&path)
                .get(&plans::login_key("a"))
                .is_some_and(|f| f.usage.seven_day.percent == 100.0)
        });
        drop(super::one_at_a_time());
        assert_eq!(r.world.did(""), ["sent on a", "sent on a"], "{name}");
    }
}

// A session that pays with a token from its environment has no part in
// switching: its limit is no saved login's, and it stays on its token
// when others are moved, by a host or by a view.
#[test]
fn a_session_on_a_token_of_its_own_stays() {
    let r = Rig::new(&["a", "b"]);
    let w = &r.world;
    w.set("token", (0.0, 100.0), Some("seven_day"));
    w.set("a", (0.0, 50.0), None);
    w.set("b", (0.0, 5.0), None);
    r.start("token", |c| c.env = vec![TOKEN.into()]);
    r.send("token");
    r.until("token", "stopped", |i| i.limit.is_some());
    r.send("token");
    let i = r.until("token", "stopped again", |i| {
        i.turn == 2 && i.limit.is_some()
    });
    assert!(i.own_pay && i.login.is_empty(), "{i:?}");
    drop(super::one_at_a_time());
    let sent = ["sent on token", "sent on token"];
    assert_eq!(w.did(""), sent, "it looked for a login");
    assert_eq!(*w.using.lock().unwrap(), "a");
    let path = rush_state::dir().join("usage.json");
    assert!(plans::load_fetched_usage(&path).is_empty(), "kept as out");

    // Another is moved: this one, stopped too, isn't told.
    w.set("a", (0.0, 97.0), Some("seven_day"));
    r.start("other", |_| {});
    r.send("other");
    r.answered_on("other", "b");
    // As a view tells them all once it has switched, by hand or not.
    let root = Store::load().config.active_account().name;
    let c = Store::load().config;
    let told =
        crate::relogin::relogin_hosts(&root, &c, &BTreeMap::new(), &Reading::default(), |_| {
            Err("no".into())
        });
    assert_eq!(told, (0, 0));
    // As one from before this build does all the same.
    let cl = Client::dial("token").unwrap();
    cl.relogin().unwrap();
    cl.close();
    r.until("token", "was told", |_| {
        !r.events("token", "account-move").is_empty()
    });
    let how = r.events("token", "account-move");
    assert!(how[0]["stays"].is_string(), "{how:?}");
    assert!(r.events("token", "relogin").is_empty());
    assert_eq!(w.did("sent on token").len(), 2);
    assert_eq!(w.did("carried on on "), ["b"]);
    let i = read_info("token").unwrap();
    assert!(i.limit.is_some() && !i.relogin, "{i:?}");
}
