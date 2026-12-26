//! Signing in to a machine with your own OpenID Connect provider, so by
//! its passkey, in place of a pairing code. Off, and said nowhere, until a
//! machine's remote.json names a provider. Rust-only.
//!
//! serve is the provider's client, and the one that asks it: rush on the
//! other machine only opens the browser. Four steps, each tied to the one
//! before:
//!
//! 1. rush listens on loopback and asks serve to start (`begin`), with the
//!    hash of a secret of its own. serve answers with the provider's page.
//! 2. You sign in there. The provider sends the browser to serve's own
//!    address with a code only serve can use (its own secret's hash went
//!    with the page's address).
//! 3. serve trades it, checks who it is against remote.json's list, and
//!    asks you whether that machine is let in; your click sends the browser
//!    on to rush's loopback with a code of its own (`back`), saying which
//!    machine it's from.
//! 4. rush trades that, with its secret, for a sign-in of its own
//!    (`finish`), the same as a pairing code gets: a device, listed and
//!    ended as any.
//!
//! What that keeps out: a link somebody sends you signs nobody else in, as
//! the code goes to the loopback of whoever's browser it is; another
//! program on this machine that sees the code hasn't rush's secret, and one
//! that begins its own needs your click; somebody taken off the list
//! meanwhile is out; and a machine that passes off another's page as its own is caught at the last
//! step, as the answer says whose it is (`iss`), and serve's address is
//! remote.json's, never the request's.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ring::signature::{self, RsaPublicKeyComponents, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::config::{Peer, rand_bytes};
use crate::ctx::Ctx;
use crate::devices::same;
use crate::http::{Request, Response};

/// remote.json's "oidc": who tells this machine who you are, and who's
/// let in.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Oidc {
    /// The provider's address, as it says it itself.
    pub issuer: String,
    /// What rush is called there: a public client, so there's no secret.
    #[serde(rename = "clientId")]
    pub client_id: String,
    /// This machine's own address, where the provider sends the browser
    /// back. It's said here, never taken from a request.
    pub at: String,
    /// Who's let in: an email the provider has checked, or its id for them
    /// (written sub:… when that has an @ in it).
    #[serde(deserialize_with = "rush_core::wire::nullvec::deserialize")]
    pub allow: Vec<String>,
}

impl Oidc {
    /// Whether there's enough of it to ask the provider. With nobody let
    /// in yet it's on, and says to who tries how to be.
    pub fn on(&self) -> bool {
        !self.issuer.is_empty() && !self.client_id.is_empty() && !self.at.is_empty()
    }

    /// Whether an entry of the list is for these: an email only ever for an
    /// email, so somebody whose id reads as yours isn't you.
    fn lets_in(&self, sub: &str, mail: Option<&str>) -> bool {
        self.allow.iter().any(|a| match a.strip_prefix("sub:") {
            Some(id) => id == sub,
            None if a.contains('@') => mail.is_some_and(|m| a.eq_ignore_ascii_case(m)),
            None => a == sub,
        })
    }

    /// Takes who off the list, however its email is written; whether it was
    /// there.
    pub fn deny(&mut self, who: &str) -> bool {
        let n = self.allow.len();
        self.allow
            .retain(|a| a != who && !(a.contains('@') && a.eq_ignore_ascii_case(who)));
        self.allow.len() < n
    }

    /// The address to give the provider.
    pub fn callback(&self) -> String {
        format!("{}/api/oidc/callback", self.at.trim_end_matches('/'))
    }
}

/// How long you have to sign in, and rush to take what came of it.
const LASTS: Duration = Duration::from_secs(10 * 60);

/// The most sign-ins under way: anyone can start one.
const MOST: usize = 256;

/// The most requests that have the provider asked at once: each holds a
/// connection of serve's while it waits.
const ASKING_MOST: usize = 8;

/// How long the provider has to answer, and how long what it said of
/// itself is good for.
const WAIT: Duration = Duration::from_secs(10);
const PROVIDER_FOR: Duration = Duration::from_secs(3600);
const FAILED_FOR: Duration = Duration::from_secs(10);

/// What a rush asks to start with.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Start {
    /// Its loopback address.
    pub back: String,
    pub state: String,
    /// The hash of its secret (S256).
    pub challenge: String,
    /// What the machine it's on is called.
    pub name: String,
}

/// serve's answer: the page to open, and the address it goes by.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Started {
    pub url: String,
    pub at: String,
}

/// One sign-in under way.
struct Going {
    since: Instant,
    /// The provider and who's let in as it began: another by its end, and
    /// it's over.
    by: Oidc,
    state: String,
    nonce: String,
    verifier: String,
    app: Start,
    /// Once you've signed in: the hash of the code rush was sent.
    done: Option<String>,
}

/// The provider as it describes itself.
#[derive(Clone, Default)]
struct Provider {
    page: String,
    token: String,
    jwks: String,
    keys: Vec<Jwk>,
}

/// What came of asking an issuer to describe itself, and when.
type Described = (Instant, String, Result<Provider, String>);

/// The sign-ins under way on this machine.
#[derive(Default)]
pub struct SignIns {
    going: Mutex<Vec<Going>>,
    provider: Mutex<Option<Described>>,
    asking: AtomicUsize,
}

/// One request that has the provider asked, counted while it does.
struct Asking<'a>(&'a AtomicUsize);

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn secret() -> String {
    B64.encode(rand_bytes(32))
}

fn s256(s: &str) -> String {
    B64.encode(Sha256::digest(s.as_bytes()))
}

fn enc(s: &str) -> String {
    s.bytes().fold(String::new(), |mut o, b| {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
        o
    })
}

/// url with more of a query.
fn with(url: &str, q: &[(&str, &str)]) -> String {
    let mut out = url.to_string();
    for (k, v) in q {
        out.push(if out.contains('?') { '&' } else { '?' });
        out.push_str(&format!("{k}={}", enc(v)));
    }
    out
}

/// Whether back is a rush's own loopback: nowhere else is ever sent a
/// code.
fn is_loopback(back: &str) -> bool {
    back.strip_prefix("http://127.0.0.1:")
        .and_then(|r| r.strip_suffix('/'))
        .is_some_and(|p| !p.starts_with('0') && p.parse::<u16>().is_ok())
}

/// One plain word a request may carry: base64url, of a sane length.
fn is_word(s: &str) -> bool {
    (20..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

impl SignIns {
    /// Step 1: the provider's page for this sign-in.
    pub fn begin(&self, c: &Oidc, app: Start) -> Result<Started, String> {
        if !is_loopback(&app.back) || !is_word(&app.state) || !is_word(&app.challenge) {
            return Err("that isn't a sign-in rush asks for".into());
        }
        let _one = self.asking()?;
        let p = self.provider(c, false)?;
        let g = Going {
            since: Instant::now(),
            by: c.clone(),
            state: secret(),
            nonce: secret(),
            verifier: secret(),
            app,
            done: None,
        };
        let url = with(
            &p.page,
            &[
                ("response_type", "code"),
                ("client_id", &c.client_id),
                ("redirect_uri", &c.callback()),
                ("scope", "openid email"),
                ("state", &g.state),
                ("nonce", &g.nonce),
                ("code_challenge", &s256(&g.verifier)),
                ("code_challenge_method", "S256"),
                // Asks for the passkey now, where the provider goes by it;
                // what lets a machine in is the click on serve's own page.
                ("prompt", "login"),
            ],
        );
        let mut all = self.lock();
        if all.len() >= MOST {
            // Never one somebody has signed in for: a stranger can start as
            // many as they like, and end none.
            let i = all.iter().position(|g| g.done.is_none());
            all.remove(i.ok_or("too many are signing in: try again in a minute")?);
        }
        all.push(g);
        Ok(Started {
            url,
            at: c.at.trim_end_matches('/').into(),
        })
    }

    fn asking(&self) -> Result<Asking<'_>, String> {
        let one = self.asking.fetch_add(1, Ordering::Relaxed);
        let me = Asking(&self.asking);
        if one >= ASKING_MOST {
            return Err("too many are signing in: try again in a moment".into());
        }
        Ok(me)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Going>> {
        let mut g = self.going.lock().unwrap_or_else(|e| e.into_inner());
        g.retain(|g| g.since.elapsed() < LASTS);
        g
    }

    /// Step 3: the browser is back from the provider; the page that asks
    /// whether the machine that began this is let in.
    pub fn back(&self, c: &Oidc, r: &Request) -> Result<Response, String> {
        let _one = self.asking()?;
        let state = r.query_get("state").unwrap_or_default();
        // Taken out while the provider is asked: its code is used once.
        let mut g = {
            let mut all = self.lock();
            let i = all
                .iter()
                .position(|g| g.done.is_none() && same(g.state.as_bytes(), state.as_bytes()))
                .ok_or("that sign-in ran out, or was used: start again in rush")?;
            all.remove(i)
        };
        if g.by != *c {
            return Err("this machine's sign-in was changed meanwhile: start again in rush".into());
        }
        if r.query_get("error").is_some() {
            return Err("the sign-in was turned down: start again in rush".into());
        }
        let code = r
            .query_get("code")
            .filter(|c| !c.is_empty() && c.len() < 4096)
            .ok_or("your provider sent no code back")?;
        let id = self.trade(c, &code, &g.verifier)?;
        self.check(c, &id, &g.nonce)?;
        let ours = secret();
        g.since = Instant::now();
        g.done = Some(s256(&ours));
        let to = with(
            &g.app.back,
            &[
                ("code", &ours),
                ("state", &g.app.state),
                ("iss", c.at.trim_end_matches('/')),
            ],
        );
        let page = onward(&g.app.name, &to);
        self.lock().push(g);
        Ok(page)
    }

    /// Step 4: whether this is the rush that began it: it has both the code
    /// and its secret. With the secret wrong, the code is done with.
    pub fn finish(&self, c: &Oidc, code: &str, verifier: &str) -> bool {
        let h = s256(code);
        let mut all = self.lock();
        let Some(i) = all.iter().position(|g| {
            g.done
                .as_ref()
                .is_some_and(|c| same(c.as_bytes(), h.as_bytes()))
        }) else {
            return false;
        };
        let g = all.remove(i);
        // Somebody taken off the list meanwhile isn't let in by it.
        g.by == *c && same(s256(verifier).as_bytes(), g.app.challenge.as_bytes())
    }

    /// The provider's page, where it trades codes, and its keys.
    fn provider(&self, c: &Oidc, again: bool) -> Result<Provider, String> {
        let mut have = self.provider.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, issuer, p)) = have.as_ref()
            && *issuer == c.issuer
        {
            // Asked again for a new key, but not by whoever likes; and one
            // that's down isn't waited for by each who asks.
            let good = match (p, again) {
                (Err(_), _) => FAILED_FOR,
                (Ok(_), true) => Duration::from_secs(60),
                (Ok(_), false) => PROVIDER_FOR,
            };
            if at.elapsed() < good {
                return p.clone();
            }
        }
        let p = describe(&c.issuer);
        *have = Some((Instant::now(), c.issuer.clone(), p.clone()));
        p
    }

    /// The ID token for the provider's code.
    fn trade(&self, c: &Oidc, code: &str, verifier: &str) -> Result<String, String> {
        let p = self.provider(c, false)?;
        let form = with(
            "",
            &[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", &c.callback()),
                ("client_id", &c.client_id),
                ("code_verifier", verifier),
            ],
        );
        let v = ask(&p.token, Some(form.trim_start_matches('?')))
            .map_err(|e| format!("your provider didn't take its own code back: {e}"))?;
        v["id_token"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| "your provider didn't say who you are".into())
    }

    /// Whether an ID token is the provider's, for this machine, for this
    /// sign-in, and of somebody remote.json lets in.
    fn check(&self, c: &Oidc, token: &str, nonce: &str) -> Result<(), String> {
        let p = self.provider(c, false)?;
        let claims = match verified(token, &p.keys) {
            Some(v) => v,
            // Its keys change now and then.
            None => verified(token, &self.provider(c, true)?.keys)
                .ok_or("your provider's answer isn't signed by it")?,
        };
        who(c, &claims, nonce, rush_core::time::now() / 1000)
    }
}

/// Asks url for JSON, or posts form to it: over https (or to this machine
/// itself), and nowhere it points to.
fn ask(url: &str, form: Option<&str>) -> Result<Value, String> {
    let agent: ureq::Agent = crate::client::agent_for(&Peer {
        url: url.into(),
        ..Peer::default()
    })?
    .timeout_global(Some(WAIT))
    .build()
    .into();
    let r = match form {
        None => agent.get(url).header("Accept", "application/json").call(),
        Some(f) => agent
            .post(url)
            .header("Accept", "application/json")
            .header("Content-Type", "application/x-www-form-urlencoded")
            .send(f),
    };
    let mut r = r.map_err(|e| format!("{e}"))?;
    let status = r.status().as_u16();
    let b = r
        .body_mut()
        .with_config()
        .limit(1 << 20)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    if status != 200 {
        return Err(format!(
            "it answered {}",
            crate::client::status_line(status)
        ));
    }
    serde_json::from_slice(&b).map_err(|_| "it didn't answer with JSON".into())
}

/// What issuer says of itself.
fn describe(issuer: &str) -> Result<Provider, String> {
    let at = format!(
        "{}/.well-known/openid-configuration",
        issuer.trim_end_matches('/')
    );
    let v = ask(&at, None).map_err(|e| format!("couldn't ask your provider at {issuer}: {e}"))?;
    let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    if s("issuer") != issuer {
        return Err(format!(
            "that provider calls itself {:?}, not {issuer:?}: use its own words",
            s("issuer")
        ));
    }
    let mut p = Provider {
        page: s("authorization_endpoint"),
        token: s("token_endpoint"),
        jwks: s("jwks_uri"),
        keys: Vec::new(),
    };
    for u in [&p.page, &p.token, &p.jwks] {
        if crate::client::unsafe_url(u).is_some() {
            return Err("your provider's own pages aren't all https".into());
        }
    }
    let keys =
        ask(&p.jwks, None).map_err(|e| format!("couldn't read your provider's keys: {e}"))?;
    p.keys = keys["keys"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|k| serde_json::from_value(k.clone()).ok())
        .filter(usable)
        .collect();
    Ok(p)
}

/// Whether issuer is a provider rush can use, for setting it up.
pub fn try_provider(issuer: &str) -> Result<(), String> {
    describe(issuer).and_then(|p| {
        if p.keys.is_empty() {
            Err(
                "that provider signs in no way rush knows: it takes RS256, PS256, ES256 and EdDSA"
                    .into(),
            )
        } else {
            Ok(())
        }
    })
}

/// One of the provider's public keys.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Jwk {
    kty: String,
    kid: String,
    #[serde(rename = "use")]
    used: String,
    crv: String,
    n: String,
    e: String,
    x: String,
    y: String,
}

/// A token's claims, if one of keys signed it. The way it's signed is one
/// of these and fits the key: never "none", nor a shared secret.
fn verified(token: &str, keys: &[Jwk]) -> Option<Value> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Head {
        alg: String,
        kid: String,
    }
    let mut parts = token.split('.');
    let (h, c, s) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let signed = &token.as_bytes()[..h.len() + 1 + c.len()];
    let head: Head = serde_json::from_slice(&B64.decode(h).ok()?).ok()?;
    let sig = B64.decode(s).ok()?;
    let ok = keys
        .iter()
        .filter(|k| usable(k))
        .filter(|k| head.kid.is_empty() || k.kid.is_empty() || k.kid == head.kid)
        .any(|k| fits(k, &head.alg, signed, &sig).is_some());
    if !ok {
        return None;
    }
    serde_json::from_slice(&B64.decode(c).ok()?).ok()
}

/// Whether k is a key `fits` could check with.
fn usable(k: &Jwk) -> bool {
    matches!(k.used.as_str(), "" | "sig")
        && matches!(
            (k.kty.as_str(), k.crv.as_str()),
            ("RSA", _) | ("EC", "P-256") | ("OKP", "Ed25519")
        )
}

fn fits(k: &Jwk, alg: &str, signed: &[u8], sig: &[u8]) -> Option<()> {
    let b = |s: &str| B64.decode(s.trim_end_matches('=')).ok();
    match (alg, k.kty.as_str(), k.crv.as_str()) {
        ("RS256" | "PS256", "RSA", _) => {
            let key = RsaPublicKeyComponents {
                n: b(&k.n)?,
                e: b(&k.e)?,
            };
            let how = if alg == "RS256" {
                &signature::RSA_PKCS1_2048_8192_SHA256
            } else {
                &signature::RSA_PSS_2048_8192_SHA256
            };
            key.verify(how, signed, sig).ok()
        }
        ("ES256", "EC", "P-256") => {
            let mut p = vec![4];
            p.extend(b(&k.x)?);
            p.extend(b(&k.y)?);
            UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, p)
                .verify(signed, sig)
                .ok()
        }
        ("EdDSA", "OKP", "Ed25519") => UnparsedPublicKey::new(&signature::ED25519, b(&k.x)?)
            .verify(signed, sig)
            .ok(),
        _ => None,
    }
}

/// Whether the claims are the provider's word to this machine about this
/// sign-in, now, and of one of those let in.
fn who(c: &Oidc, v: &Value, nonce: &str, now: i64) -> Result<(), String> {
    let s = |k: &str| v[k].as_str().unwrap_or_default();
    let refused = |why: &str| Err(format!("your provider's answer {why}"));
    if s("iss") != c.issuer {
        return refused("is another provider's");
    }
    let ours = match &v["aud"] {
        Value::String(a) => a == &c.client_id,
        // For several, it must say it was made for this one.
        Value::Array(l) => {
            l.iter().any(|a| a == c.client_id.as_str()) && (l.len() == 1 || s("azp") == c.client_id)
        }
        _ => false,
    };
    if !ours || (!s("azp").is_empty() && s("azp") != c.client_id) {
        return refused("is for something else than rush");
    }
    if !same(s("nonce").as_bytes(), nonce.as_bytes()) || nonce.is_empty() {
        return refused("is for another sign-in");
    }
    // A minute for clocks that differ.
    let at = |k: &str| v[k].as_f64().map(|n| n as i64);
    if at("exp").is_none_or(|t| t + 60 <= now)
        || at("iat").is_none_or(|t| t - 60 > now)
        || at("nbf").is_some_and(|t| t - 60 > now)
    {
        return refused("has run out: is this machine's clock right?");
    }
    let (sub, mail) = (s("sub"), s("email"));
    if sub.is_empty() {
        return refused("doesn't say who you are");
    }
    let checked = v["email_verified"] == true || v["email_verified"] == "true";
    let mail = Some(mail).filter(|m| checked && !m.is_empty());
    if !c.lets_in(sub, mail) {
        // As it would be written to let them in.
        let said = match mail {
            Some(m) if m.contains('@') => m.to_string(),
            _ if sub.contains('@') || sub.starts_with("sub:") => format!("sub:{sub}"),
            _ => sub.to_string(),
        };
        return Err(format!(
            "{said} isn't let in to {} yet. If that's you, run this there: rush remote oidc allow {said}",
            c.at.split("://").nth(1).unwrap_or(&c.at)
        ));
    }
    Ok(())
}

/// A sign-in rush has under way at a machine, waiting on your browser.
pub struct Asked {
    ln: TcpListener,
    state: String,
    verifier: String,
    /// The provider's page, to open.
    pub page: String,
    at: String,
}

/// What came of it: what's traded there for a sign-in, by the machine
/// that's to be called name.
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Got {
    pub code: String,
    pub verifier: String,
    pub name: String,
}

/// The page that sends you on to rush, once you say so: another program on
/// your machine could have begun this in your browser, where you're signed
/// in already, and it's your click that lets the machine in.
fn onward(name: &str, to: &str) -> Response {
    let to = to.replace('&', "&amp;");
    let name = match crate::server::device_word(name) {
        n if n.is_empty() => "Another machine".into(),
        n => n,
    };
    let mut r = Response::new(
        200,
        format!(
            "<!doctype html><html lang=en><meta charset=utf-8><meta name=viewport content=\"width=device-width\"><title>rush</title><h1>Let {name} in?</h1><p>It asks to start and run agents on this machine as you, until you unpair it.<p><a href=\"{to}\">Let it in</a><p>If you didn't just ask for this in rush, close this page.</html>"
        ),
    );
    r.set("Content-Type", "text/html; charset=utf-8");
    r.set("Cache-Control", "no-store");
    r
}

/// Whether the machine at url signs you in with a provider of yours. It's
/// asked before you've signed in to anything, and says no more.
pub fn has(url: &str) -> bool {
    ask(&format!("{url}/api/oidc"), None).is_ok_and(|v| v["on"] == true)
}

/// Asks the machine at url to sign you in with your provider; None when it
/// has none, so a pairing code is what it takes.
pub fn start(url: &str) -> Result<Option<Asked>, String> {
    let ln = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let port = ln.local_addr().map_err(|e| e.to_string())?.port();
    let (state, verifier) = (secret(), secret());
    let agent: ureq::Agent = crate::client::agent_for(&Peer {
        url: url.into(),
        ..Peer::default()
    })?
    .timeout_global(Some(WAIT * 2))
    .build()
    .into();
    let body = serde_json::to_vec(&Start {
        back: format!("http://127.0.0.1:{port}/"),
        state: state.clone(),
        challenge: s256(&verifier),
        name: crate::connect::here(),
    })
    .unwrap_or_default();
    let mut r = agent
        .post(&format!("{url}/api/oidc/start"))
        .header("Content-Type", "application/json")
        .send(&body[..])
        .map_err(|e| format!("couldn't reach it: {e}"))?;
    let status = r.status().as_u16();
    let raw = r
        .body_mut()
        .with_config()
        .limit(1 << 20)
        .read_to_vec()
        .unwrap_or_default();
    match status {
        200 => {}
        // One from before this, or with no provider.
        401 | 404 | 405 => return Ok(None),
        s => {
            let e: crate::server::ErrorBody = serde_json::from_slice(&raw).unwrap_or_default();
            return Err(crate::config::or(&e.error, &crate::client::status_line(s)));
        }
    }
    let s: Started = serde_json::from_slice(&raw)
        .map_err(|_| "something answers there, but it isn't rush".to_string())?;
    // The page is opened in your browser, so it's a page.
    if crate::client::unsafe_url(&s.url).is_some() || s.url.contains(char::is_whitespace) {
        return Err("it gave no page to sign in on".into());
    }
    if rush_providers::apis::origin(&s.at) != rush_providers::apis::origin(url) {
        return Err(format!("it goes by {}: connect to that", s.at));
    }
    Ok(Some(Asked {
        ln,
        state,
        verifier,
        page: s.url,
        at: s.at,
    }))
}

impl Asked {
    /// The site you sign in on.
    pub fn site(&self) -> String {
        crate::server::url_host(&self.page).unwrap_or_default()
    }

    /// Waits for your browser to come back, until ctx ends or time's up.
    pub fn wait(self, ctx: &Ctx) -> Result<Got, String> {
        self.ln.set_nonblocking(true).map_err(|e| e.to_string())?;
        let end = Instant::now() + LASTS;
        while Instant::now() < end {
            match self.ln.accept() {
                Ok((s, _)) => {
                    if let Some(r) = self.answer(s) {
                        return r;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if !ctx.sleep(Duration::from_millis(150)) {
                        return Err("stopped".into());
                    }
                }
                Err(e) => return Err(e.to_string()),
            }
        }
        Err("nobody signed in: try again".into())
    }

    /// One request to the loopback: None for any that isn't this sign-in's,
    /// a favicon's or another program's.
    fn answer(&self, mut s: TcpStream) -> Option<Result<Got, String>> {
        let _ = s.set_nonblocking(false);
        let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
        let mut b = [0u8; 8192];
        let mut n = 0;
        while n < b.len() && !b[..n].contains(&b'\n') {
            match s.read(&mut b[n..]) {
                Ok(0) | Err(_) => break,
                Ok(k) => n += k,
            }
        }
        let line = String::from_utf8_lossy(&b[..n]);
        let mut w = line.lines().next().unwrap_or_default().split(' ');
        let r = match (w.next(), w.next()) {
            (Some("GET"), Some(t)) => Request::new("GET", t),
            _ => return None,
        };
        let q = |k: &str| r.query_get(k).unwrap_or_default();
        if r.path != "/" || !same(q("state").as_bytes(), self.state.as_bytes()) {
            say(&mut s, "404 Not Found", "Nothing here.");
            return None;
        }
        // Whose answer it is: a machine that showed you another's page
        // would be handed that machine's code.
        if q("iss") != self.at {
            say(
                &mut s,
                "400 Bad Request",
                "That sign-in was for another machine, so rush didn't take it.",
            );
            return Some(Err(format!(
                "that sign-in was for {:?}, not {}: don't connect to it",
                q("iss"),
                self.at
            )));
        }
        say(
            &mut s,
            "200 OK",
            "You're signed in. Close this and go back to rush.",
        );
        Some(Ok(Got {
            code: q("code"),
            verifier: self.verifier.clone(),
            name: String::new(),
        }))
    }
}

/// Answers the browser on loopback with a line of plain text.
fn say(s: &mut TcpStream, status: &str, text: &str) {
    let _ = write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
}

#[cfg(test)]
#[path = "tests_oidc.rs"]
mod tests;
