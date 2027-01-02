//! rush serve: an HTTP server in front of this machine's session hosts,
//! for the iPhone app and for rush on other machines. A serve with peers is a
//! hub, proxying to theirs.
//!
//! After Go's internal/remote/server.go (Server :35, StartRequest :52,
//! Session :67, Machine :73, Handler :81, secure :108, webOn :120, noCache
//! :132, tokenOK :139, auth :147, sameOrigin :190, login :203, signIn
//! :222, logout :234, isHTTPS :241, machines :245, list :253, start :262,
//! allowedCwd :309, validID :336, remoteOps :348, remoteOp :354, Picture
//! :380, savePictures :398, op :428, proxy :489, events :524, sse :587,
//! pump :602, wireLine :631, sendHistory :677, readJSONMost :719, clip
//! :731, writeJSON :738, fail :744, Run :754), pair.go's handler and
//! reachedAt (:100, :120), devices.go's handlers (:200, :209) and watch.go's
//! push handlers (:15, :23).

use std::collections::{BTreeMap, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use rush_core::adapter::{
    ADDED_NOTE, Profile, Registry, Session as AgentSession, migrated, read_history,
};
use rush_core::event::{self, Event};
use rush_core::wire::RawJson;
use rush_host::{Away, ClientError, Info};
use rush_state::Time;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::config::{Config, Peer, current, hex, rand_bytes};
use crate::ctx::Ctx;
use crate::devices::{Device, Devices, LiveConns, device_name, same};
use crate::expose::{Log, Up, expose, fields, say};
use crate::http::{self, Request, Response};
use crate::oidc::SignIns;
use crate::pair::{PairCodes, Pairing};
use crate::push::{Notice, Push, Subscription};
use crate::rows;

/// A new session as a remote client asks for it: what an app's form
/// offers, and nothing that reaches past the agent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StartRequest {
    pub cwd: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub agent: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub profile: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub prompt: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub effort: String,
    /// The permission mode; "" is the agent's own setting. Rust-only.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub mode: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// The session id of a past session rush didn't start: it carries on
    /// in rush, with its own agent and folder.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub resume: String,
}

/// A session as serve lists it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Session {
    #[serde(flatten)]
    pub info: Info,
    #[serde(default)]
    pub alive: bool,
}

/// One machine an app shows: this one, or a peer.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Machine {
    pub name: String,
    #[serde(rename = "self", default, skip_serializing_if = "std::ops::Not::not")]
    pub me: bool,
}

/// An error as serve answers it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ErrorBody {
    #[serde(alias = "Error")]
    pub error: String,
}

/// Starts a session as rush session start does.
pub type StartFn = Arc<dyn Fn(&StartRequest) -> Result<Info, String> + Send + Sync>;

const COOKIE: &str = "rush_token";

/// What a device may ask of another machine through this one.
const PROXIED: [&str; 9] = [
    "sessions", "agents", "machines", "others", "git", "feed", "push", "pictures", "search",
];

/// What a sign-in made with nothing but a request may send.
const STRANGER_MOST: usize = 1 << 20;

/// The bearer token's place among what's open (LiveConns), which no
/// device's id is.
const BY_TOKEN: &str = "token";

/// One machine's rush serve.
pub struct Server {
    pub config: Config,
    /// The peers are remote.json's as it is now, not config's as serve
    /// began: one added, changed or removed is so at once. Rust-only.
    pub live_peers: bool,
    /// Another once a device is unpaired: see revoke_device.
    token: Mutex<String>,
    /// Starts a session as rush session start does.
    pub start: Option<StartFn>,
    /// Sends notifications, when set up.
    pub push: Option<Arc<Push>>,
    /// The agents, for reading a session's history and the sessions rush
    /// didn't start.
    pub reg: Registry,
    /// The pause after a bad sign-in (tests: none).
    pub bad_guess: Duration,
    hosts: Mutex<rush_host::Lister>,
    pub(crate) pairs: PairCodes,
    pub(crate) devs: Devices,
    pub(crate) live: LiveConns,
    signins: SignIns,
    /// Each SSH device's rush.
    pub(crate) tuis: crate::sshd::Tuis,
}

impl Server {
    pub fn new(config: Config, token: String, reg: Registry) -> Server {
        Server {
            config,
            live_peers: false,
            token: Mutex::new(token),
            start: None,
            push: None,
            reg,
            bad_guess: Duration::from_secs(1),
            hosts: Mutex::default(),
            pairs: PairCodes::default(),
            devs: Devices::default(),
            live: LiveConns::default(),
            signins: SignIns::default(),
            tuis: crate::sshd::Tuis::default(),
        }
    }

    /// Whether a device is using rush over serve's SSH: ending serve would
    /// cut it off.
    pub fn ssh_in_use(&self) -> bool {
        self.tuis.shown()
    }

    /// Serve's whole HTTP surface, as one handler.
    pub fn handler(self: &Arc<Self>) -> http::Handler {
        let s = self.clone();
        Arc::new(move |r: &Request| {
            let mut resp = s.route(r);
            secure(&mut resp);
            resp
        })
    }

    fn route(&self, r: &Request) -> Response {
        let p = r.path.as_str();
        if p == "/api/login" && r.method == "POST" {
            return self.login(r);
        }
        if p.starts_with("/api/oidc") {
            return self.oidc(r);
        }
        if p == "/api/logout" && r.method == "POST" {
            return self.logout(r);
        }
        if p.starts_with("/api/") || p.starts_with("/m/") {
            return self.auth(r);
        }
        // No pages: what's here is for rush and the iPhone app. A link from
        // Pair a device opened in a browser says so (Rust-only).
        text(
            404,
            "This is rush, and it has no web pages. Connect to it from rush on another computer with #connect and this link, or scan its code in Rush on your iPhone.\n",
        )
    }

    fn token_ok(&self, t: &str) -> bool {
        let own = self.token.lock().unwrap_or_else(|e| e.into_inner());
        !t.is_empty() && same(t.as_bytes(), own.as_bytes())
    }

    /// How long a body r may send: one that isn't signed in has nothing
    /// long to say, and it's read before it's answered (Rust-only).
    pub(crate) fn body_most(&self, r: &Request) -> usize {
        let known = match r.header("authorization").strip_prefix("Bearer ") {
            Some(b) => self.token_ok(b),
            None => r
                .cookie(COOKIE)
                .is_some_and(|c| self.devs.web(&c).is_some()),
        };
        if known {
            http::BODY_MOST
        } else {
            STRANGER_MOST
        }
    }

    /// Lets through a request with the token, as a bearer (rush on another
    /// machine, a hub) or the browser's cookie. A browser's request that
    /// changes anything must be JSON from this origin.
    fn auth(&self, r: &Request) -> Response {
        if let Some(b) = r.header("authorization").strip_prefix("Bearer ") {
            if !self.token_ok(b) {
                return fail(401, "bad token");
            }
            let live = self.live.add(BY_TOKEN, r.ctx.clone());
            let mut resp = self.api(r, None);
            resp.hold = Some(Box::new((live, resp.hold.take())));
            return resp;
        }
        let Some(c) = r.cookie(COOKIE) else {
            return fail(401, "sign in");
        };
        if r.method != "GET"
            && r.method != "HEAD"
            && (!self.same_origin(r) || !r.header("content-type").starts_with("application/json"))
        {
            return fail(403, "cross-origin request refused");
        }
        let mut cookie = None;
        let mut dev = self.devs.web(&c);
        if dev.is_none() && self.token_ok(&c) {
            // A cookie from before devices becomes one, so it can be
            // revoked: at the app's first request, which it makes alone.
            dev = Some(Device::default());
            if r.path == "/api/machines" {
                match self.sign_in(r, "") {
                    Ok((d, set)) => {
                        dev = Some(d);
                        cookie = Some(set);
                    }
                    Err(e) => return fail(500, &e),
                }
            }
        }
        let Some(dev) = dev else {
            return fail(401, "sign in");
        };
        let live = self.live.add(&dev.id, r.ctx.clone());
        // Unpaired between the look and the count, it was missed by what
        // ends the rest.
        if !dev.id.is_empty() && !self.devs.has(&dev.id) {
            return fail(401, "sign in");
        }
        let mut resp = self.api(r, Some(c));
        // Till it's written: a stream is open long after this returns.
        resp.hold = Some(Box::new(live));
        if let Some(set) = cookie {
            resp.add("Set-Cookie", &set);
        }
        resp
    }

    /// The API behind auth.
    fn api(&self, r: &Request, cookie: Option<String>) -> Response {
        let segs: Vec<&str> = r.path.trim_start_matches('/').split('/').collect();
        let m = r.method.as_str();
        let get = m == "GET" || m == "HEAD";
        let allow = |ok: bool, a: &str| -> Option<Response> {
            if ok {
                None
            } else {
                let mut x = text(405, "Method Not Allowed\n");
                x.set("Allow", a);
                Some(x)
            }
        };
        if segs.first() == Some(&"m") && segs.len() >= 3 {
            // A device asks another machine only for what it's for: never
            // to pair or sign in there with this one's token. The names are
            // matched as they're sent, so an escaped one isn't one of them.
            if cookie.is_some()
                && !(segs.get(2) == Some(&"api")
                    && segs.get(3).is_some_and(|s| PROXIED.contains(s)))
            {
                return fail(403, "that can't be asked of another machine");
            }
            return self.proxy(r, segs[1]);
        }
        match segs.as_slice() {
            ["api", "machines"] => allow(get, "GET, HEAD").unwrap_or_else(|| self.machines()),
            ["api", "agents"] => allow(get, "GET, HEAD").unwrap_or_else(|| self.agents()),
            ["api", "agents", kind, "choices"] if !kind.is_empty() => {
                allow(get, "GET, HEAD").unwrap_or_else(|| self.agent_choices(kind))
            }
            ["api", "sessions"] => match m {
                "GET" | "HEAD" => self.list(),
                "POST" => self.start_session(r),
                _ => allow(false, "GET, HEAD, POST").unwrap_or_else(|| fail(405, "")),
            },
            ["api", "sessions", "stream"] => {
                allow(get, "GET, HEAD").unwrap_or_else(|| self.sessions_stream(r, cookie))
            }
            ["api", "sessions", id, "events"] if !id.is_empty() => {
                allow(get, "GET, HEAD").unwrap_or_else(|| self.events(r, id))
            }
            ["api", "sessions", id, "events", "before"] if !id.is_empty() => {
                allow(get, "GET, HEAD").unwrap_or_else(|| self.page_history(r, id))
            }
            ["api", "sessions", id, "overview"] if !id.is_empty() => {
                allow(get, "GET, HEAD").unwrap_or_else(|| self.overview(id))
            }
            ["api", "sessions", id, "subagents"] if !id.is_empty() => {
                allow(get, "GET, HEAD").unwrap_or_else(|| self.subagents(id))
            }
            ["api", "sessions", id, "subagents", sub, "events"]
                if !id.is_empty() && !sub.is_empty() =>
            {
                allow(get, "GET, HEAD").unwrap_or_else(|| self.subagent_history(r, id, sub))
            }
            ["api", "sessions", id, "op"] if !id.is_empty() => {
                allow(m == "POST", "POST").unwrap_or_else(|| self.op(r, id))
            }
            ["api", "sessions", id, "files"] if !id.is_empty() => {
                allow(get, "GET, HEAD").unwrap_or_else(|| self.session_files(id))
            }
            ["api", "sessions", id, "file"] if !id.is_empty() => {
                allow(get, "GET, HEAD").unwrap_or_else(|| self.session_file(r, id))
            }
            ["api", "pictures", name] => {
                allow(get, "GET, HEAD").unwrap_or_else(|| crate::assets::picture(name))
            }
            ["api", "search"] => allow(get, "GET, HEAD").unwrap_or_else(|| self.search(r)),
            ["api", "git"] => allow(m == "POST", "POST").unwrap_or_else(|| self.git(r)),
            ["api", "others"] => allow(get, "GET, HEAD").unwrap_or_else(|| self.others()),
            ["api", "feed"] => match m {
                "GET" | "HEAD" => self.feed_list(),
                "POST" => self.feed_post(r),
                _ => allow(false, "GET, HEAD, POST").unwrap_or_else(|| fail(405, "")),
            },
            // Only this machine makes codes: a device that could would let
            // itself back in once it's unpaired (Rust-only).
            ["api", "pair"] if cookie.is_some() => fail(403, "pair a device on the machine itself"),
            ["api", "pair"] => allow(m == "POST", "POST").unwrap_or_else(|| self.pair()),
            ["api", "devices"] => allow(get, "GET, HEAD").unwrap_or_else(|| self.list_devices()),
            ["api", "devices", id, "revoke"] if !id.is_empty() => {
                allow(m == "POST", "POST").unwrap_or_else(|| self.revoke_device(id, cookie))
            }
            ["api", "push"] => match m {
                "GET" | "HEAD" => self.push_key(),
                "POST" => self.push_subscribe(r, cookie),
                _ => allow(false, "GET, HEAD, POST").unwrap_or_else(|| fail(405, "")),
            },
            _ => text(404, "404 page not found\n"),
        }
    }

    /// Whether a browser's request came from this app: its Origin is the
    /// configured one, or the host it asked for.
    fn same_origin(&self, r: &Request) -> bool {
        let o = r.header("origin");
        if o.is_empty() {
            let site = r.header("sec-fetch-site");
            return site.is_empty() || site == "same-origin";
        }
        if !self.config.origin.is_empty() && o == self.config.origin.trim_end_matches('/') {
            return true;
        }
        url_host(o).is_some_and(|h| h == r.host())
    }

    fn login(&self, r: &Request) -> Response {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct In {
            #[serde(alias = "Token")]
            token: String,
            /// A phone pairing: see pair.rs.
            #[serde(alias = "Code")]
            code: String,
            /// What another machine's rush is called, for Devices.
            name: String,
        }
        let parsed = read_json::<In>(r, 1 << 20);
        let ok = self.same_origin(r)
            && parsed
                .as_ref()
                .is_ok_and(|i| self.token_ok(i.token.trim()) || self.pairs.take(i.code.trim()));
        if !ok {
            // A pause per bad guess, not a rate limiter; the token is 256 bits.
            std::thread::sleep(self.bad_guess);
            return fail(401, "that isn't this machine's token");
        }
        let name = parsed.map(|i| i.name).unwrap_or_default();
        self.let_in(r, &name, "code")
    }

    /// Signs r in, as a device called name; how is what it showed.
    fn let_in(&self, r: &Request, name: &str, how: &str) -> Response {
        match self.sign_in(r, name) {
            Ok((d, set)) => {
                rush_events::log(
                    "device-paired",
                    fields(json!({ "id": d.id, "name": d.name, "how": how })),
                );
                let mut resp = write_json(&json!({ "name": self.config.name }));
                resp.add("Set-Cookie", &set);
                resp
            }
            Err(e) => fail(500, &e),
        }
    }

    /// Signing in with your own provider (oidc.rs): none of it is there
    /// unless remote.json names one, as it is now.
    fn oidc(&self, r: &Request) -> Response {
        let Some(c) = current().oidc.filter(crate::oidc::Oidc::on) else {
            return fail(404, "not found");
        };
        let asked = r.method == "POST"
            && self.same_origin(r)
            && r.header("content-type").starts_with("application/json");
        match (r.path.as_str(), r.method.as_str()) {
            ("/api/oidc", "GET") => write_json(&json!({ "on": true })),
            ("/api/oidc/start", "POST") if asked => match read_json(r, 8 << 10)
                .and_then(|q: crate::oidc::Start| self.signins.begin(&c, q))
            {
                Ok(s) => write_json(&s),
                Err(e) => fail(400, &e),
            },
            ("/api/oidc/callback", "GET") => match self.signins.back(&c, r) {
                Ok(page) => page,
                Err(e) => text(403, &format!("Not signed in: {e}\n")),
            },
            ("/api/oidc/finish", "POST") if asked => {
                let q = read_json::<crate::oidc::Got>(r, 8 << 10).unwrap_or_default();
                if self.signins.finish(&c, &q.code, &q.verifier) {
                    self.let_in(r, &q.name, "oidc")
                } else {
                    // No pause: nobody guesses 256 bits, and a stranger's
                    // wait would hold a connection.
                    fail(401, "that sign-in ran out, or was used: start again")
                }
            }
            _ => fail(404, "not found"),
        }
    }

    /// Makes this browser a device of its own; the cookie that says so.
    /// named is what another machine's rush says it's called.
    fn sign_in(&self, r: &Request, named: &str) -> Result<(Device, String), String> {
        let kind = device_name(r.header("user-agent"));
        let (tok, dev) = self.devs.add_web(&match device_word(named).as_str() {
            "" => kind,
            n => format!("{n} · {kind}"),
        })?;
        let mut c = format!(
            "{COOKIE}={tok}; Path=/; Max-Age={}; HttpOnly",
            400 * 24 * 3600
        );
        if is_https(r) {
            c.push_str("; Secure");
        }
        c.push_str("; SameSite=Strict");
        Ok((dev, c))
    }

    fn machines(&self) -> Response {
        let mut out = vec![Machine {
            name: self.config.name.clone(),
            me: true,
        }];
        out.extend(self.peers().into_iter().map(|p| Machine {
            name: p.name,
            me: false,
        }));
        write_json(&out)
    }

    /// The other machines this one shows. One by this machine's own name
    /// couldn't be told from it, so it's left out.
    pub(crate) fn peers(&self) -> Vec<Peer> {
        let mut ps = if self.live_peers {
            current().peers
        } else {
            self.config.peers.clone()
        };
        ps.retain(|p| p.name != self.config.name);
        ps
    }

    // A read never signs an agent in. Only ask the selected agent for
    // models: a lister can talk to a local model server.
    fn agents(&self) -> Response {
        // The one a session starts with when none is named (session.rs).
        let c = rush_state::Store::load().config;
        // Those you added since serve started, too.
        rush_providers::apis::sync(&self.reg, &c);
        let first = c
            .profile_for("", "")
            .pick(&Default::default())
            .map_or_else(|| c.default_agent(), |p| p.kind);
        let agents: Vec<_> = rush_host::kind::installed(&self.reg)
            .into_iter()
            .map(|a| {
                let mut v = json!({"kind": a.kind().as_str(), "name": a.name()});
                if a.kind().as_str() == first {
                    v["default"] = json!(true);
                }
                v
            })
            .collect();
        write_json(&agents)
    }

    fn agent_choices(&self, kind: &str) -> Response {
        rush_providers::apis::sync(&self.reg, &rush_state::Store::load().config);
        let Some(a) = rush_host::kind::installed(&self.reg)
            .into_iter()
            .find(|a| a.kind().as_str() == kind)
        else {
            return fail(404, "agent unavailable on this machine");
        };
        let mut choices = self.reg.choices_of(kind).unwrap_or_default();
        // Those you added yourself don't stand in for the ones it finds.
        if choices.models.iter().all(|m| m.note == ADDED_NOTE)
            && let Some(lister) = a.model_lister()
            && let Some(profile) = self.reg.profiles_of(&a).first()
        {
            for m in lister.list_models(profile) {
                if !choices.models.iter().any(|x| x.id == m.id) {
                    choices.models.push(m);
                }
            }
        }
        let models: Vec<_> = choices
            .models
            .iter()
            .map(|m| {
                json!({"id": m.id, "name": self.reg.model_name(kind, &m.id),
                    "note": m.note, "context": m.context})
            })
            .collect();
        let efforts: Vec<_> = choices.efforts.iter().map(|e| &e.id).collect();
        let modes: Vec<_> = choices
            .modes
            .iter()
            .map(|m| json!({"id": m.id, "note": m.note}))
            .collect();
        // What a session starts with when none of these is picked.
        let d = rush_state::Store::load().config.dispatch.resolved_for(kind);
        // With none set, the agent's own, so it's named before you start.
        let model = if d.model.is_empty() {
            a.default_modeler()
                .map(|m| m.default_model())
                .unwrap_or_default()
        } else {
            d.model
        };
        write_json(
            &json!({"models": models, "efforts": efforts, "modes": modes,
            "defaults": {"model": model, "effort": d.effort, "mode": d.mode}}),
        )
    }

    /// Session lists and the Agents tab share parsed info files. Lister
    /// checks the directory and file metadata for changes on each call.
    fn hosts(&self) -> Arc<Vec<Arc<Info>>> {
        self.hosts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .list_shared()
    }

    /// This machine's sessions, each with whether its host is running.
    pub fn sessions(&self) -> Vec<Session> {
        self.hosts()
            .iter()
            .map(|info| {
                let info = Info::clone(info);
                let alive = rows::up(&info);
                Session { info, alive }
            })
            .collect()
    }

    fn list(&self) -> Response {
        write_json(&self.sessions())
    }

    fn start_session(&self, r: &Request) -> Response {
        let mut req = match read_json::<StartRequest>(r, 1 << 20) {
            Ok(q) => q,
            Err(e) => return fail(400, &e),
        };
        if !req.resume.is_empty() {
            let Some(o) = crate::others::past_other(&self.reg, &req.resume) else {
                return fail(
                    404,
                    &format!("no past session {} on this machine", req.resume),
                );
            };
            req.agent = o.agent;
            req.cwd = o.cwd;
            req.profile.clear();
        }
        if let Some(rest) = req.cwd.strip_prefix('~')
            && (rest.is_empty() || rest.starts_with('/'))
        {
            let home = std::env::var("HOME").unwrap_or_default();
            req.cwd = format!("{home}{rest}");
        }
        if !Path::new(&req.cwd).is_absolute() {
            return fail(400, "the folder must be a full path");
        }
        if let Err(e) = self.allowed_cwd(&req.cwd) {
            return fail(403, &e);
        }
        // An API added since serve started can be started on, too.
        rush_providers::apis::sync(&self.reg, &rush_state::Store::load().config);
        let Some(start) = &self.start else {
            return fail(501, "this serve can't start sessions");
        };
        let info = match start(&req) {
            Ok(i) => i,
            Err(e) => {
                rush_events::log(
                    "remote-start-failed",
                    fields(
                        json!({ "agent": req.agent, "cwd": req.cwd, "resume": req.resume, "err": e }),
                    ),
                );
                return fail(400, &e);
            }
        };
        rush_host::events::log_event(
            &info.id,
            "remote-started",
            json!({ "agent": req.agent, "cwd": req.cwd, "resume": req.resume }),
        );
        if !req.resume.is_empty() {
            // It's rush's now.
            crate::others::forget();
        }
        let alive = rows::up(&info);
        write_json(&Session { info, alive })
    }

    /// Whether a remote client may start a session in dir: never in rush's
    /// own folder (the tokens and keys serve holds), and where remote.json's
    /// workspaces list some, only in them.
    pub fn allowed_cwd(&self, dir: &str) -> Result<(), String> {
        if under(&real(dir), &real(&crate::config::dir().to_string_lossy())) {
            return Err("that folder is rush's own".into());
        }
        if self.config.workspaces.is_empty() {
            return Ok(());
        }
        if self
            .config
            .workspaces
            .iter()
            .any(|w| under(&real(dir), &real(w)))
        {
            return Ok(());
        }
        Err("that folder isn't one of this machine's workspaces".into())
    }

    fn op(&self, r: &Request, id: &str) -> Response {
        if !valid_id(id) {
            return fail(404, "no such session");
        }
        let o = match read_json::<RemoteOp>(r, OP_MOST) {
            Ok(o) => o,
            Err(e) => return fail(400, &e),
        };
        if rows::MARK_OPS.contains(&o.op.as_str()) {
            // About the list, not for its host, which may be long gone.
            return match rush_host::read_info(id) {
                Err(e) => fail(404, &e.to_string()),
                Ok(info) => match rows::mark(&info, &o.op) {
                    Ok(()) => Response::new(202, Vec::new()),
                    Err(e) => fail(500, &e.to_string()),
                },
            };
        }
        if !REMOTE_OPS.contains(&o.op.as_str()) {
            return fail(403, &format!("{:?} can't be sent remotely", o.op));
        }
        if o.op == "send" && o.text.trim().is_empty() && o.pictures.is_empty() {
            return fail(400, "nothing to send");
        }
        if let Some(a) = &o.away
            && !a.every.is_zero()
            && a.every < Duration::from_secs(60)
        {
            return fail(400, "check in at most once a minute");
        }
        if o.key.len() > KEY_MOST {
            return fail(400, "a key is at most 200 bytes");
        }
        if o.op != "send" && !o.pictures.is_empty() {
            return fail(400, "only a message takes images");
        }
        let info = rush_host::read_info(id);
        let mut woke = false;
        let mut err: Option<String> = None;
        let running = info.as_ref().is_ok_and(rows::up);
        if o.op == "send" && !running {
            woke = true;
            err = rush_host::ensure(id, "").err().map(|e| e.to_string());
        } else if let Err(e) = &info {
            err = Some(e.to_string());
        } else if !running {
            err = Some("the session isn't running".into());
        }
        let mut f = json!({ "op": o.op, "woke": woke });
        if !o.id.is_empty() {
            f["id"] = json!(o.id);
        }
        if !o.text.is_empty() {
            f["text"] = json!(clip(&o.text));
        }
        if let Some(e) = &err {
            f["err"] = json!(e);
        }
        rush_host::events::log_event(id, "remote-op", f);
        if let Some(e) = err {
            return fail(409, &e);
        }
        let images = match save_pictures(id, &o.pictures) {
            Ok(p) => p,
            Err(e) => return fail(400, &e),
        };
        let mut hop = o.to_op();
        hop.images = images;
        match host_took(id, &hop) {
            Ok(()) => Response::new(202, Vec::new()),
            Err((code, e)) => fail(code, &e),
        }
    }

    /// Passes a request for /m/<peer>/api/… on to that peer's serve, with
    /// the peer's token in place of the browser's cookie. Peers are
    /// remote.json's: a request can't name somewhere else to go.
    fn proxy(&self, r: &Request, name: &str) -> Response {
        let rest = r.path.strip_prefix(&format!("/m/{name}")).unwrap_or("");
        let peer = self.peers().into_iter().find(|p| p.name == name);
        let Some(p) = peer.filter(|_| rest.starts_with("/api/")) else {
            return fail(404, "no such machine");
        };
        if !plain_path(rest) {
            return fail(400, "that isn't a path rush has");
        }
        let mut url = format!("{}{rest}", p.url.trim_end_matches('/'));
        if !r.query.is_empty() {
            url.push('?');
            url.push_str(&r.query);
        }
        let agent = match crate::client::agent_for(&p) {
            Ok(a) => a,
            Err(e) => return fail(502, &format!("{name}: {e}")),
        };
        let agent: ureq::Agent = agent
            // A machine that's asleep says nothing at all. The body has no
            // limit: a stream's is as long as it's open.
            .timeout_resolve(Some(Duration::from_secs(5)))
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            // Passed on as it comes: this end compresses it for the browser.
            .accept_encoding(ureq::config::AutoHeaderValue::None)
            .build()
            .into();
        let mut b = ureq::http::Request::builder()
            .method(r.method.as_str())
            .uri(&url);
        for (k, v) in &r.headers {
            if matches!(
                k.as_str(),
                "cookie"
                    | "origin"
                    | "authorization"
                    | "host"
                    | "accept-encoding"
                    | "connection"
                    | "content-length"
                    | "transfer-encoding"
                    | "keep-alive"
                    | "upgrade"
                    | "te"
                    | "trailer"
            ) {
                continue;
            }
            b = b.header(k.as_str(), v.as_str());
        }
        let (k, v) = match p.sign() {
            Ok(s) => s,
            Err(e) => return fail(502, &e),
        };
        b = b.header(k, v);
        let sent = match b.body(r.body.clone()) {
            Ok(req) => agent.run(req),
            Err(e) => return fail(502, &format!("{name} can't be reached: {e}")),
        };
        let res = match sent {
            Ok(res) => res,
            Err(e) => {
                return fail(
                    502,
                    &format!("{name} can't be reached: {}", go_dial_err(&e, &p.url)),
                );
            }
        };
        let status = res.status().as_u16();
        // The peer turning this hub's token away says nothing of the
        // browser's own sign-in, which a 401 would end.
        if status == 401 {
            return fail(
                502,
                &format!("{name} doesn't take this machine's token for it"),
            );
        }
        let mut headers = Vec::new();
        for (k, v) in res.headers() {
            // Its answer comes from this machine's address: it sets no
            // cookie here and is no page or script (Rust-only).
            let k = k.as_str();
            if !matches!(
                k,
                "content-type"
                    | "content-encoding"
                    | "cache-control"
                    | "etag"
                    | "last-modified"
                    | "vary"
                    | "allow"
                    | "retry-after"
                    | "x-accel-buffering"
            ) {
                continue;
            }
            let Ok(v) = v.to_str() else { continue };
            let kind = v.split(';').next().unwrap_or_default().trim();
            let v = if k == "content-type"
                && !["application/json", "text/event-stream", "text/plain"]
                    .iter()
                    .any(|t| kind.eq_ignore_ascii_case(t))
            {
                "application/octet-stream"
            } else {
                v
            };
            headers.push((k.to_string(), v.to_string()));
        }
        let mut body = res.into_body().into_reader();
        let mut out = Response::stream(
            status,
            Box::new(move |w: &mut dyn Write| {
                let mut buf = [0u8; 16 << 10];
                while let Ok(n) = body.read(&mut buf) {
                    if n == 0 || w.write_all(&buf[..n]).is_err() {
                        return;
                    }
                }
            }),
        );
        out.headers = headers;
        out
    }

    /// What rush on this machine may ask over the socket only you can open
    /// (own.rs), needing no token: a pairing code, the devices, to unpair
    /// one, and to put a new sign-in to another machine in the keychain.
    pub(crate) fn own(&self, method: &str, path: &str) -> Response {
        let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        match (method, segs.as_slice()) {
            ("POST", ["api", "pair"]) => self.pair(),
            ("GET", ["api", "devices"]) => self.list_devices(),
            ("POST", ["api", "devices", id, "revoke"]) if !id.is_empty() => {
                self.revoke_device(id, None)
            }
            ("POST", ["api", "keep", key, token]) if !token.is_empty() => keep_sign_in(key, token),
            _ => fail(404, "that isn't answered here"),
        }
    }

    /// A code that pairs a device, and where it opens it.
    fn pair(&self) -> Response {
        let (code, until) = self.pairs.issue();
        let base = crate::expose::pairs_at(&self.config);
        let mut out = Pairing {
            code: code.clone(),
            base: base.clone(),
            expires: until,
            ..Pairing::default()
        };
        if !base.is_empty() {
            out.url = format!("{base}/#pair={code}");
        }
        if current().ssh {
            let listen = self.config.ssh_listen_or();
            let (mut host, mut port) = listen
                .rsplit_once(':')
                .map(|(h, p)| (h.to_string(), p.to_string()))
                .unwrap_or_default();
            if let Some(h) = url_hostname(&base).filter(|h| !h.is_empty()) {
                host = h;
                port = self.config.ssh_port_or().to_string();
            }
            out.ssh = format!("ssh -p {port} {host}");
            out.host_key = crate::sshkey::fingerprint();
        }
        write_json(&out)
    }

    fn list_devices(&self) -> Response {
        let mut list = self.devs.all();
        for d in &mut list {
            d.token_hash.clear();
            d.live = self.live.count(&d.id);
        }
        // Go's nil list: null.
        write_json(&(!list.is_empty()).then_some(list))
    }

    /// Unpairs a device. It could run agents here, and an agent can read
    /// what you can, this machine's own token too: so that's another from
    /// now on, and who signed in with the old one is let go. A device that
    /// takes itself away only signs out (Rust-only).
    fn revoke_device(&self, id: &str, cookie: Option<String>) -> Response {
        let itself = cookie
            .and_then(|c| self.devs.web(&c))
            .is_some_and(|d| d.id == id);
        if !self.devs.revoke(id) {
            return fail(404, "no such device");
        }
        self.ended(id, "unpaired");
        if itself {
            return write_json(&json!({}));
        }
        match crate::config::renew_token() {
            Ok(t) => {
                *self.token.lock().unwrap_or_else(|e| e.into_inner()) = t;
                self.live.drop_device(BY_TOKEN);
                rush_events::log("serve-token-renewed", fields(json!({ "why": "unpaired" })));
            }
            Err(e) => {
                return fail(
                    500,
                    &format!(
                        "it's unpaired, but this machine's own token couldn't be changed: {e}"
                    ),
                );
            }
        }
        write_json(&json!({}))
    }

    /// What a device had open here ends with it.
    fn ended(&self, id: &str, why: &str) {
        self.live.drop_device(id);
        if let Some(p) = &self.push {
            p.drop_device(id);
        }
        rush_events::log("device-ended", fields(json!({ "id": id, "why": why })));
    }

    /// Signs the caller out: its sign-in stops working here, not only in
    /// the browser that forgets it (Rust-only; Go cleared the cookie).
    fn logout(&self, r: &Request) -> Response {
        let dev = r
            .cookie(COOKIE)
            .filter(|_| self.same_origin(r))
            .and_then(|c| self.devs.web(&c));
        let out = dev.is_some_and(|d| {
            let gone = self.devs.revoke(&d.id);
            if gone {
                self.ended(&d.id, "signed out");
            }
            gone
        });
        let mut resp = write_json(&json!({ "signedOut": out }));
        let mut c = format!("{COOKIE}=; Path=/; Max-Age=0; HttpOnly");
        if is_https(r) {
            c.push_str("; Secure");
        }
        resp.add("Set-Cookie", &c);
        resp
    }

    fn push_key(&self) -> Response {
        match &self.push {
            None => fail(404, "notifications aren't set up here"),
            Some(p) => write_json(&json!({ "key": p.public_key(), "phones": p.apns.ready() })),
        }
    }

    fn push_subscribe(&self, r: &Request, cookie: Option<String>) -> Response {
        let Some(p) = &self.push else {
            return fail(404, "notifications aren't set up here");
        };
        let mut sub = match read_json::<Subscription>(r, 1 << 20) {
            Ok(s) => s,
            Err(e) => return fail(400, &e),
        };
        let dev = cookie.and_then(|c| self.devs.web(&c)).map(|d| d.id);
        sub.device = dev.clone().unwrap_or_default();
        let new = match p.add(sub) {
            Ok(new) => new,
            Err(e) => return fail(400, &e),
        };
        if let Some(id) = dev.filter(|id| !self.devs.has(id)) {
            p.drop_device(&id);
            return fail(401, "sign in");
        }
        if !new {
            return Response::new(204, Vec::new());
        }
        let p = p.clone();
        rush_core::threads::soon("push-on", move || {
            p.send(&Notice {
                title: "rush".into(),
                body: "Notifications are on.".into(),
                url: "/".into(),
                tag: "rush-on".into(),
                ..Notice::default()
            })
        });
        Response::new(204, Vec::new())
    }

    /// Streams a session as Server-Sent Events, each {"t":…,"e":…}: rush's
    /// neutral events, and info, answered, sent, error and reset of its
    /// own. A running host gives its replay then what happens; one that
    /// isn't running gives its saved transcript, and the stream picks the
    /// host up when something wakes it. Reading never wakes it. History
    /// starts with the transcript's last HISTORY_MOST events, or with
    /// ?full=1 all of it.
    fn events(&self, r: &Request, id: &str) -> Response {
        if !valid_id(id) {
            return fail(404, "no such session");
        }
        let full = r.query_get("full").as_deref() == Some("1");
        let resume = r.query_get("resume").as_deref() == Some("1");
        let tail = resume && !full && r.query_get("tail").as_deref() == Some("1");
        let slim = wants_slim(r);
        // Where it left off: the header is EventSource's own, sent when it
        // reconnects by itself; ?after= is the app opening another.
        let mut after = if resume {
            match r.header("last-event-id") {
                "" => r.query_get("after").unwrap_or_default(),
                id => id.to_owned(),
            }
        } else {
            String::new()
        };
        let (id, ctx, reg) = (id.to_string(), r.ctx.clone(), self.reg.clone());
        let mut resp = Response::stream(
            200,
            Box::new(move |w: &mut dyn Write| {
                let send =
                    |w: &mut dyn Write, t: &str, e: &Value| -> bool { sse(w, Some(&tagged(t, e))) };
                // The info the transcript was shown with.
                let mut shown: Option<Time> = None;
                let mut n = 0u64;
                let mut refused = 0;
                loop {
                    let info = match rush_host::read_info(&id) {
                        Ok(i) => i,
                        Err(e) => {
                            send(w, "error", &json!({ "Error": e.to_string() }));
                            return;
                        }
                    };
                    // One that's up and can't be dialled (starting, or wedged)
                    // is told from its transcript until it can: Go's said
                    // nothing at all, and the app waited on it.
                    let host = rows::up(&info)
                        .then(|| rush_host::Client::dial(&id).ok())
                        .flatten();
                    if host.is_some() {
                        refused = 0;
                    } else if rows::up(&info) {
                        // Starting, or never to answer again: the client is
                        // told by the end of its stream.
                        refused += 1;
                        if refused >= HOST_ANSWERS.as_secs() {
                            return;
                        }
                    }
                    if let Some(c) = host {
                        let mut replay = Replay::begin(w, resume, &after, tail, slim);
                        if !info.replay_from.is_zero() {
                            history_events(
                                &reg,
                                &info,
                                info.replay_from,
                                full,
                                resume,
                                &mut |t, b| {
                                    replay.event(w, t, &b);
                                },
                            );
                        }
                        let ok = pump(&ctx, &c, w, &mut replay);
                        after = replay.last;
                        c.close();
                        if !ok || ctx.done() {
                            return;
                        }
                        shown = None;
                    } else if shown.is_none_or(|s| s != info.updated_at) {
                        // Polls the info file each second while the host is down.
                        let mut replay = Replay::begin(w, resume, &after, tail, slim);
                        let data = serde_json::to_value(&info).unwrap_or(Value::Null);
                        if !resume {
                            send(w, "info", &data);
                        }
                        let mut open = false;
                        history_events(&reg, &info, Time::default(), full, resume, &mut |t, b| {
                            open = !matches!(t, "turn_end" | "cut");
                            replay.event(w, t, &b);
                        });
                        // Its agent stopped mid-turn: nothing more of it
                        // comes, so the view isn't left saying it works. A
                        // resumed stream's info says it, after.
                        if open && !resume {
                            let end = Event::TurnEnd(event::TurnEnd {
                                reason: "done".into(),
                                ..Default::default()
                            });
                            if let Ok(b) = event::marshal(&end) {
                                replay.event(w, "turn_end", b.as_bytes());
                            }
                        }
                        if !replay.finish(w) || (resume && !send(w, "info", &data)) {
                            return;
                        }
                        after = replay.last;
                        shown = Some(info.updated_at);
                    } else if n.is_multiple_of(15) && !sse(w, None) {
                        return;
                    }
                    n += 1;
                    if !ctx.sleep(Duration::from_secs(1)) {
                        return;
                    }
                }
            }),
        );
        sse_headers(&mut resp);
        resp
    }

    /// The files session id's agent made that can be looked at (assets.rs).
    fn session_files(&self, id: &str) -> Response {
        if !valid_id(id) {
            return fail(404, "no such session");
        }
        match rush_host::read_info(id) {
            Ok(info) => write_json(&crate::assets::files(&info)),
            Err(_) => fail(404, "no such session"),
        }
    }

    /// A file session id's agent made, to look at (assets.rs).
    fn session_file(&self, r: &Request, id: &str) -> Response {
        if !valid_id(id) {
            return fail(404, "no such session");
        }
        match rush_host::read_info(id) {
            Ok(info) => crate::assets::file(&info, &r.query_get("path").unwrap_or_default()),
            Err(_) => fail(404, "no such session"),
        }
    }

    /// One page of a session's history before a cursor, newest last: what
    /// the stream's "cut" points at, for the app to pull older turns as
    /// you scroll up. A cursor names where paging began — a transcript
    /// length, so what's appended later doesn't move a page — and the
    /// line the last page reached; with none, paging begins now. An
    /// adapter that can't read a window pages by count instead. A
    /// transcript rewritten shorter answers reset.
    fn page_history(&self, r: &Request, id: &str) -> Response {
        if !valid_id(id) {
            return fail(404, "no such session");
        }
        let limit = r
            .query_get("limit")
            .and_then(|l| l.trim().parse::<usize>().ok())
            .unwrap_or(300)
            .clamp(1, 1000);
        let empty = || write_json(&json!({ "events": [], "more": false }));
        let Ok(info) = rush_host::read_info(id) else {
            return empty();
        };
        // ?at= is a time: the page around it, for a search hit in the middle
        // of a long conversation.
        let around = r.query_get("at").and_then(|t| t.trim().parse::<i64>().ok());
        if let Some(at) = around.filter(|t| *t > 0) {
            let near = r.query_get("near").unwrap_or_default();
            return self.around(&info, at, &near, limit, wants_slim(r));
        }
        let cur = r.query_get("cursor");
        if let Some(end) = cur.as_deref().and_then(|c| c.strip_prefix("replay-")) {
            if end.len() != 32 || !end.bytes().all(|b| b.is_ascii_hexdigit()) {
                return fail(400, "bad cursor");
            }
            if let Some(page) = self.replay_page(&info, end, limit, wants_slim(r)) {
                return page;
            }
            // The ring rolled over or the host went to sleep. Fall back
            // to the transcript, where the browser deduplicates the seam.
            return self.transcript_page(&info, None, limit, wants_slim(r));
        }
        self.transcript_page(&info, cur.as_deref(), limit, wants_slim(r))
    }

    /// The page around a time, or around what was said from then on with
    /// near's words: half of it from after.
    fn around(&self, info: &Info, at: i64, near: &str, limit: usize, slim: bool) -> Response {
        let Some((a, s)) = history_parts(&self.reg, info) else {
            return write_json(&json!({ "events": [], "more": false }));
        };
        if let Some(w) = a.history_window() {
            let path = w.window_path(&s);
            if let Ok((end, size)) = crate::search::line_after(&path, at, near, limit / 2) {
                return self.transcript_page(info, Some(&format!("{size}-{end}")), limit, slim);
            }
        }
        let Some(hr) = a.history_reader() else {
            return write_json(&json!({ "events": [], "more": false }));
        };
        let (mut keep, mut after) = (VecDeque::new(), 0);
        let _ = hr.history(&s, 0, rush_core::adapter::SLICE, &mut |slice| {
            for ev in slice {
                if after > 0 || matches!(&ev, Event::Message(m) if m.recorded_at > at) {
                    after += 1;
                }
                if after > limit / 2 {
                    return false;
                }
                keep.push_back(ev);
                if keep.len() > limit {
                    keep.pop_front();
                }
            }
            true
        });
        page_json(&[(0, keep.into())], 0, "", false, slim)
    }

    // Replay cursors name the last omitted record. Read up to it on the
    // machine, without copying the entire ring to the phone or storing it
    // between requests. Appends after that point cannot shift a page.
    fn replay_page(&self, info: &Info, end: &str, limit: usize, slim: bool) -> Option<Response> {
        let mut page = BrowserPage {
            slim,
            dated: slim,
            ..BrowserPage::default()
        };
        let mut hash = Sha256::new();
        let mut found = false;
        let live = rows::up(info);
        if !live || !info.replay_from.is_zero() {
            let before = if live {
                info.replay_from
            } else {
                Time::default()
            };
            history_events(&self.reg, info, before, false, true, &mut |t, b| {
                if !found {
                    found = page.scan(&mut hash, end, limit, t, b);
                }
            });
        }
        if live && !found {
            let c = rush_host::Client::dial(&info.id).ok()?;
            while let Ok(l) = c.lines.recv_timeout(Duration::from_secs(5)) {
                if let Some((t, b)) = wire_event(&l) {
                    if t == "info" {
                        break;
                    }
                    found = page.scan(&mut hash, end, limit, t, b);
                    if found {
                        break;
                    }
                }
            }
        }
        found.then(|| page.json())
    }

    fn transcript_page(
        &self,
        info: &Info,
        cur: Option<&str>,
        limit: usize,
        slim: bool,
    ) -> Response {
        let empty = || write_json(&json!({ "events": [], "more": false }));
        let Some((a, s)) = history_parts(&self.reg, info) else {
            return empty();
        };
        let window = a.history_window().map(|w| {
            let mut s = s.clone();
            s.transcript = w.window_path(&s);
            (w, s)
        });
        if let Some((w, s)) = window
            && !s.transcript.is_empty()
        {
            // The byte cursor: <end>-<at>, the transcript's length where
            // paging began and the line to read down to.
            let size = std::fs::metadata(&s.transcript)
                .map(|m| m.len())
                .unwrap_or(0);
            // A plain number is how many of the newest events are out
            // already: what a stream that ended in a cut gave.
            let mut drop = 0usize;
            let (end, at) = match cur {
                None => (size, size),
                Some(c) => match (parse_cursor(c), c.trim().parse::<usize>()) {
                    (Some(x), _) if x.1 <= x.0 => x,
                    (None, Ok(n)) => {
                        drop = n;
                        (size, size)
                    }
                    _ => return fail(400, "bad cursor"),
                },
            };
            if end > size {
                return write_json(&json!({ "reset": true, "events": [], "more": false }));
            }
            let at = at.min(size);
            let mut window: u64 = 4 << 20;
            let (mut groups, from) = loop {
                let from = at.saturating_sub(window);
                let g = match w.history_window(&s, from, at) {
                    Ok(g) => g,
                    Err(_) => return empty(),
                };
                let n: usize = g.iter().map(|(_, evs)| evs.len()).sum();
                if n > limit.saturating_add(drop) || from == 0 {
                    break (g, from);
                }
                window = window.saturating_mul(4);
            };
            while drop > 0
                && let Some((_, evs)) = groups.last_mut()
            {
                let n = drop.min(evs.len());
                evs.truncate(evs.len() - n);
                drop -= n;
                if evs.is_empty() {
                    groups.pop();
                }
            }
            let n: usize = groups.iter().map(|(_, evs)| evs.len()).sum();
            let mut cut = n.saturating_sub(limit);
            // The line the page's first event starts at. When it's the
            // first line the read reached, the page takes that line whole
            // rather than over it: a cursor can't reach inside a line.
            let mut at0 = at;
            let mut seen = 0usize;
            for (o, evs) in &groups {
                if seen + evs.len() > cut {
                    at0 = *o;
                    break;
                }
                seen += evs.len();
            }
            if at0 == 0 {
                cut = 0;
            }
            let more = !(from == 0 && cut == 0);
            page_json(&groups, cut, &format!("{end}-{at0}"), more, slim)
        } else if let Some(hr) = a.history_reader() {
            // The count cursor: <drop>, how many of the newest events the
            // pages so far have covered. Numbered from the end, so a read
            // capped to what a page needs stays put; what's appended
            // while paging moves a page of these adapters' sessions.
            let drop = match cur {
                None => 0,
                Some(c) => match c.trim().parse::<usize>() {
                    Ok(n) => n,
                    Err(_) => return fail(400, "bad cursor"),
                },
            };
            let mut keep: VecDeque<Event> = VecDeque::new();
            let mut below = false;
            let ok = hr
                .history(&s, 0, rush_core::adapter::SLICE, &mut |slice| {
                    for ev in slice {
                        keep.push_back(ev);
                        if keep.len() > drop.saturating_add(limit) {
                            keep.pop_front();
                            below = true;
                        }
                    }
                    true
                })
                .is_ok();
            if !ok {
                return empty();
            }
            let page = keep.len().saturating_sub(drop);
            let groups = vec![(0u64, keep.into_iter().take(page).collect::<Vec<Event>>())];
            page_json(&groups, 0, &format!("{}", drop + page), below, slim)
        } else {
            empty()
        }
    }

    /// The session's numbers at a glance — the TUI's Overview view: its
    /// turns and what each cost on which model, its tools, its context
    /// window and its cache, read from its whole transcript through its
    /// adapter.
    fn overview(&self, id: &str) -> Response {
        if !valid_id(id) {
            return fail(404, "no such session");
        }
        let Ok(info) = rush_host::read_info(id) else {
            return fail(404, "no such session");
        };
        let Some((a, s)) = history_parts(&self.reg, &info) else {
            return write_json(&json!({}));
        };
        let empty = || write_json(&json!({}));
        let Some(hr) = a.history_reader() else {
            return empty();
        };
        let Ok(evs) = read_history(hr, &s, 0) else {
            return empty();
        };
        let mut sess = rush_convo::Session::new();
        for ev in &evs {
            sess.apply(ev, 0);
        }
        // What each turn cost (the Overview's bars): its requests priced,
        // or its own total where the agent said one.
        let mut turn_costs = vec![0.0; sess.turns.len()];
        let mut ti = 0;
        for rq in &sess.requests {
            while ti + 1 < sess.turns.len() && rq.at >= sess.turns[ti + 1].start {
                ti += 1;
            }
            if ti < sess.turns.len()
                && let Some(p) = a.pricer()
                && let Some(c) = p.cost(&rq.model, &rq.usage)
            {
                turn_costs[ti] += c;
            }
        }
        let (mut input, mut output, mut cache_read, mut cache_write) = (0, 0, 0, 0);
        for rq in &sess.requests {
            input += rq.usage.input;
            output += rq.usage.output;
            cache_read += rq.usage.cache_read;
            cache_write += rq.usage.cache_write_5m + rq.usage.cache_write_1h;
        }
        let mut cost = 0.0;
        let mut models: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
        let mut working = 0;
        for (i, t) in sess.turns.iter().enumerate() {
            if t.cost > 0.0 {
                turn_costs[i] = t.cost;
            }
            cost += turn_costs[i];
            if !t.model.is_empty() {
                *models.entry(t.model.to_string()).or_default() += turn_costs[i];
            }
            working += (t.end - t.start).max(0);
        }
        let mut tools: Vec<(&str, f64, u32, u32)> = sess
            .tools
            .iter()
            .map(|(n, s)| (n.as_ref(), s.time as f64 / 1000.0, s.calls, s.failed))
            .collect();
        tools.sort_by(|x, y| y.2.cmp(&x.2).then(x.0.cmp(y.0)));
        // A transcript that doesn't say its window (Claude Code's) has the
        // one its agent runs the model with, as the TUI's bar does
        // (Rust-only).
        let model = if sess.model.is_empty() {
            info.model.as_str()
        } else {
            sess.model.as_ref()
        };
        let window = if sess.window > 0 || model.is_empty() {
            sess.window
        } else {
            self.reg.context_window(&info.kind, model)
        };
        write_json(&json!({
            "model": sess.model,
            "cwd": if sess.cwd.is_empty() { info.cwd.clone() } else { sess.cwd.clone() },
            "version": sess.version,
            "ntools": sess.ntools,
            "mcp": sess.mcp.iter().map(|m| m.name.clone()).collect::<Vec<_>>(),
            "turns": sess.turns.len(),
            "cost": cost,
            "turnCosts": turn_costs,
            "workingMs": working,
            "context": sess.context,
            "window": window,
            "input": input, "output": output,
            "cacheRead": cache_read, "cacheWrite": cache_write,
            "tools": tools.iter().map(|(n, s, c, f)| json!({
                "name": n, "secs": s, "calls": c, "failed": f
            })).collect::<Vec<_>>(),
            "models": models,
            "first": sess.first, "last": sess.last,
        }))
    }

    /// Claude sidechains, native child threads and sessions hosted by
    /// rush (including a different agent started through run_agent).
    fn subagents(&self, id: &str) -> Response {
        if !valid_id(id) {
            return fail(404, "no such session");
        }
        let Ok(info) = rush_host::read_info(id) else {
            return write_json(&json!({ "subagents": [] }));
        };
        let mut out = Vec::new();
        if let Some((a, s)) = history_parts(&self.reg, &info) {
            if !s.transcript.is_empty() {
                // Its agent's own list of what runs goes over what the
                // transcripts look like, as in the terminal (RunsNow).
                let live = rows::up(&info);
                let turn = live
                    && (matches!(info.state.as_str(), "working" | "blocked")
                        || !info.background.is_empty());
                let now = Time::now().to_ms();
                let mut runs = rush_convo::list_subagents(&s.transcript);
                runs.sort_by_key(|r| std::cmp::Reverse(r.modified.max(r.born)));
                for (i, sa) in runs.into_iter().enumerate() {
                    let listed = live && info.background.iter().any(|t| t.id == sa.id);
                    let maybe = turn && now - sa.modified.max(sa.born) < RUN_STALE;
                    let (said, ended) = if listed || maybe || i < SAID {
                        last_said(&sa.path)
                    } else {
                        (String::new(), true)
                    };
                    let on = listed || maybe && !ended;
                    out.push(json!({
                        "state": if on { "working" } else { "done" },
                        "id": sa.id, "type": sa.typ,
                        // What it was last given to do, else what it began with.
                        "description": info.sub_names.get(&sa.id).unwrap_or(&sa.description),
                        "model": sa.model, "depth": sa.depth, "toolUseId": sa.tool_use_id,
                        "born": sa.born, "modified": sa.modified, "size": sa.size,
                        "activity": said,
                    }));
                }
            }
            if let Some(finder) = a.child_finder() {
                for mut child in finder.children(&s.profile, &s.id) {
                    let mut activity = String::new();
                    if let Some(reader) = a.tail_reader()
                        && let Ok((events, _)) = reader.history_tail(&child, 64 << 10)
                    {
                        for ev in events {
                            match ev {
                                Event::Init(i) if !i.model.is_empty() => child.model = i.model,
                                Event::Message(m) if m.role == "assistant" => {
                                    if !m.model.is_empty() {
                                        child.model = m.model;
                                    }
                                    for p in m.parts {
                                        if p.kind == event::PartKind::Text
                                            && !p.text.trim().is_empty()
                                        {
                                            activity = p.text.trim().chars().take(200).collect();
                                        }
                                    }
                                    child.state.clear();
                                }
                                Event::TurnEnd(t) => {
                                    child.state =
                                        if t.err.is_empty() { "done" } else { "failed" }.into()
                                }
                                _ => {}
                            }
                        }
                    }
                    out.push(json!({
                        "id": child.id, "type": child.name, "description": child.detail,
                        "model": child.model, "state": child.state, "activity": activity,
                        "born": child.created_at, "modified": child.updated_at,
                    }));
                }
            }
        }
        for child in self
            .hosts()
            .iter()
            .filter(|c| c.meta.get("spawnedBy") == Some(&info.id))
        {
            out.push(json!({
                "id": format!("host-{}", child.id), "hosted": child.id,
                "toolUseId": child.meta.get("spawnStep"),
                "type": child.kind, "description": child.name, "model": child.model,
                "state": child.state, "activity": child.detail, "born": child.started_at.to_ms(),
                "modified": child.updated_at.to_ms(),
            }));
        }
        // What's at work first, then the latest.
        out.sort_by_key(|o| {
            let on = matches!(
                o["state"].as_str(),
                Some("working" | "blocked" | "starting")
            );
            let at = o["modified"].as_i64().max(o["born"].as_i64());
            std::cmp::Reverse((on, at))
        });
        write_json(&json!({ "subagents": out }))
    }

    /// One subagent's own conversation: the last events of its transcript,
    /// read through the session's adapter, whose format it shares.
    fn subagent_history(&self, r: &Request, id: &str, sub: &str) -> Response {
        if !valid_id(id) {
            return fail(404, "no such session");
        }
        let empty = || write_json(&json!({ "events": [] }));
        let Ok(info) = rush_host::read_info(id) else {
            return fail(404, "no such session");
        };
        let Some((a, s)) = history_parts(&self.reg, &info) else {
            return empty();
        };
        // Resolve the id under this parent. A thread id supplied by a
        // browser is never itself a transcript path or a global lookup.
        let native = a.child_finder().and_then(|finder| {
            finder
                .children(&s.profile, &s.id)
                .into_iter()
                .find(|kid| kid.id == sub)
        });
        let ss = if let Some(child) = native {
            child
        } else if !s.transcript.is_empty()
            && let Some(sa) = rush_convo::list_subagents(&s.transcript)
                .into_iter()
                .find(|x| x.id == sub)
        {
            AgentSession {
                transcript: sa.path,
                ..AgentSession::default()
            }
        } else {
            return fail(404, "no such subagent");
        };
        let Some(hr) = a.history_reader() else {
            return empty();
        };
        let limit = r
            .query_get("limit")
            .and_then(|l| l.trim().parse::<usize>().ok())
            .unwrap_or(200)
            .clamp(1, 1000);
        let mut keep: VecDeque<Event> = VecDeque::new();
        let _ = hr.history(&ss, 0, rush_core::adapter::SLICE, &mut |slice| {
            for ev in slice {
                keep.push_back(ev);
                if keep.len() > limit {
                    keep.pop_front();
                }
            }
            true
        });
        let slim = wants_slim(r);
        let mut b = b"{\"events\":[".to_vec();
        let mut first = true;
        for ev in &keep {
            if let Ok(e) = event::marshal(ev) {
                if !first {
                    b.push(b',');
                }
                first = false;
                let e = e.into_bytes();
                b.extend_from_slice(&if slim { crate::slim::slim(e) } else { e });
            }
        }
        b.extend_from_slice(b"]}");
        let mut x = Response::new(200, b);
        x.set("Content-Type", "application/json");
        x.set("Cache-Control", "no-store");
        x
    }

    /// The feed: rush's shared local board, the chirps agents post and you
    /// answer (rush feed list), whole threads with whether the feed is on
    /// to post to.
    fn feed_list(&self) -> Response {
        let home = rush_state::dir();
        let mut rows = rush_room::community::Feed::at(&home)
            .list()
            .unwrap_or_default();
        // chirps from before projects: their session says where
        for t in &mut rows {
            if t.author.project.is_empty() && !t.author.session_id.is_empty() {
                t.author.project = session_project(&home, &t.author.session_id);
            }
        }
        let threads: Vec<Value> = rows
            .iter()
            .filter_map(|t| serde_json::to_value(t).ok())
            .collect();
        write_json(&json!({ "threads": threads, "on": rush_room::community::on() }))
    }

    /// A post to the feed as you: a chirp, a reply on one, or resolving
    /// one (rush feed post/reply/resolve). Mentions are kept by their
    /// ids, as the CLI keeps them.
    fn feed_post(&self, r: &Request) -> Response {
        if !rush_room::community::on() {
            return fail(400, "the feed is off; the user turns it on with #feed on");
        }
        let p = match read_json::<FeedPost>(r, OP_MOST) {
            Ok(p) => p,
            Err(e) => return fail(400, &e),
        };
        let home = rush_state::dir();
        let you = rush_room::community::Author {
            name: "You".into(),
            ..Default::default()
        };
        let feed = rush_room::community::Feed::at(&home);
        let bad = rush_room::community::Error(
            "a chirp needs text; a reply or a resolve names its thread".into(),
        );
        let res = match p.op.as_str() {
            "post" if !p.text.trim().is_empty() => {
                let body = rush_room::handle::Names::from_home(&home).store(&p.text);
                let title = body.split('\n').next().unwrap_or("");
                feed.ask(&you, title, &body).map(|_| ())
            }
            "reply" if !p.id.is_empty() && !p.text.trim().is_empty() => {
                let body = rush_room::handle::Names::from_home(&home).store(&p.text);
                feed.reply(&p.id, &you, &body).map(|_| ())
            }
            "resolve" if !p.id.is_empty() => feed.resolve(&p.id, p.resolve).map(|_| ()),
            _ => Err(bad),
        };
        match res {
            Ok(()) => write_json(&json!({ "ok": true })),
            Err(e) => fail(400, &e.0),
        }
    }

    /// Serves on ln until ctx ends or serving fails, with notifications
    /// and what exposes it running beside it. Whichever way it ends, ctx
    /// is cancelled before waiting on them, so a failed server can't leave
    /// them up or hang its own shutdown.
    pub fn run(
        self: &Arc<Self>,
        ctx: &Ctx,
        ln: TcpListener,
        log: Log,
        sshd: Option<Up>,
    ) -> Result<(), String> {
        let ctx = ctx.child();
        let addr = ln.local_addr().map_err(|e| e.to_string())?;
        rush_events::log(
            "serve-started",
            fields(json!({ "addr": addr.to_string(), "machine": self.config.name })),
        );
        {
            let (s, c) = (self.clone(), ctx.clone());
            std::thread::Builder::new()
                .name("serve-watch".into())
                .spawn(move || s.watch(&c))
                .map_err(|e| e.to_string())?;
        }
        {
            let (c, l) = (ctx.clone(), log.clone());
            std::thread::Builder::new()
                .name("serve-attach".into())
                .spawn(move || crate::attach::attach_peers(&c, &l))
                .map_err(|e| e.to_string())?;
        }
        // Only the serve rush here would ask: not one tried beside it.
        if crate::load_config().is_ok_and(|c| c.listen == self.config.listen)
            && let Err(e) = crate::own::listen(self.clone(), &ctx, &crate::own::path())
        {
            say(&log, &format!("rush serve: no socket for rush here: {e}\n"));
        }
        let exposed = expose(&ctx, self.config.clone(), addr.port(), log.clone(), sshd);
        let s = self.clone();
        let r = http::serve_with(&ctx, ln, self.handler(), Arc::new(move |r| s.body_most(r)));
        ctx.cancel();
        let _ = exposed.join();
        rush_events::log("serve-stopped", serde_json::Map::new());
        if let Err(e) = &r {
            say(&log, &format!("rush serve: {e}\n"));
        }
        r.map_err(|e| e.to_string())
    }
}

/// A failed request to url as Go's net/http says it, for the commonest:
/// "dial tcp 127.0.0.1:9: connect: connection refused".
pub(crate) fn go_dial_err(e: &ureq::Error, url: &str) -> String {
    let refused =
        matches!(e, ureq::Error::Io(io) if io.kind() == std::io::ErrorKind::ConnectionRefused);
    if !refused {
        return e.to_string();
    }
    let mut host = url_host(url).unwrap_or_default();
    if !host.contains(':') || host.ends_with(']') {
        host.push_str(if url.starts_with("https:") {
            ":443"
        } else {
            ":80"
        });
    }
    format!("dial tcp {host}: connect: connection refused")
}

/// Headers every response carries: no framing, no sniffing, and scripts
/// only from serve itself.
fn secure(r: &mut Response) {
    r.set(
        "Content-Security-Policy",
        "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
    );
    r.set("X-Content-Type-Options", "nosniff");
    r.set("Referrer-Policy", "no-referrer");
}

/// What a machine says it's called, safe to show: letters, digits and a
/// few marks.
pub(crate) fn device_word(s: &str) -> String {
    let s: String = s
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' '))
        .take(40)
        .collect();
    s.trim().into()
}

/// Whether the browser reached serve over HTTPS, itself or through what's
/// in front of it.
fn is_https(r: &Request) -> bool {
    r.tls || r.header("x-forwarded-proto") == "https"
}

/// The host:port of a URL.
pub(crate) fn url_host(u: &str) -> Option<String> {
    let (_, rest) = u.split_once("://")?;
    let h = rest.split(['/', '?', '#']).next()?;
    Some(h.rsplit_once('@').map_or(h, |(_, h)| h).to_string())
}

/// The host of a URL, without its port.
fn url_hostname(u: &str) -> Option<String> {
    let h = url_host(u)?;
    if let Some(v6) = h.strip_prefix('[') {
        return v6.split_once(']').map(|(a, _)| a.to_string());
    }
    Some(
        h.rsplit_once(':')
            .map_or(h.as_str(), |(a, _)| a)
            .to_string(),
    )
}

/// p with its links resolved, as git and Go's EvalSymlinks name folders.
pub(crate) fn real(p: &str) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| clean(Path::new(p)))
}

/// p made lexically clean, as Go's filepath.Clean.
pub(crate) fn clean(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out: Vec<String> = Vec::new();
    let abs = p.is_absolute();
    for c in p.components() {
        match c {
            Component::Normal(n) => out.push(n.to_string_lossy().into_owned()),
            Component::ParentDir => {
                if out.last().is_some_and(|l| l != "..") {
                    out.pop();
                } else if !abs {
                    out.push("..".into());
                }
            }
            _ => {}
        }
    }
    let s = out.join("/");
    PathBuf::from(if abs {
        format!("/{s}")
    } else if s.is_empty() {
        ".".into()
    } else {
        s
    })
}

/// Whether p is root or under it.
pub(crate) fn under(p: &Path, root: &Path) -> bool {
    let (p, root) = (clean(p), clean(root));
    p == root || p.starts_with(&root)
}

/// The longest key a send takes.
const KEY_MOST: usize = 200;

/// How long a host may take over an op before the client is told it didn't
/// answer.
const OP_ANSWERS: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 15 });

/// Has id's host do o, returning once it says it has: an op written to its
/// socket may never be read (a host that can start no thread, one going).
/// Else the status and why. A host from before ANSWERS_FROM says nothing:
/// written is all there is to know.
fn host_took(id: &str, o: &rush_host::Op) -> Result<(), (u16, String)> {
    let answers = rush_host::read_info(id).is_ok_and(|i| i.proto >= rush_host::ANSWERS_FROM);
    if !answers {
        let c = rush_host::Client::dial(id).map_err(|e| (409, e.to_string()))?;
        c.send_op(o.clone()).map_err(|e| (502, e.to_string()))?;
        c.close();
        return Ok(());
    }
    let mut tries = 3;
    loop {
        tries -= 1;
        let e = match rush_host::client::answered(id, o.clone(), OP_ANSWERS) {
            Ok(Ok(())) => return Ok(()),
            Ok(Err(s)) => ClientError::Other(s),
            Err(e) => e,
        };
        // Falling asleep as it came: a send wakes it and goes again, where
        // that can't have it done twice.
        let again = o.op == "send"
            && tries > 0
            && rush_host::client::resting(&e)
            && !(matches!(e, ClientError::Closed) && o.key.is_empty());
        if again {
            std::thread::sleep(Duration::from_millis(100));
            rush_host::ensure(id, "").map_err(|e| (409, e.to_string()))?;
            continue;
        }
        return Err(match e {
            ClientError::Other(s) => (409, s),
            ClientError::Io(e)
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                (504, "the session's host didn't answer in time".into())
            }
            e if o.op == "stop" && matches!(e, ClientError::Closed) => return Ok(()),
            e => (502, e.to_string()),
        });
    }
}

/// A session id with a session folder behind it.
fn valid_id(id: &str) -> bool {
    if id.is_empty() || id.contains(['/', '\\', '.']) {
        return false;
    }
    rush_host::root().join(id).is_dir()
}

/// The ops a remote client may send a host: answering, steering and
/// stopping its agent, its queue, going away and coming back, and what it
/// waits on at a limit. Rewinds, compacting and relogins work on files or
/// accounts the client has only on its own machine.
pub const REMOTE_OPS: [&str; 23] = [
    "send",
    "allow",
    "deny",
    "interrupt",
    "stop",
    "stop_task",
    "background",
    "model",
    "effort",
    "mode",
    "without",
    "tell",
    "context",
    "limit",
    "away",
    "decisions_dismiss",
    "queue_edit",
    "queue_remove",
    "queue_move",
    "queue_merge",
    "queue_send",
    "queue_hold",
    "queue_separate",
];

/// The part of a host op a remote client may set: never a path on this
/// machine (images, exchanges) the agent would read.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteOp {
    pub op: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub typed: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub always: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<RawJson>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub interrupt: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub mode: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub effort: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub now: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub guide: bool,
    /// send: names the message, so sending it again under the same key
    /// after an error or no answer never has it done twice.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub index: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub was: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub to: i64,
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "rush_core::wire::nullvec::deserialize"
    )]
    pub without: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub away: Option<Away>,
    /// A send's images as bytes: serve writes them to the session's
    /// scratch folder here, so no path ever crosses.
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "rush_core::wire::nullvec::deserialize"
    )]
    pub pictures: Vec<Picture>,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

impl RemoteOp {
    fn to_op(&self) -> rush_host::Op {
        let mut o = rush_host::Op::named(&self.op);
        o.text = self.text.clone();
        o.typed = self.typed.clone();
        o.id = self.id.clone();
        o.always = self.always;
        o.input = self.input.clone().filter(|r| r.get() != "null");
        o.message = self.message.clone();
        o.interrupt = self.interrupt;
        o.mode = self.mode.clone();
        o.model = self.model.clone();
        o.effort = self.effort.clone();
        o.now = self.now;
        o.guide = self.guide;
        o.key = self.key.clone();
        o.index = self.index;
        o.was = self.was.clone();
        o.to = self.to;
        o.without = self.without.clone();
        o.away = self.away.clone();
        o
    }
}

/// One image sent with a message.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Picture {
    /// image/png, image/jpeg, image/gif or image/webp
    #[serde(rename = "type")]
    pub kind: String,
    /// base64 in JSON
    #[serde(serialize_with = "to_b64", deserialize_with = "b64")]
    pub data: Vec<u8>,
}

fn to_b64<S: serde::Serializer>(b: &[u8], s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&base64::engine::general_purpose::STANDARD.encode(b))
}

fn b64<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
    let s: Option<String> = Option::deserialize(d)?;
    match s {
        None => Ok(Vec::new()),
        Some(s) => base64::engine::general_purpose::STANDARD
            .decode(s)
            .map_err(serde::de::Error::custom),
    }
}

const PICTURES_MOST: usize = 8;
/// Before the host's own 5 MB check, which a png may pass as webp.
const PICTURE_MOST: usize = 20 << 20;
/// An op's whole body, its images base64 in it.
const OP_MOST: usize = 64 << 20;

/// Writes a send's pictures into session id's scratch folder; their paths.
fn save_pictures(id: &str, ps: &[Picture]) -> Result<Vec<String>, String> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    if ps.len() > PICTURES_MOST {
        return Err(format!("at most {PICTURES_MOST} images at once"));
    }
    let mut paths = Vec::new();
    for p in ps {
        let ext = match p.kind.as_str() {
            "image/png" => ".png",
            "image/jpeg" => ".jpg",
            "image/gif" => ".gif",
            "image/webp" => ".webp",
            _ => return Err(format!("{:?} isn't a png, jpeg, gif or webp image", p.kind)),
        };
        if p.data.is_empty() || p.data.len() > PICTURE_MOST {
            return Err(format!("an image must be under {} MB", PICTURE_MOST >> 20));
        }
        let dir = rush_host::tmp::temp_dir(id);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(|e| e.to_string())?;
        let path = dir.join(format!("remote-{}{ext}", hex(&rand_bytes(8))));
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| e.to_string())?;
        f.write_all(&p.data).map_err(|e| e.to_string())?;
        paths.push(path.to_string_lossy().into_owned());
    }
    Ok(paths)
}

/// {"e":e,"t":t}, as Go writes the map.
fn tagged(t: &str, e: &Value) -> Vec<u8> {
    serde_json::to_vec(&json!({ "t": t, "e": e })).unwrap_or_default()
}

/// The stream's headers.
pub(crate) fn sse_headers(r: &mut Response) {
    r.set("Content-Type", "text/event-stream");
    r.set("Cache-Control", "no-store");
    r.set("X-Accel-Buffering", "no");
}

/// Writes one event, or with None a keepalive comment; false once the
/// client is gone.
pub(crate) fn sse(w: &mut dyn Write, data: Option<&[u8]>) -> bool {
    match data {
        None => w.write_all(b": \n\n").is_ok(),
        Some(d) => sse_data(w, None, d),
    }
}

// The HTTP writer flushes on every write. Send the id and payload in
// one frame so checkpointing adds no extra flushes.
fn sse_data(w: &mut dyn Write, id: Option<&str>, data: &[u8]) -> bool {
    let mut b = Vec::with_capacity(data.len() + 8 + id.map_or(0, |s| s.len() + 5));
    if let Some(id) = id {
        b.extend_from_slice(b"id: ");
        b.extend_from_slice(id.as_bytes());
        b.push(b'\n');
    }
    b.extend_from_slice(b"data: ");
    b.extend_from_slice(data);
    b.extend_from_slice(b"\n\n");
    w.write_all(&b).is_ok()
}

const BROWSER_RECORDS: usize = 80;
const BROWSER_BYTES: usize = 256 << 10;

/// Whether a message between agents is from a host's journal, not told now.
fn archived(data: &[u8]) -> bool {
    serde_json::from_slice::<Value>(data).is_ok_and(|v| v["e"]["Archived"] == true)
}

/// What tells one message between agents from another.
fn exchange_key(data: &[u8]) -> Option<String> {
    let v = serde_json::from_slice::<Value>(data).ok()?;
    let e = &v["e"];
    let s = |k: &str| e[k].as_str().unwrap_or_default();
    Some(format!("{}:{}:{}", s("Direction"), s("Phase"), s("ID")))
}

fn checkpoint(hash: &mut Sha256, kind: &str, data: &[u8]) -> Option<String> {
    if !matches!(kind, "message" | "turn_end" | "sent") {
        return None;
    }
    hash.update((data.len() as u64).to_be_bytes());
    hash.update(data);
    Some(hex(&hash.clone().finalize()[..16]))
}

/// One page of the host ring and the saved transcript together. Keep
/// the newest record even if it alone is larger than the byte budget.
/// The digest still covers the full prefix, so an ordinary reconnect
/// can continue across the boundary of the page first shown.
#[derive(Default)]
struct BrowserPage {
    records: VecDeque<(String, Vec<u8>)>,
    bytes: usize,
    cursor: String,
    more: bool,
    // The latest plan, open questions and current tasks survive the
    // window. Keep their order relative to the messages they update.
    state: BTreeMap<(String, String), (usize, usize, Vec<u8>)>,
    sequence: usize,
    position: usize,
    partial: String,
    /// When each of records was said, by the stamps between them (0 when
    /// nothing said), the last left out's, and the clock as it stands.
    times: VecDeque<i64>,
    gone: i64,
    now: i64,
    /// Its records are kept as slim has them.
    slim: bool,
    /// Each is told with when it was said, for an app to say how long
    /// passed between them.
    dated: bool,
}

/// An event as the wire has it, with when it was said beside it (`at`, in
/// ms). As it was when nothing said when.
fn dated(mut b: Vec<u8>, at: i64) -> Vec<u8> {
    if at > 0 && b.starts_with(b"{\"") && b.last() == Some(&b'}') {
        b.pop();
        b.extend_from_slice(format!(",\"at\":{at}}}").as_bytes());
    }
    b
}

/// Whether r asks for events without what the app doesn't draw.
fn wants_slim(r: &Request) -> bool {
    r.query_get("slim").as_deref() == Some("1")
}

impl BrowserPage {
    fn cut(&mut self, data: &[u8]) {
        self.more = true;
        if let Ok(v) = serde_json::from_slice::<Value>(data)
            && let Some(cursor) = v["e"]["cursor"].as_str()
        {
            self.cursor = cursor.to_owned();
        }
    }

    fn scan(&mut self, hash: &mut Sha256, end: &str, limit: usize, t: &str, data: Vec<u8>) -> bool {
        if t == "cut" {
            self.cut(&data);
        }
        let Some(id) = checkpoint(hash, t, &data) else {
            if matches!(t, "exchange" | "stamp") {
                self.state(t, &data);
            }
            return false;
        };
        let found = id == end;
        let data = if self.slim {
            crate::slim::slim(data)
        } else {
            data
        };
        self.push_record(id, data, limit);
        found
    }

    fn push_record(&mut self, id: String, data: Vec<u8>, limit: usize) {
        self.partial.clear();
        self.bytes += data.len();
        self.position += 1;
        self.records.push_back((id, data));
        self.times.push_back(self.now);
        while self.records.len() > 1 && (self.records.len() > limit || self.bytes > BROWSER_BYTES) {
            let (id, data) = self.records.pop_front().unwrap();
            self.bytes -= data.len();
            self.gone = self.times.pop_front().unwrap_or_default();
            self.cursor = format!("replay-{id}");
            self.more = true;
        }
    }

    /// Where in the page something a host's journal tells of goes, by
    /// when it came: the host sends them all once its replay is over,
    /// however old. None when it's from before this page; at the end when
    /// nothing says when.
    fn place(&self, data: &[u8]) -> Option<usize> {
        let v = serde_json::from_slice::<Value>(data).ok()?;
        let at = serde_json::from_value::<Time>(v["e"]["At"].clone())
            .map(|t| if t.is_zero() { 0 } else { t.to_ms() })
            .unwrap_or_default();
        let known = self.times.iter().find(|t| **t != 0);
        let Some(&oldest) = known.filter(|_| at != 0) else {
            return Some(self.position);
        };
        let start = if self.gone != 0 { self.gone } else { oldest };
        if self.more && at < start {
            return None;
        }
        let after = self.times.iter().rposition(|t| *t != 0 && *t <= at);
        Some(self.position - self.times.len() + after.map_or(0, |i| i + 1))
    }

    fn state(&mut self, t: &str, data: &[u8]) {
        let mut position = self.position;
        let key = match t {
            "cut" => {
                self.cut(data);
                return;
            }
            "delta" => {
                if let Ok(Event::Delta(d)) = event::unmarshal(data)
                    && d.kind == event::PartKind::Text
                {
                    self.partial.push_str(&d.text);
                }
                return;
            }
            // Between agents: drawn where it came, not one of the records
            // a reconnect counts, since a host waking tells of old ones
            // again.
            "exchange" => match exchange_key(data) {
                Some(k) => {
                    // The journal's copy of one already told in its place.
                    let key = (t.to_owned(), k);
                    if self.state.contains_key(&key) {
                        return;
                    }
                    match self.place(data) {
                        Some(p) => position = p,
                        None => return,
                    }
                    key
                }
                None => return,
            },
            "stamp" => {
                if let Ok(v) = serde_json::from_slice::<Value>(data)
                    && let Ok(t) = serde_json::from_value::<Time>(v["e"]["At"].clone())
                {
                    self.now = t.to_ms();
                }
                return;
            }
            "plan" | "background" | "error" => (t.to_owned(), String::new()),
            "question" | "approval" | "answered" | "approval_cancelled" | "task_started"
            | "task_updated" | "task_progress" | "task_done" | "call_updated" => {
                let Ok(v) = serde_json::from_slice::<Value>(data) else {
                    return;
                };
                let e = &v["e"];
                let id = e["ID"]
                    .as_str()
                    .or_else(|| e["Call"]["ID"].as_str())
                    .unwrap_or_default()
                    .to_owned();
                match t {
                    "question" | "approval" => ("ask".into(), id),
                    "answered" | "approval_cancelled" => {
                        self.state.remove(&("ask".into(), id));
                        return;
                    }
                    "task_started" => {
                        self.state.remove(&("task_progress".into(), id.clone()));
                        self.state.remove(&("task_updated".into(), id.clone()));
                        (t.to_owned(), id)
                    }
                    "task_done" => ("task_updated".into(), id),
                    _ => (t.to_owned(), id),
                }
            }
            _ => return, // other events the browser never draws
        };
        self.sequence += 1;
        self.state
            .insert(key, (position, self.sequence, data.to_vec()));
    }

    fn send(self, w: &mut dyn Write) -> bool {
        if self.more && !sse(w, Some(&tagged("cut", &json!({"cursor":self.cursor})))) {
            return false;
        }
        let first = self.position - self.records.len();
        let mut state: Vec<_> = self
            .state
            .into_iter()
            .filter_map(|((kind, _), (pos, seq, data))| {
                if pos < first && matches!(kind.as_str(), "call_updated" | "error" | "exchange") {
                    return None;
                }
                Some((pos, seq, data))
            })
            .collect();
        state.sort_by_key(|(pos, seq, _)| (*pos, *seq));
        let mut state = state.into_iter().peekable();
        let times = self.times.into_iter().chain(std::iter::repeat(0));
        for (n, ((id, b), at)) in self.records.into_iter().zip(times).enumerate() {
            let b = if self.dated { dated(b, at) } else { b };
            while state.peek().is_some_and(|(pos, _, _)| *pos <= first + n) {
                if !sse(w, Some(&state.next().unwrap().2)) {
                    return false;
                }
            }
            if !sse_data(w, Some(&id), &b) {
                return false;
            }
        }
        for (_, _, b) in state {
            if !sse(w, Some(&b)) {
                return false;
            }
        }
        self.partial.is_empty()
            || sse(
                w,
                Some(&tagged("delta", &json!({"Kind":0,"Text":self.partial}))),
            )
    }

    fn json(self) -> Response {
        let first = self.position - self.records.len();
        let mut between: Vec<_> = self
            .state
            .into_iter()
            .filter(|((kind, _), (pos, _, _))| kind == "exchange" && *pos >= first)
            .map(|(_, v)| v)
            .collect();
        between.sort_by_key(|(pos, seq, _)| (*pos, *seq));
        let mut between = between.into_iter().peekable();
        let mut lines = Vec::new();
        let times = self.times.into_iter().chain(std::iter::repeat(0));
        for (n, ((_, b), at)) in self.records.into_iter().zip(times).enumerate() {
            let b = if self.dated { dated(b, at) } else { b };
            while let Some((_, _, x)) = between.next_if(|(pos, _, _)| *pos <= first + n) {
                lines.push(x);
            }
            lines.push(b);
        }
        lines.extend(between.map(|(_, _, x)| x));
        let events: Vec<Value> = lines
            .iter()
            .filter_map(|b| serde_json::from_slice(b).ok())
            .collect();
        write_json(&json!({"events":events, "more":self.more, "cursor":self.cursor}))
    }
}

/// Browser SSE checkpoints. A host drops deltas as each message settles
/// and sends fresh info after its ring. Hash the durable conversation in
/// order, including repeated identical messages, independent of those
/// temporary lines. Never buffer the ring or trust an offset from a client.
struct Replay {
    enabled: bool,
    replaying: bool,
    after: String,
    last: String,
    hash: Sha256,
    page: Option<BrowserPage>,
    failed: bool,
    slim: bool,
}

impl Replay {
    fn begin(w: &mut dyn Write, enabled: bool, after: &str, tail: bool, slim: bool) -> Self {
        let failed = after.is_empty()
            && !sse(
                w,
                Some(if enabled {
                    br#"{"t":"reset","e":{"replay":true}}"#
                } else {
                    br#"{"e":null,"t":"reset"}"#
                }),
            );
        Self {
            enabled,
            replaying: true,
            after: after.into(),
            last: String::new(),
            hash: Sha256::new(),
            page: (tail && after.is_empty()).then(|| BrowserPage {
                dated: enabled && slim,
                ..BrowserPage::default()
            }),
            failed,
            slim: enabled && slim,
        }
    }

    fn event(&mut self, w: &mut dyn Write, t: &str, data: &[u8]) -> bool {
        if self.failed {
            return false;
        }
        if !self.enabled {
            self.failed = !sse(w, Some(data));
            return !self.failed;
        }
        let id = checkpoint(&mut self.hash, t, data);
        let checkpoint = id.is_some();
        if let Some(id) = id {
            self.last = id;
        }
        // Past the checkpoint, which is of the event as the host has it.
        // What's skipped to get to where a browser left off isn't worth it.
        let slimmed;
        let data = if self.slim && self.after.is_empty() {
            slimmed = crate::slim::slim(data.to_vec());
            &slimmed
        } else {
            data
        };
        if let Some(page) = self.page.as_mut() {
            if checkpoint {
                page.push_record(self.last.clone(), data.to_vec(), BROWSER_RECORDS);
            } else {
                page.state(t, data);
            }
            return true;
        }
        if !self.after.is_empty() {
            if checkpoint && self.last == self.after {
                self.after.clear();
                self.failed = !sse(w, Some(br#"{"t":"resume"}"#));
            }
        } else if self.replaying && t == "exchange" && archived(data) {
            // Carrying on: what came since is in the host's replay itself,
            // and the rest of its journal is already on the page.
        } else {
            self.failed = !sse_data(w, checkpoint.then_some(self.last.as_str()), data);
        }
        !self.failed
    }

    fn finish(&mut self, w: &mut dyn Write) -> bool {
        if self.failed {
            return false;
        }
        if !self.replaying {
            return true;
        }
        self.replaying = false;
        if !self.enabled {
            // For rush on another machine, which shows it once it's all in.
            return sse(w, Some(br#"{"t":"ready"}"#));
        }
        if !self.after.is_empty() {
            // A rewrite or rolling window changed the prefix. Ask for a
            // fresh snapshot, clearing EventSource's automatic cursor.
            sse_data(w, Some(""), br#"{"t":"restart"}"#);
            return false;
        }
        if let Some(page) = self.page.take()
            && !page.send(w)
        {
            return false;
        }
        sse(w, Some(br#"{"t":"ready"}"#))
    }
}

/// How long a running host may take to take a client, or to say the next
/// line of its replay, before the stream ends: with nothing else said, a
/// host that never will looks like a session with nothing to say.
const HOST_ANSWERS: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 30 });

/// Passes a host's lines on as events until the host or the client goes;
/// false is the client gone, or a host that doesn't answer.
fn pump(ctx: &Ctx, c: &rush_host::Client, w: &mut dyn Write, replay: &mut Replay) -> bool {
    use std::sync::mpsc::RecvTimeoutError;
    let keep = Duration::from_secs(15);
    let mut last = std::time::Instant::now();
    // When the host last said something of its replay, which its info ends.
    let mut replaying = Some(last);
    loop {
        if ctx.done() {
            return false;
        }
        // Waits a second at a time, to see the end.
        match c.lines.recv_timeout(Duration::from_secs(1)) {
            Ok(l) => {
                if let Some(at) = &mut replaying {
                    *at = std::time::Instant::now();
                }
                if let Some((t, b)) = wire_event(&l) {
                    if t == "info" {
                        replaying = None;
                    }
                    // write_client ends the initial replay with its info.
                    if t == "info" && !replay.finish(w) {
                        return false;
                    }
                    if !replay.event(w, t, &b) {
                        return false;
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected) => return true,
            Err(RecvTimeoutError::Timeout) => {
                if replaying.is_some_and(|at| at.elapsed() >= HOST_ANSWERS) {
                    return false;
                }
            }
        }
        if last.elapsed() >= keep {
            last = std::time::Instant::now();
            if !sse(w, None) {
                return false;
            }
        }
    }
}

/// A host's line as an app reads it, None for what it has no use for.
pub fn wire_line(l: &[u8]) -> Option<Vec<u8>> {
    wire_event(l).map(|(_, bytes)| bytes)
}

fn wire_event(l: &[u8]) -> Option<(&'static str, Vec<u8>)> {
    use rush_host::lines::Line;
    let (t, e) = match rush_host::decode(l).ok()? {
        Line::Event(ev) => return Some((ev.name()?, event::marshal(&ev).ok()?.into_bytes())),
        Line::Info(i) => ("info", serde_json::to_value(&*i).ok()?),
        Line::Answered(id) => ("answered", json!({ "ID": id })),
        Line::Error(e) => ("error", json!({ "Error": e })),
        Line::Sent(s) => {
            let mut e = json!({
                "Exchange": s.exchange,
                "Text": s.text,
                "Images": if s.images.is_empty() { Value::Null } else { json!(s.images) },
            });
            if s.past {
                e["Past"] = json!(true);
            }
            ("sent", e)
        }
        Line::Stamp(t) => ("stamp", json!({ "At": t })),
        _ => return None,
    };
    Some((t, tagged(t, &e)))
}

/// How many of a transcript's last events a stream starts with, and how
/// many when asked for all of it.
pub const HISTORY_MOST: usize = 600;
pub const FULL_MOST: usize = 50_000;

/// The adapter and session a history read of info runs through: its kind
/// as rush knows it now, with the transcript found for it. None when the
/// kind is one rush doesn't know.
pub(crate) fn history_parts(
    reg: &Registry,
    info: &Info,
) -> Option<(rush_core::adapter::AdapterRef, AgentSession)> {
    let kind = migrated(&info.kind);
    let a = reg.get(kind.as_str())?;
    let mut p = Profile {
        kind: kind.clone(),
        ..Profile::default()
    };
    if let Ok(cfg) = rush_host::read_config(&info.id) {
        p.dir = cfg.account.dir;
    }
    let transcript = reg.find_transcript(kind.as_str(), &p, &info.cwd, &info.session_id);
    Some((
        a,
        AgentSession {
            id: info.session_id.clone(),
            name: info.name.clone(),
            cwd: info.cwd.clone(),
            profile: p,
            transcript,
            ..AgentSession::default()
        },
    ))
}

/// A paging cursor <end>-<at>: two lengths, the second no greater.
fn parse_cursor(c: &str) -> Option<(u64, u64)> {
    let (end, at) = c.trim().split_once('-')?;
    let (end, at) = (end.parse::<u64>().ok()?, at.parse::<u64>().ok()?);
    (at <= end).then_some((end, at))
}

/// ev from a saved transcript as an app is told it. Claude Code's
/// text in your name all comes as put there by it, since a live host says
/// what you sent itself; read back, there's no host to, so what isn't a
/// wrapper of the agent's own is yours, as the terminal has it.
pub(crate) fn as_told(ev: &Event) -> Result<String, event::CodecError> {
    if let Event::Message(m) = ev
        && m.injected
        && m.role == "user"
    {
        let own = |p: &rush_core::event::Part| {
            p.kind == rush_core::event::PartKind::Text
                && (p.text.trim().starts_with("[Request interrupted by user")
                    || rush_convo::injected(&p.text).is_some())
        };
        if !m.parts.iter().any(own) {
            let mut m = m.clone();
            m.injected = false;
            return event::marshal(&Event::Message(m));
        }
    }
    event::marshal(ev)
}

/// The answer of a page: its events as the wire's own {"t":…,"e":…}, the
/// first cut of them skipped, with the next cursor and whether there's
/// more before it.
fn page_json(
    groups: &[(u64, Vec<Event>)],
    cut: usize,
    cursor: &str,
    more: bool,
    slim: bool,
) -> Response {
    let mut b = b"{\"events\":[".to_vec();
    let mut skipped = 0usize;
    let mut first = true;
    for (_, evs) in groups {
        for ev in evs {
            if skipped < cut {
                skipped += 1;
                continue;
            }
            if let Ok(e) = as_told(ev) {
                if !first {
                    b.push(b',');
                }
                first = false;
                let e = e.into_bytes();
                b.extend_from_slice(&if slim {
                    let at = match ev {
                        Event::Message(m) => m.recorded_at,
                        _ => 0,
                    };
                    dated(crate::slim::slim(e), at)
                } else {
                    e
                });
            }
        }
    }
    b.extend_from_slice(format!("],\"more\":{more},\"cursor\":{cursor:?}}}").as_bytes());
    let mut r = Response::new(200, b);
    r.set("Content-Type", "application/json");
    r.set("Cache-Control", "no-store");
    r
}

/// How long a run nothing lists can be quiet and still be at work: one the
/// turn waits on writes nothing while a tool of its own runs.
const RUN_STALE: i64 = 15 * 60_000;

/// How many of a session's latest subagents have their last words read.
const SAID: usize = 60;

/// What a subagent last said (the text of its transcript's last assistant
/// line that has some, kept short), and whether that was its answer: the
/// transcript ends there, with no tool called since. Subagents' transcripts
/// are Claude Code's own sidechain files, which is where these are read
/// from.
fn last_said(path: &str) -> (String, bool) {
    use std::os::unix::fs::FileExt;
    let Ok(f) = std::fs::File::open(path) else {
        return (String::new(), false);
    };
    let size = f.metadata().map_or(0, |m| m.len());
    let from = size.saturating_sub(64 << 10);
    let mut b = vec![0u8; (size - from) as usize];
    if f.read_at(&mut b, from).is_err() {
        return (String::new(), false);
    }
    let start = if from == 0 {
        0
    } else {
        b.iter()
            .position(|&c| c == b'\n')
            .map_or(b.len(), |i| i + 1)
    };
    let mut last = true;
    for line in b[start..].rsplit(|&c| c == b'\n') {
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if v["type"] != "assistant" {
            // Given a tool's result or a message: it has more to do.
            last &= v["type"] != "user";
            continue;
        }
        let parts = v["message"]["content"].as_array();
        for p in parts.into_iter().flatten() {
            if p["type"] == "text"
                && let Some(t) = p["text"].as_str()
                && !t.trim().is_empty()
            {
                return (t.trim().chars().take(200).collect(), last);
            }
        }
        last &= !parts.into_iter().flatten().any(|p| p["type"] == "tool_use");
    }
    (String::new(), false)
}

/// A post to the feed as you (feed_post).
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct FeedPost {
    op: String,
    text: String,
    /// The thread a reply or a resolve names.
    id: String,
    resolve: bool,
}

/// A session's project, as the feed names one: the main checkout its
/// folder is in. "" when its config has gone.
fn session_project(home: &std::path::Path, id: &str) -> String {
    if id.is_empty() || id.contains(['/', '\\', '\0']) || id == "." || id == ".." {
        return String::new();
    }
    let cwd = std::fs::read(home.join("sessions").join(id).join("config.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v["cwd"].as_str().map(String::from))
        .unwrap_or_default();
    if cwd.is_empty() {
        String::new()
    } else {
        rush_room::feed::main_checkout(&cwd)
    }
}

/// Sends what a session's transcript holds from before before (all of it
/// when zero): its last HISTORY_MOST events, or with full the whole
/// transcript up to FULL_MOST. A "cut" says there's more before.
pub fn send_history(
    reg: &Registry,
    info: &Info,
    before: Time,
    full: bool,
    emit: &mut dyn FnMut(Vec<u8>),
) {
    history_events(reg, info, before, full, false, &mut |_, b| emit(b))
}

/// browser says which prompts are yours (as_told).
fn history_events(
    reg: &Registry,
    info: &Info,
    before: Time,
    full: bool,
    browser: bool,
    emit: &mut dyn FnMut(&str, Vec<u8>),
) {
    let Some((a, s)) = history_parts(reg, info) else {
        return;
    };
    const TAIL_BYTES: i64 = 4 << 20;
    let most = if full { FULL_MOST } else { HISTORY_MOST };
    let (evs, mut cut): (Vec<Event>, bool) = if let Some(tb) = a.history_tail_before_reader()
        && !before.is_zero()
        && !full
    {
        match tb.history_tail_before(&s, TAIL_BYTES, before.to_ms()) {
            Ok(x) => x,
            Err(_) => return,
        }
    } else if let Some(tr) = a.tail_reader()
        && before.is_zero()
        && !full
    {
        match tr.history_tail(&s, TAIL_BYTES) {
            Ok(x) => x,
            Err(_) => return,
        }
    } else if let Some(hr) = a.history_reader() {
        // Keeps only the end, a slice at a time.
        let mut keep: VecDeque<Event> = VecDeque::new();
        let mut dropped = false;
        let r = hr.history(
            &s,
            before.to_ms(),
            rush_core::adapter::SLICE,
            &mut |slice| {
                for ev in slice {
                    keep.push_back(ev);
                    if keep.len() > most {
                        keep.pop_front();
                        dropped = true;
                    }
                }
                true
            },
        );
        if r.is_err() {
            return;
        }
        (keep.into_iter().collect(), dropped)
    } else {
        return;
    };
    if evs.is_empty() {
        return;
    }
    let evs = if evs.len() > most {
        cut = true;
        evs[evs.len() - most..].to_vec()
    } else {
        evs
    };
    if cut {
        // A saved count-based transcript can continue directly above
        // this tail. Starting again at zero would repeat id-less lines.
        if before.is_zero() && (a.history_window().is_none() || s.transcript.is_empty()) {
            emit(
                "cut",
                tagged("cut", &json!({"cursor": evs.len().to_string()})),
            );
        } else {
            emit("cut", br#"{"t":"cut"}"#.to_vec());
        }
    }
    let mut told = 0;
    for ev in &evs {
        // When it was said, for what agents told each other to go between.
        if let Event::Message(m) = ev
            && browser
            && m.recorded_at != 0
            && m.recorded_at != told
        {
            told = m.recorded_at;
            let at = json!({ "At": Time::from_ms(told) });
            emit("stamp", tagged("stamp", &at));
        }
        let b = if browser {
            as_told(ev)
        } else {
            event::marshal(ev)
        };
        if let Ok(b) = b {
            emit(ev.name().unwrap_or_default(), b.into_bytes());
        }
    }
}

/// Reads the body as JSON, at most most bytes.
pub(crate) fn read_json<T: for<'de> Deserialize<'de>>(
    r: &Request,
    most: usize,
) -> Result<T, String> {
    if r.body.len() > most {
        return Err("that's too big to send".into());
    }
    serde_json::from_slice(&r.body).map_err(|e| e.to_string())
}

/// The start of s, enough to know it by, for the event log.
fn clip(s: &str) -> String {
    let n = s.chars().count();
    if n > 300 {
        format!("{}…", s.chars().take(300).collect::<String>())
    } else {
        s.to_string()
    }
}

/// v as the JSON answer, a line as Go's encoder writes it.
pub(crate) fn write_json<T: Serialize + ?Sized>(v: &T) -> Response {
    let mut b = serde_json::to_vec(v).unwrap_or_default();
    b.push(b'\n');
    let mut r = Response::new(200, b);
    r.set("Content-Type", "application/json");
    r.set("Cache-Control", "no-store");
    r
}

/// Puts a new sign-in in the keychain: never over one that's there, and
/// nothing but a machine's.
fn keep_sign_in(key: &str, token: &str) -> Response {
    if !crate::config::is_item(key) || rush_state::vault().get(key).is_ok() {
        return fail(400, "that's no new sign-in");
    }
    if rush_state::vault().service().is_none() {
        return fail(503, "there's no keychain here");
    }
    match crate::config::keep_item(key, token) {
        Ok(()) => write_json(&serde_json::json!({ "kept": true })),
        Err(e) => fail(503, &e),
    }
}

/// An error answer.
pub(crate) fn fail(code: u16, msg: &str) -> Response {
    let mut b = serde_json::to_vec(&json!({ "error": msg })).unwrap_or_default();
    b.push(b'\n');
    let mut r = Response::new(code, b);
    r.set("Content-Type", "application/json");
    r
}

/// A plain text answer, as Go's http.Error writes it.
fn text(code: u16, msg: &str) -> Response {
    let mut r = Response::new(code, msg.as_bytes().to_vec());
    r.set("Content-Type", "text/plain; charset=utf-8");
    r.set("X-Content-Type-Options", "nosniff");
    r
}

/// Whether every part of a path is itself: none a step up, or one that
/// what's in front of the other machine would read as another path.
fn plain_path(p: &str) -> bool {
    p.strip_prefix('/').is_some_and(|p| {
        p.split('/').all(|seg| {
            let read = http::unescape_path(seg);
            !matches!(read.as_str(), "" | "." | "..")
                && !read.contains(['/', '\\', '%', '?', '#', ';'])
                && !read.contains(char::is_control)
        })
    })
}
