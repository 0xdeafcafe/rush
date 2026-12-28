//! The hosted sessions as the cards see them: what a session rush runs is
//! and says (session_cards::HostInfo) and what a card asks of it
//! (session_cards::Act), for the binary to link once
//! (session_cards::link). In Go the cards read the hostConn straight:
//! rushmode.go's hostConn (its key, kind, client, input, sel, subs,
//! sess.Info and sess.Usage), caps.go:29 sessionAgent, stopnote.go:23
//! (enter: stopPicked, then sendPane, as one tea.Sequence), and the
//! client's ops for an answer (client.go Allow :533, Deny :537,
//! SetPermissionMode :560, DismissDecisions, SetWithout, Ask);
//! ui/settings.go (the config fields by JSON name the cards read and
//! save). asksheets.go:21 askClaude (a control request, its answer
//! handed back by id), keys.go:726 replyTo (a message to another agent,
//! however it takes them), clipimage.go:114 attachImages (images into the
//! box as [Image #N]), entersheet.go:38 key (what enter does, done now),
//! slimsheet.go:126-138 (#slim's SetWithout) and the session's rewinds,
//! compactions, forks and hand-offs (carry.rs).
//!
//! A subagent's ask answered from its parent's card (Act::AnswerSub, the
//! subagents waiting in HostInfo::sub_asks; its questions, its decisions
//! block and what the agents it started ask in turn too), an answer
//! kept from coming back while it's on its way, and one waiting on what
//! only its own session answers opening that session, are Rust-only,
//! with no Go.
//!
//! Renaming from enter's first answer is the list's startRename
//! (list_extras::rename).

use rush_core::agent::State;
use rush_fleet::Predicates;

use super::host::Op;
use super::{agent, conn, jobkeys};
use crate::frame::Out;
use crate::model::Model;
use rush_ui_session_cards::{self as cards, Act, HostInfo, Reply, Sub};

/// The link the binary hands the cards.
pub fn host() -> cards::Host {
    cards::Host {
        info,
        act,
        set_input,
        ask,
        setting,
        save_setting,
    }
}

/// What the cards know of session key: cold when rush doesn't run it now
/// (Go's hostConn with a nil client: an idle or past session, open or
/// beside the list).
fn info(m: &Model, key: &str) -> Option<HostInfo> {
    let a = agent(m, key);
    let empty;
    let c = match m.kept.peek::<super::Core>().and_then(|k| k.conns.get(key)) {
        Some(c) => c,
        None if a.is_some() => {
            empty = super::Conn::default();
            &empty
        }
        None => return None,
    };
    let v = m.session.as_ref().filter(|v| v.key == key);
    // The harness its host says it runs in, else the list's (sessionAgent).
    let kind = v
        .map(|v| v.sess.info.kind.clone())
        .filter(|k| !k.is_empty())
        .or_else(|| a.map(|a| a.kind.as_str().to_string()))
        .unwrap_or_default();
    let state = if !c.info.state.is_empty() {
        c.info.state.clone()
    } else {
        match a.map(|a| a.job.state) {
            Some(State::Working) => "working".into(),
            Some(State::Blocked) => "blocked".into(),
            _ => "idle".into(),
        }
    };
    Some(HostInfo {
        cold: !c.hosted(),
        kind,
        name: a.map(|a| a.display_name.clone()).unwrap_or_default(),
        acct: a.map(|a| a.acct.clone()).unwrap_or_default(),
        permission_mode: c.info.permission_mode.clone(),
        asleep: c.sleeping || c.info.sleeping,
        // No host running for it: a message wakes it or resumes it. One
        // whose host runs and isn't reached yet isn't, so answers never
        // start a second host beside it.
        wakes: !c.hosted()
            && a.is_some_and(|a| {
                !a.interactive
                    && !a.past
                    && crate::host::hosts_of(m).is_some_and(|h| h.hosts(a))
                    && (c.sleeping || c.info.sleeping || a.pid == 0)
            }),
        input: c.input.string(),
        cwd: a.map(|a| a.job.cwd.clone()).unwrap_or_default(),
        id: a.map(|a| a.job.id.clone()).unwrap_or_default(),
        proto: c.info.proto as i32,
        state,
        model: c.info.model.clone(),
        session_id: a.map(|a| a.job.session_id.clone()).unwrap_or_default(),
        path: a.map(|a| a.job.transcript_path.clone()).unwrap_or_default(),
        stops: jobkeys::stops(m, key),
        branches: c.branches.clone(),
        permission_modes: c.info.now.permission_modes.clone(),
        subs: c
            .runs
            .subs
            .iter()
            .map(|sa| Sub {
                tool_use_id: sa.tool_use_id.clone(),
                r#type: sa.typ.clone(),
                description: sa.description.clone(),
            })
            .collect(),
        sub_asks: sub_asks(m, c, v.map(|v| &v.sess)),
        decisions: c.info.now.decisions.clone(),
        effort: if c.info.now.effort.is_empty() {
            c.info.began.effort.clone()
        } else {
            c.info.now.effort.clone()
        },
        cache_warm: c.info.cache_warm,
        without: c.info.now.without.clone(),
        unused: c.unused.clone(),
        limit: c.info.limit.clone(),
        error: c.info.error.clone(),
        started_by: a.map(|a| a.started_by.clone()).unwrap_or_default(),
        updated: (c.info.now.updated_ns / 1_000_000) as rush_core::time::Ms,
        conv_tokens: c.context.as_ref().map(|u| {
            let msg = &u.messages;
            let all =
                msg.tool_calls + msg.tool_results + msg.assistant + msg.user + msg.attachments;
            (all, msg.tool_results)
        }),
    })
}

/// The subagents session c started waiting on you, oldest first: each
/// permission and question one rush hosts asks, the decisions block it
/// ended its turn with, what the agents it started ask in turn, else
/// what it waits on; one rush doesn't host, at work and its transcript
/// waiting (Rust-only).
fn sub_asks(m: &Model, c: &super::Conn, s: Option<&rush_convo::Session>) -> Vec<cards::SubAsk> {
    let r = &c.runs;
    // Those started beside it, or no step's, ask here too (askers).
    let mut runs: Vec<_> = r.spawns.iter().chain(r.askers.iter()).collect();
    runs.sort_by(|a, b| (a.1.born, a.0).cmp(&(b.1.born, b.0)));
    let mut out = Vec::new();
    let mut running: Option<Vec<String>> = None;
    for (id, x) in runs {
        let run = format!("{}{id}", crate::spawns::SPAWN_PREFIX);
        let who = sub_who(r, &run, x);
        let ask =
            |host: &str, request: &str, call: &str, reason: &str, needs: &str| cards::SubAsk {
                run: run.clone(),
                host: host.into(),
                who: who.clone(),
                request: request.into(),
                call: call.into(),
                reason: reason.into(),
                needs: needs.into(),
                ..cards::SubAsk::default()
            };
        if !x.hosted.is_empty() {
            for a in &x.asking {
                // Done, only the block its turn ended with is still asked.
                if !x.live && !a.decisions {
                    continue;
                }
                let needs = if a.needs.is_empty() {
                    &x.needs
                } else {
                    &a.needs
                };
                let mut s = ask(a.host_or(&x.hosted), &a.id, &a.call, &a.reason, needs);
                if !a.who.is_empty() {
                    s.who = format!("{} ⇉ {}", s.who, a.who);
                }
                s.question = a.question.clone();
                s.decisions = a.decisions;
                out.push(s);
            }
            let own = x.asking.iter().any(|a| a.host.is_empty() && !a.decisions);
            if x.live && !own && !x.needs.is_empty() {
                out.push(ask(&x.hosted, "", "", "", &x.needs));
            }
            continue;
        }
        let Some(s) = s.filter(|_| r.stats.get(&run).is_some_and(|st| st.waiting)) else {
            continue;
        };
        let running = running
            .get_or_insert_with(|| r.running(s, m.now).into_iter().map(|sa| sa.id).collect());
        if running.contains(&run) {
            out.push(ask("", "", "", "", "it waits on you in its own session"));
        }
    }
    out
}

/// What spawned run x (run among r's) is called wherever it asks you:
/// its agent and what it was asked (rush_core::agent::sub_name), as its
/// row says it.
pub fn sub_who(r: &super::subs::Runs, run: &str, x: &crate::spawns::SpawnRun) -> String {
    match r.subs.iter().find(|sa| sa.id == run) {
        Some(sa) => rush_core::agent::sub_name(&sa.typ, &crate::style::one_line(&sa.description)),
        None => rush_core::agent::sub_name(&x.name, &crate::style::one_line(&x.prompt)),
    }
}

/// Allows or denies what subagent host asks as request, off the UI
/// thread, its card going at once; a failure says why, and the card is
/// back with the next look at its host.
fn answer_sub(
    m: &mut Model,
    key: &str,
    host: String,
    request: String,
    allow: bool,
    why: String,
) -> Out {
    sent_sub(m, key, host, request, move |h, host, request| {
        h.answer_spawn(host, request, allow, &why)
    })
}

/// Sends what answers subagent host's request with send, off the UI
/// thread, its card going at once and kept away until its host no
/// longer asks it (SpawnRun::mark_answered); a failure says why, and the
/// card is back with the next look at its host.
fn sent_sub(
    m: &mut Model,
    key: &str,
    host: String,
    request: String,
    send: impl FnOnce(&dyn crate::host::Hosts, &str, &str) -> Result<(), String> + Send + 'static,
) -> Out {
    let Some(h) = crate::host::hosts_of(m) else {
        m.flash_err("this session can't take answers here");
        return Out::Draw;
    };
    mark_sub(m, key, &host, &request, true);
    let key = key.to_string();
    m.later(
        {
            let (host, request) = (host.clone(), request.clone());
            move || send(&*h, &host, &request)
        },
        move |m, r| match r {
            Ok(()) => Out::Idle,
            Err(e) => {
                mark_sub(m, &key, &host, &request, false);
                m.fail(&e);
                Out::Draw
            }
        },
    );
    Out::Draw
}

/// Marks request, asked by subagent host, answered in session key's
/// runs (or, when answered is false, not after all).
fn mark_sub(m: &mut Model, key: &str, host: &str, request: &str, answered: bool) {
    let r = &mut conn(m, key).runs;
    for x in r.spawns.values_mut().chain(r.askers.values_mut()) {
        let asks = x.hosted == host || x.asking.iter().any(|a| a.host == host);
        if !asks {
            continue;
        }
        if answered {
            x.mark_answered(host, request);
        } else {
            x.unmark_answered(host, request);
        }
    }
}

/// Opens the session of the subagent run picked to answer it there,
/// when rush hosts it and it waits on what can't be answered here;
/// whether it did.
fn open_waiting(m: &mut Model, key: &str, run: &str) -> bool {
    // One that isn't its run is opened as the session it is, where its
    // own cards are.
    let r = &conn(m, key).runs;
    if let Some(x) = run
        .strip_prefix(crate::spawns::SPAWN_PREFIX)
        .and_then(|id| r.askers.get(id))
    {
        let host = x.hosted.clone();
        return super::spawned::open_session(m, &host);
    }
    let Some(x) = r.hosted_of(run) else {
        return false;
    };
    let there = x
        .asking
        .iter()
        .find(|a| a.id.is_empty())
        .map(|a| a.host_or(&x.hosted).to_string())
        .or_else(|| {
            let own = x.asking.iter().any(|a| a.host.is_empty() && !a.decisions);
            (x.live && !own && !x.needs.is_empty()).then(|| x.hosted.clone())
        });
    match there {
        Some(host) => super::spawned::open_session(m, &host),
        None => false,
    }
}

/// Sends op to session key's host off the UI thread; a failure says why.
fn send_op(m: &mut Model, key: &str, op: Op) -> Out {
    let Some(link) = conn(m, key).link.clone() else {
        m.flash_err("this session can't take answers here");
        return Out::Draw;
    };
    m.later(
        move || link.op(op),
        |m, r| match r {
            Ok(()) => Out::Idle,
            Err(e) => {
                m.fail(&e);
                Out::Draw
            }
        },
    );
    Out::Draw
}

/// Does what a card asks on session key.
fn act(m: &mut Model, key: &str, a: Act) -> Out {
    if matches!(
        a,
        Act::Allow { .. }
            | Act::Deny { .. }
            | Act::Answer { .. }
            | Act::DismissDecisions(_)
            | Act::AnswerSub { .. }
            | Act::AnswerSubQuestion { .. }
            | Act::AnswerSubDecisions { .. }
    ) {
        super::nextup::answered(m, key);
    }
    match a {
        Act::Allow {
            id,
            input: None,
            always,
        } => send_op(m, key, Op::Allow { id, always }),
        Act::Allow {
            id,
            input: Some(input),
            always,
        } => send_op(m, key, Op::Answer { id, input, always }),
        Act::Deny { id, why } => send_op(m, key, Op::Deny { id, message: why }),
        Act::AnswerSub {
            host,
            request,
            allow,
            why,
        } => answer_sub(m, key, host, request, allow, why),
        Act::AnswerSubQuestion {
            host,
            request,
            input,
        } => sent_sub(m, key, host, request, move |h, host, request| {
            h.answer_spawn_question(host, request, &input)
        }),
        // Set aside: nothing goes, and the card stays away while its
        // host lists it.
        Act::AnswerSubDecisions {
            host,
            request,
            text,
        } if text.is_empty() => {
            mark_sub(m, key, &host, &request, true);
            Out::Draw
        }
        Act::AnswerSubDecisions {
            host,
            request,
            text,
        } => sent_sub(m, key, host, request, move |h, host, _| {
            h.send_to(host, &text, false)
        }),
        Act::OpenRun(run) => {
            // One waiting on what's answered only in its own session:
            // that session.
            if open_waiting(m, key, &run) {
                return Out::Draw;
            }
            let from = m
                .session
                .as_ref()
                .filter(|v| v.key == key)
                .map(|v| v.sel.clone())
                .unwrap_or_default();
            super::subview::pick_from(m, key, &run, &from);
            Out::Draw
        }
        Act::Permission(mode) => send_op(m, key, Op::Permission(mode)),
        Act::Send(text) => send_op(
            m,
            key,
            Op::Send {
                text,
                images: Vec::new(),
                now: false,
            },
        ),
        Act::Stop { key: k, sel, send } => {
            // What was picked when the stop was asked for is what stops
            // (stopnote.go:23-31), and what's in the box goes straight
            // after, in that order, as one (tea.Sequence).
            if let Some(v) = m.session.as_mut().filter(|v| v.key == key) {
                v.sel = sel;
            }
            let send = send && !conn(m, key).input.string().trim().is_empty();
            super::in_order(m, |m| {
                let out = jobkeys::stop_picked(m, key, &k);
                if let Some(v) = m.session.as_mut().filter(|v| v.key == key) {
                    v.sel.clear();
                }
                if send {
                    return super::keys::send(m, key, true);
                }
                if out == Out::Pass { Out::Draw } else { out }
            })
        }
        Act::Paste(text) => {
            // One paste, its chip and a space after it (quickask.go:249).
            let input = &mut conn(m, key).input;
            let chip = input.pastes.add(&text);
            input.insert_str(&format!("{chip} "));
            Out::Draw
        }
        Act::Answer { id, text } => answer(m, key, id, text),
        Act::Edit(text) => {
            // After what's typed, a blank line between.
            let input = &mut conn(m, key).input;
            let kept = input.string();
            let sep = if kept.trim().is_empty() { "" } else { "\n\n" };
            input.set(&format!("{}{sep}{text}", kept.trim_end()));
            Out::Draw
        }
        Act::DismissDecisions(id) if !conn(m, key).hosted() => dismiss_cold(m, key, id),
        Act::DismissDecisions(id) => send_op(m, key, Op::DismissDecisions(id)),
        Act::ContinueAtReset(yes) => send_op(m, key, Op::ContinueAtReset(yes)),
        Act::RestartAgent(text) => {
            let id = agent(m, key).map(|a| a.job.id.clone()).unwrap_or_default();
            let Some(link) = conn(m, key).link.clone() else {
                m.flash_err("this session can't take answers here");
                return Out::Draw;
            };
            // Said once it's restarted, not before (signedout.go:182-186).
            m.later(
                move || link.op(Op::RestartAgent { id, text }),
                |m, r| {
                    match r {
                        Ok(()) => m.flash("carrying on as the login in use"),
                        Err(e) => m.fail(&e),
                    }
                    Out::Draw
                },
            );
            Out::Draw
        }
        Act::Without(w) => send_op(m, key, Op::Without(w.unwrap_or_default())),
        Act::Rewind(rw) => super::carry::rewind(m, key, *rw),
        Act::Compact { by, draft } => super::carry::compact(m, key, by, draft),
        Act::Fork(f) => super::carry::fork(m, key, *f),
        Act::Handoff { to, name } => super::carry::handoff(m, key, &to, &name),
        Act::ReplyTo { to, text, tagged } => reply_to(m, &to, text, &tagged),
        Act::AttachImages(imgs) => {
            attach_images(m, key, &imgs);
            Out::Draw
        }
        Act::EnterOn(open) => enter_on(m, key, open),
        Act::Start(then) => super::keys::start_then(m, key, then),
    }
}

/// Sends a decisions card's answers as your next message: shown as
/// sending, as a typed one is; a host asleep wakes for them and a stopped
/// rush session resumes with them (sendAnswers' wakeHost, sendAs). Ones
/// that don't go bring the card back with them (answer_failed).
///
/// The same answers to the same card go once: a card shown again with its
/// answers kept (a turn that asks the same block again keeps its id), or
/// answered from a second place (the Wall, the menu bar), sends nothing
/// more and says so (Rust-only; an answer that didn't go can be sent
/// again: keys::answer_failed forgets it).
fn answer(m: &mut Model, key: &str, id: String, text: String) -> Out {
    let sent = (id.clone(), text.trim().to_string());
    if super::core(m).sent_answers.get(key) == Some(&sent) {
        rush_ui_session_cards::question::answer_sent(m, key, &id);
        m.flash("already sent");
        return Out::Draw;
    }
    super::core(m).sent_answers.insert(key.to_string(), sent);
    if !conn(m, key).hosted() {
        return super::keys::send_offline_answer(m, key, text, id);
    }
    super::keys::send_answer(m, key, text, id);
    Out::Draw
}

/// Sets decisions card id aside on a session rush doesn't run now,
/// noted beside its info rather than waking it for nothing
/// (dismissDecisions' host.DismissAsleep).
fn dismiss_cold(m: &mut Model, key: &str, id: String) -> Out {
    let Some(a) = agent(m, key).cloned() else {
        m.flash_err("this session can't take answers here");
        return Out::Draw;
    };
    let h = super::host::hosts(m);
    m.later(
        move || h.dismiss_asleep(&a, &id),
        |m, r| match r {
            Ok(()) => Out::Idle,
            Err(e) => {
                m.fail(&e);
                Out::Draw
            }
        },
    );
    Out::Draw
}

/// Sends text to agent to however it takes messages: its host, a resume
/// into rush mode, its queue while it's busy, or its own daemon; tagged
/// is the text with its pastes marked, for rush sessions (replyTo).
pub fn reply_to(m: &mut Model, to: &str, text: String, tagged: &str) -> Out {
    let Some(a) = agent(m, to).cloned() else {
        return Out::Idle;
    };
    seen(m, &a);
    rush_ui_cmdbar::stops::undone(m, &a.key);
    m.flash(&format!("sending to {}…", a.display_name));
    if a.rush {
        // sendHosted: queued while it works.
        let h = super::host::hosts(m);
        let (id, name, text) = (a.job.id.clone(), a.display_name.clone(), tagged.to_string());
        super::later(
            m,
            move || h.send_to(&id, &text, false),
            move |m, r| {
                match r {
                    Ok(()) => m.flash(&format!("sent to {name}")),
                    Err(e) => m.fail(&e),
                }
                Out::Draw
            },
        );
        return Out::Draw;
    }
    // The Agents box's images as their files' paths, [image: /a.png],
    // which Claude Code opens itself (keys.go:735-736).
    let text = m.imgs.paths(&text);
    m.imgs = Default::default();
    if a.past {
        super::keys::adopt(m, &a, &text);
        return Out::Draw;
    }
    let queued = super::core(m)
        .local_q
        .get(to)
        .is_some_and(|q| !q.items.is_empty());
    if super::busy(&a) || queued {
        let now = m.now;
        super::queue::queue_local(m, to, &text, now);
        m.flash(&format!("queued for {} · goes within 15s", a.display_name));
        return Out::Draw;
    }
    super::keys::reply(m, &a, text);
    Out::Draw
}

/// a's waiting on you is seen, and it's out of Earlier, now you've
/// written to it (markSeen, undone): kept in rush's state off the UI
/// thread.
fn seen(m: &mut Model, a: &rush_core::agent::Agent) {
    let waiting = a.job.state == State::Blocked || a.halted() || a.your_turn(m.now);
    let key = a.key.clone();
    crate::overlay::save(
        m,
        move |o| {
            let mut changed = o.done.remove(&key).is_some();
            if waiting {
                o.seen.insert(key, rush_state::Time::now());
                changed = true;
            }
            changed
        },
        |m, r| {
            if let Err(e) = r {
                m.fail(&e);
            }
            Out::Idle
        },
    );
}

/// Image files into session key's box, each as [Image #N] at the cursor,
/// spaced off the words either side (attachImages, withMarks).
fn attach_images(m: &mut Model, key: &str, imgs: &[String]) {
    let c = conn(m, key);
    let (text, pos) = (c.input.text.clone(), c.input.pos.min(c.input.text.len()));
    c.input.undo.save(&text, pos, false);
    let marked = crate::imagerefs::with_marks(&text, pos, &mut c.imgs, imgs);
    c.input.pos = pos + (marked.len() - text.len());
    c.input.text = marked;
    c.input.anchor = None;
}

/// What enter on an agent does from now on, done now on agent key: open
/// it, or rename it (enterSheet's enter).
fn enter_on(m: &mut Model, key: &str, open: bool) -> Out {
    if agent(m, key).is_none() {
        return Out::Idle;
    }
    if !open {
        rush_ui_list_extras::rename::start_rename(m, key);
        return Out::Draw;
    }
    // focusPane: its conversation, opened from its row.
    m.sel = key.to_string();
    if let Some(i) = m.agents.iter().position(|a| a.key == key) {
        m.open(i);
    }
    Out::Draw
}

/// Puts text in session key's box.
fn set_input(m: &mut Model, key: &str, text: &str) {
    conn(m, key).input.set(text);
}

/// Passes a control request to session key's agent through its host;
/// done has the answer when it comes. False, having said why, when the
/// session can't be asked (askClaude).
fn ask(m: &mut Model, key: &str, req: serde_json::Value, done: Reply) -> bool {
    let c = conn(m, key);
    if c.link.is_none() {
        m.flash_err("that works in rush-mode sessions · /rush moves this one over");
        return false;
    }
    if c.info.proto < 2 {
        m.flash_err(
            "this agent's host is older than that: it can once the host restarts (it does after resting idle)",
        );
        return false;
    }
    c.ask_n += 1;
    let id = format!("ui-{}", c.ask_n);
    c.asks.insert(id.clone(), done);
    let req = req.to_string();
    send_op(m, key, Op::Ask { id, req });
    true
}

/// rush's config by its JSON name, as a word: a switch is "true" or
/// "false". The config is read from disk while Settings hasn't yet.
fn setting(m: &Model, name: &str) -> String {
    let cfg = crate::accounts::loaded_config(m);
    let v = match cfg {
        Some(c) => serde_json::to_value(c),
        None => serde_json::to_value(rush_state::Store::load().config),
    };
    match v.ok().as_ref().and_then(|v| v.get(name)) {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Null) | None => String::new(),
        Some(v) => v.to_string(),
    }
}

/// Saves value as rush's config field name: a switch from "true" or
/// "false", a number from its digits, anything else as words.
fn save_setting(m: &mut Model, name: &str, value: &str) -> Result<(), String> {
    use crate::accounts::config_mut;
    use rush_ui_settings::changed;
    let mut v = serde_json::to_value(&*config_mut(m)).map_err(|e| e.to_string())?;
    let Some(obj) = v.as_object_mut() else {
        return Err("rush's config can't be saved here".into());
    };
    let new = match obj.get(name) {
        Some(serde_json::Value::Bool(_)) => serde_json::Value::Bool(value == "true"),
        Some(serde_json::Value::Number(_)) => value
            .parse::<i64>()
            .map(Into::into)
            .map_err(|_| format!("{name} takes a number"))?,
        _ => serde_json::Value::String(value.into()),
    };
    obj.insert(name.into(), new);
    *config_mut(m) = serde_json::from_value(v).map_err(|e| e.to_string())?;
    changed(m);
    Ok(())
}
