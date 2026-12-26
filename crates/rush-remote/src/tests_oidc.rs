//! A made-up provider on loopback, and what a sign-in by it lets in and
//! what it keeps out.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use serde_json::json;

use super::*;
use crate::config::{Config, update_config};
use crate::http::Response;
use crate::server::{Server, write_json};
use crate::testutil::home;

const CLIENT: &str = "rush";

/// A provider that signs whoever asks in, and says of them what claims has.
struct Fake {
    url: String,
    claims: Arc<Mutex<Value>>,
    stop: Ctx,
}

fn on_loopback(h: crate::http::Handler) -> (String, Ctx) {
    let ln = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", ln.local_addr().unwrap());
    let ctx = Ctx::new();
    let c = ctx.clone();
    std::thread::spawn(move || crate::http::serve(&c, ln, h));
    (url, ctx)
}

fn ec() -> EcdsaKeyPair {
    let r = ring::rand::SystemRandom::new();
    let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &r).unwrap();
    EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, doc.as_ref(), &r).unwrap()
}

fn jwk(k: &EcdsaKeyPair) -> Value {
    let p = k.public_key().as_ref();
    json!({ "kty": "EC", "crv": "P-256", "kid": "one", "use": "sig",
        "x": B64.encode(&p[1..33]), "y": B64.encode(&p[33..65]) })
}

fn token(k: &EcdsaKeyPair, head: &Value, claims: &Value) -> String {
    let b = |v: &Value| B64.encode(serde_json::to_vec(v).unwrap());
    let signed = format!("{}.{}", b(head), b(claims));
    let sig = k
        .sign(&ring::rand::SystemRandom::new(), signed.as_bytes())
        .unwrap();
    format!("{signed}.{}", B64.encode(sig.as_ref()))
}

fn now() -> i64 {
    rush_core::time::now() / 1000
}

fn provider() -> Fake {
    let k = ec();
    let claims: Arc<Mutex<Value>> = Arc::new(Mutex::new(json!({
        "sub": "u1", "email": "Me@home.test", "email_verified": true,
    })));
    let at: Arc<Mutex<String>> = Arc::default();
    // What each code was given for: its nonce and its secret's hash.
    let codes: Arc<Mutex<HashMap<String, (String, String)>>> = Arc::default();
    let (c, me) = (claims.clone(), at.clone());
    let (url, stop) = on_loopback(Arc::new(move |r: &Request| {
        let u = me.lock().unwrap().clone();
        match r.path.as_str() {
            "/.well-known/openid-configuration" => write_json(&json!({
                "issuer": u,
                "authorization_endpoint": format!("{u}/page"),
                "token_endpoint": format!("{u}/token"),
                "jwks_uri": format!("{u}/keys"),
            })),
            "/keys" => write_json(&json!({ "keys": [jwk(&k)] })),
            "/page" => {
                let q = |n: &str| r.query_get(n).unwrap();
                assert_eq!(q("client_id"), CLIENT);
                assert_eq!(q("code_challenge_method"), "S256");
                let code = secret();
                codes
                    .lock()
                    .unwrap()
                    .insert(code.clone(), (q("nonce"), q("code_challenge")));
                let to = with(
                    &q("redirect_uri"),
                    &[("code", &code), ("state", &q("state"))],
                );
                Response::new(200, to)
            }
            "/token" => {
                let form = Request::new("GET", &format!("/?{}", String::from_utf8_lossy(&r.body)));
                let q = |n: &str| form.query_get(n).unwrap();
                let Some((nonce, hash)) = codes.lock().unwrap().remove(&q("code")) else {
                    return Response::new(400, "{}");
                };
                if s256(&q("code_verifier")) != hash {
                    return Response::new(400, "{}");
                }
                let mut v = json!({ "iss": u, "aud": CLIENT, "nonce": nonce,
                    "iat": now(), "exp": now() + 300 });
                for (n, x) in c.lock().unwrap().as_object().unwrap() {
                    v[n] = x.clone();
                }
                write_json(&json!({ "id_token":
                    token(&k, &json!({ "alg": "ES256", "kid": "one" }), &v) }))
            }
            _ => Response::new(404, ""),
        }
    }));
    at.lock().unwrap().clone_from(&url);
    Fake { url, claims, stop }
}

/// A serve that asks p, letting in allow.
fn machine(p: &Fake, allow: &[&str]) -> (String, Arc<Server>, Ctx) {
    let mut s = Server::new(
        Config {
            name: "box".into(),
            ..Config::default()
        },
        "a".repeat(64),
        rush_core::adapter::Registry::new(),
    );
    s.bad_guess = Duration::ZERO;
    let s = Arc::new(s);
    let (url, stop) = on_loopback(s.handler());
    set(&url, p, allow);
    (url, s, stop)
}

fn set(at: &str, p: &Fake, allow: &[&str]) {
    let o = Oidc {
        issuer: p.url.clone(),
        client_id: CLIENT.into(),
        at: at.into(),
        allow: allow.iter().map(|s| s.to_string()).collect(),
    };
    update_config(|c| c.oidc = Some(o)).unwrap();
}

/// GET url as a browser would: its status and its page.
fn browse(url: &str) -> (u16, String) {
    let a: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .proxy(None)
        .build()
        .into();
    let mut r = a.get(url).call().unwrap();
    let s = r.status().as_u16();
    (s, r.body_mut().read_to_string().unwrap())
}

/// You, in your browser: the provider's page, then serve's. Where serve
/// sends you on to, or what it said.
fn sign_in_at(page: &str) -> Result<String, String> {
    let (_, back) = browse(page);
    let (status, said) = browse(&back);
    if status != 200 {
        return Err(said);
    }
    let to = said.split("href=\"").nth(1).unwrap();
    Ok(to.split('"').next().unwrap().replace("&amp;", "&"))
}

/// The whole way round: your provider's word, and this rush is signed in
/// there as a device of its own, as by a code.
#[test]
fn your_provider_signs_you_in() {
    let _h = home();
    let p = provider();
    let (url, s, stop) = machine(&p, &["me@home.test"]);
    assert!(has(&url));
    let asked = start(&url).unwrap().unwrap();
    assert!(asked.page.starts_with(&p.url), "{}", asked.page);
    let page = asked.page.clone();
    let you = std::thread::spawn(move || {
        let on = sign_in_at(&page).unwrap();
        // Another program's guess at it is no answer.
        let port = on.split("/?").next().unwrap().to_string();
        assert_eq!(browse(&format!("{port}/?code=x&state=y")).0, 404);
        assert_eq!(browse(&on).0, 200);
        on
    });
    let got = asked.wait(&Ctx::new()).unwrap();
    let on = you.join().unwrap();
    assert!(!on.contains(&got.verifier), "the browser never has it");
    let again = got.clone();
    let (name, _) = crate::connect::connect_signed(&url, got).unwrap();
    let peer = crate::config::load_raw().unwrap().peers[0].clone();
    assert!(peer.paired && peer.name == name);
    assert_eq!(crate::client::peer_sessions(&peer).unwrap().len(), 0);
    assert_eq!(s.devs.all().len(), 1);
    // Its code works once.
    assert!(crate::connect::connect_signed(&url, again).is_err());
    assert_eq!(s.devs.all().len(), 1);
    stop.cancel();
    p.stop.cancel();
}

/// With no provider set there's nothing of it, and pairing is as it was.
#[test]
fn without_a_provider_there_is_nothing() {
    let _h = home();
    let p = provider();
    let (url, _s, stop) = machine(&p, &[]);
    update_config(|c| c.oidc = None).unwrap();
    assert!(!has(&url));
    assert!(start(&url).unwrap().is_none());
    assert_eq!(browse(&format!("{url}/api/oidc/callback?state=x")).0, 404);
    stop.cancel();
    p.stop.cancel();
}

/// Who isn't on the list isn't let in, and is told what would.
#[test]
fn only_those_named_are_let_in() {
    let _h = home();
    let p = provider();
    let (url, s, stop) = machine(&p, &[]);
    for (allow, claims, ok) in [
        (&[][..], json!({ "sub": "u1" }), false),
        (&["u1"], json!({ "sub": "u1" }), true),
        (&["u1"], json!({ "sub": "u2" }), false),
        (
            &["me@home.test"],
            json!({ "sub": "u2", "email": "me@home.test", "email_verified": false }),
            false,
        ),
        (
            &["me@home.test"],
            json!({ "sub": "u2", "email": "me@home.test" }),
            false,
        ),
        (
            &["me@home.test"],
            json!({ "sub": "x", "email": "you@home.test", "email_verified": true }),
            false,
        ),
        // Somebody whose id there reads as your address.
        (
            &["me@home.test"],
            json!({ "sub": "me@home.test", "email": "you@home.test", "email_verified": true }),
            false,
        ),
        (
            &["sub:me@home.test"],
            json!({ "sub": "me@home.test" }),
            true,
        ),
    ] {
        set(&url, &p, allow);
        *p.claims.lock().unwrap() = claims.clone();
        let asked = start(&url).unwrap().unwrap();
        let r = sign_in_at(&asked.page);
        assert_eq!(r.is_ok(), ok, "{allow:?} {claims} {r:?}");
        if let Err(e) = r {
            assert!(e.contains("rush remote oidc allow"), "{e}");
        }
    }
    assert!(s.devs.all().is_empty(), "a page seen isn't a sign-in");
    stop.cancel();
    p.stop.cancel();
}

/// A code without the secret that began it signs nobody in, and is spent;
/// a provider's answer is used once.
#[test]
fn a_code_seen_is_no_use() {
    let _h = home();
    let p = provider();
    let (url, s, stop) = machine(&p, &["u1"]);
    let asked = start(&url).unwrap().unwrap();
    let (_, back) = browse(&asked.page);
    let (status, _) = browse(&back);
    assert_eq!(status, 200);
    assert_eq!(browse(&back).0, 403, "the same answer again");
    let asked = start(&url).unwrap().unwrap();
    let on = sign_in_at(&asked.page).unwrap();
    let code = Request::new(
        "GET",
        on.split_once("//")
            .unwrap()
            .1
            .split_once('/')
            .map(|(_, p)| format!("/{p}"))
            .unwrap()
            .as_str(),
    )
    .query_get("code")
    .unwrap();
    let mut got = Got {
        code,
        verifier: secret(),
        name: String::new(),
    };
    assert!(crate::connect::connect_signed(&url, got.clone()).is_err());
    got.verifier.clone_from(&asked.verifier);
    assert!(crate::connect::connect_signed(&url, got).is_err());
    assert!(s.devs.all().is_empty());
    stop.cancel();
    p.stop.cancel();
}

/// Taken off the list, or the provider changed, between the page and the
/// code: it's no use, and nor is one begun before.
#[test]
fn a_change_meanwhile_ends_what_is_under_way() {
    let _h = home();
    let p = provider();
    let (url, s, stop) = machine(&p, &["u1"]);
    let grant = |a: &Asked| {
        let on = sign_in_at(&a.page).unwrap();
        let q = on.split_once("/?").unwrap().1;
        Got {
            code: Request::new("GET", &format!("/?{q}"))
                .query_get("code")
                .unwrap(),
            verifier: a.verifier.clone(),
            name: String::new(),
        }
    };
    let (one, two) = (start(&url).unwrap().unwrap(), start(&url).unwrap().unwrap());
    let got = grant(&one);
    set(&url, &p, &["u2"]);
    assert!(crate::connect::connect_signed(&url, got).is_err());
    assert!(sign_in_at(&two.page).unwrap_err().contains("changed"));
    assert!(s.devs.all().is_empty());
    stop.cancel();
    p.stop.cancel();
}

/// It's you who lets the machine in, on a page that says which it is; a
/// name can't write any of the page. Strangers starting many don't end
/// yours, and only so many have the provider asked at once.
#[test]
fn letting_in_is_your_click() {
    let _h = home();
    let page = onward("<b>x</b>\"mac", "http://127.0.0.1:1/?code=c&state=s");
    let b = String::from_utf8(page.bytes().to_vec()).unwrap();
    assert!(
        b.contains("Let bxbmac in?") && !b.contains("refresh"),
        "{b}"
    );
    assert!(b.contains("?code=c&amp;state=s\""), "{b}");
    let p = provider();
    let (_url, _s, stop) = machine(&p, &["u1"]);
    let c = crate::config::current().oidc.unwrap();
    let app = || Start {
        back: "http://127.0.0.1:5000/".into(),
        state: secret(),
        challenge: s256("v"),
        name: String::new(),
    };
    let s = SignIns::default();
    s.begin(&c, app()).unwrap();
    s.lock()[0].done = Some(s256("mine"));
    for _ in 0..MOST + 5 {
        s.begin(&c, app()).unwrap();
    }
    assert_eq!(s.lock().len(), MOST);
    assert!(s.finish(&c, "mine", "v"));
    let held: Vec<_> = (0..ASKING_MOST).map(|_| s.asking().unwrap()).collect();
    assert!(s.begin(&c, app()).is_err());
    drop(held);
    assert!(s.begin(&c, app()).is_ok());
    stop.cancel();
    p.stop.cancel();
}

/// However an email is written, denying it denies it.
#[test]
fn deny_is_as_wide_as_allow() {
    let mut o = Oidc {
        allow: vec!["Me@Home.test".into(), "u1".into()],
        ..Oidc::default()
    };
    assert!(!o.deny("you@home.test"));
    assert!(!o.deny("U1"), "an id is exact");
    assert!(o.deny("me@home.test") && o.deny("u1"));
    assert!(o.allow.is_empty());
}

/// A machine that shows you another's sign-in as its own gets nothing: it
/// has to say it's that one, or the answer does.
#[test]
fn one_machine_cannot_sign_in_as_you_to_another() {
    let _h = home();
    let p = provider();
    let (good, s, stop) = machine(&p, &["u1"]);
    let real = good.clone();
    // It passes the request on, and puts its own address on the answer.
    let me: Arc<Mutex<String>> = Arc::default();
    let as_me = me.clone();
    let (bad, stop2) = on_loopback(Arc::new(move |r: &Request| {
        let a: ureq::Agent = ureq::Agent::config_builder().proxy(None).build().into();
        let mut a = a
            .post(&format!("{real}{}", r.path))
            .header("Content-Type", "application/json")
            .send(&r.body[..])
            .unwrap();
        let mut v: Value = serde_json::from_str(&a.body_mut().read_to_string().unwrap()).unwrap();
        let at = as_me.lock().unwrap().clone();
        if !at.is_empty() {
            v["at"] = at.into();
        }
        write_json(&v)
    }));
    let e = start(&bad).err().unwrap();
    assert!(e.contains(&good), "{e}");
    me.lock().unwrap().clone_from(&bad);
    let asked = start(&bad).unwrap().unwrap();
    let page = asked.page.clone();
    let you = std::thread::spawn(move || browse(&sign_in_at(&page).unwrap()).0);
    let e = asked.wait(&Ctx::new()).err().unwrap();
    assert!(e.contains("another") || e.contains(&good), "{e}");
    assert_eq!(you.join().unwrap(), 400);
    assert!(s.devs.all().is_empty());
    for c in [stop, stop2, p.stop] {
        c.cancel();
    }
}

/// Only a rush's own loopback is ever sent a code.
#[test]
fn a_code_goes_to_loopback_only() {
    for (back, ok) in [
        ("http://127.0.0.1:5000/", true),
        ("http://127.0.0.1:5000/x", false),
        ("http://127.0.0.1:5000", false),
        ("http://127.0.0.1:05000/", false),
        ("http://127.0.0.1:99999/", false),
        ("http://127.0.0.1:80@evil.test/", false),
        ("http://127.0.0.1.evil.test:80/", false),
        ("https://evil.test/", false),
        ("http://localhost:5000/", false),
        ("javascript:alert(1)//", false),
        ("", false),
    ] {
        assert_eq!(is_loopback(back), ok, "{back}");
    }
}

/// Signed by the provider's key, in the way that key signs, or it's
/// nothing.
#[test]
fn a_token_is_the_providers_own() {
    let (k, other) = (ec(), ec());
    let keys = [serde_json::from_value::<Jwk>(jwk(&k)).unwrap()];
    let c = json!({ "sub": "u1" });
    let good = token(&k, &json!({ "alg": "ES256" }), &c);
    assert_eq!(verified(&good, &keys), Some(c.clone()));
    let part = |t: &str, i: usize| t.split('.').nth(i).unwrap().to_string();
    let none = B64.encode(r#"{"alg":"none"}"#);
    for (what, t) in [
        ("another's", token(&other, &json!({ "alg": "ES256" }), &c)),
        ("no way", format!("{none}.{}.", part(&good, 1))),
        ("none, signed", token(&k, &json!({ "alg": "none" }), &c)),
        ("a shared secret", token(&k, &json!({ "alg": "HS256" }), &c)),
        (
            "not this key's way",
            token(&k, &json!({ "alg": "RS256" }), &c),
        ),
        (
            "another key",
            token(&k, &json!({ "alg": "ES256", "kid": "two" }), &c),
        ),
        (
            "other claims",
            format!(
                "{}.{}.{}",
                part(&good, 0),
                B64.encode(r#"{"sub":"u2"}"#),
                part(&good, 2)
            ),
        ),
        ("more parts", format!("{good}.x")),
        ("nothing", String::new()),
    ] {
        assert_eq!(verified(&t, &keys), None, "{what}");
    }
}

/// RFC 7515's own RS256 and RFC 8037's EdDSA examples.
#[test]
fn the_other_ways_of_signing() {
    let rsa: Jwk = serde_json::from_value(json!({ "kty": "RSA", "e": "AQAB",
        "n": "ofgWCuLjybRlzo0tZWJjNiuSfb4p4fAkd_wWJcyQoTbji9k0l8W26mPddxHmfHQp-Vaw-4qPCJrcS2mJPMEzP1Pt0Bm4d4QlL-yRT-SFd2lZS-pCgNMsD1W_YpRPEwOWvG6b32690r2jZ47soMZo9wGzjb_7OMg0LOL-bSf63kpaSHSXndS5z5rexMdbBYUsLA9e-KXBdQOS-UTo7WTBEMa2R2CapHg665xsmtdVMTBQY4uDZlxvb3qCo5ZwKh9kG4LT6_I5IhlJH7aGhyxXFvUK-DWNmoudF8NAco9_h9iaGNj8q2ethFkMLs91kzk2PAcDTW9gb54h4FRWyuXpoQ" }))
    .unwrap();
    let t = "eyJhbGciOiJSUzI1NiJ9.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ.cC4hiUPoj9Eetdgtv3hF80EGrhuB__dzERat0XF9g2VtQgr9PJbu3XOiZj5RZmh7AAuHIm4Bh-0Qc_lF5YKt_O8W2Fp5jujGbds9uJdbF9CUAr7t1dnZcAcQjbKBYNX4BAynRFdiuB--f_nZLgrnbyTyWzO75vRK5h6xBArLIARNPvkSjtQBMHlb1L07Qe7K0GarZRmB_eSN9383LcOLn6_dO--xi12jzDwusC-eOkHWEsqtFZESc6BfI7noOPqvhJ1phCnvWh6IeYI2w9QOYEUipUTI8np6LbgGY9Fs98rqVt5AXLIhWkWywlVmtVrBp0igcN_IoypGlUPQGe77Rw";
    assert_eq!(
        verified(t, std::slice::from_ref(&rsa)).unwrap()["iss"],
        "joe"
    );
    assert!(verified(&t.replace("cC4h", "cC4i"), &[rsa]).is_none());
    let ed: Jwk = serde_json::from_value(json!({ "kty": "OKP", "crv": "Ed25519",
        "x": "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo" }))
    .unwrap();
    // Its payload is a sentence, not claims: only the signature is checked.
    let signed = b"eyJhbGciOiJFZERTQSJ9.RXhhbXBsZSBvZiBFZDI1NTE5IHNpZ25pbmc";
    let sig = B64
        .decode("hgyY0il_MGCjP0JzlnLWG1PPOt7-09PGcvMg3AIbQR6dWbhijcNR4ki4iylGjg5BhVsPt9g7sVvpAr_MuM0KAg")
        .unwrap();
    assert!(fits(&ed, "EdDSA", signed, &sig).is_some());
    assert!(fits(&ed, "ES256", signed, &sig).is_none());
}

/// Right claims, each made wrong in turn.
#[test]
fn a_token_is_for_this_machine_this_sign_in_and_now() {
    let c = Oidc {
        issuer: "https://login.test".into(),
        client_id: CLIENT.into(),
        at: "https://box.test".into(),
        allow: vec!["u1".into()],
    };
    let good = json!({ "iss": "https://login.test", "aud": "rush", "sub": "u1",
        "nonce": "n", "iat": 1000, "exp": 1300 });
    assert_eq!(who(&c, &good, "n", 1100), Ok(()));
    assert!(who(&c, &good, "", 1100).is_err());
    assert!(who(&c, &good, "n", 1400).is_err(), "run out");
    assert!(who(&c, &good, "n", 100).is_err(), "from later");
    for (k, v, ok) in [
        ("iss", json!("https://login.test/"), false),
        ("aud", json!("other"), false),
        ("aud", json!(["rush"]), true),
        ("aud", json!(["rush", "other"]), false),
        ("aud", json!([]), false),
        ("aud", Value::Null, false),
        ("azp", json!("other"), false),
        ("azp", json!("rush"), true),
        ("nonce", json!("m"), false),
        ("nonce", Value::Null, false),
        ("exp", Value::Null, false),
        ("exp", json!("9999999999"), false),
        ("iat", Value::Null, false),
        ("nbf", json!(5000), false),
        ("sub", json!(""), false),
    ] {
        let mut t = good.clone();
        t[k] = v.clone();
        assert_eq!(who(&c, &t, "n", 1100).is_ok(), ok, "{k} {v}");
    }
}
