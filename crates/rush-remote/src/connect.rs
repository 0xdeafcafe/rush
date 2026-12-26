//! Adding another machine by the link its Pair a device shows: the code in
//! it is traded, once, for a sign-in of this rush's own, which that
//! machine lists under Devices and can end by itself. Its token never
//! leaves it. Works with a serve from before this: a device signs in as
//! the iPhone app does. Rust-only.

use std::time::Duration;

use serde::Deserialize;

use crate::config::{Peer, current, hostname, update_config};
use crate::oidc::Got;
use crate::server::ErrorBody;

/// How long the machine has to answer.
const WAIT: Duration = Duration::from_secs(15);

/// The address and the code in a link (https://host:8443/#pair=CODE), or
/// in an address and a code with a space between; "" for what's missing.
pub fn parse_link(s: &str) -> (String, String) {
    let s = s.trim();
    let (at, code) = match s.split_once("#pair=") {
        Some((a, c)) => (a, c),
        None => s.split_once(char::is_whitespace).unwrap_or((s, "")),
    };
    let mut at = at.trim().trim_end_matches('/').to_string();
    if !at.is_empty() && !at.contains("://") {
        at = format!("https://{at}");
    }
    // As it's typed: with its dash, in either case.
    let code = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_uppercase();
    (at, code)
}

/// The machine at url as a peer, signed in by posting what (a one-time
/// code) to path. The name is what it calls itself.
fn sign_in(url: &str, path: &str, what: &str) -> Result<Peer, String> {
    // The code is for this address, and no other it might point to.
    let agent: ureq::Agent = crate::client::agent_for(&Peer {
        url: url.into(),
        ..Peer::default()
    })?
    .timeout_global(Some(WAIT))
    .build()
    .into();
    let me = if cfg!(target_os = "macos") {
        "RushApp/1.0 (Macintosh)"
    } else {
        "RushApp/1.0 (Linux)"
    };
    let mut r = agent
        .post(&format!("{url}{path}"))
        .header("Content-Type", "application/json")
        .header("User-Agent", me)
        .send(what)
        .map_err(|e| format!("couldn't reach it: {e}"))?;
    let status = r.status().as_u16();
    let token = r
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok()?.strip_prefix("rush_token="))
        .map(|v| v.split(';').next().unwrap_or_default().to_string())
        .find(|t| !t.is_empty());
    let raw = r
        .body_mut()
        .with_config()
        .limit(1 << 20)
        .read_to_vec()
        .unwrap_or_default();
    match (status, token) {
        (200, Some(token)) => {
            #[derive(Default, Deserialize)]
            #[serde(default)]
            struct Said {
                name: String,
            }
            let said: Said = serde_json::from_slice(&raw).unwrap_or_default();
            Ok(Peer {
                name: name_of(&said.name, url),
                url: url.into(),
                token,
                paired: true,
                ..Peer::default()
            })
        }
        (401, _) if path == "/api/login" => {
            Err("that code was used, or ran out: get a new one there".into())
        }
        (200, None) | (404, _) => Err("something answers there, but it isn't rush".into()),
        (s, _) => {
            let e: ErrorBody = serde_json::from_slice(&raw).unwrap_or_default();
            Err(if e.error.is_empty() {
                format!("it answered {}", crate::client::status_line(s))
            } else {
                e.error
            })
        }
    }
}

/// A machine's name as one word that's safe in a file's name: what it says,
/// else its address's first part.
fn name_of(said: &str, url: &str) -> String {
    let word = |s: &str| -> String {
        s.chars()
            .take(40)
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                    c
                } else {
                    '-'
                }
            })
            .collect::<String>()
            .trim_matches('-')
            .to_string()
    };
    let n = word(said);
    if !n.is_empty() {
        return n;
    }
    let host = url.split("://").nth(1).unwrap_or(url);
    let n = word(host.split(['.', ':', '/']).next().unwrap_or(host));
    if n.is_empty() { "machine".into() } else { n }
}

/// Signs in to the machine at url with a one-time code and keeps it, its
/// agents listed here from then on. Its name here, and whether an earlier
/// sign-in there is still to be ended by hand.
pub fn connect(url: &str, code: &str) -> Result<(String, bool), String> {
    if url.is_empty() {
        return Err("paste the link Pair a device shows there".into());
    }
    if code.is_empty() {
        return Err("it needs the code Pair a device shows there".into());
    }
    let what = serde_json::json!({ "code": code, "name": here() });
    keep(sign_in(url, "/api/login", &what.to_string())?)
}

/// connect, with what your provider's sign-in there came to in place of a
/// code (oidc.rs).
pub fn connect_signed(url: &str, got: Got) -> Result<(String, bool), String> {
    let got = Got {
        name: here(),
        ..got
    };
    let what = serde_json::to_string(&got).map_err(|e| e.to_string())?;
    keep(sign_in(url, "/api/oidc/finish", &what)?)
}

/// Keeps the machine just signed in to.
fn keep(mut p: Peer) -> Result<(String, bool), String> {
    let here = here();
    if is_here(&p) {
        sign_out(&p);
        return Err("that's this machine".into());
    }
    let same = |a: &str, b: &str| {
        a == b || rush_providers::apis::origin(a) == rush_providers::apis::origin(b)
    };
    if let Err(e) = p.keep() {
        // Not kept, it isn't left signed in there with nobody holding it.
        sign_out(&p);
        return Err(e);
    }
    let mut was = None;
    let kept = update_config(|c| {
        // The same machine again is its new sign-in, under the name it has.
        if let Some(old) = c.peers.iter_mut().find(|o| same(&o.url, &p.url)) {
            p.name.clone_from(&old.name);
            was = Some(std::mem::replace(old, p.clone()));
        } else {
            let base = p.name.clone();
            let mut n = 2;
            while p.name == here || c.peers.iter().any(|o| o.name == p.name) {
                p.name = format!("{base}-{n}");
                n += 1;
            }
            c.peers.push(p.clone());
        }
        c.attach_peers = true;
    });
    if let Err(e) = kept {
        sign_out(&p);
        p.forget();
        return Err(e);
    }
    let left = was.is_some_and(|old| {
        let left = old.paired && !sign_out(&old);
        old.forget();
        left
    });
    Ok((p.name, left))
}

/// Whether p is this machine's own serve: both say the same devices, the
/// one just signed in among them.
fn is_here(p: &Peer) -> bool {
    use crate::devices::Device;
    let ids = |l: Vec<Device>| l.into_iter().map(|d| d.id).collect::<Vec<_>>();
    let there = crate::client::peer_get::<Vec<Device>>(p, "/api/devices", WAIT);
    let (Ok(there), Ok(here)) = (there, crate::service::local_devices()) else {
        return false;
    };
    let (there, here) = (ids(there), ids(here));
    !there.is_empty() && there == here
}

/// What this machine is called.
pub(crate) fn here() -> String {
    let c = current();
    if c.name.is_empty() {
        hostname()
    } else {
        c.name
    }
}

/// Ends this rush's own sign-in at p; whether it did. A serve from before
/// it could says yes and doesn't: its answer has no "signedOut".
fn sign_out(p: &Peer) -> bool {
    p.paired
        && crate::client::peer_post::<_, serde_json::Value>(
            p,
            "/api/logout",
            &serde_json::json!({}),
            WAIT,
        )
        .is_ok_and(|v| v["signedOut"] == true)
}

/// Takes machine name away: its agents aren't listed here any more, though
/// they run on there, and this rush is signed out of it. What's left to do
/// there, when it couldn't be told.
pub fn disconnect(name: &str) -> Result<Option<String>, String> {
    let p = current().peer(name);
    update_config(|c| c.peers.retain(|p| p.name != name))?;
    let Some(p) = p else { return Ok(None) };
    let out = sign_out(&p);
    p.forget();
    Ok((!out).then(|| {
        if p.paired {
            format!("unpair this machine there too: {name} › Settings › Remote › Devices")
        } else {
            format!("{name}'s own token was used, and still works")
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_is_an_address_and_a_code() {
        for (s, at, code) in [
            (
                "https://box.tail.ts.net:8443/#pair=K7QM3XHP",
                "https://box.tail.ts.net:8443",
                "K7QM3XHP",
            ),
            (
                " https://box.test/#pair=k7qm-3xhp\n",
                "https://box.test",
                "K7QM3XHP",
            ),
            (
                "box.test:8443 k7qm-3xhp",
                "https://box.test:8443",
                "K7QM3XHP",
            ),
            ("box.test", "https://box.test", ""),
            ("http://10.0.0.2:7878/", "http://10.0.0.2:7878", ""),
            ("", "", ""),
        ] {
            assert_eq!(parse_link(s), (at.into(), code.into()), "{s:?}");
        }
    }

    #[test]
    fn a_name_is_one_safe_word() {
        for (said, url, want) in [
            ("studio", "https://x.test", "studio"),
            ("Ann's Mac", "https://x.test", "Ann-s-Mac"),
            ("../../etc", "https://x.test", "etc"),
            ("", "https://box.tail.ts.net:8443", "box"),
            ("", "", "machine"),
        ] {
            assert_eq!(name_of(said, url), want, "{said:?} {url:?}");
        }
    }
}
