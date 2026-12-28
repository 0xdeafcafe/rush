//! Signing in and switching on a Mac whose Keychain won't open, as over SSH
//! or on a server nobody has unlocked: Claude Code then keeps a sign-in in
//! .credentials.json, and rush has to find it there and keep it where every
//! session can read it. Rust-only: Go rush knew only the Keychain there.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use rush_state::vault::keychain::{self, Pretend, set_pretend};
use tempfile::TempDir;

use super::*;
use crate::home::{adopt_login_into, forget_login, has_home, home_of, use_login, using};

/// A rush home and a ~/.claude of its own, and how the Keychain is now.
/// The files outlive a change of session, as rush's do.
struct Mac {
    t: TempDir,
    root: Account,
    scratches: std::cell::Cell<u32>,
}

impl Drop for Mac {
    fn drop(&mut self) {
        set_pretend(None);
        rush_state::set_thread_dir(None);
    }
}

impl Mac {
    fn new() -> Mac {
        let t = tempfile::tempdir().unwrap();
        rush_state::set_thread_dir(Some(t.path().join("rush")));
        let root = Account::at("", t.path().join(".claude"));
        fs::create_dir_all(&root.config_dir).unwrap();
        fs::write(root.state_path(), r#"{"hasCompletedOnboarding":true}"#).unwrap();
        Mac {
            t,
            root,
            scratches: Default::default(),
        }
    }

    /// Goes on in an SSH session: the Keychain won't open.
    fn ssh(&self) {
        set_pretend(Some(Pretend::Refuses));
    }

    /// Goes on where the Keychain opens: at the Mac, or rush serve there.
    fn at_it(&self) {
        set_pretend(Some(Pretend::Opens));
    }

    /// A folder as `claude auth login` leaves it: the sign-in in the
    /// Keychain when it opens, else in its file.
    fn claude_signs_in(&self, id: &str, refresh: &str, until: i64) -> Account {
        let n = self.scratches.get() + 1;
        self.scratches.set(n);
        let a = Account::at(
            "sign-in",
            self.t.path().join(format!("rush/signin-{n:08x}")),
        );
        fs::create_dir_all(&a.config_dir).unwrap();
        let prof = format!(r#"{{"accountUuid":"{id}","emailAddress":"{id}@x"}}"#);
        fs::write(a.state_path(), format!(r#"{{"oauthAccount":{prof}}}"#)).unwrap();
        claude_writes(&a, &cred(refresh, until));
        a
    }

    fn add(&self, id: &str, refresh: &str, until: i64) -> Login {
        let l = adopt_login_into(&self.claude_signs_in(id, refresh, until), &self.root);
        named(l.expect("the sign-in is kept"))
    }

    fn file_of(&self, id: &str) -> std::path::PathBuf {
        self.t.path().join(format!("rush/logins/{id}.json"))
    }
}

fn named(mut l: Login) -> Login {
    l.name = l.id.clone();
    l
}

fn cred(refresh: &str, until: i64) -> Vec<u8> {
    format!(r#"{{"claudeAiOauth":{{"refreshToken":"{refresh}","expiresAt":{until}}}}}"#)
        .into_bytes()
}

/// Claude Code's own write, as measured on 2.1.357: the Keychain, its file
/// gone then, or the file when that won't open.
fn claude_writes(a: &Account, cred: &[u8]) {
    let file = a.config_dir.join(".credentials.json");
    match keychain::write(&a.keychain_service(), &user(), cred) {
        Ok(()) => drop(fs::remove_file(file)),
        Err(_) => fs::write(file, cred).unwrap(),
    }
}

/// The refresh token Claude Code would run on in folder a.
fn runs_on(a: &Account) -> Option<String> {
    oauth::refresh_token(&read_creds(a).ok()?)
}

fn vaults(id: &str) -> Option<String> {
    oauth::refresh_token(&the_vault().get(id).ok()?)
}

fn is(want: &str) -> Option<String> {
    Some(want.into())
}

fn mode(p: &Path) -> u32 {
    fs::metadata(p).unwrap().permissions().mode() & 0o777
}

// The server's own case: Claude Code signs in and says so, its sign-in in
// .credentials.json, and rush said "not signed in" as it looked only in the
// Keychain. Kept now, it's there after a restart, in a new SSH session, and
// for the rush serve that can open the Keychain.
#[test]
fn an_account_added_over_ssh_lasts() {
    let mac = Mac::new();
    mac.ssh();
    let scratch = mac.claude_signs_in("ssh-add", "r1", 100);
    let l = named(adopt_login_into(&scratch, &mac.root).expect("the sign-in is kept"));
    assert_eq!((l.id.as_str(), l.email.as_str()), ("ssh-add", "ssh-add@x"));
    assert!(!scratch.config_dir.exists(), "the vault's is the only copy");
    let file = mac.file_of("ssh-add");
    assert_eq!(mode(&file), 0o600, "only you can read it");
    assert_eq!(mode(file.parent().unwrap()), 0o700);
    // Everything is read from the disk each time, as by a new process.
    for session in [Mac::ssh, Mac::at_it, Mac::ssh] {
        session(&mac);
        assert_eq!(vaults("ssh-add"), is("r1"));
        use_login(&mac.root, &l).unwrap();
        assert_eq!(using(), "ssh-add");
        assert_eq!(runs_on(&home_of("ssh-add")), is("r1"));
    }
}

// Claude Code writes its file whatever the Keychain fails with, so rush
// takes the sign-in in whatever that was.
#[test]
fn an_account_is_kept_whatever_the_keychain_fails_with() {
    let mac = Mac::new();
    set_pretend(Some(Pretend::Fails));
    let l = mac.add("fails", "r1", 100);
    use_login(&mac.root, &l).unwrap();
    assert_eq!(runs_on(&home_of("fails")), is("r1"));
    mac.at_it();
    assert_eq!(vaults("fails"), is("r1"));
}

// Where the Keychain opens, nothing is any different: sign-ins are in it
// and in no file.
#[test]
fn where_the_keychain_opens_it_keeps_them() {
    let mac = Mac::new();
    mac.at_it();
    let l = mac.add("at-it", "r1", 100);
    use_login(&mac.root, &l).unwrap();
    assert_eq!(vaults("at-it"), is("r1"));
    assert_eq!(runs_on(&home_of("at-it")), is("r1"));
    assert!(!mac.file_of("at-it").exists());
    assert!(!creds_file(&home_of("at-it")).exists());
}

// An account from before, its sign-in in the Keychain: over SSH rush says
// that's why it can't switch, not that it has none, and leaves the account
// in use as it is. Signed in to again there, it works in every session.
#[test]
fn an_account_in_the_keychain_says_so_over_ssh_and_can_be_signed_in_again() {
    let mac = Mac::new();
    mac.at_it();
    let old = mac.add("again-old", "spent", 100);
    let other = mac.add("again-other", "o1", 100);
    mac.ssh();
    let other = {
        // One that works there, to switch from.
        let _ = other;
        mac.add("again-other", "o2", 200)
    };
    use_login(&mac.root, &other).unwrap();

    let err = use_login(&mac.root, &old).unwrap_err().to_string();
    assert!(err.contains("won't open the Keychain"), "{err}");
    assert!(!err.contains("has no sign-in"), "{err}");
    assert_eq!(using(), "again-other", "the account in use is left alone");
    assert_eq!(
        the_vault().cred("again-old"),
        Err(OauthError::KeychainShut),
        "nor does it count as signed out"
    );

    let old = mac.add("again-old", "new", 300);
    for session in [Mac::ssh, Mac::at_it, Mac::ssh] {
        session(&mac);
        use_login(&mac.root, &old).unwrap();
        assert_eq!(vaults("again-old"), is("new"), "not the one it replaced");
        assert_eq!(runs_on(&home_of("again-old")), is("new"));
    }
}

// An expired account signed in to again, its home there already with the
// old sign-in in the file: the home gets the new one.
#[test]
fn signing_in_again_reaches_the_accounts_home() {
    let mac = Mac::new();
    mac.ssh();
    let l = mac.add("home-again", "old", 100);
    use_login(&mac.root, &l).unwrap();
    assert_eq!(runs_on(&home_of("home-again")), is("old"));
    mac.add("home-again", "new", 200);
    assert_eq!(runs_on(&home_of("home-again")), is("new"));
    assert_eq!(vaults("home-again"), is("new"));
}

#[test]
fn switching_between_several_over_ssh() {
    let mac = Mac::new();
    mac.ssh();
    let all: Vec<Login> = ["sw-a", "sw-b", "sw-c"]
        .iter()
        .map(|id| mac.add(id, &format!("r-{id}"), 100))
        .collect();
    for l in all.iter().chain(all.iter().rev()) {
        use_login(&mac.root, l).unwrap();
        assert_eq!(using(), l.id);
        assert_eq!(runs_on(&home_of(&l.id)), is(&format!("r-{}", l.id)));
    }
    for l in &all {
        assert_eq!(vaults(&l.id), is(&format!("r-{}", l.id)));
    }
    forget_login("sw-b").unwrap();
    assert_eq!(vaults("sw-b"), None);
    assert!(!has_home(&home_of("sw-b")));
    assert_eq!(vaults("sw-a"), is("r-sw-a"), "the others stay");
}

// A sign-in that fails, at whichever step, touches no account there is, and
// one Claude Code did make isn't thrown away with it.
#[test]
fn a_failed_sign_in_leaves_everything_as_it_was() {
    let mac = Mac::new();
    mac.ssh();
    let l = mac.add("fail-kept", "r1", 100);
    use_login(&mac.root, &l).unwrap();
    let unchanged = |what: &str| {
        assert_eq!(vaults("fail-kept"), is("r1"), "{what}");
        assert_eq!(runs_on(&home_of("fail-kept")), is("r1"), "{what}");
        assert_eq!(using(), "fail-kept", "{what}");
    };

    // Given up on in the browser: no one is signed in there.
    let a = mac.claude_signs_in("fail-new", "n1", 100);
    fs::write(a.state_path(), "{}").unwrap();
    let e = adopt_login_into(&a, &mac.root).unwrap_err().to_string();
    assert_eq!(e, "Claude Code didn't finish signing in");
    unchanged("given up");

    // Signed in, says the state file, but with no sign-in to be found.
    let a = mac.claude_signs_in("fail-new", "n1", 100);
    fs::remove_file(creds_file(&a)).unwrap();
    let e = adopt_login_into(&a, &mac.root).unwrap_err().to_string();
    assert!(e.contains("its sign-in can't be read"), "{e}");
    unchanged("no sign-in");

    // Signed in, and nowhere to keep it.
    let logins = mac.t.path().join("rush/logins");
    let set = |m: u32| fs::set_permissions(&logins, fs::Permissions::from_mode(m)).unwrap();
    set(0o500);
    let a = mac.claude_signs_in("fail-new", "n1", 100);
    let r = adopt_login_into(&a, &mac.root);
    set(0o700);
    let e = r.unwrap_err().to_string();
    assert!(e.starts_with("signed in, but rush couldn't keep it"), "{e}");
    assert!(e.contains("signin-"), "it says where it is: {e}");
    assert!(!e.contains("n1"), "and not what it is: {e}");
    assert_eq!(runs_on(&a), is("n1"), "the sign-in is still there");
    unchanged("not kept");

    // Tried again from there, it's taken in.
    adopt_login_into(&a, &mac.root).unwrap();
    assert_eq!(vaults("fail-new"), is("n1"));
}

// rush serve refreshes sign-ins too, where the Keychain opens: one that
// SSH sessions run on stays where they can read it.
#[test]
fn a_refresh_by_serve_does_not_move_a_sign_in_out_of_reach() {
    let mac = Mac::new();
    mac.ssh();
    let l = mac.add("serve", "r1", 100);
    use_login(&mac.root, &l).unwrap();
    mac.at_it();
    write_creds(&home_of("serve"), &cred("r2", 200)).unwrap();
    the_vault().put("serve", &cred("r2", 200)).unwrap();
    mac.ssh();
    assert_eq!(runs_on(&home_of("serve")), is("r2"));
    assert_eq!(vaults("serve"), is("r2"));
}

// Claude Code itself, run where the Keychain opens, moves a folder's
// sign-in into it. An SSH session then has the vault's copy to go back to.
#[test]
fn a_home_claude_code_moved_to_the_keychain_comes_back() {
    let mac = Mac::new();
    mac.ssh();
    let l = mac.add("moved", "r1", 100);
    use_login(&mac.root, &l).unwrap();
    let home = home_of("moved");
    mac.at_it();
    claude_writes(&home, &cred("r2", 200));
    the_vault().keep(&home).unwrap(); // rush serve's look round
    mac.ssh();
    assert_eq!(runs_on(&home), None, "out of an SSH session's reach");
    use_login(&mac.root, &l).unwrap();
    assert_eq!(runs_on(&home), is("r2"));
}

// A folder's two copies can part: an older one never replaces the vault's.
#[test]
fn an_older_sign_in_never_replaces_a_newer_one() {
    let mac = Mac::new();
    mac.ssh();
    let l = mac.add("older", "new", 200);
    use_login(&mac.root, &l).unwrap();
    let home = home_of("older");
    fs::write(creds_file(&home), cred("old", 100)).unwrap();
    the_vault().keep(&home).unwrap();
    assert_eq!(vaults("older"), is("new"));
    fs::write(creds_file(&home), cred("newest", 300)).unwrap();
    the_vault().keep(&home).unwrap();
    assert_eq!(vaults("older"), is("newest"));
    // Nor does an older one filed over SSH hide the Keychain's newer one.
    mac.at_it();
    the_vault().0.put("older", &cred("kept", 400)).unwrap();
    assert_eq!(vaults("older"), is("kept"));
}
