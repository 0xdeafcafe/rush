//! The APIs you added in Models › Providers: an address and a key, and
//! rush works out the rest. [`look`] asks the address how it answers
//! (Anthropic's Messages, OpenAI's Responses, OpenAI's Chat Completions)
//! and which models it serves; [`sync`] makes it a provider like rush's
//! own, in every harness that speaks one of those. Asking spends nothing:
//! each question is an empty request, which the API refuses before any
//! model runs. Rust-only.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use rush_core::adapter::Registry;
use rush_state::config::{Api, Config};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cross::{CLAUDE, CODEX, PI, Pair, Pair0, write_private};
use crate::process_env;

/// A model the API says it serves.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Served {
    pub id: String,
    /// How many tokens it holds; 0 when the API doesn't say.
    pub context: i64,
    pub images: bool,
}

/// What an address turned out to be.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    /// Its messages, responses and chat filled in.
    pub api: Api,
    pub models: Vec<Served>,
}

/// The harnesses an API you added may run in.
const HARNESSES: [&str; 3] = [CLAUDE, CODEX, PI];

/// What [`look`] says of a key that's no good.
pub const DENIED: &str = "it refused the key";

/// The longest one question to an API may take.
const WAIT: Duration = Duration::from_secs(12);
/// The most of an answer read: OpenRouter's list is near a megabyte.
const MOST: u64 = 16 << 20;

/// The variable an API's key may be in, when rush keeps none.
pub fn key_env(id: &str) -> String {
    format!("{}_API_KEY", id.to_uppercase().replace('-', "_"))
}

/// A name as an id: one lower-case word.
pub fn id_of(name: &str) -> String {
    let mut out = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

/// Why name can't be an API's, when it can't: it's another provider's or
/// harness's already.
pub fn taken(reg: &Registry, cfg: &Config, name: &str) -> Option<String> {
    let id = id_of(name);
    if id.is_empty() {
        return Some("it needs a name with a letter or a digit in it".into());
    }
    if cfg.apis.iter().any(|a| a.id == id) {
        return Some(format!("you've added {name} already"));
    }
    // Its agents' names too: "Anthropic Plan" would be anthropic-plan-pi,
    // which is rush's own.
    let clash = HARNESSES
        .iter()
        .any(|h| reg.get(&format!("{id}-{h}")).is_some());
    let known = clash
        || reg.all().iter().any(|a| {
            let k = a.kind();
            k.as_str() == id
                || reg.provider_of(k.as_str()) == id
                || reg.harness_word(k.as_str()) == id
        })
        || !reg.provider_by_word(&id).is_empty()
        || id.ends_with("-key");
    known.then(|| format!("rush has a provider called {name} already: give this one another name"))
}

/// The address as its styles are found from: no spaces, no call's own end,
/// no slash after it.
fn trimmed(url: &str) -> String {
    let mut u = url.trim().trim_end_matches('/').to_string();
    for end in [
        "/chat/completions",
        "/completions",
        "/responses",
        "/messages",
        "/models",
    ] {
        if let Some(s) = u.strip_suffix(end) {
            u = s.trim_end_matches('/').to_string();
            break;
        }
    }
    u
}

/// The scheme, host and port of url: what a key is given to. None when
/// it's no address, or one with a name or password in it, which can make
/// another host look like this one.
pub fn origin(url: &str) -> Option<(bool, String, u16)> {
    let u = trimmed(url);
    let u: ureq::http::Uri = u.parse().ok()?;
    let tls = match u.scheme_str()? {
        "https" => true,
        "http" => false,
        _ => return None,
    };
    let at = u.authority()?;
    if at.as_str().contains('@') || at.host().is_empty() {
        return None;
    }
    let host = at.host().trim_matches(['[', ']']).to_lowercase();
    let port = at.port_u16().unwrap_or(if tls { 443 } else { 80 });
    Some((tls, host, port))
}

/// Whether ip is this machine, on your own network, or on Tailscale.
fn near(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(ip) => {
            let o = ip.octets();
            // 100.64/10 is Tailscale's.
            ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || o[0] == 100 && (64..128).contains(&o[1])
        }
        std::net::IpAddr::V6(ip) => {
            ip.is_loopback()
                || (ip.segments()[0] & 0xfe00) == 0xfc00
                || (ip.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

const CLEAR: &str = "http:// would send your key in the clear: use https://";

/// Why rush won't send a key to url, when it won't: one that isn't an
/// address, or a plain-http one that leaves this machine and its networks.
/// It asks no one: a name is looked up by [`refused_there`].
pub fn refused(url: &str) -> Option<String> {
    let t = url.trim();
    if !t.starts_with("https://") && !t.starts_with("http://") {
        return Some("give its whole address, starting with https://".into());
    }
    let Some((tls, host, _)) = origin(url) else {
        return Some("that isn't an address a key can go to".into());
    };
    if tls {
        return None;
    }
    let ok = match host.parse::<std::net::IpAddr>() {
        Ok(ip) => near(ip),
        Err(_) => !host.contains('.') || host.ends_with(".local") || host.ends_with(".ts.net"),
    };
    (!ok).then(|| CLEAR.into())
}

/// [`refused`], with a plain-http name looked up: every address it has
/// must be near. It uses the network.
fn refused_there(url: &str) -> Option<String> {
    let why = refused(url);
    if why.is_some() {
        return why;
    }
    let (tls, host, port) = origin(url)?;
    if tls {
        return None;
    }
    use std::net::ToSocketAddrs;
    match (host.as_str(), port).to_socket_addrs() {
        Ok(mut all) => (!all.all(|a| near(a.ip()))).then(|| CLEAR.into()),
        Err(e) => Some(format!("couldn't find {host}: {e}")),
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(WAIT))
        .http_status_as_error(false)
        // A key never follows a redirect to somewhere else.
        .max_redirects(0)
        .build()
        .into()
}

/// An answer: its status, and its body when it's JSON.
type Answer = Result<(u16, Option<Value>), String>;

fn answer(r: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Answer {
    let mut r = r.map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let body = r.body_mut().with_config().limit(MOST).read_to_vec();
    let v = body.ok().and_then(|b| serde_json::from_slice(&b).ok());
    Ok((status, v))
}

fn get(a: &ureq::Agent, url: &str, key: &str) -> Answer {
    let mut q = a.get(url).header("anthropic-version", "2023-06-01");
    if !key.is_empty() {
        q = q
            .header("Authorization", &format!("Bearer {key}"))
            .header("x-api-key", key);
    }
    answer(q.call())
}

/// Sends an empty request: refused by an API that answers there, before
/// any model runs.
fn empty(a: &ureq::Agent, url: &str, key: &str) -> Answer {
    let mut q = a
        .post(url)
        .header("anthropic-version", "2023-06-01")
        .content_type("application/json");
    if !key.is_empty() {
        q = q
            .header("Authorization", &format!("Bearer {key}"))
            .header("x-api-key", key);
    }
    answer(q.send(b"{}"))
}

/// Whether what came back for an empty request is an API's own refusal of
/// it, in JSON, rather than a page or nothing there.
fn answers(status: u16, body: Option<&Value>) -> bool {
    let Some(v) = body.filter(|v| v.is_object()) else {
        return false;
    };
    let said = v.to_string().to_lowercase();
    match status {
        400 | 422 => true,
        // Some say the missing model isn't found.
        404 => said.contains("model") && !said.contains("url") && !said.contains("route"),
        // A few answer 200 with the error inside.
        200 => v.get("error").is_some_and(|e| !e.is_null()),
        _ => false,
    }
}

/// Whether an answer is what the server says to any address at all, asked
/// of one that no API has: then it says nothing of the API.
fn same_as_none(a: &Answer, none: &Answer) -> bool {
    match (a, none) {
        (Ok((s, v)), Ok((t, u))) => answers(*t, u.as_ref()) && s == t && v == u,
        _ => false,
    }
}

/// Models that hold no conversation: never offered.
fn chats(id: &str) -> bool {
    let id = id.to_lowercase();
    ![
        "embed",
        "whisper",
        "tts",
        "dall-e",
        "moderation",
        "rerank",
        "transcribe",
        "image-gen",
        "realtime",
    ]
    .iter()
    .any(|w| id.contains(w))
}

/// The models a /models answer lists, in any of the shapes APIs use.
pub fn models_in(v: &Value) -> Vec<Served> {
    let list = v
        .as_array()
        .or_else(|| v["data"].as_array())
        .or_else(|| v["models"].as_array());
    let mut out: Vec<Served> = Vec::new();
    for m in list.into_iter().flatten() {
        let id = m
            .as_str()
            .or_else(|| m["id"].as_str())
            .or_else(|| m["name"].as_str())
            .unwrap_or_default()
            .to_string();
        if id.is_empty() || !chats(&id) || out.iter().any(|s| s.id == id) {
            continue;
        }
        let context = [
            "context_length",
            "context_window",
            "max_model_len",
            "max_context_length",
            "max_input_tokens",
        ]
        .iter()
        .find_map(|k| m[*k].as_i64())
        .unwrap_or(0);
        let images = m["architecture"]["input_modalities"]
            .as_array()
            .or_else(|| m["input_modalities"].as_array())
            .is_some_and(|a| a.iter().any(|x| x == "image"));
        out.push(Served {
            id,
            context,
            images,
        });
    }
    out
}

/// Whether u ends in a version, as "/v1" and "/v4" do.
fn versioned(u: &str) -> bool {
    u.rsplit('/').next().is_some_and(|s| {
        s.strip_prefix('v')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// Asks the API at url what it is, with key. It uses the network: never on
/// the UI thread.
pub fn look(name: &str, url: &str, key: &str) -> Result<Found, String> {
    if let Some(why) = refused_there(url) {
        return Err(why);
    }
    let given = trimmed(url);
    // Both ways round: the address with its version and without.
    let root = given
        .rsplit_once('/')
        .filter(|_| versioned(&given))
        .map_or(given.as_str(), |(r, _)| r)
        .to_string();
    let mut bases = vec![given.clone()];
    if !versioned(&given) {
        bases.insert(0, format!("{given}/v1"));
    }
    let a = agent();
    let mut api = Api {
        id: id_of(name),
        name: name.trim().to_string(),
        url: given.clone(),
        keyless: key.is_empty(),
        ..Api::default()
    };
    // Every question at once: the slowest is all you wait for.
    let mut models: Vec<Served> = Vec::new();
    let (mut denied, mut reached, mut why) = (false, false, String::new());
    let mut locked = false;
    let mut note = |r: &Answer| match r {
        Ok((s, _)) => {
            reached = true;
            denied |= matches!(s, 401 | 403);
        }
        Err(e) => why.clone_from(e),
    };
    std::thread::scope(|sc| {
        let a = &a;
        // Many keep Anthropic's way under a folder of its own.
        let homes = [root.clone(), format!("{root}/anthropic")];
        let messages: Vec<_> = homes
            .iter()
            .map(|h| {
                let u = format!("{h}/v1/messages");
                (h, sc.spawn(move || empty(a, &u, key)))
            })
            .collect();
        let asked: Vec<_> = bases
            .iter()
            .map(|b| {
                let (l, r, c) = (
                    format!("{b}/models"),
                    format!("{b}/responses"),
                    format!("{b}/chat/completions"),
                );
                (
                    b,
                    sc.spawn(move || get(a, &l, key)),
                    sc.spawn(move || empty(a, &r, key)),
                    sc.spawn(move || empty(a, &c, key)),
                )
            })
            .collect();
        let none = {
            let u = format!("{}/rush-asks-nothing-here", bases[0]);
            sc.spawn(move || empty(a, &u, key))
        };
        let gone = || Err("the question to it broke off".to_string());
        let none = none.join().unwrap_or_else(|_| gone());
        let real =
            |r: Answer| !same_as_none(&r, &none) && r.is_ok_and(|(s, v)| answers(s, v.as_ref()));
        for (h, r) in messages {
            let r = r.join().unwrap_or_else(|_| gone());
            note(&r);
            if api.messages.is_empty() && real(r) {
                api.messages.clone_from(h);
            }
        }
        for (b, l, r, c) in asked {
            let l = l.join().unwrap_or_else(|_| gone());
            note(&l);
            // Its list is where a wrong key shows: some look at a request
            // before the key it came with.
            locked |= matches!(l, Ok((401, _)));
            if let Ok((200, Some(v))) = &l
                && models.is_empty()
            {
                models = models_in(v);
            }
            for (at, r) in [(&mut api.responses, r), (&mut api.chat, c)] {
                let r = r.join().unwrap_or_else(|_| gone());
                note(&r);
                if at.is_empty() && real(r) {
                    at.clone_from(b);
                }
            }
        }
    });
    if locked && models.is_empty() {
        return Err(DENIED.into());
    }
    if api.messages.is_empty() && api.responses.is_empty() && api.chat.is_empty() {
        return Err(if denied {
            DENIED.into()
        } else if reached {
            "it answers, but as no API rush knows (Anthropic's or OpenAI's): check the address"
                .into()
        } else {
            format!("couldn't reach it: {why}")
        });
    }
    Ok(Found { api, models })
}

fn served_file(id: &str) -> PathBuf {
    rush_state::dir().join("apis").join(format!("{id}.json"))
}

/// Keeps what API id said it serves, for every rush process.
pub fn keep_served(id: &str, models: &[Served]) -> std::io::Result<()> {
    let v = serde_json::to_value(models).map_err(std::io::Error::other)?;
    write_private(&rush_state::dir().join("apis"), &format!("{id}.json"), &v)
}

/// What API id said it serves, when last asked.
pub fn served(id: &str) -> Vec<Served> {
    std::fs::read(served_file(id))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Clears what rush wrote for API id: what it served, and each harness's
/// settings for it, where an older rush put its key. Its conversations
/// stay.
pub fn forget(id: &str) -> std::io::Result<()> {
    let dir = rush_state::dir();
    let mut files = vec![served_file(id)];
    for h in HARNESSES {
        files.push(dir.join(format!("{id}-{h}")).join("models.json"));
    }
    for f in files {
        match std::fs::remove_file(&f) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// The harnesses a runs in, as pairs: one for each program that speaks a
/// way it answers.
pub(crate) fn defs(a: &Api, served: &[Served]) -> Vec<Pair0> {
    let models: Vec<String> = served.iter().map(|m| m.id.clone()).collect();
    let pair = |h: &str, hn: &str, url: &str, pi_api: &str| Pair0 {
        kind: format!("{}-{h}", a.id),
        name: format!("{} in {hn}", a.name),
        provider: a.id.clone(),
        maker: a.name.clone(),
        harness: h.into(),
        url: url.into(),
        pi_provider: if pi_api.is_empty() {
            String::new()
        } else {
            format!("rush-{}", a.id)
        },
        pi_api: pi_api.into(),
        models: models.clone(),
        served: served.to_vec(),
        added: true,
        ..Pair0::default()
    };
    let mut out = Vec::new();
    if !a.messages.is_empty() {
        out.push(pair(CLAUDE, "Claude Code", &a.messages, ""));
    }
    if !a.responses.is_empty() {
        out.push(pair(CODEX, "Codex", &a.responses, ""));
    }
    // Pi speaks all three: the one most servers get right first.
    if let Some((url, style)) = [
        (&a.chat, "openai-completions"),
        (&a.messages, "anthropic-messages"),
        (&a.responses, "openai-responses"),
    ]
    .into_iter()
    .find(|(u, _)| !u.is_empty())
    {
        out.push(pair(PI, "Pi", url, style));
    }
    out
}

/// Whether a is one of an API's you added: rush's own pairs are named by
/// their provider's adapter, these by themselves.
fn is_added(a: &rush_core::adapter::AdapterRef) -> bool {
    a.rider().is_some() && a.made().is_some()
}

/// Makes reg's providers the APIs cfg has, no more and no fewer, and tells
/// it the models you added to any provider. Cheap when nothing changed.
pub fn sync(reg: &Registry, cfg: &Config) {
    reg.set_more_models(cfg.more_models.clone());
    let mut want: Vec<Pair0> = Vec::new();
    for a in &cfg.apis {
        if !a.id.is_empty() {
            want.extend(defs(a, &served(&a.id)));
        }
    }
    // What's in this process's registry now, by kind.
    static ON: OnceLock<Mutex<HashMap<String, Pair0>>> = OnceLock::new();
    let mut on = ON
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let gone: Vec<String> = on
        .keys()
        .filter(|k| !want.iter().any(|w| w.kind == **k))
        .cloned()
        .collect();
    let mut changed = !gone.is_empty();
    for k in gone {
        on.remove(&k);
        reg.unregister(&k);
        rush_state::agents::unregister(&k);
    }
    for w in want {
        if on.get(&w.kind) == Some(&w) && reg.get(&w.kind).is_some() {
            continue;
        }
        if !on.contains_key(&w.kind) && reg.get(&w.kind).is_some_and(|a| !is_added(&a)) {
            continue; // rush's own by that name: never put in its place
        }
        changed = true;
        on.insert(w.kind.clone(), w.clone());
        let k = w.kind.clone();
        reg.register(Pair::new(w, reg, process_env(), None));
        reg.found_with_harness(&k);
    }
    if changed {
        reg.recheck();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rush_core::adapter::{
        Adapter, Conn, Driver, Feature, Features, Kind, Level, Profile, Result as Res, Sink,
        StartOptions, Support,
    };
    use std::io::{BufRead, BufReader, Read, Write};
    use std::sync::Arc;

    /// An API on this machine: what it answers each "METHOD /path" with,
    /// 404 for the rest; a key that isn't "sk-good" is refused when locked.
    fn api(locked: bool, routes: &'static [(&'static str, u16, &'static str)]) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut r = BufReader::new(c.try_clone().unwrap());
                    let (mut first, mut key, mut len) = (String::new(), false, 0);
                    r.read_line(&mut first).unwrap();
                    loop {
                        let mut h = String::new();
                        if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                            break;
                        }
                        let h = h.to_lowercase();
                        key |= h.contains("bearer sk-good");
                        if let Some(n) = h.strip_prefix("content-length:") {
                            len = n.trim().parse().unwrap();
                        }
                    }
                    let mut body = vec![0; len];
                    r.read_exact(&mut body).unwrap();
                    let what = first.rsplit_once(' ').unwrap().0;
                    let (status, body) = if locked && !key {
                        (401, r#"{"error":"bad key"}"#)
                    } else {
                        routes
                            .iter()
                            .find(|r| r.0 == what)
                            .map_or((404, r#"{"error":"no such route"}"#), |r| (r.1, r.2))
                    };
                    let mut c = c;
                    let _ = write!(
                        c,
                        "HTTP/1.1 {status} X\r\nlocation: http://127.0.0.1:1/\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                });
            }
        });
        at
    }

    const NEEDS: &str = r#"{"error":{"message":"model is required"}}"#;
    const MODELS: &str = r#"{"data":[{"id":"big-1","context_length":262144,"architecture":{"input_modalities":["text","image"]}},{"id":"small-1"},{"id":"text-embedding-3"}]}"#;

    #[test]
    fn an_address_says_what_it_is() {
        let at = api(
            true,
            &[
                ("GET /api/v1/models", 200, MODELS),
                ("POST /api/v1/messages", 400, NEEDS),
                ("POST /api/v1/responses", 422, NEEDS),
                ("POST /api/v1/chat/completions", 400, NEEDS),
            ],
        );
        // However it's given: with its version, a call's end or neither.
        for end in ["/api", "/api/", "/api/v1", "/api/v1/chat/completions"] {
            let f = look("My API", &format!("{at}{end}"), "sk-good").unwrap();
            assert_eq!(f.api.id, "my-api");
            assert_eq!(f.api.messages, format!("{at}/api"), "{end}");
            assert_eq!(f.api.responses, format!("{at}/api/v1"), "{end}");
            assert_eq!(f.api.chat, format!("{at}/api/v1"), "{end}");
            let ids: Vec<_> = f.models.iter().map(|m| m.id.as_str()).collect();
            assert_eq!(ids, ["big-1", "small-1"], "one that can't chat is left out");
            assert!(f.models[0].images && f.models[0].context == 262_144);
        }
        assert_eq!(
            look("My API", &format!("{at}/api"), "sk-bad").unwrap_err(),
            "it refused the key"
        );
    }

    #[test]
    fn one_way_of_answering_is_enough() {
        let at = api(
            false,
            &[
                ("GET /models", 200, r#"{"models":[{"name":"m"}]}"#),
                ("POST /chat/completions", 400, NEEDS),
                ("POST /anthropic/v1/messages", 400, NEEDS),
            ],
        );
        let f = look("d", &at, "").unwrap();
        assert_eq!(f.api.chat, at);
        assert_eq!(f.api.messages, format!("{at}/anthropic"));
        assert_eq!(f.api.responses, "");
        assert_eq!(f.models[0].id, "m");
    }

    #[test]
    fn a_page_or_a_redirect_is_no_api() {
        let page = api(
            false,
            &[
                ("GET /v1/models", 200, "<html>hello</html>"),
                ("POST /v1/messages", 200, "<html>hello</html>"),
                ("POST /v1/chat/completions", 302, ""),
            ],
        );
        let e = look("x", &page, "k").unwrap_err();
        assert!(e.contains("no API rush knows"), "{e}");
        let e = look("x", "http://127.0.0.1:1", "k").unwrap_err();
        assert!(e.starts_with("couldn't reach it"), "{e}");
    }

    #[test]
    fn a_key_goes_out_in_the_clear_only_nearby() {
        for (url, ok) in [
            ("https://api.example.com/v1", true),
            ("http://localhost:1234/v1", true),
            ("http://127.0.0.1:8080", true),
            ("http://192.168.1.20:8000/v1", true),
            ("http://100.101.1.2:8000", true),
            ("http://box.tail1234.ts.net", true),
            ("http://[::1]:80/", true),
            ("http://api.example.com", false),
            ("http://8.8.8.8/v1", false),
            ("api.example.com", false),
            ("https://", false),
            ("ftp://x", false),
            // Another host, dressed as this one.
            ("http://127.0.0.1:x@api.example.com/v1", false),
            ("http://foo:bar@api.example.com", false),
            ("https://key@api.example.com", false),
        ] {
            assert_eq!(refused(url).is_none(), ok, "{url}");
        }
    }

    // A key is one server's: the same one by another path, never another
    // host, port or scheme.
    #[test]
    fn a_key_belongs_to_one_server() {
        let at = origin("https://api.example.com/v1");
        for (url, same) in [
            ("https://API.example.com/v2/", true),
            ("https://api.example.com:443", true),
            ("https://api.example.com.evil.test/v1", false),
            ("https://api.example.com:8443/v1", false),
            ("http://api.example.com/v1", false),
        ] {
            assert_eq!(origin(url) == at, same, "{url}");
        }
    }

    // A server that refuses every request alike says nothing of what it
    // answers.
    #[test]
    fn one_that_says_the_same_to_all_is_no_api() {
        let url = api(
            false,
            &[
                ("POST /v1/messages", 400, r#"{"error":"bad request"}"#),
                (
                    "POST /v1/rush-asks-nothing-here",
                    400,
                    r#"{"error":"bad request"}"#,
                ),
                ("POST /v1/responses", 400, r#"{"error":"bad request"}"#),
                (
                    "POST /v1/chat/completions",
                    400,
                    r#"{"error":"model is required"}"#,
                ),
            ],
        );
        let f = look("X", &url, "").unwrap();
        assert!(f.api.messages.is_empty() && f.api.responses.is_empty());
        assert!(!f.api.chat.is_empty());
    }

    #[test]
    fn a_name_is_one_word_of_its_own() {
        for (n, want) in [
            ("OpenRouter", "openrouter"),
            ("  My  API (work) ", "my-api-work"),
            ("...", ""),
        ] {
            assert_eq!(id_of(n), want);
        }
        let reg = Registry::new();
        for p in crate::cross::pairs(&reg) {
            reg.register(p);
        }
        let mut cfg = Config::default();
        assert!(taken(&reg, &cfg, "GLM").is_some());
        // anthropic-plan-pi is rush's own.
        assert!(taken(&reg, &cfg, "Anthropic Plan").is_some());
        assert!(taken(&reg, &cfg, "!").is_some());
        assert!(taken(&reg, &cfg, "OpenRouter").is_none());
        cfg.put_api(Api {
            keyless: Default::default(),
            id: "openrouter".into(),
            ..Api::default()
        });
        assert!(taken(&reg, &cfg, "openrouter").is_some());
        assert_eq!(key_env("my-api"), "MY_API_API_KEY");
    }

    /// A harness that keeps what it's started with.
    struct Harness(&'static str, Arc<Mutex<Vec<StartOptions>>>);
    impl Adapter for Harness {
        fn kind(&self) -> Kind {
            Kind::from(self.0)
        }
        fn name(&self) -> String {
            self.0.into()
        }
        fn features(&self) -> Features {
            Features::from([(Feature::Run, Support::YES)])
        }
        fn level(&self) -> Level {
            Level::Preview
        }
        fn profiles(&self) -> Vec<Profile> {
            Vec::new()
        }
        fn driver(&self) -> Option<&dyn Driver> {
            Some(self)
        }
    }
    impl Driver for Harness {
        fn start(&self, o: StartOptions, _: Arc<dyn Sink>) -> Res<Box<dyn Conn>> {
            self.1.lock().unwrap().push(o);
            Err(String::from("started").into())
        }
    }
    struct Nothing;
    impl Sink for Nothing {
        fn event(&self, _: rush_core::event::Event) {}
        fn ended(&self, _: Option<rush_core::adapter::Error>) {}
    }

    /// Added, it's a provider as any other is, in each harness that speaks
    /// its API; taken away, nothing of it is left.
    #[test]
    fn an_api_added_is_a_provider() {
        let reg = Registry::new();
        let got = Arc::new(Mutex::new(Vec::new()));
        for h in [CLAUDE, CODEX, PI] {
            reg.register(Harness(h, got.clone()));
        }
        let mut cfg = Config::default();
        cfg.put_api(Api {
            id: "my-api".into(),
            name: "My API".into(),
            url: "https://x.test".into(),
            messages: "https://x.test".into(),
            responses: "https://x.test/v1".into(),
            chat: "https://x.test/v1".into(),
            keyless: false,
        });
        let served = [Served {
            id: "big-1".into(),
            context: 262_144,
            images: true,
        }];
        keep_served("my-api", &served).unwrap();
        cfg.add_model("my-api", "brand-new");
        cfg.add_model("claude", "claude-next");
        sync(&reg, &cfg);

        assert!(reg.is_provider("my-api"));
        assert_eq!(reg.provider_label("my-api"), "My API");
        assert_eq!(reg.key_env("my-api"), "MY_API_API_KEY");
        assert_eq!(reg.provider_by_word("my-api"), "my-api");
        assert_eq!(reg.label("my-api-pi"), "My API (pi)");
        for h in [CLAUDE, CODEX, PI] {
            assert_eq!(reg.compat("my-api", h).0.0, format!("my-api-{h}"));
            assert!(reg.key_only(&format!("my-api-{h}")));
        }
        // The one you added first, then what it serves; and one added to a
        // provider of rush's own.
        let ids = |k: &str| -> Vec<String> {
            let c = reg.choices_of(k).unwrap();
            c.models.into_iter().map(|m| m.id).collect()
        };
        assert_eq!(ids("my-api-codex"), ["brand-new", "big-1"]);
        assert_eq!(ids("claude"), ["claude-next"]);
        assert_eq!(reg.context_window("my-api-claude", "big-1"), 262_144);

        let dir = tempfile::tempdir().unwrap();
        let start = |k: &str, model: &str| {
            let d = dir.path().join(k);
            let e = reg.get(k).unwrap().driver().unwrap().start(
                StartOptions {
                    api_key: "sk-1".into(),
                    model: model.into(),
                    profile: Profile {
                        dir: d.to_string_lossy().into(),
                        ..Profile::default()
                    },
                    ..StartOptions::default()
                },
                Arc::new(Nothing),
            );
            assert_eq!(e.err().unwrap().to_string(), "started");
            (got.lock().unwrap().pop().unwrap(), d)
        };
        // With no model picked, the first it has, not one of the harness's.
        let (o, _) = start("my-api-claude", "");
        assert_eq!(o.model, "brand-new");
        assert!(o.env.contains(&"ANTHROPIC_BASE_URL=https://x.test".into()));
        assert!(o.env.contains(&"ANTHROPIC_API_KEY=".into()));
        let (o, _) = start("my-api-claude", "big-1");
        assert!(
            o.env
                .contains(&"CLAUDE_CODE_MAX_CONTEXT_TOKENS=262144".into())
        );
        let (o, d) = start("my-api-codex", "big-1");
        assert!(d.is_dir(), "Codex refuses a home that isn't there");
        assert!(o.env.contains(&"RUSH_API_KEY=sk-1".into()));
        assert!(o.flags.iter().all(|f| !f.contains("sk-1")), "never in ps");
        assert!(o.flags.iter().any(|f| f
            == r#"model_providers.rush-api={name="rush-api",base_url="https://x.test/v1",env_key="RUSH_API_KEY",wire_api="responses"}"#));
        // Pi is told of one typed that the API never listed.
        let (_, d) = start("my-api-pi", "typed-by-hand");
        let b = std::fs::read(d.join("models.json")).unwrap();
        let v: Value = serde_json::from_slice(&b).unwrap();
        let p = &v["providers"]["rush-my-api"];
        assert_eq!(p["api"], "openai-completions");
        assert_eq!(p["models"][0]["contextWindow"], 262_144);
        assert_eq!(p["models"][1]["id"], "typed-by-hand");

        cfg.drop_api("my-api");
        sync(&reg, &cfg);
        assert!(!reg.is_provider("my-api") && reg.get("my-api-pi").is_none());
        assert_eq!(reg.provider_label("my-api"), "my-api");
    }
}
