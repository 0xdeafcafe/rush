//! Drawing one turn: its heading (what you said, who answered), its items
//! as an open turn has them or a finished one's story, steps and runs of
//! them, and the live line. Port of internal/convo/render.go (drawer, add,
//! squeezed, head, open, drawItems, item, notice, interject, compacted,
//! liveLine, verb, groupWords, run, runGroups, gap, prose, answer, step,
//! cells, label, command, summary, body, pictures, shellBody, cmdRule,
//! errorLine, output, diff, diffLine, widen, addRows, hangRows),
//! history_settled.go (settled, story, speaker, batched, doc, docPreview,
//! settledRun), history_preview.go (folded), rails.go (railed, own,
//! putRail), userbox.go (userBox, askRows, pasteRows, otherAsk, chip,
//! chipOf, chipRows: your chips linked to rush:message/<ref>; render.go:4246
//! messageLinks; :1832 an @agent in styledAsk),
//! denied.go, errcard.go, cards.go:1572-1639 (cardText, box),
//! userbox.go:95, :143 (the card's answer as what you chose),
//! messages.go:21 (messageTool), :202 (stopTool), :216 (toolLabel), :281
//! (toolSummary), views.go:60-140 (views, viewHint), hooks.go:58 (hooks)
//! and pastechip.go. The agents a command ran, once found, after
//! render.go:2342-2346 (spawnName on an opened relayed agent's row,
//! :2582), :2395-2414 (their steps under it, a fan's rows), :3088-3096
//! (what it said back as its body), :3545 (brief), :2611 (a fan's label),
//! :2940 (its summary), :2272 (runLive's mark) and spawn.go:573-700
//! (SetChildren, reply).

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::LazyLock;

use regex::Regex;
use rush_core::text::{Color, Line, Style};
use rush_core::time::Ms;
use rush_hl::Lang;

use super::cards::key_hint;
use super::code::{Emph, HlState, highlight, lang_for, pretty_json, pretty_text};
use super::shell::{
    CwdAt, OutSpan, Places, base_name, chain_glyph, chain_label, chain_spans, compound, drop_cd,
    echo_marks, mark_heading, phrases, program, quiet_tint, quiet_tokens, resolve_tmp,
    script_lines, segments, shell_lines, shell_shape, short_paths, subshell_lines, token_rows,
    truncate_cells,
};
use super::style::one_line;
use super::style::*;
use super::txt::width as width_of;
use super::txt::{Txt, blanks, code_rows, row, width, wrap};
use super::udiff::{UDiff, clean_output, collapse_cr, expand_tabs, has_diff, parse_diff, unscreen};
use super::{CAP_ROW, Depth, GUTTER, Options, RenderedLine};
use crate::model::{Item, STALL_AFTER, Session, Status, Step, StepId, Turn, agent_name};
use crate::text::{first_line, first_non_empty};
use crate::transcript::pr_news_parts;
use rush_core::event::{Exchange, Peer};
use rush_core::tool::{Call, Kind, Output};

pub(crate) mod agtools;
pub(crate) mod chain;
pub(crate) mod diffbox;
pub(crate) mod liveout;
pub(crate) mod presets;
pub(crate) mod shellbox;

/// Rows of lines an edit's diff shows in Normal until opened.
const DIFF_CAP: usize = 30;

fn re(s: &str) -> Regex {
    Regex::new(s).expect("a valid pattern")
}

/// A step read once a render: its call and how it came out.
pub(crate) struct Info {
    pub call: Call,
    pub out: Output,
}

/// Draws one turn.
pub(crate) struct Drawer<'a> {
    pub s: &'a Session,
    pub t: &'a Turn,
    pub o: &'a Options,
    pub p: &'a Places,
    pub r: String,
    pub cw: usize,
    pub lines: Vec<RenderedLine>,
    /// The session's newest step when it's in this turn.
    pub latest: Option<StepId>,
    /// Whether it's the session's first turn, which draws the hooks.
    pub first: bool,
    /// The agents' sessions being drawn, outermost first (kid_steps).
    pub(crate) within: Vec<&'a Session>,
    /// A timer under FAST_UNDER was drawn.
    pub fast: bool,
    pub(crate) named: bool,
    pub(crate) rule: bool,
    pub(crate) peek: bool,
    pub(crate) tool: i32,
    pub(crate) helper: i32,
    pub(crate) while_: bool,
    pub(crate) worked: bool,
    pub(crate) marks: HashSet<String>,
    pub(crate) lg: Option<&'static Lang>,
    pub(crate) by_path: bool,
    pub(crate) hs: HlState,
    pub(crate) hs_path: String,
    pub(crate) hs_n: usize,
    pub(crate) spans: Vec<OutSpan>,
    pub(crate) view: &'static str,
    pub(crate) nowrap: bool,
    infos: std::cell::RefCell<HashMap<StepId, Rc<Info>>>,
    /// How each finished shell step's tools came out, read once a render.
    pub(crate) cames: std::cell::RefCell<HashMap<StepId, Rc<Vec<super::outcome::Came>>>>,
    /// The shell step whose output is being drawn: one gutter, no hang,
    /// its problems as a table, what's left out said at the end.
    pub(crate) shell: Option<StepId>,
    /// What a shell step searched for, marked where its output shows it.
    pub(crate) hit: Option<Regex>,
    /// An open turn's parts as last drawn, when it's drawn through the
    /// unit memo, and what they all read besides their own items.
    pub(crate) units: Option<&'a mut super::units::Units>,
    pub(crate) ctx: Option<u64>,
    /// The turn's index in the session, for another view (presets.rs).
    pub(crate) ti: usize,
    /// Steps show open unless folded by hand, and diffs whole: a file
    /// opened in the Code view.
    pub(crate) force_open: bool,
    /// The start hooks stay out: another view's turn.
    pub(crate) no_hooks: bool,
    /// The reply being drawn, by its index in the turn, and how many of
    /// its shell blocks were drawn so far: each is a box of its own
    /// (shellbox.rs).
    pub(crate) text_item: Option<usize>,
    pub(crate) shell_k: usize,
    /// The `!` runs of the turn drawn so far.
    pub(crate) bangs_done: HashSet<String>,
    /// Where a shell box sits in another view: its inside this wide, on
    /// the right (your side of a chat) or the left; None as in Normal.
    pub(crate) box_place: Option<(usize, bool)>,
    /// A box drawn under a row of its own (a run's line in another
    /// view): that row carries its ref, not the box's top edge.
    pub(crate) box_under_row: bool,
}

impl<'a> Drawer<'a> {
    /// t opening the file at p when clicked, a relative p taken from the
    /// session's folder; t as it is when there's no telling where p is
    /// (render.go:2007 fileLink).
    pub(crate) fn file_link(&self, p: &str, t: Txt) -> Txt {
        match super::markdown::link_target(&self.p.abs(p)) {
            Some(u) => super::markdown::linked(t, &u),
            None => t,
        }
    }

    pub fn new(s: &'a Session, t: &'a Turn, o: &'a Options, p: &'a Places) -> Drawer<'a> {
        Drawer {
            s,
            t,
            o,
            p,
            r: format!("t{}", t.n),
            cw: o.width.min(o.row_cap()),
            lines: Vec::new(),
            latest: None,
            first: false,
            within: Vec::new(),
            fast: false,
            named: false,
            rule: false,
            peek: false,
            tool: 0,
            helper: 0,
            while_: false,
            worked: false,
            marks: HashSet::new(),
            lg: None,
            by_path: false,
            hs: HlState::default(),
            hs_path: String::new(),
            hs_n: 0,
            spans: Vec::new(),
            view: "",
            nowrap: false,
            infos: Default::default(),
            cames: Default::default(),
            shell: None,
            hit: None,
            units: None,
            ctx: None,
            ti: 0,
            force_open: false,
            no_hooks: false,
            text_item: None,
            shell_k: 0,
            bangs_done: HashSet::new(),
            box_place: None,
            box_under_row: false,
        }
    }

    // ---- rows ----

    /// Column 0: the turn's quiet rule, by whose rows these are.
    pub(crate) fn spine(&self) -> Txt {
        if !self.rule || self.o.no_rule {
            Txt::raw(" ")
        } else if self.helper > 0 {
            paint(C_HELPER, "▍")
        } else if self.tool > 0 {
            paint(SPINE_TOOL, "│")
        } else {
            paint(SPINE_BAR, "▍")
        }
    }

    fn spine_text(&self) -> &'static str {
        if !self.rule || self.o.no_rule {
            ""
        } else if self.tool > 0 && self.helper == 0 {
            "│"
        } else {
            "▍"
        }
    }

    pub(crate) fn sp(&self, n: usize) -> Txt {
        self.spine().and(blanks(n))
    }

    /// Appends a row; the selected one gets the cursor in the gutter.
    pub(crate) fn add(&mut self, r: &str, bg: Color, left: Txt, right: Txt) {
        let mut left = left;
        if !r.is_empty() && r == self.o.selected {
            let sp = self.spine();
            if let (Some(a), Some(b)) = (left.0.first(), sp.0.first())
                && a.text == b.text
                && a.style == b.style
            {
                left.0.remove(0);
            }
            left = cursor().and(left);
        }
        let line = row(bg, left, right, self.o.width, self.cw);
        self.lines.push(RenderedLine {
            line,
            r#ref: r.to_string(),
            wrap: false,
            owner: String::new(),
        });
    }

    /// A "… N lines · ctrl+o shows all" row. They all click the same (one
    /// ref), but each is its own thing to hover: its owner is unique, so
    /// pointing at one never lights another.
    pub(crate) fn add_show_all(&mut self, left: Txt) {
        let at = self.lines.len();
        self.add(SHOW_ALL_REF, BG_WELL, left, Txt::new());
        if let Some(l) = self.lines.last_mut() {
            l.owner = format!("{SHOW_ALL_REF}#{at}");
        }
    }

    /// A row that may use the pane's whole width.
    fn add_wide(&mut self, r: &str, left: Txt) {
        let mut left = left;
        if !r.is_empty() && r == self.o.selected {
            let sp = self.spine();
            if let (Some(a), Some(b)) = (left.0.first(), sp.0.first())
                && a.text == b.text
            {
                left.0.remove(0);
            }
            left = cursor().and(left);
        }
        let line = row(Color::Default, left, Txt::new(), self.o.width, self.o.width);
        self.lines.push(RenderedLine {
            line,
            r#ref: r.to_string(),
            wrap: false,
            owner: String::new(),
        });
    }

    /// What Claude showed with rush's show tool: the drawing in a frame of
    /// its own, never wrapped (render.go:4165).
    fn figure(&mut self, id: StepId, r: &str, indent: usize) -> bool {
        let st = self.s.step(id);
        let Some(rows) = drawing(st) else {
            return false;
        };
        let v = input_value(st);
        let t = one_line(str_of(&v, "title"));
        let title = if t.is_empty() {
            "drawing".to_string()
        } else {
            t
        };
        let pad = self.sp(indent - 1);
        let wide = rows.iter().map(|r| width(r)).max().unwrap_or(0);
        let room = 8.max(self.o.width as isize - pad.width() as isize - 4) as usize;
        if let Some(l) = self.lines.last()
            && !trimmed_is(&l.line, self.spine_text())
        {
            self.blank();
        }
        let inner = wide.max(width(&title) + 6).min(room);
        let edge = |l: &str, rt: &str, label: Txt| -> Txt {
            let mut head = faint(&format!("{l}─"));
            if !label.is_empty() {
                head = head.and_raw(" ").and(label).and_raw(" ");
            }
            let mut fill = (inner + 3) as isize - head.width() as isize;
            if fill < 1 {
                head = head.truncate(inner + 1, &Txt::raw("…"));
                fill = (inner + 3) as isize - head.width() as isize;
            }
            pad.clone()
                .and(head)
                .and(faint(&format!("{}{rt}", "─".repeat(fill.max(0) as usize))))
        };
        let top = edge("╭", "╮", glyph_color("◇").and_raw(" ").and(text(&title)));
        self.add_wide(r, top);
        for row in &rows {
            let mut cell = paint(C_WHITE, row);
            if width(row) > inner {
                cell = cell.take(inner - 1).and(faint("›"));
            }
            let cw = cell.width();
            let l = pad
                .clone()
                .and(faint("│"))
                .and_raw(" ")
                .and(cell)
                .and(blanks(inner.saturating_sub(cw)))
                .and_raw(" ")
                .and(faint("│"));
            self.add_wide("", l);
        }
        let mut foot = Txt::new();
        if wide > inner {
            foot = dim(&key_word(&format!(
                "{} more columns · pick it, alt+c copies it whole",
                wide - inner
            )));
        }
        let bottom = edge("╰", "╯", foot);
        self.add_wide("", bottom);
        self.blank();
        true
    }

    /// A message step as its card: who it went to on its top edge, what it
    /// said inside, how it went at its foot (messages.go:144).
    fn message(&mut self, id: StepId, r: &str, indent: usize) {
        let st = self.s.step(id);
        let v = input_value(st);
        let body = first_non_empty(&[
            str_of(&v, "message"),
            str_of(&v, "text"),
            str_of(&v, "content"),
        ])
        .to_string();
        let gist = one_line(str_of(&v, "summary"));
        let room = self.cw.min(CAP_ROW) as isize - indent as isize - 4;
        if room < 24 {
            let l = self
                .sp(indent - 1)
                .and(self.status_mark(st))
                .and_raw(" ")
                .and(self.label(id));
            self.add(r, Color::Default, l, Txt::new());
            return;
        }
        let room = (room as usize).min(72);
        let (frame, mark) = match st.status {
            Status::Failed => (C_LOST_Q, C_RED),
            Status::Waiting => (C_WARN_Q, C_YELLOW),
            Status::Denied => (C_FAINT, C_DIM),
            _ => (C_FAINT, C_BLUE),
        };
        let mut head = if st.status != Status::Ok {
            self.status_mark(st).and_raw(" ")
        } else {
            Txt::new()
        };
        match &*st.tool {
            "SendMessage" => {
                let to = first_non_empty(&[str_of(&v, "to"), str_of(&v, "recipient")]);
                let to = sent_to(&recipient_kept(self.s, st, to));
                head = head
                    .and(paint(mark, "→"))
                    .and_raw(" ")
                    .and(dim("to "))
                    .and(text(&to));
            }
            "SubagentHandback" => {
                head = head
                    .and(paint(mark, "↩"))
                    .and_raw(" ")
                    .and(dim("reported back"))
            }
            _ => {
                head = head
                    .and(paint(mark, "◉"))
                    .and_raw(" ")
                    .and(dim("notified you"))
            }
        }
        let open = self.o.verbose || self.o.open.get(r).copied().unwrap_or(false);
        let rows = if open {
            let mut rows = Vec::new();
            if !gist.is_empty() {
                rows = wrap(&paint(C_WHITE, &gist), room);
            }
            rows.extend(self.message_markdown(&body, room));
            rows
        } else if !gist.is_empty() {
            card_text(&gist, &body.split('\n').collect::<Vec<_>>(), room)
        } else {
            let b = body.trim();
            let (first, rest) = b.split_once('\n').unwrap_or((b, ""));
            card_text(first, &rest.split('\n').collect::<Vec<_>>(), room)
        };
        let foot = delivery(st);
        self.card(r, indent, head, Txt::new(), rows, foot, room, frame);
    }

    /// A message's words as markdown, laid out at the card's width.
    fn message_markdown(&self, body: &str, room: usize) -> Vec<Txt> {
        let o = Options {
            width: room + 2,
            verbose: self.o.verbose,
            ..Options::default()
        };
        let mut child = Drawer::new(self.s, self.t, &o, self.p);
        child.cw = room + 2;
        child.markdown(body.trim(), 1, C_SUB, true);
        child
            .lines
            .into_iter()
            .map(|l| {
                let mut t = Txt(l.line.spans).skip(1);
                while let Some(last) = t.0.last_mut() {
                    let n = last.text.trim_end_matches(' ').len();
                    if n == 0 {
                        t.0.pop();
                        continue;
                    }
                    last.text.truncate(n);
                    break;
                }
                t
            })
            .collect()
    }

    /// The row just added carries on the one before it.
    /// Whether what's drawn now is a message you sent while it worked.
    pub(crate) fn while_now(&self) -> bool {
        self.while_
    }

    pub(crate) fn wrapped(&mut self) {
        if let Some(l) = self.lines.last_mut() {
            l.wrap = true;
        }
    }

    pub(crate) fn blank(&mut self) {
        let sp = self.spine();
        self.add("", Color::Default, sp, Txt::new());
    }

    /// A row with nothing on it, outside the turn's rule.
    fn bare(&mut self) {
        self.add("", Color::Default, Txt::new(), Txt::new());
    }

    /// Row i holds only the spine, whatever its ref.
    pub(crate) fn spine_only(&self, i: usize) -> bool {
        trimmed_is(&self.lines[i].line, self.spine_text())
    }

    pub(crate) fn is_blank(&self, i: usize) -> bool {
        let l = &self.lines[i];
        l.r#ref.is_empty() && trimmed_is(&l.line, self.spine_text())
    }

    /// A blank row, unless the last row already is one or there's none.
    pub(crate) fn gap(&mut self) {
        let n = self.lines.len();
        if n > 0 && !self.is_blank(n - 1) {
            self.blank();
        }
    }

    /// A row of space above what follows, unless the last row is one.
    fn air(&mut self) {
        if let Some(l) = self.lines.last()
            && trimmed_is(&l.line, self.spine_text())
        {
            return;
        }
        let sp = self.spine();
        self.add("", Color::Default, sp, Txt::new());
    }

    fn work(&mut self, f: impl FnOnce(&mut Self)) {
        self.tool += 1;
        f(self);
        self.tool -= 1;
    }

    /// The rows drawn since from are ref's (rails.go:44).
    pub(crate) fn own(&mut self, r: &str, from: usize) {
        let mut end = self.lines.len();
        while end > from && self.is_blank(end - 1) {
            end -= 1;
        }
        for l in &mut self.lines[from..end] {
            if l.owner.is_empty() {
                l.owner = r.to_string();
            } else if l.owner != r && !l.owner.starts_with(&format!("{r}{OWNER_SEP}")) {
                l.owner = format!("{r}{OWNER_SEP}{}", l.owner);
            }
        }
    }

    /// Runs a rail down column col beside the rows draw makes: ╭ on its
    /// header, │ down the rest, ╰ on the last (rails.go:16).
    fn railed(&mut self, col: usize, header: bool, draw: impl FnOnce(&mut Self)) {
        let from = self.lines.len();
        draw(self);
        let mut end = self.lines.len();
        while end > from && self.is_blank(end - 1) {
            end -= 1;
        }
        for i in from..end {
            let g = if i == from && header {
                "╭"
            } else if i == end - 1 {
                "╰"
            } else {
                "│"
            };
            put_rail(&mut self.lines[i].line, col, g);
        }
        if header && from < end && !self.lines[from].r#ref.is_empty() {
            let r = self.lines[from].r#ref.clone();
            self.own(&r, from);
        }
    }

    pub(crate) fn since(&mut self, t: Ms) -> String {
        let x = self.o.now - t;
        if x < FAST_UNDER {
            self.fast = true;
        }
        dur(x)
    }

    pub(crate) fn info(&self, id: StepId) -> Rc<Info> {
        if let Some(i) = self.infos.borrow().get(&id) {
            return i.clone();
        }
        let st = self.s.step(id);
        let i = Rc::new(Info {
            call: st.call().clone(),
            out: st.out(),
        });
        self.infos.borrow_mut().insert(id, i.clone());
        i
    }

    /// Clean, routine steps a turn can fold into one row (render.go:2161).
    fn foldable(&self, id: StepId) -> bool {
        let st = self.s.step(id);
        if st.status != Status::Ok || hidden(st) || shown(st) || !st.images.is_empty() {
            return false;
        }
        // Returned, but its chain runs on in the background: where it is
        // stays in sight.
        if !self.s.running_label(id).is_empty() {
            return false;
        }
        if st.kind == Kind::Read && thumbable(&self.p.abs(&self.info(id).call.input.path)) {
            return false;
        }
        if matches!(glyph_for(st), "✎" | "⇉" | "◆" | "◇")
            || self.o.ran.contains_key(&*st.id)
            || crate::model::runs::rush_tool(&st.tool).is_some()
        {
            return false;
        }
        !message_tool(&st.tool)
    }

    fn step_ref(&self, st: &Step) -> String {
        format!("{}:s:{}", self.r, st.id)
    }

    // ---- the turn ----

    /// How the turn ended, when that's worth a glyph: a stop or a failure.
    fn mark(&self) -> Txt {
        if self.t.stopped {
            dim("⏹ ")
        } else if !self.t.err.is_empty() {
            paint(C_RED, "✗ ")
        } else {
            Txt::new()
        }
    }

    /// The turn's steps, the drawings it showed not among them: they're
    /// part of the reply.
    pub(crate) fn steps_counted(&self) -> usize {
        self.t
            .steps
            .iter()
            .filter(|&&id| !shown(self.s.step(id)))
            .count()
    }

    fn meta(&self) -> String {
        let t = self.t;
        let end = if t.live { self.o.now } else { t.end };
        let mut parts = Vec::new();
        let n = self.steps_counted();
        if n > 0 {
            parts.push(plural(n, "step"));
        }
        if t.start != 0 && end - t.start >= 100 {
            parts.push(dur(end - t.start));
        }
        let m = money(t.cost);
        if !m.is_empty() {
            parts.push(m);
        }
        parts.join("   ")
    }

    /// The start of a turn, open or folded: a gap, then what you said in its
    /// box, or the line for what woke it (render.go:686).
    fn head(&mut self) {
        let t = self.t;
        self.opening();
        self.hooks();
        self.rule = true;
        self.bare();
        let mut imgs = Vec::new();
        if !t.images.is_empty() && !t.prompt.contains("[Image #") {
            imgs = image_names(&t.images);
        }
        let mut ask = fold_pastes(&t.prompt);
        if ask.is_empty() {
            ask = unasked(t).to_string();
        }
        let multi = t.command.contains('\n');
        if multi {
            ask.clear();
        }
        let (noun, how, wake) = woke(t);
        let yours = t.from.is_empty()
            && !wake
            && rush_ask(t).is_empty()
            && (!t.prompt.trim().is_empty() || !imgs.is_empty() || multi);
        if yours {
            let mut ask = if multi { "" } else { t.prompt.trim() };
            // What you wrote called a retire off: rush's note to the agent
            // ahead of it is rush's line, not your words.
            if let Some(rest) = crate::emeritus::called_off(ask) {
                self.rush_line("retire called off: you wrote to it");
                ask = rest;
            }
            let r = self.r.clone();
            let pics = sent_images(&t.pictures, &t.images);
            self.user_box(&r, ask, &imgs, &pics, multi);
        } else {
            self.other_ask(&ask, noun, how, wake);
            self.baton_under();
        }
        if multi {
            let cmd = t.command.clone();
            self.shell_body(None, &cmd, GUTTER + 1);
        }
    }

    /// What start hooks said, at the top of the first turn (hooks.go:58).
    fn hooks(&mut self) {
        if !self.first || self.no_hooks {
            return;
        }
        for (i, h) in self.s.hooks.iter().enumerate() {
            let r = format!("{}:hook:{i}", self.r);
            let head = dim(&format!("◇ {} · {}", h.event, first_line(&h.text)));
            let open = self.o.open.get(&r).copied().unwrap_or(false);
            let lead = Txt::raw(" ").and(blanks(GUTTER - 3));
            if !open {
                self.add(
                    &r,
                    Color::Default,
                    lead.and(faint("▸ ")).and(head),
                    Txt::new(),
                );
                continue;
            }
            self.add(
                &r,
                Color::Default,
                lead.and(faint("▾ ")).and(head),
                Txt::new(),
            );
            let w = 10.max((self.cw.saturating_sub(GUTTER + 3)).min(self.o.prose_cap()));
            for l in h.text.split('\n') {
                for row in wrap(&dim(l.trim_end_matches(' ')), w) {
                    let left = Txt::raw(" ").and(blanks(GUTTER + 1)).and(row);
                    self.add(&r, Color::Default, left, Txt::new());
                }
            }
        }
    }

    /// Names the agent answering under what you said, and when it began.
    fn speaker(&mut self) {
        if self.t.items.is_empty() {
            return;
        }
        self.bare();
        let who = if self.o.speaker.is_empty() {
            "Agent"
        } else {
            &self.o.speaker
        };
        let mut l = self.spine().and_raw(" ").and(paint(C_ORANGE.bold(), who));
        if self.t.start != 0 {
            l.push(dim(&format!(
                "  {}",
                clock(self.t.start, self.o.offset(self.t.start))
            )));
        }
        if !self.o.agent.is_empty() {
            l.push(faint(" · "));
            l.push(paint(C_SUB, &self.o.agent));
        }
        self.add("", Color::Default, l, Txt::new());
    }

    /// An open turn: everything in it (render.go:735).
    pub fn open(&mut self) {
        self.head();
        self.speaker();
        let t = self.t;
        let items = &t.items;
        // A running turn keeps its last few steps in view.
        let mut keep = items.len();
        if t.live {
            let mut seen = 0;
            for i in (0..items.len()).rev() {
                if matches!(items[i], Item::Step(_)) {
                    seen += 1;
                    if seen == 3 {
                        keep = i;
                        break;
                    }
                }
            }
            if seen < 3 {
                keep = 0;
            }
        }
        if self.storied() {
            self.story();
        } else {
            self.draw_items(0, items.len(), keep);
        }
        if t.live && !self.o.hide_activity && !self.left_open() {
            if self.o.dock_activity {
                self.docked_live_line();
            } else {
                self.live_line();
            }
        }
        if t.stopped {
            let l = self.spine().and_raw("   ").and(dim("⏹ stopped"));
            self.add("", Color::Default, l, Txt::new());
        } else if !t.err.is_empty() && !t.live {
            let e = t.err.clone();
            self.err_card(&e);
        }
        if self.needs_here() {
            self.needs_section();
        }
        // The rail stops at the last thing drawn.
        while self.lines.len() > 1 {
            let l = self.lines.last().unwrap();
            if l.r#ref.is_empty() && trimmed_is(&l.line, self.spine_text()) {
                self.lines.pop();
            } else {
                break;
            }
        }
        let m = self.meta();
        if !m.is_empty() && !t.live && self.steps_counted() > 0 {
            let sp = self.spine();
            self.add("", Color::Default, sp, dim(&m).and_raw("  "));
        }
    }

    /// A turn gone past, as its story (history_settled.go:17).
    pub fn settled(&mut self) {
        self.head();
        self.speaker();
        self.story();
        if self.t.stopped {
            let l = self.spine().and_raw("   ").and(dim("⏹ stopped"));
            self.add("", Color::Default, l, Txt::new());
        } else if !self.t.err.is_empty() {
            let l = self
                .sp(GUTTER - 1)
                .and(paint(C_RED, &format!("✗ {}", self.t.err)));
            self.add("", Color::Default, l, Txt::new());
        }
        let m = self.meta();
        if !m.is_empty() && self.steps_counted() > 0 {
            let sp = self.spine();
            self.add("", Color::Default, sp, dim(&m).and_raw("  "));
        }
    }

    /// A turn folded by hand: what you said, and one dim line.
    pub fn folded(&mut self) {
        self.head();
        let r = self.r.clone();
        if let Some(l) = self.lines.last_mut() {
            l.r#ref = r.clone();
        }
        let mut meta = self.meta().replace("   ", " · ");
        if !meta.is_empty() {
            meta.push_str(" · ");
        }
        let l = self
            .sp(GUTTER - 1)
            .and(faint("▸ "))
            .and(self.mark())
            .and(dim(&format!("{meta}show")));
        self.add(&r, Color::Default, l, Txt::new());
    }

    fn storied(&self) -> bool {
        !self.t.live
            && !waiting(self.s, self.t)
            && !self.o.verbose
            && self.o.depth == Depth::Default
    }

    /// A finished turn's body: its words, its batches, the documents it
    /// wrote (history_settled.go:40).
    fn story(&mut self) {
        let items = &self.t.items;
        let mut run: Vec<usize> = Vec::new();
        // Results its agents handed back among those steps: they don't
        // part the run, and are one line under it (Rust-only).
        let mut got: Vec<usize> = Vec::new();
        let mut at = 0;
        for (i, it) in items.iter().enumerate() {
            if run.is_empty() && got.is_empty() {
                self.bangs_upto(i);
            }
            match it {
                Item::Step(id) if self.batched(*id) => {
                    if run.is_empty() {
                        at = i;
                    }
                    run.push(i);
                    continue;
                }
                Item::Thinking(_) => continue,
                it if agent_result(it) => {
                    got.push(i);
                    continue;
                }
                _ => {}
            }
            self.flush_story(&mut run, at);
            self.results(&std::mem::take(&mut got));
            self.bangs_upto(i);
            self.item(i);
            if let Item::Step(id) = it
                && self.doc(*id)
            {
                self.doc_preview(*id);
            }
        }
        self.flush_story(&mut run, at);
        self.results(&got);
        self.bangs_upto(usize::MAX);
    }

    /// The results at these items: one as its own row, more as one line.
    fn results(&mut self, at: &[usize]) {
        let items = &self.t.items;
        let run: Vec<&Exchange> = at
            .iter()
            .filter_map(|&i| match &items[i] {
                Item::Exchange(x) => Some(&x.exchange),
                _ => None,
            })
            .collect();
        match run[..] {
            [] => {}
            [one] => self.exchange(one),
            _ => self.results_run(at[0], &run),
        }
    }

    fn flush_story(&mut self, run: &mut Vec<usize>, at: usize) {
        if run.len() == 1 {
            self.item(run[0]);
            run.clear();
        }
        if !run.is_empty() {
            let r = format!("{}:run:{at}", self.r);
            let ids: Vec<StepId> = run
                .iter()
                .filter_map(|&i| match self.t.items[i] {
                    Item::Step(id) => Some(id),
                    _ => None,
                })
                .collect();
            self.settled_run(&r, &ids);
            run.clear();
        }
    }

    /// Whether a finished turn's step folds into its batch.
    fn batched(&self, id: StepId) -> bool {
        let st = self.s.step(id);
        if matches!(glyph_for(st), "⇉" | "◆" | "◇")
            || self.o.ran.contains_key(&*st.id)
            || crate::model::runs::rush_tool(&st.tool).is_some()
        {
            return false;
        }
        if matches!(
            &*st.tool,
            "ScheduleWakeup"
                | "Monitor"
                | "PushNotification"
                | "SubagentHandback"
                | "EnterPlanMode"
                | "ExitPlanMode"
        ) {
            return false;
        }
        !hidden(st) && !message_tool(&st.tool) && !shown(st) && !self.artifact(id) && !self.doc(id)
    }

    /// The file a step wrote whole and what it wrote.
    fn written(&self, id: StepId) -> (String, String) {
        let st = self.s.step(id);
        if st.status != Status::Ok {
            return Default::default();
        }
        match st.kind {
            Kind::Write => {
                let i = self.info(id);
                (self.p.rel(&i.call.input.path), i.call.input.content.clone())
            }
            Kind::Shell => {
                let i = self.info(id);
                let c = &i.call;
                let sh = shell_shape(self.p, &c.input.command);
                if sh.kind == "write" {
                    (sh.what, sh.body)
                } else {
                    Default::default()
                }
            }
            _ => Default::default(),
        }
    }

    /// A step that wrote a document, its last write in the turn.
    fn doc(&self, id: StepId) -> bool {
        let st = self.s.step(id);
        if !matches!(st.kind, Kind::Write | Kind::Shell) {
            return false;
        }
        let (path, _) = self.written(id);
        let ext = path
            .rsplit_once('.')
            .map(|x| x.1.to_ascii_lowercase())
            .unwrap_or_default();
        if !matches!(
            ext.as_str(),
            "md" | "markdown" | "mdx" | "txt" | "rst" | "org" | "adoc"
        ) {
            return false;
        }
        for it in self.t.items.iter().rev() {
            if let Item::Step(j) = it
                && self.written(*j).0 == path
            {
                return *j == id;
            }
        }
        false
    }

    fn doc_preview(&mut self, id: StepId) {
        const MOST: usize = 12;
        let st = self.s.step(id);
        let (_, content) = self.written(id);
        let r = self.step_ref(st);
        if content.trim().is_empty() || self.step_open(id, &r) {
            return;
        }
        let lines: Vec<&str> = content.trim().split('\n').collect();
        let mut head: Vec<&str> = lines[..lines.len().min(MOST)].to_vec();
        if head.join("\n").matches("```").count() % 2 == 1 {
            head.push("```");
        }
        self.markdown(&head.join("\n"), GUTTER + 2, C_SUB, false);
        let n = lines.len() - lines.len().min(MOST);
        if n > 0 {
            let l = self
                .sp(GUTTER + 1)
                .and(faint(&format!("… {}", plural(n, "more line"))));
            self.add("", Color::Default, l, Txt::new());
        }
        self.gap();
    }

    fn artifact(&self, id: StepId) -> bool {
        let st = self.s.step(id);
        !st.images.is_empty()
            || st.kind == Kind::Read && thumbable(&self.p.abs(&self.info(id).call.input.path))
            || st.tool.ends_with("__show")
    }

    /// A run of steps in a turn gone past, as one row (history_settled.go:202).
    fn settled_run(&mut self, r: &str, run: &[StepId]) {
        self.tool += 1;
        if self.o.open.get(r).copied().unwrap_or(false) {
            let r = r.to_string();
            self.railed(GUTTER - 2, true, |d| {
                let l = d
                    .sp(GUTTER - 1)
                    .and(faint(&format!("▾ hide {}", plural(run.len(), "step"))));
                d.add(&r, Color::Default, l, Txt::new());
                for &id in run {
                    d.step(id, 1);
                }
            });
            self.tool -= 1;
            return;
        }
        let mut files = HashSet::new();
        let (mut add, mut del, mut failed) = (0, 0, 0);
        for &id in run {
            let st = self.s.step(id);
            if st.status == Status::Failed || self.tests_failed(id) {
                failed += 1;
            }
            if st.status != Status::Ok || !matches!(st.kind, Kind::Edit | Kind::Write) {
                continue;
            }
            let i = self.info(id);
            files.insert(i.call.input.path.clone());
            if i.out.created {
                add += count_lines(&i.call.input.content);
            } else {
                for p in &i.out.patches {
                    for l in &p.lines {
                        if l.starts_with('+') {
                            add += 1;
                        } else if l.starts_with('-') {
                            del += 1;
                        }
                    }
                }
            }
        }
        let mut names = Txt::new();
        for (i, g) in self.run_groups(run).into_iter().enumerate() {
            if i > 0 {
                names.push(faint(", "));
            }
            names.push(if g.1 { paint(C_RED, &g.0) } else { faint(&g.0) });
        }
        let mark = if failed > 0 {
            paint(C_RED, "✗")
        } else {
            dim("✓")
        };
        let mut left = self.sp(GUTTER - 1).and(mark).and_raw(" ").and(names);
        if !files.is_empty() {
            left.push_str("  ", Style::default());
            left.push(paint(C_GREEN, &format!("+{add}")));
            if del > 0 {
                left.push(paint(C_RED, &format!(" −{del}")));
            }
            left.push(faint(&format!(" in {}", plural(files.len(), "file"))));
        }
        left.push(faint(&format!(" · {}", plural(run.len(), "step"))));
        if failed > 0 {
            left.push(faint(" · "));
            left.push(paint(C_RED, &format!("{failed} failed")));
        }
        self.worked = true;
        self.add(r, Color::Default, left, Txt::new());
        let mut cs = Vec::new();
        for &id in run {
            for c in self.step_cards(id).iter() {
                if !self.superseded(id, c.kind) {
                    cs.push(c.clone());
                }
            }
        }
        for c in super::cards::join_cards(cs) {
            self.card_of(&c, GUTTER + 2);
        }
        self.tool -= 1;
    }

    /// A tests or build card a later run in the turn tells again: looking
    /// back, only how the last one came out matters
    /// (history_settled.go:249).
    fn superseded(&self, id: StepId, kind: &str) -> bool {
        if kind != "tests" && kind != "build" {
            return false;
        }
        let mut after = false;
        for it in &self.t.items {
            let Item::Step(x) = *it else { continue };
            if x == id {
                after = true;
                continue;
            }
            if !after || self.s.step(x).kind != Kind::Shell {
                continue;
            }
            if super::cards::reruns(kind, &self.info(x).call.input.command) {
                return true;
            }
        }
        false
    }

    /// items[lo..hi] of an open turn: steps folded into runs as the depth
    /// has it (render.go:803).
    fn draw_items(&mut self, lo: usize, hi: usize, keep: usize) {
        let items = &self.t.items;
        let prose = !self.o.verbose && self.o.depth == Depth::Prose;
        let runs = !self.o.verbose && self.o.depth == Depth::Runs;
        let step_of = |i: usize| match items[i] {
            Item::Step(id) => Some(id),
            _ => None,
        };
        let mut i = lo;
        while i < hi {
            self.bangs_upto(i);
            if let Some(id) = step_of(i)
                && shown(self.s.step(id))
            {
                self.memoized(i, i + 1, |d| d.item(i));
                i += 1;
                continue;
            }
            if prose && step_of(i).is_some() {
                let mut j = i;
                let mut failed = 0;
                while j < hi
                    && let Some(id) = step_of(j)
                    && !shown(self.s.step(id))
                {
                    if self.s.step(id).status == Status::Failed {
                        failed += 1;
                    }
                    j += 1;
                }
                if failed > 0 {
                    let r = format!("{}:run:{i}", self.r);
                    let n = j - i;
                    self.work(|d| {
                        let l = d.sp(GUTTER - 1).and(paint(
                            C_RED,
                            &format!("✗ {failed} of {} failed", plural(n, "step")),
                        ));
                        d.add(&r, Color::Default, l, Txt::new());
                    });
                }
                i = j;
                continue;
            }
            // Results its agents handed back don't part a run of steps:
            // they're one line under it (Rust-only).
            let result = |i: usize| !prose && agent_result(&items[i]);
            if !self.o.verbose && (result(i) || step_of(i).is_some() && i < keep) {
                let mut j = i;
                while j < hi {
                    if result(j) {
                        j += 1;
                        continue;
                    }
                    let Some(id) = step_of(j).filter(|_| j < keep) else {
                        break;
                    };
                    let st = self.s.step(id);
                    if shown(st) {
                        break;
                    }
                    if !((runs || self.foldable(id) && Some(id) != self.latest)
                        && !self.tests_failed(id)
                        && st.status != Status::Failed)
                    {
                        break;
                    }
                    j += 1;
                }
                let ids: Vec<StepId> = (i..j).filter_map(step_of).collect();
                let got: Vec<usize> = (i..j).filter(|&k| result(k)).collect();
                if ids.len() >= 2 || !got.is_empty() || runs && j > i {
                    let r = format!("{}:run:{i}", self.r);
                    self.memoized(i, j, |d| {
                        if ids.is_empty() {
                        } else if ids.len() == 1 && !runs {
                            d.step(ids[0], 0);
                        } else if !d.o.open.get(&r).copied().unwrap_or(false) {
                            d.run(&r, &ids);
                            // What the run did that you'd want to see
                            // stays out, what's about one change as one
                            // card.
                            d.run_cards(&ids, GUTTER + 2);
                        } else {
                            d.railed(GUTTER - 2, true, |d| {
                                d.work(|d| {
                                    let l = d.sp(GUTTER - 1).and(faint(&format!(
                                        "▾ hide {}",
                                        plural(ids.len(), "step")
                                    )));
                                    d.add(&r, Color::Default, l, Txt::new());
                                });
                                for &id in &ids {
                                    d.step(id, 1);
                                }
                            });
                        }
                        d.results(&got);
                    });
                    i = j;
                    continue;
                }
            }
            self.memoized(i, i + 1, |d| d.item(i));
            i += 1;
        }
        if hi == items.len() {
            self.bangs_upto(usize::MAX);
        }
    }

    /// One thing in an open turn.
    fn item(&mut self, i: usize) {
        match &self.t.items[i] {
            Item::Text { text, answer } => {
                (self.text_item, self.shell_k) = (Some(i), 0);
                if *answer {
                    self.answer_item(text);
                } else {
                    self.gap();
                    self.prose(text, 2, C_SUB);
                    self.gap();
                }
                self.text_item = None;
            }
            Item::Thinking(text) => {
                if self.o.verbose {
                    let l = self.sp(GUTTER - 1).and(dim("✻ thought"));
                    self.add("", Color::Default, l, Txt::new());
                    if !text.trim().is_empty() {
                        self.prose(text, GUTTER + 2, C_DIM);
                    }
                }
            }
            Item::Compact { compact, summary } => {
                let label = paint(C_BLUE, "◇ context compacted");
                let mut facts = Vec::new();
                if !compact.trigger.is_empty() {
                    facts.push(compact.trigger.to_string());
                }
                if compact.before > 0 && compact.after > 0 {
                    facts.push(format!(
                        "{} → {} tokens",
                        tokens(compact.before),
                        tokens(compact.after)
                    ));
                } else if compact.before > 0 {
                    facts.push(format!("from {} tokens", tokens(compact.before)));
                }
                if !summary.is_empty() && !self.o.verbose {
                    facts.push("ctrl+o shows the summary".into());
                }
                let mut left = self.spine().and_raw("   ").and(faint("── ")).and(label);
                if !facts.is_empty() {
                    left.push(dim(&format!("  {}", facts.join(" · "))));
                }
                let fill = self.cw as isize - left.width() as isize - 2;
                left.push_str(" ", Style::default());
                left.push(faint(&"─".repeat(fill.max(0) as usize)));
                self.add("", Color::Default, left, Txt::new());
                if let Some(n) = &compact.next_prompt {
                    let mut details = format!("next prompt {}", tokens(n.prompt));
                    if let (Some(read), Some(fresh)) = (n.cached, n.uncached()) {
                        details.push_str(&format!(
                            " · {} cached · {} uncached",
                            tokens(read),
                            tokens(fresh)
                        ));
                    }
                    if let Some(ms) = n.first_delta_ms {
                        details.push_str(&format!(" · first output {}", dur(ms as i64)));
                    }
                    let color = if n.repeated {
                        details
                            .push_str(" · repeated compaction · prompt still ≥90% of prior size");
                        C_YELLOW
                    } else {
                        C_DIM
                    };
                    self.prose(&details, 6, color);
                }
                if self.o.verbose && !summary.is_empty() {
                    self.prose(summary, 6, C_DIM);
                }
            }
            Item::Notice { text, level } => {
                let (col, mark) = match &**level {
                    "warning" => (C_YELLOW, "●"),
                    "error" => (C_RED, "●"),
                    "ok" => (C_GREEN, "✓"),
                    _ => (C_DIM, "·"),
                };
                let w = (self.cw as isize - 10).max(0) as usize;
                for (k, r) in wrap(&Txt::raw(&one_line(text)), w.min(self.o.prose_cap()))
                    .into_iter()
                    .enumerate()
                {
                    let lead = if k > 0 {
                        Txt::raw("  ")
                    } else {
                        paint(col, mark).and_raw(" ")
                    };
                    let l = self.spine().and_raw("   ").and(lead).and(r.over(col));
                    self.add("", Color::Default, l, Txt::new());
                    if k > 0 {
                        self.wrapped();
                    }
                }
            }
            Item::Interject(x) => {
                self.gap();
                self.while_ = true;
                let r = format!("{}:u:{i}", self.r);
                let names = image_names(&x.images);
                let pics = sent_images(&x.pictures, &x.images);
                self.user_box(&r, x.text.trim(), &names, &pics, false);
                self.while_ = false;
            }
            Item::Step(id) => self.step(*id, 0),
            Item::Exchange(x) => {
                // rush's news of pull requests, two or more in a row: one
                // card, drawn at the first (Rust-only).
                let items = &self.t.items;
                if agent_result(&items[i]) {
                    if i > 0 && agent_result(&items[i - 1]) {
                        return; // the run's line, drawn at its first, has it
                    }
                    let run: Vec<&Exchange> = items[i..]
                        .iter()
                        .map_while(|it| match it {
                            Item::Exchange(y) if agent_result(it) => Some(&y.exchange),
                            _ => None,
                        })
                        .collect();
                    if run.len() < 2 {
                        return self.exchange(&x.exchange);
                    }
                    return self.results_run(i, &run);
                }
                if !pr_news(&items[i]) {
                    return self.exchange(&x.exchange);
                }
                if i > 0 && pr_news(&items[i - 1]) {
                    return; // the run's card, drawn at its first, has it
                }
                let run: Vec<&Exchange> = items[i..]
                    .iter()
                    .map_while(|it| match it {
                        Item::Exchange(y) if pr_news(it) => Some(&y.exchange),
                        _ => None,
                    })
                    .collect();
                if run.len() < 2 {
                    return self.exchange(&x.exchange);
                }
                self.news_run(i, &run);
            }
        }
    }

    /// Results its agents handed back, two or more in a row, as one line:
    /// how many, and whose; opened, each its own row again (Rust-only).
    fn results_run(&mut self, i: usize, run: &[&Exchange]) {
        let r = format!("{}:results:{i}", self.r);
        let picked = self.o.selected == r;
        let mut names: Vec<&str> = Vec::new();
        let mut from: Vec<&str> = Vec::new();
        for e in run {
            let name = first_non_empty(&[&e.sender.name, &e.sender.kind, "agent"]);
            let id = first_non_empty(&[&e.sender.session_id, name]);
            if !from.contains(&id) {
                from.push(id);
                names.push(name);
            }
        }
        let whose = if from.len() == 1 {
            one_line(names[0])
        } else {
            format!("{} agents", from.len())
        };
        let open = self.o.open.get(&r).copied().unwrap_or(self.o.verbose);
        let hint = match (picked, open) {
            (true, true) => key_hint("space", "folds"),
            (true, false) => key_hint("space", "shows each"),
            (false, true) => faint("▾"),
            (false, false) => faint("▸"),
        };
        let head = self
            .sp(GUTTER)
            .and(paint(C_BLUE, "← "))
            .and(paint(C_TEXT, &format!("{} results", run.len())))
            .and(dim(&format!(" from {whose}")));
        let mut line = head;
        // Whose they were, as far as there's room.
        let room = self.cw.saturating_sub(line.width() + hint.width() + 3);
        if !open && from.len() > 1 && room > 12 {
            let all: Vec<String> = names.iter().map(|n| one_line(n)).collect();
            line = line.and(faint(&format!("  {}", all.join(", "))).truncate(room, &faint("…")));
        }
        self.add(&r, Color::Default, line, hint);
        if open {
            for e in run {
                self.exchange(e);
            }
        }
    }

    /// A run of rush's news of pull requests as one card: a row a pull
    /// request, how it stands now and, quieter, how it stood before;
    /// opened, each message as its own card (Rust-only).
    fn news_run(&mut self, i: usize, run: &[&Exchange]) {
        let r = format!("{}:news:{i}", self.r);
        if self.o.open.get(&r).copied().unwrap_or(self.o.verbose) {
            for e in run {
                self.exchange(e);
            }
            let picked = self.o.selected == r;
            let l = self.sp(GUTTER).and(if picked {
                key_hint("space", "folds")
            } else {
                faint(&format!("▴ {} messages", run.len()))
            });
            self.add(&r, Color::Default, l, Txt::new());
            self.gap();
            return;
        }
        let rows = news_rows(run);
        let room = (self.cw.min(CAP_ROW) as isize - GUTTER as isize - 4).clamp(20, 96) as usize;
        let name_w = rows.iter().map(|r| width_of(&r.0)).max().unwrap_or(0);
        let lines: Vec<Txt> = rows
            .iter()
            .map(|(pr, now, before)| {
                let pad = " ".repeat(name_w - width_of(pr));
                let mut l = paint(C_WHITE, pr)
                    .and_raw(&format!("{pad}  "))
                    .and(now.clone());
                if !before.is_empty() {
                    l.push(faint(&format!("  ({before} before)")));
                }
                l.truncate(room, &Txt::raw("…"))
            })
            .collect();
        let mut sender = run[run.len() - 1].sender.clone();
        if rows.len() > 1 {
            sender.name = format!("rush · {} pull requests", rows.len());
        }
        let shown = Exchange {
            sender,
            ..run[run.len() - 1].clone()
        };
        let picked = self.o.selected == r;
        let frame = if picked { C_ORANGE } else { C_FAINT };
        let mut foot = dim(&format!("{} messages", run.len()));
        if picked {
            foot = foot.and(dim(" · ")).and(key_hint("space", "shows each"));
        }
        self.gap();
        let who = exchange_who(&shown, room - 4);
        self.frame_box(&r, GUTTER, who, Txt::new(), lines, foot, room, frame, true);
        self.gap();
    }

    /// A message between agents as a card: who sent it to whom on its top
    /// edge, the start of what it said inside (all of it, opened), and what
    /// it was on the bottom edge (exchange.go:74).
    fn exchange(&mut self, e: &Exchange) {
        let peer = if e.direction == "sent" {
            &e.receiver
        } else {
            &e.sender
        };
        let noun = match e.phase.as_str() {
            "request" => "delegated task",
            "result" => "result",
            _ => "message",
        };
        let r = format!("exchange:{}:{}:{}", e.direction, e.id, peer.session_id);
        let open = self.o.open.get(&r).copied().unwrap_or(self.o.verbose);
        let room = (self.cw.min(CAP_ROW) as isize - GUTTER as isize - 4).clamp(20, 96) as usize;
        // Keep the peer and a preview inline. The same reference still
        // opens the full card, copies it and jumps to the other session.
        let inline = e.images.is_empty() && pr_news_parts(&e.text).is_none();
        if !open && inline {
            let direction = if e.direction == "sent" {
                "→ "
            } else {
                "← "
            };
            let name = first_non_empty(&[&peer.name, &peer.kind, "agent"]);
            let who = paint(C_TEXT, &one_line(name)).truncate(room / 3, &faint("…"));
            let head = self
                .sp(GUTTER)
                .and(paint(C_BLUE, direction))
                .and(who)
                .and(dim(&format!("  {noun}  ")));
            let hint = if self.o.selected == r {
                key_hint("space", "expands")
            } else {
                faint("▸")
            };
            let room = self.cw.saturating_sub(head.width() + hint.width() + 3);
            let body = exchange_body(e, &e.text);
            let first = body.trim().lines().next().unwrap_or_default();
            let preview = self
                .message_markdown(first, room.max(20) + 8)
                .into_iter()
                .find(|line| line.width() > 0)
                .unwrap_or_else(|| sub(first));
            self.add(
                &r,
                Color::Default,
                head.and(preview.truncate(room, &faint("…"))),
                hint,
            );
            return;
        }
        let all = self.message_markdown(&exchange_body(e, &e.text), room);
        let mut more = false;
        let mut rows = if open {
            all.clone()
        } else {
            // Folded, its start and its end as they read opened, blank
            // lines dropped, and how much of it lies between
            // (exchange.go:103).
            let mut rows: Vec<Txt> = all
                .iter()
                .filter(|r| !r.plain().trim().is_empty())
                .cloned()
                .collect();
            let n = rows.len();
            if n > EXCHANGE_FOLD + 1 {
                let tail = rows.split_off(n - EXCHANGE_TAIL);
                rows.truncate(EXCHANGE_FOLD - EXCHANGE_TAIL);
                let first = tail[0].plain();
                let indent = first.len() - first.trim_start_matches(' ').len();
                rows.push(
                    blanks(indent).and(dim(&format!("… {} of {n} lines", n - EXCHANGE_FOLD))),
                );
                rows.extend(tail);
                more = true;
            }
            rows
        };
        for p in &e.images {
            rows.push(dim(&format!("attachment · {p}")));
        }
        // Picked, its frame lights and its key shows; otherwise it only
        // says there is more.
        let picked = self.o.selected == r;
        let frame = if picked { C_ORANGE } else { C_FAINT };
        let mut foot = dim(noun);
        if more && picked {
            foot = foot.and(dim(" · ")).and(key_hint("space", "expands"));
        } else if more {
            foot = foot.and(dim(" · more"));
        } else if open && picked && (inline || all.len() > EXCHANGE_FOLD) {
            foot = foot.and(dim(" · ")).and(key_hint("space", "folds"));
        }
        self.gap();
        let who = exchange_who(e, room - 4);
        self.frame_box(&r, GUTTER, who, Txt::new(), rows, foot, room, frame, true);
        self.gap();
    }

    /// The agent's narration: the work axis, secondary colour.
    fn prose(&mut self, s: &str, indent: usize, c: Style) {
        self.markdown(s.trim(), indent, c, false);
    }

    /// The turn's final words: full text colour, light markdown.
    pub(crate) fn answer(&mut self, s: &str) {
        self.gap();
        self.markdown(s.trim_end_matches([' ', '\t', '\n']), 2, C_TEXT, true);
    }

    // ---- what you said ----

    /// What you said: your edge, who said it and when, the words a column
    /// in, attachments as chips (userbox.go:70).
    fn user_box(&mut self, r: &str, ask: &str, imgs: &[String], pics: &[String], multi: bool) {
        if !multi && let Some(parts) = queued_messages(ask) {
            for (i, part) in parts.iter().enumerate() {
                if i > 0 {
                    // Each its own message, a row of the box between them.
                    self.add(r, Color::Default, paint(C_BLUE, "▍"), Txt::new());
                }
                self.user_box(r, part, &[], &[], false);
                self.named = true; // one "you" for the lot
            }
            if (!imgs.is_empty() || !pics.is_empty())
                && !numbered_images_cover(ask, imgs.len().max(pics.len()))
            {
                self.user_box(r, "", imgs, pics, false);
            }
            self.named = false;
            return;
        }
        let inner = 10.max(self.cw.saturating_sub(4));
        let mut chips: Vec<Chip> = Vec::new();
        let mut rows: Vec<Txt> = Vec::new();
        let mut picked = false;
        if multi {
            rows.push(paint(C_WHITE.bold(), "$ ").and(dim("shell command")));
        } else if let Some(r) = self.answered_rows(ask, inner) {
            rows = r;
            picked = true; // the card's answer: a list of what you chose (userbox.go:98)
        } else {
            for (text, paste) in paste_parts(ask) {
                if paste {
                    rows.extend(paste_rows(r, &text, inner));
                    continue;
                }
                let mut rest = String::new();
                let mut last = 0;
                let marked = text.contains('[');
                for m in ATTACH.find_iter(if marked { &text } else { "" }) {
                    rest.push_str(&text[last..m.start()]);
                    chips.push(chip_of(m.as_str()));
                    last = m.end();
                }
                rest.push_str(&text[last..]);
                rows.extend(ask_rows(&rest, inner, |s| {
                    message_links(styled_ask(s, C_WHITE), r)
                }));
            }
        }
        for (i, name) in imgs.iter().enumerate() {
            chips.push(Chip {
                shown: format!("▣ {name}"),
                href: format!("/image/{}", i + 1),
            });
        }
        // Its images as thumbnails in place of their chips, once made
        // (userbox.go:116).
        let thumbs = crate::pictures::thumb_rows(r, pics, inner);
        if thumbs.is_some() {
            chips.retain(|c| !c.shown.starts_with("▣ "));
        }
        rows.extend(chip_rows(r, &chips, inner));
        if let Some(t) = thumbs {
            rows.extend(t.into_iter().map(|l| Txt(l.spans)));
        }
        let edge = if !r.is_empty() && r == self.o.selected {
            self.spine()
        } else {
            paint(C_BLUE, "▍")
        };
        if !self.named {
            let mut who = paint(
                C_BLUE.bold(),
                if self.while_ {
                    "You, while it worked"
                } else {
                    "You"
                },
            );
            if self.t.start != 0 && !self.while_ {
                who.push(dim(&format!(
                    "  {}",
                    clock(self.t.start, self.o.offset(self.t.start))
                )));
            }
            if picked {
                who.push(dim("  · your decisions"));
            }
            let l = edge.clone().and_raw(" ").and(who);
            self.add(r, Color::Default, l, Txt::new());
        }
        for (i, row) in rows.into_iter().enumerate() {
            let l = edge.clone().and_raw(" ").and(row);
            self.add(r, Color::Default, l, Txt::new());
            if i > 0 {
                self.wrapped();
            }
        }
    }

    /// One of rush's own lines at a turn's head, as other_ask draws one.
    fn rush_line(&mut self, said: &str) {
        let r = self.r.clone();
        let l = self
            .sp(GUTTER - 1)
            .and(dim("↻ rush"))
            .and_raw("  ")
            .and(paint(C_ORANGE, said));
        self.add(&r, Color::Default, l, Txt::new());
    }

    /// A successor's first turn: the baton it started on, under the line
    /// saying whom it took over from, folded to a line until opened
    /// (verbose shows it whole). Drawn as Markdown, as it was written.
    fn baton_under(&mut self) {
        let Some(took) = crate::emeritus::took_over(&self.t.prompt) else {
            return;
        };
        if took.baton.is_empty() {
            return;
        }
        let r = format!("{}:baton", self.r);
        let n = took.baton.matches('\n').count() + 1;
        let open = self.o.verbose || self.o.open.get(&r).copied().unwrap_or(false);
        let lead = self.sp(GUTTER + 1);
        if !open {
            let l = lead
                .and(dim(&format!("its baton · {} ", plural(n, "line"))))
                .and(faint("▸ show"));
            self.add(&r, Color::Default, l, Txt::new());
            return;
        }
        let l = lead.and(dim("its baton ")).and(faint("▾ hide"));
        self.add(&r, Color::Default, l, Txt::new());
        self.prose(&took.baton, GUTTER + 1, C_SUB);
    }

    /// A turn you didn't start, as a quiet line of its own (userbox.go:224).
    fn other_ask(&mut self, ask: &str, noun: &str, how: Txt, wake: bool) {
        let t = self.t;
        let mut style: fn(&str) -> Txt = sub;
        let mut label = dim(&format!("◌ {}", t.from));
        if t.from.is_empty() && t.prompt.trim().is_empty() {
            label = dim("◌");
        }
        let mut ask = ask.to_string();
        let mut how = how;
        if wake {
            // ⇉ what it was, then how it came out and how long it ran,
            // as a task's row says it (Rust-only).
            style = text;
            label = paint(C_SUB, noun);
            ask = woke_name(&ask);
            let ran = self
                .s
                .jobs()
                .iter()
                .find(|j| !t.woke_call.is_empty() && j.tool_use_id == t.woke_call)
                .filter(|j| j.start != 0 && j.end > j.start)
                .map(|j| dur(j.end - j.start));
            if let Some(d) = ran {
                how = if how.width() == 0 {
                    dim(&d)
                } else {
                    how.and(dim(&format!(" · {d}")))
                };
            }
            if how.width() > 0 {
                how = Txt::raw("  ").and(how);
            }
        }
        let said = rush_ask(t);
        if !said.is_empty() {
            style = |s| paint(C_ORANGE, s);
            label = dim("↻ rush");
            ask = said;
        }
        let lw = label.width();
        let w = 10
            .max((self.cw as isize - GUTTER as isize - lw as isize - 3).max(0) as usize)
            .max(10);
        let w = w.min(self.o.prose_cap()).max(10);
        let mut rows = ask_rows(&ask, w, style);
        if t.prompt.trim().is_empty() && t.from.is_empty() {
            rows = vec![dim(unasked(t))];
        }
        if wake && let Some(last) = rows.last_mut() {
            last.push(how);
        }
        // A background task's notice links back to the call that started
        // the task: enter or a click on it goes to that step (Rust-only).
        let linked = !t.woke_call.is_empty() && self.s.made_call(&t.woke_call);
        let right = if linked && wake {
            faint("↑ its step")
        } else {
            Txt::new()
        };
        if linked
            && !wake
            && let Some(last) = rows.last_mut()
        {
            last.push(faint("  ↑ its step"));
        }
        let r = if linked {
            woke_ref(&self.r)
        } else {
            self.r.clone()
        };
        for (i, row) in rows.into_iter().enumerate() {
            if i == 0 {
                let l = self
                    .sp(GUTTER - 1)
                    .and(label.clone())
                    .and_raw(if wake { " " } else { "  " })
                    .and(row);
                self.add(&r, Color::Default, l, right.clone());
            } else {
                let l = self.sp(GUTTER - 1 + lw + 2).and(row);
                self.add(&r, Color::Default, l, Txt::new());
                self.wrapped();
            }
        }
    }

    // ---- live ----

    /// The live line as the pane docks it under the conversation: a row
    /// of room either side, not the turn's rail (Session.Activity strips
    /// its leading rail rows, activity.go:24; rushPane wraps it in empty
    /// rows, rushmode.go:2339-2346), so a card or the box's room under it
    /// never runs flush against it.
    fn docked_live_line(&mut self) {
        let spine = self.spine_text().to_string();
        while self.lines.len() > 1 {
            let l = self.lines.last().unwrap();
            if l.r#ref.is_empty() && trimmed_is(&l.line, &spine) {
                self.lines.pop();
            } else {
                break;
            }
        }
        self.add("", Color::Default, Txt::new(), Txt::new());
        let at = self.lines.len();
        self.live_line();
        while at < self.lines.len()
            && self.lines[at].r#ref.is_empty()
            && trimmed_is(&self.lines[at].line, &spine)
        {
            self.lines.remove(at);
        }
        self.add("", Color::Default, Txt::new(), Txt::new());
    }

    /// What the agent is doing right now, at the end of a running turn
    /// (render.go:1131). Not Go's words: Go picked one of a dozen phrases
    /// for each state ("warming up", "switching it off and on again"),
    /// which said nothing of the state. Here each state has one plain
    /// word: starting (nothing from the turn yet), thinking, writing,
    /// reading the results (a step came back), working. A turn that has
    /// produced nothing while a step of an earlier turn still runs is
    /// waiting on that step, and says how long your message has waited;
    /// a command or job running beside a turn at work is named after the
    /// turn's facts. Rust-only.
    fn live_line(&mut self) {
        let t = self.t;
        if let Some(c) = self.s.compacting() {
            self.compacting_line(c);
            return;
        }
        let quiet_turn = !t
            .items
            .iter()
            .any(|i| matches!(i, Item::Text { .. } | Item::Thinking(_) | Item::Step(_)));
        let (mut verb, mut since, mut waiting) = (
            if quiet_turn { "starting" } else { "working" }.to_string(),
            t.start,
            false,
        );
        let mut tool_active = false;
        if let Some(last) = t.items.last() {
            let n = t.items.len() - 1;
            match last {
                Item::Thinking(_) if t.thinking != 0 => {
                    verb = "thinking".into();
                    since = t.thinking;
                }
                Item::Text { .. }
                    if self.s.streaming().is_some_and(|(ti, ii)| {
                        ti as usize + 1 == t.n as usize && ii as usize == n
                    }) =>
                {
                    verb = "writing".into();
                }
                Item::Step(id) => {
                    let st = self.s.step(*id);
                    let docked = self.o.dock_activity;
                    if st.status == Status::Running || docked && st.status == Status::Waiting {
                        if !docked {
                            return; // the step's own row is spinning
                        }
                        // Docked under the conversation, the step's row may
                        // be folded or scrolled away: name it, and the
                        // turn's time beside it (render.go:1158).
                        tool_active = true;
                        verb = if st.status == Status::Waiting {
                            "waiting for approval".into()
                        } else {
                            self.running_words(st)
                        };
                        since = st.start;
                    } else if st.end != 0 {
                        verb = "reading the results".into();
                        since = st.end;
                        waiting = true;
                    }
                }
                _ => {}
            }
        }
        // Nothing from this turn yet, and a step of an earlier turn still
        // runs: the agent is in that, not starting on this.
        // One in the background needn't hold the agent: the turn is said
        // to wait on it only once it has stayed quiet a while; until then
        // it's named after the facts, as beside a turn at work.
        let held = if quiet_turn {
            self.earlier_running()
                .filter(|h| !h.3 || self.o.now - t.start >= HELD_AFTER)
        } else {
            None
        };
        let pad = self.spine().and_raw("   ");
        self.air();
        let mut facts = Vec::new();
        let mut head = match &held {
            Some((what, start, _, _)) => {
                tool_active = true;
                let mut head = paint(
                    C_ORANGE.bold(),
                    &format!("{} waiting on {what}", spin(self.o.tick)),
                );
                if *start != 0 {
                    head.push(faint(" · "));
                    head.push(paint(C_ORANGE, &self.since(*start)));
                }
                if t.start != 0 {
                    let whose = if t.from.is_empty() && t.cause.is_empty() {
                        "your message"
                    } else {
                        "this turn"
                    };
                    facts.push(format!("{whose} has waited {}", self.since(t.start)));
                }
                head
            }
            None => {
                let took = (since != 0).then(|| self.since(since));
                if t.start != 0 && since != t.start {
                    facts.push(format!("turn {}", self.since(t.start)));
                }
                live_head_txt(self.o.tick, &verb, took.as_deref())
            }
        };
        if t.streamed > 0 {
            facts.push(format!("↓ {} tokens", tokens((t.streamed / 4) as i64)));
        }
        if waiting {
            if self.s.context > 0 {
                facts.push(format!("~{} tokens in", tokens(self.s.context)));
            }
            if self.cache_cold(since) {
                facts.push("cache expired, read uncached".into());
            }
        }
        // What runs beside the turn: a command sent to the background, a
        // job, by an earlier turn or this one.
        let held = held.map(|h| h.2).unwrap_or_default();
        if let Some(b) = self.beside(&held) {
            facts.push(b);
        }
        if !facts.is_empty() {
            head.push_str("  ", Style::default());
            head.push(dim(&facts.join(" · ")));
        }
        self.add("", Color::Default, pad.clone().and(head), Txt::new());
        let heard = t.heard.max(t.start);
        let quiet = self.o.now - heard;
        if let Some(r) = &t.retry {
            // A request failed and is tried again: the model hasn't
            // stalled, its API has (render.go:1202).
            let l = pad.and_raw("  ").and(paint(
                C_YELLOW,
                &format!("↻ {}", retry_words(r, self.o.now - t.retry_at)),
            ));
            self.add("", Color::Default, l, Txt::new());
        } else if !tool_active && t.start != 0 && quiet >= STALL_AFTER {
            let mut words = format!("⚠ stalled · nothing from the model for {}", dur(quiet));
            if !self.o.stall_action.is_empty() {
                words.push_str(" · ");
                words.push_str(&self.o.stall_action);
            }
            let l = pad.and_raw("  ").and(paint(C_YELLOW, &words));
            self.add("", Color::Default, l, Txt::new());
        }
    }

    /// What an earlier turn started that still runs: a step still running
    /// there (a command before any other tool, the one started last),
    /// else a task of the session's, one that holds its turn before one
    /// in the background, the one running longest. What it is in a few
    /// words, when it started, its call's or its task's id, and whether
    /// it runs in the background. Asked only of a turn with no step of its
    /// own, so whatever runs is from before it.
    fn earlier_running(&self) -> Option<(String, Ms, String, bool)> {
        let (s, t) = (self.s, self.t);
        let mut found: Option<&Step> = None;
        for turn in s.turns.iter().filter(|x| x.n < t.n) {
            for &id in &turn.steps {
                let st = s.step(id);
                if st.status != Status::Running {
                    continue;
                }
                let better = found.is_none_or(|f| {
                    (st.kind == Kind::Shell, st.start) >= (f.kind == Kind::Shell, f.start)
                });
                if better {
                    found = Some(st);
                }
            }
        }
        if let Some(st) = found {
            let what = if st.kind == Kind::Shell {
                command_words(&st.call().input.command, 32)
            } else {
                let w = self.running_words(st);
                let w = w.strip_prefix("running ").unwrap_or(&w);
                w.strip_prefix("waiting on ").unwrap_or(w).to_string()
            };
            return Some((what, st.start, st.id.to_string(), false));
        }
        let j = s
            .jobs()
            .iter()
            .filter(|j| j.running() && j.parent.is_empty())
            .min_by_key(|j| (j.background, j.start))?;
        let what = self.job_words(j, 32);
        (!what.is_empty()).then(|| (what, j.start, j.id.clone(), j.background))
    }

    /// A task in passing: what the agent said it's for, else its command's
    /// first words. Go's took the command always, which for a script is
    /// whatever its first line happens to be.
    fn job_words(&self, j: &crate::model::Job, w: usize) -> String {
        let said = one_line(self.s.job_description(j));
        if !said.is_empty() {
            return truncate_cells(&said, w);
        }
        let cmd = self.s.job_command(j);
        command_words(if cmd.is_empty() { &j.label } else { &cmd }, w)
    }

    /// The command or job of this session that runs beside the turn, the
    /// one running longest, and how many more do: "cargo test still
    /// running 2m 25s". Not one whose call still runs in this turn (its
    /// row says so) nor held, the call or task the turn waits on.
    fn beside(&mut self, held: &str) -> Option<String> {
        let (s, t) = (self.s, self.t);
        let mut jobs: Vec<&crate::model::Job> = s
            .jobs()
            .iter()
            .filter(|j| j.running() && j.parent.is_empty())
            .filter(|j| held.is_empty() || j.tool_use_id != held && j.id != held)
            .filter(|j| {
                s.step_by_call(&j.tool_use_id)
                    .is_none_or(|id| s.step(id).status != Status::Running || !t.steps.contains(&id))
            })
            .collect();
        jobs.sort_by_key(|j| j.start);
        let j = jobs.first()?;
        let name = self.job_words(j, 28);
        if name.is_empty() {
            return None;
        }
        let mut out = format!("{name} still running");
        if j.start != 0 {
            out.push(' ');
            out.push_str(&self.since(j.start));
        }
        if jobs.len() > 1 {
            out.push_str(&format!(" and {} more", jobs.len() - 1));
        }
        Some(out)
    }

    /// A turn the conversation holds open that its host or row says is
    /// over (Turn::left_open): it isn't working and hasn't stalled, so no
    /// live line. A compaction under way still draws its own.
    fn left_open(&self) -> bool {
        self.s.compacting().is_none() && self.t.left_open(self.o.now, self.o.between_turns)
    }

    /// Whether the prompt cache had gone by at: an hour past the main
    /// agent's last request (overview.go:91).
    fn cache_cold(&self, _at: Ms) -> bool {
        let at = self
            .s
            .requests
            .iter()
            .rev()
            .find(|r| r.run.is_empty())
            .map_or(0, |r| r.at + 3_600_000);
        at != 0 && self.o.now > at
    }

    fn compacting_line(&mut self, since: Ms) {
        let pad = self.spine().and_raw("   ");
        self.air();
        let s = self.since(since);
        let l = pad
            .clone()
            .and(paint(
                C_ORANGE.bold(),
                &format!("{} compacting the context…", spin(self.o.tick)),
            ))
            .and_raw("  ")
            .and(paint(C_ORANGE, &s));
        self.add("", Color::Default, l, Txt::new());
        let mut facts = Vec::new();
        let mut frac = -1.0f64;
        if self.s.context > 0 {
            let ctx = self.s.context;
            facts.push(format!("{} tokens to boil down", tokens(ctx)));
            let rate = self.s.compact_rate_ns();
            let (est, basis, over) = if rate > 0 {
                (
                    (rate * ctx / 1_000_000).max(5000),
                    ", as the last one went",
                    "longer than the last one",
                )
            } else {
                (20_000 + (ctx / 4000) * 1000, "", "taking longer than usual")
            };
            let gone = self.o.now - since;
            frac = (gone as f64 / est as f64).min(0.95);
            let left = est - gone;
            if left > 0 {
                facts.push(format!("~{} left{basis}", dur((left + 500) / 1000 * 1000)));
            } else {
                facts.push(over.into());
            }
        }
        self.fast = true;
        let tick = (self.o.now / 100) as usize / 2;
        let l = pad
            .and_raw("  ")
            .and(dots_bar(frac, 16, tick))
            .and_raw("  ")
            .and(dim(&facts.join(" · ")));
        self.add("", Color::Default, l, Txt::new());
    }

    fn err_card(&mut self, err: &str) {
        let room = self.cw.min(CAP_ROW) as isize - GUTTER as isize - 5;
        if room < 24 {
            let l = self.sp(GUTTER - 1).and(paint(C_RED, &format!("✗ {err}")));
            self.add("", Color::Default, l, dim("your next message picks it up"));
            return;
        }
        let room = (room as usize).min(72);
        let (title, todo) = err_advice(err);
        let rows = wrap(&sub(err), room);
        self.gap();
        let head = paint(C_RED, "✗ ").and(paint(C_TEXT.bold(), title));
        self.card(
            "",
            GUTTER,
            head,
            Txt::new(),
            rows,
            dim(todo),
            room,
            C_LOST_Q,
        );
    }

    /// A card as lines under the turn's rule: its head, its rows, its foot,
    /// a rail in colour frame down them (cards.go:1609).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn card(
        &mut self,
        r: &str,
        indent: usize,
        head: Txt,
        head_r: Txt,
        rows: Vec<Txt>,
        foot: Txt,
        inner: usize,
        frame: Style,
    ) {
        let from = self.lines.len();
        let mut body: Vec<Txt> = rows
            .into_iter()
            .map(|r| {
                if r.width() > inner {
                    r.take(inner - 1).and(faint("…"))
                } else {
                    r
                }
            })
            .collect();
        if !foot.is_empty() {
            body.push(foot.over(C_DIM));
        }
        let n = body.len();
        let rail = |i: isize| -> Txt {
            if n == 0 {
                Txt::raw(" ")
            } else if i < 0 {
                paint(frame, "╭")
            } else if i as usize == n - 1 {
                paint(frame, "╰")
            } else {
                paint(frame, "│")
            }
        };
        let l = self.sp(indent - 1).and(rail(-1)).and_raw(" ").and(head);
        self.add(r, Color::Default, l, head_r);
        for (i, b) in body.into_iter().enumerate() {
            let l = self
                .sp(indent - 1)
                .and(rail(i as isize))
                .and_raw(" ")
                .and(b);
            self.add("", Color::Default, l, Txt::new());
        }
        if !r.is_empty() {
            self.own(r, from);
        }
    }

    // ---- steps ----

    /// A run of clean steps as one row (render.go:1403).
    fn run(&mut self, r: &str, ids: &[StepId]) {
        self.tool += 1;
        let (mut first, mut last) = (0, 0);
        for &id in ids {
            let st = self.s.step(id);
            if first == 0 || st.start < first {
                first = st.start;
            }
            if st.end > last {
                last = st.end;
            }
        }
        let names: Vec<String> = self.run_groups(ids).into_iter().map(|g| g.0).collect();
        let left = self
            .sp(GUTTER - 1)
            .and(dim("✓"))
            .and_raw(" ")
            .and(dim(&names.join(", ")))
            .and(faint(&format!(" · {}", plural(ids.len(), "step"))));
        let mut right = Txt::new();
        if first != 0 && last != 0 && last - first >= 100 {
            right = dim(&dur(last - first)).and_raw("  ");
        }
        self.worked = true;
        self.add(r, Color::Default, left, right);
        self.tool -= 1;
    }

    /// A run's kinds of step in the order they came: the first four and
    /// how many more, each with whether one failed.
    fn run_groups(&mut self, ids: &[StepId]) -> Vec<(String, bool)> {
        let mut counts: HashMap<String, usize> = HashMap::new();
        let mut failed: HashMap<String, bool> = HashMap::new();
        let mut order: Vec<String> = Vec::new();
        for &id in ids {
            let g = self.verb(id);
            let st = self.s.step(id);
            let c = counts.entry(g.clone()).or_insert(0);
            if *c == 0 {
                order.push(g.clone());
            }
            *c += 1;
            let bad = st.status == Status::Failed || self.tests_failed(id);
            *failed.entry(g).or_insert(false) |= bad;
        }
        let mut out = Vec::new();
        for (i, g) in order.iter().enumerate() {
            if i == 4 {
                let more = order[4..].iter().any(|h| failed[h]);
                out.push((format!("+{} more", order.len() - 4), more));
                break;
            }
            let mut name = g.clone();
            if let Some(c) = name.chars().next()
                && c.is_uppercase()
            {
                name = c.to_lowercase().collect::<String>() + &name[c.len_utf8()..];
            }
            out.push((group_words(&name, counts[g]), failed[g]));
        }
        out
    }

    /// A step in a word or two, for a folded run (render.go:1340).
    fn verb(&mut self, id: StepId) -> String {
        let st = self.s.step(id);
        match st.kind {
            Kind::Shell => {
                // A chain that committed or pushed is named for that.
                if let Some(c) = self.step_cards(id).first() {
                    return c.verb();
                }
                let cmd = self.info(id).call.input.command.clone();
                let sh = shell_shape(self.p, &cmd);
                match sh.kind {
                    "read" | "search" | "write" => sh.kind.to_string(),
                    "commit" => "git commit".into(),
                    "" => {
                        let ps = phrases(self.p, &cmd);
                        ps.first().map_or("shell".into(), |p| p.verb.clone())
                    }
                    _ => drop_cd(cmd.trim())
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .to_string(),
                }
            }
            Kind::Read => "read".into(),
            Kind::Search | Kind::Glob => "search".into(),
            Kind::Fetch => "fetch".into(),
            Kind::WebSearch => "web search".into(),
            Kind::Subagent => agent_name(st),
            _ if &*st.tool == "Skill" || &*st.tool == "SlashCommand" => {
                let v = input_value(st);
                first_non_empty(&[str_of(&v, "skill"), str_of(&v, "command"), "skill"]).to_string()
            }
            _ => {
                if let Some(rest) = st.tool.strip_prefix("mcp__")
                    && let Some((_, name)) = rest.split_once("__")
                {
                    return name.to_string();
                }
                st.tool.to_string()
            }
        }
    }

    /// Whether the newest step shows opened for being the newest: one
    /// that failed or still runs, an edit (its diff), a picture, or
    /// anything that isn't a look at the disk or the web. A read, a
    /// search, a listing or a command that came back fine stays the one
    /// row the steps above it are, enter opening it. Not Go's, which
    /// opened the newest whatever it was: 47 lines of a file under each
    /// read as it went by.
    fn worth_opening(&self, id: StepId) -> bool {
        let st = self.s.step(id);
        st.status != Status::Ok
            || self.tests_failed(id)
            || !st.images.is_empty()
            || !matches!(
                st.kind,
                Kind::Read
                    | Kind::Search
                    | Kind::Glob
                    | Kind::Fetch
                    | Kind::WebSearch
                    | Kind::Shell
            )
    }

    fn step_open(&self, id: StepId, r: &str) -> bool {
        if let Some(v) = self.o.open.get(r) {
            return *v;
        }
        self.force_open
            || self.o.verbose
            || Some(id) == self.latest && self.step_cards(id).is_empty() && self.worth_opening(id)
            // A chain or script seen running shows where it is, each
            // command's time and the keys, wherever it is in the turn:
            // calls run side by side, or one sent to the background with
            // more steps after it, are newest no longer.
            || !self.s.running_label(id).is_empty()
            // A command printing as it runs shows the last of it.
            || self.live_out_of(id).is_some()
            // So does one whose task runs on in the background.
            || self.bg_out_of(id).is_some_and(|b| b.running)
    }

    fn status_mark(&self, st: &Step) -> Txt {
        // Its shell returned; the agent it ran works on.
        let bg = self.o.bg.get(&*st.id).is_some_and(|b| b.running);
        let status = if (self.run_live(st) || bg) && st.status == Status::Ok {
            Status::Running
        } else {
            st.status
        };
        match status {
            Status::Running => paint(C_ORANGE, spin(self.o.tick + st.id.len())),
            Status::Ok if st.kind == Kind::Shell && self.tests_failed_step(st) => paint(C_RED, "✗"),
            Status::Ok => dim("✓"),
            Status::Failed => paint(C_RED, "✗"),
            Status::Waiting => paint(C_YELLOW, "●"),
            Status::Denied => {
                if classified(st).is_some() {
                    paint(C_YELLOW, "⊘")
                } else {
                    dim("⊘")
                }
            }
            Status::Lost => dim("◌"),
        }
    }

    /// One step: its row, and under it what it did when it's open
    /// (render.go:2215).
    fn step(&mut self, id: StepId, depth: usize) {
        let st = self.s.step(id);
        if hidden(st) {
            return;
        }
        let r = self.step_ref(st);
        let from = self.lines.len();
        // A drawing shown with rush's show tool is part of the reply: drawn
        // in its flow, on the reply's rule, never as a step.
        if shown(st) {
            self.figure(id, &r, GUTTER + depth * 2);
            self.own(&r, from);
            return;
        }
        self.tool += 1;
        // A subagent's row, and its work under it, are the subagent's: an
        // agent a command or a spawn_agent call ran too (render.go:2317).
        let helper = st.kind == Kind::Subagent
            || super::spawn::agent_run(self.o, st).is_some()
            || self.fan(st);
        if helper {
            self.helper += 1;
        }
        let indent = GUTTER + depth * 2;
        self.step_rows(id, &r, indent, depth);
        if helper {
            self.helper -= 1;
        }
        self.tool -= 1;
        self.own(&r, from);
    }

    fn step_rows(&mut self, id: StepId, r: &str, indent: usize, depth: usize) {
        let st = self.s.step(id);
        if message_tool(&st.tool) {
            self.message(id, r, indent);
            return;
        }
        let lead = self.sp(indent - 1).and(self.status_mark(st)).and_raw(" ");
        let open = self.step_open(id, r);
        let mut label = self.label(id);
        // Open, a relayed agent's task is drawn under its row: the row
        // names the agent alone, not the task's first line again.
        if open
            && !self.o.ran.contains_key(&*st.id)
            && let Some(sp) = super::spawn::tool_run(st)
        {
            label = spawn_name(&sp, st, &self.o.kind);
        }
        // The list under an open running chain says which command runs.
        let listed = open && !self.o.open.contains_key(r) && self.chain_listed(id);
        let (mut cells, right) = self.cells(id, !listed);
        // A call whose running command rush paused (render.go:2347).
        if st.status == Status::Running && self.o.paused.contains(&*st.id) {
            if !cells.is_empty() {
                cells.push(faint(" · "));
            }
            cells.push(paint(C_YELLOW.bold(), "⏸ paused"));
        }
        if !cells.is_empty() {
            cells = faint("  · ").and(cells);
            let room = self.cw as isize
                - lead.width() as isize
                - cells.width() as isize
                - right.width() as isize
                - 3;
            if room >= 12 && label.width() > room as usize {
                label = label.truncate(room as usize, &Txt::raw("…"));
            }
        }
        let left = lead.and(label).and(cells);
        self.worked = true;
        let brief = st.status == Status::Failed && !open;
        if brief {
            self.add(r, Color::Default, left, right);
            // A card says what went wrong better than a line of the output.
            if self.step_cards(id).is_empty() {
                self.error_line(id, indent + 4, r);
            }
        } else {
            let mut hint = if open {
                self.view_hint(id, r)
            } else {
                Txt::new()
            };
            if !hint.is_empty() && !right.is_empty() {
                hint.push(faint(" · "));
            }
            self.add(r, Color::Default, left, hint.and(right));
            self.agent_now(id, indent + 4);
        }
        if open {
            let opened = self.o.open.contains_key(r);
            self.peek = !opened && !self.o.verbose;
            self.body(id, indent + 4);
            self.peek = false;
        } else if !brief {
            self.pictures(id, indent + 4);
        }
        self.cards(id, indent + 2);
        self.denial(id, indent + 2);
        let st = self.s.step(id);
        self.ran_rows(st, r, indent, depth, open);
        if !st.children.is_empty() && (st.status == Status::Running || open) {
            let mut kids: &[StepId] = &st.children;
            let r = r.to_string();
            self.railed(indent, false, |d| {
                if !d.o.verbose
                    && !d.o.open.get(&r).copied().unwrap_or(false)
                    && kids.len() > SPAWN_SHOWN
                {
                    let l = d.sp(indent + 1).and(faint(&format!(
                        "⋯ {} before",
                        plural(kids.len() - SPAWN_SHOWN, "step")
                    )));
                    d.add("", Color::Default, l, Txt::new());
                    kids = &kids[kids.len() - SPAWN_SHOWN..];
                }
                for &c in kids {
                    d.step(c, depth + 1);
                }
            });
        }
    }

    /// What a step's row says after its label, and on the right how long it
    /// took (render.go:2337). place: with which command of its chain runs
    /// now; not when the list under the row says it.
    fn cells(&mut self, id: StepId, place: bool) -> (Txt, Txt) {
        let st = self.s.step(id);
        if st.status == Status::Waiting {
            let mut wait = Txt::new();
            if st.start != 0 {
                let s = self.since(st.start);
                wait = dim(&s).and_raw("  ");
            }
            return (paint(C_YELLOW, "waiting on you"), wait);
        }
        if blocked(st) {
            return (paint(C_RED, "blocked by the harness"), Txt::new());
        }
        let mut parts: Vec<Txt> = Vec::new();
        // A card under the row says it better.
        let s = self.summary(id);
        if !s.is_empty() && self.step_cards(id).is_empty() {
            parts.push(s);
        }
        if st.kind == Kind::Shell && st.exit > 0 && self.came(id).is_empty() {
            parts.push(paint(
                C_RED,
                &match st.exit {
                    124 => "timed out".to_string(),
                    137 | 143 => "killed".to_string(),
                    n => format!("exit {n}"),
                },
            ));
        }
        let mut right = Txt::new();
        let run_end = self.run_end(st);
        let end = st.end.max(run_end);
        if (st.status == Status::Running || self.run_live(st)) && st.start != 0 {
            // Which command of its chain runs now: 2/3 cargo test.
            let p = self.s.running_label(id);
            if !p.is_empty() && place {
                parts.push(paint(C_SUB, &p));
            }
            let s = self.since(st.start);
            right = dim(&s);
            if self.o.now - st.start >= 30_000 {
                right.push(faint(&format!(
                    " since {}",
                    clock(st.start, self.o.offset(st.start))
                )));
            }
        } else if end != 0 && st.start != 0 && end - st.start >= 100 {
            right = dim(&dur(end - st.start));
        }
        if !right.is_empty() {
            right.push_str("  ", Style::default());
        }
        let mut out = Txt::new();
        for (i, p) in parts.into_iter().enumerate() {
            if i > 0 {
                out.push(faint(" · "));
            }
            out.push(p);
        }
        (out, right)
    }

    /// A step's row: its glyph and what it worked on (render.go:2566).
    fn label(&mut self, id: StepId) -> Txt {
        let st = self.s.step(id);
        let info = self.info(id);
        let x = &info.call.input;
        let g = glyph_color(glyph_for(st));
        let base = if st.status != Status::Ok {
            C_SUB
        } else {
            C_DIM
        };
        let lbl = |s: &str| paint(base, s);
        // rush's agent tools by what they do, to which agent, whichever
        // harness called them: one start_agent started is found under it.
        if let Some(l) = self.agent_tool_label(st, &lbl) {
            return l;
        }
        // An agent a command ran, once found, or a spawn_agent call: its
        // row as any subagent's (render.go:2603-2609).
        if let Some(sp) = self.o.ran.get(&*st.id) {
            return super::spawn::spawn_label(sp, &one_line(&x.description), &self.o.kind, lbl);
        }
        if let Some(sp) = super::spawn::tool_run(st) {
            return super::spawn::spawn_label(&sp, "", &self.o.kind, lbl);
        }
        // Several agents it ran are rows of their own, under what it's for.
        if self.fan(st) {
            let what = one_line(&x.description);
            return glyph_color("⇉")
                .and_raw(" ")
                .and(lbl(first_non_empty(&[&what, "ran agents"])));
        }
        match st.kind {
            Kind::Shell => {
                // What happened, when its tools say: "oxfmt ✓ · oxlint 6
                // errors in 5 files", not the command's words.
                if let Some(h) = self.shell_head(id, base) {
                    return h;
                }
                let cmd = &x.command;
                let desc = &one_line(&x.description);
                if !desc.is_empty() {
                    return lbl(desc).and_raw("  ").and(faint(&program(cmd)));
                }
                let sh = shell_shape(self.p, cmd);
                if !sh.kind.is_empty() {
                    return glyph_color(sh.glyph).and_raw(" ").and(lbl(&sh.what));
                }
                let l = self.chain(cmd, base);
                if !l.is_empty() {
                    return l;
                }
                return self.command(cmd, base);
            }
            Kind::Edit | Kind::Write | Kind::Notebook | Kind::Delete | Kind::Move | Kind::Read => {
                return g
                    .and_raw(" ")
                    .and(self.file_link(&x.path, lbl(&self.p.rel(&x.path))));
            }
            Kind::Search => {
                let mut l = g.and_raw(" ").and(lbl(&x.pattern));
                if !x.path.is_empty() {
                    l.push(faint(" in "));
                    l.push(lbl(&self.p.rel(&x.path)));
                }
                return l;
            }
            Kind::Glob => return g.and_raw(" ").and(lbl(&x.pattern)),
            Kind::Subagent => {
                // What it was asked, then what runs it (render.go:2612).
                let task = one_line(&x.description);
                let task = first_non_empty(&[&task, first_line(&x.prompt)]);
                let tag = crate::runname::run_tag("", &self.o.kind, "", &agent_name(st));
                return g.and_raw(" ").and(run_label(task, &tag, lbl));
            }
            Kind::Fetch => return g.and_raw(" ").and(lbl(&x.url)),
            Kind::WebSearch => return g.and_raw(" ").and(lbl(&x.query)),
            Kind::Question => {
                return paint(C_YELLOW, "?")
                    .and_raw(" ")
                    .and(text(&one_line(&info.call.title)));
            }
            _ => {}
        }
        let v = input_value(st);
        match &*st.tool {
            "Skill" | "SlashCommand" => {
                let name = first_non_empty(&[
                    str_of(&v, "skill"),
                    str_of(&v, "command"),
                    str_of(&v, "name"),
                ]);
                return g
                    .and_raw(" ")
                    .and(lbl(name))
                    .and_raw("  ")
                    .and(faint(&one_line(str_of(&v, "args"))));
            }
            "Artifact" => {
                let mut t = str_of(&v, "title").to_string();
                if t.is_empty() {
                    t = base_name(str_of(&v, "file_path")).to_string();
                }
                return g.and_raw(" ").and(lbl(&t));
            }
            _ => {}
        }
        if let Some(l) = tool_label(st, &v, &lbl) {
            return l;
        }
        let mut name = lbl(&st.tool);
        if let Some(rest) = st.tool.strip_prefix("mcp__")
            && let Some((server, tool)) = rest.split_once("__")
        {
            name = lbl(tool).and(faint(&format!(" · {server}")));
        }
        g.and_raw(" ")
            .and(name)
            .and_raw("  ")
            .and(faint(&first_value(&v)))
    }

    /// A chain, or a command too long to read at a glance, as what each of
    /// its commands does; empty for a short single command (bash.go:62).
    fn chain(&self, cmd: &str, c: Style) -> Txt {
        let cmd = cmd.trim();
        if cmd.contains([';', '&', '|', '\n']) || width(cmd) > 60 {
            let ps = phrases(self.p, cmd);
            if !ps.is_empty() && (segments(cmd).len() > 1 || width(cmd) > 60) {
                let l = chain_label(&ps, c);
                let g = chain_glyph(&ps);
                if g != "$" {
                    return glyph_color(g).and_raw(" ").and(l);
                }
                return l;
            }
        }
        Txt::new()
    }

    /// A command's first line in colour c, without a cd it opens with
    /// (render.go:2666).
    fn command(&self, cmd: &str, c: Style) -> Txt {
        let mut cmd = cmd.trim().to_string();
        for b in &self.p.bases {
            cmd = cmd.replace(&format!("{b}/"), "");
        }
        let lines: Vec<&str> = cmd.split('\n').collect();
        let first = drop_cd(lines[0]);
        let mut out = paint(c, first);
        if lines.len() > 1 {
            out.push(faint(&format!("  +{} lines", lines.len() - 1)));
        }
        out
    }

    /// How a step came out, for its row (render.go:2902).
    fn summary(&mut self, id: StepId) -> Txt {
        let st = self.s.step(id);
        if self.fan(st) {
            return faint(&plural(self.kids_of(st).len(), "agent"));
        }
        if let Some(c) = self.child(st) {
            let n = c
                .sess
                .as_deref()
                .map_or(0, |s| super::spawn::shown_steps(s).len());
            return if n > 0 {
                faint(&plural(n, "step"))
            } else {
                Txt::new()
            };
        }
        let info = self.info(id);
        match st.kind {
            // Its row already says how each of its tools came out.
            Kind::Shell if !self.came(id).is_empty() => return Txt::new(),
            Kind::Shell => {
                let out = bash_out(st, &info.out);
                static GO_OK: LazyLock<Regex> = LazyLock::new(|| re(r"(?m)^ok\s+\S+"));
                static GO_FAIL: LazyLock<Regex> =
                    LazyLock::new(|| re(r"(?m)^(FAIL\s+\S+|--- FAIL)"));
                static GO_FAIL_NAME: LazyLock<Regex> =
                    LazyLock::new(|| re(r"(?m)^\s*--- FAIL: (\S+)"));
                static JS_SUM: LazyLock<Regex> = LazyLock::new(|| {
                    re(r"Tests?\s+(?:\x1b\[[0-9;]*m)?(?:(\d+) failed[^|\n]*\|\s*)?(\d+) passed")
                });
                static COMMIT: LazyLock<Regex> =
                    LazyLock::new(|| re(r"(?m)^\[[^\]]*?([0-9a-f]{7,40})\]"));
                let n = GO_FAIL.find_iter(&out).count();
                if n > 0 {
                    let mut s = format!("{n} failed");
                    let names: Vec<&str> = GO_FAIL_NAME
                        .captures_iter(&out)
                        .take(3)
                        .map(|m| m.get(1).unwrap().as_str())
                        .collect();
                    if !names.is_empty() {
                        s = format!("{s}: {}", names.join(", "));
                    }
                    return paint(C_RED, &s);
                }
                if let Some(m) = JS_SUM.captures(&out) {
                    let passed = &m[2];
                    if let Some(f) = m.get(1)
                        && f.as_str() != "0"
                    {
                        return paint(C_RED, &format!("{} failed", f.as_str()))
                            .and(faint(&format!(" · {passed} passed")));
                    }
                    return faint(&format!("{passed} passed"));
                }
                let n = GO_OK.find_iter(&out).count();
                if n > 0 {
                    return faint(&if n == 1 {
                        "ok".into()
                    } else {
                        format!("{n} ok")
                    });
                }
                if st.status != Status::Ok {
                    return Txt::new();
                }
                let sh = shell_shape(self.p, &info.call.input.command);
                let n = count_lines(&out);
                if sh.kind == "commit" {
                    let mut res = sh.res.clone();
                    if let Some(m) = COMMIT.captures(&out) {
                        res = format!("{res} {}", &m[1]).trim().to_string();
                    }
                    return faint(&res);
                }
                if sh.kind == "search" && sh.ctx && n > 0 {
                    return faint(&plural(n, "line"));
                }
                if sh.kind == "search" && n > 0 {
                    return faint(&if n == 1 {
                        "1 match".into()
                    } else {
                        format!("{n} matches")
                    });
                }
                if sh.kind == "search" {
                    return faint("no matches");
                }
                if !sh.res.is_empty() {
                    return faint(&sh.res);
                }
                if n == 0 {
                    return faint("no output");
                }
                if n > 1 {
                    return faint(&format!("{n} lines"));
                }
            }
            Kind::Edit | Kind::Write => {
                let o = &info.out;
                if o.created {
                    return paint(
                        C_GREEN,
                        &format!("new · {} lines", count_lines(&info.call.input.content)),
                    );
                }
                let (mut add, mut del) = (0, 0);
                for p in &o.patches {
                    for l in &p.lines {
                        if l.starts_with('+') {
                            add += 1;
                        } else if l.starts_with('-') {
                            del += 1;
                        }
                    }
                }
                if add + del > 0 {
                    return paint(C_GREEN, &format!("+{add}"))
                        .and_raw(" ")
                        .and(paint(C_RED, &format!("−{del}")));
                }
            }
            Kind::Read => {
                if let Some(f) = info.out.lines
                    && f.count > 0
                {
                    if f.count < f.total {
                        return faint(&format!("lines {}–{}", f.start, f.start + f.count - 1));
                    }
                    return faint(&format!("{} lines", f.total));
                }
            }
            Kind::Search | Kind::Glob => {
                if st.status == Status::Ok {
                    let mut n = count_lines(&st.output);
                    if st.output.trim().starts_with("No ") {
                        n = 0;
                    }
                    let noun = if st.kind == Kind::Glob {
                        "files"
                    } else {
                        "results"
                    };
                    return faint(&format!("{n} {noun}"));
                }
            }
            Kind::Subagent if !st.children.is_empty() => {
                return faint(&plural(st.children.len(), "step"));
            }
            _ => {}
        }
        tool_summary(st)
    }

    fn view_hint(&mut self, id: StepId, r: &str) -> Txt {
        let (v, more) = self.view_of(id, r);
        if !more || self.o.selected != r && (v == "text" || v == "image") {
            return Txt::new();
        }
        faint(&format!("{v} · v cycles"))
    }

    /// The view a step's output is drawn in, and whether it has another
    /// (views.go:63, the hex view off).
    fn view_of(&mut self, id: StepId, r: &str) -> (&'static str, bool) {
        let (vs, auto) = self.views(id);
        if let Some(v) = self.o.view.get(r)
            && let Some(x) = vs.iter().find(|x| **x == v.as_str())
        {
            return (x, vs.len() > 1);
        }
        (auto, vs.len() > 1)
    }

    pub(crate) fn views(&mut self, id: StepId) -> (Vec<&'static str>, &'static str) {
        let st = self.s.step(id);
        if matches!(st.kind, Kind::Edit | Kind::Write | Kind::Subagent)
            || message_tool(&st.tool)
            || stop_tool(&st.tool)
            || st.tool.ends_with("__show")
        {
            return (vec![], "");
        }
        let info = self.info(id);
        let path = if st.kind == Kind::Read {
            self.p.abs(&info.call.input.path)
        } else {
            String::new()
        };
        if !st.images.is_empty() || thumbable(&path) {
            return (vec!["image"], "image");
        }
        let t = match st.kind {
            Kind::Shell if !info.out.stdout.is_empty() => info.out.stdout.clone(),
            Kind::Read => unnumbered(&st.output),
            _ => st.output.to_string(),
        };
        if t.trim().is_empty() {
            return (vec![], "");
        }
        if super::code::structure(t.trim()) == 0 {
            return (vec!["text"], "text");
        }
        let vs = vec!["text", "pretty"];
        if st.status != Status::Failed && super::code::better_pretty(&t) {
            return (vs, "pretty");
        }
        (vs, "text")
    }

    /// What a step ran and did, under its row (render.go:3030).
    /// While a shell step runs: dim rows of what it's doing now (its
    /// processes), the tail of the file it writes, and the last of what it
    /// has printed (liveout.rs). Gone when it ends.
    fn live_rows(&mut self, id: StepId, indent: usize) {
        let st = self.s.step(id);
        if st.status != Status::Running || st.id.is_empty() {
            return;
        }
        let Some(l) = self.o.live.get(&*st.id) else {
            self.live_out_rows(id, indent);
            return;
        };
        let room = (self.cw as isize - indent as isize - 4).max(8) as usize;
        let mut rows: Vec<String> = Vec::new();
        if !l.now.is_empty() {
            rows.push(format!("now · {}", l.now));
        }
        rows.extend(l.tail.iter().map(|t| format!("│ {t}")));
        for r in rows {
            let l = self.sp(indent - 1).and(dim(&truncate_cells(&r, room)));
            self.add("", Color::Default, l, Txt::new());
        }
        self.live_out_rows(id, indent);
    }

    fn body(&mut self, id: StepId, indent: usize) {
        self.lg = None;
        self.by_path = false;
        self.reset_hl();
        self.body_rows(id, indent);
        // What its background task has written, under it (Rust-only).
        self.bg_rows(id, indent);
        self.hit = None;
        self.lg = None;
        self.by_path = false;
        self.spans.clear();
        self.view = "";
        self.nowrap = false;
    }

    fn body_rows(&mut self, id: StepId, indent: usize) {
        let st = self.s.step(id);
        let info = self.info(id);
        let x = &info.call.input;
        let r = self.step_ref(st);
        self.nowrap = self
            .o
            .open
            .get(&format!("{r}:nowrap"))
            .copied()
            .unwrap_or(false);
        if stop_tool(&st.tool) && st.status != Status::Failed {
            let cmd = stopped_command(st);
            if !cmd.is_empty() {
                self.shell_body(Some(id), &cmd, indent);
            }
            return;
        }
        if st.kind == Kind::Question
            && let Some(qa) = answered(st)
        {
            self.answers(&qa, indent);
            return;
        }
        // Any subagent's body is what it said back: a shell-run agent's
        // too. The agents a command ran are its body, bar in verbose mode.
        if self.o.ran.contains_key(&*st.id) || self.child(st).is_some() {
            let reply = self.reply(st);
            self.output(&reply, indent, st.status == Status::Failed);
            return;
        }
        if let Some(sp) = super::spawn::tool_run(st) {
            self.brief(&sp.prompt, indent);
            let reply = self.reply(st);
            self.output(&reply, indent, st.status == Status::Failed);
            return;
        }
        if self.fan(st) && !self.o.verbose {
            return;
        }
        if self.retire_body(id, indent) {
            return;
        }
        // A subagent put in the background: its run's row, not the
        // harness's boilerplate its call returned (Rust-only).
        if self.background_run(st, indent) {
            return;
        }
        let (v, _) = self.view_of(id, &r);
        if v == "pretty" || v == "text" && self.o.view.get(&r).is_some_and(|x| x == "text") {
            self.view = v;
        }
        match st.kind {
            Kind::Read => self.lg = lang_for(&x.path),
            Kind::Search => self.by_path = true,
            Kind::Shell => {
                let sh = shell_shape(self.p, &x.command);
                self.hit = super::stepout::search_hit(&x.command);
                match sh.kind {
                    "read" => self.lg = lang_for(&sh.what),
                    "search" => {
                        self.by_path = true;
                        if let Some((_, p)) = sh.what.split_once(" in ") {
                            self.lg = lang_for(p.split(", ").next().unwrap_or(""));
                        }
                    }
                    "" => self.spans = chain_spans(self.p, &x.command),
                    _ => {}
                }
            }
            _ => {}
        }
        if self.pictures(id, indent) && st.output.trim().is_empty() {
            return;
        }
        match st.kind {
            Kind::Edit | Kind::Write => {
                if self.diff(id, indent) {
                    return;
                }
            }
            Kind::Shell => {
                let mut drawn = 0;
                let cmd = x.command.trim();
                // A chain seen running shows its commands even at a peek:
                // which runs now, how long each took, and the keys.
                let chain = !self.s.running_label(id).is_empty();
                // Running, it's a list of its steps, until enter opens the
                // call as written.
                let listed = chain && self.peek && self.chain_list(id, &r, indent);
                if !listed
                    && !cmd.is_empty()
                    && (!self.peek || chain || shell_shape(self.p, cmd).kind == "write")
                {
                    // A long script at a peek would push the conversation
                    // off the screen: its row says what it's for and which
                    // command runs, and enter opens it (Rust-only).
                    let long = chain && self.peek && cmd.lines().count() > PEEK_LINES;
                    if !long {
                        drawn = self.shell_body(Some(id), cmd, indent);
                    }
                    self.marks = echo_marks(cmd);
                    self.script_rows(id, indent);
                    self.chain_keys(id, indent);
                }
                if !listed {
                    self.live_rows(id, indent);
                }
                let o = &info.out;
                if !o.stdout.is_empty() || !o.stderr.is_empty() {
                    // The command, then what it printed, on one gutter.
                    let _ = drawn;
                    self.shell = Some(id);
                    self.output(
                        &o.stdout,
                        indent,
                        st.status == Status::Failed && o.stderr.is_empty(),
                    );
                    self.spans.clear();
                    self.view = "";
                    if !o.stderr.trim().is_empty() {
                        self.hit = None;
                        // The harness's own notes, or what a command that
                        // went fine said aside: quiet, on one row when
                        // it's one line. Red only for a real failure's.
                        let quiet = st.status == Status::Ok && st.exit <= 0
                            || super::stepout::noise_only(&o.stderr);
                        let one = o.stderr.trim();
                        let pad = self.sp(indent - 1).and(faint("│ "));
                        if quiet && !one.contains('\n') {
                            let room = self.cw.saturating_sub(indent + 12);
                            let l = pad
                                .and(faint("stderr · "))
                                .and(dim(&truncate_cells(one, room)));
                            self.add("", Color::Default, l, Txt::new());
                        } else {
                            if !o.stdout.trim().is_empty() || quiet {
                                let label = if quiet {
                                    faint("stderr")
                                } else {
                                    paint(C_RED, "stderr")
                                };
                                self.add("", Color::Default, pad.and(label), Txt::new());
                            }
                            self.output(o.stderr.trim_start_matches('\n'), indent, !quiet);
                        }
                    }
                    self.shell = None;
                    self.marks.clear();
                    return;
                }
                self.marks.clear();
                if st.status == Status::Ok && st.output.trim().is_empty() && !self.peek {
                    let l = self.sp(indent - 1).and(faint("no output"));
                    self.add("", Color::Default, l, Txt::new());
                    return;
                }
            }
            _ => {}
        }
        if classified(st).is_some() && !self.o.verbose {
            return;
        }
        let mut out = st.output.to_string();
        if self.view == "pretty" && st.kind == Kind::Read {
            out = unnumbered(&out);
        }
        static EXIT: LazyLock<Regex> = LazyLock::new(|| re(r"(?m)^(?:Error: )?Exit code (\d+)"));
        let out = out
            .replace("<tool_use_error>", "")
            .replace("</tool_use_error>", "");
        let out = EXIT.replace_all(&out, "");
        if st.kind == Kind::Shell {
            self.shell = Some(id);
        }
        self.output(
            out.trim_start_matches('\n'),
            indent,
            st.status == Status::Failed,
        );
        self.shell = None;
    }

    /// A subagent call that put its agent in the background returned the
    /// harness's words for that ("Async agent launched successfully…",
    /// "The agent is working in the background… output_file… Do NOT
    /// Read or tail this file…"): drawn as its run's row from o.runs,
    /// else a short note with the agent's id. Whether st was one.
    /// Rust-only.
    fn background_run(&mut self, st: &Step, indent: usize) -> bool {
        if st.kind != Kind::Subagent {
            return false;
        }
        let Some(agent) = background_agent(st) else {
            return false;
        };
        let w = self.cw.saturating_sub(indent + 1);
        let row = match self.o.runs.get(&*st.id) {
            Some(row) => Txt(row.spans.clone()).truncate(w, &Txt::raw("…")),
            None if agent.is_empty() => dim("running in the background"),
            None => dim(&format!("running in the background · {agent}")),
        };
        let pl = self.sp(indent - 1).and(dim("↳ ")).and(row);
        self.add("", Color::Default, pl, Txt::new());
        true
    }

    fn answers(&mut self, qa: &[(String, String)], indent: usize) {
        let w = self.cw.saturating_sub(indent + 2);
        for (i, (q, a)) in qa.iter().enumerate() {
            if i > 0 {
                self.blank();
            }
            let pad = self.sp(indent - 1);
            self.add_rows(Color::Default, pad.clone(), faint("? "), faint(q), w, 0);
            self.add_rows(Color::Default, pad, paint(C_GREEN, "→ "), text(a), w, 0);
        }
    }

    /// The images a step read or was given back, each a small thumbnail
    /// once the UI has made it, its chip until then or when it can't be
    /// (render.go:3176 pictures, thumb.go:55 thumbOf). It says whether
    /// there were any.
    fn pictures(&mut self, id: StepId, indent: usize) -> bool {
        let st = self.s.step(id);
        let path = if st.kind == Kind::Read {
            self.p.abs(&self.info(id).call.input.path)
        } else if st.kind == Kind::Shell && st.status == Status::Ok {
            // The screenshot it took (xcrun simctl io … screenshot).
            super::tools::shot_path(&self.info(id).call.input.command)
                .map(|p| self.p.abs(&p))
                .unwrap_or_default()
        } else {
            String::new()
        };
        let srcs: Vec<String> = if st.images.is_empty() {
            if thumbable(&path) {
                vec![path.clone()]
            } else {
                Vec::new()
            }
        } else {
            st.images
                .iter()
                .map(|p| {
                    if p.path.is_empty() {
                        path.clone()
                    } else {
                        p.path.to_string()
                    }
                })
                .collect()
        };
        let room = self.cw.saturating_sub(indent + 2);
        for src in &srcs {
            let thumb = crate::pictures::picture(
                src,
                crate::pictures::THUMB_W,
                crate::pictures::THUMB_H,
                crate::pictures::Look::Thumb,
            )
            .filter(|rows| rows[0].width() <= room);
            let Some(rows) = thumb else {
                let chip = if src.is_empty() {
                    paint(C_BLUE, "▣ ").and(paint(C_TEXT, "image"))
                } else {
                    image_chip("", src)
                };
                let l = self.sp(indent - 1).and(chip);
                self.add("", Color::Default, l, Txt::new());
                continue;
            };
            // Each opens its file when clicked, as its chip does
            // (render.go:3200 fileLink): rush's click alone, so no OSC 8
            // over the picture, for the terminal to underline or offer
            // its own menu for.
            let quiet = super::markdown::link_target(&self.p.abs(src))
                .map_or(rush_core::text::Link::NONE, |u| {
                    rush_core::text::Link::quiet(&u)
                });
            for r in rows.iter() {
                let mut t = Txt(r.spans.clone());
                for s in &mut t.0 {
                    s.style.link = quiet;
                }
                let l = self.sp(indent - 1).and(t);
                self.add("", Color::Default, l, Txt::new());
            }
        }
        !srcs.is_empty()
    }

    /// An opened shell step's command: on one line when it fits, else laid
    /// out a command a line; returns the widest row (render.go:3165).
    pub(crate) fn shell_body(&mut self, step: Option<StepId>, cmd: &str, indent: usize) -> usize {
        // A call rush ran as a script is drawn as the file it ran from.
        if let Some(id) = step
            && let st = self.s.step(id)
            && !st.id.is_empty()
            && let Some(v) = self.o.scripts.get(&*st.id)
        {
            self.script_doc(id, v, cmd, indent);
            return 0;
        }
        let pad = self.sp(indent - 1);
        let mut room = self.cw as isize - indent as isize - 4;
        let mut raw = shell_lines(cmd);
        // A script (a loop, an if, a group) is laid out as written; its
        // commands still have a time each and the one running now its
        // marker, found by what each line runs.
        let script = compound(&raw);
        let segs = segments(cmd);
        let marks = match step {
            Some(id) => self.chain_marks(id, segs.len()),
            _ => Vec::new(),
        };
        let now_part = step.and_then(|id| self.s.part_now(id));
        // A chain seen running draws a pipeline split by pipe: the stage
        // doing the work on the command's line, the filters under it.
        let split = !script && (!marks.is_empty() || now_part.is_some());
        if !marks.is_empty() {
            room -= 12;
        }
        let room = room.max(0) as usize;
        let home = self.p.home.clone();
        let tmp = &self.s.info.temp_dir;
        let start = CwdAt {
            dir: self.p.bases.first().cloned().unwrap_or_default(),
            sure: false,
        };
        if marks.is_empty() && !cmd.contains('\n') {
            let mut cur = start.clone();
            let one = short_paths(
                &resolve_tmp(&expand_tabs(cmd), tmp),
                &home,
                &mut cur,
                !script,
            );
            if width(&one) <= room {
                let l = pad.and(faint("$ ")).and(quiet_tint(&one));
                self.add("", BG_WELL, l, Txt::new());
                return 2 + width(&one);
            }
        }
        let mut cur = start;
        for l in &mut raw {
            if !l.verbatim {
                l.text = short_paths(
                    &resolve_tmp(&l.text, tmp),
                    &home,
                    &mut cur,
                    !script && l.depth == 0,
                );
            }
        }
        let mut lines: Vec<super::shell::ShLine> = Vec::new();
        let mut gut = 2;
        if script {
            lines = script_lines(&raw);
            raw.clear();
        }
        for l in raw {
            if let Some(last) = lines.last_mut()
                && l.text.starts_with("| ")
                && !split
                && !last.verbatim
                && width(&last.text) + 1 + width(&l.text) + last.depth * 2 <= room
            {
                last.text.push(' ');
                last.text.push_str(&l.text);
                last.to = l.to;
                continue;
            }
            if !l.verbatim && l.text.starts_with("|| ") {
                gut = 3;
            }
            lines.extend(subshell_lines(l));
        }
        // A heredoc's lines are numbered as what reads it counts them; the
        // word that ends it isn't one. A script fed that way which failed
        // shows the line it stopped at, and what went wrong there.
        let mut no = vec![0usize; lines.len()];
        let (mut body, mut most, mut docs) = (0, 0, 0);
        for i in 0..lines.len() {
            if !lines[i].verbatim {
                continue;
            }
            body += 1;
            if i == 0 || !lines[i - 1].verbatim {
                docs += 1;
            }
            if i + 1 < lines.len() && lines[i + 1].verbatim {
                no[i] = 1;
                if i > 0 && lines[i - 1].verbatim {
                    no[i] = no[i - 1] + 1;
                }
                most = most.max(no[i]);
            }
        }
        let (mut fault, mut says) = (0, String::new());
        if docs == 1
            && let Some(id) = step
        {
            let st = self.s.step(id);
            if st.status == Status::Failed || self.tests_failed(id) {
                (fault, says) = stdin_fault(&bash_out(st, &self.info(id).out));
            }
        }
        let num_w = most.to_string().len();
        let verbose = self.o.verbose;
        let shown = |i: usize| -> bool {
            let n = no[i];
            // n is 0 for the end word.
            verbose || body <= 8 || n <= 6 || fault > 0 && n + 1 >= fault && n <= fault + 1
        };
        let blank = " ".repeat(gut);
        // A value folds only where a key can open it: in the conversation,
        // not a task's launch script drawn on its own.
        let step_r = step
            .filter(|_| self.t.n > 0)
            .map(|id| self.step_ref(self.s.step(id)));
        let mut widest = 0;
        let mut lg: Option<&'static Lang> = None;
        let mut hs = HlState::default();
        // A script's lines aren't the chain's commands one for one: each
        // is the next command running the program and first word it does.
        fn line_key(t: &str) -> Option<(String, String)> {
            let t = super::shell::run_text(t)?;
            let mut w = t
                .split_whitespace()
                .filter(|x| x.starts_with('-') || !x.contains('='));
            let base = |s: &str| s.rsplit('/').next().unwrap_or(s).to_string();
            let a = w.next()?;
            Some((base(a), base(w.next().unwrap_or(""))))
        }
        let script_part: Vec<Option<usize>> = if script && (!marks.is_empty() || now_part.is_some())
        {
            let keys: Vec<_> = segs.iter().map(|s| line_key(&s.text)).collect();
            let mut next = 0;
            lines
                .iter()
                .map(|l| {
                    if l.verbatim {
                        return None;
                    }
                    let k = line_key(&l.text)?;
                    let q = (next..keys.len()).find(|&q| keys[q].as_ref() == Some(&k))?;
                    next = q + 1;
                    Some(q)
                })
                .collect()
        } else {
            Vec::new()
        };
        // Which command of the chain each line is, for its time.
        let mut part: Option<usize> = None;
        for i in 0..lines.len() {
            let l = &lines[i];
            let mut mark = Txt::new();
            if script {
                part = script_part.get(i).copied().flatten();
                if let Some(m) = part.and_then(|k| marks.get(k)) {
                    mark = m.clone();
                }
            } else if !l.verbatim && l.depth == 0 && !l.text.starts_with("| ") {
                let k = part.map_or(0, |p| p + 1);
                part = Some(k);
                if let Some(m) = marks.get(k) {
                    mark = m.clone();
                }
            }
            // The command running now reads brighter.
            let now = !l.verbatim && part.is_some() && part == now_part;
            let mut lead = Txt::raw(&blank);
            let mut textv = l.text.clone();
            if i == 0 || !script && !l.verbatim && l.depth == 0 {
                lead = faint("$").and_raw(&blank[1..]);
            }
            // Each command of a chain starts its own $ line; only an
            // "or else" keeps its mark.
            let op = l.text.get(..3).unwrap_or("");
            if !script && !l.verbatim && op == "&& " {
                lead = faint("$").and_raw(&blank[1..]);
                textv = l.text[3..].to_string();
            } else if !script && !l.verbatim && op == "|| " {
                lead = paint(C_ORANGE, &op[..2]).and_raw(" ");
                textv = l.text[3..].to_string();
            }
            let stage = split && !l.verbatim && l.depth > 0 && l.text.starts_with("| ");
            if stage {
                textv = l.text[2..].to_string();
            }
            if now && !stage && matches!(lead.plain().trim(), "" | "$") {
                lead = paint(C_ORANGE, "▸").and_raw(&blank[1..]);
            }
            if !l.verbatim && l.text.contains("<<") {
                lg = super::shell::heredoc_lang(&l.text);
                hs = HlState::default();
            }
            if l.verbatim && !shown(i) {
                if i > 0 && shown(i - 1) {
                    let mut hid = 0;
                    let mut j = i;
                    while j < lines.len() && lines[j].verbatim && !shown(j) {
                        hid += 1;
                        j += 1;
                    }
                    let left = pad
                        .clone()
                        .and(lead)
                        .and(blanks(num_w + 2))
                        .and(folded(hid));
                    self.add_show_all(left);
                }
                continue;
            }
            let mut num = Txt::new();
            if l.verbatim {
                num = blanks(num_w + 2);
                if no[i] > 0 {
                    num = faint(&format!("{:>w$}  ", no[i], w = num_w));
                }
                if no[i] > 0 && no[i] == fault {
                    num = paint(C_RED.bold(), &format!("{:>w$}", no[i], w = num_w))
                        .and(paint(C_RED, "▸ "));
                }
            }
            let hang = " ".repeat(l.depth * 2);
            let mut colored = quiet_tint(&expand_tabs(&textv));
            if script && !l.verbatim {
                let mut st = HlState::default();
                colored = highlight(lang_for("sh"), &mut st, &expand_tabs(&textv), C_SUB, None);
            }
            if l.verbatim {
                colored = highlight(lg, &mut hs, &expand_tabs(&textv), C_OUT, None);
                if no[i] == 0 {
                    colored = faint(&textv);
                }
            }
            let bar = if stage { 2 } else { 0 };
            let fit =
                (room as isize - hang.len() as isize - num.width() as isize - bar).max(0) as usize;
            let (mut fold_ref, mut fold_say) = (String::new(), Txt::new());
            let rows = if !script && !l.verbatim {
                let mut toks = quiet_tokens(&expand_tabs(&textv));
                if now {
                    for t in &mut toks {
                        *t = paint(C_TEXT.bold(), &t.plain());
                    }
                }
                // A long quoted value (a list of files) folds to a count.
                if let Some(sr) = &step_r {
                    let k = super::stepout::value_ref(sr, i);
                    let open = self.o.open.get(&k).copied().unwrap_or(false);
                    let mut list = true;
                    for t in toks.iter_mut() {
                        let Some(c) = super::stepout::value_count(&t.plain(), fit) else {
                            continue;
                        };
                        list &= !c.ends_with("chars");
                        fold_ref = k.clone();
                        if !open {
                            *t = paint(C_DIM, &format!("\"{c}\""));
                        }
                    }
                    if !fold_ref.is_empty() {
                        let what = if list { "the list" } else { "it all" };
                        fold_say = if open {
                            faint("▾ ").and(dim(&format!("hide {what}")))
                        } else {
                            faint("▸ ").and(dim(&format!("show {what}")))
                        }
                        .and_raw("  ");
                    }
                }
                let toks = super::stepout::split_quoted(toks);
                let first =
                    fit.saturating_sub(fold_say.width() + usize::from(!fold_say.is_empty()) * 2);
                token_rows(&toks, first, fit.saturating_sub(2))
            } else {
                wrap(&colored, fit)
            };
            for (j, r) in rows.into_iter().enumerate() {
                let (mut lead, mut num, mut r) = (lead.clone(), num.clone(), r);
                let mut right = Txt::new();
                if j > 0 {
                    lead = Txt::raw(&blank);
                    r = Txt::raw("  ").and(r);
                    if !num.is_empty() {
                        num = blanks(num_w + 2);
                    }
                } else if !mark.is_empty() {
                    // The steps' time column.
                    right = mark.clone().and_raw("  ");
                }
                let mut body = lead.and(num).and_raw(&hang);
                if stage && j == 0 {
                    body = body.and(faint("│ "));
                }
                let body = body.and(r);
                widest = widest.max(body.width());
                let left = pad.clone().and(body);
                if j == 0 && !fold_ref.is_empty() {
                    self.add(&fold_ref, BG_WELL, left, fold_say.clone().and(right));
                } else {
                    self.add("", BG_WELL, left, right);
                }
                if j > 0 {
                    self.wrapped();
                }
            }
            if l.verbatim && no[i] > 0 && no[i] == fault && !says.is_empty() {
                let w = room.saturating_sub(num_w + 2);
                for r in wrap(&paint(C_RED, &format!("✗ {says}")), w) {
                    let left = pad.clone().and_raw(&blank).and(blanks(num_w + 2)).and(r);
                    self.add("", BG_WELL, left, Txt::new());
                }
            }
        }
        widest
    }

    /// A failure in brief: the line of its output that says what went wrong
    /// (render.go:3437).
    fn error_line(&mut self, id: StepId, indent: usize, r: &str) {
        static ERR: LazyLock<Regex> = LazyLock::new(|| {
            re(
                r"(?i)(error|fatal|panic|exception|traceback|failed|\bfail\b|not found|no such|denied|cannot|can't|undefined|unexpected|invalid|refused|timed out)",
            )
        });
        static TALLY: LazyLock<Regex> = LazyLock::new(|| {
            re(r"^(FAIL|ok|PASS)(\s+\S+(\s+[\d.]+s|\s+\[[^\]]+\])?)?$|^exit status \d+$")
        });
        static FILE_LINE: LazyLock<Regex> = LazyLock::new(|| re(r"^\S+\.\w+:\d+(:\d+)?: \S"));
        static EXIT: LazyLock<Regex> = LazyLock::new(|| re(r"(?m)^(?:Error: )?Exit code (\d+)"));
        let st = self.s.step(id);
        let info = self.info(id);
        let mut txt = st.output.to_string();
        if st.kind == Kind::Shell && !(info.out.stdout.is_empty() && info.out.stderr.is_empty()) {
            txt = format!("{}\n{}", info.out.stdout, info.out.stderr);
        }
        if st.status == Status::Failed
            && let Some(m) = BLOCKED.captures(&st.output)
        {
            txt = m[1].to_string();
        }
        let txt = txt
            .replace("<tool_use_error>", "")
            .replace("</tool_use_error>", "");
        let (mut last, mut hit, mut at) = (String::new(), String::new(), String::new());
        for l in collapse_cr(&txt).split('\n') {
            let l = expand_tabs(l);
            let l = l.trim();
            if l.is_empty() || EXIT.is_match(l) && !ERR.is_match(l) || TALLY.is_match(l) {
                continue;
            }
            last = l.to_string();
            if ERR.is_match(l) {
                hit = l.to_string();
            }
            if at.is_empty() && FILE_LINE.is_match(l) {
                at = l.to_string();
            }
        }
        if !at.is_empty() {
            hit = at;
        }
        if hit.is_empty() {
            hit = last;
        }
        if hit.is_empty() {
            return;
        }
        let pad = self.sp(indent - 3);
        let right = if self.o.selected == r {
            dim("enter shows all")
        } else {
            Txt::new()
        };
        let w = (self.cw as isize - indent as isize - 20).max(20) as usize;
        let l = pad.and(faint("▸ ")).and(dim(&truncate_cells(&hit, w)));
        self.add(r, Color::Default, l, right);
    }

    /// Text a tool printed, in a well: head and tail when long, all of it in
    /// verbose mode, red when it's a failure (render.go:3509).
    fn output(&mut self, s: &str, indent: usize, failed: bool) {
        let s = unscreen(&collapse_cr(s.trim_end_matches('\n')));
        let s = self.notices(&s, indent);
        if s.trim().is_empty() {
            return;
        }
        // Numbered lines of code a shell step printed (grep -n, rg, cat -n,
        // sed -n with nl) are coloured as their file's language, though no
        // shape of its command said so.
        if let Some(sid) = self.shell
            && !failed
            && self.lg.is_none()
            && !self.by_path
            && super::stepout::numbered_code(&s)
        {
            let lg = super::stepout::command_lang(&self.info(sid).call.input.command);
            self.lg = lg;
            self.by_path = true;
            for sp in self.spans.iter_mut() {
                if sp.lg.is_none() && !sp.by_path && !sp.diff {
                    sp.lg = lg;
                    sp.by_path = true;
                }
            }
        }
        let mut s = s;
        let mut is_json = false;
        let mut hl = lang_for("json");
        let pretty = if self.view == "pretty" {
            pretty_text(&s)
        } else {
            None
        };
        if let Some((p, lg)) = pretty {
            s = p;
            is_json = true;
            hl = lg;
            self.hs = HlState::default();
            self.lg = None;
            self.by_path = false;
            self.spans.clear();
        } else if !failed
            && self.lg.is_none()
            && !self.by_path
            && let Some(p) = pretty_json(&s)
        {
            is_json = true;
            self.hs = HlState::default();
            if self.view != "text" {
                s = p;
            }
        }
        let lines: Vec<&str> = s.split('\n').collect();
        let pad = self.sp(indent - 1);
        // A shell step's output sits on the gutter its command's $ does.
        let edge = if self.shell.is_some() {
            faint("│ ")
        } else {
            faint("▏")
        };
        let cw = self.cw;
        // Output wraps inside the conversation's column; it never widens
        // past it, under the side column.
        let w = self.cw as isize - indent as isize - 1 - edge.width() as isize;
        let w = w.max(0) as usize;
        let most = if self.nowrap { 1 } else { 6 };
        // Which of a chain's parts each line is in.
        let mut span_of: Vec<usize> = Vec::new();
        if !self.spans.is_empty() {
            let (mut j, mut k) = (0usize, 0usize);
            while span_of.len() < lines.len() {
                let sp = self.spans[j];
                let l = clean_output(lines[span_of.len()]);
                if sp.n > 0 && k >= sp.n
                    || sp.n == 0
                        && j + 1 < self.spans.len()
                        && self.spans[j + 1].starts(&l)
                        && !sp.starts(&l)
                {
                    j += 1;
                    if j == self.spans.len() {
                        break;
                    }
                    k = 0;
                }
                span_of.push(j);
                k += 1;
            }
        }
        let mut ud: Option<UDiff> = None;
        if !failed && !span_of.is_empty() {
            let spans = self.spans.clone();
            let so = span_of.clone();
            ud = parse_diff(&lines, |i| i < so.len() && spans[so[i]].diff);
        }
        let mut found = false;
        if ud.is_none() && !failed && !is_json && has_diff(&lines) {
            ud = parse_diff(&lines, |_| true);
            found = ud.is_some();
        }
        // Each line's prefix length, path and language, when it's code.
        let code = |d: &Self,
                    i: usize,
                    l: &str,
                    ud: &Option<UDiff>|
         -> (usize, String, Option<&'static Lang>) {
            let (mut lg, mut by_path) = (d.lg, d.by_path);
            if i < span_of.len() {
                lg = d.spans[span_of[i]].lg;
                by_path = d.spans[span_of[i]].by_path;
            }
            if failed
                || lg.is_none() && !by_path
                || i < span_of.len() && d.spans[span_of[i]].diff
                || found && ud.as_ref().is_some_and(|u| u.ls[i].kind != 0)
            {
                return (0, String::new(), None);
            }
            let (n, path) = rush_hl::code::code_prefix(l);
            if by_path && !path.is_empty() {
                lg = lang_for(path);
            }
            (n, path.to_string(), lg)
        };
        let group = |i: usize, n: usize| -> usize {
            let g = if i < span_of.len() { span_of[i] + 1 } else { 0 };
            if n > 0 { g * 2 + 1 } else { g * 2 }
        };
        let ng = 2 * self.spans.len() + 2;
        let mut prefix_w = vec![0usize; ng];
        let mut shared: Vec<isize> = vec![-1; ng];
        let mut num_w: HashMap<String, usize> = HashMap::new();
        let mut hunk = vec![-1isize; lines.len()];
        let mut hunk_ind: HashMap<isize, usize> = HashMap::new();
        let (mut prev_path, mut prev_no, mut h) = (String::new(), -2isize, 0isize);
        for (i, l) in lines.iter().enumerate() {
            let l = expand_tabs(&clean_output(l));
            let (n, path, lg) = code(self, i, &l, &ud);
            if lg.is_none() || l[n..].trim().is_empty() {
                continue;
            }
            let g = group(i, n);
            let no = rush_hl::code::line_no(&l[..n]);
            if !path.is_empty() {
                let e = num_w.entry(path.clone()).or_insert(0);
                *e = (*e).max(no.to_string().len());
            } else {
                prefix_w[g] = prefix_w[g].max(width(&l[..n]));
            }
            let ind = l[n..].len() - l[n..].trim_start_matches(' ').len();
            if n > 0 && no > 0 {
                let no = no as isize;
                if path != prev_path || no <= prev_no || no > prev_no + 20 {
                    h += 1;
                    hunk_ind.insert(h, ind);
                }
                prev_path = path;
                prev_no = no;
                hunk[i] = h;
                let e = hunk_ind.entry(h).or_insert(ind);
                *e = (*e).min(ind);
                continue;
            }
            if shared[g] < 0 || (ind as isize) < shared[g] {
                shared[g] = ind as isize;
            }
        }
        let mut last: isize = -1;
        let mut head = String::new();
        let marks = std::mem::take(&mut self.marks);
        let emit = |d: &mut Self,
                    i: usize,
                    raw: &str,
                    last: &mut isize,
                    head: &mut String,
                    ud: &mut Option<UDiff>| {
            let l = expand_tabs(&clean_output(raw));
            let put = |d: &mut Self, lead: Txt, body: Txt| {
                d.hang_rows(BG_WELL, pad.clone(), edge.clone(), lead, body, w, most);
            };
            if marks.contains(l.trim()) {
                put(d, Txt::new(), mark_heading(l.trim(), w));
                return;
            }
            if i < span_of.len() && !failed {
                let k = span_of[i] as isize;
                if k != *last {
                    d.reset_hl();
                    *last = k;
                }
            }
            // A diff's line, drawn as an edit is.
            if let Some(u) = ud.as_mut() {
                if found {
                    let lg = d.lg;
                    if u.line(d, pad.clone().and(edge.clone()), w, lg, &lines, i) {
                        return;
                    }
                } else if i < span_of.len() && d.spans[span_of[i]].diff {
                    let lg = d.spans[span_of[i]].lg;
                    if !u.line(d, pad.clone().and(edge.clone()), w, lg, &lines, i) {
                        put(d, Txt::new(), paint(C_OUT, &l));
                    }
                    return;
                }
            }
            let (n, path, lg) = code(d, i, &l, ud);
            if let Some(lg) = lg {
                d.carry(&path, &l[..n]);
                let g = group(i, n);
                let mut pre = format!(
                    "{}{}",
                    &l[..n],
                    " ".repeat(prefix_w[g].saturating_sub(width(&l[..n])))
                );
                let mut body = l[n..].to_string();
                let mut sh = shared[g];
                if hunk[i] >= 0 {
                    sh = hunk_ind[&hunk[i]] as isize;
                }
                if sh > 0 && (body.len() - body.trim_start_matches(' ').len()) as isize >= sh {
                    body = body[sh as usize..].to_string();
                }
                if lg.name == "markdown" && d.hs.fence().is_none() && !md_table(&body) {
                    body = squeeze(&body);
                }
                if !path.is_empty() {
                    if path != *head {
                        put(d, Txt::new(), paint(C_SUB, &path));
                        *head = path.clone();
                    }
                    pre = format!(
                        "{:>w$}  ",
                        rush_hl::code::line_no(&l[..n]),
                        w = num_w.get(&path).copied().unwrap_or(0)
                    );
                }
                let mut hs = d.hs;
                let b = highlight(Some(lg), &mut hs, &body, C_OUT, None);
                d.hs = hs;
                let b = d.marked(b);
                put(d, faint(&pre), b);
                return;
            }
            if is_json {
                let mut hs = d.hs;
                let b = highlight(hl, &mut hs, &l, C_OUT, None);
                d.hs = hs;
                put(d, Txt::new(), b);
                return;
            }
            let (n, path) = rush_hl::code::code_prefix(&l);
            if !failed && !path.is_empty() {
                let body = d.marked(paint(C_OUT, &l[n..]));
                if width(&l[..n]) <= w / 3 {
                    put(d, faint(&l[..n]), body);
                } else {
                    put(d, Txt::new(), faint(&l[..n]).and(body));
                }
                return;
            }
            // A right-aligned number (wc's count) starts where output does.
            let t = l.trim_start();
            let shown =
                if !t.is_empty() && t.chars().all(|c| c.is_ascii_digit() || ".,-+%".contains(c)) {
                    t
                } else {
                    l.as_str()
                };
            put(d, Txt::new(), paint(C_OUT, shown));
        };
        let more = |d: &mut Self, n: usize, head: &mut String| {
            d.reset_hl();
            head.clear();
            let l = pad.clone().and(edge.clone()).and(folded(n));
            d.add_show_all(l);
        };
        // A shell step's output: the problems it lists as a table, the
        // rest as printed, and what's left out said once, at the end.
        if let Some(sid) = self.shell
            && ud.is_none()
            && !is_json
        {
            let cleaned: Vec<String> = lines
                .iter()
                .map(|l| expand_tabs(&clean_output(l)))
                .collect();
            let st = self.s.step(sid);
            let known = !super::outcome::tools(&self.info(sid).call.input.command).is_empty();
            let ds = if known || self.lg.is_none() && !self.by_path && span_of.is_empty() {
                super::outcome::diagnostics(&cleaned, known)
            } else {
                Vec::new()
            };
            let n = lines.len();
            let mut in_diag = vec![false; n];
            for d in &ds {
                for k in in_diag.iter_mut().take(d.to.min(n)).skip(d.from) {
                    *k = true;
                }
            }
            let (lo, hi) = (
                ds.first().map_or(n, |d| d.from),
                ds.last().map_or(0, |d| d.to),
            );
            // The lines drawn as printed: not a problem's, nor a count its
            // row already says; blank runs as one.
            let mut plain: Vec<usize> = Vec::new();
            for (i, c) in cleaned.iter().enumerate() {
                let blank = c.trim().is_empty();
                if in_diag[i]
                    || !ds.is_empty()
                        && (i >= lo && i < hi && blank || super::outcome::tally_line(c))
                {
                    continue;
                }
                if blank && plain.last().is_none_or(|&p| cleaned[p].trim().is_empty()) {
                    continue;
                }
                plain.push(i);
            }
            // Blank rows at the end go; one before the table stays.
            while plain
                .last()
                .is_some_and(|&p| cleaned[p].trim().is_empty() && (ds.is_empty() || p >= hi))
            {
                plain.pop();
            }
            const MOST: usize = 8;
            let keep: HashSet<usize> = if self.o.verbose || plain.len() <= MOST {
                plain.iter().copied().collect()
            } else if failed {
                plain[plain.len() - MOST..].iter().copied().collect()
            } else {
                plain[..MOST].iter().copied().collect()
            };
            let mut hidden = plain.len() - keep.len();
            let r = self.step_ref(st);
            for (i, l) in lines.iter().enumerate() {
                if i == lo && !ds.is_empty() {
                    hidden += self.diag_rows(&r, &ds, &pad, &edge, w);
                }
                if keep.contains(&i) {
                    emit(self, i, l, &mut last, &mut head, &mut ud);
                }
            }
            if !ds.is_empty() {
                let l = pad.clone().and(edge.clone());
                self.add(
                    "",
                    BG_WELL,
                    l,
                    faint("enter on a row: the full message").and_raw("  "),
                );
            }
            if hidden > 0 {
                more(self, hidden, &mut head);
            }
            self.cw = cw;
            return;
        }
        let verbose = self.o.verbose;
        if !verbose && ud.as_ref().is_some_and(|u| u.whole) {
            let mut rows = 0;
            for (i, l) in lines.iter().enumerate() {
                if rows >= 40 {
                    more(self, lines.len() - i, &mut head);
                    self.cw = cw;
                    return;
                }
                if ud.as_ref().is_some_and(|u| u.drawn(i)) {
                    rows += 1;
                }
                emit(self, i, l, &mut last, &mut head, &mut ud);
            }
            self.cw = cw;
            return;
        }
        if !verbose && lines.len() > 8 {
            static ERR: LazyLock<Regex> = LazyLock::new(|| {
                re(
                    r"(?i)(error|fatal|panic|exception|traceback|failed|\bfail\b|not found|no such|denied|cannot|can't|undefined|unexpected|invalid|refused|timed out)",
                )
            });
            for (i, l) in lines[..3].iter().enumerate() {
                emit(self, i, l, &mut last, &mut head, &mut ud);
            }
            let mid = &lines[3..lines.len() - 5];
            let heads = mid.iter().filter(|l| marks.contains(l.trim())).count();
            let (mut cut, mut kept) = (0, 0);
            for (i, l) in mid.iter().enumerate() {
                if failed && kept < 3 && ERR.is_match(l) || heads <= 2 && marks.contains(l.trim()) {
                    if cut > 0 {
                        more(self, cut, &mut head);
                        cut = 0;
                    }
                    emit(self, 3 + i, l, &mut last, &mut head, &mut ud);
                    kept += 1;
                    continue;
                }
                cut += 1;
            }
            if cut > 0 {
                more(self, cut, &mut head);
            }
            let n = lines.len();
            for (i, l) in lines[n - 5..].iter().enumerate() {
                emit(self, n - 5 + i, l, &mut last, &mut head, &mut ud);
            }
            self.cw = cw;
            return;
        }
        for (i, l) in lines.iter().enumerate() {
            if i >= 2000 {
                let l = pad
                    .clone()
                    .and(edge.clone())
                    .and(faint(&format!("… {} more lines", lines.len() - i)));
                self.add("", BG_WELL, l, Txt::new());
                break;
            }
            emit(self, i, l, &mut last, &mut head, &mut ud);
        }
        self.cw = cw;
    }

    pub(crate) fn reset_hl(&mut self) {
        self.hs = HlState::default();
        self.hs_path.clear();
        self.hs_n = 0;
    }

    /// Keeps the highlighter's state only when this line goes on from the
    /// one before in the same file.
    fn carry(&mut self, path: &str, prefix: &str) {
        let n = rush_hl::code::line_no(prefix);
        if path != self.hs_path || n != 0 && self.hs_n != 0 && n != self.hs_n + 1 {
            self.hs = HlState::default();
        }
        self.hs_path = path.to_string();
        self.hs_n = n;
    }

    /// Claude Code's own lines in tool output (a command put in the
    /// background, the folder it's left in) as short notes (shell.go:633).
    fn notices(&mut self, s: &str, indent: usize) -> String {
        const BG: &str = "Command running in background with ID: ";
        const WRITTEN: &str = "Output is being written to: ";
        const NOTIFIED: &str = ". You will be notified";
        const CWD: &str = "Session cwd remains ";
        if !s.contains(BG) && !s.contains(CWD) {
            return s.to_string();
        }
        let mut rest = Vec::new();
        for l in s.split('\n') {
            let t = l.trim();
            if let Some(after) = t.strip_prefix(BG) {
                let (id, after) = after.split_once('.').unwrap_or((after, ""));
                if let Some(row) = self.o.tasks.get(id) {
                    // What rush knows of it as it runs, in place of the
                    // note and its file.
                    let w = self.cw.saturating_sub(indent + 1);
                    let row = Txt(row.spans.clone()).truncate(w, &Txt::raw("…"));
                    let pl = self.sp(indent - 1).and(dim("↳ ")).and(row);
                    self.add("", Color::Default, pl, Txt::new());
                    continue;
                }
                let pl = self
                    .sp(indent - 1)
                    .and(dim(&format!("↳ running in the background · {id}")));
                self.add("", Color::Default, pl, Txt::new());
                if let Some((_, p)) = after.split_once(WRITTEN) {
                    let p = p.split(NOTIFIED).next().unwrap_or(p);
                    let p = p.trim().trim_end_matches('.');
                    let pad = self.sp(indent - 1);
                    let w = self.cw.saturating_sub(indent + 3);
                    self.add_rows(Color::Default, pad, Txt::raw("  "), faint(p), w, 2);
                }
            } else if let Some(dir) = t.strip_prefix(CWD) {
                let dir = dir.trim();
                if dir.trim_end_matches('/') != self.p.cwd.trim_end_matches('/') {
                    let l = self
                        .sp(indent - 1)
                        .and(faint(&format!("cwd {}", self.p.rel(dir))));
                    self.add("", Color::Default, l, Txt::new());
                }
            } else {
                rest.push(l);
            }
        }
        rest.join("\n")
    }

    /// An edit's change in its box (draw/diffbox.rs): a long one shows its
    /// first rows until opened, whole in verbose or opened by hand.
    fn diff(&mut self, id: StepId, indent: usize) -> bool {
        let r = self.step_ref(self.s.step(id));
        let all = format!("{r}:all");
        self.diff_box(&diffbox::BoxSpec {
            ids: &[id],
            indent,
            head_ref: "",
            fold_ref: &r,
            all_ref: &all,
            bare: false,
            note: "",
            counts: None,
            cap: DIFF_CAP,
            whole: self.o.verbose || self.force_open,
        })
    }

    /// One added or removed line at number n, the words that changed from
    /// its pair a step brighter (render.go:4041).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn diff_line(
        &mut self,
        pad: Txt,
        w: usize,
        lg: Option<&'static Lang>,
        st: &mut HlState,
        sign: char,
        n: usize,
        code: &str,
        pair: &str,
        paired: bool,
    ) {
        // Marked, tabs are drawn as →, so they're kept (render.go:4003).
        let marked = super::code::show_whitespace();
        let (body, other) = if marked {
            (code.to_string(), pair.to_string())
        } else {
            (expand_tabs(code), expand_tabs(pair))
        };
        let (bg, hi, mark) = if sign == '-' {
            (BG_DEL, BG_DEL_HI, minus_sign())
        } else {
            (BG_ADD, BG_ADD_HI, plus_sign())
        };
        let mut em = None;
        if paired && let Some((from, to)) = rush_hl::code::changed(&body, &other) {
            em = Some(Emph { from, to, on: hi });
        }
        let hl = super::code::paint_code(lg, st, &body, C_TEXT, em, marked);
        for (i, r) in self.code_rows(&hl, w, 6).into_iter().enumerate() {
            let t = if i == 0 {
                pad.clone()
                    .and(faint(&format!("{n:>5} ")))
                    .and(mark.clone())
                    .and_raw(" ")
                    .and(r)
            } else {
                pad.clone().and(blanks(8)).and(r)
            };
            self.add("", bg, t, Txt::new());
            if i > 0 {
                self.wrapped();
            }
        }
    }

    /// Lets a block whose lines don't fit use the pane's whole width; the
    /// caller puts cw back (render.go:4082).
    pub(crate) fn widen(&mut self, lines: &[&str], lead: usize) {
        if self.cw >= self.o.width {
            return;
        }
        for l in lines {
            if l.len() + 3 * l.matches('\t').count() + lead <= self.cw {
                continue;
            }
            if width(&expand_tabs(l)) + lead > self.cw {
                self.cw = self.o.width;
                break;
            }
        }
    }

    pub(crate) fn code_rows(&self, s: &Txt, w: usize, most: usize) -> Vec<Txt> {
        code_rows(s, w, most, self.o.verbose && !self.nowrap)
    }

    /// body after pad and lead, wrapped to w with the rows it carries on to
    /// under its start (render.go:4099).
    pub(crate) fn add_rows(
        &mut self,
        bg: Color,
        pad: Txt,
        lead: Txt,
        body: Txt,
        w: usize,
        most: usize,
    ) {
        let lw = lead.width();
        for (i, r) in self.code_rows(&body, w, most).into_iter().enumerate() {
            if i == 0 {
                let l = pad.clone().and(lead.clone()).and(r);
                self.add("", bg, l, Txt::new());
                continue;
            }
            let l = pad.clone().and(blanks(lw)).and(r);
            self.add("", bg, l, Txt::new());
            self.wrapped();
        }
    }

    /// add_rows for output on a rail: the rows a line carries on to hang on
    /// a dotted rail two cells in (render.go:4115).
    #[allow(clippy::too_many_arguments)]
    fn hang_rows(
        &mut self,
        bg: Color,
        pad: Txt,
        edge: Txt,
        lead: Txt,
        body: Txt,
        w: usize,
        most: usize,
    ) {
        // A shell step's output carries on at its gutter: no hang.
        if self.shell.is_some() {
            let all = lead.and(body);
            for (i, r) in self.code_rows(&all, w, most).into_iter().enumerate() {
                let l = pad.clone().and(edge.clone()).and(r);
                self.add("", bg, l, Txt::new());
                if i > 0 {
                    self.wrapped();
                }
            }
            return;
        }
        let w = w.saturating_sub(lead.width());
        if body.width() <= w {
            let l = pad.and(edge).and(lead).and(body);
            self.add("", bg, l, Txt::new());
            return;
        }
        let lw = lead.width();
        for (i, r) in self
            .code_rows(&body, w.saturating_sub(2), most)
            .into_iter()
            .enumerate()
        {
            if i == 0 {
                let l = pad.clone().and(edge.clone()).and(lead.clone()).and(r);
                self.add("", bg, l, Txt::new());
                continue;
            }
            let l = pad.clone().and(faint("┊")).and(blanks(lw + 2)).and(r);
            self.add("", bg, l, Txt::new());
            self.wrapped();
        }
    }

    /// Auto mode's refusal as a card under its step (denied.go:31).
    fn denial(&mut self, id: StepId, indent: usize) {
        let st = self.s.step(id);
        let Some(why) = classified(st) else { return };
        let room = self.cw.min(CAP_ROW) as isize - indent as isize - 4;
        if room < 24 {
            return;
        }
        let room = (room as usize).min(72);
        let mut head = paint(C_YELLOW, "⊘")
            .and_raw(" ")
            .and(paint(C_YELLOW.bold(), "auto mode blocked this"));
        let mut rows = Vec::new();
        let category = !why.is_empty() && !why.contains(['.', ',', '(']) && why.len() <= 40;
        if category {
            head.push(faint(" · "));
            head.push(text(&why));
        } else if why.contains("transient") {
            rows = vec![dim("the classifier errored, and blocked to be safe")];
        } else if !why.is_empty() && why != "Blocked by classifier" {
            rows = wrap(&dim(&why), room);
        }
        let foot = if why.contains("transient") {
            dim("retrying often gets through")
        } else {
            dim("a permission rule allows it")
        };
        if rows.is_empty() {
            rows = vec![dim(
                "Claude was told to find a safer way, or stop and ask you",
            )];
        }
        self.card("", indent, head, Txt::new(), rows, foot, room, C_WARN_Q);
    }
}

/// What a retried request says: why, which attempt of how many, and when
/// the next is (render.go:1325 retryWords).
pub(crate) fn retry_words(r: &rush_core::event::Retry, since: Ms) -> String {
    let why = match r.status {
        529 => "the API is overloaded".to_string(),
        429 => "rate limited".to_string(),
        0 => "no answer from the API".to_string(),
        n if n >= 500 => format!("the API failed ({n})"),
        n if r.err.is_empty() => format!("error {n}"),
        _ => r.err.clone(),
    };
    let mut s = format!("retrying · {why} · attempt {}", r.attempt);
    if r.max > 0 {
        s.push_str(&format!(" of {}", r.max));
    }
    let left = r.delay.as_millis() as Ms - since;
    if left > 1000 {
        s.push_str(&format!(" · next in {}", dur((left + 500) / 1000 * 1000)));
    }
    s
}

/// Joins the refs in a row's owner.
pub const OWNER_SEP: &str = "\x00";

/// Whether a line, trimmed, is nothing or just the spine's glyph.
pub(crate) fn trimmed_is(l: &Line, spine: &str) -> bool {
    let mut seen = String::new();
    for s in &l.spans {
        let t = s.text.trim();
        if t.is_empty() {
            continue;
        }
        seen.push_str(t);
        if seen.len() > spine.len() {
            return false;
        }
    }
    seen == spine
}

/// Sets the cell at col of a drawn row to a faint rail glyph.
fn put_rail(l: &mut Line, col: usize, g: &str) {
    let t = Txt(std::mem::take(&mut l.spans));
    let w = t.width();
    let mut t = if w < col + 1 {
        t.and(blanks(col + 1 - w))
    } else {
        t
    };
    let at = t.skip(col);
    let bg = at.0.first().map_or(Color::Default, |s| s.style.bg);
    let mut out = t.take(col);
    out.push(paint(C_FAINT.on(bg), g));
    out.push(t.skip(col + 1));
    t = out;
    l.spans = t.0;
}

/// Drops a blank row that follows another (render.go:476).
pub(crate) fn squeezed(ls: &mut Vec<RenderedLine>) {
    let mut prev = false;
    ls.retain(|l| {
        let blank = l.r#ref.is_empty()
            && l.line
                .spans
                .iter()
                .all(|s| s.text.chars().all(|c| matches!(c, ' ' | '▏' | '│')));
        let drop = blank && prev;
        prev = blank;
        !drop
    });
}

/// Whether a step waits on you.
pub(crate) fn waiting(s: &Session, t: &Turn) -> bool {
    t.steps
        .iter()
        .any(|&id| s.step(id).status == Status::Waiting)
}

pub(crate) const SPAWN_SHOWN: usize = 4;

/// The most lines of a running script drawn under its row before enter
/// opens it.
const PEEK_LINES: usize = 6;

/// How long a turn that has produced nothing is quiet before it's said to
/// wait on a task in the background.
const HELD_AFTER: Ms = 30_000;

/// A command by its first words, for a row that names it in passing:
/// past a cd, its first line, cut to w cells.
fn command_words(cmd: &str, w: usize) -> String {
    let c = drop_cd(cmd.trim()).trim();
    truncate_cells(&one_line(c.lines().next().unwrap_or("")), w)
}

fn dots_bar(frac: f64, w: usize, tick: usize) -> Txt {
    let at = (tick % (w + 3)) as isize;
    let fill = (frac * w as f64) as isize;
    let mut t = Txt::new();
    for i in 0..w as isize {
        if frac >= 0.0 && i < fill || frac < 0.0 && i <= at && i > at - 3 {
            t.push(paint(C_ORANGE, "▰"));
        } else {
            t.push(faint("▱"));
        }
    }
    t
}

/// What an error the agent stopped on is, and what gets past it
/// (errcard.go:31, without the provider's kinds).
fn err_advice(err: &str) -> (&'static str, &'static str) {
    let t = err.to_lowercase();
    if t.trim() == "during execution" || t.contains("error_during_execution") {
        return (
            "Claude Code couldn't run the turn",
            "it said no more than that; after a login switch it's often the conversation not where it looked · send a message to try again",
        );
    }
    if t.contains("failed to resume session") || t.contains("no conversation found") {
        return (
            "Claude Code wouldn't open this conversation",
            "it's kept as it was, and your message wasn't read; fix what it names, then send a message to try again",
        );
    }
    if t.contains("exited mid-turn") {
        return (
            "The agent stopped mid-turn",
            "your next message starts it again where it left off",
        );
    }
    (
        "The turn stopped on an error",
        "your next message picks it up",
    )
}

fn group_words(name: &str, n: usize) -> String {
    match name {
        "read" => format!("read {}", plural(n, "file")),
        "edit" | "multiedit" => format!("edited {}", plural(n, "file")),
        "write" => format!("wrote {}", plural(n, "file")),
        "search" if n == 1 => "searched".into(),
        "search" => format!("searched {n} times"),
        "fetch" => format!("fetched {}", plural(n, "page")),
        "web search" => "searched the web".into(),
        _ if n > 1 => format!("{name} ×{n}"),
        _ => name.to_string(),
    }
}

/// Whether a step is left out of the conversation: its plan (drawn as a
/// card), and a harness loading a tool before it calls it (tool_load).
pub(crate) fn hidden(st: &Step) -> bool {
    always_hidden(st) || tool_load(st)
}

/// Claude Code loading a tool's schema, or looking one up, before it
/// calls it (ToolSearch): noise beside the call that follows, so every
/// view but Trail, which accounts for the time, leaves it out. One that
/// failed shows.
pub(crate) fn tool_load(st: &Step) -> bool {
    &*st.tool == "ToolSearch" && st.status != Status::Failed
}

/// Whether a step is left out of every view.
pub(crate) fn always_hidden(st: &Step) -> bool {
    st.kind == Kind::Todo
        || matches!(
            &*st.tool,
            "TaskCreate" | "TaskUpdate" | "TaskList" | "TaskGet"
        )
}

pub(crate) fn message_tool(t: &str) -> bool {
    matches!(t, "SendMessage" | "SubagentHandback" | "PushNotification")
}

fn stop_tool(t: &str) -> bool {
    t == "TaskStop" || t == "KillShell"
}

pub(crate) fn thumbable(path: &str) -> bool {
    let ext = path
        .rsplit_once('.')
        .map(|x| x.1.to_ascii_lowercase())
        .unwrap_or_default();
    path.contains('.') && matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp")
}

pub(crate) fn glyph_for(st: &Step) -> &'static str {
    if super::spawn::tool_run(st).is_some() {
        return "⇉"; // an agent a spawn_agent call ran (glyphFor)
    }
    match st.kind {
        Kind::Shell => "$",
        Kind::Edit | Kind::Write | Kind::Notebook | Kind::Delete | Kind::Move => "✎",
        Kind::Read => "◧",
        Kind::Search | Kind::Glob => "⌕",
        Kind::Subagent => "⇉",
        Kind::Fetch | Kind::WebSearch => "↗",
        _ => match &*st.tool {
            "Artifact" => "◆",
            "Skill" | "SlashCommand" => "✦",
            t if t.ends_with("__show") => "◇",
            _ => "•",
        },
    }
}

pub(crate) fn glyph_color(g: &str) -> Txt {
    match g {
        "⇉" => paint(C_HELPER, g),
        "◧" | "↗" => paint(C_BLUE, g),
        "⌕" => paint(C_YELLOW, g),
        "✎" | "✦" => paint(C_ORANGE, g),
        _ => faint(g),
    }
}

fn count_lines(s: &str) -> usize {
    let s = s.trim_end_matches('\n');
    if s.trim().is_empty() {
        return 0;
    }
    s.matches('\n').count() + 1
}

/// The line of a script fed on stdin a traceback names, innermost frame
/// last, and the line that says what went wrong (codedoc.go:49).
fn stdin_fault(out: &str) -> (usize, String) {
    static AT: LazyLock<Regex> =
        LazyLock::new(|| re(r#"(?m)(?:File "<stdin>", line |^-:|at - line |\[stdin\]:)(\d+)"#));
    static SAYS: LazyLock<Regex> =
        LazyLock::new(|| re(r"^(?:\w+\.)*\w*(?:Error|Exception|Interrupt|Exit)\b.*"));
    let Some(line) = AT
        .captures_iter(out)
        .last()
        .and_then(|m| m[1].parse::<usize>().ok())
        .filter(|&n| n > 0)
    else {
        return (0, String::new());
    };
    let says = out
        .split('\n')
        .map(str::trim)
        .rfind(|l| SAYS.is_match(l))
        .unwrap_or("");
    (line, says.to_string())
}

pub(crate) fn bash_out(st: &Step, o: &Output) -> String {
    if !o.stdout.is_empty() || !o.stderr.is_empty() {
        return format!("{}\n{}", o.stdout, o.stderr);
    }
    st.output.to_string()
}

static BLOCKED: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?s)<tool_use_error>\s*Blocked:?\s*(.*?)(?:</tool_use_error>|$)"));

fn blocked(st: &Step) -> bool {
    st.status == Status::Failed && BLOCKED.is_match(&st.output)
}

/// Why auto mode's classifier refused a step, if it did (denied.go:13).
pub(crate) fn classified(st: &Step) -> Option<String> {
    static CLASSIFIER: LazyLock<Regex> = LazyLock::new(|| {
        re(
            r"(?s)denied by the Claude Code auto mode classifier\.\s*Reason:\s*(.*?)\.?\s*(?:If you have other tasks|IMPORTANT:|$)",
        )
    });
    if st.status != Status::Denied && st.status != Status::Failed {
        return None;
    }
    let out = st
        .output
        .replace("<tool_use_error>", "")
        .replace("</tool_use_error>", "");
    let m = CLASSIFIER.captures(&out)?;
    let mut why = m[1].trim().to_string();
    if why.starts_with('[') && why.ends_with(']') {
        why = why[1..why.len() - 1].trim().to_string();
    }
    Some(why)
}

/// A read's output without the line numbers before each line.
pub(crate) fn unnumbered(s: &str) -> String {
    s.split('\n')
        .map(|l| {
            let (n, path) = rush_hl::code::code_prefix(l);
            if n > 0 && path.is_empty() { &l[n..] } else { l }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn md_table(l: &str) -> bool {
    l.trim()
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .trim()
        .starts_with('|')
}

/// A line's indentation kept and each wider gap after it two spaces.
fn squeeze(s: &str) -> String {
    let t = s.trim_start_matches(' ');
    static WIDE: LazyLock<Regex> = LazyLock::new(|| re(r"   +"));
    format!("{}{}", &s[..s.len() - t.len()], WIDE.replace_all(t, "  "))
}

fn input_value(st: &Step) -> serde_json::Value {
    serde_json::from_str(&st.input_json()).unwrap_or(serde_json::Value::Null)
}

fn str_of<'v>(v: &'v serde_json::Value, k: &str) -> &'v str {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("")
}

fn first_value(v: &serde_json::Value) -> String {
    for k in [
        "description",
        "prompt",
        "query",
        "path",
        "url",
        "name",
        "skill",
    ] {
        let s = str_of(v, k);
        if !s.is_empty() {
            return one_line(s);
        }
    }
    String::new()
}

fn stopped_command(st: &Step) -> String {
    let v: serde_json::Value = serde_json::from_str(st.result_json()).unwrap_or_default();
    str_of(&v, "command").trim().to_string()
}

/// The row for one of Claude Code's own tools that has one (messages.go:216).
fn tool_label(st: &Step, v: &serde_json::Value, lbl: &dyn Fn(&str) -> Txt) -> Option<Txt> {
    let g = |s: &str| glyph_color(s).and_raw(" ");
    let msg = || {
        first_non_empty(&[
            str_of(v, "message"),
            str_of(v, "text"),
            str_of(v, "content"),
        ])
        .to_string()
    };
    Some(match &*st.tool {
        "SendMessage" => {
            let to = first_non_empty(&[str_of(v, "to"), str_of(v, "recipient"), "an agent"]);
            let gist = &one_line(str_of(v, "summary")).to_string();
            let m = msg();
            g("→")
                .and(lbl(&format!("to {to}")))
                .and_raw("  ")
                .and(faint(&if gist.is_empty() {
                    one_line(&m)
                } else {
                    gist.clone()
                }))
        }
        "SubagentHandback" => g("↩")
            .and(lbl("reported back"))
            .and_raw("  ")
            .and(faint(&one_line(&msg()))),
        "PushNotification" => g("◉")
            .and(lbl("notified you"))
            .and_raw("  ")
            .and(faint(&one_line(str_of(v, "message")))),
        "ListAgents" => g("⇉").and(lbl("listed agents")),
        "TaskStop" | "KillShell" => {
            let mut what = stopped_command(st);
            if let Some((first, _)) = what.split_once('\n') {
                what = format!("{} …", first.trim());
            }
            if what.is_empty() {
                static TOOK: LazyLock<Regex> = LazyLock::new(|| re(r"task: \S+ \((.*)\)$"));
                if let Some(m) = TOOK.captures(&one_line(&st.output)) {
                    what = m[1].to_string();
                }
            }
            if what.is_empty() {
                what = first_non_empty(&[
                    str_of(v, "task_id"),
                    str_of(v, "shell_id"),
                    "a background task",
                ])
                .to_string();
            }
            g("⏹").and(lbl("stopped ")).and(faint(&what))
        }
        "TaskOutput" | "BashOutput" => g("◔").and(lbl("checked ")).and(faint(first_non_empty(&[
            str_of(v, "task_id"),
            str_of(v, "bash_id"),
            "a background task",
        ]))),
        "Monitor" => {
            let mut what = one_line(str_of(v, "description"));
            if what.is_empty() {
                what = program(first_non_empty(&[str_of(v, "command"), str_of(v, "until")]));
            }
            g("◔").and(lbl("watching ")).and(faint(&what))
        }
        "ScheduleWakeup" => {
            if v.get("stop").and_then(|x| x.as_bool()).unwrap_or(false) {
                return Some(g("◔").and(lbl("ended the loop")));
            }
            let mut l = lbl("wake up");
            if let Some(s) = v.get("delaySeconds").and_then(|x| x.as_f64())
                && s > 0.0
            {
                l = lbl(&format!("wake in {}", dur((s * 1000.0) as Ms)));
            }
            g("◔")
                .and(l)
                .and_raw("  ")
                .and(faint(&one_line(str_of(v, "reason"))))
        }
        "ToolSearch" => {
            let q = str_of(v, "query");
            if let Some(names) = q.strip_prefix("select:") {
                return Some(
                    g("⌕")
                        .and(lbl("loaded "))
                        .and(faint(&names.replace(',', ", "))),
                );
            }
            g("⌕").and(lbl("looked up tools ")).and(faint(&one_line(q)))
        }
        "EnterWorktree" => {
            let p = first_non_empty(&[str_of(v, "path"), str_of(v, "name")]);
            g("⎇")
                .and(lbl("into worktree "))
                .and(faint(base_after_slash(p)))
        }
        "ExitWorktree" => g("⎇")
            .and(lbl("left the worktree"))
            .and_raw("  ")
            .and(faint(str_of(v, "action"))),
        "EnterPlanMode" => g("◇").and(lbl("planning")),
        "ExitPlanMode" => g("◇").and(lbl("has a plan for you")),
        _ => return None,
    })
}

fn base_after_slash(p: &str) -> &str {
    p.rsplit_once('/').map_or(p, |x| x.1)
}

/// How one of Claude Code's own tools came out (messages.go:281).
fn tool_summary(st: &Step) -> Txt {
    if st.status != Status::Ok {
        return Txt::new();
    }
    let r: serde_json::Value = serde_json::from_str(st.result_json()).unwrap_or_default();
    match &*st.tool {
        "ListAgents" => {
            static PEERS: LazyLock<Regex> = LazyLock::new(|| re(r"\((\d+)\):"));
            if !PEERS.is_match(&st.output) {
                return Txt::new();
            }
            let n: usize = PEERS
                .captures_iter(&st.output)
                .map(|m| m[1].parse::<usize>().unwrap_or(0))
                .sum();
            faint(&plural(n, "agent"))
        }
        "ToolSearch" => {
            if let Some(ms) = r.get("matches").and_then(|x| x.as_array()) {
                if ms.is_empty() {
                    return faint("none found");
                }
                if str_of(&input_value(st), "query").starts_with("select:") {
                    return Txt::new();
                }
                return faint(&plural(ms.len(), "tool"));
            }
            Txt::new()
        }
        "Monitor" => {
            if let Some(ms) = r.get("timeoutMs").and_then(|x| x.as_f64())
                && ms > 0.0
            {
                if r.get("persistent")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false)
                {
                    return faint("until stopped");
                }
                return faint(&format!("up to {}", dur(ms as Ms)));
            }
            Txt::new()
        }
        "EnterWorktree" => match r.get("worktreeBranch").and_then(|x| x.as_str()) {
            Some(b) if !b.is_empty() => paint(C_BLUE, b),
            _ => Txt::new(),
        },
        _ => Txt::new(),
    }
}

/// The agent a subagent call put in the background, when what it
/// returned is the harness's note that it did (Claude Code's
/// async_launched result): its id from the result, else from the text
/// ("agentId: a1b2"), "" when neither says. None for any other result.
/// Rust-only.
fn background_agent(st: &Step) -> Option<String> {
    let o = st.out();
    let text = first_non_empty(&[&o.stdout, &o.stderr, &st.output]);
    let r = st.result_json();
    let launched = text.contains("Async agent launched")
        || text.contains("working in the background") && text.contains("notified")
        || r.contains("\"async_launched\"");
    if !launched {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(r).unwrap_or_default();
    if let Some(id) = v.get("agentId").and_then(|x| x.as_str())
        && !id.is_empty()
    {
        return Some(id.to_string());
    }
    static ID: LazyLock<Regex> = LazyLock::new(|| re(r"agentId:\s*([A-Za-z0-9_-]+)"));
    Some(
        ID.captures(text)
            .map(|c| c[1].to_string())
            .unwrap_or_default(),
    )
}

/// A question's answers, each with its question (messages.go:330).
fn answered(st: &Step) -> Option<Vec<(String, String)>> {
    let v = input_value(st);
    let qs: Vec<&str> = v
        .get("questions")?
        .as_array()?
        .iter()
        .map(|q| str_of(q, "question"))
        .collect();
    if qs.is_empty() {
        return None;
    }
    let out = &*st.output;
    let mut at = vec![0usize; qs.len()];
    for (i, q) in qs.iter().enumerate() {
        let from = if i > 0 { at[i - 1] + 1 } else { 0 };
        let n = out.get(from..)?.find(&format!("\"{q}\"=\""))?;
        at[i] = from + n;
    }
    let mut qa = Vec::new();
    for (i, q) in qs.iter().enumerate() {
        let start = at[i] + q.len() + 4;
        let mut seg = out.get(start..).unwrap_or("");
        if i + 1 < at.len() {
            seg = out.get(start..at[i + 1]).unwrap_or("");
        } else if let Some(n) = seg.rfind("\". ") {
            seg = &seg[..n + 1];
        }
        qa.push((
            q.to_string(),
            seg.trim_end_matches([',', ' '])
                .trim_end_matches('"')
                .to_string(),
        ));
    }
    Some(qa)
}

// ---- what you said, in rows ----

static ATTACH: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"\[Image #\d+[^\]]*\]|\[image: [^\]]+\]|\[(?:[Pp]asted text )?#(\d+) (?:· )?(?:\+\d+ lines|\d+ lines?(?:: [^\]\n]*)?)\]",
    )
});

/// An attachment as one dim line shows it, and where clicking it goes
/// under the message: "" for the message itself (userbox.go:248 chip).
struct Chip {
    shown: String,
    href: String,
}

/// A chip for what you attached, without the brackets (userbox.go:252).
fn chip_of(m: &str) -> Chip {
    let chip = |shown: String, href: String| Chip { shown, href };
    if let Some(rest) = m.strip_prefix("[image: ") {
        return chip(
            format!("▣ {}", image_label(rest.trim_end_matches(']'))),
            String::new(),
        );
    }
    if m.starts_with("[Image") {
        let n = MESSAGE_IMAGE
            .captures(m)
            .and_then(|c| c.get(1))
            .map_or("", |g| g.as_str());
        return chip(
            format!("▣ {}", m.trim_matches(['[', ']'])),
            format!("/image/{n}"),
        );
    }
    chip(format!("▤ {}", m.trim_matches(['[', ']'])), String::new())
}

/// An image marker in a message: [Image #2] and the like (render.go:4255
/// messageImageRe).
static MESSAGE_IMAGE: LazyLock<Regex> = LazyLock::new(|| re(r"\[Image #(\d+)[^\]]*\]"));

/// A paste's chip in a message (pastechip.go:50 PasteChipRe).
static PASTE_CHIP: LazyLock<Regex> = LazyLock::new(|| {
    re(r"\[(?:[Pp]asted text )?#(\d+) (?:· )?(?:\+\d+ lines|\d+ lines?(?:: [^\]\n]*)?)\]")
});

/// Your words with each paste and image chip in them opening the message
/// (rush:message/<ref>, an image its tab: /image/<n>) when clicked
/// (render.go:4246 messageLinks). Read from the chips styled_ask drew:
/// their words are the marker's without its brackets.
fn message_links(mut t: Txt, r: &str) -> Txt {
    let mut i = 0;
    while i + 1 < t.0.len() {
        let g = t.0[i].text.as_str();
        if (g == "▣ " || g == "▤ ") && t.0[i].style.link.is_none() {
            let marker = format!("[{}]", t.0[i + 1].text);
            let url = if g == "▣ " {
                MESSAGE_IMAGE
                    .captures(&marker)
                    .filter(|c| c.get(0).is_some_and(|m| m.len() == marker.len()))
                    .map(|c| format!("rush:message/{r}/image/{}", &c[1]))
            } else {
                PASTE_CHIP
                    .find(&marker)
                    .filter(|m| m.len() == marker.len())
                    .map(|_| format!("rush:message/{r}"))
            };
            if let Some(u) = url {
                let l = rush_core::text::Link::to(&u);
                t.0[i].style.link = l;
                t.0[i + 1].style.link = l;
                i += 1;
            }
        }
        i += 1;
    }
    t
}

/// Chips laid out dim, as many to a row as fit in w, each opening the
/// message, or its image, when clicked (userbox.go:281 chipRows).
fn chip_rows(r: &str, chips: &[Chip], w: usize) -> Vec<Txt> {
    let mut rows = Vec::new();
    let mut row = Txt::new();
    let mut n = 0;
    for c in chips {
        let cw = width(&c.shown);
        if n > 0 && n + 3 + cw > w {
            rows.push(std::mem::take(&mut row));
            n = 0;
        }
        if n > 0 {
            row.push(Txt::raw("   "));
            n += 3;
        }
        let shown = dim(&c.shown).truncate(w, &Txt::raw("…"));
        row.push(super::markdown::linked(
            shown,
            &format!("rush:message/{r}{}", c.href),
        ));
        n += cw.min(w);
    }
    if n > 0 {
        rows.push(row);
    }
    rows
}

/// Your words wrapped to w, one paragraph a line (userbox.go:21).
fn ask_rows(ask: &str, w: usize, style: impl Fn(&str) -> Txt) -> Vec<Txt> {
    let mut rows: Vec<Txt> = Vec::new();
    for (i, l) in ask.trim().split('\n').enumerate() {
        let l = l.trim();
        if l.is_empty() {
            if i > 0 && rows.last().is_some_and(|r| !r.is_empty()) {
                rows.push(Txt::new());
            }
            continue;
        }
        rows.extend(wrap(&style(&one_line(l)), w));
    }
    rows
}

static PASTED: LazyLock<Regex> = LazyLock::new(|| {
    re(r#"(?s)\s*<pasted_content(?: id="[^"]*")?>\n?(.*?)\n?</pasted_content(?: id="[^"]*")?>\s*"#)
});

/// A message split at the pastes Claude Code marks in it.
fn paste_parts(s: &str) -> Vec<(String, bool)> {
    if !s.contains("<pasted_content") {
        return vec![(s.to_string(), false)];
    }
    let mut out = Vec::new();
    let mut at = 0;
    for m in PASTED.captures_iter(s) {
        let all = m.get(0).unwrap();
        if all.start() > at {
            out.push((s[at..all.start()].to_string(), false));
        }
        out.push((m[1].to_string(), true));
        at = all.end();
    }
    if at < s.len() || out.is_empty() {
        out.push((s[at..].to_string(), false));
    }
    out
}

/// A paste as text: a dim label, then its lines, all of them when they're
/// few, else the first and a link that opens the message (userbox.go:203).
fn paste_rows(r: &str, text: &str, w: usize) -> Vec<Txt> {
    const FULL: usize = 15;
    const HEAD: usize = 12;
    let t = text.replace('\r', "");
    let mut lines: Vec<String> = t.trim().split('\n').map(String::from).collect();
    let bordered = lines
        .iter()
        .filter(|l| l.trim_start_matches(' ').starts_with('│'))
        .count();
    let strip = bordered * 2 > lines.len();
    for l in &mut lines {
        let mut x = l.clone();
        if strip {
            x = x
                .trim_start_matches([' ', '│'])
                .trim_end_matches([' ', '│'])
                .to_string();
        }
        *l = expand_tabs(&x).trim_end_matches(' ').to_string();
    }
    let mut more = 0;
    if lines.len() > FULL {
        more = lines.len() - HEAD;
        lines.truncate(HEAD);
    }
    let mut label = "▤ pasted".to_string();
    if more > 0 {
        label = format!("{label} · {}", plural(lines.len() + more, "line"));
    }
    let mut rows = vec![dim(&label)];
    for l in &lines {
        if l.is_empty() {
            rows.push(Txt::new());
            continue;
        }
        rows.extend(wrap(&sub(l), w));
    }
    if more > 0 {
        rows.push(super::markdown::linked(
            dim(&format!("… {more} more lines · click to show all")),
            &format!("rush:message/{r}"),
        ));
    }
    rows
}

/// Your words with what acts singled out: slash commands and @files in
/// bold white, image and paste markers as chips, links underlined
/// (render.go:1739).
pub(crate) fn styled_ask(s: &str, base: Style) -> Txt {
    if let Some(cmd) = s.strip_prefix("! ") {
        let mut t = paint(C_WHITE.bold(), "$ ");
        for x in quiet_tokens(cmd) {
            t.push(x);
        }
        return t;
    }
    static SPECIAL: LazyLock<Regex> = LazyLock::new(|| {
        re(
            r"\[Image #\d+\]|\[image: [^\]]+\]|\[(?:[Pp]asted text )?#\d+ [^\]\n]*lines?[^\]\n]*\]|https?://[^\s)>\]]+|(^|\s)/[a-z][\w:-]*(?:$|[\s.,;:!?)])|@[\w./-]+",
        )
    });
    let mut out = Txt::new();
    let mut last = 0;
    let special = s.contains(['[', '/', '@']);
    for m in SPECIAL.find_iter(if special { s } else { "" }) {
        let x = m.as_str();
        if x.starts_with("http") {
            continue; // inline links it
        }
        out.push(super::markdown::inline(&s[last..m.start()], base));
        if let Some(rest) = x.strip_prefix("[image: ") {
            out.push(paint(C_BLUE, "▣ "));
            out.push(paint(C_TEXT, &image_label(rest.trim_end_matches(']'))));
        } else if x.starts_with("[Image") {
            out.push(paint(C_BLUE, "▣ "));
            out.push(paint(C_TEXT, x.trim_matches(['[', ']'])));
        } else if x.starts_with("[Pasted") || x.starts_with("[pasted") || x.starts_with("[#") {
            out.push(paint(C_BLUE, "▤ "));
            out.push(paint(C_TEXT, x.trim_matches(['[', ']'])));
        } else if let Some((tag, rest)) = agent_tag_in(x) {
            out.push(tag);
            out.push(Txt::raw(rest));
        } else {
            out.push(paint(C_WHITE.bold(), x));
        }
        last = m.end();
    }
    out.push(super::markdown::inline(&s[last..], base));
    out.over(base)
}

/// An @word naming an agent, as its tag and what follows the tag (the
/// dots and dashes ending a sentence), render.go:1832.
fn agent_tag_in(x: &str) -> Option<(Txt, &str)> {
    let tag = x.strip_prefix('@')?;
    let tag = &x[..1 + tag.trim_end_matches(['.', '/', '-']).len()];
    if tag.contains(['.', '/']) {
        return None;
    }
    let h = crate::handles::handle_of(tag)?;
    Some((crate::handles::agent_tag(&h, tag), &x[tag.len()..]))
}

/// The working line's head: the spinner at tick, what the agent is doing
/// and, when known, how long it's been at it (render.go:1131).
fn live_head_txt(tick: usize, verb: &str, took: Option<&str>) -> Txt {
    let mut head = paint(C_ORANGE.bold(), &format!("{} {verb}…", spin(tick)));
    if let Some(s) = took {
        head.push_str("  ", Style::default());
        head.push(paint(C_ORANGE, s));
    }
    head
}

/// The working line's head as a session's conversation draws it under a
/// running turn: the one look a list row's short form takes too.
pub fn live_head(tick: usize, verb: &str, took: Option<&str>) -> Line {
    live_head_txt(tick, verb, took).into_line()
}

/// Each paste in a message as the chip it was in the box.
pub fn fold_pastes(s: &str) -> String {
    if !s.contains("<pasted_content") {
        return s.trim().to_string();
    }
    let mut n = 0;
    let out = PASTED.replace_all(s, |c: &regex::Captures| {
        n += 1;
        format!(" {} ", paste_chip(n, &c[1]))
    });
    out.trim().to_string()
}

/// Each paste Claude Code marks in s, the text between <pasted_content>
/// tags, replaced with what f makes of it (render.go:1855 EachPaste).
pub fn each_paste(s: &str, mut f: impl FnMut(&str) -> String) -> String {
    if !s.contains("<pasted_content") {
        return s.to_string();
    }
    PASTED
        .replace_all(s, |c: &regex::Captures| format!(" {} ", f(&c[1])))
        .into_owned()
}

/// A paste as its chip: number, lines, how it starts and ends.
pub fn paste_chip(n: usize, text: &str) -> String {
    let lines = text.trim_end_matches('\n').matches('\n').count() + 1;
    let unit = if lines == 1 { "line" } else { "lines" };
    let flat: Vec<char> = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| *c != '[' && *c != ']')
        .collect();
    const EACH: usize = 8;
    let mut preview: String = flat.iter().collect();
    if flat.len() > 2 * EACH + 3 {
        let mut start = &flat[..EACH];
        let mut end = &flat[flat.len() - EACH..];
        for i in (0..start.len()).rev() {
            if start[i] == ' ' && i >= EACH / 2 {
                start = &start[..i];
                break;
            }
        }
        if let Some(i) = end.iter().position(|c| *c == ' ')
            && end.len() - i > EACH / 2
        {
            end = &end[i + 1..];
        }
        preview = format!(
            "{} … {}",
            start.iter().collect::<String>().trim(),
            end.iter().collect::<String>().trim()
        );
    }
    if preview.is_empty() {
        return format!("[pasted text #{n} · {lines} {unit}]");
    }
    format!("[pasted text #{n} · {lines} {unit}: {preview}]")
}

/// The images sent with a message, to draw: those it held, by where rush
/// keeps each, else its files (SentImages, picture.go:172).
fn sent_images(held: &[crate::model::Picture], paths: &[Box<str>]) -> Vec<String> {
    if !held.is_empty() {
        return held.iter().map(|p| p.path.to_string()).collect();
    }
    paths.iter().map(|p| p.to_string()).collect()
}

/// A turn's images by name: their files, or Image #1, #2.
fn image_names(images: &[Box<str>]) -> Vec<String> {
    images
        .iter()
        .enumerate()
        .map(|(i, im)| {
            if im.is_empty() || &**im == "image" {
                format!("Image #{}", i + 1)
            } else {
                image_label(im)
            }
        })
        .collect()
}

/// An image file's name for a chip, a screenshot's cut to its time.
pub fn image_label(path: &str) -> String {
    static SHOT: LazyLock<Regex> = LazyLock::new(|| {
        re(r"^(?:Screenshot|Screen Shot|CleanShot) \d{4}-\d{2}-\d{2} at (.+)\.(?i:png|jpe?g)$")
    });
    static CLIP: LazyLock<Regex> =
        LazyLock::new(|| re(r"^clipboard-\d{8}-(\d{2})(\d{2})\d{2}(?:\.\d+)?\.png$"));
    let name = base_name(path);
    if let Some(m) = SHOT.captures(&name.replace('\u{202f}', " ")) {
        return format!("screenshot {}", &m[1]);
    }
    if let Some(m) = CLIP.captures(name) {
        return format!("screenshot {}:{}", &m[1], &m[2]);
    }
    name.to_string()
}

/// An image Claude points at, as ▣ and its name.
fn image_chip(alt: &str, src: &str) -> Txt {
    let name = base_name(src);
    let alt = if alt.is_empty() { name } else { alt };
    let mut chip = paint(C_BLUE, "▣ ").and(paint(C_TEXT, alt));
    if name != alt {
        chip.push(paint(C_DIM, &format!(" {name}")));
    }
    // It opens the image when clicked (render.go:1999).
    match super::markdown::link_target(src) {
        Some(u) => super::markdown::linked(chip, &u),
        None => chip,
    }
}

/// What a turn no message started says in its place.
fn unasked(t: &Turn) -> &str {
    if !t.cause.is_empty() {
        &t.cause
    } else if t.n == 1 {
        "continued from earlier"
    } else {
        "woke up without a message"
    }
}

/// What a turn rush started says in place of its words to the agent.
fn rush_ask(t: &Turn) -> String {
    // Emeritus: the nudge to hand over, a handover rolled back, a retire
    // waiting on tasks, and a successor's start.
    if let Some(said) = crate::emeritus::said(&t.prompt) {
        return said;
    }
    if let Some(took) = crate::emeritus::took_over(&t.prompt) {
        return format!("took over from {} as it retired (Emeritus)", took.from);
    }
    if t.prompt
        .starts_with("continue: you're on another account now, with room")
    {
        return "moved to an account with room · carrying on".into();
    }
    if let Some(rest) = t
        .prompt
        .strip_prefix("Your previous run stopped with a provider error (")
    {
        let why = rest.split(')').next().unwrap_or("");
        return format!("provider error ({why}) · trying again");
    }
    String::new()
}

/// A subagent run's row label: what it was asked, then, quieter, what
/// runs it (spawn.go:657, runLabel).
pub(crate) fn run_label(task: &str, tag: &str, lbl: impl Fn(&str) -> Txt) -> Txt {
    if task.is_empty() {
        return lbl(tag);
    }
    if tag.is_empty() {
        return lbl(task);
    }
    lbl(task).and(faint(&format!(" · {tag}")))
}

/// How many rows a folded message card shows, the last EXCHANGE_TAIL of
/// them its end (exchange.go:142).
const EXCHANGE_FOLD: usize = 5;
const EXCHANGE_TAIL: usize = 2;

/// What a message card shows of text: rush's news of a pull request as it
/// reads, and a result without the "Codex (agent 2b3cbe11) finished:" its
/// card's top edge already says (exchange.go:142).
fn exchange_body(e: &Exchange, text: &str) -> String {
    let text = text.trim();
    if let Some((pr, rest)) = pr_news_parts(text) {
        let mut head = format!("**{pr}**");
        let mut rest = rest;
        if let Some(after) = rest.strip_prefix("New since rush last told you:\n") {
            let (first, more) = after.split_once('\n').unwrap_or((after, ""));
            head.push_str(" · ");
            head.push_str(first.strip_prefix("- ").unwrap_or(first));
            rest = more.trim();
        }
        return format!("{head}\n\n{rest}").trim().to_owned();
    }
    if e.phase != "result" {
        return text.to_owned();
    }
    match text.split_once('\n') {
        Some((first, rest)) if first.contains("(agent ") && first.ends_with(") finished:") => {
            rest.trim().to_owned()
        }
        _ => text.to_owned(),
    }
}

/// Whether it's a result an agent handed back to this one.
pub(crate) fn agent_result(it: &Item) -> bool {
    matches!(it, Item::Exchange(x) if x.exchange.direction != "sent"
        && x.exchange.phase == "result"
        && pr_news_parts(&x.exchange.text).is_none())
}

/// Whether two items are drawn as one, at the first of their run.
pub(crate) fn one_run(a: &Item, b: &Item) -> bool {
    (pr_news(a) && pr_news(b)) || (agent_result(a) && agent_result(b))
}

/// Whether an item is rush's news of a pull request (rush pr follow).
pub(crate) fn pr_news(it: &Item) -> bool {
    matches!(it, Item::Exchange(x) if pr_news_parts(&x.exchange.text).is_some())
}

/// What one piece of PR news says happened, in a word or two, and how
/// it's coloured: how the pull request stands when it's settled (merged,
/// ready), else the first new thing to do (failed, conflict).
fn news_word(text: &str) -> (String, Style) {
    let body = pr_news_parts(text).map_or(text, |(_, b)| b);
    let verdict = body
        .lines()
        .find_map(|l| l.trim().strip_prefix("VERDICT: "))
        .unwrap_or("")
        .trim();
    let settled = match verdict {
        "MERGED" => Some(("merged", C_GREEN)),
        "CLOSED" => Some(("closed", C_DIM)),
        "READY FOR APPROVAL" => Some(("ready", C_GREEN)),
        "MERGEABLE" => Some(("mergeable", C_GREEN)),
        _ => None,
    };
    if let Some((w, c)) = settled {
        return (w.into(), c);
    }
    let first = body
        .strip_prefix("New since rush last told you:\n- ")
        .and_then(|rest| rest.split_whitespace().next());
    match first {
        Some("FAILED") => ("failed".into(), C_RED),
        Some("CANCELLED") => ("cancelled".into(), C_ORANGE),
        Some("CONFLICT") => ("conflict".into(), C_RED),
        Some("BOT") => ("bot finding".into(), C_ORANGE),
        Some("ADDRESS") | Some("CONTESTED") => ("review".into(), C_ORANGE),
        Some("READ") => ("comment".into(), C_ORANGE),
        Some(w) => (w.to_lowercase(), C_ORANGE),
        None => match verdict {
            "WAITING" => ("waiting".into(), C_DIM),
            "" => ("news".into(), C_DIM),
            v => (v.to_lowercase(), C_ORANGE),
        },
    }
}

/// A run of PR news a row a pull request, in the order each first came:
/// its name, how it stands at its last news, and what came before
/// (repeats counted: "failed ×2").
fn news_rows(run: &[&Exchange]) -> Vec<(String, Txt, String)> {
    let mut order: Vec<&str> = Vec::new();
    let mut said: HashMap<&str, Vec<(String, Style)>> = HashMap::new();
    for e in run {
        let pr = pr_news_parts(&e.text).map_or("", |(pr, _)| pr);
        if !said.contains_key(pr) {
            order.push(pr);
        }
        said.entry(pr).or_default().push(news_word(&e.text));
    }
    order
        .into_iter()
        .map(|pr| {
            let mut words = said.remove(pr).unwrap_or_default();
            let (now, c) = words.pop().unwrap_or(("news".into(), C_DIM));
            let mut before: Vec<(String, usize)> = Vec::new();
            for (w, _) in words {
                match before.last_mut() {
                    Some((last, n)) if *last == w => *n += 1,
                    _ => before.push((w, 1)),
                }
            }
            let before = before
                .into_iter()
                .map(|(w, n)| if n > 1 { format!("{w} ×{n}") } else { w })
                .collect::<Vec<_>>()
                .join(", ");
            (pr.to_string(), paint(c, &now), before)
        })
        .collect()
}

/// Who sent a message to whom, each half the room (exchange.go:198).
fn exchange_who(e: &Exchange, width: usize) -> Txt {
    let half = width.saturating_sub(3) / 2;
    exchange_peer_txt(&e.sender, half)
        .and_raw(" ")
        .and(paint(C_BLUE, "→"))
        .and_raw(" ")
        .and(exchange_peer_txt(&e.receiver, half))
}

/// One end of a message: its mark, its name, and the start of its
/// session's id, which tells two sessions of one title apart. The mark is
/// Go's default ◇ until rush-ui hands the renderer agents' logos.
fn exchange_peer_txt(p: &Peer, width: usize) -> Txt {
    let mark = "◇";
    let name = one_line(&p.name);
    let name = first_non_empty(&[&name, &p.kind, "agent"]);
    let id = p.session_id.get(..8).unwrap_or(&p.session_id);
    let mut room = width as isize - width_of(mark) as isize - 1;
    let tail = if !id.is_empty() && room - id.len() as isize > 4 {
        room -= id.len() as isize + 1;
        Txt::raw(" ").and(faint(id))
    } else {
        Txt::new() // too tight: the name first
    };
    let ell = Txt::raw("…");
    Txt::raw(mark)
        .and_raw(" ")
        .and(paint(C_WHITE, name).truncate(room.max(1) as usize, &ell))
        .and(tail)
        .truncate(width, &ell)
}

/// A turn a task woke: its noun and how it ended (render.go:661).
/// The ref of turn r's notice row when it links back to the step whose
/// background task woke it ("t7:woke"): enter or a click there goes to
/// that step (Turn::woke_call). Rust-only.
pub fn woke_ref(r: &str) -> String {
    format!("{r}:woke")
}

fn woke(t: &Turn) -> (&'static str, Txt, bool) {
    let (kind, status) = t.from.split_once(" · ").unwrap_or((&t.from, ""));
    // Its kind as the glyph its rows have elsewhere (Rust-only: Go said
    // "Background agent" and the like in words).
    let noun = match kind {
        "background shell" => "$",
        "background subagent" => "⇉",
        "background workflow" => "◇",
        "monitor" => "◉",
        _ => return ("", Txt::new(), false),
    };
    if t.cause.is_empty() {
        return ("", Txt::new(), false);
    }
    let how = match status {
        "" => Txt::new(),
        "completed" => paint(C_GREEN, "✓ done"),
        "failed" => paint(C_RED, "✗ failed"),
        "stopped" | "killed" => dim("✕ stopped"),
        _ => dim(status),
    };
    (noun, how, true)
}

/// What a task's notice names, without its quotes and the words around
/// them: `Agent "Audio effects" finished` is Audio effects.
fn woke_name(ask: &str) -> String {
    let a = ask.trim();
    match (a.find('"'), a.rfind('"')) {
        (Some(i), Some(j)) if j > i + 1 => a[i + 1..j].to_string(),
        _ => a.to_string(),
    }
}

/// rush's show tool.
/// A drawing shown with rush's show tool, whichever harness called it:
/// part of the reply, not a step.
pub(crate) fn shown(st: &Step) -> bool {
    st.tool.ends_with("__show") && st.status != Status::Failed && drawing(st).is_some()
}

/// The drawing a show step carries, a string a row, blank rows at either
/// end dropped; None while it has none (render.go:4225).
pub fn drawing(st: &Step) -> Option<Vec<String>> {
    let v = input_value(st);
    let d = v.get("drawing")?.as_str()?;
    let d = expand_tabs(&collapse_cr(d));
    let mut rows: Vec<String> = d
        .split('\n')
        .map(|r| r.trim_end_matches(' ').to_string())
        .collect();
    while rows.first().is_some_and(|r| r.trim().is_empty()) {
        rows.remove(0);
    }
    while rows.last().is_some_and(|r| r.trim().is_empty()) {
        rows.pop();
    }
    if rows.is_empty() { None } else { Some(rows) }
}

thread_local! {
    /// Who each message went to, kept while its step stays the same: a
    /// running turn draws again every second, and working it out looks
    /// through every step (Go's stepMemo 'r', messages.go:86). Starts
    /// again past a few thousand.
    static SENT_TO: std::cell::RefCell<HashMap<u64, Rc<str>>> = Default::default();
}

/// recipient, worked out once per step as it stands (stepMemo's key:
/// its status, output, result and children).
fn recipient_kept(s: &Session, st: &Step, to: &str) -> Rc<str> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (
        &*st.id,
        st.status as u8,
        st.output.len(),
        st.result_json().len(),
        st.children.len(),
        to,
    )
        .hash(&mut h);
    let k = h.finish();
    if let Some(v) = SENT_TO.with(|m| m.borrow().get(&k).cloned()) {
        return v;
    }
    let v: Rc<str> = Rc::from(recipient(s, to));
    SENT_TO.with(|m| {
        let mut m = m.borrow_mut();
        if m.len() >= 4096 {
            m.clear();
        }
        m.insert(k, v.clone());
    });
    v
}

/// A session named as the list names it with its codename after
/// (messages.go:80 sentTo); until named, the codename alone.
fn sent_to(to: &str) -> String {
    if let Some(n) = crate::peers::name_of(to) {
        let n = crate::render::style::one_line(&n);
        if !n.is_empty() && n != to {
            // ponytail (messages.go:77): a session renamed after it was
            // named stays so until redrawn.
            let t = Txt::raw(&n).truncate(32, &Txt::raw("…")).plain();
            return format!("{t} ({to})");
        }
    }
    to.to_string()
}

/// Who a message went to: an agent's id shortened, else the name it was
/// sent to (messages.go:33, without the subagents' descriptions).
fn recipient(s: &Session, to: &str) -> String {
    if to.is_empty() {
        return "an agent".into();
    }
    // A subagent this session started: named by what it was asked to do
    // (messages.go:36). Only a call whose JSON names it can match.
    for a in s.steps() {
        if a.kind != Kind::Subagent || !a.result_json().contains(to) && !a.input_json().contains(to)
        {
            continue;
        }
        let r: serde_json::Value = serde_json::from_str(a.result_json()).unwrap_or_default();
        let v = input_value(a);
        if str_of(&r, "agentId") == to || str_of(&v, "name") == to {
            let (mine, its) = (
                one_line(str_of(&v, "description")),
                one_line(str_of(&r, "description")),
            );
            return first_non_empty(&[&mine, &its, to]).to_string();
        }
    }
    // An id, a? then 12 or more hex digits (hexID).
    let hex = |h: &str| {
        h.len() >= 12
            && h.bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    };
    if hex(to) || to.strip_prefix('a').is_some_and(hex) {
        return format!("agent {}", &to[..7]);
    }
    to.to_string()
}

/// How a message went, for its card's foot (messages.go:100).
fn delivery(st: &Step) -> Txt {
    match st.status {
        Status::Running => return paint(C_ORANGE, "sending…"),
        Status::Waiting => return paint(C_YELLOW, "waiting on you"),
        Status::Denied => return dim("not sent"),
        Status::Failed => {
            let m = one_line(
                &st.output
                    .replace("<tool_use_error>", "")
                    .replace("</tool_use_error>", ""),
            );
            let m = m.strip_prefix("Error: ").unwrap_or(&m).to_string();
            return paint(C_RED, if m.is_empty() { "didn't send" } else { &m });
        }
        _ => {}
    }
    let mut r: serde_json::Value = serde_json::from_str(st.result_json()).unwrap_or_default();
    let empty = |r: &serde_json::Value| r.as_object().is_none_or(|o| o.is_empty());
    if empty(&r) {
        r = serde_json::from_str(&st.output).unwrap_or_default();
    }
    let b = |k: &str| r.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
    match &*st.tool {
        "PushNotification" => {
            if b("pushSent") {
                return dim("sent to your phone");
            }
            if b("localSent") {
                return dim("shown in the terminal");
            }
            return Txt::new();
        }
        "SubagentHandback" => return dim("delivered"),
        _ => {}
    }
    if !str_of(&r, "resumedAgentId").is_empty() {
        return dim("woke it up");
    }
    if str_of(&r, "message").contains("next tool round") {
        return dim("read at its next step");
    }
    dim("sent")
}

/// A card's words: its title, then the body's first paragraphs, five rows
/// at most (cards.go:1572).
pub(crate) fn card_text(title: &str, body: &[&str], w: usize) -> Vec<Txt> {
    let mut rows = wrap(&paint(C_WHITE, &one_line(title)), w);
    if rows.len() > 2 {
        let second = rows[1].take(w - 1).and(dim("…"));
        rows.truncate(1);
        rows.push(second);
    }
    let mut paras = Vec::new();
    let mut cur = String::new();
    for l in body {
        if l.trim().is_empty() {
            if !cur.is_empty() {
                paras.push(std::mem::take(&mut cur));
            }
            continue;
        }
        cur = format!("{cur} {}", l.trim()).trim().to_string();
    }
    if !cur.is_empty() {
        paras.push(cur);
    }
    let mut bl = Vec::new();
    for p in paras {
        bl.extend(wrap(&sub(&p), w));
    }
    let left = 5usize.saturating_sub(rows.len());
    if bl.len() > left && left > 0 {
        bl.truncate(left);
        let last = bl.pop().unwrap();
        bl.push(last.take(w - 1).and(dim("…")));
    } else if left == 0 {
        bl.clear();
    }
    rows.extend(bl);
    rows
}

/// rush's envelope of messages queued while the agent worked, each its own
/// (userbox.go:300, host/queue.go:11).
fn queued_messages(text: &str) -> Option<Vec<String>> {
    let (head, rest) = text.split_once("\n\n")?;
    let (count, suffix) = head.split_once(" messages, ")?;
    if suffix != "queued while you worked. Each is its own message; take them in order." {
        return None;
    }
    let n: usize = count.parse().ok()?;
    if !(2..=10000).contains(&n) {
        return None;
    }
    let mut parts = Vec::new();
    let mut rest = rest.to_string();
    for i in 1..=n {
        let marker = format!("[Message {i} of {n}]\n");
        rest = rest.strip_prefix(&marker)?.to_string();
        if i == n {
            parts.push(rest.clone());
            break;
        }
        let next = format!("\n\n[Message {} of {n}]\n", i + 1);
        let (part, after) = rest.split_once(&next)?;
        parts.push(part.to_string());
        rest = format!("[Message {} of {n}]\n{after}", i + 1);
    }
    let mut joined = format!(
        "{n} messages, queued while you worked. Each is its own message; take them in order."
    );
    for (i, p) in parts.iter().enumerate() {
        joined.push_str(&format!("\n\n[Message {} of {n}]\n{p}", i + 1));
    }
    (joined == text).then_some(parts)
}

/// Whether [Image #n] markers name every one of count images.
fn numbered_images_cover(text: &str, count: usize) -> bool {
    static NUM: LazyLock<Regex> = LazyLock::new(|| re(r"\[Image #(\d+)[^\]]*\]"));
    if count == 0 {
        return false;
    }
    let seen: HashSet<usize> = NUM
        .captures_iter(text)
        .filter_map(|m| m[1].parse().ok())
        .collect();
    (1..=count).all(|n| seen.contains(&n))
}

/// The agents a command ran, once found (spawn.go:560-700, render.go:2395).
impl<'a> Drawer<'a> {
    /// The agents step st ran, found.
    fn kids_of(&self, st: &Step) -> &'a [super::spawn::Child] {
        let o: &'a Options = self.o;
        o.kids.get(&*st.id).map_or(&[], Vec::as_slice)
    }

    /// The one agent st ran, drawn as st's own row (st.run, st.child).
    fn child(&self, st: &Step) -> Option<&'a super::spawn::Child> {
        match self.kids_of(st) {
            [c] => Some(c),
            _ => None,
        }
    }

    /// Whether st ran several agents, each a row under it (st.fan).
    fn fan(&self, st: &Step) -> bool {
        self.kids_of(st).len() > 1
    }

    /// Whether an agent st ran still works (st.runLive).
    fn run_live(&self, st: &Step) -> bool {
        self.kids_of(st).iter().any(|c| c.live)
    }

    /// When the last of the agents st ran stopped, once none works
    /// (st.runEnd).
    fn run_end(&self, st: &Step) -> Ms {
        let kids = self.kids_of(st);
        if kids.iter().any(|c| c.live) {
            return 0;
        }
        kids.iter()
            .filter_map(|c| c.sess.as_ref().map(|s| s.last))
            .max()
            .unwrap_or(0)
    }

    /// What an agent said back, drawn as its opened row's body: the last
    /// answer of its own session once that's found, else what its call
    /// returned. One at work has said nothing back yet (reply).
    fn reply(&self, st: &Step) -> String {
        if let Some(c) = self.child(st)
            && let Some(s) = &c.sess
        {
            let a = s.last_answer(1);
            if !a.is_empty() || c.live || st.status == Status::Running {
                return a;
            }
        }
        let o = st.out();
        first_non_empty(&[&o.stdout, &o.stderr, &st.output]).to_string()
    }

    /// A relayed agent's task, quiet, under its opened row: a few rows
    /// until ctrl+o (brief, render.go:3545).
    fn brief(&mut self, prompt: &str, indent: usize) {
        let mut rows = Vec::new();
        for l in prompt.trim().split('\n') {
            rows.extend(code_rows(
                &dim(&expand_tabs(l)),
                self.cw.saturating_sub(indent + 2),
                0,
                true,
            ));
        }
        let show = if !self.o.verbose && rows.len() > BRIEF_ROWS {
            BRIEF_ROWS
        } else {
            rows.len()
        };
        let pad = self.sp(indent - 1).and(faint("▏")).and_raw(" ");
        for r in &rows[..show] {
            self.add("", BG_WELL, pad.clone().and(r.clone()), Txt::new());
        }
        if show < rows.len() {
            let l = pad
                .and(dim(&format!("… {} more lines ", rows.len() - show)))
                .and(faint("·"))
                .and_raw(" ")
                .and(paint(C_ORANGE.bold(), "ctrl+o"))
                .and(dim(" shows all"));
            self.add_show_all(l);
        }
    }

    /// Draws f over session s: the steps of an agent a command ran are
    /// its own session's.
    fn in_session(&mut self, s: &'a Session, f: impl FnOnce(&mut Self)) {
        let (was, latest) = (self.s, self.latest);
        let infos = self.infos.take();
        self.s = s;
        self.latest = None;
        self.within.push(s);
        f(self);
        self.within.pop();
        self.s = was;
        self.latest = latest;
        *self.infos.borrow_mut() = infos;
    }

    /// The steps of agent session s under a row at indent, on a rail from
    /// its glyph: only the latest few until r is opened (render.go:2395).
    /// A forked agent's session starts as a copy of the one that ran it,
    /// the step that ran it included, which would find the same agent
    /// again without end: one already being drawn isn't drawn inside
    /// itself, and none goes deeper than KIDS_DEEP, as each level is a
    /// good part of the stack.
    fn kid_steps(&mut self, s: &'a Session, r: &str, indent: usize, depth: usize, all: bool) {
        if self.within.len() >= KIDS_DEEP || self.within.iter().any(|w| std::ptr::eq(*w, s)) {
            return;
        }
        let mut kids = super::spawn::shown_steps(s);
        if kids.is_empty() {
            return;
        }
        self.railed(indent, false, |d| {
            if !all
                && !d.o.verbose
                && !d.o.open.get(r).copied().unwrap_or(false)
                && kids.len() > SPAWN_SHOWN
            {
                let l = d.sp(indent + 1).and(faint(&format!(
                    "⋯ {} before",
                    plural(kids.len() - SPAWN_SHOWN, "step")
                )));
                d.add("", Color::Default, l, Txt::new());
                kids = kids.split_off(kids.len() - SPAWN_SHOWN);
            }
            d.in_session(s, |d| {
                for c in kids {
                    d.step(c, depth + 1);
                }
            });
        });
    }

    /// Under step st, the agents it ran: one found is st's own, its steps
    /// under it while it works or once opened; several, a row each,
    /// always (render.go:2395-2414).
    fn ran_rows(&mut self, st: &Step, r: &str, indent: usize, depth: usize, open: bool) {
        if let Some(c) = self.child(st) {
            if let Some(s) = c.sess.as_deref()
                && (st.status == Status::Running || c.live || open)
            {
                self.kid_steps(s, r, indent, depth, false);
            }
            return;
        }
        if !self.fan(st) {
            return;
        }
        let kids = self.kids_of(st);
        let id = st.id.to_string();
        self.railed(indent, false, |d| {
            for c in kids {
                d.fan_row(&id, c, depth + 1);
            }
        });
    }

    /// One of the agents a command ran, a row of its own under it: what
    /// it's for and what runs it, how long it took, its reply once opened
    /// and its steps while it works (SetChildren's fan steps).
    fn fan_row(&mut self, step: &str, c: &'a super::spawn::Child, depth: usize) {
        let r = format!("{}:s:{step}/{}", self.r, c.id);
        let from = self.lines.len();
        self.tool += 1;
        self.helper += 1;
        let indent = GUTTER + depth * 2;
        let mark = if c.live {
            paint(C_ORANGE, spin(self.o.tick + step.len() + c.id.len() + 1))
        } else {
            dim("✓")
        };
        let lead = self.sp(indent - 1).and(mark).and_raw(" ");
        let base = if c.live { C_SUB } else { C_DIM };
        let mut label = super::spawn::spawn_label(&c.spawn, "", &self.o.kind, |s| paint(base, s));
        let n = c
            .sess
            .as_deref()
            .map_or(0, |s| super::spawn::shown_steps(s).len());
        let mut cells = Txt::new();
        if n > 0 {
            cells = faint("  · ").and(faint(&plural(n, "step")));
        }
        let mut right = Txt::new();
        if c.live && c.start != 0 {
            let s = self.since(c.start);
            right = dim(&s);
            if self.o.now - c.start >= 30_000 {
                right.push(faint(&format!(
                    " since {}",
                    clock(c.start, self.o.offset(c.start))
                )));
            }
        } else if let Some(end) = c.sess.as_ref().map(|s| s.last)
            && end != 0
            && c.start != 0
            && end - c.start >= 100
        {
            right = dim(&dur(end - c.start));
        }
        if !right.is_empty() {
            right.push_str("  ", Style::default());
        }
        let room = self.cw as isize
            - lead.width() as isize
            - cells.width() as isize
            - right.width() as isize
            - 3;
        if !cells.is_empty() && room >= 12 && label.width() > room as usize {
            label = label.truncate(room as usize, &Txt::raw("…"));
        }
        let open = self.o.open.get(&r).copied().unwrap_or(self.o.verbose);
        self.add(&r, Color::Default, lead.and(label).and(cells), right);
        if open {
            let reply = c
                .sess
                .as_ref()
                .map(|s| s.last_answer(1))
                .unwrap_or_default();
            self.output(&reply, indent + 4, false);
        }
        if let Some(s) = c.sess.as_deref()
            && (c.live || open)
        {
            self.kid_steps(s, &r, indent, depth, false);
        }
        self.helper -= 1;
        self.tool -= 1;
        self.own(&r, from);
    }
}

/// How many agents deep, one run by another, steps are drawn.
const KIDS_DEEP: usize = 4;

/// How much of a relayed agent's task shows until it's opened (briefRows).
const BRIEF_ROWS: usize = 6;

/// A relayed agent's row without its task, which is drawn under it: ⇉
/// and what runs it (spawnName, render.go:2582).
fn spawn_name(sp: &super::spawn::Spawn, st: &Step, home: &str) -> Txt {
    let base = if st.status != Status::Ok {
        C_SUB
    } else {
        C_DIM
    };
    glyph_color("⇉").and_raw(" ").and(paint(
        base,
        &crate::runname::run_tag(&sp.kind, home, &sp.model, &sp.name),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshot_names() {
        assert_eq!(
            image_label("/Users/me/Desktop/Screenshot 2026-09-24 at 10.21.03.png"),
            "screenshot 10.21.03"
        );
        assert_eq!(image_label("/tmp/shot.png"), "shot.png");
    }

    /// Who a message went to is worked out once for its step as it
    /// stands, not on every frame; once the step changes, again (Go's
    /// stepMemo 'r').
    #[test]
    fn a_messages_recipient_is_kept_per_step() {
        let mut dec = rush_claude::messages();
        let mut feed = |s: &mut Session, role: &str, content: serde_json::Value| {
            let m = serde_json::value::RawValue::from_string(
                serde_json::json!({"role": role, "content": content}).to_string(),
            )
            .unwrap();
            for e in dec.message(role, &m, None) {
                s.apply(&e, 1);
            }
        };
        let mut s = Session::new();
        s.sent("go".into(), Vec::new(), 0);
        feed(
            &mut s,
            "assistant",
            serde_json::json!([{"type": "tool_use", "id": "m1", "name": "SendMessage",
                "input": {"to": "a979af0c1d2e3f4a5", "message": "keep going"}}]),
        );
        let id = s.step_by_call("m1").unwrap();
        let to = "a979af0c1d2e3f4a5";
        let first = recipient_kept(&s, s.step(id), to);
        assert_eq!(&*first, "agent a979af0");
        let again = recipient_kept(&s, s.step(id), to);
        assert!(Rc::ptr_eq(&first, &again), "drawn again, it's kept");
        feed(
            &mut s,
            "user",
            serde_json::json!([{"type": "tool_result", "tool_use_id": "m1", "content": "sent"}]),
        );
        let after = recipient_kept(&s, s.step(id), to);
        assert!(
            !Rc::ptr_eq(&first, &after),
            "its step changed: worked out again"
        );
        assert_eq!(&*after, "agent a979af0");
    }

    #[test]
    fn paste_chips() {
        assert_eq!(
            paste_chip(1, "one two"),
            "[pasted text #1 · 1 line: one two]"
        );
    }
}
