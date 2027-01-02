# Subagents across harnesses

Status: built 2026-10-01. Replaces the Haiku relay agent types (`RUSH_TASK`).

Any rush session, whatever its harness, can hand a task to any agent rush
runs, foreground or background, through rush's own MCP server, or start
one as a session of its own beside it (`start_agent`, below). The child is
a rush-hosted session like any other, so it has its own transcript, steps,
cost and stream, and the UI draws it under the call that started it.
In the list it isn't a row of its own: while it works it's a row under
the session that started it, as that session's own subagent runs are
(what it was asked, and its agent), and once done it's counted with
them.

```
 parent session (Claude / Codex / Kimi / Copilot / OpenCode …)
   │  mcp__rush__spawn_agent {agent, prompt, model?, effort?, background?}
   ▼
 rush MCP server ── in the parent's host (Claude, in process)
   │               or `rush mcp-tools --session <parent>` (everyone else)
   │  host.Spawn(Config{Kind, Model, Prompt,
   │                    Meta{spawnedBy: parent},
   │                    PromptExchange: parent → child})
   ▼
 child host (rush host run <child>) ── runs the agent through its Driver
   │  each turn end: sessions/<child>/answer.json
   │  report file set (background)? → Ensure(parent) + SendExchange(result)
   ▼
 foreground: the tool call waits for answer.json and returns it; if the
             child's turn hangs (5m silent, see host/hang.go) it returns
             then, the child retried in the background and reporting back
 background: returns "<agent> started as agent <id>" at once; the answer
             arrives later as a message from the child (an exchange row)
```

A turn's answer waits for the work that turn left running in the
background, but not for work left running by an earlier turn (a server,
a watcher, or a task its agent lost track of): answer.json's `from` is
when the turn before it ended, and only tasks started since then hold it.
Without that, one task that never ends kept every later answer from being
reported, and `agent_result` called the child "still working" for good.
The list treats the same tasks alike: a shell or
monitor an earlier turn left running, 30 minutes or more, doesn't make an
idle child "working" (DESIGN.md, "Background tasks an earlier turn left").

## The tools

| Tool | Input | Returns |
|---|---|---|
| `spawn_agent` | `agent` (a name its description lists: `astra`, `haiku`, `kimi-code-k3`; or a model, harness or provider by its own name: `gpt-6.1-sol`, `sol 6.1`, `codex`, `codex astra`), `prompt`, optional `task` (what it's doing in 3 to 6 words, its name in the list; a model names it from the prompt when left out), `model`, `effort`, `background` | the answer, or the child's id when `background` |
| `start_agent` | `agent`, `prompt`, optional `model`, `effort`, as `spawn_agent`, and `cwd` | the new session's id, at once |
| `agent_result` | `id` (a child's or a sibling's), `wait_seconds` (≤600) | the answer once done, else how it stands |
| `agent_send` | `id`, `prompt`, `background` (true when left out, Rust-only) | `Sent.` at once, its answer coming as a message; with `background: false`, the answer; the child keeps its conversation |

### A subagent is named by the work it has now (Rust-only)

A lead may send a subagent on to other work, and its name used to stay
what it was started with. Now:

- **Claude Code's own.** `SendMessage`'s one-line summary says when a
  message is new work: `Next: the VR workspace redone` (`rush_core::
  agent::new_task`: what follows the last "Next:", "New:" or "Now:";
  `CLAUDE_NOTE` tells the lead to write it). The host keeps the names by
  the subagent's id (`Config.subNames`, `Info.subNames`; `server.rs`
  `name_sub`), and every list puts them over the meta file's
  description: the terminal's rows and panel (`RunsNow::rename`), and
  serve's `/subagents`. Any other summary leaves the name alone.
- **One rush hosts** (`spawn_agent`, a stand-in, `run_agent`). It's named
  by the `task` or `description` its lead gave, else from its prompt. Each
  later message from its lead has a model look at the name
  (DESIGN.md, "A session named again"), told it's a helper given one job
  after another: a new job is a new name, thanks and answers aren't.

### What a lead is told of using subagents well (Rust-only)

`agents::delegation_prompt`, the same words for every harness: one job in
one area each, a fresh subagent with a short brief for the next job, a
follow-up only on the same work and under about 100k tokens of context,
files that don't overlap, a model picked by the job whoever makes it, and
another maker's to review. It came of one session measured on 2026-12-27:
helpers kept about 36 hours each on one unrelated job after another, 627
of 787 follow-ups sent to one whose context was over 150k tokens. The
context guard's *Stop messaging full subagents* (`lane-cap`) refuses such
a message where it's on. At 150k it would have saved at most 7% of what
that session's helpers cost, before what a fresh one spends learning the
job again, and most messages it refuses are more of the same job: so it's
advice to the lead that matters, not the refusal.

### What its agent asks is the user's to answer

A child that asks to be allowed something (Codex's sandbox escalations,
a command its mode won't run unasked) is blocked: its host keeps each ask
whole in `Info.asking` (the approval's id, the tool and its command,
every line, cut at 4000 bytes, and why the agent asks), for the card in
its parent's session. A waiting `spawn_agent`, `agent_send` or
`agent_result` returns at once saying it waits for the user to allow it,
and to ask again with `agent_result`. Until 2026-11-23 the caller could
answer with an `answer_agent` tool (Rust-only); it had no recorded use in
25 days of the event log and was removed.

### What a subagent asks you shows in its parent (Rust-only)

A child waiting on you stays folded under the session that started it,
as one at work is: the list marks the parent as needing you ("subagent
<name> asks: <what>"), so it sits under Needs you, notifies, and the menu
bar's row opens the parent (`Loader::fold_spawns`, `spawn.rs`). However
deep the asker (a child's own child), its ask reaches the row on top,
whatever order the list reads them in: where each folds is worked out
before any does. In the parent's session the ask is a card above the
box, after the session's own asks (`session_cards::subask`): the
subagent's name and task, the command a step to a line and why it asks,
with **alt+y** Allow once, **alt+n** Deny and **alt+o** Open it,
whatever's typed. The card never takes the keys as it comes: ↑ gives
them it (with the box of one line typed in too), and then **y**, **n**
and **o**, ←→ and enter, and clicks, work as on the session's own
permission card, a denial telling the subagent why with the words in the
box. Typed words and enter with the card left alone are the parent's
message, as ever. Allow and deny go to the child's host
(`Hosts::answer_spawn`), and the card goes at once;
it stays away while the child's host still lists the request
(`SpawnRun::mark_answered`, `take_asks`), so it doesn't come back while
the answer's on its way, and an answer to one no longer asked (answered
in its own session first) is no error.

What the agents a child started ask in turn comes with the child's
(`hosted_runs`' `nested_asks`): the card says whose (`⇉ from Codex · fix
the flaky test ⇉ Kimi · build it`) and the answer goes to that agent's
own host. The decisions block a child's last turn ended with
(`Info.decisions`) is a card too, done or not: the session's own
decisions card, its picks sent to the child as a message
(`Act::AnswerSubDecisions`, `Hosts::send_to`), s setting it aside here.

A question a child rush hosts asks (its options, multi-select or not,
and your own words) is in its `Info.questions` whole, beside
`Info.asking`, which stays permissions only (so older readers read it
as ever). In the parent's session it is the
session's own question card, its heading saying whose it is (`? Branch
⇉ from Codex · fix the flaky test`), with the same keys: ↑ gives it the
keys, ↑↓ and digits choose, enter picks, typed words and enter answer in
your own words, s skips it (the child is told you skipped it), and
alt+o opens the child (its plain letters are an answer's). The answers
go to the child's host as the card's own go to its session
(`Act::AnswerSubQuestion`, `Hosts::answer_spawn_question`).

What rush can't answer here has only Open it. A child rush hosts
waiting on something only its own session answers (a plan to approve,
say) opens that session: it's no longer folded into its parent's
(`Handle::unfold`) and is opened once the list has it as a row
(`spawned::open_session`). alt+o on a hosted run open on the conversation's
page, or in the box under it, opens its session too. An agent rush
doesn't host that waits on you in its transcript is opened there. The parent's host is looked at for its agents every 2 s while it
works or any of them does; one missing from two lookings in a row is
taken for gone (not working, asking nothing), so the looking stops.

Every place names a child the same way (`rush_core::agent::sub_name`):
its agent and what it was asked, `Codex · fix the flaky test`.

A parent whose live child asks needs you with its own host asleep too:
it's the child that waits. `needs_you` reads `Agent::sub_asks()`, the
count of its runs asking you in `subs.asking`, which fits the stats'
padding, so a row stays 1280 B. An asleep parent with no child asking
is as it was, not under Needs you.

Not everything a child waits on is yours. Decisions a child's turn
ended on are its answer to the agent that started it, which has them
already, so they don't fold up into the parent (`fold_spawns` skips a
run that `decides`). Nor does a usage limit ask about a child: the
agent waiting on it can't say, so its host carries on by itself at the
reset, as the `auto` setting would.

In the menu bar the parent's row is the one waiting, and a click on its
notification opens the parent; but its buttons are the child's ask's:
Allow and Deny for a permission, the options and a typed answer for a
single-choice question, sent to the child's host, which the feed asks
instead of the parent's. Which child that is, `Agent::sub_asker()`,
is the id of the parent's subagent tile marked `asking` (a child run
from the parent's shell, which has no tile of its own, gets one while
it asks). The wait carries `via`, the child's session id, and so does
each op from its buttons; an op is carried out only while the row
still waits on that request of that same child. An app that doesn't
know `via` reads and sends the rest as ever.

The list of agents is `host.picks(leader)`: every installed provider on
each of its models, named as the old agent types were (`defName`), with
its model id beside a short name (`astra (gpt-6-astra)`). A Claude
session's own models stay native subagent types (`--agents`, the Agent
tool), left out of the list and named in its last line.

Which providers, and where they run (`host.takes`), agreed 2026-10-23:

| Provider | Runs in | Models |
|---|---|---|
| one the leader's harness runs (its row of Models › Config, cell on) | the leader's harness | what that cell may call |
| any other installed one | the harness it's set to run in (its ★, or its first cell on when that's off) | what that cell may call |
| one whose harness is switched off | not offered | |

So a chat Claude Code leads reaches Codex's astra and sol, Kimi, GLM and
the rest with no setup, and Config still switches a harness off or keeps
a cell to some models. Config is read on every call, so a change in
Settings reaches a running session at its next `spawn_agent`. The tool's
description is what the harness read when the session started (Claude
Code asks `tools/list` once), so it can be behind; the names are resolved
at call time, and a name that fits nothing gets an error listing every
name that does.

How a name is found (`host.find`, `agentmatch.go`), first that fits:

1. a listed name, as written or cleaned (`Opus 1M` is `opus-1m`), or a
   model's id (`gpt-6.1-sol`, any case);
2. an agent, provider or harness by its own name or label (`codex`,
   `kimi`, `Codex`): its default model;
3. the agent whose words (name, model, harness, provider) hold every word
   of the call's, a version kept whole (`sol6.1` is `sol` and `6.1`), the
   one with fewest words of its model left over first: `sol 6` is
   `gpt-6-sol`, `codex astra` is `gpt-6-astra`. A call naming only a
   harness or provider this way gets its default model.

With `model` too, `agent` and `model` are first tried together (`codex` +
`astra`); else `agent` alone, and `model` is matched against that agent's
models, or passed to its harness as written.

## Siblings: start_agent

`start_agent` starts an agent as a session of its own beside the caller,
not its child: what you'd get had you started it yourself, in the
caller's folder unless `cwd` names another (absolute, `~/…`, or relative
to the caller's; one that's no folder is refused with why). It starts
every agent `spawn_agent` does and also those no stand-in hosts from a
shell, which rush runs only as sessions (`host.session_picks`): Claude
Code above all, so "claude" or "opus" starts a Claude Code session rather
than another harness's model with claude in its name. Those are listed in
its own description, under spawn_agent's. A separate tool rather than a flag on `spawn_agent`,
because almost nothing of `spawn_agent` holds for it: there's no answer to
wait for, nothing to background, no step to draw it under, and a call the
UI takes for a spawn (`agtools.IsSpawn`) would look for a child under it.

```
 caller ── start_agent {agent, prompt, model?, effort?, cwd?}
   │  host.Spawn(Config{Meta{startedFrom: caller},
   │                    PromptExchange: caller → sibling})
   │  events: spawned {by: start_agent, from: caller}
   ▼
 sibling: top-level row (no spawnedBy), its own idle time, not stopped
          with the caller (StopAll follows spawnedBy only), no workPrompt;
          answer.json kept, so agent_result and agent_send work, but
          sent to the caller only for an agent_send with background
```

A sibling is never one of the caller's runs in the UI: its start_agent
call claims nothing (`spawns::windows` has no window for it) and the
caller's look for its agents passes it by, so it neither shows under
the caller nor keeps the caller's 2 s look going.

Its opening card says `by <caller>` (`convo.Options.StartedFrom`).

## How each harness gets the tool

| Harness | How |
|---|---|
| Claude Code | SDK MCP server in the parent's host (`agent.ToolServer.Handle`) |
| Codex | `mcp_servers.rush` in `thread/start` config, `tool_timeout_sec = 3600` |
| ACP agents (Kimi, Copilot, OpenCode, Gemini, Grok, Vibe, DeepSeek, GLM) | `mcpServers` in `session/new` |
| Pi, Antigravity | no MCP: the shell lines (`agentsPrompt`) through rush's stand-ins |

Background results come back the same way for every harness: the child's
host sends a message into the parent's host (waking it if it rests), as an
exchange from the child, which the parent's agent takes as its next turn, or
as guidance mid-turn where the agent can take that.

## Parent and child in the UI

- The child's config carries `Meta.spawnedBy`; fleet links it to the parent.
- The parent's `spawn_agent` step is a spawn (`convo.Step.Spawn`). A child
  whose parent's harness names the call (Claude sends `_meta`
  `claudecode/toolUseId`) carries it as `Meta.spawnStep` and goes under that
  step; otherwise the step's window claims the hosted child that was asked
  exactly its prompt (`ui.claim`). From there it's drawn as every spawned agent is: the
  subagent panel, the subagent view and breadcrumb, status, steps and cost.
- The child's first message is a `PromptExchange` from the parent, so its
  conversation names the parent, not "you".
- Every place a run is listed names it the same way (`convo.RunTag`,
  `ui.subName`): what it was asked, then its model, and its harness's mark
  and name only when that isn't the parent's (`Review PCI · ◎ Codex
  astra`). Marks are the same everywhere too: its harness's spinner while
  it works, then ✓ done, ✗ failed, ⏹ stopped. A hosted child's end is
  its host's (`spawns::hosted_end`): failed on an error, stopped when its
  host went without saying, else done. Its row under the parent in the
  list is ● while it (or one it started) waits on you, and says how it
  ended for a minute after.
- A run opens on the parent's conversation page, never full screen and
  never a tab of its own: in the column right of the conversation where
  that fits, else (or when Settings › Interface › Open a subagent says
  "under its step") framed under the step that started it, the parent's
  conversation going on below. Opened, or tab or a click in it, gives the
  pane the keys: its conversation is then driven as
  a session's (↑↓ rows, enter → ← ctrl+o, o a file, PgUp/PgDn, Home/End,
  a click, dragged-over text, the pins and the "↓ N more" pill), and
  what's typed goes to the run's own box and queue, never the parent's.
  tab gives the keys back to the conversation; esc (its box empty) or the
  ✕ on its edge closes it, back on the row it was opened from.
  `/compact` in a hosted child's box goes to its session, as typed there;
  a Claude Code subagent can't be compacted from outside (Claude Code has
  no control request for it, and SendMessage carries only words), so the
  box says so, and the pane's facts show how full its context is.
  A hosted child opened as its own session (alt+o) has a breadcrumb on
  its header, back to the parent.
- The Agent tool's background launch text isn't shown; its step is drawn
  as the run's own row (`✢ task · working…  open ›`).
