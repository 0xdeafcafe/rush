//! Settings › Providers: an API of your own, added by its name, address
//! and key (rush-providers' apis.rs finds out the rest), and a model added
//! to any provider before rush knows of it. Rust-only.

use std::rc::Rc;

use rush_core::text::Line;
use rush_providers::apis::{self, Found};
use rush_state::config::Api;

use super::common::{load_models, prov_name, prov_of, reg};
use super::form::{Section, Setting};
use super::{PAGE_PROVIDERS, ask, ask_secret, config, config_mut, dialog, dialog_mut, open_dialog};
use crate::frame::Out;
use crate::frame::places::PlaceId;
use crate::model::Model;
use crate::style::*;

/// The list's last line's id: it's no provider's, which are words.
pub const ADD: &str = "+api";

/// What an API with no key of its own is asked with: rush runs none
/// without one, and a server that wants none doesn't look.
const NO_KEY: &str = "no-key";

/// The API id is, when you added it.
pub fn api_of(m: &Model, id: &str) -> Option<Api> {
    config(m).apis.iter().find(|a| a.id == id).cloned()
}

/// What adding one takes, beside the list's last line.
pub fn about_adding(w: usize) -> Vec<Line> {
    let mut out = vec![line([spb("Add an API", TEXT)]), Line::new()];
    for s in [
        "Its name, address and key: rush asks it which models it has and how it answers, and runs it in every harness that speaks that.",
        "OpenRouter, a company's gateway, LM Studio or vLLM on your network: anything that answers as Anthropic's or OpenAI's API does.",
        "Asking runs no model, so it costs nothing. The key is kept with your others.",
    ] {
        out.extend(wrap(s, w).into_iter().map(|l| line([sp(l, DIM)])));
        out.push(Line::new());
    }
    out.push(line([
        spb("#api", ORANGE),
        sp(" name address", TEXT),
        sp("  does the same from anywhere", FAINT),
    ]));
    out
}

/// #api [name [address]]: asks for what's not given, then adds it.
pub fn command(m: &mut Model, arg: &str) -> Out {
    m.set_place(PlaceId::Harnesses);
    open_dialog(m, PAGE_PROVIDERS);
    let mut w = arg.split_whitespace();
    let (name, url) = (w.next().unwrap_or(""), w.next().unwrap_or(""));
    if name.is_empty() {
        return add(m);
    }
    named(m, name, url)
}

/// Asks for the name of one to add.
pub fn add(m: &mut Model) -> Out {
    super::providers::to_adding(m);
    ask(
        m,
        "What do you call it?",
        "",
        Rc::new(|m: &mut Model, v: &str| named(m, v, "")),
    );
    Out::Draw
}

fn named(m: &mut Model, name: &str, url: &str) -> Out {
    if let Some(why) = apis::taken(reg(), config(m), name) {
        m.flash_err(&why);
        return add(m);
    }
    if !url.is_empty() {
        return addressed(m, name, url);
    }
    super::providers::to_adding(m);
    ask_address(m, name, "https://");
    Out::Draw
}

/// Asks for the address again, with what was typed still there.
fn ask_address(m: &mut Model, name: &str, url: &str) {
    let n = name.to_string();
    ask(
        m,
        &format!("{name}'s address"),
        url,
        Rc::new(move |m: &mut Model, v: &str| addressed(m, &n, v)),
    );
}

fn addressed(m: &mut Model, name: &str, url: &str) -> Out {
    super::providers::to_adding(m);
    let (n, u) = (name.to_string(), url.to_string());
    if let Some(why) = apis::refused(url) {
        m.flash_err(&why);
        ask_address(m, name, url);
        return Out::Draw;
    }
    ask_secret(
        m,
        &format!("{name}'s key (enter for none)"),
        Rc::new(move |m: &mut Model, v: &str| {
            let key = if v.is_empty() { NO_KEY } else { v };
            look(m, &n, &u, Some(key.to_string()))
        }),
    );
    dialog_mut(m).allow_empty = true;
    Out::Draw
}

/// Asks the API what it is, off the UI, and keeps it when it answers: with
/// key, or the one kept already.
fn look(m: &mut Model, name: &str, url: &str, key: Option<String>) -> Out {
    m.flash(&format!("asking {name} what it is…"));
    let (n, u) = (name.to_string(), url.to_string());
    let adding = key.is_some();
    m.later(
        move || -> Result<Found, String> {
            let id = apis::id_of(&n);
            let k = key
                .clone()
                .unwrap_or_else(|| rush_state::vault::api_key(&id));
            let f = apis::look(&n, &u, if k == NO_KEY { "" } else { &k })?;
            if let Some(k) = key {
                rush_state::vault::put_api_key(&id, &k)
                    .map_err(|e| format!("its key can't be kept: {e}"))?;
            }
            apis::keep_served(&id, &f.models)
                .map_err(|e| format!("its models can't be kept: {e}"))?;
            Ok(f)
        },
        {
            let (name, url) = (name.to_string(), url.to_string());
            move |m, r| match r {
                Ok(f) => found(m, f),
                Err(e) if adding => {
                    m.fail(&format!("{name} isn't added: {e}"));
                    // Back to its address, unless you've gone on to
                    // something else meanwhile.
                    let d = dialog(m);
                    if d.asking.is_empty()
                        && d.page == PAGE_PROVIDERS
                        && super::providers::picked(m) == ADD
                    {
                        ask_address(m, &name, &url);
                    }
                    Out::Draw
                }
                Err(e) => {
                    m.fail(&format!("{name} stays as it was: {e}"));
                    Out::Draw
                }
            }
        },
    );
    Out::Draw
}

/// Keeps an API that answered, and goes to it.
pub fn found(m: &mut Model, f: Found) -> Out {
    let (id, name) = (f.api.id.clone(), f.api.name.clone());
    let c = config_mut(m);
    c.put_api(f.api);
    c.mark_api_key(&id, true);
    super::changed(m);
    apis::sync(reg(), config(m)); // its models too, when only they changed
    let hs: Vec<String> = reg()
        .harnesses(&id)
        .iter()
        .map(|k| reg().harness_label(k.as_str()))
        .collect();
    let n = f.models.len();
    let ms = match n {
        0 => "it lists no models: add the ones you use".to_string(),
        1 => "1 model".into(),
        n => format!("{n} models"),
    };
    super::providers::open_item(m, &id);
    m.flash(&format!("{name} is ready: {ms}, in {}", hs.join(", ")));
    Out::Draw
}

/// The rows of an API you added: its address, asked again or changed, and
/// taking it away.
pub fn section(m: &Model, id: &str) -> Option<Section> {
    let a = api_of(m, id)?;
    let speaks: Vec<&str> = [
        (&a.messages, "Anthropic's Messages"),
        (&a.responses, "OpenAI's Responses"),
        (&a.chat, "OpenAI's Chat Completions"),
    ]
    .into_iter()
    .filter(|(u, _)| !u.is_empty())
    .map(|(_, s)| s)
    .collect();
    let address = {
        let a = a.clone();
        Setting {
            label: "Address".into(),
            value: a.url.clone(),
            typed: true,
            what: format!(
                "Where {} is. It answers {}. A new one is asked before it's kept.",
                a.name,
                speaks.join(", ")
            ),
            run: Some(Rc::new(move |m, v| look(m, &a.name, v, None))),
            ..Setting::default()
        }
    };
    let again = act(
        "Ask it for its models again",
        &format!(
            "Reads {}'s list of models, and how it answers, again.",
            a.name
        ),
        "ask",
        {
            let a = a.clone();
            Rc::new(move |m: &mut Model| look(m, &a.name, &a.url, None))
        },
    );
    let away = act(
        "Take it away",
        &format!(
            "Forgets {}, its key and the models you added to it. Its sessions stay, and can't go on until it's added again.",
            a.name
        ),
        "take away",
        Rc::new(move |m: &mut Model| remove(m, &a)),
    );
    Some(Section::new("This API", vec![address, again, away]))
}

/// A row that does one thing on enter.
fn act(label: &str, what: &str, word: &str, f: Rc<dyn Fn(&mut Model) -> Out>) -> Setting {
    let l = label.to_string();
    Setting {
        label: label.into(),
        line: Some(Rc::new(move |_| line([sp(l.clone(), TEXT)]))),
        what: what.into(),
        keys: vec!["enter".into(), word.into()],
        key: Some(Rc::new(move |m, s| match s {
            "enter" => f(m),
            _ => Out::Pass,
        })),
        ..Setting::default()
    }
}

fn remove(m: &mut Model, a: &Api) -> Out {
    let (id, name) = (a.id.clone(), a.name.clone());
    m.ask(crate::frame::confirm::Confirm::new(
        format!("Take {name} and its key away?"),
        move |m| {
            let (id, name) = (id.clone(), name.clone());
            let gone = id.clone();
            m.later(
                move || rush_state::vault::put_api_key(&gone, "").map_err(|e| e.to_string()),
                move |m, r| {
                    if let Err(e) = r {
                        m.fail(&e);
                        return Out::Draw;
                    }
                    config_mut(m).drop_api(&id);
                    super::changed(m);
                    let d = dialog_mut(m);
                    (d.inside, d.cursor, d.pick) = (false, 0, 0);
                    m.flash(&format!("{name} is gone"));
                    Out::Draw
                },
            );
            Out::Draw
        },
    ));
    Out::Draw
}

/// The models you added to provider id, and the row that adds one.
pub fn models_section(m: &Model, id: &str) -> Section {
    let p = prov_of(id);
    let name = prov_name(id);
    let mut rows = vec![{
        let p = p.clone();
        Setting {
            label: "Add a model".into(),
            unset: "type its id".into(),
            typed: true,
            what: format!(
                "Any model {name} serves, by the id it goes by there, before rush knows of it: offered first wherever {name}'s are, and in #new.",
            ),
            run: Some(Rc::new(move |m, v| add_model(m, &p, v))),
            ..Setting::default()
        }
    }];
    for id in config(m).more_models.get(&p).into_iter().flatten() {
        let (p, id, l) = (p.clone(), id.clone(), id.clone());
        rows.push(Setting {
            label: id.clone(),
            line: Some(Rc::new(move |_| {
                line([sp("✓ ", GREEN), sp(l.clone(), TEXT)])
            })),
            what: "A model you added.".into(),
            keys: vec!["x".into(), "take away".into()],
            key: Some(Rc::new(move |m, s| {
                if s != "x" {
                    return Out::Pass;
                }
                config_mut(m).drop_model(&p, &id);
                super::changed(m);
                Out::Draw
            })),
            ..Setting::default()
        });
    }
    Section::new("Models you added", rows)
}

fn add_model(m: &mut Model, p: &str, v: &str) -> Out {
    let v = v.trim();
    if v.is_empty() || v.contains(char::is_whitespace) {
        m.flash_err("a model's id is one word, as the provider writes it");
        return Out::Draw;
    }
    if !config_mut(m).add_model(p, v) {
        m.flash(&format!("{v} is there already"));
        return Out::Draw;
    }
    super::changed(m);
    for k in reg().harnesses(p) {
        load_models(m, k.as_str());
    }
    m.flash(&format!(
        "{v} is ready to pick · #new {} task",
        word_of(p, v)
    ));
    Out::Draw
}

/// Model v of provider p as #new takes it.
fn word_of(p: &str, v: &str) -> String {
    format!("{}/{v}", reg().provider_word(p))
}
