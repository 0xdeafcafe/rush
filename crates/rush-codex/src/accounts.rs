//! Codex keeps its sign-in in its home's auth.json: a ChatGPT sign-in's
//! tokens, or an API key. An account rush keeps is a copy of that file in
//! the vault, and switching puts one in place of the other. Port of
//! internal/adapters/codex/accounts.go:1-219.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use base64::Engine;
use rush_core::adapter::{self, Account, Kind, Profile, SignInDone};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::KIND;
use crate::json::{get, s};
use crate::quota::{hex, random};

/// Where the vault keeps an account's auth.json.
pub(crate) fn vault_key(id: &str) -> String {
    format!("codex:{id}")
}

fn err(msg: impl Into<String>) -> adapter::Error {
    msg.into().into()
}

/// The account an auth.json signs in as. It never returns a secret: an
/// API key's account is named by a hash of it.
pub(crate) fn who_is(b: &[u8]) -> adapter::Result<Account> {
    let f: Value = serde_json::from_slice(b)
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| err("codex: its auth.json isn't readable"))?;
    let mut a = Account {
        kind: Kind::from(KIND),
        ..Account::default()
    };
    let tokens = get(&f, "tokens");
    let key = s(&f, "OPENAI_API_KEY");
    match tokens
        .map(|t| s(t, "account_id"))
        .filter(|id| !id.is_empty())
    {
        Some(id) => {
            a.id = id.to_string();
            let claims = jwt_claims(s(tokens.expect("has tokens"), "id_token"));
            a.email = s(&claims, "email").to_string();
            a.plan = get(&claims, "https://api.openai.com/auth")
                .map(|x| s(x, "chatgpt_plan_type").to_string())
                .unwrap_or_default();
        }
        None if !key.is_empty() => {
            let sum = Sha256::digest(key.as_bytes());
            a.id = format!("apikey-{}", hex(&sum[..4]));
            (a.name, a.plan) = ("API key".into(), "API key".into());
        }
        None => return Err(err("codex: not signed in (codex login)")),
    }
    a.key = format!("codex:{}", a.id);
    Ok(a)
}

/// Who an id token names; it isn't checked, only read.
fn jwt_claims(tok: &str) -> Value {
    let parts: Vec<&str> = tok.split('.').collect();
    if parts.len() < 2 {
        return Value::Null;
    }
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(parts[1])
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null)
}

fn auth_path(p: &Profile) -> PathBuf {
    Path::new(&p.dir).join("auth.json")
}

/// Who p's auth.json signs in as.
pub(crate) fn current(p: &Profile) -> adapter::Result<Account> {
    let b = std::fs::read(auth_path(p)).map_err(|_| {
        err("codex: no auth.json; not signed in, or its sign-in is in the keyring, which rush can't switch")
    })?;
    who_is(&b)
}

fn first_of<'a>(vs: &[&'a str]) -> &'a str {
    vs.iter().find(|v| !v.is_empty()).copied().unwrap_or("")
}

/// Puts a's auth.json in p, keeping p's own first: Codex refreshes its
/// tokens as it goes, and only the newest work.
pub(crate) fn switch(p: &Profile, a: &Account) -> adapter::Result<()> {
    let r = switch_in(&rush_state::vault::vault(), p, a);
    switched("codex", &p.dir, a, r.as_ref().err());
    r
}

fn switch_in(v: &rush_state::vault::Keys, p: &Profile, a: &Account) -> adapter::Result<()> {
    let _lock = v.lock()?;
    let who = first_of(&[&a.name, &a.email, &a.id]);
    let next = v.get(&vault_key(&a.id)).map_err(|_| {
        err(format!(
            "rush has no sign-in for {who}; sign in to it again"
        ))
    })?;
    if who_is(&next).map(|w| w.id).ok().as_deref() != Some(a.id.as_str()) {
        return Err(err(format!(
            "rush's sign-in for {who} isn't that account's; sign in to it again"
        )));
    }
    if let Ok(cur) = std::fs::read(auth_path(p))
        && let Ok(w) = who_is(&cur)
        && newer(&cur, v.get(&vault_key(&w.id)).ok().as_deref())
    {
        v.put(&vault_key(&w.id), &cur)
            .map_err(|e| err(format!("couldn't keep the account in use: {e}")))?;
    }
    write_atomic(&auth_path(p), &next)?;
    Ok(())
}

/// Logs an account switch, and how it went.
fn switched(agent: &str, dir: &str, a: &Account, e: Option<&adapter::Error>) {
    let mut f = rush_events::Fields::new();
    f.insert("agent".into(), agent.into());
    f.insert("dir".into(), dir.into());
    f.insert("to".into(), a.id.clone().into());
    if let Some(e) = e {
        f.insert("err".into(), e.to_string().into());
    }
    rush_events::log("account-switched", f);
}

/// Saves p's auth.json in the vault as whoever it signs in as, when it
/// has changed.
pub fn keep(p: &Profile) -> adapter::Result<Account> {
    let b = std::fs::read(auth_path(p))?;
    let who = who_is(&b)?;
    let v = rush_state::vault::vault();
    if v.get(&vault_key(&who.id)).ok().as_deref() == Some(b.as_slice()) {
        return Ok(who);
    }
    v.put(&vault_key(&who.id), &b)?;
    Ok(who)
}

/// Whether sign-in a is to be kept over kept, rush's copy: it's another,
/// and wasn't last refreshed before it. An older one no longer works, and
/// kept over a sign-in just made it would undo it. Rust-only: Go kept the
/// one in use whatever it was.
fn newer(a: &[u8], kept: Option<&[u8]>) -> bool {
    kept.is_none_or(|k| a != k && refreshed_at(a) >= refreshed_at(k))
}

/// When a sign-in was last refreshed; 0 when it doesn't say.
fn refreshed_at(b: &[u8]) -> rush_core::time::Ms {
    serde_json::from_slice::<Value>(b)
        .map(|v| rush_core::time::parse_rfc3339(s(&v, "last_refresh")))
        .unwrap_or(0)
}

/// Takes a sign-in just made for the account it names: into the vault,
/// and into p when p is signed in as it, whose own is the one that
/// stopped working. Rust-only: Go kept only the vault's, so signing in
/// again to the account in use changed nothing Codex reads.
fn took(v: &rush_state::vault::Keys, p: &Profile, b: &[u8]) -> adapter::Result<Account> {
    let who = who_is(b)?;
    let _lock = v.lock()?;
    v.put(&vault_key(&who.id), b)?;
    if current(p).is_ok_and(|c| c.id == who.id) {
        write_atomic(&auth_path(p), b)?;
    }
    Ok(who)
}

/// Puts right the sign-in of a session on p that says it's signed out:
/// the vault's copy when that's the newer; true too when what p holds
/// still has time on it, as another Codex has refreshed it since the
/// session's read it. Codex refreshes its own, so one that couldn't and
/// has no newer copy needs you.
pub(crate) fn heal(p: &Profile) -> adapter::Result<bool> {
    heal_in(&rush_state::vault::vault(), p)
}

fn heal_in(v: &rush_state::vault::Keys, p: &Profile) -> adapter::Result<bool> {
    let _lock = v.lock()?;
    let cur = std::fs::read(auth_path(p))?;
    let who = who_is(&cur)?;
    if let Ok(kept) = v.get(&vault_key(&who.id))
        && who_is(&kept).is_ok_and(|w| w.id == who.id)
        && refreshed_at(&kept) > refreshed_at(&cur)
    {
        write_atomic(&auth_path(p), &kept)?;
        return Ok(true);
    }
    Ok(lasts(&cur))
}

/// Whether a sign-in's access token has time left on it, as it says.
fn lasts(b: &[u8]) -> bool {
    let v: Value = serde_json::from_slice(b).unwrap_or(Value::Null);
    let exp = get(&v, "tokens")
        .map(|t| jwt_claims(s(t, "access_token")))
        .and_then(|c| c.get("exp").and_then(Value::as_i64))
        .unwrap_or(0);
    exp * 1000 > rush_core::time::now() + 60_000
}

/// `codex login` in a home of its own, which keeps its sign-in in a file
/// there; done takes it in (took) and removes the home.
pub(crate) fn sign_in(p: &Profile) -> adapter::Result<(Command, SignInDone)> {
    let p = p.clone();
    let home = rush_state::dir().join(format!("signin-codex-{}", hex(&random::<4>())));
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&home)?;
    write_private(
        &home.join("config.toml"),
        b"cli_auth_credentials_store = \"file\"\n",
    )?;
    let mut cmd = Command::new(crate::rpc::program());
    cmd.arg("login").env("CODEX_HOME", &home);
    let done: SignInDone = Box::new(move || {
        let out = (|| {
            let b = std::fs::read(home.join("auth.json")).map_err(|_| err("not signed in"))?;
            took(&rush_state::vault::vault(), &p, &b)
        })();
        let _ = std::fs::remove_dir_all(&home);
        out
    });
    Ok((cmd, done))
}

use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

fn write_private(path: &Path, b: &[u8]) -> std::io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?
        .write_all(b)
}

/// Drops rush's copy of a's auth.json.
pub(crate) fn forget(a: &Account) -> adapter::Result<()> {
    rush_state::vault::vault().forget(&vault_key(&a.id))?;
    Ok(())
}

/// Writes b to path through a file beside it, only you can read.
fn write_atomic(path: &Path, b: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let tmp = dir.join(format!(".auth-{}.json", hex(&random::<6>())));
    let r = write_private(&tmp, b).and_then(|_| std::fs::rename(&tmp, path));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auth(v: Value) -> Vec<u8> {
        serde_json::to_vec(&v).unwrap()
    }

    // accounts_test.go:TestWhoIs: an auth.json says who it signs in as,
    // from its id token, and an API key's account is named without the
    // key.
    #[test]
    fn who_is_signed_in() {
        let claims = serde_json::json!({"email": "me@example.com", "https://api.openai.com/auth": {"chatgpt_plan_type": "plus"}});
        let tok = format!(
            "e30.{}.sig",
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(serde_json::to_vec(&claims).unwrap())
        );
        let a = who_is(&auth(serde_json::json!({"auth_mode": "chatgpt", "tokens": {"id_token": tok, "account_id": "acct-1", "refresh_token": "secret"}}))).unwrap();
        assert_eq!(
            (
                a.id.as_str(),
                a.email.as_str(),
                a.plan.as_str(),
                a.key.as_str()
            ),
            ("acct-1", "me@example.com", "plus", "codex:acct-1")
        );
        let a = who_is(&auth(
            serde_json::json!({"auth_mode": "apikey", "OPENAI_API_KEY": "sk-secret"}),
        ))
        .unwrap();
        assert!(
            a.id.starts_with("apikey-") && !(a.id.clone() + &a.name).contains("secret"),
            "{a:?}"
        );
        assert!(who_is(br#"{"auth_mode":"chatgpt"}"#).is_err());
        assert!(who_is(b"not json").is_err());
    }

    // Switching keeps the sign-in in use, and puts the other in its place,
    // in a vault of files.
    #[test]
    fn switches_through_the_vault() {
        let dir = tempfile::tempdir().unwrap();
        let v = rush_state::vault::Keys::in_files(dir.path().join("vault"));
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let p = Profile {
            dir: home.to_string_lossy().into_owned(),
            ..Profile::default()
        };
        let one = auth(serde_json::json!({"tokens": {"account_id": "one"}}));
        let two = auth(serde_json::json!({"tokens": {"account_id": "two"}}));
        std::fs::write(home.join("auth.json"), &one).unwrap();
        let to = Account {
            id: "two".into(),
            name: "Two".into(),
            ..Account::default()
        };
        let e = switch_in(&v, &p, &to).unwrap_err();
        assert_eq!(
            e.to_string(),
            "rush has no sign-in for Two; sign in to it again"
        );
        v.put("codex:two", &one).unwrap();
        let e = switch_in(&v, &p, &to).unwrap_err();
        assert!(e.to_string().contains("isn't that account's"), "{e}");
        v.put("codex:two", &two).unwrap();
        switch_in(&v, &p, &to).unwrap();
        assert_eq!(std::fs::read(home.join("auth.json")).unwrap(), two);
        assert_eq!(v.get("codex:one").unwrap(), one, "the one in use is kept");
        assert_eq!(current(&p).unwrap().id, "two");
    }

    /// Account id's sign-in last refreshed on day d of December 2026, its
    /// token good until exp.
    fn dated(id: &str, d: u32, exp: i64) -> Vec<u8> {
        let tok = format!(
            "e30.{}.sig",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(format!("{{\"exp\":{exp}}}"))
        );
        auth(serde_json::json!({
            "tokens": {"account_id": id, "access_token": tok},
            "last_refresh": format!("2026-12-{d:02}T08:00:00Z"),
        }))
    }

    // Signing in again to the account in use reaches Codex, not only
    // rush's vault, and a switch away after doesn't put the old one back
    // over it. Another account's leaves the one in use as it is.
    #[test]
    fn signing_in_again_reaches_the_home() {
        let dir = tempfile::tempdir().unwrap();
        let v = rush_state::vault::Keys::in_files(dir.path().join("vault"));
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let p = Profile {
            dir: home.to_string_lossy().into_owned(),
            ..Profile::default()
        };
        let read = || std::fs::read(home.join("auth.json")).unwrap();
        let (old, fresh, two) = (dated("one", 1, 0), dated("one", 20, 0), dated("two", 9, 0));
        std::fs::write(home.join("auth.json"), &old).unwrap();
        assert_eq!(took(&v, &p, &two).unwrap().id, "two");
        assert_eq!(read(), old, "another account's sign-in took the home");
        assert_eq!(took(&v, &p, &fresh).unwrap().id, "one");
        assert_eq!(read(), fresh);
        // An older rush left the home on the old one: it isn't kept over
        // the new.
        std::fs::write(home.join("auth.json"), &old).unwrap();
        let to = Account {
            id: "two".into(),
            ..Account::default()
        };
        switch_in(&v, &p, &to).unwrap();
        assert_eq!(v.get("codex:one").unwrap(), fresh);
    }

    // A signed-out session's sign-in: the vault's when it's newer, as it
    // is when it still has time on it, and yours to make when neither.
    #[test]
    fn heals_from_the_newest_copy() {
        let far = rush_core::time::now() / 1000 + 86_400;
        for (what, held, kept, want, after) in [
            (
                "a newer copy",
                dated("one", 1, 0),
                dated("one", 5, 0),
                true,
                5,
            ),
            (
                "refreshed since",
                dated("one", 5, far),
                dated("one", 1, 0),
                true,
                5,
            ),
            ("run out", dated("one", 5, 1), dated("one", 1, 0), false, 5),
            (
                "another's copy",
                dated("one", 1, 1),
                dated("two", 5, 0),
                false,
                1,
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let v = rush_state::vault::Keys::in_files(dir.path().join("vault"));
            let p = Profile {
                dir: dir.path().to_string_lossy().into_owned(),
                ..Profile::default()
            };
            std::fs::write(auth_path(&p), &held).unwrap();
            v.put("codex:one", &kept).unwrap();
            assert_eq!(heal_in(&v, &p).unwrap(), want, "{what}");
            let now = std::fs::read(auth_path(&p)).unwrap();
            assert_eq!(
                refreshed_at(&now),
                refreshed_at(&dated("one", after, 0)),
                "{what}"
            );
        }
    }
}
