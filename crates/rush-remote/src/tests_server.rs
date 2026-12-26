//! serve's HTTP surface, through its handler and on loopback only: who
//! gets in, what reaches a session's host, the hub's proxy, pairing,
//! devices and the streams. After Go's server_test.go, devices_test.go,
//! stream_test.go and fakehost_test.go.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::unix::net::UnixListener;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rush_host::Info;
use rush_state::Time;
use serde_json::Value;

use crate::config::{Config, Peer, update_config};
use crate::ctx::Ctx;
use crate::http::{Body, Request, Response};
use crate::server::{Server, StartRequest};
use crate::testutil::home;

const TOKEN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn server(peers: Vec<Peer>) -> Arc<Server> {
    update_config(|c| c.web = true).unwrap();
    let mut s = Server::new(
        Config {
            name: "hub".into(),
            peers,
            ..Config::default()
        },
        TOKEN.into(),
        rush_core::adapter::Registry::new(),
    );
    s.bad_guess = Duration::ZERO;
    Arc::new(s)
}

fn req(method: &str, path: &str, body: &str, hdr: &[(&str, &str)]) -> Request {
    let mut r = Request::new(method, path)
        .with_body(body)
        .with_header("Host", "rush.test");
    for (k, v) in hdr {
        r = r.with_header(k, v);
    }
    r
}

fn call(s: &Arc<Server>, method: &str, path: &str, body: &str, hdr: &[(&str, &str)]) -> Response {
    s.handler()(&req(method, path, body, hdr))
}

fn bearer(t: &str) -> String {
    format!("Bearer {t}")
}

fn cookie(t: &str) -> String {
    format!("rush_token={t}")
}

#[test]
fn start_choices_are_private_and_loaded_per_agent() {
    use rush_core::adapter::{
        self, Choice, Choices, Chooser, Conn, Driver, ModelLister, Sink, StartOptions,
    };
    use serde_json::json;

    struct Picker;

    impl Adapter for Picker {
        fn kind(&self) -> Kind {
            Kind::from("picker")
        }
        fn name(&self) -> String {
            "Test picker".into()
        }
        fn features(&self) -> Features {
            Features::default()
        }
        fn level(&self) -> Level {
            Level::default()
        }
        fn profiles(&self) -> Vec<Profile> {
            vec![Profile {
                dir: "/private/profile".into(),
                ..Profile::default()
            }]
        }
        rush_core::has!(driver: Driver, chooser: Chooser, model_lister: ModelLister);
    }
    impl Driver for Picker {
        fn start(&self, _: StartOptions, _: Arc<dyn Sink>) -> adapter::Result<Box<dyn Conn>> {
            panic!("browsing agents must never start a session")
        }
    }
    impl Chooser for Picker {
        fn choices(&self) -> Choices {
            Choices {
                efforts: vec![Choice {
                    id: "high".into(),
                    ..Choice::default()
                }],
                ..Choices::default()
            }
        }
    }
    impl ModelLister for Picker {
        fn list_models(&self, p: &Profile) -> Vec<Choice> {
            assert_eq!(p.dir, "/private/profile");
            vec![Choice {
                id: "provider/model".into(),
                note: "Fast".into(),
                context: 8192,
            }]
        }
    }
    let _h = home();
    let s = server(vec![]);
    s.reg.register(Picker);
    s.reg.register(Paged); // a reader without a driver
    let b = bearer(TOKEN);
    let headers = [("Authorization", b.as_str())];
    for path in ["/api/agents", "/api/agents/picker/choices"] {
        assert_eq!(call(&s, "GET", path, "", &[]).status, 401);
        assert_eq!(call(&s, "POST", path, "{}", &headers).status, 405);
    }
    let get = |path| call(&s, "GET", path, "", &headers);
    assert_eq!(
        page_json(get("/api/agents")),
        json!([{"kind":"picker", "name":"Test picker"}])
    );
    assert_eq!(
        page_json(get("/api/agents/picker/choices")),
        json!({
            "models":[{"id":"provider/model","name":"provider/model","note":"Fast","context":8192}],
            "efforts":["high"], "modes":[], "defaults":{"model":"","effort":"","mode":""}
        })
    );
    assert_eq!(get("/api/agents/paged/choices").status, 404);
    assert_eq!(get("/api/agents/missing/choices").status, 404);
}

#[test]
fn auth_origin_and_ops() {
    let _h = home();
    let s = server(vec![]);
    let b = bearer(TOKEN);
    let c = cookie(TOKEN);
    let json = ("Content-Type", "application/json");
    let login = format!(r#"{{"token":"{TOKEN}"}}"#);
    type Case<'a> = (
        &'a str,
        &'a str,
        &'a str,
        &'a str,
        Vec<(&'a str, &'a str)>,
        u16,
    );
    let cases: Vec<Case> = vec![
        ("shell is public", "GET", "/", "", vec![], 200),
        ("api needs a token", "GET", "/api/sessions", "", vec![], 401),
        (
            "wrong bearer",
            "GET",
            "/api/sessions",
            "",
            vec![("Authorization", "Bearer nope")],
            401,
        ),
        (
            "bearer",
            "GET",
            "/api/sessions",
            "",
            vec![("Authorization", &b)],
            200,
        ),
        (
            "cookie",
            "GET",
            "/api/sessions",
            "",
            vec![("Cookie", &c), json],
            200,
        ),
        (
            "cookie post, same host",
            "POST",
            "/api/sessions/zz/op",
            r#"{"op":"stop"}"#,
            vec![("Cookie", &c), json, ("Origin", "http://rush.test")],
            404,
        ),
        (
            "cookie post, other origin",
            "POST",
            "/api/sessions/zz/op",
            r#"{"op":"stop"}"#,
            vec![("Cookie", &c), json, ("Origin", "https://evil.example")],
            403,
        ),
        (
            "cookie post, form",
            "POST",
            "/api/sessions/zz/op",
            "op=stop",
            vec![
                ("Cookie", &c),
                ("Content-Type", "application/x-www-form-urlencoded"),
            ],
            403,
        ),
        (
            "cross-site fetch without origin",
            "POST",
            "/api/sessions/zz/op",
            r#"{"op":"stop"}"#,
            vec![("Cookie", &c), json, ("Sec-Fetch-Site", "cross-site")],
            403,
        ),
        (
            "login from another origin",
            "POST",
            "/api/login",
            &login,
            vec![("Origin", "https://evil.example")],
            401,
        ),
        (
            "login",
            "POST",
            "/api/login",
            &login,
            vec![("Origin", "http://rush.test")],
            200,
        ),
        (
            "no such session",
            "GET",
            "/api/sessions/nope/events",
            "",
            vec![("Authorization", &b)],
            404,
        ),
        (
            "path trick in id",
            "GET",
            "/api/sessions/..%2f..%2fetc/events",
            "",
            vec![("Authorization", &b)],
            404,
        ),
        (
            "no such machine",
            "GET",
            "/m/ghost/api/sessions",
            "",
            vec![("Authorization", &b)],
            404,
        ),
        (
            "machine needs token",
            "GET",
            "/m/ghost/api/sessions",
            "",
            vec![],
            401,
        ),
    ];
    for (name, m, p, body, hdr, want) in cases {
        let r = call(&s, m, p, body, &hdr);
        assert_eq!(
            r.status,
            want,
            "{name}: {}",
            String::from_utf8_lossy(r.bytes())
        );
        assert_eq!(r.get("X-Content-Type-Options"), "nosniff", "{name}");
        assert!(
            r.get("Content-Security-Policy")
                .contains("frame-ancestors 'none'")
        );
    }
}

/// Serves h on loopback; its address.
fn on_loopback(h: crate::http::Handler) -> (String, Ctx) {
    let ln = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", ln.local_addr().unwrap());
    let ctx = Ctx::new();
    let c = ctx.clone();
    std::thread::spawn(move || crate::http::serve(&c, ln, h));
    (url, ctx)
}

#[test]
fn hub_proxies_with_the_peers_token() {
    let _h = home();
    let peer_tok = "b".repeat(64);
    let mut peer = Server::new(
        Config::default(),
        peer_tok.clone(),
        rush_core::adapter::Registry::new(),
    );
    peer.bad_guess = Duration::ZERO;
    let ph = Arc::new(peer).handler();
    let seen: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
    let s2 = seen.clone();
    let (url, stop) = on_loopback(Arc::new(move |r: &Request| {
        s2.lock()
            .unwrap()
            .push((r.header("authorization").into(), r.header("cookie").into()));
        ph(r)
    }));
    let hub = server(vec![Peer {
        name: "box".into(),
        url,
        token: peer_tok.clone(),
    }]);
    let r = call(
        &hub,
        "GET",
        "/m/box/api/sessions",
        "",
        &[("Cookie", &cookie(TOKEN))],
    );
    let mut body = Vec::new();
    if let Body::Stream(f) = r.body {
        f(&mut body);
    }
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&body));
    assert_eq!(String::from_utf8_lossy(&body), "[]\n");
    let got = seen.lock().unwrap()[0].clone();
    assert_eq!(got, (bearer(&peer_tok), String::new()));
    // Only /api/ goes through, and only to a named peer.
    assert_eq!(
        call(
            &hub,
            "GET",
            "/m/box/",
            "",
            &[("Authorization", &bearer(TOKEN))]
        )
        .status,
        404
    );
    // The peer's token is no use at the hub.
    assert_eq!(
        call(
            &hub,
            "GET",
            "/api/sessions",
            "",
            &[("Authorization", &bearer(&peer_tok))]
        )
        .status,
        401
    );
    stop.cancel();
}

#[test]
fn remote_ops_allowlist() {
    let _h = home();
    let s = server(vec![]);
    std::fs::create_dir_all(rush_host::root().join("zz")).unwrap();
    for op in [
        "rewind",
        "restart",
        "ask",
        "relogin",
        "retitle",
        "compacted",
    ] {
        let r = call(
            &s,
            "POST",
            "/api/sessions/zz/op",
            &format!(r#"{{"op":"{op}"}}"#),
            &[
                ("Authorization", &bearer(TOKEN)),
                ("Content-Type", "application/json"),
            ],
        );
        assert_eq!(r.status, 403, "{op}");
    }
}

#[test]
fn allowed_cwd() {
    let _h = home();
    let s = server(vec![]);
    let ws = tempfile::tempdir().unwrap();
    let ws_s = ws.path().to_string_lossy().into_owned();
    assert!(
        s.allowed_cwd(&crate::config::dir().join("logins").to_string_lossy())
            .is_err()
    );
    assert!(s.allowed_cwd(&ws_s).is_ok());
    let mut c = s.config.clone();
    c.workspaces = vec![ws_s.clone()];
    let s = Server::new(c, TOKEN.into(), rush_core::adapter::Registry::new());
    let sub = ws.path().join("p");
    std::fs::create_dir_all(&sub).unwrap();
    assert!(s.allowed_cwd(&sub.to_string_lossy()).is_ok());
    assert!(s.allowed_cwd(&format!("{ws_s}/..")).is_err());
    let out = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(out.path(), ws.path().join("link")).unwrap();
    assert!(
        s.allowed_cwd(&ws.path().join("link").to_string_lossy())
            .is_err()
    );
}

/// A session's host stands in: alive (this process), answering on the
/// session's socket with its info, and handing over every op it's sent.
struct FakeHost {
    info: Info,
    ops: Receiver<Vec<u8>>,
}

fn fake_host(id: &str, name: &str, cwd: &str) -> FakeHost {
    fake_host_with_replay(id, name, cwd, Vec::new())
}

fn fake_host_with_replay(id: &str, name: &str, cwd: &str, replay: Vec<u8>) -> FakeHost {
    let dir = rush_host::dir(id);
    std::fs::create_dir_all(&dir).unwrap();
    let info = Info {
        id: id.into(),
        session_id: format!("{id}-0000"),
        name: name.into(),
        cwd: cwd.into(),
        host_pid: std::process::id() as i64,
        state: "idle".into(),
        proto: rush_host::PROTO,
        started_at: Time::now(),
        updated_at: Time::now(),
        ..Info::default()
    };
    std::fs::write(dir.join("info.json"), serde_json::to_vec(&info).unwrap()).unwrap();
    let ln = UnixListener::bind(rush_host::sock_path(id)).unwrap();
    let (tx, rx) = channel();
    let i2 = info.clone();
    std::thread::spawn(move || {
        for c in ln.incoming() {
            let Ok(mut c) = c else { return };
            let mut l = replay.clone();
            l.extend_from_slice(br#"{"info":"#);
            l.extend(serde_json::to_vec(&i2).unwrap());
            l.extend_from_slice(b",\"type\":\"agtop_info\"}\n");
            let _ = c.write_all(&l);
            let tx = tx.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(c).split(b'\n').map_while(Result::ok) {
                    let v: Value = serde_json::from_slice(&line).unwrap_or(Value::Null);
                    if v["op"] != "hello" {
                        let _ = tx.send(line);
                    }
                }
            });
        }
    });
    FakeHost { info, ops: rx }
}

impl FakeHost {
    fn op(&self) -> Value {
        let l = self
            .ops
            .recv_timeout(Duration::from_secs(5))
            .expect("no op reached the host");
        serde_json::from_slice(&l).unwrap()
    }
}

/// Every control the web app has, sent as the browser would: what reaches
/// the host is what the app asked for, and nothing carries a path.
#[test]
fn web_controls_reach_the_host() {
    let _h = home();
    let f = fake_host("feedbeef", "job", "/work");
    let started: Arc<Mutex<Option<StartRequest>>> = Arc::default();
    let st = started.clone();
    let info = f.info.clone();
    let mut s = Server::new(
        Config {
            name: "box".into(),
            ..Config::default()
        },
        TOKEN.into(),
        rush_core::adapter::Registry::new(),
    );
    s.start = Some(Arc::new(move |r: &StartRequest| {
        *st.lock().unwrap() = Some(r.clone());
        Ok(info.clone())
    }));
    let s = Arc::new(s);
    let c = cookie(TOKEN);
    let hdr = [
        ("Cookie", c.as_str()),
        ("Content-Type", "application/json"),
        ("Origin", "http://rush.test"),
    ];
    let post = |p: &str, b: &str| call(&s, "POST", p, b, &hdr);
    let r = post(
        "/api/sessions",
        r#"{"cwd":"/work","agent":"claude","prompt":"go","name":"n"}"#,
    );
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(r.bytes()));
    let got = started.lock().unwrap().clone().unwrap();
    assert_eq!(
        (
            got.cwd.as_str(),
            got.agent.as_str(),
            got.prompt.as_str(),
            got.name.as_str()
        ),
        ("/work", "claude", "go", "n")
    );
    let cases: Vec<(&str, &str, Value)> = vec![
        (
            "send",
            r#"{"op":"send","text":"hello"}"#,
            serde_json::json!({"op":"send","text":"hello"}),
        ),
        (
            "steer",
            r#"{"op":"send","text":"turn left","guide":true}"#,
            serde_json::json!({"op":"send","text":"turn left","guide":true}),
        ),
        (
            "stop the turn",
            r#"{"op":"interrupt"}"#,
            serde_json::json!({"op":"interrupt"}),
        ),
        (
            "approve",
            r#"{"op":"allow","id":"ap1"}"#,
            serde_json::json!({"op":"allow","id":"ap1"}),
        ),
        (
            "approve always",
            r#"{"op":"allow","id":"ap1","always":true}"#,
            serde_json::json!({"op":"allow","id":"ap1","always":true}),
        ),
        (
            "deny",
            r#"{"op":"deny","id":"ap1","message":"no"}"#,
            serde_json::json!({"op":"deny","id":"ap1","message":"no"}),
        ),
        (
            "stop a task",
            r#"{"op":"stop_task","id":"t1"}"#,
            serde_json::json!({"op":"stop_task","id":"t1"}),
        ),
        (
            "queue send",
            r#"{"op":"queue_send","index":1,"was":"next"}"#,
            serde_json::json!({"op":"queue_send","index":1,"was":"next"}),
        ),
        (
            "continue at the reset",
            r#"{"op":"limit","now":true}"#,
            serde_json::json!({"op":"limit","now":true}),
        ),
        (
            "tell a subagent",
            r#"{"op":"tell","id":"sub1","text":"hurry"}"#,
            serde_json::json!({"op":"tell","id":"sub1","text":"hurry"}),
        ),
    ];
    for (name, body, want) in cases {
        let r = post("/api/sessions/feedbeef/op", body);
        assert_eq!(
            r.status,
            202,
            "{name}: {}",
            String::from_utf8_lossy(r.bytes())
        );
        let got = f.op();
        for (k, v) in want.as_object().unwrap() {
            assert_eq!(&got[k], v, "{name}: {got}");
        }
    }
    // The answer's input arrives whole.
    post(
        "/api/sessions/feedbeef/op",
        r#"{"op":"allow","id":"q1","input":{"answers":{"Pick one":"B"}}}"#,
    );
    assert_eq!(f.op()["input"]["answers"]["Pick one"], "B");
    // A browser can't attach files of this machine, or sneak an exchange.
    post(
        "/api/sessions/feedbeef/op",
        r#"{"op":"send","text":"x","images":["/etc/passwd"],"exchange":{"id":"z"}}"#,
    );
    let got = f.op();
    assert!(
        got.get("images").is_none() && got.get("exchange").is_none(),
        "{got}"
    );
    assert_eq!(
        post(
            "/api/sessions/feedbeef/op",
            r#"{"op":"away","away":{"every":1000}}"#
        )
        .status,
        400
    );
    // An image arrives as bytes and reaches the host as a file in the
    // session's scratch folder.
    post(
        "/api/sessions/feedbeef/op",
        r#"{"op":"send","text":"see","pictures":[{"type":"image/png","data":"aGk="}]}"#,
    );
    let got = f.op();
    let p = got["images"][0].as_str().unwrap().to_string();
    assert!(
        p.starts_with(&*rush_host::tmp::temp_dir("feedbeef").to_string_lossy())
            && p.ends_with(".png"),
        "{p}"
    );
    assert_eq!(std::fs::read(&p).unwrap(), b"hi");
    for bad in [
        r#"{"op":"send","text":"x","pictures":[{"type":"text/html","data":"aGk="}]}"#,
        r#"{"op":"send","text":"x","pictures":[{"type":"image/png","data":""}]}"#,
        r#"{"op":"allow","id":"ap1","pictures":[{"type":"image/png","data":"aGk="}]}"#,
        &format!(
            r#"{{"op":"send","pictures":[{}{{"type":"image/png","data":"aGk="}}]}}"#,
            r#"{"type":"image/png","data":"aGk="},"#.repeat(8)
        ),
    ] {
        assert_eq!(post("/api/sessions/feedbeef/op", bad).status, 400, "{bad}");
    }
    assert_eq!(
        post("/api/sessions/feedbeef/op", r#"{"op":"rewind"}"#).status,
        403
    );
    assert!(f.ops.try_recv().is_err(), "an op reached the host");
}

#[test]
fn a_pairing_code_signs_in_once() {
    let _h = home();
    let mut c = Config {
        name: "hub".into(),
        origin: "https://rush.test".into(),
        ..Config::default()
    };
    c.web = true;
    let mut s = Server::new(c, TOKEN.into(), rush_core::adapter::Registry::new());
    s.bad_guess = Duration::ZERO;
    let s = Arc::new(s);
    let json = ("Content-Type", "application/json");
    assert_eq!(call(&s, "POST", "/api/pair", "{}", &[json]).status, 401);
    let r = call(
        &s,
        "POST",
        "/api/pair",
        "{}",
        &[("Authorization", &bearer(TOKEN)), json],
    );
    let p: crate::pair::Pairing = serde_json::from_slice(r.bytes()).unwrap();
    assert_eq!(p.url, format!("https://rush.test/#pair={}", p.code));
    assert!(!String::from_utf8_lossy(r.bytes()).contains(TOKEN));
    let login = |code: &str| {
        call(
            &s,
            "POST",
            "/api/login",
            &format!(r#"{{"code":"{code}"}}"#),
            &[("Origin", "https://rush.test"), json],
        )
    };
    let r = login(&p.code);
    assert_eq!(r.status, 200);
    assert!(r.get("Set-Cookie").starts_with("rush_token="));
    assert!(
        r.get("Set-Cookie")
            .contains("; Path=/; Max-Age=34560000; HttpOnly; SameSite=Strict")
    );
    assert_eq!(login(&p.code).status, 401, "the code worked twice");
}

#[test]
fn the_web_app_follows_its_switch() {
    let _h = home();
    let s = server(vec![]);
    update_config(|c| c.web = false).unwrap();
    let r = call(&s, "GET", "/", "", &[]);
    assert_eq!(r.status, 404);
    assert_eq!(
        String::from_utf8_lossy(r.bytes()),
        "The web app is off on this machine: Settings › Remote in rush turns it on.\n"
    );
    assert_eq!(
        call(
            &s,
            "GET",
            "/api/sessions",
            "",
            &[("Authorization", &bearer(TOKEN))]
        )
        .status,
        200
    );
    update_config(|c| c.web = true).unwrap();
    let r = call(&s, "GET", "/", "", &[]);
    assert_eq!(r.get("Content-Type"), "text/html; charset=utf-8");
    assert_eq!(r.get("Cache-Control"), "no-cache");
    let page = String::from_utf8_lossy(r.bytes()).into_owned();
    assert!(page.contains("<html"));
    assert_eq!(call(&s, "GET", "/nope.js", "", &[]).status, 404);
    // What the page loads is named for this build, to be kept; asked for by
    // another name, or another build's, it's asked for again next time.
    let id = crate::web::app_id();
    for f in ["app.css", "core.js", "lists.js", "session.js", "app.js"] {
        assert!(page.contains(&format!("=/{f}?v={id}>")), "{f}");
        for (path, kept) in [
            (format!("/{f}?v={id}"), true),
            (format!("/{f}?v=old"), false),
            (format!("/{f}"), false),
        ] {
            let r = call(&s, "GET", &path, "", &[]);
            assert_eq!(r.status, 200, "{path}");
            assert_eq!(r.get("Cache-Control").contains("immutable"), kept, "{path}");
        }
    }
}

/// Each sign-in is a device of its own; revoking one locks only it out. A
/// cookie from before devices becomes one at the app's first request.
#[test]
fn devices_sign_in_and_revoke() {
    let _h = home();
    let s = server(vec![]);
    let sign_in = |ua: &str| -> String {
        let r = call(
            &s,
            "POST",
            "/api/login",
            &format!(r#"{{"token":"{TOKEN}"}}"#),
            &[
                ("Origin", "http://rush.test"),
                ("Content-Type", "application/json"),
                ("User-Agent", ua),
            ],
        );
        assert_eq!(r.status, 200);
        let set = r.get("Set-Cookie");
        let v = set
            .split(';')
            .next()
            .unwrap()
            .strip_prefix("rush_token=")
            .unwrap()
            .to_string();
        assert_ne!(v, TOKEN);
        v
    };
    let phone = sign_in(
        "Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X) Version/19.0 Mobile/15E148 Safari/604.1",
    );
    let laptop =
        sign_in("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Chrome/140.0 Safari/537.36");
    assert_eq!(
        call(
            &s,
            "GET",
            "/api/sessions",
            "",
            &[("Cookie", &cookie(&phone))]
        )
        .status,
        200
    );
    let b = bearer(TOKEN);
    let r = call(&s, "GET", "/api/devices", "", &[("Authorization", &b)]);
    let body = String::from_utf8_lossy(r.bytes()).into_owned();
    assert!(!body.contains("tokenHash"), "{body}");
    let list: Vec<crate::devices::Device> = serde_json::from_str(&body).unwrap();
    assert_eq!(list.len(), 2);
    let names: Vec<&str> = list.iter().map(|d| d.name.as_str()).collect();
    assert!(
        names.contains(&"iPhone · Safari") && names.contains(&"Mac · Chrome"),
        "{names:?}"
    );
    let id = list
        .iter()
        .find(|d| d.name.starts_with("iPhone"))
        .unwrap()
        .id
        .clone();
    // The phone's list stream, open as it's unpaired, ends with it.
    let open = req(
        "GET",
        "/api/sessions/stream",
        "",
        &[("Cookie", &cookie(&phone))],
    );
    let stream = s.handler()(&open);
    assert!(matches!(stream.body, Body::Stream(_)));
    assert_eq!(s.live.count(&id), 1);
    assert!(!open.ctx.done());
    let r = call(
        &s,
        "POST",
        &format!("/api/devices/{id}/revoke"),
        "{}",
        &[("Authorization", &b), ("Content-Type", "application/json")],
    );
    assert_eq!(r.status, 200);
    assert!(open.ctx.done(), "an unpaired device kept its stream");
    drop(stream);
    assert_eq!(s.live.count(&id), 0);
    assert_eq!(
        call(
            &s,
            "GET",
            "/api/sessions",
            "",
            &[("Cookie", &cookie(&phone))]
        )
        .status,
        401
    );
    assert_eq!(
        call(
            &s,
            "GET",
            "/api/sessions",
            "",
            &[("Cookie", &cookie(&laptop))]
        )
        .status,
        200
    );
    let r = call(
        &s,
        "GET",
        "/api/machines",
        "",
        &[("Cookie", &cookie(TOKEN))],
    );
    assert_eq!(r.status, 200);
    assert!(r.get("Set-Cookie").starts_with("rush_token="));
    assert!(!r.get("Set-Cookie").contains(TOKEN));
    assert_eq!(s.devs.all().len(), 2);
    assert_eq!(
        String::from_utf8_lossy(r.bytes()),
        "[{\"name\":\"hub\",\"self\":true}]\n"
    );
}

/// A writer that ends its stream once it holds want events.
struct Until {
    out: Arc<Mutex<Vec<u8>>>,
    want: usize,
}

impl Write for Until {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let mut o = self.out.lock().unwrap();
        if String::from_utf8_lossy(&o).matches("data: ").count() >= self.want {
            return Err(std::io::Error::other("enough"));
        }
        o.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn stream(r: Response, want: usize) -> String {
    let out: Arc<Mutex<Vec<u8>>> = Arc::default();
    if let Body::Stream(f) = r.body {
        f(&mut Until {
            out: out.clone(),
            want,
        });
    }
    String::from_utf8_lossy(&out.lock().unwrap()).into_owned()
}

/// A session whose host isn't running gives its info, and the stream ends
/// when the client goes.
#[test]
fn events_of_a_stopped_session() {
    let _h = home();
    let s = server(vec![]);
    let dir = rush_host::dir("d4d4d4d4");
    std::fs::create_dir_all(&dir).unwrap();
    let info = Info {
        id: "d4d4d4d4".into(),
        name: "past".into(),
        state: "stopped".into(),
        host_pid: 0,
        updated_at: Time::now(),
        ..Info::default()
    };
    std::fs::write(dir.join("info.json"), serde_json::to_vec(&info).unwrap()).unwrap();
    let r = call(
        &s,
        "GET",
        "/api/sessions/d4d4d4d4/events",
        "",
        &[("Authorization", &bearer(TOKEN))],
    );
    assert_eq!(r.get("Content-Type"), "text/event-stream");
    // The writer refuses the keepalive after these two, which ends it.
    let got = stream(r, 2);
    assert!(
        got.starts_with("data: {\"e\":null,\"t\":\"reset\"}\n\n"),
        "{got}"
    );
    assert!(got.contains("\"t\":\"info\""), "{got}");
    assert!(got.contains("\"name\":\"past\""), "{got}");
}

#[test]
fn browser_resumes_a_live_ring_at_the_host_info_boundary() {
    let _h = home();
    let s = server(vec![]);
    let mut replay = rush_host::lines::echo_line("start here", &[], None);
    replay.push(b'\n');
    let _host = fake_host_with_replay("aa11aa11", "live", "", replay);
    let get = |after: &str, n| {
        let r = call(
            &s,
            "GET",
            "/api/sessions/aa11aa11/events?resume=1",
            "",
            &[("Authorization", &bearer(TOKEN)), ("Last-Event-ID", after)],
        );
        stream(r, n)
    };
    let first = get("", 3);
    let id = first.lines().find_map(|l| l.strip_prefix("id: ")).unwrap();
    assert!(
        first.contains("start here") && first.contains(r#""t":"ready""#),
        "{first}"
    );
    let next = get(id, 2);
    assert!(
        next.contains(r#""t":"resume""#) && next.contains(r#""t":"ready""#),
        "{next}"
    );
    assert!(!next.contains("start here") && !next.contains("reset"));
}

#[test]
fn browser_reconnect_skips_the_delivered_prefix_and_detects_rewrites() {
    let _h = home();
    let id = "1234abcd";
    let s = paged_server(id, "plain", 3);
    let get = |after: &str, n| {
        let r = call(
            &s,
            "GET",
            &format!("/api/sessions/{id}/events?resume=1"),
            "",
            &[("Authorization", &bearer(TOKEN)), ("Last-Event-ID", after)],
        );
        stream(r, n)
    };
    let first = get("", 5);
    let ids: Vec<_> = first
        .lines()
        .filter_map(|l| l.strip_prefix("id: "))
        .collect();
    assert_eq!(ids.len(), 3, "{first}");
    assert!(first.contains(r#""t":"ready""#));
    let rest = get(ids[1], 3);
    assert!(
        rest.contains(r#""t":"resume""#) && rest.contains("line 002"),
        "{rest}"
    );
    assert!(!rest.contains("line 001") && !rest.contains("reset"));
    assert!(rest.contains(ids[2]));
    let path = rush_host::dir(id).join("pro/s1.log");
    std::fs::write(path, "replaced\nline 001\nline 002\n").unwrap();
    let rewritten = get(ids[2], 1);
    assert!(rewritten.contains(r#""t":"restart""#), "{rewritten}");
}

#[test]
fn the_sessions_stream_starts_with_the_list() {
    let _h = home();
    let s = server(vec![]);
    let dir = rush_host::dir("c3c3c3c3");
    std::fs::create_dir_all(&dir).unwrap();
    let info = Info {
        id: "c3c3c3c3".into(),
        name: "first".into(),
        state: "idle".into(),
        updated_at: Time::now(),
        ..Info::default()
    };
    std::fs::write(dir.join("info.json"), serde_json::to_vec(&info).unwrap()).unwrap();
    let r = call(
        &s,
        "GET",
        "/api/sessions/stream",
        "",
        &[("Authorization", &bearer(TOKEN))],
    );
    assert_eq!(r.get("Content-Type"), "text/event-stream");
    let got = stream(r, 1);
    assert!(got.starts_with("data: {\"sessions\":["), "{got}");
    assert!(got.contains("\"name\":\"first\""), "{got}");
    assert!(got.contains("\"alive\":false"), "{got}");
    // The web app's: rows, and no session it leaves out.
    let run = Info {
        id: "d4d4d4d4".into(),
        name: "a run long over".into(),
        updated_at: Time::from_ms(1),
        meta: [("spawnedBy".to_string(), "c3c3c3c3".to_string())].into(),
        ..info
    };
    let dir = rush_host::dir("d4d4d4d4");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("info.json"), serde_json::to_vec(&run).unwrap()).unwrap();
    let r = call(
        &s,
        "GET",
        "/api/sessions/stream?rows=1",
        "",
        &[("Authorization", &bearer(TOKEN))],
    );
    let got = stream(r, 2);
    // First which web app serve has, as the page it serves says its own.
    let page = call(&s, "GET", "/", "", &[]);
    let crate::http::Body::Bytes(page) = page.body else {
        panic!("not bytes");
    };
    let page = String::from_utf8(page).unwrap();
    let app = page.split("data-app=").nth(1).unwrap();
    let app = &app[..app.find('>').unwrap()];
    assert_ne!(app, "dev");
    assert!(
        got.starts_with(&format!(
            "data: {{\"app\":\"{app}\"}}\n\ndata: {{\"rows\":["
        )),
        "{got}"
    );
    assert!(got.contains("\"name\":\"first\""), "{got}");
    assert!(!got.contains("a run long over"), "{got}");
}

#[test]
fn a_hosts_lines_as_the_web_app_reads_them() {
    use crate::server::wire_line;
    assert_eq!(
        wire_line(br#"{"type":"agtop_answered","request_id":"r1"}"#).unwrap(),
        br#"{"e":{"ID":"r1"},"t":"answered"}"#
    );
    assert_eq!(
        wire_line(br#"{"type":"agtop_error","error":"no"}"#).unwrap(),
        br#"{"e":{"Error":"no"},"t":"error"}"#
    );
    assert!(wire_line(b"rubbish").is_none());
}

/// attachPeers on attaches each peer, with no terminal; off ends it.
#[test]
fn attach_peers_follows_its_switch() {
    let _h = home();
    let (url, stop) = on_loopback(Arc::new(|_: &Request| Response::new(200, "[]")));
    update_config(|c| c.attach_peers = true).unwrap();
    let ctx = Ctx::new();
    let c2 = ctx.clone();
    let cfg = Config {
        peers: vec![Peer {
            name: "box".into(),
            url,
            token: "t".into(),
        }],
        ..Config::default()
    };
    let log: crate::expose::Log = Arc::new(Mutex::new(Vec::<u8>::new()));
    let t = std::thread::spawn(move || crate::attach::attach_peers(&c2, &cfg, &log));
    let there = || crate::git::unreachable("box").exists();
    until("box attached", there);
    update_config(|c| c.attach_peers = false).unwrap();
    until("box let go", || !there());
    ctx.cancel();
    t.join().unwrap();
    stop.cancel();
}

/// Waits for ok, at most 15s: what it waits on is a thread of its own.
fn until(what: &str, ok: impl Fn() -> bool) {
    let end = std::time::Instant::now() + Duration::from_secs(15);
    while std::time::Instant::now() < end {
        if ok() {
            return;
        }
        std::thread::park_timeout(Duration::from_millis(10));
    }
    panic!("timed out: {what}");
}

// ── history pages ──
use rush_core::adapter::{
    Adapter, Features, HistoryReader, HistoryWindow, Kind, Level, Profile, Session,
    TranscriptLocator,
};
use rush_core::event::{Event, Message, Part, PartKind};

/// An agent whose history pages: a transcript of one-word lines, each
/// line one message event at the byte it starts (a page's cursor), its
/// transcript where its profile's dir keeps <session>.log.
struct Paged;

impl Adapter for Paged {
    fn kind(&self) -> Kind {
        Kind::from("paged")
    }
    fn name(&self) -> String {
        "Paged".into()
    }
    fn features(&self) -> Features {
        Features::default()
    }
    fn level(&self) -> Level {
        Level::default()
    }
    fn profiles(&self) -> Vec<Profile> {
        Vec::new()
    }
    rush_core::has!(history_window: HistoryWindow, transcript_locator: TranscriptLocator);
}

impl TranscriptLocator for Paged {
    fn transcript_path(&self, p: &Profile, _: &str, sid: &str) -> String {
        std::path::Path::new(&p.dir)
            .join(format!("{sid}.log"))
            .to_string_lossy()
            .into_owned()
    }
}

fn line_message(line: &[u8]) -> Event {
    Event::Message(Message {
        role: "user".into(),
        parts: vec![Part {
            kind: PartKind::Text,
            text: String::from_utf8_lossy(line.trim_ascii()).into_owned(),
            ..Part::default()
        }],
        ..Message::default()
    })
}

impl HistoryWindow for Paged {
    fn history_window(
        &self,
        s: &Session,
        from: u64,
        end: u64,
    ) -> rush_core::adapter::Result<Vec<(u64, Vec<Event>)>> {
        let b = std::fs::read(&s.transcript).unwrap_or_default();
        let mut out = Vec::new();
        let mut at = 0u64;
        for line in b.split_inclusive(|&c| c == b'\n') {
            let next = at + line.len() as u64;
            if at >= from && next <= end && !line.trim_ascii().is_empty() {
                out.push((at, vec![line_message(line)]));
            }
            at = next;
        }
        Ok(out)
    }
}

/// The same agent without windows, paging by count through its whole
/// history — one line per event, wherever its transcripts are named
/// ("plain": s1.log, "listed": s1.jsonl, as Claude Code names them so
/// subagents sit beside them).
struct Files {
    kind: &'static str,
    ext: &'static str,
}

impl Adapter for Files {
    fn kind(&self) -> Kind {
        Kind::from(self.kind)
    }
    fn name(&self) -> String {
        "Files".into()
    }
    fn features(&self) -> Features {
        Features::default()
    }
    fn level(&self) -> Level {
        Level::default()
    }
    fn profiles(&self) -> Vec<Profile> {
        Vec::new()
    }
    rush_core::has!(
        history_reader: HistoryReader,
        transcript_locator: TranscriptLocator,
        context_windower: ContextWindower,
    );
}

/// Its models run with a 200k window; one it doesn't know, none.
impl rush_core::adapter::ContextWindower for Files {
    fn context_window(&self, model: &str) -> i64 {
        if model == "big" { 200_000 } else { 0 }
    }
}

impl TranscriptLocator for Files {
    fn transcript_path(&self, p: &Profile, _: &str, sid: &str) -> String {
        std::path::Path::new(&p.dir)
            .join(format!("{sid}.{}", self.ext))
            .to_string_lossy()
            .into_owned()
    }
}

impl HistoryReader for Files {
    fn history(
        &self,
        s: &Session,
        _: i64,
        _: usize,
        each: &mut dyn FnMut(Vec<Event>) -> bool,
    ) -> rush_core::adapter::Result<()> {
        let b = std::fs::read(&s.transcript).unwrap_or_default();
        // a line "end <total>" ends the turn, saying what the whole
        // session had spent by then (as an agent's turn end does)
        let evs: Vec<Event> = b
            .split_inclusive(|&c| c == b'\n')
            .filter(|l| !l.trim_ascii().is_empty())
            .map(|l| {
                let t = l.trim_ascii();
                if t.starts_with(b"end") {
                    let cost = std::str::from_utf8(&t[3..])
                        .ok()
                        .and_then(|s| s.trim().parse::<f64>().ok())
                        .unwrap_or(0.0);
                    Event::TurnEnd(rush_core::event::TurnEnd {
                        reason: "done".into(),
                        cost,
                        ..Default::default()
                    })
                } else {
                    line_message(l)
                }
            })
            .collect();
        if !evs.is_empty() {
            each(evs);
        }
        Ok(())
    }
}

/// One stopped session of kind with a transcript of n lines in its
/// profile's dir, and the server that knows the agents.
fn paged_server(id: &str, kind: &str, lines: usize) -> Arc<Server> {
    let reg = rush_core::adapter::Registry::new();
    reg.register(Paged);
    reg.register(rush_codex::Codex::with_env("", "", || true));
    reg.register(Files {
        kind: "plain",
        ext: "log",
    });
    reg.register(Files {
        kind: "listed",
        ext: "jsonl",
    });
    let mut s = Server::new(Config::default(), TOKEN.into(), reg);
    s.bad_guess = Duration::ZERO;
    let s = Arc::new(s);
    let dir = rush_host::dir(id);
    let pro = dir.join("pro");
    std::fs::create_dir_all(&pro).unwrap();
    let body: String = (0..lines).map(|i| format!("line {i:03}\n")).collect();
    let ext = if kind == "listed" { "jsonl" } else { "log" };
    std::fs::write(pro.join(format!("s1.{ext}")), &body).unwrap();
    let cfg = format!(
        r#"{{"id":"{id}","kind":"{kind}","sessionId":"s1","account":{{"name":"","configDir":{}}}}}"#,
        serde_json::to_string(pro.to_str().unwrap()).unwrap()
    );
    std::fs::write(dir.join("config.json"), cfg).unwrap();
    let info = Info {
        id: id.into(),
        kind: kind.into(),
        session_id: "s1".into(),
        state: "stopped".into(),
        host_pid: 0,
        updated_at: Time::now(),
        ..Info::default()
    };
    std::fs::write(dir.join("info.json"), serde_json::to_vec(&info).unwrap()).unwrap();
    s
}

/// The answer of one endpoint as JSON.
fn page_json(r: Response) -> Value {
    assert_eq!(r.status, 200, "{}", r.status);
    match r.body {
        crate::http::Body::Bytes(b) => serde_json::from_slice(&b).unwrap(),
        _ => panic!("not bytes"),
    }
}

fn texts(v: &Value) -> Vec<String> {
    v["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["e"]["Parts"][0]["Text"].as_str().unwrap().to_string())
        .collect()
}

/// History pages back: the newest page first, each cursor naming the
/// next, until the start — never the whole history at once — with
/// appends leaving a page put and a rewrite answering reset.
#[test]
fn history_pages_back_before_a_cursor() {
    let _h = home();
    let s = paged_server("e5e5e5e5", "paged", 90);
    let get = |q: &str| {
        call(
            &s,
            "GET",
            &format!("/api/sessions/e5e5e5e5/events/before{q}"),
            "",
            &[("Authorization", &bearer(TOKEN))],
        )
    };

    // the token still counts
    let r = call(&s, "GET", "/api/sessions/e5e5e5e5/events/before", "", &[]);
    assert_eq!(r.status, 401);

    // paging to the start, thirty a page. Each page reads oldest-first
    // (it's prepended above the seam), the pages come newest-first.
    let (mut cur, mut seen, mut pages) = (None::<String>, Vec::<Vec<String>>::new(), 0);
    loop {
        let q = match &cur {
            Some(c) => format!("?limit=30&cursor={c}"),
            None => "?limit=30".into(),
        };
        let v = page_json(get(&q));
        let got = texts(&v);
        assert!(!got.is_empty(), "an empty page before the start");
        assert!(got.len() <= 30, "a page over its limit");
        pages += 1;
        seen.push(got);
        let more = v["more"].as_bool().unwrap();
        cur = v["cursor"].as_str().map(String::from);
        if !more {
            break;
        }
        assert!(cur.is_some(), "more without a cursor");
    }
    assert_eq!(pages, 3, "{pages} pages for 90 lines");
    let want: Vec<String> = (0..90).map(|i| format!("line {i:03}")).collect();
    let all: Vec<String> = seen.into_iter().rev().flatten().collect();
    assert_eq!(all, want, "the pages in order");

    // a page asked for again after the transcript grew: the same answer
    let first = {
        let v = page_json(get("?limit=30"));
        v["cursor"].as_str().unwrap().to_string()
    };
    let pro = rush_host::dir("e5e5e5e5").join("pro");
    let mut body = std::fs::read_to_string(pro.join("s1.log")).unwrap();
    // A stream's cut says how many of the newest are out: the page is what
    // came before those, and its cursor a place in the file.
    let after = page_json(get("?limit=30&cursor=12"));
    let newest = texts(&page_json(get("?limit=42")));
    assert_eq!(texts(&after), newest[..30]);
    assert!(after["cursor"].as_str().unwrap().contains('-'));
    let before = page_json(get(&format!("?limit=30&cursor={first}")));
    body.push_str("line 090\nline 091\n");
    std::fs::write(pro.join("s1.log"), &body).unwrap();
    let after = page_json(get(&format!("?limit=30&cursor={first}")));
    assert_eq!(texts(&before), texts(&after), "appends moved a page");

    // a rewrite shorter than where paging began: reset, for the app to
    // start its stream over
    std::fs::write(pro.join("s1.log"), "only one\n").unwrap();
    let v = page_json(get(&format!("?limit=30&cursor={first}")));
    assert_eq!(v["reset"], true, "{v}");

    // a bad cursor is refused
    for bad in ["nonsense", "9-10", "-1", "10-"] {
        let r = get(&format!("?cursor={bad}"));
        assert_eq!(r.status, 400, "{bad}");
    }

    // a session that isn't: 404
    let r = call(
        &s,
        "GET",
        "/api/sessions/nope/events/before",
        "",
        &[("Authorization", &bearer(TOKEN))],
    );
    assert_eq!(r.status, 404);
}

/// An agent without windows pages by count: the same walk, a number for
/// a cursor.
#[test]
fn an_agent_without_windows_pages_by_count() {
    let _h = home();
    let s = paged_server("f6f6f6f6", "plain", 20);
    let get = |q: &str| {
        call(
            &s,
            "GET",
            &format!("/api/sessions/f6f6f6f6/events/before{q}"),
            "",
            &[("Authorization", &bearer(TOKEN))],
        )
    };
    let v = page_json(get("?limit=6"));
    let got = texts(&v);
    assert_eq!(
        (got.first().unwrap(), got.last().unwrap(), got.len()),
        (&"line 014".to_string(), &"line 019".to_string(), 6)
    );
    assert_eq!(v["more"], true);
    let cur = v["cursor"].as_str().unwrap().to_string();
    assert!(cur.chars().all(|c| c.is_ascii_digit()), "{cur}");
    let v = page_json(get(&format!("?limit=6&cursor={cur}")));
    let got = texts(&v);
    assert_eq!(
        (got.first().unwrap(), got.last().unwrap(), got.len()),
        (&"line 008".to_string(), &"line 013".to_string(), 6)
    );
    let cur = v["cursor"].as_str().unwrap().to_string();
    let v = page_json(get(&format!("?limit=100&cursor={cur}")));
    assert_eq!((texts(&v).len(), v["more"].as_bool().unwrap()), (8, false));
    assert_eq!(texts(&v).first().unwrap(), "line 000");
}

/// The session's other tabs: its overview as its whole transcript reads
/// it, its subagents as they sit beside the transcript, and one
/// subagent's own history — each behind the token, each 404'd without.
#[test]
fn a_sessions_tabs_are_served() {
    let _h = home();
    let s = paged_server("d7d7d7d7", "listed", 5);
    let pro = rush_host::dir("d7d7d7d7").join("pro");
    // five turns, each ended saying the session had spent another cent
    // (a turn's end cost is the session's total so far, so the totals
    // climb: each turn's own slice is a cent)
    let body: String = (0..5)
        .flat_map(|i| {
            [
                format!("line {i:03}\n"),
                format!("end {:.02}\n", (i as f64 + 1.0) * 0.01),
            ]
        })
        .collect();
    std::fs::write(pro.join("s1.jsonl"), &body).unwrap();
    // two subagents, as Claude Code writes them beside the transcript:
    // a meta to say what each is, a transcript of its own
    let sub = pro.join("s1/subagents");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(
        sub.join("agent-abc.meta.json"),
        r#"{"agentType":"Explore","description":"find the paging bug","model":"sonnet","toolUseId":"call080","spawnDepth":1}"#,
    )
    .unwrap();
    std::fs::write(
        sub.join("agent-abc.jsonl"),
        concat!(
            "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"reading server.rs\"}]}}\n",
            "line 001\n"
        ),
    )
    .unwrap();
    std::fs::write(
        sub.join("agent-def.meta.json"),
        r#"{"agentType":"Plan","description":"map the modules","model":"opus","toolUseId":"","spawnDepth":2}"#,
    )
    .unwrap();

    let get = |p: &str| {
        call(
            &s,
            "GET",
            &format!("/api/sessions/d7d7d7d7{p}"),
            "",
            &[("Authorization", &bearer(TOKEN))],
        )
    };

    // the token still counts, on each of them
    for p in ["/overview", "/subagents", "/subagents/abc/events"] {
        let r = call(&s, "GET", &format!("/api/sessions/d7d7d7d7{p}"), "", &[]);
        assert_eq!(r.status, 401, "{p}");
    }
    // a session that isn't
    for p in ["/overview", "/subagents", "/subagents/abc/events"] {
        let r = call(
            &s,
            "GET",
            &format!("/api/sessions/nope{p}"),
            "",
            &[("Authorization", &bearer(TOKEN))],
        );
        assert_eq!(r.status, 404, "{p}");
    }

    // the overview: what the transcript says of it — five turns, a cent
    // apiece as each turn's end said the session had spent
    let v = page_json(get("/overview"));
    assert_eq!(v["turns"], 5, "{v}");
    assert!((v["cost"].as_f64().unwrap() - 0.05).abs() < 1e-9, "{v}");
    assert_eq!(v["turnCosts"].as_array().unwrap().len(), 5, "{v}");
    assert_eq!(v["input"], 0, "{v}");
    assert_eq!(v["tools"].as_array().unwrap().len(), 0, "{v}");
    assert_eq!(v["models"].as_object().unwrap().len(), 0, "{v}");
    // a transcript that doesn't say its window has the one its agent runs
    // the session's model with
    assert_eq!(v["window"], 0, "no model, no window: {v}");
    let p = rush_host::dir("d7d7d7d7").join("info.json");
    let mut i: Info = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    i.model = "big".into();
    std::fs::write(&p, serde_json::to_vec(&i).unwrap()).unwrap();
    let v = page_json(get("/overview"));
    assert_eq!(v["window"], 200_000, "{v}");

    // the subagents: what each is, and what the one with a transcript
    // last said
    let v = page_json(get("/subagents"));
    let subs = v["subagents"].as_array().unwrap();
    assert_eq!(subs.len(), 2, "{v}");
    assert_eq!(subs[0]["id"], "abc", "{v}");
    assert_eq!(subs[0]["type"], "Explore");
    assert_eq!(subs[0]["description"], "find the paging bug");
    assert_eq!(subs[0]["model"], "sonnet");
    assert_eq!(subs[0]["toolUseId"], "call080");
    assert_eq!(subs[0]["depth"], 1);
    assert_eq!(subs[0]["activity"], "reading server.rs", "{v}");
    assert_eq!(subs[1]["id"], "def");
    assert_eq!(subs[1]["activity"], "", "no transcript, nothing said");

    // a subagent's own history, newest-held like any other
    let v = page_json(get("/subagents/abc/events?limit=1"));
    let got = texts(&v);
    assert_eq!(got.len(), 1, "{v}");
    assert_eq!(got[0], "line 001");
    // one that isn't
    let r = get("/subagents/nope/events");
    assert_eq!(r.status, 404);
}

/// The feed on the dashboard: the board whole, whether it takes posts,
/// and a chirp, a reply and a resolve through it as you.
#[test]
fn the_feed_is_served() {
    let _h = home();
    let s = server(vec![]);
    let b = bearer(TOKEN);
    let json = ("Content-Type", "application/json");
    // home() clears serve's own files, not the board and the state
    // config that say what the feed is
    let home = rush_state::dir();
    let _ = std::fs::remove_dir_all(home.join("community"));
    let _ = std::fs::remove_file(home.join("config.json"));

    // the token counts, both ways
    for m in ["GET", "POST"] {
        let r = call(&s, m, "/api/feed", "", &[]);
        assert_eq!(r.status, 401, "{m}");
    }

    // an empty board, and posting needs the feed on
    let v = page_json(call(&s, "GET", "/api/feed", "", &[("Authorization", &b)]));
    assert_eq!(v["threads"].as_array().unwrap().len(), 0, "{v}");
    assert_eq!(v["on"], false, "{v}");
    let r = call(
        &s,
        "POST",
        "/api/feed",
        r#"{"op":"post","text":"anyone building?"}"#,
        &[("Authorization", &b), json],
    );
    assert_eq!(r.status, 400, "{}", String::from_utf8_lossy(r.bytes()));

    // the user turns it on
    let mut st = rush_state::Store::load();
    st.config.feed = true;
    st.save_config().unwrap();

    // a chirp: the first line is its title, the author is you
    let r = call(
        &s,
        "POST",
        "/api/feed",
        "{\"op\":\"post\",\"text\":\"who's running a build?\\nmy tests crawl\"}",
        &[("Authorization", &b), json],
    );
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(r.bytes()));
    let v = page_json(call(&s, "GET", "/api/feed", "", &[("Authorization", &b)]));
    assert_eq!(v["on"], true, "{v}");
    let threads = v["threads"].as_array().unwrap();
    assert_eq!(threads.len(), 1, "{v}");
    assert_eq!(threads[0]["title"], "who's running a build?", "{v}");
    assert_eq!(threads[0]["author"]["name"], "You", "{v}");
    assert_eq!(threads[0]["resolved"], false, "{v}");
    let msgs = threads[0]["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 1, "{v}");
    assert_eq!(msgs[0]["text"], "who's running a build?\nmy tests crawl");
    let id = threads[0]["id"].as_str().unwrap().to_string();

    // a reply, then a resolve — each lands on the thread
    let r = call(
        &s,
        "POST",
        "/api/feed",
        "{\"op\":\"reply\",\"text\":\"it was me, sorry\"}",
        &[("Authorization", &b), json],
    );
    assert_eq!(r.status, 400, "a reply names its thread");
    let r = call(
        &s,
        "POST",
        "/api/feed",
        &format!("{{\"op\":\"reply\",\"id\":\"{id}\",\"text\":\"it was me, sorry\"}}"),
        &[("Authorization", &b), json],
    );
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(r.bytes()));
    let r = call(
        &s,
        "POST",
        "/api/feed",
        &format!("{{\"op\":\"resolve\",\"id\":\"{id}\",\"resolve\":true}}"),
        &[("Authorization", &b), json],
    );
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(r.bytes()));
    let v = page_json(call(&s, "GET", "/api/feed", "", &[("Authorization", &b)]));
    let t = &v["threads"][0];
    assert_eq!(t["messages"].as_array().unwrap().len(), 2, "{v}");
    assert_eq!(t["messages"][1]["text"], "it was me, sorry", "{v}");
    assert_eq!(t["messages"][1]["author"]["name"], "You", "{v}");
    assert_eq!(t["resolved"], true, "{v}");

    // what isn't a post
    for (name, body) in [
        ("no text", r#"{"op":"post","text":"  "}"#),
        ("no op", r#"{"text":"anything"}"#),
        ("no thread", r#"{"op":"resolve"}"#),
        ("not json", "just words"),
    ] {
        let r = call(
            &s,
            "POST",
            "/api/feed",
            body,
            &[("Authorization", &b), json],
        );
        assert_eq!(r.status, 400, "{name}");
    }
}

#[test]
fn agents_include_only_this_parents_codex_threads_and_hosted_runs() {
    let _h = home();
    let id = "2345abcd";
    let server = paged_server(id, "codex", 0);
    let dir = rush_host::dir(id).join("pro/sessions/2026/12/12");
    std::fs::create_dir_all(&dir).unwrap();
    for (kid, parent) in [("mine", "s1"), ("other", "s2")] {
        let records = [
            serde_json::json!({"type":"session_meta","payload":{"id":kid,"source":{"subagent":{"thread_spawn":{"parent_thread_id":parent,"agent_path":"/root/trace"}}}}}),
            serde_json::json!({"type":"turn_context","payload":{"model":"gpt-test"}}),
            serde_json::json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Found the cause"}]}}),
            serde_json::json!({"type":"event_msg","payload":{"type":"task_complete"}}),
        ];
        let mut body = String::new();
        for mut record in records {
            record["timestamp"] = "2026-12-12T12:00:00Z".into();
            body.push_str(&record.to_string());
            body.push('\n');
        }
        std::fs::write(dir.join(format!("rollout-x-{kid}.jsonl")), body).unwrap();
    }
    let mut child = Info {
        id: "abcd1234".into(),
        kind: "kimi".into(),
        name: "Review".into(),
        ..Info::default()
    };
    child.meta.insert("spawnedBy".into(), id.into());
    let home = rush_host::dir(&child.id);
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("info.json"), serde_json::to_vec(&child).unwrap()).unwrap();
    let get = |suffix: &str| {
        call(
            &server,
            "GET",
            &format!("/api/sessions/{id}/subagents{suffix}"),
            "",
            &[("Authorization", &bearer(TOKEN))],
        )
    };
    let listing = page_json(get(""));
    let agents = listing["subagents"].as_array().unwrap();
    assert_eq!(agents.len(), 2, "{listing}");
    assert_eq!(agents[0]["id"], "mine");
    assert_eq!(agents[0]["model"], "gpt-test");
    assert_eq!(agents[0]["description"], "trace");
    assert_eq!(agents[0]["activity"], "Found the cause");
    assert_eq!(agents[1]["hosted"], child.id);
    assert!(
        page_json(get("/mine/events"))
            .to_string()
            .contains("Found the cause")
    );
    assert_eq!(get("/other/events").status, 404);
}

#[test]
fn a_fresh_browser_load_is_a_page_of_both_live_and_saved_history() {
    let _h = home();
    let mut replay = Vec::new();
    for n in 0..500 {
        let msg = line_message(format!("line {n:03}").as_bytes());
        replay.extend(rush_host::lines::event_line(&msg).unwrap());
        replay.push(b'\n');
    }
    let _host = fake_host_with_replay("aa11aa12", "live", "", replay);
    let s = paged_server("aa11aa13", "plain", 500);
    let _long = paged_server("aa11aa14", "plain", 700);
    for (id, total) in [("aa11aa12", 500), ("aa11aa13", 500), ("aa11aa14", 700)] {
        let get = |suffix: &str, after: &str| {
            call(
                &s,
                "GET",
                &format!("/api/sessions/{id}/events{suffix}"),
                "",
                &[("Authorization", &bearer(TOKEN)), ("Last-Event-ID", after)],
            )
        };
        let first = stream(get("?resume=1&tail=1", ""), 83);
        assert!(
            first.contains(r#""t":"ready""#) && first.contains(&format!("line {:03}", total - 1)),
            "{id}"
        );
        assert_eq!(first.matches("id: ").count(), 80);
        assert!(!first.contains("line 419") && !first.contains("line 000"));
        let last = first
            .lines()
            .filter_map(|l| l.strip_prefix("id: "))
            .next_back()
            .unwrap();
        let next = stream(get("?resume=1&tail=1", last), 2);
        assert!(next.contains("resume") && next.contains("ready") && !next.contains("line "));
        let mut cursor = first
            .lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .map(|s| serde_json::from_str::<Value>(s).unwrap())
            .find(|v| v["t"] == "cut")
            .unwrap()["e"]["cursor"]
            .as_str()
            .unwrap()
            .to_owned();
        let mut at = total - 80;
        while at > 0 {
            assert!(cursor.starts_with("replay-") || cursor == "600");
            let older = page_json(get(&format!("/before?cursor={cursor}&limit=100"), ""));
            let end = at;
            let got = older["events"].as_array().unwrap();
            assert!(
                !got.is_empty() && got.len() <= 100,
                "{id} at {at}: {cursor}"
            );
            at -= got.len() as i32;
            assert_eq!(got[0]["e"]["Parts"][0]["Text"], format!("line {at:03}"));
            assert_eq!(
                got.last().unwrap()["e"]["Parts"][0]["Text"],
                format!("line {:03}", end - 1)
            );
            cursor = older["cursor"].as_str().unwrap().to_owned();
            assert_eq!(older["more"], at > 0);
        }
    }
}

#[test]
fn browser_tail_keeps_outstanding_requests_and_the_latest_large_record() {
    let _h = home();
    let s = server(vec![]);
    let mut replay = Vec::new();
    let mut append = |event| {
        replay.extend(rush_host::lines::event_line(&event).unwrap());
        replay.push(b'\n');
    };
    append(Event::TaskStarted(rush_core::event::TaskStarted {
        id: "still-running".into(),
        ..Default::default()
    }));
    append(Event::Question(rush_core::event::Question {
        id: "still-open".into(),
        ..Default::default()
    }));
    append(line_message(b"old text"));
    append(line_message(&vec![b'z'; 270_000]));
    let _host = fake_host_with_replay("aa11aa15", "live", "", replay);
    let got = stream(
        call(
            &s,
            "GET",
            "/api/sessions/aa11aa15/events?resume=1&tail=1",
            "",
            &[("Authorization", &bearer(TOKEN))],
        ),
        6,
    );
    assert!(got.contains("still-running") && got.contains("still-open"));
    assert!(!got.contains("old text") && got.contains("replay-"));
    assert!(got.contains(&"z".repeat(270_000)));
    assert!(got.contains(r#""t":"ready""#));
}

#[test]
fn what_agents_tell_each_other_is_replayed_where_it_came() {
    let _h = home();
    let s = server(vec![]);
    let mut replay = Vec::new();
    let mut append = |event| {
        replay.extend(rush_host::lines::event_line(&event).unwrap());
        replay.push(b'\n');
    };
    for n in 0..100 {
        if n == 10 || n == 95 {
            append(Event::Exchange(Box::new(rush_core::event::Exchange {
                archived: true,
                id: format!("x{n}"),
                direction: "received".into(),
                phase: "result".into(),
                text: format!("result {n}"),
                ..Default::default()
            })));
        }
        append(line_message(format!("line {n:03}").as_bytes()));
    }
    let _host = fake_host_with_replay("aa11aa16", "live", "", replay);
    let get = |suffix: &str| {
        call(
            &s,
            "GET",
            &format!("/api/sessions/aa11aa16/events{suffix}"),
            "",
            &[("Authorization", &bearer(TOKEN))],
        )
    };
    let got = stream(get("?resume=1&tail=1"), 84);
    let at = |t: &str| got.find(t).unwrap_or_else(|| panic!("no {t}"));
    assert!(at("line 094") < at("result 95") && at("result 95") < at("line 095"));
    assert!(!got.contains("result 10"), "its page isn't this one");
    let cursor = got
        .lines()
        .filter_map(|l| l.strip_prefix("data: "))
        .map(|s| serde_json::from_str::<Value>(s).unwrap())
        .find(|v| v["t"] == "cut")
        .unwrap()["e"]["cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let older = page_json(get(&format!("/before?cursor={cursor}&limit=100")));
    let events = older["events"].as_array().unwrap();
    assert_eq!(events.len(), 21, "{older}");
    assert_eq!(events[10]["e"]["Text"], "result 10");
}

/// A host sends its whole journal once its replay is over: each goes in by
/// its time, and one from before the page waits for its own.
#[test]
fn a_hosts_journal_goes_in_by_time() {
    let _h = home();
    let s = server(vec![]);
    let mut replay = Vec::new();
    let mut line = |l: Vec<u8>| {
        replay.extend(l);
        replay.push(b'\n');
    };
    let t0 = 1_790_000_000_000i64;
    for n in 0..100i64 {
        line(rush_host::lines::time_line(t0 + n * 1000));
        line(
            rush_host::lines::event_line(&line_message(format!("line {n:03}").as_bytes())).unwrap(),
        );
    }
    for n in [-500i64, 3, 40, 90, 200] {
        let e = Event::Exchange(Box::new(rush_core::event::Exchange {
            archived: true,
            at: t0 + n * 1000 + 500,
            id: format!("x{n}"),
            direction: "received".into(),
            phase: "result".into(),
            text: format!("result {n}."),
            ..Default::default()
        }));
        line(rush_host::lines::event_line(&e).unwrap());
    }
    let _host = fake_host_with_replay("aa11aa17", "live", "", replay);
    let got = stream(
        call(
            &s,
            "GET",
            "/api/sessions/aa11aa17/events?resume=1&tail=1",
            "",
            &[("Authorization", &bearer(TOKEN))],
        ),
        86,
    );
    let at = |t: &str| got.find(t).unwrap_or_else(|| panic!("no {t} in {got}"));
    for (after, what, before) in [
        ("line 040", "result 40.", "line 041"),
        ("line 090", "result 90.", "line 091"),
    ] {
        assert!(at(after) < at(what) && at(what) < at(before), "{what}");
    }
    assert!(at("line 099") < at("result 200."));
    assert!(
        !got.contains("result 3.") && !got.contains("result -500."),
        "not this page's"
    );
}

#[test]
fn what_you_said_is_yours_when_a_transcript_is_read_back() {
    let user = |text: &str| {
        Event::Message(
            serde_json::from_value(
                serde_json::json!({"Role":"user","Injected":true,"Parts":[{"Kind":0,"Text":text}]}),
            )
            .unwrap(),
        )
    };
    for (text, yours) in [
        ("fix the paging", true),
        ("is 1 < 2?", true),
        ("[Request interrupted by user]", false),
        (
            "<task-notification><status>done</status></task-notification>",
            false,
        ),
        ("<agent-message>x</agent-message>", false),
    ] {
        let v: Value = serde_json::from_str(&crate::server::as_told(&user(text)).unwrap()).unwrap();
        assert_eq!(v["e"]["Injected"] == true, !yours, "{text}");
    }
}

/// Accounts: which there are, switching, signing in and forgetting one,
/// with no credential in any answer.
mod accounts {
    use super::*;
    use rush_core::adapter::{
        self, Account, Accounts, Adapter, Conn, Driver, Features, Kind, Level, Loginer, Profile,
        SignInDone, Sink, StartOptions,
    };
    use rush_core::usage::Reading;
    use rush_state::vault::{FoundLogins, LoginKeeper};
    use rush_state::{Config as State, Login, Store};
    use serde_json::json;
    use std::process::Command;

    static USING: Mutex<String> = Mutex::new(String::new());

    struct Fake;

    impl Adapter for Fake {
        fn kind(&self) -> Kind {
            Kind::from("claude")
        }
        fn name(&self) -> String {
            "Claude Code".into()
        }
        fn features(&self) -> Features {
            Features::default()
        }
        fn level(&self) -> Level {
            Level::default()
        }
        fn profiles(&self) -> Vec<Profile> {
            vec![Profile::default()]
        }
        rush_core::has!(driver: Driver, accounts: Accounts, loginer: Loginer);
    }
    impl Driver for Fake {
        fn start(&self, _: StartOptions, _: Arc<dyn Sink>) -> adapter::Result<Box<dyn Conn>> {
            panic!("no session is started")
        }
    }
    impl Loginer for Fake {
        fn login(&self, _: &Profile) -> Command {
            let mut c = Command::new("sh");
            c.args([
                "-c",
                "echo open https://sign.test/in; printf 'Paste code here: '; read x; [ \"$x\" = good ] || { echo wrong code; exit 1; }",
            ]);
            c
        }
    }
    impl Accounts for Fake {
        fn current(&self, _: &Profile) -> adapter::Result<Account> {
            Ok(Account {
                id: USING.lock().unwrap().clone(),
                ..Account::default()
            })
        }
        fn switch(&self, _: &Profile, _: &Account) -> adapter::Result<()> {
            panic!("the keeper switches these")
        }
        fn sign_in(&self, _: &Profile) -> adapter::Result<(Command, SignInDone)> {
            panic!("the keeper signs these in")
        }
        fn forget(&self, _: &Account) -> adapter::Result<()> {
            panic!("the keeper forgets these")
        }
    }

    impl LoginKeeper for Fake {
        fn find_logins(&self, _: &State) -> FoundLogins {
            FoundLogins::default()
        }
        fn refresh_login(&self, _: &str, _: &State, _: &Login, _: bool) -> Reading {
            Reading::default()
        }
        fn renew_login(&self, _: &State, _: &Login) -> Result<(), String> {
            Ok(())
        }
        fn using_login(&self, _: &State) -> String {
            USING.lock().unwrap().clone()
        }
        fn use_login(&self, _: &State, l: &Login) -> std::io::Result<()> {
            *USING.lock().unwrap() = l.id.clone();
            Ok(())
        }
        fn adopt_login(&self, _: &Profile) -> std::io::Result<Login> {
            Ok(login("c", "c@x.test"))
        }
        fn forget_login(&self, _: &str) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn login(id: &str, name: &str) -> Login {
        Login {
            id: id.into(),
            name: name.into(),
            email: format!("{id}@x.test"),
            ..Login::default()
        }
    }

    #[test]
    fn are_switched_signed_in_and_forgotten() {
        let _h = home();
        let mut st = Store::load();
        st.config.logins = vec![login("a", "home"), login("b", "work")];
        st.save_config().unwrap();
        *USING.lock().unwrap() = "a".into();
        rush_state::health::failed(
            &rush_state::health::key("claude", "a"),
            "401 plan ended",
            rush_state::Time::now(),
        );

        let moved = Arc::new(Mutex::new(0));
        let mut s = Arc::into_inner(server(vec![])).unwrap();
        s.reg.register(Fake);
        s.logins = Some(Arc::new(Fake));
        let n = moved.clone();
        s.moved = Some(Arc::new(move |_| {
            *n.lock().unwrap() += 1;
            (0, 2)
        }));
        let s = Arc::new(s);
        let b = bearer(TOKEN);
        let h = [("Authorization", b.as_str())];
        let post = |p: &str, v: Value| {
            let r = call(&s, "POST", p, &v.to_string(), &h);
            let code = r.status;
            let Body::Bytes(b) = r.body else {
                panic!("a stream")
            };
            (code, serde_json::from_slice::<Value>(&b).unwrap())
        };
        let names = || {
            let v = page_json(call(&s, "GET", "/api/accounts", "", &h));
            v[0]["accounts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| {
                    (
                        a["name"].as_str().unwrap().to_string(),
                        a["current"] == true,
                    )
                })
                .collect::<Vec<_>>()
        };
        let own = |l: &[(&str, bool)]| -> Vec<(String, bool)> {
            l.iter().map(|(n, c)| (n.to_string(), *c)).collect()
        };

        for p in [
            "/api/accounts",
            "/api/accounts/use",
            "/api/accounts/signin/x",
        ] {
            assert_eq!(call(&s, "POST", p, "{}", &[]).status, 401, "{p}");
        }
        assert_eq!(call(&s, "GET", "/api/accounts/use", "", &h).status, 405);
        assert_eq!(names(), own(&[("home", true), ("work", false)]));

        // to another, and the sessions running are told
        for bad in ["nobody", ""] {
            let q = json!({"kind": "claude", "id": bad});
            assert_eq!(post("/api/accounts/use", q).0, 404);
        }
        let (code, v) = post("/api/accounts/use", json!({"kind": "claude", "id": "b"}));
        assert_eq!(
            (code, &v["name"], &v["waiting"]),
            (200, &json!("work"), &json!(2))
        );
        assert_eq!(*moved.lock().unwrap(), 1);
        assert_eq!(names(), own(&[("work", true), ("home", false)]));

        // never the one in use
        let (code, _) = post("/api/accounts/forget", json!({"kind": "claude", "id": "b"}));
        assert_eq!(code, 409);
        let (code, _) = post("/api/accounts/forget", json!({"kind": "claude", "id": "a"}));
        assert_eq!(code, 200);
        assert_eq!(names(), own(&[("work", true)]));

        // the page's link comes here, its code goes back
        let until = |id: &str, f: &dyn Fn(&Value) -> bool| {
            let p = format!("/api/accounts/signin/{id}");
            loop {
                let v = page_json(call(&s, "GET", &p, "", &h));
                if f(&v) {
                    return v;
                }
                std::thread::yield_now();
            }
        };
        for (code, name, error) in [("bad", "", "wrong code"), ("good", "third", "")] {
            let q = json!({"kind": "claude", "name": "third"});
            let id = post("/api/accounts/signin", q).1["id"].clone();
            let id = id.as_str().unwrap();
            let v = until(id, &|v| v["asks"] == true);
            assert_eq!(v["url"], "https://sign.test/in");
            let p = format!("/api/accounts/signin/{id}");
            assert_eq!(post(&p, json!({"code": "a\nb"})).0, 400);
            assert_eq!(post(&p, json!({"code": code})).0, 200);
            let v = until(id, &|v| v["ended"] == true);
            assert_eq!(v["name"], name);
            assert!(v["error"].as_str().unwrap().contains(error), "{v}");
        }
        assert_eq!(names(), own(&[("work", true), ("third", false)]));
        assert_eq!(post("/api/accounts/signin/gone", json!({})).0, 404);
    }
}

/// The terminal app for a browser: a rush of its own that's told the page's
/// colours, its screen sent whole characters at a time, keys and a new size
/// passed on, and the end said once. Not given where remote devices are
/// kept to some folders.
#[test]
fn the_terminal_app_in_a_browser() {
    use std::os::unix::fs::PermissionsExt;
    let _h = home();
    let d = tempfile::tempdir().unwrap();
    let exe = d.path().join("rush");
    std::fs::write(
        &exe,
        // draws it all on a resize, as rush does; what's written before a
        // page looks isn't kept
        r#"#!/bin/sh
stty raw -echo
printf '\033[c'
c=$(dd bs=1 count=59 2>/dev/null | tr -d '\033')
trap 'printf "args[%s] via[%s] colours[%s] size[%s] " "$*" "$RUSH_VIA" "$c" "$(stty size)"' WINCH
while [ "$l" != q ]; do
  l=
  read l && printf 'key[%s] \342\234\223 ' "$l"
done
"#,
    )
    .unwrap();
    std::fs::set_permissions(&exe, PermissionsExt::from_mode(0o755)).unwrap();
    crate::sshd::set_ssh_exe(Some(exe));
    std::fs::create_dir_all(rush_host::root().join("abc")).unwrap();
    let s = server(vec![]);
    let tok = bearer(TOKEN);
    let hdr = [("Authorization", tok.as_str())];
    let new = r##"{"cols":100,"rows":30,"open":"abc","text":"#e2ddd3","ground":"#16181c"}"##;
    assert_eq!(call(&s, "POST", "/api/term", new, &[]).status, 401);
    let odd = r#"{"cols":100,"rows":30,"open":"../x"}"#;
    assert_eq!(call(&s, "POST", "/api/term", odd, &hdr).status, 404);
    assert_eq!(call(&s, "GET", "/api/term/nope", "", &hdr).status, 404);

    let v = page_json(call(&s, "POST", "/api/term", new, &hdr));
    let at = format!("/api/term/{}", v["id"].as_str().unwrap());
    let out: Arc<Mutex<Vec<u8>>> = Arc::default();
    let r = call(&s, "GET", &at, "", &hdr);
    assert_eq!(r.status, 200);
    let to = out.clone();
    let reads = std::thread::spawn(move || {
        if let Body::Stream(f) = r.body {
            f(&mut Until {
                out: to,
                want: usize::MAX,
            });
        }
    });
    // what was drawn, put together from its events
    let drawn = || -> String {
        String::from_utf8_lossy(&out.lock().unwrap())
            .lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter_map(|v| v["o"].as_str().map(String::from))
            .collect()
    };
    let post = |b: &str| call(&s, "POST", &at, b, &hdr).status;
    let size = r#"{"size":{"cols":100,"rows":30}}"#;
    until("a whole frame", || {
        drawn().contains("size[30 100]") || post(size) != 204
    });
    assert!(drawn().contains("args[open abc] via[ssh]"), "{}", drawn());
    assert!(drawn().contains("rgb:e2e2/dddd/d3d3"), "{}", drawn());
    assert!(drawn().contains("rgb:1616/1818/1c1c"), "{}", drawn());
    assert_eq!(post(r#"{"keys":"a\n"}"#), 204);
    until("the key", || drawn().contains("key[a] ✓"));
    assert_eq!(post(r#"{"size":{"cols":120,"rows":40},"keys":"b\n"}"#), 204);
    until("the new size", || drawn().contains("size[40 120]"));
    assert!(!drawn().contains('\u{fffd}'), "{}", drawn());
    assert_eq!(post(r#"{"keys":"q\n"}"#), 204);
    until("the end", || {
        String::from_utf8_lossy(&out.lock().unwrap()).contains(r#"{"end":true}"#)
    });
    reads.join().unwrap();
    assert_eq!(post(r#"{"keys":"a"}"#), 410);
    assert_eq!(call(&s, "GET", &at, "", &hdr).status, 410);

    let mut kept = Server::new(
        Config {
            workspaces: vec!["/somewhere".into()],
            ..Config::default()
        },
        TOKEN.into(),
        rush_core::adapter::Registry::new(),
    );
    kept.bad_guess = Duration::ZERO;
    let kept = Arc::new(kept);
    assert_eq!(call(&kept, "POST", "/api/term", new, &hdr).status, 403);
    crate::sshd::set_ssh_exe(None);
}
