//! config.rs's saves as Settings sees them: a change made through the
//! frame's save or hold reaches the copy of the config Settings holds.

use crate::config::{hold, hold_writers, queue, save, write_waiting};
use crate::screens::accounts::askrush::on_config;
use crate::screens::settings::{config, config_mut, use_store};

/// A rush folder of this test's own: others run beside it.
fn own_folder() -> tempfile::TempDir {
    let d = tempfile::tempdir().expect("a temp dir");
    rush_state::set_thread_dir(Some(d.path().to_path_buf()));
    d
}

/// A change is made in Settings' copy of the config too, so a setting
/// changed there afterwards doesn't save the old value back.
#[test]
fn a_change_reaches_settings_copy() {
    let _d = own_folder();
    let mut m = crate::new_model("t");
    use_store(&mut m, rush_state::Store::load());
    let mark = "settings-copy-test".to_string();
    let f = mark.clone();
    save(&mut m, "couldn't", move |c| {
        c.onboarding.steps.push(f.clone())
    });
    let held = &config_mut(&mut m).onboarding.steps;
    assert!(held.contains(&mark), "{held:?}");
    let disk = rush_state::Store::load().config.onboarding.steps;
    assert!(disk.contains(&mark), "{disk:?}");
}

/// A change kept off the UI is held in rush's one config too, so a
/// whole save after doesn't write the old value back.
#[test]
fn a_kept_change_is_held() {
    let _d = own_folder();
    let mut m = crate::new_model("t");
    use_store(&mut m, rush_state::Store::load());
    hold(&mut m, |c| c.set_view("agent"));
    assert_eq!(config(&m).view, "agent");
}

/// config.json taken in from outside while a change of rush's waits
/// to be written keeps that change.
#[test]
fn an_outside_reload_keeps_waiting_changes() {
    let _d = own_folder();
    let mut m = crate::new_model("t");
    use_store(&mut m, rush_state::Store::load());
    {
        // No writer takes it meanwhile (other tests write too).
        let _g = hold_writers();
        queue(|c| c.onboarding.steps.push("reload-test-waiting".into()));
        on_config(&mut m, br#"{"groupBy":"agent"}"#);
    }
    let c = config(&m);
    assert_eq!(c.group_by, "agent");
    assert!(
        c.onboarding
            .steps
            .iter()
            .any(|s| s == "reload-test-waiting")
    );
    write_waiting().unwrap();
}

/// As another rush does: config.json changed under this one.
fn another_rush(f: impl FnOnce(&mut serde_json::Value)) {
    let path = rush_state::dir().join("config.json");
    let mut v: serde_json::Value = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    f(&mut v);
    std::fs::write(&path, serde_json::to_vec(&v).unwrap()).unwrap();
}

/// The logins on disk, and those this rush holds, by id.
fn logins(m: &mut crate::model::Model) -> (Vec<String>, Vec<String>) {
    let ids = |c: &rush_state::Config| c.logins.iter().map(|l| l.id.clone()).collect();
    (ids(&rush_state::Store::load().config), ids(config(m)))
}

/// An account added in one rush while another runs isn't lost when the
/// other saves its settings, whichever of the two ways it does: it had
/// taken the first save's read of the file for its own, never took the
/// account in, and wrote its whole copy over it.
#[test]
fn an_account_added_by_another_rush_is_kept() {
    let _d = own_folder();
    let mut m = crate::new_model("t");
    use_store(&mut m, rush_state::Store::load());
    let add = |id: &'static str| {
        another_rush(move |v| {
            let l = serde_json::json!({"id": id, "name": id, "email": "x@x"});
            match v["logins"].as_array_mut() {
                Some(a) => a.push(l),
                None => v["logins"] = serde_json::json!([l]),
            }
        });
    };
    add("one");
    // Before this rush has looked at the file again.
    config_mut(&mut m).group_by = "agent".into();
    crate::accounts::save(&mut m);
    write_waiting().unwrap();
    assert_eq!(logins(&mut m).0, ["one"], "a whole save dropped it");

    add("two");
    save(&mut m, "couldn't", |c| c.set_view("agent"));
    write_waiting().unwrap();
    // The watcher's look at the file, which then has both changes in it.
    let b = rush_state::config_on_disk().expect("the other's change still shows");
    on_config(&mut m, &b);
    let want = vec!["one".to_string(), "two".to_string()];
    assert_eq!(logins(&mut m), (want.clone(), want));
    let c = config(&m);
    assert_eq!((c.group_by.as_str(), c.view.as_str()), ("agent", "agent"));
}
