//! The Session: an open conversation's message box, sending, the queue,
//! interrupting and the live state of a session rush hosts. The
//! milestone-1 read-only view (session.rs) stays the conversation; this
//! group adds what's under it and the keys that type, send and stop.
//! After Go's internal/ui/rushmode.go (hostConn :1452, syncHost :1894,
//! onHostLines :2083, paneDock's sending/queue/box/hint :3209-3687,
//! paneKey :3792, sendPane :4440, sendOffline :5001), sending.go,
//! sendmode.go, localqueue.go, subqueue.go, sessionviews.go (the queue's
//! keys :23-280), hosted.go (canInterrupt :196, stopTurn :202) and
//! stash.go (wipeBox :173, boxVert :225).
//!
//! Its views (sessionviews.go's tabs, rushmode.go's paneView and
//! paneHeader tabs), the dragged-over text (textsel.go), the map
//! (minimap.go), the pointer over the pane and header (pane_pointer.go,
//! header_pointer.go, header_context.go) and #expand/#collapse
//! (history_folds.go) are views.rs and the modules it names. rail.go is
//! the list's (list.rs).
//!
//! What the session sends goes through [`host::Hosts`]: the binary sets
//! rush-host's with [`host::set_hosts`], which also lets the screens start
//! sessions ([`start`]); without it [`host::NoHosts`] says rush can't send.

pub mod actions;
pub mod agentrows;
pub mod bare;
pub mod cards_host;
pub mod carry;
pub mod changes;
pub mod needsjump;
pub mod nextup;
// What fills a session's context window, drawn, is the base's (the accounts' info sheet draws it too).
pub use rush_ui_base::context;
pub mod conversation;
pub mod dock;
pub mod emeritus;
pub mod evict;
pub mod exchange;
pub mod finish;
pub mod history;
// What a session sends through, and the paint helpers, are the base's.
pub use rush_ui_base::host;
pub mod jobkeys;
pub mod jobprocs;
pub mod keys;
pub mod live;
pub mod memedit;
pub mod memory;
pub mod minimap;
pub mod moveto;
pub mod openrun;
pub mod overview;
pub mod panelsubs;
pub mod presets;
pub use rush_ui_base::paint;
pub mod livestep;
pub mod menubar_jump;
pub mod queue;
pub mod relay;
pub mod reopen;
pub mod running;
pub mod rushcmd;
pub mod rushmove;
pub mod scripts;
pub mod sending;
pub mod sendmode;
pub mod shellbox;
pub mod side;
pub mod slash;
pub mod spawned;
pub mod start;
pub mod subbox;
pub mod subfollow;
pub mod subname;
pub mod subpane;
pub mod subqueue;
pub mod subs;
pub mod subview;
pub mod switch;
pub mod taskcards;
pub mod tasks;
pub mod textsel;
pub mod told;
pub mod turnwants;
pub mod unused;
pub mod views;
pub mod viewsuggest;
pub mod workflow;

use std::collections::HashMap;

// The base's modules, so crate::frame::.. and the like read as they did in
// rush-ui. Each is the one module, not a copy. (The base's changes,
// finish, jobprocs and turnwants are named in full: this crate has its own.)
use rush_ui_base::{
    accounts, agentry, clanker, frame, header, imagerefs, keybind, list, look, model, overlay,
    sess, session, shells, sidecol, spawns, split, startdir, style, worker,
};

// Every test runs in a throwaway home (rush-testenv).
#[cfg(test)]
rush_testenv::sandboxed!();

use rush_core::time::Ms;

use crate::frame::Ext;
use crate::model::Model;
use queue::LocalQueue;
use sending::Outbox;
use sendmode::SendMode;
use subqueue::SubNote;

/// Adds the Session's keys, dock, paste, mouse and live state to x.
pub fn register(x: &mut Ext) {
    // A jump to a pinned prompt lands just below the pins that will show.
    let _ = crate::session::TOP_PINS.set(|v, start, h| {
        conversation::pin_plan(v, start, h)
            .iter()
            .filter(|p| p.0 < 2)
            .count()
    });
    // ctrl+b backgrounds what the turn waits on before /btw has it
    // (paneKey :4003).
    x.session_keys.insert(0, jobkeys::ctrl_b);
    // Focus in the column beside the conversation (tab or } from the box
    // or the conversation): its keys come before everything else's.
    x.session_keys.insert(0, side::focus_key);
    // And in the views panel standing in its place; the keys between
    // panes there first, as in the column.
    x.session_keys
        .insert(0, rush_ui_plugin_ui::views::beside::focus_key);
    x.session_keys.insert(0, keys::panel_pane_key);
    // ctrl+n: to the agent that waits on you elsewhere (Rust-only).
    x.session_keys.insert(0, needsjump::key);
    // A memory file being edited has every key first.
    x.session_keys.push(memedit::key);
    x.session_keys.push(memedit::draft_key);
    x.list_keys.push(memedit::list_draft_key);
    // enter and esc while a draft is carried from a Session, before the
    // Prompt's own (keys.go:279 carryKey).
    x.list_keys.insert(0, actions::carry_key);
    // A shell block picked in the conversation, and the box's ! mode,
    // before esc twice and the box's own keys (shellbox.rs).
    x.session_keys.push(shellbox::key);
    // A hosted child's own session: esc from its empty box is back in
    // its parent, alt+↑↓ its siblings, before esc twice and the box.
    x.session_keys.push(subpane::child_key);
    x.session_keys.push(keys::esc_twice);
    // The conversation's views: the key through them, and enter on a
    // turn or a step in another view, before a picked row's own keys.
    x.session_keys.push(presets::key);
    x.session_keys.push(viewsuggest::key);
    x.session_keys.push(textsel::key);
    x.session_keys.push(changes::full_key);
    x.session_keys.push(subview::key_first);
    x.session_keys.push(running::bg_key);
    x.session_keys.push(jobkeys::key);
    x.session_keys.push(exchange::key);
    // The picker over the box has ↑↓ tab enter while a command is typed
    // (paneKey :4079 slashKey).
    x.session_keys.push(slash::key);
    // A reply of the Needs-you section picked: its number or enter puts
    // it in the box.
    x.session_keys.push(turnwants::needs_key);
    x.session_keys.push(keys::key);
    x.session_dock.push(dock::dock);
    x.session_body.push(views::body);
    x.session_head.push(views::head);
    // A password pasted into a box's field (shellbox.rs) goes there.
    x.paste.push(shellbox::paste);
    x.paste.push(subbox::paste);
    x.paste.push(keys::paste);
    // The views beside the conversation have the pointer over them first.
    // A click anywhere on it first drops the column's keys and the text
    // dragged over, then goes on.
    x.mouse.push(keys::click_drops);
    // The column's left edge, held, is dragged before anything under it
    // has the pointer.
    x.mouse.push(side::edge_mouse);
    x.mouse.push(rush_ui_plugin_ui::views::beside::mouse);
    x.mouse.push(subview::mouse);
    x.mouse.push(keys::mouse);
    x.mouse.push(conversation::mouse);
    x.mouse.push(textsel::mouse);
    x.mouse.push(views::mouse);
    history::register(x);
    x.overlays.push(dock::locate);
    x.overlays.push(conversation::over);
    x.on_open.push(keys::on_open);
    x.on_fleet.push(live::on_fleet);
    x.on_fleet.push(start::pick_started);
    menubar_jump::register(x);
    x.on_fleet.push(rushmove::move_pending);
    moveto::register(x);
    x.on_fleet.push(turnwants::on_fleet);
    x.on_fleet.push(finish::on_fleet);
    // The list may not change again once they've all stopped.
    x.chores.push(rush_ui_base::chores::Chore {
        at: 5,
        every: 5,
        lead_only: false,
        when: finish::stops_wait,
        run: finish::say_stops,
    });
    // The agent you were in when rush last closed, opened again.
    reopen::register(x);
    // What sessions out of sight for a while hold of their runs, let go.
    evict::register(x);
    x.status.push(dock::status);
    // The views' dropdown under the Conversation tab, while open, has the
    // keys and the pointer before anything else.
    x.session_keys.insert(0, presets::menu_key);
    x.mouse.insert(0, presets::menu_mouse);
    // Every key and turn of the wheel, first and passed on: a view's
    // suggestion waits while you type or scroll (viewsuggest.rs).
    x.session_keys.insert(0, viewsuggest::watch_key);
    x.mouse.insert(0, viewsuggest::watch_mouse);
    // A run open on the conversation's page, its pane with the keys, has
    // every key first, and the pointer over its conversation (subpane.rs);
    // a hosted child's breadcrumb its click.
    x.session_keys.insert(0, subpane::key);
    x.mouse.insert(0, subpane::mouse);
    x.mouse.insert(0, subpane::crumb_click);
    // A bare hosted view's strip and agents have the pointer over them
    // before anything (bare.rs): the Session's header isn't drawn there.
    x.mouse.insert(0, bare::mouse);
    x.here_keys.push(subpane::here_keys);
}

/// The views' keys (a row picked, ↑↓ through the conversation), after
/// every other group's session keys: the cards take ↑ from an empty box
/// first, as paneKey does.
pub fn register_last(x: &mut Ext) {
    x.session_keys.push(subview::key);
    x.session_keys.push(views::key);
    // A hosted child's breadcrumb, over every group's header (subpane.rs).
    x.session_head.push(views::head_last);
    // A task typed in the box starts a session, once nothing before has
    // taken it (keys.go submit's last step).
    x.submit.push(start::submit);
}

/// What the Session keeps between frames, for every session opened.
#[derive(Default)]
pub struct Core {
    /// Each session's box, outbox and connection, by its key.
    pub conns: HashMap<String, Conn>,
    /// Messages waiting for sessions rush doesn't run, by key, and for
    /// watched subagents, by subqueue::key.
    pub local_q: HashMap<String, LocalQueue>,
    /// How enter sends to each session while it works, once picked.
    pub send_modes: HashMap<String, SendMode>,
    /// Messages meant for subagents their conversation doesn't show.
    pub sub_notes: HashMap<String, Vec<SubNote>>,
    /// The decisions answers last sent to each session, by key: the card's
    /// id and the text. The same again for the same card is no new message
    /// (cards_host's answer).
    pub sent_answers: HashMap<String, (String, String)>,
    /// The open conversation you last answered a card in, till you type
    /// there or leave it: who waits next is offered in it (nextup.rs).
    pub answered: Option<String>,
    /// The session whose subagent's run stands in its place for a call
    /// (subpane::as_run): its view then is the conversation.
    pub as_run: Option<String>,
    /// No map beside the conversation, whatever the config says (tests
    /// drawn as Go's, with HideMinimap).
    pub hide_map: bool,
    /// Bumped for each link opened: what an older one says is dropped.
    pub link_gen: u64,
    /// The session just started, picked once a reading of the list has it
    /// (selectOnLoad).
    pub select_on_load: String,
    /// The rush session of a spawned agent being opened as a session of
    /// its own, opened once a reading of the list has it as a row
    /// (spawned::open_session; Rust-only).
    pub open_on_load: String,
    /// When esc last met an empty box in esc_key's Session: esc again
    /// within a second asks to close it (escAt, escKey).
    pub esc_at: Ms,
    pub esc_key: String,
    /// What a rewind or a compaction put back in each session's box once
    /// its host is reached again, by key (m.rewound).
    pub rewound: HashMap<String, String>,
    /// The stopped rush session whose saved info was read for the
    /// session showing: read once each time it's shown (openSavedHost).
    pub saved: String,
    /// While Some, the work [`later`] is handed is kept here in order, to
    /// run as one (a stop with a message: tea.Sequence).
    pub seq: Option<Vec<Job>>,
}

/// Work for off the UI thread, and what's done with its result on it.
pub type Job = Box<dyn FnOnce() -> crate::frame::work::Apply + Send>;

/// Runs work off the UI thread, then apply with its result on it, as
/// Model::later does; while a sequence is being made ([`in_order`]) it
/// waits its turn in it.
pub fn later<T: Send + 'static>(
    m: &mut Model,
    work: impl FnOnce() -> T + Send + 'static,
    apply: impl FnOnce(&mut Model, T) -> crate::frame::Out + Send + 'static,
) {
    if let Some(seq) = core(m).seq.as_mut() {
        seq.push(Box::new(move || {
            let v = work();
            Box::new(move |m: &mut Model| apply(m, v))
        }));
        return;
    }
    m.later(work, apply);
}

/// Does what f starts off the UI thread as one job, each part in the
/// order f started it, and each one's result taken in that order after
/// (Go's tea.Sequence): a stop, then the message that says why.
pub fn in_order(
    m: &mut Model,
    f: impl FnOnce(&mut Model) -> crate::frame::Out,
) -> crate::frame::Out {
    let outer = core(m).seq.replace(Vec::new());
    let out = f(m);
    let jobs = std::mem::replace(&mut core(m).seq, outer).unwrap_or_default();
    if !jobs.is_empty() {
        later(
            m,
            move || jobs.into_iter().map(|j| j()).collect::<Vec<_>>(),
            |m, applies| {
                let mut out = crate::frame::Out::Idle;
                for a in applies {
                    if matches!(a(m), crate::frame::Out::Draw | crate::frame::Out::Close) {
                        out = crate::frame::Out::Draw;
                    }
                }
                out
            },
        );
    }
    out
}

/// One session's side of the Session (Go's hostConn, the parts that
/// aren't the conversation's view).
#[derive(Default)]
pub struct Conn {
    /// What every screen reads of it: its link, info and box (sess.rs).
    pub base: ConnCore,
    /// The pages it published, worked out again only as the session
    /// changes (artifactsOf).
    pub arts: rush_ui_plugin_ui::artifacts::Kept,
    /// What a click takes on the box's top edge, from and to, cells from
    /// the box's left edge, and the part the pointer is over, lit.
    pub edge_hits: Vec<(usize, usize, dock::EdgeAct)>,
    pub edge_lit: Option<(usize, usize)>,
    /// The box's top edge, and the queue card's first row, as rows into
    /// the dock.
    pub box_off: usize,
    pub q_off: usize,
    /// The queue card's rows as last drawn: the message on each, from
    /// the screen row q_top.
    pub q_rows: Vec<Option<usize>>,
    pub q_top: usize,
    /// The queue card is on the transcript's end, scrolling with it, and
    /// the screen rows [from, to) the conversation shows it in.
    pub q_panel: bool,
    /// Who waits next (nextup.rs): its row into the dock and how wide it
    /// is, and where a click takes it on screen: its row, from and to.
    pub next_off: Option<(usize, usize)>,
    pub next_at: Option<(usize, usize, usize)>,
    /// The task rows drawn just above the box, how wide, and whether
    /// they're opened from their one.
    pub task_rows: usize,
    pub task_w: usize,
    pub tasks_open: bool,
    /// The screen row the box's top edge landed on, as last drawn.
    pub box_y: Option<usize>,
    /// The column beside a wide conversation, as the dock last made it.
    pub side: side::Side,
    /// The column's row the arrow keys have picked (the first row of the
    /// item), while focus is in the column; None when it is not.
    pub side_pick: Option<usize>,
    /// The column's left edge, held by the mouse (side::edge_mouse).
    pub side_drag: Option<side::Drag>,
    /// When the column's edge was last clicked without a drag, for a
    /// double click; 0 for not lately.
    pub side_tap: Ms,
    pub q_shown: (usize, usize),
    pub out: Outbox,
    /// When the box was last wiped: its hints say how to bring it back.
    pub cleared_at: Ms,
    /// When it was last asked to stop.
    pub stop_armed: Ms,
    pub last_send: Ms,
    /// Its views: which shows, where each is, what the pointer is over.
    pub vs: views::ViewState,
    /// Text dragged over in its conversation.
    pub txt: textsel::TextSel,
    /// Its conversation's map.
    pub map: minimap::Minimap,
    /// How many rows the dock took as last drawn: the map runs on down
    /// beside them.
    pub dock_rows: usize,
    /// The runs its session started, as last read (subs.rs).
    pub runs: subs::Runs,
    /// The dock's running blocks as last drawn: the first row's index
    /// into the dock, and each row's ref, for clicks and ↑.
    pub run_rows: (usize, Vec<String>),
    /// The running blocks the dock handed the column beside the
    /// conversation, for side::make.
    pub side_runs: Vec<running::Block>,
    /// The decisions blocks not answered, newest first, as last worked
    /// out for the column, and the session's serial and events applied
    /// then: worked out again only when the conversation has changed.
    pub side_dec: (u64, u64, Vec<(u32, Vec<rush_convo::decisions::Decision>)>),
    /// The run it watches, and how it got there (subview.rs).
    pub watch: subview::Watch,
    /// The brief its start added to its prompt, by its rush id, and the
    /// id it was last asked for (c.brief, c.briefFor).
    pub brief: (String, String),
    pub brief_for: String,
    /// The whole transcript before the host's replay is being read: the
    /// host's lines are kept meanwhile (since), to put on top of it
    /// (c.keep, c.since).
    pub keep: bool,
    pub since: Vec<host::Said>,
    /// Rust-only: the view shows its transcript's end, read while its
    /// host was dialled, so it isn't left on "connecting…" (live.rs
    /// early). Once reached, the host's conversation is put together in
    /// shadow, the end staying on screen, and takes its place when the
    /// replay is in (the info that ends it) or by shadow_until.
    pub early: bool,
    pub shadow: Option<rush_convo::Session>,
    pub shadow_until: Option<std::time::Instant>,
    /// Another machine's conversation is on its way, put together off the
    /// UI thread (live.rs Coming): until it's all in, the view keeps what
    /// it shows, its last messages. Rust-only.
    pub coming: bool,
    /// Control requests passed to its agent, waiting on their answers, by
    /// id; and the last id given (c.asks, c.askN).
    pub asks: HashMap<String, rush_ui_session_cards::Reply>,
    /// What to do once its host, started for it, has said its info
    /// (Act::Start).
    pub on_up: Option<rush_ui_session_cards::Then>,
    pub ask_n: u64,
    /// What of its context window the session has never used, worked out
    /// when its count came (Unused).
    pub unused: Option<Vec<rush_ui_session_cards::slim::Unused>>,
    /// The paths its rewinds left, newest first, as read when its host
    /// was reached.
    pub branches: Vec<crate::host::Branch>,
    /// Its latest turns' shell calls rush ran as scripts, by tool call id,
    /// as last read (c.scripts).
    pub scripts: HashMap<String, scripts::Seen>,
    /// What its running Bash calls are doing now, by tool call id.
    pub lives: HashMap<String, livestep::Seen>,
    /// The / # @ picker's row (c.slashSel).
    pub slash_sel: usize,
    /// The commands and skills on disk for its agent's account and
    /// folder, the names of the skills among them, and when they were
    /// read (c.local, c.skills, commandsOf's 30 seconds).
    pub local: Vec<rush_core::event::Command>,
    pub skills: std::collections::HashSet<String>,
    pub local_at: Option<Ms>,
    /// What /model and /effort were last switched to here, by name, ""
    /// for the agent's own default (c.picked): put back when the host
    /// refuses it.
    pub picked: HashMap<String, String>,
    /// The box runs what's typed as a shell command (`!` typed into it
    /// empty): enter runs it in the session's folder (shellbox.rs).
    pub bang: bool,
    /// When it was last seen shown (opened, beside the list, a tile's),
    /// 0 for not yet: its runs' conversations are let go once it hasn't
    /// been for a while (evict.rs; Rust-only).
    pub shown_at: Ms,
}

impl std::ops::Deref for Conn {
    type Target = ConnCore;
    fn deref(&self) -> &ConnCore {
        &self.base
    }
}

impl std::ops::DerefMut for Conn {
    fn deref_mut(&mut self) -> &mut ConnCore {
        &mut self.base
    }
}

// The open session's key, an agent by key, busy and where an agent is
// driven from are the base's (crate::sess).
pub use crate::sess::{ConnCore, agent, busy, open_key, where_};

/// The Session's state.
pub fn core(m: &mut Model) -> &mut Core {
    m.kept::<Core>()
}

/// Session key's side, made on first use.
pub fn conn<'a>(m: &'a mut Model, key: &str) -> &'a mut Conn {
    core(m).conns.entry(key.to_string()).or_default()
}

/// The key the row of keys says opens or closes a picked row: the one
/// you set, else enter (rushmode.go:5161 rowKey). rush's store is the
/// newest once it has read the config.
pub fn row_key(m: &Model) -> String {
    let set =
        crate::accounts::loaded_config(m).map_or(m.cfg.row_key.as_str(), |c| c.row_key.as_str());
    if set.is_empty() {
        "enter".into()
    } else {
        set.into()
    }
}
