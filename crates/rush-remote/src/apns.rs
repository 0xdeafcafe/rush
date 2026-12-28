//! Notifications to the iPhone app, through Apple's push service (APNs).
//! Only whoever publishes the app can send them, with a key from their
//! Apple developer account: `rush remote apns` keeps it in the vault. What
//! a notification says is sealed with a key only the phone and this serve
//! have, and opened on the phone: Apple passes on "an agent needs you" and
//! which phone it's for, never a session's name or what it asks. APNs
//! speaks only HTTP/2, which nothing else here does, so curl sends it.
//! Rust-only.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Mutex;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD as B64};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::rand_bytes;
use crate::push::Notice;

/// The app's bundle id, which its notifications are sent to.
pub const TOPIC: &str = "red.forbes.rush.app";
/// The vault's item the key is in.
const ITEM: &str = "apns";
/// How long one signature is used: Apple takes one for an hour, and
/// refuses a new one more often than each 20 minutes.
const SIGNED_FOR: i64 = 45 * 60;

/// What signs: the .p8's text, its id, and the team's.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Key {
    pub id: String,
    pub team: String,
    pub p8: String,
}

/// Reads AuthKey_<ID>.p8's text into a key, checked.
pub fn key(file_name: &str, p8: &str, team: &str) -> Result<Key, String> {
    let id = file_name
        .strip_prefix("AuthKey_")
        .and_then(|s| s.strip_suffix(".p8"))
        .unwrap_or_default();
    let ok = |s: &str| s.len() == 10 && s.bytes().all(|b| b.is_ascii_alphanumeric());
    if !ok(id) {
        return Err("name the file as Apple does, AuthKey_<its 10-letter id>.p8".into());
    }
    if !ok(team) {
        return Err("a team id is 10 letters and digits: it's on your Apple developer account's Membership page".into());
    }
    let k = Key {
        id: id.into(),
        team: team.into(),
        p8: p8.into(),
    };
    signer(&k)?;
    Ok(k)
}

pub fn keep(k: &Key) -> Result<(), String> {
    let b = serde_json::to_vec(k).map_err(|e| e.to_string())?;
    rush_state::vault::vault()
        .put(ITEM, &b)
        .map_err(|e| e.to_string())
}

pub fn forget() -> Result<(), String> {
    rush_state::vault::vault()
        .forget(ITEM)
        .map_err(|e| e.to_string())
}

/// The key kept; None when there's none.
pub fn kept() -> Option<Key> {
    serde_json::from_slice(&rush_state::vault::vault().get(ITEM).ok()?).ok()
}

fn signer(k: &Key) -> Result<EcdsaKeyPair, String> {
    let der = crate::push::pem_decode(&k.p8).ok_or("that isn't a .p8 key")?;
    EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der, &SystemRandom::new())
        .map_err(|_| "that isn't a push key: it should be the .p8 file Apple gave you".into())
}

/// The signature Apple knows this sender by, made at `at` (seconds).
fn sign(k: &Key, at: i64) -> Result<String, String> {
    let head = json!({ "alg": "ES256", "kid": k.id }).to_string();
    let claims = json!({ "iss": k.team, "iat": at }).to_string();
    let unsigned = format!("{}.{}", B64.encode(head), B64.encode(claims));
    let sig = signer(k)?
        .sign(&SystemRandom::new(), unsigned.as_bytes())
        .map_err(|_| "can't sign")?;
    Ok(format!("{unsigned}.{}", B64.encode(sig.as_ref())))
}

/// A phone to notify: its token from Apple, whether that's of a build run
/// from Xcode, and what its notifications are sealed with (32 bytes).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Phone {
    pub token: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sandbox: bool,
    pub seal: String,
}

impl Phone {
    pub fn check(&self) -> Result<(), String> {
        if !(64..=200).contains(&self.token.len())
            || !self.token.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("that isn't a phone's push token".into());
        }
        if STANDARD.decode(&self.seal).map(|k| k.len()) != Ok(32) {
            return Err("bad seal key".into());
        }
        Ok(())
    }
}

/// n for phone p: what Apple sees, and what only the phone can open.
fn body(p: &Phone, n: &Notice) -> Result<Vec<u8>, String> {
    let secret = STANDARD.decode(&p.seal).map_err(|e| e.to_string())?;
    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &secret).map_err(|_| "bad seal key")?);
    let nonce = rand_bytes(12);
    let mut sealed = serde_json::to_vec(n).map_err(|e| e.to_string())?;
    key.seal_in_place_append_tag(
        Nonce::try_assume_unique_for_key(&nonce).map_err(|_| "bad nonce")?,
        Aad::empty(),
        &mut sealed,
    )
    .map_err(|_| "can't seal")?;
    // As CryptoKit's AES.GCM.SealedBox(combined:) reads it.
    let all = [nonce, sealed].concat();
    serde_json::to_vec(&json!({
        "aps": {
            // Shown as it is only if the phone can't open the rest.
            "alert": { "title": "Rush", "body": "An agent has news for you." },
            "sound": "default",
            "mutable-content": 1,
        },
        "sealed": STANDARD.encode(all),
    }))
    .map_err(|e| e.to_string())
}

/// What one is sent with: tests give their own.
pub type Send = Box<dyn Fn(&Request) -> Result<(u16, String), String> + std::marker::Send + Sync>;

/// A push as it goes to Apple.
pub struct Request {
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

/// Sends to phones, with the signature made for the last.
pub struct Apns {
    signed: Mutex<Option<(String, i64, String)>>,
    key: Box<dyn Fn() -> Option<Key> + std::marker::Send + Sync>,
    send: Send,
}

impl Default for Apns {
    fn default() -> Apns {
        Apns::with(Box::new(kept), Box::new(curl))
    }
}

impl Apns {
    pub fn with(key: Box<dyn Fn() -> Option<Key> + std::marker::Send + Sync>, send: Send) -> Apns {
        Apns {
            signed: Mutex::new(None),
            key,
            send,
        }
    }

    /// Whether this machine can notify a phone.
    pub fn ready(&self) -> bool {
        (self.key)().is_some()
    }

    /// Sends n to p: whether p is still there to be sent to.
    pub fn notify(&self, p: &Phone, n: &Notice) -> Result<bool, String> {
        let k = (self.key)().ok_or("no push key: rush remote apns sets one")?;
        let now = rush_state::Time::now().to_ms() / 1000;
        let jwt = {
            let mut s = self.signed.lock().unwrap_or_else(|e| e.into_inner());
            match &*s {
                Some((id, at, jwt)) if *id == k.id && now - at < SIGNED_FOR => jwt.clone(),
                _ => {
                    let jwt = sign(&k, now)?;
                    *s = Some((k.id.clone(), now, jwt.clone()));
                    jwt
                }
            }
        };
        let host = if p.sandbox { "api.sandbox" } else { "api" };
        let (status, why) = (self.send)(&Request {
            url: format!("https://{host}.push.apple.com/3/device/{}", p.token),
            headers: vec![
                ("authorization", format!("bearer {jwt}")),
                ("apns-topic", TOPIC.into()),
                ("apns-push-type", "alert".into()),
                ("apns-priority", "10".into()),
                ("apns-expiration", (now + 86_400).to_string()),
                // One about a session takes the last one's place, whichever
                // machine sent it: each may know the other by a name of its
                // own, but a session's id is the same to both.
                (
                    "apns-collapse-id",
                    collapse(if n.session.is_empty() {
                        &n.tag
                    } else {
                        &n.session
                    }),
                ),
            ],
            body: body(p, n)?,
        })?;
        match status {
            200 => Ok(true),
            410 => Ok(false),
            400 if why.contains("BadDeviceToken") => Ok(false),
            _ => Err(format!("Apple said {status} {why}").trim().to_string()),
        }
    }
}

/// tag as Apple takes it, at most 64 bytes, and not saying what it's of.
fn collapse(tag: &str) -> String {
    use sha2::{Digest, Sha256};
    B64.encode(&Sha256::digest(tag.as_bytes())[..18])
}

/// Posts with the system's curl. All of it goes in on stdin: a command's
/// arguments can be read by every program on the machine.
fn curl(r: &Request) -> Result<(u16, String), String> {
    let mut c = Command::new("curl")
        .args(["--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl: {e}"))?;
    let conf = config(r);
    c.stdin
        .take()
        .ok_or("curl: no stdin")?
        .write_all(conf.as_bytes())
        .map_err(|e| format!("curl: {e}"))?;
    let out = c.wait_with_output().map_err(|e| format!("curl: {e}"))?;
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    let (why, code) = said.rsplit_once('\n').unwrap_or(("", &said));
    match code.trim().parse::<u16>() {
        Ok(n) if n != 0 => Ok((n, why.trim().chars().take(200).collect())),
        _ => Err(format!(
            "curl: {}",
            String::from_utf8_lossy(&out.stderr)
                .trim()
                .chars()
                .take(200)
                .collect::<String>()
        )),
    }
}

fn config(r: &Request) -> String {
    let quoted = |s: &str| {
        let s = s.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{}\"", s.replace(['\n', '\r'], " "))
    };
    let mut c = String::from(
        "silent\nshow-error\nhttp2\nmax-time = 20\nproto = \"=https\"\nrequest = \"POST\"\nwrite-out = \"\\n%{http_code}\"\n",
    );
    c += &format!("url = {}\n", quoted(&r.url));
    for (k, v) in &r.headers {
        c += &format!("header = {}\n", quoted(&format!("{k}: {v}")));
    }
    c += &format!("data-raw = {}\n", quoted(&String::from_utf8_lossy(&r.body)));
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn p8() -> String {
        crate::push::pem_encode(&crate::push::generate_pkcs8().unwrap())
    }

    fn phone() -> Phone {
        Phone {
            token: "ab".repeat(32),
            sandbox: false,
            seal: STANDARD.encode([7u8; 32]),
        }
    }

    #[test]
    fn a_key_is_checked_before_its_kept() {
        let good = p8();
        for (name, file, text, team, ok) in [
            (
                "Apple's",
                "AuthKey_ABC123DEFG.p8",
                good.as_str(),
                "TEAM123456",
                true,
            ),
            ("renamed", "key.p8", &good, "TEAM123456", false),
            ("no team", "AuthKey_ABC123DEFG.p8", &good, "", false),
            (
                "not a key",
                "AuthKey_ABC123DEFG.p8",
                "hello",
                "TEAM123456",
                false,
            ),
        ] {
            assert_eq!(key(file, text, team).is_ok(), ok, "{name}");
        }
    }

    #[test]
    fn a_phones_details_are_checked() {
        assert!(phone().check().is_ok());
        for p in [
            Phone {
                token: "../../x".repeat(12),
                ..phone()
            },
            Phone {
                token: String::new(),
                ..phone()
            },
            Phone {
                seal: "short".into(),
                ..phone()
            },
        ] {
            assert!(p.check().is_err(), "{p:?}");
        }
    }

    type Sent = Arc<Mutex<Vec<(String, Vec<(&'static str, String)>, Vec<u8>)>>>;

    fn apns(answer: (u16, &'static str)) -> (Apns, Sent) {
        let sent = Sent::default();
        let (to, text) = (sent.clone(), p8());
        let a = Apns::with(
            Box::new(move || key("AuthKey_ABC123DEFG.p8", &text, "TEAM123456").ok()),
            Box::new(move |r| {
                to.lock()
                    .unwrap()
                    .push((r.url.clone(), r.headers.clone(), r.body.clone()));
                Ok((answer.0, answer.1.to_string()))
            }),
        );
        (a, sent)
    }

    #[test]
    fn apple_is_told_nothing_of_the_session() {
        let (a, sent) = apns((200, ""));
        let n = Notice {
            title: "Fix the login bug".into(),
            body: "mac · asks: rm -rf build".into(),
            tag: "mac/abc".into(),
            ..Notice::default()
        };
        let mut p = phone();
        assert_eq!(a.notify(&p, &n), Ok(true));
        p.sandbox = true;
        assert_eq!(a.notify(&p, &n), Ok(true));
        let sent = sent.lock().unwrap();
        assert!(
            sent[0]
                .0
                .starts_with("https://api.push.apple.com/3/device/abab")
        );
        assert!(sent[1].0.starts_with("https://api.sandbox.push.apple.com/"));
        assert_eq!(sent[0].1, sent[1].1, "one signature for both");
        let all = format!("{:?}{}", sent[0].1, String::from_utf8_lossy(&sent[0].2));
        for secret in ["login", "rm -rf", "mac/abc"] {
            assert!(!all.contains(secret), "Apple is told {secret}: {all}");
        }
        // The phone opens it with the key it gave.
        let v: serde_json::Value = serde_json::from_slice(&sent[0].2).unwrap();
        let mut b = STANDARD.decode(v["sealed"].as_str().unwrap()).unwrap();
        let k = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &[7; 32]).unwrap());
        let (nonce, rest) = b.split_at_mut(12);
        let open = k
            .open_in_place(
                Nonce::try_assume_unique_for_key(nonce).unwrap(),
                Aad::empty(),
                rest,
            )
            .unwrap();
        assert_eq!(serde_json::from_slice::<Notice>(open).unwrap(), n);
    }

    #[test]
    fn a_phone_that_has_gone_is_told_apart_from_a_failure() {
        for (answer, want) in [
            ((410, "Unregistered"), Ok(false)),
            ((400, r#"{"reason":"BadDeviceToken"}"#), Ok(false)),
            ((403, "InvalidProviderToken"), Err(())),
            ((500, ""), Err(())),
        ] {
            let (a, _) = apns(answer);
            assert_eq!(
                a.notify(&phone(), &Notice::default()).map_err(|_| ()),
                want,
                "{answer:?}"
            );
        }
    }

    #[test]
    fn nothing_in_a_push_can_add_to_curls_config() {
        let c = config(&Request {
            url: "https://api.push.apple.com/x\"\noutput = \"/tmp/x".into(),
            headers: vec![("a", "b\\\"\nurl = \"file:///etc/passwd".into())],
            body: b"{\"a\":\"b\\n\"}".to_vec(),
        });
        let keys: Vec<&str> = c
            .lines()
            .map(|l| l.split(" = ").next().unwrap_or_default())
            .collect();
        assert_eq!(
            keys,
            [
                "silent",
                "show-error",
                "http2",
                "max-time",
                "proto",
                "request",
                "write-out",
                "url",
                "header",
                "data-raw"
            ]
        );
        assert!(c.contains(r#"data-raw = "{\"a\":\"b\\n\"}""#), "{c}");
    }
}
