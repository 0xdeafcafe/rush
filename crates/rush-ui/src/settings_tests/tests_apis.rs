//! Models › Providers: an API of your own added, its models and one
//! typed picked like any other's, and taken away. The network's part is
//! rush-providers' own test's; the keychain is never touched.

use rush_core::text::Line;
use rush_providers::apis::{Found, Served};
use rush_state::Store;
use rush_state::config::Api;

use super::common::{prov_label, reg};
use super::{PAGE_PROVIDERS, apis, config, dialog, open_dialog, providers, use_store};
use crate::frame::Press;
use crate::model::Model;

fn model() -> (Model, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("a temp dir");
    rush_state::set_thread_dir(Some(dir.path().to_path_buf()));
    rush_state::set_thread_cache_dir(Some(dir.path().join("cache")));
    let mut m = crate::new_model("0.1.0");
    (m.w, m.h) = (140, 50);
    use_store(&mut m, Store::load_with_env(&|_| None));
    (m, dir)
}

fn typed(m: &mut Model, s: &str) {
    for c in s.chars() {
        m.press_key(&Press::of(&c.to_string()).expect("a key"));
    }
    m.press_key(&Press::of("enter").expect("enter"));
}

fn screen(m: &mut Model) -> String {
    m.frame().iter().map(|l: &Line| l.plain() + "\n").collect()
}

fn example() -> Found {
    Found {
        api: Api {
            id: "example-api".into(),
            name: "Example API".into(),
            url: "https://api.example.test/v1".into(),
            messages: "https://api.example.test".into(),
            chat: "https://api.example.test/v1".into(),
            ..Api::default()
        },
        models: vec![Served {
            id: "big-1".into(),
            context: 262_144,
            images: true,
        }],
    }
}

/// Its name, address and key are asked for in turn; a name that's taken
/// and an address a key wouldn't be safe with are asked again.
#[test]
fn adding_asks_three_things() {
    let (mut m, _d) = model();
    m.set_place(crate::frame::places::PlaceId::Harnesses);
    open_dialog(&mut m, PAGE_PROVIDERS);
    let f = screen(&mut m);
    assert!(f.contains("+ Add an API"), "{f}");
    m.press_key(&Press::of("+").unwrap());
    assert_eq!(dialog(&m).asking, "What do you call it?");
    typed(&mut m, "...");
    assert_eq!(dialog(&m).asking, "What do you call it?", "no name in that");
    super::dialog_mut(&mut m).input.clear();
    typed(&mut m, "Example");
    assert_eq!(dialog(&m).asking, "Example's address");
    let d: String = dialog(&m).input.iter().collect();
    assert_eq!(d, "https://");
    super::dialog_mut(&mut m).input.clear();
    typed(&mut m, "http://api.example.test");
    assert_eq!(dialog(&m).asking, "Example's address", "in the clear");
    super::dialog_mut(&mut m).input.clear();
    typed(&mut m, "https://api.example.test");
    assert_eq!(dialog(&m).asking, "Example's key (enter for none)");
    assert!(dialog(&m).secret);
    typed_only(&mut m, "sk-abc");
    let f = screen(&mut m);
    assert!(!f.contains("sk-abc"), "a key is never shown:\n{f}");
    // What's been given so far, beside the list.
    assert!(
        f.contains("https://api.example.test") && f.contains("▍ key"),
        "{f}"
    );
}

fn typed_only(m: &mut Model, s: &str) {
    for c in s.chars() {
        m.press_key(&Press::of(&c.to_string()).expect("a key"));
    }
}

/// #api with a name and an address asks only for the key.
#[test]
fn the_command_asks_for_the_rest() {
    let (mut m, _d) = model();
    m.command("#api Example https://api.example.test/v1");
    assert_eq!(dialog(&m).asking, "Example's key (enter for none)");
    let f = screen(&mut m);
    assert!(f.contains("Example's key"), "asked where it's seen:\n{f}");
    assert!(f.contains("Add an API"), "beside what it is:\n{f}");
}

/// Once it answers it's a provider: its own page, its models, one you add
/// first among them, and gone without a trace when taken away.
#[test]
fn added_it_is_a_provider_like_any_other() {
    let (mut m, _d) = model();
    m.set_place(crate::frame::places::PlaceId::Harnesses);
    open_dialog(&mut m, PAGE_PROVIDERS);
    let f = example();
    rush_providers::apis::keep_served(&f.api.id, &f.models).unwrap();
    apis::found(&mut m, f);
    assert_eq!(prov_label("example-api"), "Example API · API key");
    assert!(config(&m).has_api_key("example-api"));
    // Shown at once, by its own name, on whichever harness is here.
    if reg().runs("pi") || reg().runs("claude") {
        assert_eq!(providers::picked(&m), "example-api");
        assert!(providers::set_up(&m, "example-api"), "it has its key");
        let f = screen(&mut m);
        let (head, rest) = f.split_once("Not set up").expect("both parts");
        assert!(head.contains("Example API"), "it's set up:\n{head}{rest}");
    }
    let ids = || -> Vec<String> {
        let c = reg().choices_of("example-api-pi").expect("choices");
        c.models.into_iter().map(|m| m.id).collect()
    };
    assert_eq!(ids(), ["big-1"]);
    let secs = providers::provider_form(&m, "example-api");
    let titles: Vec<_> = secs.iter().map(|s| s.title.clone()).collect();
    assert!(titles.iter().any(|t| t == "Models"), "{titles:?}");
    assert!(
        secs[0].rows.iter().any(|r| r.label == "big-1"),
        "its models first"
    );
    let add = secs
        .iter()
        .flat_map(|s| &s.rows)
        .find(|r| r.label == "Add a model")
        .expect("a row that adds one");
    (add.run.as_ref().unwrap())(&mut m, "brand-new-model");
    assert_eq!(ids(), ["brand-new-model", "big-1"]);
    let n = crate::screens::accounts::newcmd::parse_new(&m, "example-api/never-listed fix it");
    if let Ok(n) = n {
        assert_eq!(
            (n.o.model.as_str(), n.task.as_str()),
            ("never-listed", "fix it")
        );
    }
    super::config_mut(&mut m).drop_api("example-api");
    super::changed(&mut m);
    assert!(reg().get("example-api-pi").is_none());
    assert!(config(&m).apis.is_empty() && config(&m).more_models.is_empty());
}
