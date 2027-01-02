//! What Grok says over ACP in words of its own. Its tools are named in
//! _meta, its MCP calls wrapped in one tool, a command's purpose sent as its
//! content, and its subagents' updates come under their own session ids.
//! Notifications and requests it adds (_x.ai/…) tell of background tasks,
//! subagents, turns it began by itself, questions and plans.

use rush_core::event::{self, Event, PartKind, TaskKind};
use rush_core::tool::Kind;
use rush_core::wire::RawJson;
use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};

use crate::protocol::{Chunk, ContentBlock, PromptMeta, ToolCall, ToolContent};
use crate::rpc::{CODE_INVALID_PARAMS, RpcError};
use crate::serve::{Ask, Elicitation, request_key};
use crate::session::{Inner, State, lock, model, turn_tokens};
use crate::update::first_of;

fn raw(v: &Value) -> Option<Box<RawValue>> {
    RawValue::from_string(v.to_string()).ok()
}

fn text_block(text: String) -> ToolContent {
    ToolContent {
        kind: "content".into(),
        content: ContentBlock {
            kind: "text".into(),
            text,
            ..ContentBlock::default()
        },
        ..ToolContent::default()
    }
}

/// How a subagent's result begins when it goes on beside the turn.
const IN_BACKGROUND: &str = "Subagent started in background";

/// The words in a tool's raw output, which each tool keeps under a name of
/// its own.
fn words(v: &Value, depth: usize) -> Option<String> {
    let Value::Object(m) = v else {
        return v.as_str().filter(|s| !s.is_empty()).map(String::from);
    };
    if depth == 0 {
        return None;
    }
    [
        "output_for_prompt",
        "message",
        "content",
        "text",
        "output",
        "OkayOutput",
        "ErrorOutput",
        "Content",
        "Result",
    ]
    .iter()
    .filter_map(|k| m.get(*k))
    .find_map(|v| words(v, depth - 1))
}

/// A call as rush knows calls: by its tool's own name, an MCP one by its
/// server and tool with the input that tool is given, and what a command is
/// for in its input alone, not as something it printed.
///
/// live is false for a call replayed from a past run, whose background
/// subagent rush has no news of.
pub(crate) fn tidy(tc: &mut ToolCall, live: bool) {
    let tool = tc.meta.take().map(|m| m.tool).unwrap_or_default();
    let mut input: Option<Map<String, Value>> = tc
        .raw_input
        .as_deref()
        .and_then(|r| serde_json::from_str(r.get()).ok());
    if !tool.name.is_empty() {
        tc.name = Some(tool.name.clone());
    }
    if let Some(m) = &mut input {
        m.remove("variant");
        m.retain(|_, v| !v.is_null());
        if let (Some(Value::String(name)), Some(given @ Value::Object(_))) =
            (m.get("tool_name").cloned(), m.get("tool_input").cloned())
        {
            tc.name = Some(format!("mcp__{name}"));
            tc.raw_input = raw(&given);
            input = None;
        } else {
            tc.raw_input = raw(&Value::Object(m.clone()));
        }
    }
    match tool.kind.as_str() {
        "list" => tc.kind = Some("search".into()),
        k @ ("read" | "execute" | "search") if tc.kind.is_none() => tc.kind = Some(k.into()),
        "write" | "edit" if tc.kind.is_none() => tc.kind = Some("edit".into()),
        _ => {}
    }
    let ended = matches!(tc.status.as_deref(), Some("completed" | "failed"));
    if !ended {
        let purpose = input
            .as_ref()
            .and_then(|m| m.get("description"))
            .and_then(Value::as_str);
        if let (Some([only]), Some(purpose)) = (tc.content.as_deref(), purpose)
            && only.content.text == purpose
        {
            tc.content = None;
        }
        return;
    }
    let Some(mut out) = tc
        .raw_output
        .as_deref()
        .and_then(|r| serde_json::from_str::<Value>(r.get()).ok())
    else {
        return;
    };
    // What a subagent answered, without what Grok tells its model of it.
    let answered = out["type"] == "SubagentCompleted";
    if (answered || tc.content.as_ref().is_none_or(|c| c.is_empty()))
        && let Some(said) = words(&out, 3)
    {
        tc.content = Some(vec![text_block(said)]);
    }
    let said = tc.content.as_deref().and_then(|c| c.first());
    if live && said.is_some_and(|c| c.content.text.starts_with(IN_BACKGROUND)) {
        tc.raw_input = raw(&json!({"run_in_background": true}));
    }
    // A command's output again, as a list of bytes.
    if let Value::Object(m) = &mut out
        && m.get("output").is_some_and(Value::is_array)
    {
        m.remove("output");
        tc.raw_output = raw(&out);
    }
}

/// A plan without the settings Grok writes atop its file.
fn plan_text(s: &str) -> &str {
    s.strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .map_or(s, |(_, body)| body)
        .trim()
}

/// The answers to a plan.
pub(crate) const APPROVE: &str = "approve";
const REVISE: &str = "revise";

impl Inner {
    /// An update of a subagent's session: its words and calls, under the
    /// call that started it, which its first message names.
    pub(crate) fn child_update(&self, st: &mut State, session: &str, what: &str, raw: &RawValue) {
        let (role, kind) = match what {
            "user_message_chunk" => ("user", PartKind::Text),
            "agent_thought_chunk" => ("assistant", PartKind::Thinking),
            "agent_message_chunk" => ("assistant", PartKind::Text),
            "tool_call" | "tool_call_update" => {
                let Some(parent) = st.children.get(session).cloned() else {
                    return;
                };
                if let Ok(mut tc) = serde_json::from_str::<ToolCall>(raw.get()) {
                    tidy(&mut tc, st.ready);
                    tc.parent = parent;
                    self.track(st, tc);
                }
                return;
            }
            _ => return,
        };
        let Ok(mut c) = serde_json::from_str::<Chunk>(raw.get()) else {
            return;
        };
        let meta = c.meta.take().unwrap_or_default();
        if !meta.task_call_id.is_empty() {
            st.children.insert(session.to_string(), meta.task_call_id);
        }
        if let Some(parent) = st.children.get(session).cloned()
            && !meta.hide_from_scrollback
        {
            self.child_chunk(st, &parent, role, kind, c);
        }
    }

    /// Adds a piece of what a subagent, started by call parent, said or was
    /// told. It goes out whole, under that call, once another begins.
    pub(crate) fn child_chunk(
        &self,
        st: &mut State,
        parent: &str,
        role: &str,
        kind: PartKind,
        c: Chunk,
    ) {
        if c.content.kind != "text" {
            return;
        }
        if st.child_open.get(parent).is_some_and(|m| m.role != role) {
            self.flush_child(st, parent);
        }
        let model = model(st);
        let m = st
            .child_open
            .entry(parent.to_string())
            .or_insert_with(|| event::Message {
                role: role.into(),
                parent: parent.into(),
                model,
                ..event::Message::default()
            });
        match m.parts.last_mut() {
            Some(p) if p.kind == kind => p.text += &c.content.text,
            _ => m.parts.push(event::Part {
                kind,
                text: c.content.text,
                ..event::Part::default()
            }),
        }
    }

    /// Sends what the subagent of call parent has said so far.
    pub(crate) fn flush_child(&self, st: &mut State, parent: &str) {
        if let Some(m) = st.child_open.remove(parent) {
            self.emit(Event::Message(m));
        }
    }

    /// A notification of Grok's own.
    pub(crate) fn grok_says(&self, params: &RawValue) {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Task {
            task_id: String,
            output_file: String,
            exit_code: Option<i64>,
            explicitly_killed: bool,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct U {
            #[serde(rename = "sessionUpdate")]
            kind: String,
            tool_call_id: String,
            task_id: String,
            task_snapshot: Task,
            subagent_id: String,
            status: String,
            output: String,
            prompt_id: String,
            stop_reason: String,
            usage: crate::protocol::MetaUsage,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct P {
            update: U,
        }
        let Ok(P { update: u }) = serde_json::from_str::<P>(params.get()) else {
            return;
        };
        let mut st = lock(&self.mu);
        match u.kind.as_str() {
            "task_backgrounded" => self.grok_backgrounded(&mut st, &u.tool_call_id, &u.task_id),
            "task_completed" => {
                let t = u.task_snapshot;
                let status = match (t.explicitly_killed, t.exit_code) {
                    (true, _) => "killed",
                    (_, Some(0) | None) => "completed",
                    _ => "failed",
                };
                self.grok_task_ended(&mut st, &t.task_id, status, &t.output_file, "");
            }
            "subagent_finished" => {
                self.grok_task_ended(&mut st, &u.subagent_id, &u.status, "", &u.output);
            }
            // A turn Grok began by itself, on news of a background task: no
            // prompt of rush's has it for an answer.
            "turn_completed" if u.prompt_id.contains("-completed-") => {
                self.flush(&mut st);
                let tokens = turn_tokens(&u.usage);
                st.cost += super::cost(&crate::session::model(&st), &tokens);
                self.emit(Event::TurnEnd(event::TurnEnd {
                    reason: crate::session::stop_reason(&u.stop_reason),
                    turns: 1,
                    cost: st.cost,
                    tokens,
                    ..event::TurnEnd::default()
                }));
            }
            _ => {}
        }
    }

    /// Call id runs on beside the turn, as task.
    fn grok_backgrounded(&self, st: &mut State, id: &str, task: &str) {
        let Some(c) = st.calls.get_mut(id) else {
            return;
        };
        if c.ended || !c.run.is_empty() {
            return;
        }
        c.run = task.to_string();
        let mut input: Map<String, Value> =
            c.c.raw
                .as_ref()
                .and_then(|r| serde_json::from_str(r.0.get()).ok())
                .unwrap_or_default();
        input.insert("run_in_background".into(), Value::Bool(true));
        c.c.raw = RawJson::new(&Value::Object(input).to_string()).ok();
        c.c.input.background = true;
        let started = !c.task.is_empty();
        c.task = c.c.id.clone();
        if started {
            self.emit(Event::TaskUpdated(event::TaskUpdated {
                id: c.task.clone(),
                background: Some(true),
                ..event::TaskUpdated::default()
            }));
        } else {
            let i = &c.c.input;
            self.emit(Event::TaskStarted(event::TaskStarted {
                id: c.task.clone(),
                call_id: c.c.id.clone(),
                kind: if c.c.kind == Kind::Subagent {
                    TaskKind::Subagent
                } else {
                    TaskKind::Shell
                },
                label: first_of(&[&i.description, &i.command]),
                agent: i.agent.clone(),
                background: true,
                ..event::TaskStarted::default()
            }));
        }
        self.emit_background(st);
    }

    /// The subagent call id started goes on beside the turn, when its result
    /// says so.
    pub(crate) fn grok_started(&self, st: &mut State, id: &str, result: &str) {
        let mut lines = result.lines();
        if lines.next().is_some_and(|l| l.starts_with(IN_BACKGROUND))
            && let Some(run) = lines.find_map(|l| l.strip_prefix("subagent_id: "))
        {
            self.grok_backgrounded(st, id, run.trim());
        }
    }

    /// Background task run has ended.
    fn grok_task_ended(&self, st: &mut State, run: &str, status: &str, file: &str, said: &str) {
        let Some(c) = st
            .calls
            .values_mut()
            .find(|c| !run.is_empty() && c.run == run && !c.ended)
        else {
            return;
        };
        c.ended = true;
        let (task, call) = (c.task.clone(), c.c.id.clone());
        self.flush_child(st, &call);
        self.emit(Event::TaskDone(event::TaskDone {
            id: task,
            call_id: call,
            status: status.to_string(),
            output_file: file.to_string(),
            summary: said.to_string(),
        }));
        self.emit_background(st);
    }

    /// How full the context is once a turn ends.
    pub(crate) fn context(&self, st: &State, m: &PromptMeta) {
        if m.total_tokens > 0 {
            self.emit(Event::Context(event::Context {
                tokens: m.total_tokens,
                window: st.windows.get(&m.model_id).copied().unwrap_or_default(),
            }));
        }
    }

    /// Grok's questions for the user, answered by their own words.
    pub(crate) fn grok_asks(&self, id: Box<RawValue>, params: &str) {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Opt {
            label: String,
            description: String,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Q {
            question: String,
            options: Vec<Opt>,
            #[serde(rename = "multiSelect")]
            multi: bool,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct P {
            #[serde(rename = "toolCallId")]
            call: String,
            questions: Vec<Q>,
        }
        let Some(p) = self.read_params::<P>(&id, params) else {
            return;
        };
        let key = request_key(&id);
        let asks = p
            .questions
            .into_iter()
            .map(|q| event::Ask {
                id: q.question.clone(),
                text: q.question,
                multi: q.multi,
                options: q
                    .options
                    .into_iter()
                    .map(|o| event::Choice {
                        label: o.label,
                        description: o.description,
                        ..event::Choice::default()
                    })
                    .collect(),
                ..event::Ask::default()
            })
            .collect();
        lock(&self.amu)
            .questions
            .insert(key.clone(), Elicitation::by_question(id));
        let _st = lock(&self.mu);
        self.emit(Event::Question(event::Question {
            id: key,
            call_id: p.call,
            asks,
            ..event::Question::default()
        }));
    }

    /// Grok's plan, for the user to approve: shown whole, then asked about.
    pub(crate) fn grok_plans(&self, id: Box<RawValue>, params: &str) {
        #[derive(Deserialize, Default)]
        #[serde(default, rename_all = "camelCase")]
        struct P {
            tool_call_id: String,
            plan_content: String,
        }
        let Some(p) = self.read_params::<P>(&id, params) else {
            return;
        };
        let plan = plan_text(&p.plan_content);
        let mut st = lock(&self.mu);
        let tc = ToolCall {
            tool_call_id: p.tool_call_id,
            name: Some("exit_plan_mode".into()),
            kind: Some("switch_mode".into()),
            title: Some("Plan".into()),
            raw_input: raw(&json!({ "plan": plan })),
            ..ToolCall::default()
        };
        let cid = self.track(&mut st, tc);
        self.flush(&mut st);
        self.emit(Event::Message(event::Message {
            role: "assistant".into(),
            model: model(&st),
            parts: vec![event::Part {
                kind: PartKind::Text,
                text: plan.to_string(),
                ..event::Part::default()
            }],
            ..event::Message::default()
        }));
        let ask = Ask { id, plan: true };
        if st.approving {
            let _ = self.rpc.reply(&ask.id, Some(&ask.answer(APPROVE)), None);
            return;
        }
        let key = request_key(&ask.id);
        lock(&self.amu).approvals.insert(key.clone(), ask);
        let option = |id: &str, label: &str, kind| event::ApprovalOption {
            id: id.into(),
            label: label.into(),
            kind,
        };
        self.emit(Event::Approval(Box::new(event::Approval {
            id: key,
            call: st.calls[&cid].c.clone(),
            options: vec![
                option(APPROVE, "Approve the plan", event::OptionKind::AllowOnce),
                option(REVISE, "Keep planning", event::OptionKind::RejectOnce),
            ],
            ..event::Approval::default()
        })));
    }

    /// A request's params as T; one that can't be read is answered so.
    fn read_params<T: serde::de::DeserializeOwned>(
        &self,
        id: &RawValue,
        params: &str,
    ) -> Option<T> {
        match serde_json::from_str(params) {
            Ok(p) => Some(p),
            Err(e) => {
                let _ = self.rpc.reply(
                    id,
                    None,
                    Some(&RpcError::new(CODE_INVALID_PARAMS, e.to_string())),
                );
                None
            }
        }
    }
}
