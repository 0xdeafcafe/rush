//! remote.json in rush's folder: where serve listens, what it's called,
//! the other machines it shows, and what it lets in; and serve's token.
//! After Go's internal/remote/config.go (Config :22, Peer :70, Reach* :77,
//! DefaultListen :84, LoadConfig :89, loadRaw :104, UpdateConfig :118,
//! current :138, SaveConfig :159, Peer :176, Token :188, the *Or ports
//! :215-236).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::plugins;

/// remote.json.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Where serve listens; 127.0.0.1:7878 when empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub listen: String,
    /// This machine's, as the other machines list it; the hostname when empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// The one address browsers use: a request from it is accepted, and
    /// notifications link to it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub origin: String,
    /// When there are any, the only folders a remote client may start a
    /// session in (and their subfolders).
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "rush_core::wire::nullvec::deserialize"
    )]
    pub workspaces: Vec<String>,
    /// The other machines this one shows, as a hub.
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "rush_core::wire::nullvec::deserialize"
    )]
    pub peers: Vec<Peer>,
    /// The tailnet https port; 8443 when zero.
    #[serde(rename = "tailscalePort", skip_serializing_if = "zero")]
    pub tailscale_port: i64,
    /// Where serve's SSH listens; 127.0.0.1:2222 when empty.
    #[serde(rename = "sshListen", skip_serializing_if = "String::is_empty")]
    pub ssh_listen: String,
    /// serve's SSH port on the tailnet; 2222 when zero.
    #[serde(rename = "sshPort", skip_serializing_if = "zero")]
    pub ssh_port: i64,
    /// How other devices get to serve: "" this machine only, "tailscale"
    /// or "cloudflare". The plugins' now: read only to move it into them.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reach: String,
    /// Lets in rush itself over SSH: the remote-ssh plugin's.
    #[serde(skip_serializing_if = "is_false")]
    pub ssh: bool,
    /// Has serve keep the peers' sessions in this machine's rush.
    #[serde(rename = "attachPeers", skip_serializing_if = "is_false")]
    pub attach_peers: bool,
    /// The token file of the tunnel serve runs through Cloudflare.
    #[serde(
        rename = "cloudflaredTokenFile",
        skip_serializing_if = "String::is_empty"
    )]
    pub cloudflared: String,
    /// Your own provider's sign-in, in place of a pairing code: absent
    /// unless you set one up (oidc.rs; Rust-only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oidc: Option<crate::oidc::Oidc>,
}

fn zero(n: &i64) -> bool {
    *n == 0
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Another machine's serve.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Peer {
    pub name: String,
    pub url: String,
    /// What signs a request to it: "" when the keychain has it (key).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub token: String,
    /// The keychain item its token is in, a new one each sign-in, where
    /// there's a keychain (Rust-only).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// token is a sign-in of this rush's own, from a pairing code, which
    /// that machine can end by itself; else it's the machine's.
    #[serde(skip_serializing_if = "is_false")]
    pub paired: bool,
}

/// Never its token: a Peer in a log or a failed test says no secret.
impl std::fmt::Debug for Peer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Peer")
            .field("name", &self.name)
            .field("url", &self.url)
            .field("key", &self.key)
            .field("paired", &self.paired)
            .finish_non_exhaustive()
    }
}

/// The tokens read from the keychain, by item: asking it starts a program.
static TOKENS: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

impl Peer {
    /// Its token, from the keychain when that's where it is. Never on the
    /// UI thread the first time.
    pub fn secret(&self) -> Result<String, String> {
        if !self.token.is_empty() || self.key.is_empty() {
            return Ok(self.token.clone());
        }
        let mut have = TOKENS.lock().unwrap_or_else(|e| e.into_inner());
        let have = have.get_or_insert_default();
        if let Some(t) = have.get(&self.key) {
            return Ok(t.clone());
        }
        let t = rush_state::vault()
            .get(&self.key)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .filter(|t| !t.is_empty())
            .ok_or_else(|| {
                format!(
                    "the keychain wouldn't give this rush its sign-in to {}: unlock it, or connect again",
                    self.name
                )
            })?;
        have.insert(self.key.clone(), t.clone());
        Ok(t)
    }

    /// The header that signs a request to it.
    pub fn sign(&self) -> Result<(&'static str, String), String> {
        let t = self.secret()?;
        Ok(if self.paired {
            ("Cookie", format!("rush_token={t}"))
        } else {
            ("Authorization", format!("Bearer {t}"))
        })
    }

    /// Puts its token in the keychain, where there is one, so remote.json
    /// says only which item it's in.
    pub fn keep(&mut self) -> Result<(), String> {
        let v = rush_state::vault();
        if self.token.is_empty() || v.service().is_none() {
            return Ok(());
        }
        let key = format!("{ITEM}{}", hex(&rand_bytes(8)));
        if let Err(e) = keep_item(&key, &self.token) {
            // Over SSH it won't open, and to serve it does.
            if !crate::own::keep(&key, &self.token) {
                return Err(e);
            }
            // Nor would it say here what serve just put there.
            let mut have = TOKENS.lock().unwrap_or_else(|e| e.into_inner());
            have.get_or_insert_default()
                .insert(key.clone(), self.token.clone());
        }
        (self.key, self.token) = (key, String::new());
        Ok(())
    }

    /// Takes its token out of the keychain, once nothing signs with it.
    pub fn forget(&self) {
        if self.key.is_empty() {
            return;
        }
        let _ = rush_state::vault().forget(&self.key);
        let mut have = TOKENS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(h) = have.as_mut() {
            h.remove(&self.key);
        }
    }
}

/// What the keychain items of the machines' sign-ins start with.
const ITEM: &str = "machine-";

/// Whether key is the name [`Peer::keep`] gives an item.
pub(crate) fn is_item(key: &str) -> bool {
    key.strip_prefix(ITEM)
        .is_some_and(|k| k.len() == 16 && k.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Puts token in the keychain as key, and is sure it's there.
pub(crate) fn keep_item(key: &str, token: &str) -> Result<(), String> {
    let v = rush_state::vault();
    v.put(key, token.as_bytes())
        .map_err(|e| format!("the keychain didn't take the sign-in: {e}"))?;
    if v.get(key).ok().as_deref() != Some(token.as_bytes()) {
        let _ = v.forget(key);
        return Err("the keychain didn't keep the sign-in: unlock it and try again".into());
    }
    Ok(())
}

/// Moves the sign-ins a remote.json from before still has written in it to
/// the keychain. Those it won't take stay as they are.
pub fn keep_tokens() {
    let v = rush_state::vault();
    if v.service().is_none()
        || !v.opens_silently()
        || !load_raw().is_ok_and(|c| c.peers.iter().any(|p| !p.token.is_empty()))
    {
        return;
    }
    let _ = update_config(|c| {
        for p in &mut c.peers {
            let _ = p.keep();
        }
    });
}

/// How serve is reached (Config.reach).
pub const REACH_LOCAL: &str = "";
pub const REACH_TAILSCALE: &str = "tailscale";
pub const REACH_CLOUDFLARE: &str = "cloudflare";

/// Where serve listens unless told.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:7878";

/// The https port serve asks for on the tailnet unless remote.json says
/// another (expose.go:23).
pub const TAILSCALE_PORT: i64 = 8443;

/// rush's folder.
pub fn dir() -> PathBuf {
    rush_state::dir()
}

pub(crate) fn config_path() -> PathBuf {
    dir().join("remote.json")
}

/// This machine's name as the hostname gives it, up to its first dot.
pub fn hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: gethostname writes at most buf.len() bytes into buf.
    let r = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    if r != 0 {
        return String::new();
    }
    let n = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let h = String::from_utf8_lossy(&buf[..n]).into_owned();
    h.split('.').next().unwrap_or_default().to_string()
}

/// remote.json with its defaults, and how serve is reached as its plugins
/// say; a missing one is the defaults.
pub fn load_config() -> Result<Config, String> {
    plugins::migrate();
    let (c, err) = match load_raw() {
        Ok(c) => (c, None),
        Err(e) => (Config::default(), Some(e)),
    };
    let mut c = plugins::with_switches(c);
    if c.listen.is_empty() {
        c.listen = DEFAULT_LISTEN.into();
    }
    if c.name.is_empty() {
        c.name = hostname();
    }
    match err {
        Some(e) => Err(e),
        None => Ok(c),
    }
}

/// remote.json as written, without the defaults.
pub fn load_raw() -> Result<Config, String> {
    match std::fs::read(config_path()) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(e.to_string()),
    }
}

/// Holds remote.json for one change; let go when dropped.
fn lock_config() -> Result<std::fs::File, String> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
    let f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(dir().join("remote.json.lock"))
        .map_err(|e| e.to_string())?;
    // SAFETY: flock on a file this holds open.
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(f)
}

/// Changes remote.json with f; a running serve sees it within a few
/// seconds.
pub fn update_config(f: impl FnOnce(&mut Config)) -> Result<(), String> {
    // One at a time over every rush and serve: a change made from what
    // another was changing would bring back a machine just taken away
    // (Rust-only).
    let _one = lock_config()?;
    let mut c = load_raw()?;
    f(&mut c);
    save_config(&c)
}

/// remote.json as it was last read, and the file's time and size then.
static LIVE: Mutex<Option<(Option<SystemTime>, u64, Config)>> = Mutex::new(None);

/// remote.json as it is now, read again only when it has changed: what
/// serve is reached by and lets in can change while it runs.
pub fn current() -> Config {
    plugins::migrate();
    let st = std::fs::metadata(config_path());
    let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(st) = st else {
        *live = None;
        return plugins::with_switches(Config::default());
    };
    let (m, n) = (st.modified().ok(), st.len());
    let stale = live.as_ref().is_none_or(|(lm, ln, _)| *lm != m || *ln != n);
    if stale {
        let c = match load_raw() {
            Ok(c) => c,
            Err(_) => live.as_ref().map(|l| l.2.clone()).unwrap_or_default(),
        };
        *live = Some((m, n, c));
    }
    plugins::with_switches(live.as_ref().map(|l| l.2.clone()).unwrap_or_default())
}

/// Writes remote.json, readable only by you: where there's no keychain it
/// holds peers' tokens.
pub fn save_config(c: &Config) -> Result<(), String> {
    let b = serde_json::to_vec_pretty(c).map_err(|e| e.to_string())?;
    write_private(&config_path(), &b)
}

/// Writes path through a temp file and a rename, readable only by you.
pub(crate) fn write_private(path: &std::path::Path, b: &[u8]) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let parent = path.parent().unwrap_or(path);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)
        .map_err(|e| e.to_string())?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        f.write_all(b).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

impl Config {
    /// The peer called name.
    pub fn peer(&self, name: &str) -> Option<Peer> {
        self.peers.iter().find(|p| p.name == name).cloned()
    }

    /// The tailnet https port, 8443 unless set.
    pub fn tailscale_port_or(&self) -> i64 {
        if self.tailscale_port > 0 {
            self.tailscale_port
        } else {
            TAILSCALE_PORT
        }
    }

    /// Where serve's SSH listens.
    pub fn ssh_listen_or(&self) -> String {
        if self.ssh_listen.is_empty() {
            "127.0.0.1:2222".into()
        } else {
            self.ssh_listen.clone()
        }
    }

    /// serve's SSH port on the tailnet.
    pub fn ssh_port_or(&self) -> i64 {
        if self.ssh_port > 0 {
            self.ssh_port
        } else {
            2222
        }
    }
}

/// Random bytes from the system.
pub(crate) fn rand_bytes(n: usize) -> Vec<u8> {
    use ring::rand::SecureRandom;
    let mut b = vec![0u8; n];
    // The system's generator doesn't fail on macOS or Linux.
    let _ = ring::rand::SystemRandom::new().fill(&mut b);
    b
}

/// b as lowercase hex.
pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The keychain item with this machine's own token, and the file that says
/// it's there: a keychain that won't answer isn't one that has none, and
/// making another token would sign out every hub.
const OWN: &str = "serve-token";
const OWN_KEPT: &str = "remote-token.kept";

fn good(t: &str) -> bool {
    t.len() >= 32
}

/// This machine's serve token, made on first use: in the keychain where
/// there is one, else in a file only you can read (Go's, everywhere). One
/// in the file from before moves to the keychain. `rush remote token new`
/// changes it, once serve restarts. serve asks for it before it listens,
/// often unattended, so a keychain that would open a window
/// is left alone: the token is in the file until one opens without.
pub fn token() -> Result<String, String> {
    let _one = lock_config()?;
    let v = rush_state::vault();
    let (file, kept) = (dir().join("remote-token"), dir().join(OWN_KEPT));
    let written = std::fs::read_to_string(&file)
        .map(|b| b.trim().to_string())
        .ok()
        .filter(|t| good(t));
    if v.service().is_none() {
        return match written {
            Some(t) => Ok(t),
            None => new_token_in(&file),
        };
    }
    let opens = v.opens_silently();
    if written.is_none() && kept.exists() {
        return opens
            .then(|| v.get(OWN).ok())
            .flatten()
            .and_then(|b| String::from_utf8(b).ok())
            .filter(|t| good(t))
            .ok_or_else(|| {
                "the keychain wouldn't give this machine's token: unlock it, or make another with rush remote token new".into()
            });
    }
    let t = written.unwrap_or_else(|| hex(&rand_bytes(32)));
    if !opens
        || v.put(OWN, t.as_bytes()).is_err()
        || v.get(OWN).ok().as_deref() != Some(t.as_bytes())
    {
        // No keychain to use (a locked one, over SSH): as before it.
        if !file.exists() {
            write_private(&file, format!("{t}\n").as_bytes())?;
        }
        return Ok(t);
    }
    write_private(&kept, b"in the keychain\n")?;
    let _ = std::fs::remove_file(&file);
    Ok(t)
}

fn new_token_in(file: &std::path::Path) -> Result<String, String> {
    let t = hex(&rand_bytes(32));
    write_private(file, format!("{t}\n").as_bytes())?;
    Ok(t)
}

/// Another token for this machine, the old one no use once serve restarts.
pub fn renew_token() -> Result<String, String> {
    {
        let _one = lock_config()?;
        for f in ["remote-token", OWN_KEPT] {
            match std::fs::remove_file(dir().join(f)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
                _ => {}
            }
        }
    }
    token()
}

/// Where bin is on PATH, as exec.LookPath finds it.
pub fn look_path(bin: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(bin)).find(|p| {
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

/// a, or b when a is empty.
pub(crate) fn or(a: &str, b: &str) -> String {
    if a.is_empty() { b.into() } else { a.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_writes_as_go_does() {
        let c = Config {
            listen: "127.0.0.1:9".into(),
            peers: vec![Peer {
                name: "mini".into(),
                url: "http://x".into(),
                token: "t".into(),
                ..Peer::default()
            }],
            ..Config::default()
        };
        let s = serde_json::to_string(&c).unwrap();
        assert_eq!(
            s,
            r#"{"listen":"127.0.0.1:9","peers":[{"name":"mini","url":"http://x","token":"t"}]}"#
        );
        let back: Config = serde_json::from_str(r#"{"peers":null,"workspaces":null}"#).unwrap();
        assert!(back.peers.is_empty());
        assert_eq!(c.tailscale_port_or(), 8443);
        assert_eq!(c.ssh_listen_or(), "127.0.0.1:2222");
        assert_eq!(c.ssh_port_or(), 2222);
        assert_eq!(c.peer("mini").unwrap().url, "http://x");
        assert!(c.peer("other").is_none());
    }
}
