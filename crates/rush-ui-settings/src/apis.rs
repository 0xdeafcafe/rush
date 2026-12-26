//! Models › Providers: an API of your own, added by its name, address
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

/// An API being added: what's been given, and what went wrong.
#[derive(Clone, Debug, Default)]
pub struct Adding {
    name: String,
    url: String,
    /// It's being asked what it is.
    busy: bool,
    err: String,
}

fn adding(m: &mut Model) -> &mut Adding {
    &mut m.kept::<super::State>().adding
}

/// The API being added so far, or what adding one takes, beside the
/// list's last line.
pub fn about_adding(m: &Model, w: usize) -> Vec<Line> {
    let none = Adding::default();
    let a = m.kept.peek::<super::State>().map_or(&none, |s| &s.adding);
    let d = dialog(m);
    let mut out = vec![line([spb("Add an API", TEXT)]), Line::new()];
    let asking = !d.asking.is_empty();
    if asking || a.busy || !a.err.is_empty() {
        // Which of the three is being typed, below.
        let at = if !asking {
            3
        } else if d.secret {
            2
        } else if a.name.is_empty() {
            0
        } else {
            1
        };
        let key = if a.busy {
            "••••••••"
        } else {
            ""
        };
        for (i, (label, v)) in [("name", &a.name[..]), ("address", &a.url), ("key", key)]
            .into_iter()
            .enumerate()
        {
            let mut l = line([
                sp(if i == at { "▍ " } else { "  " }, ORANGE),
                sp(fit_str(label, 10), if i == at { TEXT } else { DIM }),
            ]);
            if i == at {
                l.spans.push(sp("typed below ↓", FAINT));
            } else {
                l.spans.push(sp(v.to_string(), TEXT));
            }
            out.push(l);
        }
        out.push(Line::new());
        if a.busy {
            out.push(line([sp("  asking it what it is…", DIM)]));
        }
        if !a.err.is_empty() {
            for l in wrap(&a.err, w.saturating_sub(4)) {
                out.push(line([sp("  ✗ ", RED), sp(l, RED)]));
            }
        }
        return out;
    }
    for s in [
        "A name, its address and a key. rush finds out which models it has and which harnesses can run them.",
        "OpenRouter, a company's gateway, LM Studio or vLLM on your network: anything that answers as Anthropic's or OpenAI's API does.",
        "Asking it costs nothing: no model runs.",
    ] {
        out.extend(wrap(s, w).into_iter().map(|l| line([sp(l, DIM)])));
        out.push(Line::new());
    }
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
    *adding(m) = Adding::default();
    named(m, name, url)
}

/// Asks for the name of one to add.
pub fn add(m: &mut Model) -> Out {
    *adding(m) = Adding::default();
    ask_name(m, "");
    Out::Draw
}

fn ask_name(m: &mut Model, was: &str) {
    super::providers::to_adding(m);
    ask(
        m,
        "What do you call it?",
        was,
        Rc::new(|m: &mut Model, v: &str| {
            let url = adding(m).url.clone();
            named(m, v, &url)
        }),
    );
}

fn named(m: &mut Model, name: &str, url: &str) -> Out {
    let name = name.trim();
    if let Some(why) = apis::taken(reg(), config(m), name) {
        *adding(m) = Adding {
            url: url.into(),
            err: why,
            ..Adding::default()
        };
        ask_name(m, name);
        return Out::Draw;
    }
    let a = adding(m);
    (a.name, a.err) = (name.into(), String::new());
    if !url.is_empty() {
        return addressed(m, name, url);
    }
    ask_address(m, name, "https://");
    Out::Draw
}

/// Asks for the address, with what was typed still there.
fn ask_address(m: &mut Model, name: &str, url: &str) {
    super::providers::to_adding(m);
    let n = name.to_string();
    ask(
        m,
        &format!("{name}'s address"),
        url,
        Rc::new(move |m: &mut Model, v: &str| addressed(m, &n, v)),
    );
}

fn addressed(m: &mut Model, name: &str, url: &str) -> Out {
    if let Some(why) = apis::refused(url) {
        let a = adding(m);
        (a.url, a.err) = (String::new(), why);
        ask_address(m, name, url);
        return Out::Draw;
    }
    let a = adding(m);
    (a.url, a.err) = (url.trim().into(), String::new());
    ask_key(m, name, url);
    Out::Draw
}

fn ask_key(m: &mut Model, name: &str, url: &str) {
    super::providers::to_adding(m);
    let (n, u) = (name.to_string(), url.to_string());
    ask_secret(
        m,
        &format!("{name}'s key (enter for none)"),
        Rc::new(move |m: &mut Model, v: &str| {
            let key = if v.is_empty() { NO_KEY } else { v };
            look(m, &n, &u, Some(key.to_string()))
        }),
    );
    dialog_mut(m).allow_empty = true;
}

/// Asks the API what it is, off the UI, and keeps it when it answers: with
/// key, or the one kept already.
fn look(m: &mut Model, name: &str, url: &str, key: Option<String>) -> Out {
    let (n, u) = (name.to_string(), url.to_string());
    // One added already stays as it was when this fails.
    let new = api_of(m, &apis::id_of(name)).is_none();
    if new {
        let a = adding(m);
        (a.busy, a.err) = (true, String::new());
    } else {
        m.flash(&format!("asking {name} what it is…"));
    }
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
            move |m, r| {
                adding(m).busy = false;
                match r {
                    Ok(f) => found(m, f),
                    Err(e) if new => {
                        adding(m).err.clone_from(&e);
                        // Back to what was wrong, unless you've gone on to
                        // something else meanwhile.
                        let d = dialog(m);
                        let here = d.asking.is_empty()
                            && d.page == PAGE_PROVIDERS
                            && m.place == PlaceId::Harnesses
                            && super::providers::picked(m) == ADD;
                        if !here {
                            m.fail(&format!("{name} isn't added: {e}"));
                        } else if e == apis::DENIED {
                            ask_key(m, &name, &url);
                        } else {
                            ask_address(m, &name, &url);
                        }
                        Out::Draw
                    }
                    Err(e) => {
                        m.fail(&format!("{name} stays as it was: {e}"));
                        Out::Draw
                    }
                }
            }
        },
    );
    Out::Draw
}

/// A new address for a: the key it has goes to the server it was given
/// for and no other, so another one asks for its own.
fn moved(m: &mut Model, a: &Api, url: &str) -> Out {
    if let Some(why) = apis::refused(url) {
        m.flash_err(&why);
        return Out::Draw;
    }
    if apis::origin(url) == apis::origin(&a.url) {
        return look(m, &a.name, url, None);
    }
    let (n, u) = (a.name.clone(), url.to_string());
    ask_secret(
        m,
        "That's another server: the key for it (enter for none)",
        Rc::new(move |m: &mut Model, v: &str| {
            let key = if v.is_empty() { NO_KEY } else { v };
            look(m, &n, &u, Some(key.to_string()))
        }),
    );
    dialog_mut(m).allow_empty = true;
    Out::Draw
}

/// The harnesses an API runs in here, and those that would if they were
/// installed.
pub fn runs_in(id: &str) -> (Vec<String>, Vec<String>) {
    let (here, not): (Vec<_>, Vec<_>) = reg()
        .harnesses(id)
        .into_iter()
        .partition(|k| reg().runs(k.as_str()));
    let words = |v: Vec<rush_core::adapter::Kind>| {
        v.iter()
            .map(|k| reg().harness_label(k.as_str()))
            .collect::<Vec<_>>()
    };
    (words(here), words(not))
}

/// Keeps an API that answered, and goes to it.
pub fn found(m: &mut Model, f: Found) -> Out {
    let (id, name) = (f.api.id.clone(), f.api.name.clone());
    let c = config_mut(m);
    c.mark_api_key(&id, true); // a key given since: put_api says if it's none
    c.put_api(f.api);
    super::changed(m);
    apis::sync(reg(), config(m)); // its models too, when only they changed
    *adding(m) = Adding::default();
    let (here, not) = runs_in(&id);
    let n = f.models.len();
    let ms = match n {
        0 => "it lists no models: add the ones you use".to_string(),
        1 => "1 model".into(),
        n => format!("{n} models"),
    };
    super::providers::open_item(m, &id);
    m.flash(&if here.is_empty() {
        format!(
            "{name} is added: {ms}, once {} is installed",
            not.join(" or ")
        )
    } else {
        format!("{name} is ready: {ms}, in {}", here.join(", "))
    });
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
            run: Some(Rc::new(move |m, v| moved(m, &a, v))),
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
                move || {
                    rush_state::vault::put_api_key(&gone, "").map_err(|e| e.to_string())?;
                    apis::forget(&gone).map_err(|e| format!("its files are still there: {e}"))
                },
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

/// The most models a page lists: a gateway may serve hundreds.
const SHOWN: usize = 12;

/// The models an API you added serves, each a press from being used, and
/// the row that adds one.
pub fn served_section(m: &Model, id: &str) -> Section {
    let mut s = models_section(m, id);
    let add = s.rows.remove(0);
    let served = apis::served(id);
    let own: Vec<String> = s.rows.iter().map(|r| r.label.clone()).collect();
    let list: Vec<_> = served.iter().filter(|x| !own.contains(&x.id)).collect();
    for x in list.iter().take(SHOWN) {
        let (p, mid) = (id.to_string(), x.id.clone());
        let mut l = line([sp(x.id.clone(), TEXT)]);
        if x.context > 0 {
            l.spans
                .push(sp(format!("  {}", crate::style::tokens(x.context)), FAINT));
        }
        s.rows.push(Setting {
            label: x.id.clone(),
            line: Some(Rc::new(move |_| l.clone())),
            what: "enter starts your next session on it.".into(),
            ..Setting::default()
        });
        let r = s.rows.last_mut().expect("pushed");
        r.keys = vec!["enter".into(), "use it".into()];
        r.key = Some(Rc::new(move |m, k| match k {
            "enter" => use_model(m, &p, &mid),
            _ => Out::Pass,
        }));
    }
    if list.len() > SHOWN {
        let n = list.len() - SHOWN;
        s.rows.push(Setting {
            label: format!("{n} more"),
            line: Some(Rc::new(move |_| {
                line([sp(
                    format!("{n} more · ⌥m on Agents finds any of them"),
                    FAINT,
                )])
            })),
            ..Setting::default()
        });
    }
    s.rows.push(add);
    s.title = "Models".into();
    s
}

/// Goes to Agents with the next session on provider p's model.
fn use_model(m: &mut Model, p: &str, model: &str) -> Out {
    if m.picked_head().is_some() {
        m.pick_head(rush_ui_base::heads::Pick::Here); // it's this machine's
    }
    m.set_place(PlaceId::Agents);
    let draft = std::mem::take(&mut m.input);
    let o = m.command(&format!("#with {p}/{model}"));
    m.input = draft;
    o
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
