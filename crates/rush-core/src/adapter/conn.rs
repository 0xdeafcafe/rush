//! A running session, and what a session rush hosts can do beyond it.
//! After Go's internal/agent: adapter.go (Conn, Answerer) and conn.go.
//!
//! Each optional part is a Go interface a Conn has only when its agent
//! can; here a method on [`Conn`] hands it out, None by default. The host
//! offers an op only to a session whose Conn has it.
//!
//! Go's Conn hands out a channel of events, read by a goroutine per
//! session. Here the caller gives Driver::start a [`Sink`], and the
//! adapter's own reader thread pushes into it: N sessions need no
//! forwarding threads, and one channel (a [`Tagged`] sink per session)
//! can carry them all.

use std::collections::HashMap;
use std::sync::mpsc::Sender;

use serde_json::value::RawValue;

use super::{Input, Result};
use crate::event::Event;
use crate::time::Ms;
use crate::usage;
use crate::wire::RawJson;

/// Where a running session's events go (Go's Events channel). The
/// adapter's reader thread calls it, in order; ended is called once, last.
///
/// Neither may block: they run on the adapter's only reader thread, and a
/// sink that waits (on a full bounded channel, a lock the UI holds, a
/// rush-draw lane's `send`) stalls the agent itself, whose pipe then
/// fills. A sink hands each event on at once: into an unbounded queue
/// (as [`Tagged`] does), or with rush-draw's `Sender::try_send`, keeping
/// what a full lane hands back on its own side (coalesced or buffered) to
/// send with the next.
pub trait Sink: Send + Sync {
    /// One thing the session said.
    fn event(&self, ev: Event);
    /// The session has ended: err is why, None when it ended well or the
    /// agent can't say (Go closing Events, then its Ender).
    fn ended(&self, err: Option<super::Error>);
}

/// What a [`Tagged`] sink sends: its session's key, and what it said.
#[derive(Debug)]
pub enum Said<K> {
    Event(K, Event),
    Ended(K, Option<super::Error>),
}

/// A Sink that sends into one channel shared by many sessions, each event
/// tagged with its session's key: the host's single queue.
pub struct Tagged<K> {
    pub key: K,
    pub tx: Sender<Said<K>>,
}

impl<K: Clone + Send + Sync> Sink for Tagged<K> {
    fn event(&self, ev: Event) {
        let _ = self.tx.send(Said::Event(self.key.clone(), ev));
    }
    fn ended(&self, err: Option<super::Error>) {
        let _ = self.tx.send(Said::Ended(self.key.clone(), err));
    }
}

/// A running session. Any thread may call it, at once: the host answers
/// an approval while another thread sends.
pub trait Conn: Send + Sync {
    fn send(&self, input: Input) -> Result<()>;
    fn answer(&self, approval_id: &str, option_id: &str) -> Result<()>;
    fn interrupt(&self) -> Result<()>;
    fn set_model(&self, model: &str) -> Result<()>;
    fn set_mode(&self, mode: &str) -> Result<()>;
    fn close(&self) -> Result<()>;

    fn answerer(&self) -> Option<&dyn Answerer> {
        None
    }
    fn responder(&self) -> Option<&dyn Responder> {
        None
    }
    fn asker(&self) -> Option<&dyn Asker> {
        None
    }
    fn context_reader(&self) -> Option<&dyn ContextReader> {
        None
    }
    fn task_stopper(&self) -> Option<&dyn TaskStopper> {
        None
    }
    fn backgrounder(&self) -> Option<&dyn Backgrounder> {
        None
    }
    fn homed(&self) -> Option<&dyn Homed> {
        None
    }
    fn hearer(&self) -> Option<&dyn Hearer> {
        None
    }
    fn cache_keeper(&self) -> Option<&dyn CacheKeeper> {
        None
    }
    /// Keeps a working subagent's prompt cache from lapsing: see
    /// [`SubagentKeeper`]. Rust-only.
    fn subagent_keeper(&self) -> Option<&dyn SubagentKeeper> {
        None
    }
    /// It can be passed, running, to the same host process exec'd onto a
    /// newer rush: see [`Upgrader`]. Rust-only.
    fn upgrader(&self) -> Option<&dyn Upgrader> {
        None
    }
    /// It takes a new reasoning effort while it runs (host.go:2089).
    fn effort_setter(&self) -> Option<&dyn EffortSetter> {
        None
    }
    /// The session holds a sign-in its profile has since left: it should
    /// rest once its turn ends, and pick up on the new one (Go's Staler).
    fn stale(&self) -> bool {
        false
    }
    /// It keeps its own quota readings where its agent reads them: the
    /// host doesn't record its Quota events again (Go's QuotaKeeper).
    fn keeps_quota(&self) -> bool {
        false
    }
    /// Its agent's process, when it is a process of its own (Go's PIDer).
    fn pid(&self) -> Option<i32> {
        None
    }
    /// Its agent's lines reach StartOptions.tap: the caller has them there,
    /// and needn't keep its events too (Go's Tapper).
    fn taps(&self) -> bool {
        false
    }
    /// The conversation its agent replayed as it resumed, whole messages,
    /// given once: for an agent whose past nothing else can read. Rust-only.
    fn past(&self) -> Vec<Event> {
        Vec::new()
    }
    /// Ends the background tasks its agent's own records say have ended,
    /// though no word of it came over its connection, and says which (Go's
    /// `interface{ EndTasks() []string }`, which the host asks of a Conn:
    /// Kimi's).
    fn end_tasks(&self) -> Vec<String> {
        Vec::new()
    }
    /// How long session's task list is, when its agent keeps one and
    /// repeats all of it to the model time and again (Claude Code). None
    /// for no list, or an agent without one. Rust-only.
    fn task_counts(&self, session: &str) -> Option<TaskCounts> {
        let _ = session;
        None
    }
}

/// A session's task list, counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TaskCounts {
    pub total: usize,
    pub finished: usize,
}

/// Takes a new reasoning effort live, without a restart (Go's
/// `interface{ SetEffort(string) error }`, host.go:2089).
pub trait EffortSetter {
    fn set_effort(&self, effort: &str) -> Result<()>;
}

/// Takes answers to a Question: each Ask's chosen labels, keyed by the
/// Ask's id, or its text when it has none.
pub trait Answerer {
    fn answer_question(&self, id: &str, answers: &HashMap<String, Vec<String>>) -> Result<()>;
}

/// Takes an approval's answer with more than an option: the call's input
/// as you changed it, in the agent's own words, and a refusal's message,
/// and whether a refusal stops the turn.
pub trait Responder {
    fn allow(&self, approval_id: &str, input: Option<&RawValue>, always: bool) -> Result<()>;
    fn deny(&self, approval_id: &str, message: &str, interrupt: bool) -> Result<()>;
}

/// Passes a request in the agent's own control protocol through for a
/// client, and waits for its reply.
pub trait Asker {
    fn ask(&self, req: &RawValue) -> Result<RawJson>;
}

/// Breaks down what fills the context window, as the agent counts it.
pub trait ContextReader {
    fn context_usage(&self) -> Result<usage::Context>;
}

/// Stops one task beside the turn, leaving the turn and the rest running.
pub trait TaskStopper {
    fn stop_task(&self, id: &str) -> Result<()>;
}

/// Moves a call the turn is waiting on into the background, so the turn
/// carries on; an empty id moves every one.
pub trait Backgrounder {
    fn background(&self, call_id: &str) -> Result<()>;
}

/// Runs in the home of a login, which a switch can leave behind. home is
/// that home; moved is whether new sessions run in another now. A moved
/// session needn't follow while its prompt cache is warm: the new login's
/// cache is empty, so its next turn would write the whole context again.
/// login is the account it started signed in as. own_pay: it pays with
/// credentials from its environment (a token, a key, a cloud's), so it
/// spends no saved login, its limits aren't one's, and it never moves to
/// another; login is "" then.
pub trait Homed {
    fn home(&self) -> String;
    fn moved(&self) -> bool;
    fn login(&self) -> String;
    fn own_pay(&self) -> bool {
        false
    }
}

/// Can say whether its agent took in a message sent at since, as text:
/// None when it can't tell.
pub trait Hearer {
    fn heard(&self, text: &str, since: Ms) -> Option<bool>;
}

/// Keeps the prompt cache of an idle session warm: one small request that
/// reads the whole cached context, so its life starts over, and adds
/// nothing to the conversation (no turn, no message, nothing in the
/// transcript). It returns once the request is answered. See
/// crate::cachekeep for when.
pub trait CacheKeeper {
    fn keep_warm(&self) -> Result<()>;
}

/// Keeps a working subagent's prompt cache from lapsing while it waits on
/// a long call: moves that call (by its id, a call the subagent made) to
/// the background, so the call goes on and the subagent gets its turn back
/// now, its next request reading its cache while it's still warm. Says
/// whether the call was found still waiting and moved. See
/// crate::subkeep for when.
pub trait SubagentKeeper {
    fn move_call(&self, call_id: &str) -> Result<bool>;

    /// Whether it can also refresh a subagent's cache outside the
    /// subagent's own turn ([`SubagentKeeper::refresh`]); why not, when it
    /// can't.
    fn refresher(&self) -> std::result::Result<(), String> {
        Err("its agent has no way to".into())
    }

    /// Refreshes the cache of the subagent whose task this is, waiting on
    /// a call of its own or, ended, on a job of its own: one small request
    /// that reads its whole context and adds nothing to its conversation, or
    /// to its parent's. The agent begins none after before, when the cache
    /// may have lapsed. It returns once the request is answered, which may
    /// take a while: not on a thread that has other work.
    fn refresh(&self, task: &str, before: Ms) -> Result<Refreshed> {
        let _ = (task, before);
        Err(self.refresher().err().unwrap_or_default().into())
    }
}

/// A subagent's cache refreshed: when the request began, and its tokens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Refreshed {
    pub at: Ms,
    pub read: i64,
    pub wrote: i64,
    pub output: i64,
}

/// A running agent as its host passes it to itself, exec'd onto a newer
/// rush: the agent's process goes on as it was, its pipes kept open across
/// the exec, and the new build takes it up where the old left off
/// ([`super::Adopter`]). Rust-only.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Upgrade {
    /// The agent's process, the host's child before and after; 0 for an
    /// agent with no process of its own.
    pub pid: i32,
    /// The files the agent is reached through, by name (stdin, stdout,
    /// ...): their numbers in the host, which stay open across the exec.
    pub fds: std::collections::BTreeMap<String, i32>,
    /// What the agent wrote that was read but not yet taken in: the new
    /// build reads it first.
    pub unread: Vec<u8>,
    /// What else the adapter needs to take its session up again, its own.
    pub state: serde_json::Value,
}

/// A running session that can be passed to a newer build of its host
/// without stopping its agent.
pub trait Upgrader {
    /// Stops taking in what the agent says, between two of its lines, and
    /// says how the new build reaches it. The session must not be used
    /// after, but through [`Upgrader::keep`]. An agent waiting on an
    /// answer can't be passed: that's an error, and nothing changes.
    fn pass(&self) -> Result<Upgrade>;
    /// Whether it could be passed now, as far as can be told without
    /// holding it: why not, else (Rust-only).
    fn ready(&self) -> std::result::Result<(), super::Busy> {
        Ok(())
    }
    /// The exec didn't happen: carry on as before pass.
    fn keep(&self);
}
