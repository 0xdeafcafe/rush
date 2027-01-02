# rush in Rust — design

The Go rush (`cmd/`, `internal/` at tag `go-final`) rewritten in Rust, module by module.
The Go version keeps shipping until this one does everything it does. What
matters is taken from decline (`0xdeafcafe/terminal-decline`): idle costs
nothing, memory is small and measured, floods never block typing, and every
speed or memory claim has a number behind it.

## Goals

- **Idle costs nothing.** No ticks, redraws or wakeups while nothing
  changes. The main loop blocks on one channel; background threads (file
  watching, process table, spend scanning) send it only real changes. The
  one drawing timer is the spinner of a live agent, and only while one is
  on screen and the terminal has focus. Go's chores on its one-second tick
  (watchBinary every 30 s; in the rush that leads, settleLanded every
  minute and tidyDone every 10) wake the loop only at the second one is
  due, hand their work to a thread, and draw nothing (rush-ui chores.rs).
  What Go redraws every second for the clock's sake is drawn when its
  text changes: a label that moves with the clock (`style::age_since`,
  `dur_since`, `dur_left`, plan's `roughly_left` and `note_resets`) notes
  when it next turns, and the frame asks to be woken then; the list is
  laid out again when an agent's group runs out of time (rebuild's
  `group_turn`). Screens past the list (a Session, a place, a sheet) are
  drawn again with the chores' wake, every 30 seconds, as before. The
  battery and disk are read at the same wake while shown (IOKit, not
  pmset) and drawn only when they'd show differently; the hosts' sweep
  goes over the list's own listing, which its watcher keeps fresh.
- **Small memory.** Measured as macOS *physical footprint*
  (`/usr/bin/footprint -p <pid>`), not RSS. Go rush sits at about 40 MB with
  a session open; opening one large transcript retains about 22 MB. Target:
  < 20 MB with a large session open. Conversations are where the memory is:
  historic turns keep their text, not their rendered lines (decline's
  scrollback lesson: store text plus style runs, expand only what's shown).
- **Floods never block typing.** A transcript growing by megabytes is read
  and parsed on a background thread in slices; the UI thread takes each
  result in one short step. Input is handled before drawing.
- **Draw only what's visible.** Screens render only the rows in view;
  history is indexed so a frame's cost doesn't grow with the conversation
  (the Go version's remaining hot spot, see
  `docs/performance-review-2026-10-01.md`). A frame whose rows are
  those on screen is neither painted nor written (rush-draw
  `Canvas::keep`), and what several parts of one frame each ask (the
  accounts, which read folders on disk) is asked once a frame
  (rush-ui `frame/framememo.rs`).
  The header's Changes and Memory counts are the exception that proves
  it: they sum every edit of the conversation. A 870-turn session
  (1,109 files edited) with three subagents streaming changed its steps
  several times a second, so the memo of its edits never held, and
  `sample` of the UI showed 46% of each ~300 ms frame working them out
  again and copying them to count. Edits that took 10 ms or more to work
  out are now kept a second (or ten times what they took) while the same
  session's steps move on, and the Memory count sums them in place
  (rush-ui-session-core `changes.rs` `of_open`, `memory_stat`).
- **Same look.** Screens copy the Go TUI exactly (`docs/screenshots`,
  `internal/ui/style.go`, `internal/convo/style.go`). Same keys, same words.

## Modules (Cargo workspace)

| crate         | does                                                          | Go source                                  |
|---------------|---------------------------------------------------------------|--------------------------------------------|
| `rush-core`   | agents, jobs, spend, styled text, palette, time; the adapter traits and registry, events and their wire, tool calls and their words, failures, quotas | `internal/agent` (and its event, tool, failure, usage), `ui/style.go` colours |
| `rush-hl`     | single-pass syntax highlighter                                | `photon/hl`                                |
| `rush-convo`  | events → session model → styled lines; the transcript tail    | `internal/convo`                           |
| `rush-claude` | Claude Code adapter (`Claude`, rush_core's Adapter): discovery, transcripts, spend, preview, history; its tools and messages as rush's | `internal/adapters/claude`                 |
| `rush-codex`  | Codex adapter (`Codex`): rollouts read back and followed as events, threads found, a live thread in its own `codex app-server` (`Conn`), limits, resets, models, sign-ins | `internal/adapters/codex`                  |
| `rush-pi`     | Pi adapter (`Pi`): `pi --mode rpc` run headless (a Driver), its session files listed (live: written in the last 2 min), read back as the branch of the tree they're on — sliced, and followed with a reset when the branch changes | `internal/adapters/pi` |
| `rush-antigravity` | Antigravity adapter (`Antigravity`): agy in its persistent stream-json mode, the history rush keeps of it under `antigravity-history/` (read, tailed, followed), its model catalog snapshot, who agy is signed in as and how much of the plan is used, as agy itself says (`account.rs`: `agy login --status`, `agy usage --json`) | `internal/adapters/antigravity` |
| `rush-fleet`  | the list's rows from every adapter in the registry; what a row's state means | `internal/fleet`                           |
| `rush-host`   | the host: the process a rush-mode session lives in (`rush host run <id>`), its socket protocol, the UI's client to it, its per-agent watching (sleep, away, stalls, hung shells, long tasks, answers spawned agents owe), spawn_agent's agents, and rush's own tools served to each session (agtools.rs: in process, or `rush mcp-tools` over stdio); `rush spawn` (a headless session standing in for claude -p or codex exec) is the binary's | `internal/host`, cmd/rush's host commands |
| `rush-draw`   | the thin drawing layer; the only crate that knows ratatui     | (bubbletea / ultraviolet)                  |
| `rush-ui-base` | what every screen builds on: the model, the frame (places, routing, sheets, editing, the `Ext` hooks and slots the screens fill; "Screens"), the agent list, config, the workers, and the data the screens share (a session's connection as every screen reads it, `sess::ConnCore`; the hosts; the accounts' state and rush's store; the keymap in force; where new sessions start) | `internal/ui` |
| `rush-ui-social` | the social group's screens: the feed and its graph, updates and reloading; depends on rush-ui-base only (what it asks of other screens goes through `Ext::calls` and `Act`); its tests that need the whole UI are rush-ui's `screens_tests/social` | `internal/ui` |
| `rush-ui`     | the screens under `screens/`, registered into a model (`new_model`); the entry points (`run`, `render`, `soak`); re-exports rush-ui-base's modules at their old paths | `internal/ui`                              |
| `rush-ui-projects-machine` | the Projects place and the machine: projects, worktrees, folders, processes, clean-up, memory review and the machine's own care; depends on rush-ui-base only (slots and `Act` for the rest); its tests that need the whole UI are rush-ui's `screens_tests/projects_machine` | `internal/ui/projects*.go`, `machinecare.go`, `cleanup.go` |
| `rush-ui-settings` | the Harnesses and Settings places: every settings page, the form they share and the sheets opened from them; reaches no other screen (slots and `Act` in rush-ui-base). New in the port on Settings › Updates: while a look runs every row says "checking…" (rush's keeping the newest version known), the Harnesses section says "checked 4m ago" after it; a view started on a newer rush than the last one ran (rush-state `ranversion.json`) says once as news "rush updated to v…: what's new in Settings › Updates", and the rush row (enter when there's nothing to install, n always) opens What's new, its releases' notes since the rush before, drawn as HelpSheet draws a setting's whole explanation | `internal/ui/settings*.go` |
| `rush-ui-plugin-ui` | the plugin screens: plugin sheets, approvals, picks, the layout question, an agent's views beside its conversation, artifacts and the file editor; depends on rush-ui-base only (what it asks of session_core goes through `Ext::calls`, `Act` and its `PanelHost`, which session_core fills); its tests that need the whole UI are rush-ui's `screens_tests/plugin_ui` | `internal/ui` |
| `rush-ui-accounts` | the account screens: each provider's look, accounts and their limits, what the next session starts as (#use, the New session and Start sheets), signing in, Getting started, #ask, the info sheet's tabs; depends on rush-ui-base and, by rank (settings < accounts, debt), rush-ui-settings; what it asks of other screens goes through `Ext::calls` and `Act`; its tests are rush-ui's `screens_tests/accounts` | `internal/ui` |
| `rush-ui-session-cards` | the cards and sheets on a session: approvals, Claude's questions, limit and sign-in cards, /rewind, /fork, /compact, #slim, the message sheet, the quick ask, /btw, handing over, pastes and pictures; depends on rush-ui-base and, by rank, plugin_ui, settings, accounts, projects_machine and social; reaches session_core only through `Ext::calls`, `Act` and its HOST fn table (`link`); its tests are rush-ui's `screens_tests/session_cards` | `internal/ui` |
| `rush`        | the binary: same commands and flags as Go rush; registers the adapters | `cmd/rush`                                 |
| `rush-ollama` | Ollama's models in Claude Code, Codex, Pi and Vibe: one `Local` per server (what each model reads, models found without loading one, context sizes), tuned per model, a local server started only when needed | `internal/adapters/ollama` |
| `rush-copilot` | Copilot: the CLI run over ACP (rush-acp's `Agent`), its profile, gh's accounts, premium requests, the coding agent's sessions on GitHub and their logs | `internal/adapters/copilot` |
| `rush-providers` | the APIs you add yourself (`apis`: `look` asks an address its styles and models, `sync` makes it a provider in the registry; Rust-only); DeepSeek's dsh (run over ACP by rush-acp's `Agent`; its balance), and one provider's models in another's harness (DeepSeek and GLM in Claude Code; Anthropic, OpenAI, DeepSeek and GLM in Pi); a pair's transcript parts are its harness's, said in the pair's own profile, so a finished pair session's history is located and read back like the harness's own (Rust-only: Go said History No, "not for a provider in another's harness yet", and a done pair session's conversation left the list with its last turn). GLM's pairs are on its Coding Plan's endpoints: their key is the plan's, and they read its limits (rush's own) Apple's on-device model in Pi (`apple`, new in the port): rush starts `fm serve` on 127.0.0.1:1976 and runs Pi on it for chat only, tools off (fm returns tool calls as text), with a short system prompt and no contextWindow in models.json (Pi keeps 4,096 tokens spare, the model's whole window). | `internal/adapters/deepseek`, `cross` |
| `rush-sys`, `rush-state`, `rush-events`, `rush-gh`, `rush-net`, `rush-keymap`, `rush-update`, `rush-harnessup` | wave A: the machine (processes, file watching), state, the events log, GitHub, the network, keys, updates, agent program updates | `internal/proc`, `fswait`, `state`, … |
| `rush-update` | whether a newer rush is out (GitHub's latest release, asked once an hour and kept in `rust-update.json`; asked again at once when you press r on Settings › Updates) and installing it (brew, or the release's tar.gz), by itself from rush serve where `installUpdates` is set, a release that doesn't start undone (docs/remote.md); new in the port, what's new (notes.rs): the notes of the releases after one version up to another, by semver's order (a nightly before its release; the rolling `nightly` release's version read from its title), kept in `rust-notes.json` for an hour (five minutes for a version GitHub didn't have), GitHub's boilerplate left out (Full Changelog, New Contributors, the install lines, sha256s, the nightly's warning) and a merge's `merge: ` dropped, for the Updates page's sheet and the terminal (`rush update` prints at most 20 lines of what it skipped over, each release with its page; `rush changelog [version]` the running or named release's). The notes are what release.yml writes: main's first-parent subjects since the nightly before (else the last `v*` tag), for a release since the last `v*` tag, then GitHub's generated notes | `internal/update` |
| `rush-watch`  | `rush watch pr`: waiting on a PR's checks for an agent (exit 0/1/2/3 as Go); a failed check's lines that say why (`log_errors`, keywords as Go; with config.json's `linetagPicks` on, `log_causes` in causes.rs, new in the port: [linetag](https://github.com/0xdeafcafe/linetag)'s hand-weighted net, usually 3–5 lines instead of about 11, falling back to the keywords where it recognises nothing); `rush watch run` (run.rs, new in the port): the same for a GitHub Actions run with no PR (a branch's or commit's newest run per workflow, or a run id), through the Actions REST API; a branch's runs cancelled with the branch at another commit end as cancelled, saying where the branch is and whether that commit has the one watched (GitHub's compare), so the agent decides whether to wait on it; the gh answers every watcher shares (ETag, flock, `watch/gh`) and the rate limit every watcher sees (`watch/gh/ratelimit.json`: each answer's X-RateLimit-Remaining and Reset, so all slow down together as it runs low (Rust-only: `interval` asks half as often under 2500 left and a quarter as often under 1000, before Go's floors of 2 min under 500 and 5 min under 100; and a run still going has its jobs asked for at most every 45 s, `JOBS_FRESH`, as they were half of what a run watch spent), and once it's spent or GitHub says slow down, the time nobody asks before: Retry-After, else the reset, else `gh api rate_limit`'s, else a backoff of 1, 2, 4, 8 then 10 min (`strikes` in the same file), at most 1 h; limit.rs, new in the port: a spent limit is recognised however GitHub says it, REST's 403 or 429 with X-RateLimit-Remaining 0, Retry-After, a secondary limit, or GraphQL's "API rate limit already exceeded" that gh prints with no HTTP status, and a watch, `pr` or `run`, or the resolving of its branch or PR before it starts (`Patience`), waits it out instead of ending 3: one line, `GitHub's rate limit is spent; waiting until 14:32 (resets in 6m)`, then it carries on; the wait isn't taken out of `--timeout`, but a reset after it ends 2 (timed out) saying so; every waiter reads the same file, so none asks while it's spent, and its live record says `limited`; the clock and gh's answers are injected in the tests, nothing sleeps; exit 3 stays for closed, cancelled, not found and sign-in); a watch's live record (`watch/live/<task>.json`, kept by a pr or run watch run as a background task; Rust adds `what`, a run watch's runs, and `expectEnd`: when what it waits on should be done, from the median of its workflows' last 10 successful runs (eta.rs), asked once for the runs it waits on and shared for an hour); the hook that turns polling (`gh pr checks --watch`, `gh run watch`, sleep loops) into them | `internal/watch`, `cmd/rush/watch.go` |
| `rush-prdrive`| `rush pr`: what's left before merge in order, trusted reviewers, reply/resolve guards, the detached follower that wakes a session only with news | `internal/prdrive`, `cmd/rush/pr.go`, `prfollow.go` |
| `rush-remind` | reminders agents set: a file each under rush's folder, a detached waiter (`rush remind run`) that sleeps until due and sends it through the session's host, waking it; `when` read as a wait, a time of day or a date | `internal/remind`, `cmd/rush/remind.go` |
| `rush-memory` | rush's side of an agent's memory notes: a note drafted from a few words by a cheap model the caller hands in, which notes are worth a look, those kept as they are (`memory-kept.json`), `rush memory add`'s flags, and `Keeper`, the agent's side of writing and tidying them: rush-claude's `keeper::NoteKeeper`, which the binary registers for the UI (`memreview::register_keeper`) and `rush memory` (in the binary) uses through the adapter's MemoryKeeper | `internal/memory`, `cmd/rush/memory.go` |
| `rush-remote` | `rush serve`: the HTTP server in front of this machine's session hosts (devices, pairing, push, a hub's peers, attach), what puts it in reach (Tailscale, Cloudflare), signing in with your own OpenID Connect provider where one is set (oidc.rs, new in the port; none of it is there otherwise), another machine added by its link (connect.rs) with its sign-in in the keychain (config.rs `Peer::keep`, `rush_state::vault`) and what it says treated as a stranger's (attach.rs `local_event`), and its SSH (rush itself per paired key, kept 30 min after a drop): the transport is its own (sshwire.rs: curve25519, ed25519 host key, chacha20-poly1305 and AES-GCM, strict kex, re-keying) on ring, tested against this Mac's OpenSSH on loopback. It has no web pages: Go's web app went on 2026-12-26, and its clients are rush itself and the iPhone app | `internal/remote`, `cmd/rush/serve.go` |
| `rush-testenv` | tests only: every test process in a throwaway home (see "Tests never reach the real home") | — |
| `rush-efficiency` | where tokens go: transcripts read into hourly figures on threads of its own (a Store, its cache Go's), the savers and what they changed, findings, and the advisor's record, digest, briefs and passes (a model's call behind `advisor::Ask`) | `internal/efficiency`, `internal/advisor`, `adapters/claude/efficiency.go` |

The iPhone app (docs/remote.md) is sent slim rows and then only what changed
(`rows.rs`), from each machine at once. `rush serve`
moves onto a rush installed over it. It reads the
selected machine's installed agents through `rush_host::kind::installed` and asks only the selected adapter
for choices. The picker uses its `Chooser`, then a `ModelLister` on its first
profile for account-specific models. Codex offers the configured model even
without a cache, while leaving typed ids open. Kimi lists its configured
default first. GLM and DeepSeek expose the same provider ids in Pi as in
Claude Code. Only the GLM pair in Claude Code advertises its 1M window.

Where a session stands is worked out once for every screen: a session is at
work while any run below it is, however deep (`spawn.rs`, `rows.rs`
`roll_up`), and a run's question shows on the session that started it. One
that finished is news until you've had it open and left it (`note_read`, after
1.5 s), or opened it on the phone; both write the same overlay in
`state.json`, changed under a lock (`Store::change_overlay`) as rush and
`rush serve` are two processes. What you send an agent mid-turn is searched
like any message (`rush-pieces 2`).

An app opts into SSE checkpoints. Each completed message, sent prompt
and turn end extends an ordered digest. A reconnect with a matching
`Last-Event-ID` keeps the displayed history and resumes after that record.
A changed prefix or shifted replay window starts a fresh snapshot. The
host's first info line ends replay, so opening a long session lands at
the newest message in one paint. A fresh view asks for `tail=1`.
The server scans the local replay but sends at most 80 settled records
targeting 256 KiB, plus current state and unfinished text. A single larger
record stays whole. Earlier pages name the last omitted record by digest,
then use the transcript cursor once the replay is exhausted. An agent's
subagents combine live subagent
tasks with Claude sidechains, Codex thread spawns indexed by profile and
parent in the rollout head cache, and hosted sessions linked by `spawnedBy`.
A Codex collab spawn can name its receiver only at completion, when rush
binds the original call to the child and starts tracking its turns.

`rush pr` and `rush watch` are library entry points (`pr_cmd`,
`watch_cmd`; `*_in` with an `Env` for tests). gh is one trait
(`rush_watch::gh::Gh`, a fake per test thread with `set_thread_gh`), so
nothing in a test asks GitHub. `rush-prdrive/tests/parity` holds 44
commands with fake gh answers and what Go's rush said for each
(Go rush at `go-final` wrote them); the Rust commands must say the
same, end the same, and ask gh the same things in the same order. A
follower tells its session through `rush_prdrive::Host::deliver` (an
`event::Exchange`, as Go's host.Deliver); the binary gives its host once
that's ported. Waits are a `poll()` on a pipe ^C and SIGTERM write to
(`rush_watch::stop`), so a stopped watch ends with 3 as Go's does.

`rush-core`, `rush-hl`, `rush-convo` and `rush-claude`'s parsing have no
terminal code and are tested and benchmarked on their own. `rush-draw`
exposes rush's own types (`rush_core::text::{Line, Span, Style}`, rects, key
events); no ratatui or crossterm type crosses it, so the backend can be
swapped for our own cell grid if measurements ever say the screen matters
(ratatui's cell is 48 bytes, two screens kept: ~1 MB at 200×50).

Later modules, in order: host (running Claude headless, PTYs), the other
adapters (codex, kimi, copilot, …), overview/efficiency/machine screens,
plugins, pr drive/watch, remote, menubar, update.

## Contracts

What flows between the crates, and who owns each type. Wave B (host, live
Claude, fleet, the other adapters) builds on these.

```
 agent's words                      rush's own                      drawn
 ─────────────                      ──────────                      ─────
 Claude transcript line ─┐
   (convo Tail frames it;│ MessageDecoder
    rush_claude::messages)├────────────────→ event::Event ──→ convo::Session ──→ Renderer
 headless stream / other ┘  (adapter)        tool::Call          ::apply(&Event)
 adapters (wave B)                           tool::Output
```

- **Events.** `rush_core::event::Event` is the one stream a session's
  conversation is built from, live or read back. `convo::Session::apply(&Event,
  now)` folds one in (Go's applyNeutral). Only two things reach a Session
  that aren't events, both the host's: `Session::sent(text, images, now)`
  (you sent a message; the agent's own copy of it is matched, not shown
  twice) and `Session::settle(request)` (an approval answered); a
  message rush passed between agents is `Session::sent_exchange(e, now)`,
  and `restore_exchanges(records)` merges rush's archived ones into a
  transcript read back. An `Exchange` is an `Item::Exchange` card in its
  turn (`exchange_text(ref)`, `exchange_peer(ref)` for its ref
  `exchange:dir:id:peer`; the peer's mark is Go's default ◇ until the UI
  hands over agents' logos). An archived record takes the place of the
  agent's copy of it: its prompt or interjection (rush's injected
  messages read as their one line), or, in the turn under way however
  long it has run, the card a transcript's `queued_command` of rush's PR
  news made (Rust-only); unmatched, it goes at its turn's end. Two or
  more of rush's PR news in a row draw as one card (`t<n>:news:<i>`): a
  row a pull request, how it stands at its last news and what came
  before; opened, each its own card. Results agents hand back don't part a
  run of steps: those among it are one line under it, how many and whose
  (`t<n>:results:<i>`); opened, a row each. Read back from the journal,
  one goes in its turn by when it came (Go put them all at its end,
  under the answer), and one from before a conversation whose end alone is
  read waits for the whole; `rush serve` pages them by time the same way. `TaskStarted/Updated/Progress/Done` and
  `Background` keep `Session::jobs()` (`Job`, Go's jobs.go: running,
  backgrounded, ended, a shell task with no call of its own given a
  stand-in step); a task that ends or fires puts the turn the agent wakes
  for down to it (`Turn::from`/`cause`/`command`), and a turn's end ends
  the foreground ones. `MessageStart`, `Quota`, `Billing`, `Commands` and
  `Other` are the host's, as in Go. A background job shows under its
  step (see "A session's runs"). A step that ran an agent is drawn as that
  agent's row: a spawn_agent call from its input, a shell command once
  the UI hands the renderer the agent it found (`Options::ran`, Go's
  SetChildren with one child). `Options::kids` are the agents a step
  ran with their own sessions (`render::Child`): one found draws its
  steps under its row while it works or once opened, and what it said
  back as its body; several are a row each under the step (Go's fan). An
  explicit host parent keeps the child in the subagents view even
  before its launch step arrives. A known call id takes precedence
  over timing. A background child stays live after its launcher returns.
  Codex replays the inner dynamic `run_agent` call id and result, as it
  does live. With no transcript the reader uses the host
  replay, or the last saved answer while asleep. An explicit session id
  also unfolds that row for a single monitoring command. `session read`
  keeps the parent’s follow-ups and the child’s replies with their peer
  labels, deduplicating the replay and archived exchanges. A one-shot
  `--render` stops following a live host at the first info after replay. An
  opened spawn_agent row names the agent alone, its task under it
  (spawnName, brief). `Options::kind` is the session's own harness
  (session.rs, Go's kindOf). `Session::watch_shells` and `running_part`
  (chainrun.go) say which command of a running chain runs now;
  `Session::writes` the files a command sends its output to.
- **Reading a transcript back.** `rush_core::adapter::MessageDecoder` turns a
  transcript's message lines into events, one per transcript (it remembers
  the calls whose results are still to come). `convo::Tail` takes a
  `Decode = Arc<dyn Fn() -> Box<dyn MessageDecoder> + Send + Sync>`
  (`convo::decode(rush_claude::messages)` in tests; rush-ui builds one from
  the registry's native agent, `Native::messages`) and frames Claude
  Code's transcript format (prompts, notices, compactions, hooks) itself,
  as Go's convo does.
- **Following a transcript.** `convo::Tail::fetch_most(most)` reads at
  most `most` bytes of what's new and parses it off the UI thread into a
  `Fresh` (`more`: there's more written, fetch again now; a line cut by
  the slice's end waits for the next). rush-ui's tail worker fetches
  `TAIL_SLICE` (512 KiB) at a time and sends each on a lane of one, so
  the UI applies a slice per step and a 20 MB flood or a rewritten file
  never holds up typing. `fetch()` still takes everything, for one-off
  reads. A rewrite is noticed by the file's identity as well as its
  size (`rush_core::adapter::rewritten`, device and inode): a transcript
  renamed over by an equal or longer one starts over too. A line longer
  than a slice is kept as read, not copied per slice.
- **Drawing a window.** `convo::Renderer` draws a Session a window at a
  time (Go's RenderWindow, convo/window.go): `count(s, o)` is the rows
  the whole session has as counted now (each turn as last drawn, else at
  an estimate, Go's `estimate`), `window(s, o, from, to)` draws only the
  turns holding those rows and returns `(base, total)`, `rows()` gives
  those turns' rows from `base`; `turn_row(i)` / `turn_at(row)` go
  through a Fenwick index in log time. Drawn turns are counted as drawn
  from then on, so a caller whose rows moved draws again (up to three
  passes, as Go's ui does). At most `KEEP_ROWS` (20,000) rows of drawn
  turns are kept, the longest unused let go first, never those of the
  last window. A Session has a `serial()`, so a renderer never mistakes a
  session started over for the one it drew. `render` (every row, for the
  dumps) and `total_height` (lay out every turn) are still there; `tail`
  is a following view's last rows. A link's lookup landing
  (`linkinfo::lookups_gen`) makes the next window draw again; counting
  keeps the rows last drawn, so what a frame drew and what a click
  reads are the same rows. A Bash call rush ran as a script
  (`Options::scripts`, a `ScriptView` by call id) is drawn as the file
  it ran from: the line it's on and for how long, each line's time, its
  breakpoints and the held marker (render/scriptdoc.rs).
- **The open conversation's view.** rush-ui's `SessionView` keeps its
  `Options` between frames (folds in `o.open`, never cloned per frame)
  and where it is as `Pos::End` (following) or `Pos::At { n, off }`
  (scrolled up: `off` rows into turn number n), so the view stays put
  while rows are added below or counted again above. A frame lays it out
  once (`body`); home is the real first row; the keys read the window
  last drawn. `SessionView::follow(agent, now)` is Go's followTail: on
  each list reading and each slice, a live turn is ended (`TurnEnd`
  "done", its running steps lost) when the agent isn't live, and
  `Session::info` takes the list's cwd, cost and model.
- **Tool calls.** `rush_core::tool::{Call, Kind, Input, Output}` are the only
  tool model. Each adapter reads its own tool names and inputs into them
  (`rush_claude::tools::{kind_of, call, output}` for Claude Code, reading an
  input field by field until one of the wrong type, as Go's decoder does);
  a Call keeps the input as sent in `raw`, an Output the result in `raw`.
  The conversation keeps each step's Call and Output as made, and keeps
  the step in Claude Code's words too (`Step::tool`, `input_json`,
  `result_json`; another agent's call put as the Claude tool of its kind,
  convo's words.rs) because the renderer still reads those, as Go's does.
- **Doing words.** What a call is doing ("running pnpm test") is
  `rush_core::tool::doing`, the one copy. An adapter with words of its own
  for some tools is a `Describer` (Claude's: `rush_claude::tools::doing` /
  `describe`); `Registry::doing(kind, call)` says the adapter's words, else
  tool::doing's. List rows say them that way (Claude's preview through its
  Describer); the conversation has no doing line yet, and says it the same
  way when it does, so the two never differ.
- **Links.** A run of text that links somewhere carries it in its
  style: `Style::link` is a `text::Link`, a number for its URL kept once
  per process, so a Style stays Copy and 16 bytes and cutting, wrapping
  or recolouring a row keeps its links (Go keeps OSC 8 escapes in its
  rows). The conversation links markdown links, bare URLs, image chips
  and the files steps name (`Style::linked`); `text::link_at(line, col)`
  reads one back for a click. rush-draw keeps each cell's link beside
  it and writes OSC 8 around a linked run (term.rs diffs and writes the
  frames itself, so a cell whose link alone changed is written again),
  so the terminal opens it on cmd+click; as Go's renderer, not where its
  colour profile would be NoTTY (off a terminal, TERM unset or dumb,
  unless CLICOLOR_FORCE). `Headless::ansi` (`--render`) writes them too,
  as Go prints its view's escapes. A link of rush's own scheme
  (`rush:agent/…`, `rush:message/…`, `rush:shell/…`; `Link::is_own`) is
  read back for a click like any other but never written (Rust-only: Go
  wrote them): no terminal can open one, and a terminal with a menu for
  every link (Terminal Decline) answered a click on it with Open and
  Copy. A right click on one does nothing, as on a picture. Going in,
  rush sets private mode 5387 (Terminal Decline's, ignored elsewhere):
  it has menus of its own for the links it shows, so a right click on
  one comes to rush there too, as in every other terminal, and the menu
  that opens is rush's everywhere (Rust-only).
- What a click takes besides rows and tabs (a key in the bottom row with
  its words, a column's name, `[ ]`, "N more lines", a Getting started
  step, the picked agent's preview) is found on the frame as drawn
  (`frame/taps.rs`). What lights under the pointer comes from the same
  list, so the two can't differ; a test clicks across the whole Agents
  screen to hold that.
- **Widths** (Rust-only). Text is laid out a grapheme at a time, at
  the cells the canvas draws it in: `rush_core::text::grapheme_width`
  and `graphemes` are the one measure, used by rush-draw's canvas, the
  conversation's `Txt` (width, take, skip, wrap), ui-base's `cut` and
  the word under a double-click. "⚠️" is two cells and "👍🏽" two, never
  their chars' sum, and a cut or wrap never splits one. ASCII goes a
  char at a time, and text of lone chars (`text::lone`: Latin,
  punctuation, symbols, box drawing) without segmenting.
- **Images.** Events carry an image's bytes (`event::ImageData`); the
  conversation keeps only `convo::Picture { media_type, bytes, path }`.
  Prompt images in a transcript are measured from their base64 without
  decoding it.
- **Claude's message types** (`Message`, `Block`, its base64 `Image`) are
  private to rush-claude; `rush_core::message` is gone.
- **Event size.** An `Event` is at most 200 bytes (a test holds it there):
  the rare or big variants (`Exchange`, `Init`, `Approval`, `CallUpdated`,
  each holding a call with its input) are boxed, since events queue per
  session and the host replays them in streams.
- **Running sessions.** `Driver::start(options, sink: Arc<dyn Sink>)`.
  The adapter's own reader thread calls `sink.event(ev)` for each thing
  the session says, in order, and `sink.ended(err)` once, last (Go's
  closed Events channel and its Ender). The caller keeps no thread or
  channel per session: `Tagged { key, tx }` is a Sink that sends
  `Said::Event(key, ev)` / `Said::Ended(key, err)` into one channel every
  session shares, which is the host's queue. `event` and `ended` never
  block: they run on the agent's only reader thread, so a sink that waits
  stalls the agent. A sink feeding the UI uses
  `rush_draw::Sender::try_send` (never waits; a full lane hands the
  message back as `TrySend::Full`) and keeps what it couldn't send on its
  own side, coalesced or buffered; never `send`, which waits while the
  lane is full. `Conn` is `Send + Sync`, so
  the host answers an approval from one thread while another sends; it
  has no `events()` and no `err()` any more.
- **A hosted session's conversation.** Once rush-ui's link reaches a
  host, the host's info and config are read again (session_core's
  `live::pre_for`, Go's preFor) and the conversation starts from the
  transcript up to where the host's replay begins: the last
  `PRE_TAIL` (2 MiB) of it first, Partial, then the whole of it off the
  UI thread with the host's lines that came meanwhile (`Conn::since`)
  put on top, taking the end's place through `SessionView::take_whole`.
  Another machine's session (Rust-only) has no transcript here, and its
  link says it from the start: its last messages are asked for beside the
  dial (`Hosts::end`, `attach::end_of`) and shown at the bottom, the whole
  put together on the link's thread (`Coming`) and swapped in once the
  link says it's all in (`Said::Ready`). None of it is drawn on its way,
  and one cut short never takes the end's place. 1,500 questions (2.2 MB)
  over a link held to 1.5 MB/s: the newest messages in 0.2 to 0.4 s and
  nothing moving after, where beta.50 ran down the page for 2 s.
  The host's info gives the conversation how it began
  (`convo::Info::{id, kind, effort, started_at, started_by, spawned_by,
  started_from}`) and its commands event `Session::commands`, which the
  first turn's opening card draws (render/opening.rs, in the turn's key).
- **An ask stays shown till it's answered.** A client lets the main
  agent's asks go when its turn ends, and the ring trims old turns
  whole; an ask that outlives its turn (Claude Code asks whether to turn
  on the mods it writes outside any turn) was gone from the view while
  the host still held the session blocked on it, every message queued
  behind it. The host says each ask still open again after every turn's
  end, and a trim puts the latest line of each open ask back at the
  ring's end (rush-host `server/openasks.rs`; Go let both go).
- **The split view keeps the Rush bottle.** Beside it the place tabs
  come first, their pages next and fleet counts below. The conversation
  gives the title and state room before adding an optional handle.
  The connection hint leaves the harness name to the agent label.
  When no host supplies a kind, the opening card uses the provider
  that listed the session.
  Ordinary agent exchanges fold to one selectable row each. Opening one
  shows the full card. Images and pull request news keep their own views.
- **A session belongs to its provider and profile.** For a capability
  the provider leaves to its harness, the registry uses that harness's
  reader in the provider's own folder. A shared plan home is listed once.
  A hosted child can show its work before its session file arrives. Its
  host id holds its place as the transcript and session link become
  available. Task progress fills the dock until a reading can supply
  activity, step counts and timings.
- **A subagent's ask is its parent's.** A spawned agent waiting on you
  is folded under its parent like one at work (Go kept it a row of its
  own): the parent's row is blocked on it, saying who asks what, and
  needs you until you've looked at the parent since it asked
  (`fleet::spawn`'s `Ask`). The parent's session shows the ask as a card
  above the box, after its own (`session_cards::subask`, fed by
  `HostInfo::sub_asks` from the spawned runs' `Spawned::{needs,
  asking}`, the child's `Info.asking`); alt+y and alt+n answer it on the
  child's host (`Hosts::answer_spawn`) and alt+o opens it, whatever's
  typed; bare y, n and o only once ↑ gives the card the keys (it never
  takes them as it comes), a denial then telling the child why with
  what the box holds. Typed words and enter are the parent's message,
  as ever. A child's question
  (`Info.questions`, apart from the permissions in `Info.asking`) is the
  session's own question card there, saying whose it is, its answers
  sent to the child's host (`Hosts::answer_spawn_question`); so is its
  decisions block (`Info.decisions`, done or not), its answers sent it
  as a message (`Act::AnswerSubDecisions`, `Hosts::send_to`). What the
  agents a child started ask in turn comes with the child's
  (`hosted_runs`' `nested_asks`, `SpawnAsk::{host, who}`), answered on
  their own hosts, and the list's fold is worked out before anything
  folds, so a grandchild's ask reaches the row on top whatever order
  the rows are read in (`fold_spawns`' `up`, `top`). An answer sent is
  kept off the card (`SpawnRun::{mark_answered, take_asks}`) until the
  child's info no longer lists it, so the card doesn't come back while
  it's on its way; an answer to a request no longer asked is no error
  (`still_asks`). One waiting on what only its own session answers (a
  plan, a question rush can't take here) opens that session on alt+o:
  the fleet stops folding it (`Handle::unfold`) and it's opened once
  it's a row (`spawned::open_session`, `Core::open_on_load`); alt+o on a
  hosted run open on the conversation's page, or in its box, does too. A spawn
  missing from `MISSED_GONE` (2) lookings in a row is taken for gone
  (not live, asking nothing, ⏹ stopped), so its parent's 2 s look stops;
  one that ended carries its host's end (`Spawned::ended`,
  `spawns::hosted_end`: ✗ failed on an error, ⏹ stopped when its host
  was lost, else ✓ done), as a Claude subagent's does. A sibling
  start_agent started (`Spawned::beside`) is never a run of the caller's,
  and a start_agent call has no window to claim one. Started beside
  is so whatever else its Meta says (`rush_core::agent::subagent_of`):
  `rush session start --meta startedFrom=…` from a session's shell no
  longer adds spawnedBy, and one that has both (started before that) is
  still a row of its own, the fleet dropping a link an older reading made
  (`Loader::unlink`), its `?` and what it asks on its own row. What it
  asks is a card in the caller's conversation too, as its runs' asks
  are, and so is what a hosted run no step's window holds asks
  (`Runs::askers`, kept only for their asks: not runs, nothing to open
  but the session itself, which "Open it" does); before, both were
  dropped, and a run folded into its parent's row asked from nowhere. One name for a
  child everywhere it's told of (`rush_core::agent::sub_name`: "Codex ·
  fix the flaky test"). A folded run's row under its parent says it
  waits on you (●) or, a minute after, how it ended, not a spinner
  (`SubagentTile::{waits, ended}`). A parent
  whose live child asks needs you with its own host asleep too
  (`Agent::sub_asks()`, a count in `subs.asking` that fits the stats'
  padding: rows stay 1280 B); the menu bar's notification for it opens
  the parent, its buttons answering the child on the child's host
  (`Agent::sub_asker()`, the parent's subagent tile marked `asking`;
  the wait's and op's `via`). Decisions a child ended on are its
  parent's, never folded up; a child's usage limit carries on at the
  reset rather than asking. docs/subagents.md has it whole.
- **A host's lines in a burst.** A session streaming big tool results
  makes tens of thousands of lines a second. Each end of a host's socket
  asks for 4 MiB (rush-host `sys::widen`; macOS gives 8 KiB, so the
  host's writer and the client took turns every 8 KiB), the client reads
  256 KiB at a time, and the host lets a client go only once 32 MiB
  (`CLIENT_BEHIND`, four rings) wait for it, never waiting on it itself
  (Go: 4096 lines, passed in a tenth of a second, so the list's preview
  was let go, replayed and let go again through a burst). The UI's
  follower (session_core `live::follow`) never waits for the UI: what it
  reads while the UI is busy gathers (`Gathered`), and one message takes
  all of it, at most `TAKE_MAX` lines a turn. A host's writer passes its
  own lines (info above all, sent on every step) on without taking them
  apart (`lines::is_host_line`). Live bench, a session flooding (`flood
  15000`, ~90,000 lines in 2-4 s) with the list's preview on it: let go
  and dialled again 4-5 times a burst before, so 7-66 thousand of the
  lines came and the rest as replays; none after, all 90,000 taken.
- **Reading history.** `HistoryReader::history(session, before, most,
  each)` hands events to `each` a slice at a time, each slice read from
  at most `most` bytes of transcript (`SLICE` = 1 MiB by default); `each`
  returning false stops it. `read_history` joins the slices for callers
  that want the whole. `HistoryFollower::follow_history(session)` gives a
  `Follow`: `next(most)` returns a `Slice { events, reset, more }` of
  what's new since the last call (`more`: call again at once; `reset`:
  the file was rewritten, start over), and `wait_on()` names what to wait
  on before calling again: paths (for `fswait::Watcher`), a descriptor,
  or, for a remote log, how often to ask. Nothing in it polls or blocks;
  the caller owns the waiting and stops by not calling. The order is
  fixed, so a write between the last read and the wait is never missed:
  watch what `wait_on()` names, *then* call `next` until `more` is false,
  then wait, and round again (a path replaced is watched anew).
  `rush_sys::fswait::follow(follow, most, stop, each)` is that loop
  (`each` gets each non-empty slice or a failed read; false stops it);
  use it rather than one of your own. A Follow notices a rewrite by
  file identity as well as size (`adapter::rewritten(&mut seen, off,
  &meta)`), so a file renamed over by a longer one resets.
- **Adapter parts.** An adapter implements the part traits it can and
  names them once in its `impl Adapter` with `rush_core::has!(previewer:
  Previewer, discoverer: Discoverer, …)`; the rest stay None. A part
  that is only half there gets a default rather than a stub:
  `RunFollower::subagent_runs` is `Option`, None while an adapter only
  counts its subagents.
- **What runs is the agent's own word (Rust-only).** A session rush hosts
  has Claude Code's list of what runs in the background
  (`Info.background`), which goes over what the transcripts say of a run
  (`RunsNow`, `SubagentRuns::set_now`, in the list and the open session
  alike; serve's list for the phone goes by it too). The transcripts alone got it wrong both ways: a run whose end was
  never written, or that was sent a message it never took up, read as
  running for as long as its session's process lived, and one ended once
  and woken since could read as ended (on 2026-12-27 a session's 14 running
  agents had all been said to end). A run in the list runs, however quiet;
  one that isn't doesn't, unless the turn under way waits on it or it wrote
  in the last 90 s.
- **Who reads an agent.** Only its adapter. The binary registers each
  adapter with `rush_core::adapter::global()` as it starts
  (`rush_claude::Claude::new()`); everything after asks the registry.
  rush-fleet's `Loader::new(registry)` makes the list's rows from each
  adapter's parts: `Discoverer::live/past` (a background job is a Session
  with `job` set and its own state word in `state`), `JobKeeper::workers`
  and `watched`, `TranscriptLocator`/`Transcripts` (where a session's
  transcript is, and where it moved), `SpendReader` (one scanner per
  adapter, kept for the process), `RunFollower::count_subagents`. Each row
  says which adapter found it (`Agent::kind`). `Loader::watched()` is what
  to watch for a new reading (a transcripts folder's subfolders listed
  again only once its mtime moves), with `Loader::rush_watched(&hosted)`
  for rush's own (its state folder, the sessions folder and each
  session's, the shared usage readings: a rush session starting a turn
  wakes the list), and `Loader::changed(paths)` passes
  what the watcher saw change to each adapter's `Discoverer::changed`, so
  what the adapter keeps (Claude's projects listing, otherwise read again
  every 15 s) is read again at once. A pid the daemon's roster names
  counts only if it is the agent's program by name
  (`rush_sys::proc::comm`, Go's isProgramPID); a session file's pid only
  if that process started by the time the session did, so a reused pid
  isn't taken for it. Rows, previews and Spend are `PartialEq`, so a
  reading can be compared with the last. rush-ui reads previews, context windows and
  names (`registry.harness_label(kind)`, never "Claude Code" written in)
  through the registry, and opens any agent's conversation through it
  (`session::Source::of(reg, agent)`): an adapter whose sessions write
  Claude Code's transcripts is read by `convo::Tail` with the native
  agent's decoder (`convo::Decode`, `Arc<dyn Fn() -> Box<dyn
  MessageDecoder>>`), framing prompts, notices and compactions as Go's
  does; any other by its own `HistoryFollower` (`worker::spawn_history`,
  through `fswait::follow`; `Note::History { events, reset, more }`),
  else read once by its `HistoryReader`, each slice sent once the next
  is read so the last says it's the last. Codex and Pi preserve saved
  message and turn-end times during local history replay. A live host's
  clock still wins. With no known start the header shows the state alone. `SessionView::caught_up` is
  whether the reading has reached what's written: a transcript's turn
  is ended for a stopped agent only then (between two slices it's still
  being read), and an adapter's history's never by the list (Go's
  followTail needs a tail). A reset keeps the info the host saved.
  rush-ui and rush-fleet don't depend on rush-claude (only their tests
  do); the binary does, to register it and for `--dump`'s daemon column.
- **Pi compaction.** Rush links a compaction to the next successful
  top-level reply with measured prompt usage on the same model and branch.
  The next prompt includes new input and cache reads and writes, excluding
  generated output. It can include intervening tool results, so it stays
  separate from the size immediately after compaction, which Pi leaves
  unknown. The transcript and `rush why` (`compaction-prompt`) report
  counts and, when available live, time from Pi's turn start to its first
  nonempty text, thinking or tool delta. Missing cache counts stay unknown.
  Two compactions at most ten measured replies apart with each next prompt
  at least 90% of its prior size trigger a warning. A smaller result resets
  the warning. Pi file replay rebuilds counts on the selected branch without
  inventing timings. A new RPC connection starts with no pending measurement.
- **Riders start through their harness.** An adapter that runs a
  provider in another's program (Ollama in Claude Code, Codex, Pi,
  Vibe; the cross pairs) holds the registry and starts a session by
  readying StartOptions (env, flags, its own config folder) and handing
  them to the harness adapter's `Driver` from the registry ("rush can't
  run <harness>" while none is registered); its sessions and history
  are the harness's, read the same way and given its own kind.
- **Copilot and dsh run over ACP** as Go's do: each holds a rush-acp
  `Agent` (Go's `cli`) and its Driver hands it the start its
  `acp_options` ready (gh's token and COPILOT_HOME; no mode and
  DSH_HOME).
- **Grok runs over ACP** on the user's own `~/.grok`, so its sign-in,
  settings and sessions are the CLI's. What Grok adds to ACP (background
  commands, subagents' steps, questions, plans, a turn it begins itself)
  is read in `rush-acp/src/grok/live.rs`. Yolo is rush's own mode
  (`Options::approves`): the agent stays in its first, or in none when
  it has none, and rush allows each ask once, a plan too. The account,
  plan and weekly allowance come from
  `grok whoami` and `grok usage`, never from its credentials file; a
  turn's cost is its tokens at list price. Grok keeps past conversations
  in SQLite blobs rush doesn't read, so there is no list of them: the
  conversation `session/load` replays is held back (`Conn::past`) and
  the host records it only when its own ring is empty. Grok asks the
  kernel to end it with the thread that started it, so an ACP agent is
  started by the thread that reads it to its end.
- **Native** is the transcript half of Go's Native (`messages`,
  `kind_of`, `call`, `output`); the host's half, reading a live session's
  lines (`line`, `message`, `neutral`), is `NativeStream`; rush-claude
  has it (a live line's message is read by the same `neutral::Neutral`
  as a transcript's).
- **Claude Code live** (rush-claude's `headless`, `conn`): `claude -p`
  speaking stream-json. A session has three threads, each blocked until
  there's something to do: the reader (decodes each line and calls the
  conn's handler, then its end), the stdin writer (writes queue, so no
  caller waits on Claude Code) and a stderr tail. A `Reader` dropped
  unread (or with no thread to read on) ends Claude Code and tells the
  session's end, so `stop` and `err` never wait for good. The conn answers what
  is its own (rush's tools' MCP messages and approvals, control replies
  someone waits on) and pushes the rest, as rush's events, into the
  caller's Sink. A control request waited on (Asker, ContextReader) is
  bounded by a minute, as Go's callers bound it. A ~/.claude session
  runs in the home of the login in use (`Claude::run_as`). Not yet:
  sharing the plan usage Claude Code reports with other rushes (its Quota events reach the host, which
  keeps them: keeps_quota is false).
- **Errors that are Gone or Elsewhere** in an agent's own words have it
  as their source: `adapter::caused_by::<Gone>(&*err)` asks.
- **What rush-claude's adapter has today:** Homer, Discoverer, JobKeeper
  (pins and PR links empty for now), Transcripts, TranscriptLocator,
  Previewer, SpendReader, RunFollower (its runs read by subruns.rs),
  Pricer, FastPricer, ContextWindower, Describer, Native, NativeStream,
  HistoryReader, HistoryFollower, Driver, Orphans, Rewinder, SpawnFinder,
  Querier, Joiner, Pinner, SessionsViewer, Dispatcher, Stopper, Remover,
  Replier, Attacher, Loginer, Screener, Mover, Programmer,
  ProjectFolderer, LoginHinter, Made, Keyed, Speaker, Worded; and
  Accounts, QuotaSource, SignInReader, PlanReader (logins kept in rush's
  vault, each with a home linked to ~/.claude: accounts.rs, login.rs,
  home.rs, oauth.rs, usage.rs), Chooser, DefaultModeler, Commander,
  SkillRooter, Brancher, ModelNamer, Attributor, MediaReader, Compacter,
  Publisher, LastQuotaReader, Summarizer, StatsReader, SettingsFiler,
  StatusLiner, StatusLineProfiler, SettingsPager, BuiltinDefNamer,
  Definer, Plugger, MemoryReader, Timeliner, Scratcher.
  `Claude::find_logins`, `refresh_login`, `renew_login`, `use_login`,
  `adopt_login`, `forget_login` are Go's state.LoginKeeper, and
  `Claude` is rush-state's `vault::LoginKeeper` through them (the binary
  registers it with rush-ui's `accounts::logins::register_keeper`).
  Unlike Go, a refresh token Anthropic called revoked isn't sent again
  by that process (only a new sign-in is tried); a reading whose
  sign-in can't be refreshed says why (revoked, or in use by a running
  Claude Code) until the next try, not "sign-in expired"; and a failed
  reading's reason is kept beside the last one in usage.json, so the
  rows say it beside the numbers that still stand (oauth.rs, usage.rs).
  A failed request (not a sign-in's own trouble) is also kept there as
  one more failure in a row with when, as quotas.json keeps other
  agents' (`usage::refresh`): every process then waits
  `usage::backoff` (5, 10, 20, 40, then 60 minutes) before asking
  again, where Go asked every 5 minutes from each. A read has Go's
  30-second deadline (`usage::Deadline`; requests ask `usage::within`).
  One that ran out of time, a provider's program ended at its limit
  included, says "took too long, will try again" (`usage::TOO_LONG`).
  Codex's credits (bought for use past the plan) are kept on the
  reading as `Quota::credits`, balance and all ("65,988 credits"),
  Rust-only; a reading that doesn't say keeps the last one's
  (`usage::record`). Credits on hand are room (`Quota::room`): a tier
  still picks the account, auto-switch doesn't count it out (it moves
  to an account with plan room when there is one), and its meter says
  "credits" in yellow rather than "out".
  efficiency.rs reads transcripts into a
  `Figures` trait, which the efficiency module's File will be. Its
  features are Go's (claude.go:62): Compact and btw through the host's
  control requests, cd and add-dir through its cd op, a hand-off in
  through a history carried or told.
- **What rush-codex's adapter has:** everything Go's has: Discoverer,
  Driver (its Conn is an Answerer and a TaskStopper; `set_effort` is
  its own, the Conn trait has none), HistoryReader, HistoryFollower,
  TailReader, HistoryTailBeforeReader, QuotaSource, ResetSpender,
  Accounts, Chooser, ModelLister, MediaReader, ChildFinder, Spawnable,
  Programmer, Publisher, LoginHinter, ProjectFolderer, Made, Keyed,
  Speaker; no Previewer, SpendReader or Pricer, as Go's has none. A
  rollout tells a turn twice (response_items and item_completed items);
  Go reads a turn whole to choose, so its follower gives the whole
  history every time. Here a turn's events are given as soon as which
  telling they come from is settled (its first item says). At the live
  end of a file a follower also shows an unfinished response-only turn,
  including child activity. If its first item arrives later the follower
  resets once to replace those responses with the richer items. The
  live Conn's reader thread pushes into the sink as it reads; the sink is
  told `ended` once the app-server's output ends. Until `start`
  returns, what is said waits in the Conn, then goes on in order; a
  start that fails tells the sink nothing, not even `ended`.
- **Codex beside Claude Code on one project** (Rust-only, 2026-11-14).
  A thread rush starts reads CLAUDE.md where a folder has no AGENTS.md
  (`project_doc_fallback_filenames`, config.toml's own names first),
  and the user's `~/.claude/CLAUDE.md` in its developer instructions
  when `~/.codex` has no AGENTS.md (`reach.rs`). Its workspace sandbox
  may also write the repository's git folders and rush's own
  (`writable_roots`, at thread/start and in each turn's policy): Codex
  keeps `.git` read-only even inside a writable root, and a worktree's
  lives outside it, so without them a commit fails on `index.lock` and
  rush feed, memory and watch fail on rush's folder (tried with `codex
  sandbox`, 0.169.0). The common dir alone isn't enough: Codex also
  shuts the worktree's own git dir under it, so both are listed. An
  agent that isn't Claude Code is told the project's memory notes, kept
  in Claude Code's folder, and to add one with `rush memory add`
  (rush-host `memshare.rs`). A model config.toml sets that its models
  cache doesn't list yet (gpt-6.2-sol) is listed first, and a whole
  `gpt-…` id goes to the server as named. Codex's hooks (`[features]
  hooks`, on by default) take Claude Code's hook input as it is (its
  shell tool is `Bash`, the command `tool_input.command`), but run only
  hooks the user trusted (config.toml's `hooks.state."<key>"
  .trusted_hash`); one passed with `-c` for a session is skipped. So
  `StartOptions.bash_hook`/`tool_hook` aren't passed to Codex: Settings ›
  Harnesses › Codex › rush's gate and context guard (off; asked first)
  writes `'<rush>' gate hook --codex` into hooks.json in Codex's folder
  for PreToolUse and PostToolUse on `Bash` and PreCompact, and trusts
  each with the hash `hooks/list` reports, by `config/batchWrite` on
  `hooks.state` (a key path is split at dots, and a key is hooks.json's
  real path, so it's written as a table); every Codex session after,
  rush's or not, runs it (`rush-codex/hooks.rs`). The key is
  `<real path>:pre_tool_use:<group>:<hook>` and the hash the hook's own,
  the same at any index, so off moves the trust of a hook of yours that
  moves up. A session start re-trusts it when it names another rush (an
  update moved it). `--codex` answers as Codex keeps an updatedInput:
  only beside `permissionDecision: "allow"`, which still goes through
  Codex's sandbox and approvals (tried); without it the rewrite was
  dropped. A rewrite (gate run, a long command as a script) writes
  rush's folder, which Codex's sandbox allows only in rush's sessions,
  so outside rush the hook only refuses. Codex's PostToolUse
  `tool_response` is a string and it can't replace a tool's output, so
  the context guard doesn't squeeze there. All tried with codex-cli
  0.169.0 and throwaway CODEX_HOMEs.
- **Kept sign-ins are kept fresh (Rust-only).** Codex refreshes the
  sign-in in its home once it's eight days old, but one rush keeps in
  the vault for an account not in use is never used, so its refresh
  token lapsed and switching to it said to sign in again.
  `Accounts::keep_fresh` (default: nothing) refreshes it. The periodic
  limits read (rush-ui-bars `fetch::read_again`) calls it for each kept
  account, in the rush that leads only (`lead::renews`, as Claude's
  logins). Codex's (`fresh.rs`) refreshes a sign-in last refreshed a
  week or more ago the way Codex does (auth.openai.com/oauth/token,
  client `app_EMoam…`), under the vault's lock. It leaves the account
  alone while any Codex home is signed in as it, or while a home's
  sign-in is in the keyring or unreadable, because a refresh of rush's
  copy would revoke the one in use. A refused refresh token isn't sent
  again, and a failed try waits an hour. Each try is logged as
  `signin-renewed`, with why "kept unused for a week". Signing in again
  to the account Codex's home is signed in as writes that home too, and a
  switch never puts an older copy over a newer one in the vault
  (`accounts::took`, `newer`, by `last_refresh`).
- **Claude's logins are refreshed before they run out (Rust-only).** Each
  read of the limits refreshes a saved login with under 30 minutes left,
  in use or not (`oauth::ahead`), at most one try in ten minutes. A
  refresh token works once, so two that use it at a time sign the account
  out: rush takes the lock Claude Code takes, the folder
  `.oauth_refresh.lock` in that login's home, waits for it, and reads the
  sign-in again before it asks. (Before, rush refused while any Claude
  Code ran on the account, which left a busy one to run out.) A login's
  home links to ~/.claude, but never its locks, sign-in files or the
  daemon's sign-in state (`home::private`): a link to a lock that had
  since gone could be neither taken nor removed, so nothing on that
  account could refresh again. Each start removes such links that an
  older rush made. New tokens go to the home and the vault, each retried.
- **A session signed out puts itself right (Rust-only).** When a turn
  ends for want of a sign-in, the host asks the agent's
  `Accounts::heal(profile)`: Claude's refreshes it, or takes the vault's
  copy when that one works; Codex's takes the newer of the home's and the
  vault's. If it worked the agent restarts and carries on by itself,
  once until a turn is answered (`State::healed`), logged as
  `signin-heal`. If not, the signed-out card shows: enter signs in to
  that account again, `y` tries as it is, and signing in carries on every
  session that waited on it (`logins::continue_signed_out`). rush tells
  hosts to log in again only for a real limit: it used to tell each
  signed-out one every minute.
- **Shared types.** `SubagentStats` is `rush_core::agent`'s (the adapter
  module re-exports it). Processes are read by `rush_sys::proc` (a table
  with `snapshot`, filled only for the trees asked; `Sampler` for one
  tree), files watched by `rush_sys::fswait::Watcher`; no crate keeps its
  own.
- **The fleet** (rush-fleet, Go's internal/fleet whole). A row is
  `rush_core::agent::Agent`, which carries what Go's fleet.Agent does:
  the profile it runs in (`acct`), pinned, put away (`done`), group,
  seen, the job's worker, the main checkout (`root`), the pull requests
  its agent linked (`prs`) and the one GitHub has for its branch (`pr`,
  a `PrStatus`), a rush session's `workspace`, `left`, `decides`,
  `stalled`, its running subagents as `SubagentTile`s, temp work and
  `compaction`. `Loader::load(now)` is Go's Load(true): a `Snapshot` of
  rows, accounts, logins, the machine's processes (`Machine`: the daemon,
  workers, spares, native views, other runs in a terminal, ended
  sessions' leftovers, each with its tree's memory and CPU) and the hosts'
  infos; `load_unsampled` is Load(false), `load_quick` LoadQuick. It reads
  the process table once a load (`proc::snapshot`, one sysctl) and fills
  memory and CPU only for the rows' and machine rows' trees. A table
  that read nothing (the sysctl failed, as it can short of memory) says
  nothing of a hosted row's host, whose kill(0) `InfoFiles` already
  answered: the row keeps its host's pid, so one blocked on you still
  needs you (`needs_you` wants a pid). Rust-only.
  `Loader::new(registry)` reads no state of rush's, lists no rush
  sessions and never asks GitHub (what tests want); `Loader::from_state`
  is rush's: config and overlay from rush-state (names, groups, done,
  seen, hidden), rush's sessions from their hosts' info files
  (`InfoFiles`, read only, until `set_hosts` gives it the host
  module's), the spawn links in the cache folder, GitHub through
  rush-gh's shared `Gh`. Rush's own sessions come through the `Hosts`
  trait (`list`, `config`, `revive`), which the host module implements
  (rush-host's `hosts::Sessions`, which the binary hands the loader);
  `HostInfo` is the part of Go's host.Info the fleet reads. What the UI
  hands in (spend, nudges, plan readings, spawn links, settle, skip past)
  goes through a `Handle`, so it never waits for a load. `watch(every)`
  has the loader watch what it read and reuse its last reading when
  nothing changed (Go's watch.go); `wait` blocks on that watch. Beside
  the loader: `find_worktrees` and each `Worktree`'s `check`, `verdict`
  (the one clean-up rule), `landing`, `settle`, `remove_worktree`,
  `tidy_worktree`, `landed_branches`; `check_folder`; temp work
  (`temp_dirs`, `TempSizes`, `disk_usage`, paced in the background,
  getattrlistbulk on macOS); `look_left`/`remove_left`; what's in rush's
  scratch root no session owns (`find_temp_orphans`,
  `remove_temp_orphan`, Rust-only); the top of /tmp
  (`find_scratch`, `clear_scratch`); `Reaper` for what agents leave
  running; `next_login` and `chain`. Claude's subagent runs are read by
  rush-claude's `subruns::SubagentRuns`, its `RunFollower::subagent_runs`.
  The transcripts are read one after another (the session's, then its
  runs'), so a run's end told after its background launch by their
  times is its end whatever order they were read in, and an end seen
  again counts as late as it's last seen (Rust-only: a run another run
  started, its end in the session's transcript and its launch in that
  run's, stayed running for a day).
- **Honest sizes** (Rust-only, lane F of the disk engine). `disk_space`
  (and `disk_space_background`) returns a `Space`: `on_disk`, each file
  counted once by (device, inode) however many of its hard links the one
  measurement meets, and `freeable`, the files whose every link was met
  (so a file kache's store also links frees nothing, and cargo's own
  deps/ ↔ debug/ links free in full). `disk_usage` is its `on_disk`.
  getattrlistbulk asks for each entry's device, inode and link count too;
  the stat walk elsewhere reads the same from lstat. A heavy folder's
  kept total (`node_modules`, `target`, now also `<name>-target`) is a
  `Space` measured on its own, so a link from inside one to outside it
  is counted on both sides; nothing rush measures links that way.
  A worktree's `size` is its folder plus the cargo targets built for it
  outside it (`built.rs` `tie_targets`, run by the Projects scan before
  it measures): sessions build with CARGO_TARGET_DIR into their scratch
  (<root>/<project>/<session>/<name>-target, under each of `temp_roots`:
  the real /tmp's for new sessions, ~/.config/rush/tmp for older ones),
  2–49 GB each, where its own
  folder is 50–230 MB. A target goes to one worktree at most, by the
  first of: processes working in exactly one worktree name it in
  CARGO_TARGET_DIR (and none elsewhere among those read); the session
  whose scratch holds it works in that worktree alone; its newest cargo
  dep-info (deps/*.d) naming one of the session's worktrees (any, for a
  session working in none rush knows), at most 4,000 files read and the
  answer kept while the deps folders are unchanged; its name as a
  dash-separated part of exactly one of the session's worktrees'. Else
  it's tied to none. Removing a worktree (`remove_worktree`,
  `tidy_worktree`) removes its targets after git removes the folder:
  only cargo targets (CACHEDIR.TAG and .rustc_info.json) in a temp
  folder, each only when no process works in it or names it in its
  arguments or environment; a `worktree-targets-removed` event says
  which went and which stayed. `Worktree::frees` (its `freeable`, or its
  size when unmeasured) is what Projects' summary, Clean up's ticked
  total and rows, the remove confirmation and its "freed" use; the SIZE
  columns stay `size`, and a worktree that can go says "can go · frees
  3.9G" when a twentieth or more of it stays. Measured 2026-11-19 on
  h2recomp's worktrees: h1-hud3 0.08 G → 2.36 G with hud3-target,
  sky-depth 0.08 → 3.88 (sky-target), h1-veh-phys 0.08 → 2.80
  (lane-target), h1-bipd-colour 0.08 → 0.71 (colour-target), each tied
  by its dep-info; a 36 G coord-target names only worktrees since
  removed and stays untied. h2recomp's own target: 15.04 G summed, 14.82
  G with links once, all of it freeable.

Measured (`RUSH_REAL=1 cargo bench -p rush-fleet --bench load` against
`RUSH_REAL=1 go test -bench Real ./internal/fleet`, 2026-10-29, M1 Max,
~760 rows and ~1,200 rush sessions, the machine busy with other agents):
a full load 8.9 ms (Go 9.2 ms); pricing every row's transcripts, none
grown, 6.0 ms (Go 5.7); a load after one watched file changed 8–14 ms (Go
6.3: Go trusts more of its watch, mostly the hosts' folders); a sweep
11.8 ms (Go 10.1). `rush --dump` lists the same rows, accounts and
processes as Go's (other agents' rows come with their adapters).

Claude's spend cache is kept between runs in `costs.json` in rush's
cache folder (version `spend::CACHE_VERSION`). A `costs.json` the Go rush
left is of another format and version, so it is dropped and rebuilt; the
old `costs.json` is removed at the first load. Measured 2026-10-29, ~860 rows:
`rush --dump`'s scan 5.1 s with no cache (every transcript read), 0.14–0.19
s with it (Go about 0.2 s), every row's cost the same either way.

Where the Rust rows' spend differs from Go's on purpose (checked against
the transcripts, 2026-10-29):

- A session's workflow agents (`subagents/workflows/<run>/*.jsonl`) are
  priced with it, as Go's main has since b1e65d57 (before, Go priced only
  `subagents/*.jsonl`). Their cost, tokens and today's share only, not
  their folders or pull requests. A session that ran 13 workflows: Go
  before $94, Rust $847, its transcripts priced by hand $839, Claude's own
  figure (the host's `costUsd`) $912. The first scan after reads them
  whole (~200 MB there, a few seconds); the cache keeps them after.
  Checked again 2026-10-29 against Go built from main: `--dump` with each
  row's today added, all 768 rows' cost and today the same (but the two
  live sessions', which grew between the runs, and one of Go's stale
  `costs.json` totals, below); account today $1,489.65 Go, $1,489.81 Rust.
  Go's Frame patched to scan after its first reading draws clanker's coin,
  `Working 2 · $1,643`, `Earlier 825 · $18,357` and the card's
  `spent $1,062` as Rust does, at 80, 120 and 200 columns.
- Go's `rush --render` prices nothing: Frame asks for the agents'
  transcripts before the first reading of the list, so it scans none,
  and every row of a rush session shows the host's saved `costUsd`
  (an older host summed Claude's running totals: one row reads $506,066
  where its transcript says $0). Its section totals and the background
  card's `out 0 cache 0` come from that. Go's TUI scans after the first
  reading, as `rush --dump` does; compare spend with `--dump`, not
  `--render`.
- Go's `costs.json` keeps totals priced under an older price list (not
  re-priced when the list changed): a transcript reads $3.30 from it,
  $3.66 priced afresh, which Rust's own cache and the host agree on.

Measured (cargo bench -p rush-convo --bench open, a 19.5 MiB transcript,
603 steps): open 35 ms either way; retained heap 2.8 → 3.9 MiB, from keeping
each step's Call and Output once rather than reading Claude's JSON again
on every frame. Go retains about 22 MiB for the same.

## Threads

1. **UI thread**: owns all screen state. Blocks until there's something
   to do: keys/mouse/resize from the terminal reader thread, or results
   from workers. Input waits in a queue of its own and is always taken
   first, all of it, before each worker message, so typing never queues
   behind a flood. Workers' messages are taken for up to 16 ms, then it
   draws once.
2. **Terminal reader thread**: crossterm events into the channel. It
   waits in one `poll()` on the terminal, a pipe SIGWINCH writes to and
   a wake pipe, and asks crossterm only once there's something to read,
   so it can stop reading while another program has the terminal
   (`rush_draw::App::outside`, Go's tea.ExecProcess): the loop pauses
   it, gives the terminal back (alternate screen, raw mode, mouse,
   paste, focus and kitty keyboard modes left; ^C and ^\ the program's),
   runs the program on the UI thread, takes it all back, reads the size
   again and draws whole. rush-ui's side is `Model::exec(cmd, done)`
   (`frame/outside.rs`): $EDITOR through `memedit::edit_then` (the
   memory view's and review's notes, settings' files, ctrl+g's draft)
   and a sign-in sent to the terminal. With no loop (tests) a program
   waits for `Model::run_outside`.
   The kitty keyboard is asked for flags 1 and 2 (`\x1b[>3u`): keys
   disambiguated, and their event types, so a held key's repeats come as
   `Event::KeyRepeat` (handled as a press everywhere) and its letting go
   as `Event::KeyUp` (ignored everywhere but push-to-talk,
   rush-ui-social's `dictation.rs`, which the model reaches through
   `Calls::dictation_released`). `Term::reports_releases` says whether
   the terminal answered the kitty query; without it ctrl+space toggles.
   Both dictations are told the words on screen, most wanted first, at
   most 200 (rush-ui-social's `screenwords.rs`): the open session's
   names; the agents, models, providers and harnesses rush's registry
   knows (Claude, Opus, Fable, Codex, Sol and Sol 6.1 for gpt-6.1-sol…,
   at most 100, read off the UI thread every 5 minutes), on screen or
   not; every session's title and @handle; the @handles and #hashtags
   on screen; then file names and identifiers in the visible
   conversation, and the other sessions' repos and branches: yap as
   a `{"context":{"app":…,"words":[…]}}` line on its socket, re-read after
   a frame at most once a second and only while yap is followed; rush's
   helper in `Command::Start.context`, the first 100 set as the speech
   request's contextualStrings.
3. **Workers**: discovery (sessions/jobs files, process liveness), spend
   scanning (incremental from the last offset), previews, and the open
   conversation (`worker::spawn_read`, one flow for every agent, Rust-only
   in sharing it: Go's twopass.go and warmed, rushmode.go:2064). It reads
   through `rush_convo::reading::Reading`: its last 2 MB first (`end`),
   shown at once with "reading earlier…" above it; then the whole from its
   start on the same worker, taking the end's place with its turns' refs
   renumbered so nothing on screen moves, its last 400 rows laid out as
   the view last drew and its edits worked out, so the frame that swaps
   it in draws little; then what's added as it grows
   (`fswait::follow_grows`). A transcript in the form Claude Code writes
   (`reading::Transcript`, every adapter whose `claude_transcripts` says
   so: Claude Code, and another provider run in it, such as GLM, DeepSeek
   or Ollama) and another agent's history as its adapter reads it back
   (`reading::History`: its `TailReader` for the end, its follower or
   reader for the whole) are the two forms read; an adapter that can't
   read its end alone (Gemini, whose log rewinds; Copilot's remote log)
   has its whole read first, off the UI thread, the same way. The
   read-ahead (predict.rs) reads the same end and keeps only it. Every
   end lands on a line's start found from the file's end backwards
   (`rush_core::tailread`: whole lines only, a last line still being
   written left out, the last line kept however long); every adapter's
   `TailReader` is held to its own whole by `adapter::conform`. A 50 MB
   Codex rollout (ctrl+k, enter): its end on screen 287-626 ms after
   enter -> already there (its end read ahead in ~40 ms), memory with it
   open 133-138 MB -> 77-81 MB, read ahead 85-115 MB -> 35-53
   MB. Each
   watches files with `rush_sys::fswait::Watcher`
   (kqueue on macOS; the one file watcher in rush: `watch` before reading,
   `wait` blocks until a change, a `Stop` or a timeout; a path not there
   yet, such as a jobs folder not made, waits on the nearest folder above
   it and is watched once it appears, with no timer) and sends only
   changes. Discovery's (and the menu bar's) is a `Watcher::many`: where
   eight or more watched paths share a folder (rush's sessions folder,
   Claude's projects), one FSEvents stream on those entries serves the
   quiet ones, instead of a kqueue descriptor each. One that appeared
   since (a session just made) or was written in deep inside (a live
   session's events, a transcript) within the hour keeps or gets a
   descriptor and is told at once; writes inside it then cost nothing,
   as the stream is made again without it. The stream's news is checked
   against each entry's status, so it tells what kqueue would (entries
   added, removed, renamed; a file written), 10-40 ms after the change
   (a few hundred under heavy load; Go's list shows it at its next
   one-second tick). A path moving onto the stream keeps its descriptor
   until the next ask has read it, so nothing between is missed. Each
   worker sends on a lane of its own (`rush_draw::Sender::lane(cap)`)
   holding at most `cap` messages the UI hasn't handled yet; a send
   waits while its lane is full, so a worker can't run ahead of the UI
   (the transcript tail and discovery send on lanes of one: the next
   slice is read while the UI applies the last). A send fails once the
   loop has ended. A thread that must never wait (an agent's reader,
   through its Sink) uses `try_send`, which hands the message back when
   the lane is full. Never send from the UI thread itself. Discovery sends a reading only when it differs from the
   last one sent, and polls (every second, Go's tick) only while an
   agent works or has a process; an idle terminal's own session file,
   watched, says when it starts again. A busy agent's files, changing on
   and on, are read at most once a second (`GAP`): one wait its Stop
   ends, not 50 ms naps (20 wakes a second while an agent worked).
   Discovery also reads what each live agent's processes use
   (memory, CPU, how many): the loader lists the process table as Go does
   (one sysctl), which spawn folding and the machine's rows need, and
   fills memory and CPU only for the trees it shows. A reading while
   agents work makes rush's sessions again and keeps every other row
   (past conversations, finished jobs, other agents' past sessions) as
   the last whole reading made it (`Loader::incremental`,
   rush-fleet loader/partial.rs), so it costs what the sessions do, not
   the hundreds of rows: a whole reading comes when the watch tells of
   anything but a session's own folder (rush's state, the sessions
   folder, a projects folder, a job, a terminal session), when a
   session is new or gone, an adapter's live sessions differ, a past
   conversation no session has was written to (`Discoverer::past_changes`
   numbers each listing), a checkout's branch moved, a kept row's spend
   moved, and at least once a minute. Only the remaining rows' transcripts
   are priced before it, and a live row's preview is read again only
   when its transcript's size or time moved. The menu bar's feed shares
   its watcher with its loader the same way, and reads rush's config and
   state only when they change.

On macOS the UI and terminal reader threads run at an app's main
thread's priority, 47 (rush-draw `qos`): a CLI's threads otherwise share
31 with every compiler an agent starts, and with ten builds going a
frame waited 250 ms to 3 s for CPU (load 160 on 10 cores). It's set as a
priority, not a class: macOS takes the user-interactive class from a
program that isn't an app and leaves it at 31, which is what rush did
until December 2026. Against 40 busy programs on 10 cores, 8 ms of work
every 16 ms: p95 111 ms with the class, 9 ms with the priority. In rush
itself (a letter typed in the Agents box to the letter on screen, 214×60,
40 short-lived compiler-like processes going, 10 cores, 3 × 100 keys
each): p95 55–84 ms and worst 136 ms with the class, p95 2.8 ms and
worst 3.8 ms with the priority; 1.5 ms on a quiet machine. A
program started from a raised thread starts at the default, but a thread
made by one is raised too, so a thread-start hook puts each new thread
back in the default class; housekeeping then lowers itself further
(`rush_sys::qos::background`). What rush starts to keep running still
calls `rush_sys::qos::plain` in its pre_exec.

4. **netwatch** (rush-net): whether the API can be reached. It checks
   once at start, when the network changes, and when a job fails on what
   looks like the network; on Go's timings (2 min steady, 30 s shaky, 5–30
   s down) only while something needs it: a holder of
   `netwatch::want_checks()` (the TUI holds one for its whole life, as
   Go's watchNet starts at Init: the top bar's "net steady / net shaky /
   offline" needs it; a session's host and `--render` hold none), the API
   down, or a job held for it. Rates are read only while a
   `watch_rates()` guard lives (#network). A host's netwatch, unwanted,
   doesn't wake. The TUI hears a change through `netwatch::on_change`,
   called on netwatch's own thread (a try_send): no thread of the UI's
   waits on it.
5. **A host's** (`rush host run`, one per live session, so dozens): five
   with Claude Code running between turns, eleven before (2026-11-02);
   see The host.

6. **Plugin connections** (rush-plugin `rpc.rs`, `rpcread.rs`;
   Rust-only: Go reads each in a goroutine). One `plugin-rpc` thread per
   process reads every JSON-RPC connection made on a descriptor
   (`Conn::new`'s socket, `Conn::lines_fd`'s MCP stdout pipe): it waits
   in one kqueue on all of them, reads what's ready without blocking
   (recv with MSG_DONTWAIT on a socket, whose descriptor the blocking
   writer shares; a pipe set non-blocking) and cuts it into frames or
   lines with the same limits and words as the blocking readers. No
   handler runs on it. While a connection's queue is empty, a reply goes
   straight to its call and a request to a `plugin-rpc-call` thread
   (1 MB stack); a notification, a parse error's answer, a refusal, the
   end, and anything after one of these not yet taken, wait in the
   queue, which a `plugin-rpc-queue` thread works through and leaves
   once it's empty, so notifications are taken in order and finished
   before a later reply or request is taken, as when the reader ran
   them itself. While the queue has work the connection isn't read (its
   descriptor disabled in the kqueue until the queue's thread has done
   it), as a reader running a handler read nothing: a plugin slow to
   take events fills its socket and the broker's bounded queue for it
   drops the rest, rather than this queue growing. Every thread it starts takes on the rush folders
   (`rush_state::thread_dirs`) of the thread that made the connection.
   An idle connection has no thread: plugind with 14 plugins and a
   window had 15+ reader threads, now 1; 20 idle pairs in a test process
   add 1 thread, not 40 (`tests/rpc_threads.rs`). `Conn::framed` and
   `Conn::lines` on a reader with no descriptor keep a thread each.
   `cargo bench -p rush-plugin --bench rpc` (CI's M1, 3 cores, against
   the same socket read by a thread of its own; two runs): a call's
   round trip 60-64 → 44-53 µs; 1,000 notifications 1.04-1.31 →
   1.12-1.39 ms, no clear change (the queue's thread is started again
   each time a burst drains).

### The plugin service's threads (Rust-only)

`rush plugind` keeps no thread per plugin while it runs. Go's has a
goroutine each to supervise, wait, read and write; the port first had a
thread each (65 threads idle with 13 bundled plugins and one other, each
bundled one a `rush plugin run` process of 2-3 threads and ~3.2 MB: 13
processes, 27 threads, 42 MB, 2026-11-02). Now:

- Supervising: a thread starts a plugin and says hello, then ends. Its
  exit, its connection closing or the broker's stop starts what comes
  next on a fresh one (`Runner::hand_off`); only a backoff after a crash
  holds one.
- Waiting for exits: one thread, `rush-reap`, on one kqueue
  (`rush_sys::reap`, EVFILT_PROC), for every plugin process.
- Writing: an outbox has its thread only while something waits to go.
- The memory and files watch looks every 5 s only while a plugin runs as a
  process; the development-mode watch every 2 s only while a plugin is in
  development mode. Otherwise both wait for a reload or a plugin starting.
- Bundled plugins that read nothing of their process's own (environment,
  folder, stdio) and start no programs run inside the broker
  (`rush_plugin::bundled::StartFn`): the same protocol on a socket pair,
  no process, no memory limit (no footprint of their own to measure),
  what they'd print on the way out in their log, a panic as they start
  caught and restarted as a crash would be. That's all thirteen of the
  ones above; the cleaners, ts and haven keep their process. Fourteen
  such plugins started inside a broker, idle, add 2 threads and 1.1 MB
  of footprint (`rush-plugind/tests/bundled.rs`, CI 2026-11-02), where
  thirteen processes held 27 threads and 42 MB.
- The broker's own threads get 1 MB stacks, outboxes 256 KB
  (`rush_sys::threads`).
- Reading: the process's one shared reader (item 6). A handler that
  panics, in any connection, answers its call with a server error
  ("panicked: …") rather than leave it to its deadline.

### The TUI's threads (Rust-only)

No thread waits for a time alone, or for one thing another thread
already waits beside:

- What only waits for a time waits on the UI thread's own deadline
  (`Model::after`, frame/work.rs, in `App::wake_at`): the list's folder
  asks, Projects' 2 s refresh, the plugin picks' first look, and the look
  for updates, which wakes as its last look turns four hours old (it
  woke each minute). Each was a thread asleep (rush-later, rush-updates).
- `Model::later`'s work goes to a thread idle from the last piece, else
  a new one (`rush_sys::threads::Pool`, rush-later, ended once idle 10
  s): none waits behind another, and a reading of the list a second
  apart no longer starts a thread for each piece it hands off.
- `rush reload`'s SIGUSR1 is heard in the terminal reader's poll
  (`Loop::on_signal`), not by a rush-reload thread.
- yap's follower, with no yap running, waits on yap's folder (a socket
  can't be opened to be watched) and looks again a minute on at the
  latest; it looked every 2 s, 30 wakes a minute with its plugin on.

Measured in `crates/rush-ui/tests/threads.rs` (alone in its file), on
CI, 2026-11-02: the whole view started headless (`rush_ui::start`, as
`run` starts it; no terminal, no agents, no plugin broker) keeps 15
threads once the list is read, later's idle ones included (16 before:
rush-updates, rush-net and a rush-later asleep among them; the live
TUI adds the terminal reader, its host link and yap's). An idle minute
on that quiet list, stepped through on the model's own deadlines
(`Model::wake_on`, `Model::instant`): 6 wakes, the chores of Go's tick
and the look for updates (before: 5 here, and rush-updates' minute
besides), 5 frames (a chore draws again only a screen showing more than
the list). The live UI the same day, mostly idle on screen while agents
worked: 22 long-lived threads and many short ones (a thread per later
piece; discovery's gap napping 50 ms), 5.9% CPU over 17 minutes; two
thirds of the UI thread's busy time was the session's dock
(`Session::job_kind` hashing every task's call id for each run, every
frame; `agent_of` making every phase per run) and the Changes tab's
count (copying every file's patches out each frame); see
`cargo bench -p rush-convo --bench jobs`.

### Nothing that waits on the UI thread (Rust-only)

The model's `update`, `draw` and `wake` (rush-ui-base `model.rs`) mark
their thread as the UI's for the turn (`rush_core::offui::ui_thread`).
rush's own helpers for what waits call `offui::check`, which panics in
a debug build (tests included) on a marked thread: a transcript's read
(`rush_convo::Tail::read`, `fetch_most`), a file's tail
(`rush_core::tailread::file_tail`), a program run
(`rush_sys::cmd::output_within`, `combined_within`), the process table
(`rush_sys::proc::snapshot`) and a dial of a session's host
(`rush_host::client::Client::dial_proto`); `offui::fs` wraps std::fs's
reads the same way for code that has no helper. With no loop to hand
work to (tests, `--render`), `Model::later` runs its work at once with
the mark lifted (`offui::off`), as do the view's own read and the other
no-loop stand-ins for a worker. A release build pays a thread-local
read at each check. Its stalls are logged ("Performance testing", UI
stalls).

Moved off it (2026-11-09): what's installed and its profiles
(`Registry::never_wait_from_now` as the view starts: the account rows
read every agent's profiles from disk each frame, and a PATH search ran
every 3 min); Providers' logins' health (read and parsed each frame it
changed); whole config.json writes (now queued with `config::save`'s);
the live mirror's close (it took a lock the typist holds across a write
to the session); another agent's run shown whole (its history applied
on the UI thread each second). Kept, not worked out again each frame: a
run's edits (`Detail::changes`), the open session's split into the
project's and the rest, a list row's view summary, the pairing QR code;
the dock's `job_subs` looks runs up rather than scanning them (`cargo
bench -p rush-ui-session-core --bench subs`).
Then a subagent's run picked: its readings built and laid out on the
reader, a stat of its transcript gone from the UI thread, and a key
drawing two parts of its turn rather than all ("A run's pane").

Still on it, to move (the stall log says which matter):
- `Store::load` the first time the store's asked for (Settings opened
  before the accounts read it), and the accounts' `keep_before` copy
  of config.json without write-behind: not yet checked by `offui`.
- The command bar's This chat, `Session::search_top` over the open
  conversation on each key (memoized, benched by `--bench search`), and
  again on each batch the transcripts' search sends.
- A hand-off's summary of the open session (`switch.rs`
  `conversation_later`), once per hand-off.
- A shell box's fork (`shellbox.rs` `start`), the image paths a typed
  space or paste stats and copies (`look_disk`, `ImageRefs::keep_in`),
  the git remotes the prompt's offer reads once a project.
- The dock's other passes over every run each frame (`Runs::rebuild`'s
  copy of the listed runs, `running` and `state` asked several times):
  CPU, not waiting; benched by `--bench subs`.

## The host

`rush host run <id>` serves one session (rush-host). Its files
(`sessions/<id>/config.json`, `info.json`, `events.jsonl`, `answer.json`,
`report`, `context-start.json`, the views and the inbox) and its socket's
lines are Go's byte for byte (`tests/fixtures`), so a Go UI drives a Rust
host and back. The agent runs through rush_core's Driver; every start's
events go into one queue one thread takes. What Go watches with a ticker
for the host's whole life (idle sleep, away check-ins, a stalled turn,
hung shells, long background tasks) is a timer here, armed only while
there's something to watch: an idle host wakes for nothing. A spawned
agent's wait for its answer waits on its folder rather than looking every
half second.

A host runs few threads (Rust-only). Its main thread waits in one kqueue
(`server/serve.rs`) for its socket's clients, its folder (it stops once
the socket is gone), the process that started it and its quitting, where
Go has a goroutine each and the port had a thread each, the folder's
waking every 30 s. The look at its tmp every 10 minutes is a job on its
timers' thread. With them run its agents' queue and the events log's
writer. Claude Code's session holds one more, its output's reader, which
reads stderr in the same poll; stdin is written by a thread that lives
only while something is queued, and the process group's guard
(`rush_sys::pgguard`) has none: it's reaped as it's released. Idle
between turns, a Claude Code host ran 11 threads (`ps -M`, 2026-11-02),
now 5; `rush-host/tests/threads.rs` counts an idle host's own, 7 → 4, and
`rush-claude/tests/threads.rs` a waiting session's, 4 → 1, each file its
own process. It wakes for its tmp look and its idle timer only, not
every 30 s. A connected client adds two (its reader and writer).

rush-fleet reads hosted sessions through its `Hosts` trait, which
rush-host's `hosts::Sessions` implements over its `Lister` (the fleet
can't depend on the host, which depends on it); it also revives a host
lost mid-turn (Go's Revive), unless the rush follows (below). Beyond Go,
a host lost between turns, awake (it never said it stopped and didn't go
to sleep: killed, or taken down with the app rush ran in), is revived
too, told nothing, as a reload's restart leaves it; Go leaves it stopped
until someone notices. Not into a folder that's gone, and at most once
every ten minutes, as a mid-turn one.

The TUI reaches hosts through rush-ui's `session_core::host::Hosts`,
which the binary sets before the loop runs (`rush_ui::run_with`, the
binary's `hosted.rs` over rush-host's `Client`; `--render` and tests set
none, or a `Fake`). Setting hosts that can start sessions also hands
Accounts its starters (`session_core::start::install`), so a task typed
in the Agents box, `#new`, `#use`, the sheets and `#ask` start a session
through `Hosts::start` off the UI thread; once the list has it, it's
picked and opened. A session rush hosts with nothing on disk yet opens
as `Source::Hosted` and its host's link fills it. A host that sleeps
lets its socket go, the conversation stays, and a message wakes it
(`Hosts::wake`); a stopped one resumes. Showing a live session opens
its host through `Hosts::open` (rush-host's `open::open`, Rust-only): a
refused or missing socket is read against the host's info first. A host
that has gone (stopped, asleep, or ended without tidying, its socket
left behind and refusing every dial) is a stopped session, shown from
its transcript with nothing said; its leftover socket is removed
(`host-socket-removed`) unless a start holds its wake lock. A host still
starting is waited for up to 5 s, its folder and its exit watched. Only
a host that runs and doesn't answer, or a dial failing some other way,
is a failure: said once, in plain words, where the session is (under
its own box when it's open; on the pane beside the list, and in #log,
when the list has the keys), and logged as `session-open-failed` with
its reason and the raw error, so `rush why` shows it. Go said
"couldn't open the session: <error>" under whatever box had the keys,
again at every reading. A send without a view
(`Hosts::send_to`: a spawned agent from its parent's view) waits for its
echo before letting the connection go. The host keeps a gone client's
unread ops either way: a writer whose write fails shuts its own side only,
and a hello whose read wait can't be set (macOS, on a connection already
closed) is read regardless, as Go's is. The binary's tests
run against rush-host's fake host (its `fake` feature) in the test's own
process. Every stop of an agent (#stop, #rm, #kill, #done, ctrl+x, alt+d,
the close question, hibernate) goes through `cmdbar::outside::stop_outside`
(`cmdbar/stops.rs`): a rush session stops through `Hosts::stop_all`, with
the agents it spawned; the cleanup agent's host through `Hosts::stop`. #reincarnate (Rust-only) is ctrl+d twice
and a start: `Hosts::stop_all`, the row kept in the list, then
`Hosts::wake` with nothing to send, so the host starts again at once and
resumes the conversation.
The cleanup agent starts through `CareStarter`, which `start::install`
sets (`care::start_with_hosts`: StartedBy and Meta's why go into its
config). `start::install` also sets `Accounts::switcher` and
`Accounts::hand_over` (`session_core/switch.rs`): a switch on the same agent
paid the same way goes in place as ops (`Op::Model`, `Op::Effort`,
`Op::Permission`, then your message), else the conversation is told (or
carried whole) and `Hosts::hand_over` starts the new host off the UI thread,
waits for it to take the history, and stops the source only if it stayed
quiet; the source is then put away in Earlier. A usage limit's hand-on
(`accounts/handoff.rs`, only where rush leads) uses `hand_over` directly, as
Go's handOff calls handOverMessage. Not yet: carrying on sessions a limit
stopped (`limit_stopped`/`relogin`). With a spawned agent rush hosts open on
the conversation's page, the box under it goes to it (`relay::send_to`, then
`session_core::spawned::send_text`). A run picked from elsewhere (its
step, the dock, a card) or clicked gives that box the keys once it shows,
when a message can reach it; they stay with that run's box however often
it's drawn (`Watch::msg_for`), tab and esc are the view's whatever the
parent's box holds, ↑↓ from an empty box go back through the list, and a
box whose route goes lets the keys go. Messages queued for a Claude
subagent that ended first go back in its box, said under it, never to
the main session on their own; one that didn't go goes back in the run's
box, never the parent's. Editing a queued one, ctrl+enter saves it in
place as enter does, and only where it still is (`Draft::edit_was`).

#reload restarts the view, not the sessions: `rush_ui::run_with` returns
what the next rush starts with (`Model::reload_env`) once the terminal is
given back, and the binary runs the installed rush in its place
(`rush_sys::selfexe::path`, exec), as Go's main.go:290-300. While a view
runs it's listed for `rush reload` (`rush_state::instances`), whose
SIGUSR1 is a #reload, heard in the terminal reader's poll; a hosted view
isn't listed.

### Moving a host onto a new build (Rust-only)

A host moves onto a newly installed rush in place, its agent running on
(`rush-host/src/upgrade.rs`, `server/upgrade.rs`). Asked by the `upgrade`
op, it moves at once, in the middle of a turn or not, unless a move would
lose something: a question or approval waiting on you, a retry or a usage
limit waiting, an answer of the host's being written, a start, stop or
handover under way (`may_move`). A turn, a queue, subagents and background
commands don't hold it up: they once did, so a session with work
always running in the background never moved at all. Then:

1. asks the installed rush `rush host can-upgrade <id>`: a rush from
   before this answers with its usage, one whose adapter can't take its
   agent up says why. Either way the host stays where it is.
2. holds its agent through the Conn's `Upgrader::pass`: the adapter writes
   what's queued for the agent, stops writing, and stops its reader
   between two reads (Claude's reader, and Codex's on its app-server, poll
   stdout and a wake pipe), so nothing the agent says is lost: what was
   read of a line so far is handed on as `unread`. It says it's busy while
   the agent waits on an answer, or while one of rush's own tools works for
   it (a call that came in as it was held counts: `serving`, `served`), as
   the reply would have no one left to write it. Codex's also refuses mid-turn, while a
   subagent or command of its runs, or while a request of rush's waits on
   the app-server's answer (it waits up to 5s for those): nothing is in
   flight, so the next build's request ids, going on from the last one
   used, never meet an answer meant for the old.
3. writes `sessions/<id>/upgrade.json` (0600): its info, the replay ring,
   the session's commands and context lines, its listener's fd, what it
   remembers of the turn under way (`Mid`: when it began, the calls open,
   the commands waited on, tasks, answers owed), and the
   agent's `Upgrade` (pid, fds by name, unread, the adapter's own state:
   for Claude its session id, the kinds of the calls without a result, sign-in, account and control request count;
   for Codex its thread, the last turn to end, model, account and version,
   what the next turn applies (model, effort, mode), its sandbox's
   writable roots, the threads it spawned and the calls that spawned them,
   and the last request id).
4. clears close-on-exec on the listener and the agent's fds (stdin,
   stdout, stderr, and the pgguard's pipe: closed, the guard would end the
   agent's group) and execs `rush host adopt <id> <state>` with the lock
   held, so nothing changes while it goes.

exec keeps the pid, so the agent stays its child and its owner watch,
the list's pid and the session's socket are unchanged. Every other file
closes, clients' connections among them: a client sees its connection end,
finds the socket still answers (the listener's backlog holds the dial
across the exec), and dials again, replayed as after any other let go
(live.rs `resolve_close`). The new build (`server::adopt_with`) reads the
state once and removes it, takes the listener, puts back info (same
generation, its own `exe`), the ring and the rest, takes the agent up
through the adapter's `Adopter` with the same tools, tap and sink a start
gives it (no initialize, no prompt sent again), and serves on. The guard
is taken over too (`pgguard::adopt`), and the agent is reaped by pid
(`reexec::reap`), as no std Child has it any more.

If the exec fails, the fds go back to close-on-exec, the state file is
removed, the adapter is told to `keep` (its reader and writer carry on)
and `Info.upgrade` says `failed: why`. Nothing is ever stopped to move.
An agent busy a moment as it's passed (`adapter::Busy`: Claude Code
awaiting the reply to one of rush's control requests, or asking as it's
paused; Codex mid-turn) isn't a failure: the move stays due and is tried
again every `UPGRADE_AGAIN` (2 s), after `UPGRADE_TRIES` (30) of those
every 30 s, and as its turn ends, the first 30 each an `upgrade-busy`
event (Rust-only: a busy orchestrator's rehost once failed on the first
such moment and left it on its old rush).

What survives: the agent process and its pipes, the conversation, the
replay, queue/hold/away/decisions state, costs, the turn count. What
doesn't: a client's open connection (it redials), timers (idle sleep and
away are armed again; the rest only run mid-turn), a caffeinate held while
away (started again). Adapters: Claude Code's (`rush-claude` conn.rs
`Upgrader` and `Adopter`) and Codex's (`rush-codex` conn.rs, the reader
held in rpc.rs; its app-server is told nothing: no initialize, no
thread/resume); a host on any other agent (ollama-codex included) has
`Info.upgrades` false and stays on its build, as does a remote host or one
from before this.

Who asks: the leading rush's look at the hosts (Settings › Updates,
`watch_hosts`) once the installed binary has settled, without Restart on
install (a move stops nothing); enter on Settings › Updates › Sessions and
`#upgrade` (asked: a failed move is tried again at once); and `rush reload`.
With no view leading (a server you left), the host asks itself as a turn
ends (`upgrade.rs` `follow_install`), when the rush installed where it runs
from is newer than its own. Left to themselves, both try a move that failed
again after 10 minutes (`RETRY_FAILED`), a view at once for a newer rush. The
sweep (`client::sweep_over`) asks every movable host on an older build,
mid-turn ones too (one whose own build is from before mid-turn moves still
waits for its turn to end, that once); hosts that can't
move are counted and said, never restarted. A row whose host's
`exe` is older than the installed rush shows a faint `old` (`old build`
in full) beside its badge.

You can also ask it for one session, stale or not: `u` in the close
question (restart rush, keep the agent running), `#rehost`, and
`rush session rehost <id>`. `upgrade::ask_tree` asks the session and
every session it spawned, theirs too (`Meta spawnedBy`, walked a
generation at a time, each once; sessions started beside it with
`startedFrom` are left out, as they have rows of their own), sending each
movable one the `upgrade` op. Each moves as
above, onto the installed rush even when it's the build it already runs:
rush restarts under the agent, which keeps its pid, pipes and
conversation. One that can't move (another machine's, stopped, asleep,
an adapter without `Adopter`, or a stand-in's host with an owner) is left
where it is and said with why (`upgrade::why_not`). Each ask is logged
as `rehost-asked` (by, root, and whether it was between turns).

Restarting an agent restarts its host too (`client::restart_agent`): the
agent is going down anyway, so there is no old host worth keeping. Every
restart goes this one way: the close question's restart (session and
list), the sign-in card's carry on (`Op::RestartAgent`), and a login
switch's restart of a session still at its limit. The installed rush
(`reload::installed_exe`: `selfexe::resolved`, a Homebrew rush by its opt
link) is asked `host preflight` first, and one that can't run the session
leaves it running, untouched. Then the host is stopped, its agent with
it, and a new host started from the installed rush (the same build or a
newer one, the same way) on the saved config: same id, folder, worktree,
conversation (resumed once it has begun), model, effort and the rest,
with the queue and decisions read back from its info. The text given
(`continue` after a limit or a sign-in) is sent once it's up. Clients see
the connection close and dial the new host. A start that fails is put on
the rush before it (`roll_back`) and the error says why; the config is
kept, so a message or another restart starts it again. It goes through
the adapter interface only, so every agent restarts so. A host's own rest
of its agent (a login moved, a `without` change) stays in that host: it
isn't a restart asked for.

Three host behaviours differ from Go (Rust-only, found benchmarking
against go-final). A host binds its socket as `host.new` and renames it
to `host.sock` once it listens (`server::listen_at`): bound in place, a
starting rush watching the folder could connect between bind and listen,
be refused, and wait out its 10 s deadline with no change left to wake
it. A turn's reply clears what was waiting on the agent only when the
turn began at or after it (`State::turn_from`, `turn_answers`): a task
that ends mid-turn, by its own end or the background list shrinking,
keeps the agent up until the turn that takes its notice up, so the idle
rest doesn't stop that turn (still bounded by `UNANSWERED_FOR`). And
the empty turn Claude Code runs on resume for a stale task's notice
(result `origin.kind` "task-notification", no turns, no text, no error)
ends no turn (`neutral::noop_notice`), so it isn't read as the answer to
the message just sent.

A session's saved folder (`Config.cwd`, where its agent resumes) follows
its agent to the checkout it works in: between turns by the folder the
agent says it's in (`follow_cwd`), mid-turn by three edits or cds in a row
in another checkout (`follow_edits`). It never moves strictly below the git
worktree the conversation is bound to (Rust-only): Claude Code refuses to
resume there. A shell's cd into a worktree nested in the bound one leaves
the binding, so the session stays; entering the nested one
(EnterWorktree) binds it there, so the session moves. The binding is the
last `worktree-state` line in the last 4 MB of the transcript
(`CwdReader::bound_worktree`, rush-claude's `bound.rs`), read only when a
move is about to be made and as an agent is resumed. A session saved below
its bound worktree is started at that worktree's top, if it's there, and
saved there (`back_to_bound`, event `worktree-bound`).

### Moving on from a usage limit with no view open (Rust-only)

A turn that ends on a usage limit moves the session to another saved
login and carries it on, whether or not a view is open. With one that
leads (`instances::led`), the view does it (`auto_switch`). With none,
the session's host does (`server/limitmove.rs`). Nothing is watched and
no timer runs: the turn's end is the only thing that starts it. The rules
are one set, rush-fleet's `after_limit` over `next_login`, with the
profile that waits, borrowed logins and the runaway guard
(`guard::past_pace`, from `weekuse.json` and `guard-held.json`). Given
the logins and the model the session ran, it says to carry on in the
login in use, to switch to another, or to stay stopped.

1. The limit is kept with the login's reading in `usage.json`
   (`FetchedUsage.out`, `LoginKeeper::ran_out`): the window reads as
   100% until it resets, for the view too. The reset is the error's, else
   the reading's, else an hour on. A later reading under 90% clears it,
   once: hit again, it holds until the reset. A limit that's one model's
   is kept for that model alone (`Reading::out`) and the login stays in
   for the others. It's kept before the session reads as stopped, so a
   view never takes its login for one with room.
2. The host takes `logins.lock`, so hosts stopped together go one after
   another. The first switches and tells the other stopped sessions; one
   that then finds the login in use changed and with room only carries on
   (`limit-carry-on`).
3. Every login's plan is read where its reading is over 5 minutes old,
   each on a thread, so a login full an hour ago whose week has reset has
   room. One whose sign-in is revoked or signed out, or that Anthropic
   answers 403 for, is skipped by `next_login` for the view as well.
4. It switches (`login-switch`, by "a session's host") and only the
   sessions a limit stopped are sent the carry-on message; the rest move
   at their next message. A login that can't be switched to is passed
   over (`limit-switch-failed`). With none left, one `limit-no-login`
   event says why for each, and the session stays stopped.

There is no wait between these switches: a login a limit stopped can't be
picked again before it resets, so there are at most as many as logins.
The view's 10 minutes between switches hold for what it does early, on a
reading, and not when the login in use is out by a limit. Handing on to
another provider is the view's alone.

A view asks `after_limit` for each stopped session at each reading that
changes a login, and when the stopped sessions or the login in use are
others than it last saw (`limits_changed`): the list can show a session
stopped after the reading with its limit. Those that carry on are told at
most once a minute. One whose model no login has room for gets one
`limit-no-login` event and is left stopped until a limit resets, while
the others carry on and early switches go on as ever. Whoever moves the
sessions, one stopped on a model the login in use is out of isn't sent
the carry-on message (`relogin`, how "none").

A session that pays with credentials from its environment has no part in
this, in a host or a view. `ownpay.rs` looks for a token or key
(`CLAUDE_CODE_OAUTH_TOKEN`, `ANTHROPIC_API_KEY`,
`ANTHROPIC_AUTH_TOKEN`, the descriptors they're read from, or
`apiKeyHelper`) and for the clouds' switches (`CLAUDE_CODE_USE_BEDROCK`,
`_VERTEX` and the rest) in the host's environment, the session's own,
and the `env` of your, the project's and the machine's settings.json, as
the agent starts. Info then says `ownPay` and names no login: the
session's limits and readings are kept for no saved login, a switch
isn't told to it, the guard counts it on no account, and it stays stopped
until its own limit resets.

Measured with Claude Code 2.1.328 against a stand-in for the API, six
logins, no view open: two sessions stopped together had carried on on the
next login 3.0 s after the message that hit the limit, by one switch;
3.3 s with a view open.

## Watching sessions from the shell (Rust-only)

An agent asked to watch other sessions and tell you when each needs you
does it with four `rush session` commands (crates/rush/src/monitor.rs),
not by reading transcripts or polling `list`:

- **Finding a session.** read, needs and search find a session as the
  view's list has it (rush-fleet's `Loader::load_quick`, `Env::load`): a
  rush session by its short id, any agent's by its session id or the
  start of one (8 characters or more, one session's only), or a row's
  key. So they reach sessions rush didn't start (`list --others`) too.
- **read** reads the conversation as the view does
  (`rush_ui::search::conversation_of`): Claude Code's transcript through
  a `Tail` from its last 8 MB, any other agent's history through its
  adapter, into a rush-convo `Session`. It prints your messages and the
  agent's words whole and each tool call on a line (`Registry::doing`),
  the last turn unless `--turns N` or `--last N` says. Words carry no
  time of their own: they take the last call's, the final words the
  turn's end.
- **needs** is the list's own reading: `turnwants::needs_you_of`
  (rush-ui-base), which the list's Needs you section asks too, so the two
  can't differ. A live question, permission or decisions card
  (`question`, `approval`, `decision`), or a halt (`problem`); else, for
  a finished turn you haven't looked at, what the cheap model read it to
  want (`command` when it gave a command to run, `step`, `offer`,
  `question`, `problem`). The reading is the cache's (turns.json); when
  no rush has read that turn yet, needs and wait have the model read it
  as the leading view would (`session_core::turnwants::read_now`) and
  keep the answer for every rush. `list --json` and `info --json` add
  `needsYou` from the cache alone (they never ask a model) and
  `lastReplyAt`: the host's `idleSince`, else the last `turn-end` in the
  end of its events.jsonl.
- **wait** follows each rush session's events.jsonl, the host's own
  record of its turns' ends (`turn-end`, with the turn's number) and
  states, with kqueue (`rush_sys::fswait::grown`): it wakes only when a
  host writes. A sleeping session still counts (a message wakes it); one
  stopped, or with no folder, is gone, and when all are, wait ends 3. It
  can't miss a turn: `--since` (a turn's number, a time, or a while back)
  reports at once a turn that ended after it, and every report ends with
  the `--since` to pass next. With `--until needs-you` a turn's end, or
  a `blocked` state, counts only when needs_you_of says it needs you.
  Exit codes are `rush watch`'s: 0, 2 timed out, 3 gone (1 a usage
  error). Only rush sessions have a host to follow.
- **search** is the command bar's (rush-convo's `Library::search`), over
  every session the list has, the most recently active first, or the ids
  given; `--since` leaves out sessions, and hits, older than it.

## Sessions' scratch folders

Each session's scratch is `<root>/<project-slug>/<id>` (rush-host's
`tmp.rs`, Go's tmp.go), linked from `sessions/<id>/tmp`. Go had one root,
`tmp/` in rush's folder. Beyond Go:

- There are two roots, and `rush_state::scratch_roots()` lists both, new
  first: everything that cleans, trims or measures scratch asks it
  (rush-host's `is_temp`/`is_temp_dir`, rush-fleet's `temp_roots`,
  `orphans.rs`, `left.rs`, rush-bundled's clean, the Projects view's
  `empty_scratch`, rush-ui-base's `is_temp`). New sessions' scratch goes
  in `rush/` in the system's tmp, by its real path (`/private/tmp/rush`
  on macOS, so a path a process reports compares equal). The system
  empties it: macOS clears `/private/tmp` at boot, and
  `/usr/libexec/tmp_cleaner` (launchd's `com.apple.tmp_cleaner`, daily at
  midnight) deletes files there whose atime, mtime and ctime are all over
  3 days old, then empty folders over 3 days old; Linux's systemd-tmpfiles
  ages `/tmp` out after 10 days by default. Scratch no longer piles up in
  rush's folder.
- `/tmp` is everyone's, so `rush_state::make_scratch_root` makes
  `/tmp/rush` owner-only (0700), closes one of the user's own that others
  can reach, and refuses a link, a file or a folder another user owns:
  then new sessions' scratch goes in `tmp/` in rush's folder as before.
  A session's folder in it is made owner-only too.
- A session started before scratch moved keeps its folder under
  `tmp/` in rush's folder until it's done (`place_temp` keeps any folder
  that's there in either root), and what's there is cleaned by the same
  rules; one whose folder was cleaned away gets a new one in /tmp. A
  session resumed after a reboot has its folder made again in /tmp, at
  the same path. A running session's folder the system cleared is made
  again by the host's 10-minute look (`tmp::remake_temp`, from
  `trim_due`), since its agent's TMPDIR still names it.
- Clean up's "/tmp" row (rush-fleet `scratch_entries`) leaves out rush's
  root there: its sessions' folders go with them.
- The scratch volume (macOS, opt-in on Settings › Disk, rush-fleet's
  `disk/volume.rs`): an APFS volume `rush-scratch` in the startup disk's
  container, sharing its space (no quota, no reserve), mounted at
  `/Volumes/rush-scratch`, with no FSEvents log (`.fseventsd/no_log`),
  Spotlight off (`mdutil -i off`) and out of Time Machine (`tmutil
  addexclusion -p`). Why: builds write and delete hundreds of thousands
  of files an hour in $TMPDIR, and fseventsd logs each (10 GB resident
  after 28 days, at 60–100% CPU, on one Mac). It's the first of
  `scratch_roots()` (`<mount>/rush`), always on macOS, so a session's
  folder there reads as scratch even while it's unmounted; no test sees
  the real one (`volume_mount` is None in a test unless
  `set_thread_volume` gives a stand-in). New sessions' scratch goes in
  `<mount>/rush/<slug>/<id>` when `ready_volume_root` says so
  (`volume_ready`, pure: statfs says an APFS volume is mounted right
  there, owners honoured, and `rush/` is a real folder the user owns,
  0700), else /tmp as before (`pick_scratch_root`); `make` refuses a
  folder under the mount while it isn't ready, so nothing is made in
  /Volumes. Running sessions keep theirs (`place_temp` keeps an existing
  folder in any root). The name has no space: a TMPDIR with one breaks
  every script that leaves "$TMPDIR" unquoted.
- What holds across a reboot: all three are kept on the volume or by
  path, not in memory. fseventsd reads `.fseventsd/no_log` each time it
  mounts a volume (so the script remounts once after writing it);
  `mdutil -i off` is kept in the volume's own `.Spotlight-V100` store;
  `tmutil addexclusion -p` in Time Machine's preferences; owners in
  `/var/db/volinfo.database` by the volume's UUID. Not yet seen on a
  real reboot: Settings › Disk reads no_log and `mdutil -s` back every
  time it shows, so one that didn't hold shows in yellow.
- It follows FileVault: with `fdesetup status` on, it's made encrypted.
  Rush makes a random passphrase (32 bytes of /dev/urandom, hex), keeps
  it in the login keychain first (service `rush-scratch-volume`, account
  `rush-scratch`, through `security -i` reading the command on stdin, so
  it's in no process's arguments), writes it to an owner-only
  `scratch-volume.pass` in rush's folder, and the admin script reads it
  on diskutil's stdin (`addVolume … -stdinpassphrase < "$p"`; the remount
  unlocks from it if it comes back locked) and removes the file on any
  exit (`trap`); rush removes it again after. If making fails and no
  volume of its name is there, the keychain item goes. It's never logged
  or drawn. macOS doesn't unlock such a volume after a restart: it does
  only with a password it saved itself through its own prompt, in its
  own keychain format. So the rush that leads unlocks it
  (`diskutil apfs unlockVolume <dev> -stdinpassphrase`, the passphrase
  from `security find-generic-password -w`, no admin), from
  `diskauto::watch_volume` with its first disk reading and every 10
  minutes (`UNLOCK_EVERY`; statfs only while it's mounted). The device
  is found by name in `diskutil apfs list` (`find_volume`: the volume,
  whether it's encrypted, whether locked). Until it's unlocked, it isn't
  mounted, `ready_volume_root` says no, and new sessions' scratch goes in
  /tmp/rush. A failure to unlock is said once and logged
  (`scratch-volume`, did unlocked). FileVault off: made plain, as
  before. Removing it (a locked one too: the remove script takes "Not
  Mounted" as well as its mount point) removes the keychain item.
- Reboots and tmp_cleaner don't empty the volume. What does, by path
  through `scratch_roots()`: done work's clean-up (a done session's
  scratch after "Clean up done work after"), the quiet clean (done
  sessions' scratch untouched 3 days, stopped ones' 14, what no session
  owns 3; daily while you're away, off with "Clean up done work after"
  off), the disk engine's cargo rules (`temp_roots`), the nearly-full
  clean, trimming a running session's temp (under 20G), and Clean up.
  What tmp_cleaner did that nothing here does: age out a running
  session's untouched files above 20G free.
- Free space: the volume shares the container, so statfs on it says the
  container's free and size as the Data volume does; the levels (HOME's
  statfs) and trim's `disk_low` (TMPDIR's) agree.

- The agent is given it ending in "/" (`TMPDIR`, and Claude Code's `TMP`,
  `TEMP`, `CLAUDE_CODE_TMPDIR`), as macOS's own TMPDIR does
  (`rush_core::adapter::tmpdir_env`; the host's env, rush-claude's and
  rush-pi's conns; plugins' sandbox already did). A script writing
  `"$TMPDIR$name"` had left `tmp/<project>/<id><name>` beside the
  session's folder. Rush keeps the folder itself without the slash
  (`StartOptions::temp_dir`, `Info.temp_dir`, the Overview's Scratch), and
  whatever reads a path back cleans it first (`is_temp`, `is_temp_dir`).
- A command's `$TMPDIR` (or `${TMPDIR}`) is drawn as that folder
  (`rush_convo::Info::temp_dir`, render's `resolve_tmp`), so what it
  leaves there can be found; one in single quotes or escaped stays as
  written.
- `is_temp_dir` (rush-host and rush-fleet), the guard on every tidy-up
  that empties a session's scratch, takes `tmp/<project>/<x>` as one only
  when `sessions/<x>` exists, not anything two below the root.
- What's in the scratch root that no session owns is catalogued
  (rush-fleet's `orphans.rs` `find_temp_orphans`, in Clean up's scan off
  the UI): siblings like the one above, files in `tmp/<project>/`, a
  deleted session's folder, anything at the top that isn't a project's
  folder (one named `<name>-<8 hex>`). Each has its size, its newest
  change and the known session whose id starts its name. Clean up lists
  them under "Rush's scratch no session owns", ticked once untouched for
  `ORPHAN_IDLE` (3 days) and no running session's id starts the name (a
  running one's can't be ticked). `remove_temp_orphan` looks again first
  and refuses what changed since Clean up looked, what a running session
  may use, and anything a session owns; the scratch root and the project
  folders never go.
- The cleanup agent's brief (`care.rs` `scratch_known`) lists sessions'
  scratch folders of 100M or more (path · session · size ·
  done/stopped/running · last touched) and the orphans; its rules: a done
  session's may go, a stopped one's once untouched for days, a running
  one's never, orphans once untouched for days and no running session
  uses them.

## The cleanup agent asks first (Rust-only)

Go started the cleanup agent in auto mode ("nobody is watching") and it
deleted as it went. Here it never deletes on its own:

- `start_care` starts it with `auto: false`, and `start_with_hosts` then
  sets the mode of its agent's that asks (`asking_mode`: "default", else
  the first trust-0 mode but plan, else the agent's own ""), never the
  mode new sessions start in, which may be auto or bypass.
- And it stays there. Session 7ce941c8 started in default, then the
  approval card's Yolo (o) switched it to bypassPermissions, which its
  host saved in config.json and woke in. Now `rush_core::adapter::
  mode_for` keeps any session whose `started_by` asks first
  (`asks_first`: "cleanup") to its agent's asking mode: a trusting mode,
  or the agent's own "" (which Claude's settings may make bypass),
  becomes `asking_mode`'s. `start_with_hosts` applies it to the Start;
  the host applies it to its Config on every start, wake and resume
  (`server.rs` `asks_first_mode`, in `build`) and refuses a `mode` op
  that trusts more; the cards drop every mode above trust 0 from
  `permission_choices` (no Auto or Yolo button, o and u do nothing) and
  `set_permission` says "The cleanup agent always asks before it acts,
  so it can't run in …".
- Claude Code asks about a command with a variable in it ("A variable
  in this command can't be checked before it runs") or a backslash
  before a space ("Contains backslash-escaped whitespace") whatever its
  allow rules say, even in bypass mode: its own check, not rush's. So
  the host answers those itself when `rush_core::readrules::reads_only`
  says every command in it (split at `;` and `&&`) is one of the Bash
  rules rush gave the session (`Config.allow`), or echo, printf, pwd or
  getconf, with no substitution, redirection, pipe, background,
  subshell, group or `VAR=` prefix, and no variable but TMPDIR, HOME,
  RUSH_SESSION, PWD and USER (`server/readallow.rs`, logged as
  permission-auto, reason rules). Any other variable or command still
  asks. Only sessions rush gave Bash rules (the cleanup agent's), and
  the prompt quotes a path with a space rather than escaping it.
- Its read-only commands don't ask. `care_allow` is `CARE_READS`
  (`Bash(du:*)`, `df`, `ls`, `stat`, `git status`, `git worktree list`,
  `git rev-list`, `xcrun simctl list`, and `git branch` only as written in
  its listing forms) plus `Write(/$TMPDIR/**)` and `Edit(/$TMPDIR/**)`.
  They go as the session's own rules: `Start.allow` → host `Config.allow`
  (saved with the session, so a wake keeps them) → `StartOptions::allow`,
  `$TMPDIR` made its scratch folder by `tmp::allow_rules` (`//` is Claude
  Code's absolute path), → rush-claude's conn adds them to its
  `--allowedTools`. Nothing is written to anyone's settings. Claude Code
  matches each command of a chain on its own, so `du x && rm -rf y` still
  asks for the rm. Left out because some form of them deletes or writes:
  find (-delete, -exec), git log (--output), git branch's other forms
  (-d/-D). Deleting always asks: rm, git worktree remove, pnpm store
  prune, simctl delete, running cleanup.sh. The prompt tells it to run
  these plainly, one per command (git in the repository's folder, not
  `git -C`), as a prefix rule needs. Other harnesses (Codex) have no such
  rules: there every command asks.
- `care_prompt` (`CARE_PHASES`) has two phases. Phase 1 is read-only: it
  surveys and ends its turn with a plan of every path it would delete
  (size, why it's safe, conservative: yes/no), each group's total and a
  grand total, what it leaves and why, the same plan as
  `$TMPDIR/cleanup-plan.tsv` (path, bytes, conservative, why), and a
  decisions block: (a) all, (b) only some the user names, (c) none.
  Phase 2 starts on the answer: exactly what was approved, as one script
  (`$TMPDIR/cleanup.sh`, one `rm -rf` or `git worktree remove` per path,
  then pnpm store prune if planned) run once, so you approve one command;
  df before and after; what changed since the plan is skipped and said.
- Its plan's turn ends on a decisions block, so the fleet makes it
  Blocked (loader.rs, as any session's decisions): it sits under Needs
  you, and the watch (`finished_care`) counts only Done as its end, so the
  plan isn't taken for it; while it waits nothing more is offered.
- The sheet, the cleanup plugin's description and Settings › Disk's
  "Offer a cleanup when disk is under" say it proposes a list for you to
  approve.
- The sheet's first choice is Clean up now (`CareChoice::CleanUp`, `c`):
  rush's own list by its rules, no agent and no plugin needed. It opens
  Clean up, which beyond worktrees and scratch measures, off the UI once
  it's open, what rush's rules decide (`rush_fleet::survey`, rush-fleet's
  `sweep.rs`), so the rules run as code and an agent is needed only for
  what they can't decide:
  - the folders cleanup rules name (rush-fleet's `rules.rs`). Built in,
    an explicit allowlist (`BUILT_IN`), always: go-build (both),
    golangci-lint, goimports, pnpm's metadata cache, VS Code's update
    download, deno, biome, dotslash, Arc, act, vitest,
    ~/.langwatch/portless/node-compile-cache, and rush's own
    ~/Library/Caches/rush/terraform-plugins (terraform init fetches it
    again); only once untouched for a while (`idle`, `decide`):
    ~/.cache/prisma 30 days, ~/.cache/uv an hour (running sessions write
    to it), each ~/.nx/<hex hash> 7 days (`each`), and logs nothing
    reads again 7 days: ~/.langwatch/portless/logs (9G on one machine) and
    ~/.kanban-code/logs (one 9G log); and Go's module cache
    (`go_mod_cache`: GOMODCACHE, GOPATH's, ~/go/pkg/mod), cleared by `go
    clean -modcache` and never removed by hand (`How::GoClean`: its files
    are read-only). Learned rules are only ever a folder directly in
    ~/Library/Caches or ~/.cache, never rush's or agtop's own
    (`may_be_rule`). Ticked when the rule says it goes now, with why
    (`FoundCache::ok`, `note`);
  - the build caches of each worktree nobody works in that isn't ticked to
    go whole, never a main checkout: at its top (`CACHE_NAMES`) and each
    app's `apps/*/node_modules` (`caches_in`); ticked once the worktree,
    outside node_modules, sat untouched for a day (`WT_IDLE`,
    `newest_outside`) and no process works in it (`process_cwds`: every
    process's cwd, `rush_sys::proc::cwd`);
  - the build caches of each session between turns, or stopped and not
    done (`between_sessions`, `rush_fleet::Between`): in its own linked
    worktree (one no session in a turn shares) as above, and at the top of
    its $TMPDIRs (`temp_caches_in`); a folder anywhere there with a
    CACHEDIR.TAG carrying the signature is one too (`cache_tagged`:
    cargo's target folders wherever CARGO_TARGET_DIR put them, a venv).
    Ticked unless a process other than the session's own (its pid and
    what's under it, `process_cwds_but`) works there, with no idle wait
    (`between_cache`); kept at removal if the session is in a turn by then
    (`CacheFound::session`). Why: on a machine down to 7G free, about 60G
    sat in open sessions' target folders, and Clean up offered 300M: an
    open session marks its worktree in use, its own process sits in it,
    and $TMPDIRs weren't surveyed.
  The rust-clean plugin lists every sccache cache (`kits.rs`
  `sccache_dirs`, Rust-only): sccache's own, a project's SCCACHE_DIR in
  `.cargo/config.toml`'s [env] or a `.env`/`.envrc` from a session's
  folder up to its repository's top, and any folder in ~/Library/Caches or
  ~/.cache named for sccache (one agents pass per command, which nothing
  on disk says: h2recomp's 18G was that).
  rust-clean also lists the targets sessions build into under rush's
  scratch roots with CARGO_TARGET_DIR (`<root>/<project>/<session>/<name>-target`,
  13-22G each). None of the clean-ups cleans on its own any more: their
  auto mode (git-clean's worktrees, rust-clean's targets, artifacts and
  kache's store, each behind an "auto-clean" setting, every 15 minutes
  under 50G and every 3 under 20G) is the disk engine's built-in rules
  now (below), run by rush, not a plugin. Each kit answers
  `disk.candidates` instead (`clean/mod.rs` `candidates`): every folder it
  measured that has a kind and isn't one the engine finds itself (a
  built-in cache-dir rule's folder, `engine_finds`; targets and worktrees
  carry no kind), with its size on disk (each file once), what it would
  free (files with one link) and when anything in it last changed (one
  walk, `sizes`; a kit's own measures walk at rush-fleet's background pace,
  `paced`, on a background-class thread: a session coming in measures
  only the folders not sized yet, everything again every 15 minutes and
  after a clean; walking the pnpm store and every idle worktree's
  node_modules again on each new session kept js-clean at 50–100% of a
  core all day), and for node_modules its worktree and a session seen
  there; whether anything uses it is left unknown, as the engine asks
  right before a removal. The kinds (`kits.rs` `KIND_*`): go-clean's
  `go.build-cache` (GOCACHE, when not the engine's folder),
  `go.gopls-cache`, `go.golangci-lint-cache`; rust-clean's
  `rust.registry-cache`, `rust.registry-src`, `rust.git-deps`,
  `rust.sccache` (each sccache cache), `rust.shared-target`
  (CARGO_TARGET_DIR); js-clean's `js.pnpm-store`, `js.npm-cache`,
  `js.yarn-cache`, `js.bun-cache`, `js.node-modules` (in a linked
  worktree no session is working in); git-clean has none (its worktrees
  are the engine's). No built-in rule acts on them: none was cleaned on
  its own before, so a plugin-candidate rule for one is a proposal's.
  `cleanup.report` stays, for the cleanup agent. A row picked in a kit's
  list whose clean is a removal goes through the engine's `disk::apply`
  (`removed`, `engine_removed`): a target or folder with `How::Remove`,
  a worktree no longer needed with `How::RemoveWorktree` after `reap`
  looks again; apply asks `in_use` right before and goes only on no,
  through `sweep::remove_tree` (NEVER_TOUCH refused) or git worktree
  remove unforced. Rows that run a tool (go clean -cache, pnpm store
  prune, git gc, deleting merged branches) still run it.
  The clean-ups run as you
  (`as_the_user`): the broker gives a plugin its data folder for HOME and
  `/usr/bin:/bin` for PATH, and beta.29's auto mode did nothing all night
  because of it (kache not found in `~/.cargo/bin`, and `lsof`, in
  `/usr/sbin`, couldn't run, which `in_use` takes as yes); HOME is the
  account's from the password file, PATH gets sbin and the tool folders,
  and lsof and ps are run by path.
  Why: the machine hit 100% disk twice in a day from agents' builds; the
  history of the targets, artifacts and superseded-builds rules is under
  the disk engine below.
  - last, the commands every run ends with (`end_commands`, group "Run
    last, once"): pnpm store prune when pnpm is there, then, when docker
    is, `docker image prune -f`, `docker image prune -a -f --filter
    until=168h` (images no container uses, made over a week ago), `docker
    builder prune -f` and `docker volume prune -f` (volumes with no name
    no container uses: docker's default since 23 leaves named ones); under
    colima (~/.colima, and its command there) `colima ssh -- sudo fstrim
    -a` last, which is what gives the VM's freed space back to macOS. On
    one machine colima's disk was 75G and full inside, 45G of it volumes
    no container used, while the prunes alone gave macOS nothing back.
    The volume prune is the one that loses data only you can call
    unwanted (`asks_you`): ticked in Clean up, never run by the dire
    clean. The rows are sized (`size_commands`, shown "~15.1G", at most
    what's freed): docker's by `docker system df`'s reclaimable per kind
    (`docker_reclaim`, 20s, else "docker didn't answer"), the trim by
    colima's disk file beyond what's used inside (`colima_disk`: the
    file's blocks against `colima ssh -- df -k /var/lib/docker`); under 5%
    or 2G left inside, the rows say so: docker hangs then.
  - where the disk goes, without an agent (rush-fleet's `diskmap.rs`): one
    walk of home (`map_home`), never into a git checkout, what rush never
    touches, your own folders (Documents, Desktop, Downloads, Movies,
    Music, Pictures), the Trash, or Library but its Caches and Logs;
    ~/.colima counted as its VM disk files take on macOS, not walked. Kept
    in rush's cache (`diskmap.json`) for `MAP_FOR` (6h) and walked afresh
    after, off the UI, since a whole walk took minutes. Clean up's top says
    the disk's free space, what's ticked and found, and the five biggest
    places (home's tops and the worktrees), and how long ago home was
    walked (`where_words`). From the same walk, "Big and untouched for a
    month: no rule names these yet": each folder 1G or more (`BIG`), two
    or more below home, untouched for `UNTOUCHED` (30 days), that no rule
    names, holds or is in, outermost only, at most 12, with a guess at
    what it is by its name (`classify`: logs, a cache, scratch). Never
    ticked and can't be; r makes it a rule (`make_rule`, kept in the disk
    engine's rules, on, as a `cache-dir` rule at both levels, 30 days
    idle: you said yes by making it): a rule you make may be
    anywhere `may_be_yours` allows (two or more below home, outside all
    the walk never enters and rush's own folders, never in a git checkout
    as made), and goes only once untouched for its days, checked again at
    removal; the row then joins the caches, ticked.
  Each worktree row says its group and why (`rush_fleet::Triage`,
  `triage.rs`), from its uncommitted files (noise told from work: a lone
  .claude/settings.local.json, a lockfile; `noise`), its pull request as
  GitHub says (a squash merge is merged), its commits on no remote and in
  no merged pull request, when it last changed outside node_modules, and
  whether a process works in it: SAFE goes whole and loses nothing;
  NOISE-ONLY too, only noise uncommitted (an own one is ticked, and Delete
  doesn't call it losing work); CACHE-ONLY holds work so it stays, but
  sat a day untouched, so its caches go; KEEP, someone works in it, git
  can't say, or it holds work touched within the day. Not yet measured,
  one holding work is KEEP without a time.
  And at the bottom, never ticked and not tickable, the biggest of what
  rush never touches (`never_touch_big`: each child of a NEVER_TOUCH
  folder of 1G or more, at most 8), for you to decide on.
  Delete removes them through `remove_found`: `remove_rule_cache`
  (refused unless a rule names it, as named, a folder not a link, and,
  for a rule that waits, still untouched), `remove_cache` (refused when
  changed since Clean up measured it, or a process now works in its
  worktree), then the commands once each. It reads the free disk before
  and after (statfs, as df) and says what df shows it freed, not a sum of
  sizes (`cleaned_words`), logged as `clean-up`.
- Every removal a cleanup makes (Clean up's, the dire clean's, tidy's
  temp work, scratch, orphans, what agents left) goes through
  `rush_fleet::remove_tree`. It refuses, before anything goes, a path that
  is, is in, or holds one of `NEVER_TOUCH` (~/.colima, ~/.codex/sessions,
  ~/.claude, ~/Library/Application Support, ~/Library/Containers,
  ~/Library/Group Containers, ~/Pictures, ~/.ollama), as given and
  resolved; and a folder `remove_dir_all` can't empty (Permission denied:
  nlpgo's code-block folders of mode 300 in sessions' scratch, which made
  tidy fail every ten minutes with freed=0; dotslash's read-only .app
  bundles) is made the owner's throughout (chmod -R u+rwx, links neither
  followed nor changed) and removed again.
- The cleanup agent is told what rush's rules found (`rules_known`): what
  they say goes (left to Clean up), what they hold back and why, the
  commands rush runs, and the biggest of what rush never touches, which
  the agent may only list. Starting one measures the survey beside the
  worktree scan and the plugins' reports.
- Learning proposes, never adds a rule that runs: when Clean up opens,
  and when a cleanup agent ends, each cleanup session's
  `cleanup-plan.tsv` is read once (`learn`, keyed `<session>/cleanup-plan.tsv`
  in the rules file's `takenFrom`, so a dismissed one isn't proposed
  again), and each line marked conservative: yes whose path may be a rule
  and isn't one yet becomes a proposal in Settings › Disk (a `cache-dir`
  rule at low, idle 0, as the built-in ones; its evidence the path, the
  plan's size and why) and is said in the news. The prompt tells the
  agent so. Clean up's rules (`cache_rules`) are the built-in ones and
  the `cache-dir` rules of yours in `disk-rules.json` that are on
  (accepted proposals, rules you made); `cleanup-rules.tsv` is no longer
  read. Its lines, learned before rules waited for your yes, are made
  proposals once (`take_learned_in`, marked by the rules file's
  `learnedTakenIn`, from the leading rush's first disk read): a learned
  one as above, one you made at both levels at its days; so nothing a
  past agent learned runs without your yes.

When the disk is dire and you're away, rush itself (not the agent, which
would need to run unattended) cleans the conservative set (`dire.rs`,
from `watch_machine`'s disk read, in the rush that leads, at most every
30 minutes):

- dire: free disk under Settings › Disk's "When nearly full, clean anyway
  under" (`cleanupDireGB`: 0 the lower of 5G and 2% of the disk, -1
  never; `dire_level`), whatever the engine's switch (`disk.auto`) says;
- away: no key, click or paste in rush (`Model::last_input`, else rush's
  start) for 30 minutes, and the cleanup's plan (its agent Blocked) open
  as long; with no plan yet, what rush knows is used (`dire_due`);
- the set (`conservative_set`): done sessions' scratch untouched for 3
  days, build caches (`rush_fleet::caches_in`) unchanged since the plan in
  worktrees nobody works in, none would lose, untouched outside
  node_modules for a day with no process in them (`touched`). Never a
  worktree, a stopped session's scratch, an orphan, or anything changed
  since the plan. With a plan file, only what it marks conservative and
  rush's own look agrees with. Before it, whatever the plan says, the
  disk engine runs at the low level (`run_at`, its rules but the worktree
  one, with the plugins' candidates); the set is picked only if free is
  still short. Biggest first, until free is back over the level and 2G,
  then the commands every clean that did anything ends with
  (`pick_dire`'s ends: pnpm store prune, docker's prunes). Xcode's
  DerivedData isn't in it: it isn't in a worktree, and rush can't tell
  Xcode's in use;
- each goes through rush-fleet's checked removals (the engine's `apply`,
  `clean_stale_temp`, `remove_cache`, `run_command`: refused when changed
  or in use, dry-run aware as `disk-clean`, `empty-stale-temp`,
  `remove-cache`, `run-cleanup-command`, each logged: the engine's
  `disk-clean`, `temp-cleaned`, `cache-removed` with the cleanup session,
  `cleanup-command`, and one `dire-clean` with what went and the free disk
  before and after), then the news and a flash say what df shows it freed
  and that the rest waits, and the cleanup session is sent a note
  (queued) to ask the same decisions again for what's left.

The quiet clean (`quiet.rs`, Rust-only) keeps space from piling up until
the disk is dire: on one machine colima's VM had grown to 75G and two
tools' logs to 18G before anyone looked. Once a day (`QUIET_EVERY`, the
last run kept in rush's cache as `quiet-clean` so a restart doesn't run
another), whatever the free disk, in the rush that leads, with you away
from rush for `QUIET_AWAY` (10 minutes) and no dire clean running; off
with "Clean up done work after" off. Nothing is asked. What goes
(`quiet_set`), each through rush-fleet's checked removals, which look
again first:

- done sessions' scratch untouched for 3 days, stopped ones' (not done,
  host gone) for `QUIET_IDLE` (14 days) (`clean_stale_temp`), never a
  running session's;
- rush's scratch no session owns, untouched for `ORPHAN_IDLE`, that no
  running session's id starts (`find_temp_orphans`, `remove_temp_orphan`);
- the build caches of worktrees nobody works in, never a main checkout,
  once the worktree outside node_modules and the cache itself sat
  untouched for 14 days and no process works there (`remove_cache`): a
  session back in one installs again;
- what a cleanup rule that waits says goes now (logs, Nx workspaces,
  Prisma, rules made in Clean up); never a rule that always goes (vitest,
  go-build), which costs a rebuild while in use;
- last (`quiet_ends`): pnpm store prune, docker's dangling images and its
  build cache unused for a week (`DOCKER_OLD_BUILD_PRUNE`) when `docker
  system df` answers, and colima's trim. Never docker's volumes or unused
  images.

Each removal is logged as its own event, and the run as `quiet-clean`
(what went, what stayed and why, the free disk before and after). The
news says so (`quiet_words`) only when df shows a gigabyte or more freed.

## The disk engine (Rust-only)

Disk cleanup is a core feature, off by default, run by a deterministic
engine (rush-fleet's `disk` module) on data rules. Plugins only report
what they find; the cleanup agent only proposes rules.

- Levels by free space (`disk::level`): normal under 50G
  (`NORMAL_UNDER`), low under 40G (`LOW_UNDER`); nothing at or above 50G,
  nor when free can't be read (0).
- A rule (`disk::Rule`): id, title, kind, enabled, and its numbers per
  level (`normal`, `low`: `Params` with `idleSecs`, `ageSecs`, `keep`,
  `supersededSecs`); a level with none is one the rule doesn't run at.
  Kinds: `cargo-target` (a whole target no build touched for idle),
  `cargo-artifacts` (deps artifacts and incremental sessions older than
  age; of each crate's builds the newest keep stay, older ones go once
  superseded old), `worktree` (merged into base, clean, idle, nothing
  working there), `cache-dir` (a folder its tool makes again, idle; each
  hex-named folder in it; or Go's module cache through go clean),
  `tool-command` (a tool's own clean-up, run once), `plugin-candidate`
  (what plugins report of a kind, idle).
- The built-in rules are what the clean-ups did on their own before:
  targets 2 days idle (30 minutes low), artifacts 2 days old (6 hours
  low), builds past the newest 3 a day old (an hour low), worktrees 3
  days idle, kache's store emptied when low; plus rules.rs's `BUILT_IN`
  cache folders and Go's module cache, which Clean up offered, only when
  low.
  Why the numbers: a target built every few minutes is never idle (one
  reached 49G, half of it untouched for 6 hours), and keeps every earlier
  build of each crate (`build_of`: `lib<crate>-<16 hex>.rlib`, `.rmeta`,
  `.d`, test binaries and their `.dSYM`; 178 builds of one crate), all
  too young for the age rule: age alone can't tell a superseded build from
  a live one, since cargo reuses a fresh build without writing it; three
  newer builds of the same crate can. Sizes count files with one link
  only: what kache hard-links frees nothing.
- `disk-rules.json` in rush's folder, `{ "rules": [...], "proposed":
  [...] }`, keeps only what differs from the built-in rules (your edits,
  rules you made, proposals), so an untouched built-in follows rush's
  defaults as they change; a built-in can be turned off, not removed.
  Every change reads, changes and writes under a flock on
  `disk-rules.lock` beside it (`update_rules`, `rush_state::write_json`).
  A file that can't be read is an error, never the defaults: they'd run
  what you turned off. A proposal (`disk::Proposal`: the rule, evidence
  text, who, when) never runs until accepted into rules.
- Candidates (`disk::Candidate`): path, kind, the rule that found it,
  bytes on disk and freeable (files with one link only), and the facts
  that decide it (`Facts`: last build, mtime, merged, uncommitted files,
  processes working there, main, locked, in use unknown/yes/no, its
  session, whether that's working now, its worktree, a target's
  artifacts). Plugins report theirs through the `disk.candidates`
  service (rush-plugin's `DiskCandidates`, the same JSON); `from_answer`
  takes them in, leaving out any not absolute or claiming a kind the
  engine finds itself.
- What the engine finds itself (`find_candidates`, for the rules that
  run at the level): cargo targets at each worktree's and main checkout's
  `target` (the repos sessions work in, worktrees from `git worktree
  list`) and 3 levels under the scratch roots the caller gives
  (`temp_roots`: the scratch volume's `rush/` on macOS, the system tmp's `rush/` and rush's old `tmp/`), each with when a build last touched it and its
  artifacts (deps files with the crate and build `build_of` names, and
  incremental sessions); the linked worktrees, looked at as reap.rs did
  (when anything changed, git status, processes working there, how its
  commits are kept); each cache-dir rule's folders, walked. A target or
  worktree belongs to the session whose cwd it's in or whose id is on
  its path, a working one first.
- On a 1 TB Mac the old cleaner recorded 46.1 GB free at 14:10 UTC
  and 34.4 GB at 14:53 on November 19. Rush scratch occupied 76 GiB.
  One working session's 43 GiB target held 22 GiB under
  `debug/incremental.kache-auto` and another 8 GiB of Cargo targets sat
  in the project's user cache. The shared kache store was about 21 GiB
  including blocks cloned into targets.
- The cargo rules also look one level inside each known repository's
  namesake folder under ~/Library/Caches and ~/.cache. Only real Cargo
  targets with the cache tag signature and rustc metadata qualify. A
  source root with Cargo.toml or .git stays. A working session in any
  of the repository's checkouts protects its shared target from whole
  removal. The artifact age rule includes kache's v1/v2 incremental
  graphs. For each digest, rush ages the rustc crate data by the later
  of the unit directory mtime and recorded last use. It takes kache's
  unit.lock without waiting, verifies use has not changed and checks
  lsof and ps at the incremental root rustc names before removing the graph. Other units can keep
  building. The unit, lock inode, and kache metadata stay. The shared
  store still uses kache's native clean command after checking use of
  the store data directories reported by `kache stats --json`.
- `plan(candidates, rules, level, now) -> (acts, kept)` is pure: no disk,
  clock or processes. A target goes whole once untouched for the
  cargo-target rule's idle, unless a session is working on it; else its
  artifacts past the artifact rule's age and its crates' builds past the
  newest `keep` once superseded old are pruned, a working session's
  target too. A worktree a session is working in, or not yet idle, is
  neither done nor kept; an idle one goes when nothing refuses it
  (locked, uncommitted files, git status failed, processes there or not
  knowing, commits not in the default branch, in use), else it's kept
  with those reasons. Only what a rule would act on is said to stay.
  Tool commands run last, after every removal. Of several enabled rules
  of a kind, the first that runs at the level decides.
- `apply(act, in_use)` asks in_use right before each removal and goes
  only on no (not knowing keeps it): through `sweep::remove_tree`
  (NEVER_TOUCH refused), go clean -modcache, or `git worktree remove`
  unforced then `git worktree prune` (the branch stays). A target that
  isn't one any more stays. A dry run writes each down instead.
  `in_use`: `lsof +D` by its path, then `ps axeww` (a process other than
  rush naming the path in its arguments or environment: macOS hides
  platform binaries' environment, Homebrew's cargo and rustc show
  theirs); couldn't run is unknown, which keeps it.
- `run(scan, handed, rules, free, now)` finds, plans and applies, and
  logs one `disk-clean` event: free, level, what it did (path, what,
  rule, freed), what it left and why, freed; or why it did nothing
  (enough free, free unknown, nothing a rule says goes).
- The bundled clean-ups (go-, rust-, js-, git-clean) report what they
  find through `disk.candidates` (kinds `go.*`, `rust.*`, `js.*`, above
  under the clean-ups) and remove nothing on their own; their picked
  rows remove through `apply`.
- A tool command runs only when its program, named bare, is a known tool
  (`KNOWN_TOOLS`: kache, go, cargo, pnpm, npm, yarn, bun); anything else
  stays, "not a known tool", so a rule written into disk-rules.json is no
  way to run anything else.
- `run_at(scan, handed, rules, free, level, now)` is a run at a level
  whatever free says: the dire clean's, at low.
- The switch (rush-ui-projects-machine `diskauto.rs`): config.json's
  `disk.auto` ("Clean on its own when disk is low"), off by default. With
  it on, the rush that leads runs the engine from `watch_machine`'s disk
  read (statfs, already sampled every 5 seconds). Healthy and unknown
  readings start no scan. The first eligible scan runs immediately.
  At steady pressure the interval is 10 minutes under 50 GiB and 2
  under 40 GiB. Crossing into a worse level or losing 1 GiB from the
  baseline (the latest run or a subsequent high) shortens it to one
  minute. The automatic pass rechecks free space between acts and between ordinary
  Cargo artifacts. It stops once the starting
  level has recovered or free space is unknown. Each artifact gets its own
  final open-file and process check. If one becomes busy, the event records
  the files already removed and why the rest of the batch stopped.
  Runs are off the UI, never two
  at once (`engine_lock`, which the dire clean holds too). The scan is
  what rush knows: the repos its recent sessions work in (their main
  checkouts; git lists the worktrees), every session with a folder (its
  id, where, mid-turn as working), `temp_roots`, `process_cwds`, HOME.
  Plugins answering `disk.candidates` have `CANDIDATES_WAIT` (10s) to
  say; one that doesn't is left out of that run. A run that removed
  anything says so in the news ("disk: rush freed 3.0G on its own (2
  things, by its rules)"). If a fresh statfs reading after cleanup is
  still under 40 GiB, the news gives the remaining space and points to
  Settings › Disk, once until space recovers. A rules file that can't
  be read is a disk-clean event and said once.
- Taken in once, before the first run (`take_plugins_in`, marked by
  `disk.pluginsTakenIn`): rust-clean's or git-clean's old `auto-clean`
  setting "true" in plugins/settings.json (read directly: the plugins
  no longer declare it) turns the switch on; git-clean's `worktree-idle-days`,
  when set, becomes the worktree rule's idle at both levels
  (`update_rules`).
- Spotlight and Time Machine (`disk/quiet.rs`, Settings › Disk's
  section of that name; `quietScratch`, unset on, and `quietProjects`,
  opted in): once an hour, whatever the switch says, the rush that
  leads (`diskauto::watch_quiet`, off the UI) gives rush's scratch
  roots, each repo's `.claude/worktrees` and every checkout's `target`
  (and, opted in, the checkouts) a `.metadata_never_index`, which
  Spotlight skips, put in the repo's `info/exclude` first so git never
  shows it, and excludes them from Time Machine with one `tmutil
  addexclusion` (the sticky xattr; no admin). What's done already (the
  file there, the xattr set) is left, so a quiet pass writes and runs
  nothing. FSEvents itself can't be stopped per folder; this stops
  what reads it. Turning a switch off undoes nothing. No tmutil in a
  test's sandbox.
- A plugin's candidate in a cache folder a rule removes whole, or at
  its path (your rules too), is removed once, by that rule (`plan`'s
  `once`): of whole removals (cache folders and plugins' candidates), one
  another holds is left out.
- Proposals (`disk/propose.rs`): `add_proposals` takes one only with
  evidence and when `check_rule` passes: an id and a title, numbers at a
  level at least, a `cache-dir` folder where a rule may be
  (`cache_dir_allowed`: directly in a cache root, or `may_be_yours`; never
  NEVER_TOUCH, never climbing out) with a why, a `tool-command` of
  `KNOWN_TOOLS` with a why, a `plugin-candidate` of a plugin's kind
  (`plugin.what`, not one the engine finds) and never `js.pnpm-store`
  (pnpm's store is `pnpm store prune`, never removed whole), targets and
  worktrees with an idle, artifacts with an age or keep and superseded.
  An id that's a rule of another kind is refused. One that does what a
  rule or proposal there does at the same numbers (`same_rule`: ids,
  titles, whys and on/off aside, ~ made home) is dropped; one of the same
  id as a proposal replaces it. `propose` keeps them under the lock, by
  and at as given, each source (`<session>/<file>`) once, and logs
  `disk-proposed` (added, same, refused with why).
- The cleanup agent's research (rush-ui-projects-machine `research.rs`,
  `research_now`, Settings › Disk's Research now, wired in session_core's
  `start::install`): rush looks first, off the UI (Clean up's survey and
  the never-touched biggest, `home_map`'s tops and big untouched folders,
  the plugins' `disk.candidates` by kind, their cleanup reports, the
  rules), then starts the cleanup agent ("Disk research", asking mode,
  `care_allow`) told to delete, stop and run nothing that changes the
  disk, the rule kinds as JSON with `KNOWN_TOOLS`, pnpm's store as `pnpm
  store prune`, the rules and proposals there are as JSON (propose none
  again), and to write `$TMPDIR/disk-proposals.json` (`PROPOSALS_FILE`:
  each rule with evidence: paths, sizes, what made them and how it's
  known, when they changed, why it's safe). When a cleanup agent ends
  (`end_care`), its plan and research file are taken in (`take_in`) and
  the news says how many were proposed and what was left out and why.
  Not while a cleanup agent is at work.

### Settings › Disk (Rust-only)

The page (rush-ui-settings `disk.rs`, `PAGE_DISK`, after Remote) shows
and changes the engine's rules; it reads `disk-rules.json` and the
newest 20 `disk-clean` events off the UI (again after 2 seconds, as
Remote does) and writes only through `update_rules`.

- Disk: the switch "Clean on its own when disk is low" (config.json
  `disk.auto`, off by default: what `diskauto.rs` obeys); the two levels,
  read-only (normal under 50G, low under 40G); the last run (when, free,
  level, freed, or why it did nothing); and "Research now", shown only
  once something gives it its work (`disk::on_research`, which
  session_core's `start::install` calls with `research::research_now`:
  the cleanup agent in research mode, which proposes and removes
  nothing).
- When space runs short (note: "whether Clean on its own is on or off"):
  the three disk rows that were General's "Disk and memory", moved here
  so everything about the disk is on one page; their config.json keys
  are as they were (`cleanupDiskGB`, `cleanupDireGB`, `trimRunningTmp`),
  so nothing is migrated. General keeps the memory row, its section
  renamed Memory. "Offer a cleanup when disk is under" (care.rs, 20G
  unless set): the sheet with Clean up now and the cleanup agent.
  "When nearly full, clean anyway under" (dire.rs, the lower of 5G and
  2% unless set): named apart from the switch, and its words say it runs
  even with the switch off and what it does: the rules at their low
  numbers (the Low level's number from `LOW_UNDER`, so the two can't
  disagree), all but the worktree rule, then its own set only until
  there's room. The switch's own words say the same from its side: off,
  the rules run on their own only in the nearly-full clean. "Trim a running
  session's temp files" (rush-host's trim.rs) says "under 20G free"
  rather than "low", which on this page is the engine's 40G level.
- Scratch volume (macOS only, after Spotlight and Time Machine): "Give
  scratch its own volume", off until made. Its value: off (scratch goes
  in /tmp/rush), on (the mount, whether FSEvents logs it, whether
  Spotlight indexes it, read with statfs, the no_log file and `mdutil
  -s` off the UI with the rules), made but not used and why, or making
  / removing. enter asks first ("Make a volume for rush's scratch?",
  saying it shares the disk's space; or "Remove the scratch volume?",
  saying everything on it goes), then runs one admin script through
  `osascript … with administrator privileges` off the UI, so macOS's
  dialog asks for the password once; cancelling says the volume was left
  as it was. Removing is refused while a running session's TMPDIR
  (`rush_host::client::list`, `running`) is on it, and the script checks
  the device is still `rush-scratch` at the mount before `diskutil apfs
  deleteVolume`. Each is logged as a `scratch-volume` event. Nothing
  offers it elsewhere: no news, no notice. Encrypted, the row says "on,
  encrypted, like your disk", and the question making it says so; a
  locked one reads "made, locked · rush unlocks it when it starts; till
  then scratch goes in /tmp/rush". `diskutil apfs list` is read with the
  rest (whether it's made, encrypted, locked), `fdesetup status` once a
  process.
- Rules: one row per rule, built-in then yours: ● on / ○ off, its title,
  its numbers at normal and at low (`2d`; artifacts as `6h, 3 past 1h`:
  age, builds kept, superseded; `runs` for a command; `–` where it
  doesn't run), `changed` (yellow) for a built-in that differs from
  rush's or `yours` (blue), then what the runs read did: freed (green),
  and how many it left with the first reason, from the newest run that
  left any. space turns it on or off, enter opens its numbers (each at
  each level, typed as 30m, 6h, 2d, 1w or 0, keep as a count; or stop it
  running at a level, or have it run there, starting from the other
  level's numbers), r puts a changed built-in back, x twice removes one
  of yours (a built-in can only be turned off). About says what it does
  (a command word for word, and that it never runs when its program
  isn't in `KNOWN_TOOLS`), its numbers in words, rush's numbers when
  changed, and what it did lately.
- Proposed: each proposal as a rule row with who proposed it and when;
  enter asks before accepting, showing the rule whole (a tool command
  word for word, its numbers, the evidence, who) and accepting moves it
  into rules, on, replacing a rule of the same id; e edits its numbers
  first; x twice dismisses it. "none waiting" when there are none.
- What the runs did is read back from the event's `did` and `left`
  lines as `event_fields` writes them (`path: what (rule, freed)`,
  `path: why (rule)`); a test writes them with `event_fields` and reads
  them back, so the two can't drift apart.

## The Projects tree (Rust-only)

In the rail look Projects draws every repository as a tree
(rush-ui-projects-machine `view.rs` `project_tree`). It differs from
Go's projecttree.go in these ways, so a machine with many subagent
worktrees stays readable:

- Pull requests, Temporary and System come first, above the projects.
  With nothing picked yet, the first project is picked
  (`place.rs` `first_project`).
- A repository's heading holds its main checkout's state (branch, how
  many files changed, how far behind), with `needs a pull` in the
  verdict column. There is no `main checkout` row.
- A worktree is named by its branch (its folder's name when it has no
  branch). Its verdict is said only when there's something to do:
  `can go`, `can go, by hand`, or `⚠` and what removing it would lose.
  `in use` and `PR open` leave the column blank.
- A repository's subagent worktrees fold into one row
  (`What::Fold`, id `f<repo>`): how many, their branches, their size,
  how many are working, and how many can go or would lose work. → or
  enter unfolds it, ← folds it again (also from a worktree inside it).
  `Data::unfolded` keeps which are open for the rest of the run.
- At 130 columns or wider the tree sits beside what's picked, as the
  classic table does, its box 60% of the width (72 to 112 columns) so a
  verdict stays near its name. A worktree's or fold's row shows its
  repository on the right. Below 130 columns the boxes stack.

## The list kept between runs (Rust-only)

rush opens on the list as it last read it (rush-ui `listcache.rs`): each
priced reading is saved to rush's cache (`list-kept.json`, at most once a
minute and on quitting), read on a thread as rush starts, and drawn in the
first frame (it waits up to 50 ms for it) until the first live reading
replaces it whole. Until then its rows are drawn as they were but for an
agent's mark that says what it's doing now (working, waiting on you, just
finished, halted), drawn neutral and still so a row that was working last
time doesn't claim to be now; nothing acts on it: no host is dialled and
no reading's hooks run. One from another version or older than a week
isn't shown.

The start is one frame that then only gains details: your top bar is read
before the first frame (Go reads it with the first reading, so it opened
on the default gauges), and the kept file has the top bar's segments as
last drawn with their readings in (and the plan's rows, and the account
beside the folder). Each stands in until its own reading is in, while
the kept list shows and for at most 3 s after the first live reading: the machine's processes for cpu and ram, the
battery and disk, the network, a priced reading for today's spend, the
accounts read (and their limits fetched, for the plan). "costing
transcripts…" isn't said over the kept list's costs.

Measured on the bench copy (870 agents): the list on screen 31-36 ms
after start, against 1.35 s for the first reading.

## Following (Rust-only)

A rush leads or follows (rush-ui's `lead.rs`, after Go's hosted.go:70-77
`Follow`, `following`, `leads`). The one that leads does what rush does
for every session on its own; one that follows shows the same machine and
does what you ask of it, and leaves the rest to the one that leads. Go
follows when the app that embeds its view says so; the Rust rush follows
when `RUSH_FOLLOW` is set to anything: a rush that must never lead, e.g. a
benchmark or test on a copied home, doing no housekeeping and never
starting a lost session's host. Over SSH (`RUSH_VIA=ssh`) it takes
no lock and follows while a view on the Mac holds it, read every 2
seconds, as Go's main.go:252-260 does (`lead::follow_while_led`). A hosted view (`rush open <id>`,
rush-ui's `hosted.rs`, Go's NewHosted: one session at the whole width,
ctrl+6 for every agent beside it, no command bar, only ctrl+q quits;
`RUSH_RENDER_HOSTED=<id>` draws it for `--render`; `--bare`, Rust-only,
cuts it to a strip, the session's own agents a row each and its
conversation, session_core's `bare.rs`, `RUSH_RENDER_BARE=1` for
`--render`) never leads either,
so `leads()` is neither. What only the rush that leads does:

- ends what agents left running and orphans past their grace, with each
  job in the log (`orphans-ended`, `leftover-ended`): its folder and, for
  each process, the program, an interpreter's script and the names of the
  options. No argument's value is kept, as any may be a token or a key
  (rush-fleet's `endedcmd.rs`)
  (`projects_machine/tidy.rs` `to_end`, `due_orphans`; cleanup.go:79,
  snapload.go:84 reap);
- watches disk and memory and offers the cleanup agent, which tidies
  worktrees (`projects_machine/care.rs` `watch_machine`; model.go:1100);
  Beyond Go: `#cleanup` (`care::ask_care`) opens the same sheet when you
  ask, in any rush and whatever the disk and memory say, with the cursor
  on Start and nothing snoozed by Not now; it says so when a cleanup agent
  is already at work. With the plugin on, the sheet offers Start, Start
  one that looks further (`CareChoice::Further`, f: the prompt adds
  `CARE_FURTHER`, which lets it propose caches across the disk and asks it
  to list the big things it leaves) and Not now. Beyond Go, which started
  it in auto mode to delete as it went, it approves first (see "The
  cleanup agent asks first"); and with the disk dire and you away, rush
  itself cleans only what's made again (`dire.rs`, same section);
- switches logins and other agents' accounts (`accounts/autoswitch.rs`
  `auto_switch`, `check_limits`; model.go:1100 autoSwitch, agentquota.go:90
  checkLimits) and looks for logins to keep, which can switch ~/.claude
  back (`accounts/logins.rs` `find_logins`; logins.go:63);
- compresses idle transcripts (`social/mod.rs`; model.go:1100);
- asks about optional plugins and notes it in config.json
  (`plugin_ui/picks.rs`; model.go:1100 checkOptional);
- indexes conversations for search (`cmdbar/mod.rs`; snapload.go:84);
- asks a model what a finished turn wants (`session_core/turnwants.rs`
  `turn_to_read`; turnwants.go:298); a follower reads the cache;
- notes sign-ins found and Getting started's progress in config.json, and
  shows its tips (`accounts/keys.rs` `took_sign_ins`, `accounts/onboard.rs`);
- starts the plugin broker (`rush_plugind::hooks::dial_running` only
  dials one already running);
- starts a lost session's host again (`rush_host::hosts::Sessions::
  following`, set by the binary).

- stops agents finished for longer than Hibernate after
  (`cmdbar/stops.rs` `to_hibernate`; model.go:2036); the stopped
  agent's box then says "rush paused Claude Code" (`stops::hibernated`,
  this run of rush only; else "stopped") and whether its prompt cache is
  still warm, and for how long, as the Prompt cache segment reckons it
  (`dock::stopped_cache`, beyond Go): resumed warm, the first message
  reads the context rather than writing it again;
- puts a finished cleanup agent in Earlier and stops its host
  (`projects_machine/care.rs` `finished_care`; machinecare.go:80);
- tidies done work and settles work that landed, through rush-fleet's
  verdict and settle (`projects_machine/tidydone.rs` `tidy_plan`,
  `settle_looks`; cleanup.go:236, :741), every 10 minutes and every
  minute at most, with readings of the list;
  Beyond Go: a session whose branch has landed is put away at once, but
  while its host still runs it (process alive, not stopped or asleep in
  info.json; `tidydone.rs` `host_running`) its worktree and branch wait,
  as Go would have removed them 49 s after an idle turn and left a
  session sent more work running with its folder gone. A later minute's
  look removes them, by the same rule, once it has stopped or gone to
  sleep; a message before then (it brings the session back from put away)
  keeps them. One `worktree-kept` event ("its session is still running")
  is logged per session, and the 10-minute clean-up of done work passes
  over a running session's worktree the same way;
- restarts sessions' hosts on a new install with Restart on install, or
  while a reload has sessions to move (`settings/updates.rs`
  `watch_hosts`; settings_updates.go:143); enter on Sessions restarts
  them in either;
- moves new sessions to the next provider while the first's accounts
  are all nearly out (`accounts/profiles.rs` `auto_spill`;
  agentquota.go:113);
- tells a session at work its subagent run has written nothing for 5
  minutes, moving the call it waits on to the background first
  (`list_extras/stuck.rs` `nudge_stuck_subs`, a chore every 30 s;
  stucksubs.go). Beyond Go: a run another run started isn't the
  session's (its meta's depth, or its call missing from the session's
  transcript), so it isn't told; a run waiting on a background command
  of its own the session still runs (its result names the task, the
  host's `Info.background` has it) waits 30 minutes, as one in a tool;
  and "rush moved it to the background" is said only when the host did.
  A run is told of once ever: the told runs are kept in
  `nudged-subs.json` (`rush_state::nudged`), so a restart or another
  rush doesn't tell the session again (each nudge wakes it and re-sends
  its whole context). A run whose meta file says `"finished":true`
  (read again while it isn't, as Claude Code writes it as the run ends)
  is never a running tile (`SubagentRuns::stats`), so never told.

Go's other leading jobs (moving pending sessions, putting idle agents to
sleep) aren't ported, so nothing more is gated. A key or command you
press does what it says either way. Discovery reads rush's state.json
and config.json again when they change, so what's put away or hidden,
here or by another rush, stays so.

## Dry run (Rust-only)

With `RUSH_DRYRUN=1` (anything but "" or "0"), every action rush does by
itself, in the rush that leads or in a host, is written down instead of
done, once its own safety checks have passed: one line per action, tab
separated, `time pid action target why`, appended to `dryrun.log` in
rush's folder (`$RUSH_HOME/dryrun.log`, else `~/.config/rush/dryrun.log`;
`RUSH_DRYRUN_LOG` names another file). The same action on the same target
is written once an hour. rush-core's `dryrun::would` is the one call: it
says true in a dry run, and the action skips itself. A key you press
that removes a worktree is written down too, not done.

The actions, by the name the log gives them:

- `end-leftover`, `end-orphan`: processes agents left running, orphans
  past their 2 minutes (`projects_machine/tidy.rs`);
- `remove-worktree`, `delete-branch`, `fast-forward`, `put-away-landed`:
  done work tidied and landed work settled (rush-fleet's `worktree.rs`
  `remove`, `verdict.rs` `settle`, `fast_forward`; `tidydone.rs`);
- `remove-temp`, `empty-stale-temp`: done agents' temp work
  (rush-fleet's `temp.rs`); `remove-cache`, `pnpm-store-prune`: the
  dire clean's (`dire.rs`, rush-fleet's `caches.rs`); `remove-temp-orphan`: rush's scratch no
  session owns, ticked in Clean up (`orphans.rs`); `trim-tmp`: a running session's tmp with the
  disk low (rush-host's `trim.rs`); `expire-kept`: a session's kept
  folder untouched for 30 days, or the oldest with under 5G free
  (rush-host's `keep.rs`, from `tidydone.rs`);
- `compress-transcript` (rush-sys's `squeeze.rs`);
- `hibernate` (`cmdbar/stops.rs`), `stop-cleanup-agent`
  (`projects_machine/care.rs`), `rest-agent` (a host's idle sleep);
- `switch-login`, `relogin-stopped`, `switch-account`, `hand-off`
  (`accounts/autoswitch.rs`, `handoff.rs`); `restore-login`,
  `import-folder`, `keep-signin`, `adopt-folder` (rush-claude);
- `restart-host`, `revive-host` (rush-host's `client.rs`, `hosts.rs`),
  `reload` (Restart on install, `settings/updates.rs`);
- `end-stray` (a host ending another process still running its
  session), `end-stuck-shell` (rush-host), `guard-stop` (the gate's
  memory guard);
- `ask-turn-model` (`session_core/turnwants.rs`), `send-continue` (the
  API back, `social/services.rs`), `set-attribution`
  (`frame/everywhere.rs`);
- `guard-hold`, `guard-move`, `guard-refuse-spawns`, and its
  `switch-login`/`switch-account` (the runaway guard,
  `accounts/guard.rs`).

Rush's own files (its state, caches, the search index, the events log)
are still written. To try a rush that leads without it touching anything,
run it under a sandbox that denies writes outside a copy of rush's folder
and signals to other processes as well (the sweep's `lead-trial.sb`).

## Scratch and kept files (Rust-only)

Every session gets two folders, set in its environment by the host
(`server.rs`, where it starts the agent):

- `$TMPDIR`, its scratch: `/tmp/rush/<project>/<id>/`, or
  `/Volumes/rush-scratch/rush/<project>/<id>/` with the scratch volume
  (an older session's `tmp/<project>/<id>` in rush's folder), linked from `sessions/<id>/tmp`
  (rush-host's `tmp.rs`, see "Sessions' scratch folders"). Builds,
  clones, downloads, caches: short-lived. It may be cleaned whenever
  nothing has it open: the host's low-disk trim (`trim.rs`), done work's
  clean-up, Projects › clean, and the system at reboot and of what's gone
  unused for days. So never a git worktree or uncommitted work: those go
  in the repository's `.claude/worktrees`, or `$RUSH_KEEP`.
- `$RUSH_KEEP`, what it or you may want to look at again (screenshots,
  outputs, logs, reports): `keep/<project>/<id>`, linked from
  `sessions/<id>/keep` (rush-host's `keep.rs`). A tree of its own, so
  nothing that cleans `tmp` reaches it. Once made it stays where it is,
  as the conversation names its files by path. It outlives the session:
  the clean-up of done work (`tidydone.rs`) removes one 30 days after
  anything at its top was last touched, or, with under 5G free once the
  scratch has gone, the oldest first until there's 5G. Never one whose
  host runs, nor one something has open (lsof).

The prompt every agent gets (`SCRATCH_PROMPT`) says which goes where:
`$TMPDIR` short-lived (cleaned whenever nothing has it open, at reboot,
or once unused for days: "may", as the scratch volume isn't emptied at
reboot),
worktrees and anything with uncommitted work in `.claude/worktrees` or
`$RUSH_KEEP`, never `$TMPDIR`, and `$RUSH_KEEP` for what's looked at
again (30 days).
Plugins keep theirs in `$RUSH_PLUGIN_DATA` as before. Projects › clean
doesn't list kept folders yet.

**Agent files** (rush-ui-cmdbar `files/`, Rust-only). Overview › Scratch ›
Browse files or `#files` (`#tmp`) shows the open or selected agent's
outputs. `#files all` includes every local agent in the list. With no
selection that is the default. Peer and remote sessions stay on their
own machines. The sheet reads the host's TMPDIR, the harness's scratch
folders, the session's keep link and specific paths recorded as writes
elsewhere in system temp. It never sweeps the system temp folder. On
open and on r a worker walks breadth first, skipping symlinks and common
build and cache directories. A partial scan is labelled at 100,000
entries or 5,000 files. It sorts by modification time, newest first.

The list and preview sit side by side, stacked below 76 cells. [ and ]
filter by kind, / searches paths and sources, v expands the preview,
and page up/down scroll it. A worker draws the selected image as Kitty
graphics or blocks, text or Markdown from the first 64 KiB, or a still
from macOS Quick Look for movies, documents and other image formats.
An overwritten image is read afresh on refresh. Enter opens the original
in its app, space opens Quick Look, f reveals it and c copies its path.
Closing the sheet leaves no watcher running.

A session's Files tab (`files/tab.rs`) lists the same files in groups: by
type (pictures, documents, code and so on), by folder or by when; a key
turns through them, and enter opens the sheet at that file. The Session
files that were at the foot of Overview are there now; a session without
the tab (another machine's, or one rush doesn't host) keeps them in
Overview. On the phone it's a gallery, from serve's
`GET /api/sessions/{id}/files`.

## One answer for a memory (Rust-only)

The host keeps how you answered a Write or Edit into the session's own
memory folder (the harness names it: `MemoryReader::memory_dir`, Claude
Code's `projects/<repo>/memory`). For the rest of that turn, up to two
minutes, the agent's next request to write the same note or its index,
MEMORY.md, is answered the same way without a card, and logged as
`permission-auto` (reason `memory`). Any other path still asks.
`rush-host/src/server/memallow.rs`.

## The runaway guard (Rust-only)

Three checks that keep a busy few hours from spending a week's limit,
each off until set (config.json `guard`; Settings › Usage › Runaway
guard). rush-core's `guard` decides from what it's handed; the accounts
module's `guard.rs` runs it in the rush that leads, every 5 s, off the
UI thread, and does what it says.

- **Pace**, per account, any provider: the fair share is the room left
  in its longest window (`Quota::weekly`: Claude's week, Codex's
  secondary) over the time to its reset; the burn is what that window
  gained over the last 2 hours. Each reading of each account's week is
  kept in `weekuse.json` (3 hours of them, every rush's readings
  merged), whether or not the guard is on, so turning it on has the
  hours behind it. A reading of a new week counts from 0; one lower
  than the most seen (an older cache) adds nothing. Under 30 minutes
  read says nothing. Past `warn` (1.5×) it's said once; past `trip`
  (2×) it trips, and stays tripped until under `release` (warn − 0.3,
  1.2×). When it frees up is worked out from its use ageing out of
  the 2 hours and its fair share growing as the reset nears. A provider
  without readings has no pace: only the cap and away cover it, as its
  row says. A month-long window (Copilot's premium requests) is paced
  the same way, over the days to its reset: its fair share is small
  (88% left over 29 days is 0.13%/h), so a day's real use there reads
  as tens of times its pace, and it is past its pace. Nothing of
  another agent's runs on it, so it holds only its own sessions.
  Accounts past their pace are kept in `guard-held.json` too, so a
  reloaded rush doesn't say they tripped again.
- **The cap**: agents working at once. A rush session's turn counts 1,
  each subagent in it 1 (its host's tasks not in the background), each
  background agent or workflow 1; background shells 0. Agents rush
  doesn't run count (1 + their running subagents) but are never held.
- **Away**: no key in rush (`Model::last_input`) nor anywhere on the
  Mac (rush-sys `idle`: HIDIdleTime) for `awayMinutes` (20), or the
  screen locked. A lower cap (2), no new subagents or workflows, and
  each session's running turn finishes, then holds; one on #away
  (keep working while I'm away) carries on.

What trips never cuts a turn, and never holds what you send yourself.
A message you send goes: the guard holds only work that starts without
you. Its hold is the host's guard hold (`Op::GuardQueue`, `queue_guard`,
`Info::queue_guarded`), apart from yours (alt+h, `Op::HoldQueue`,
`queue_held`): while it holds a session, a message with no exchange
(yours, typed or answered) goes as it would, at once while idle, at the
turn's end while working; another agent's message (an exchange) or
rush's own waits in the queue (`wire::queue_ready`). The queue card
says so ("yours go when this turn ends · agents' wait: past your pace
on alex · 3.1× · alt+h lets them through"). A Claude Code turn its own
background work starts isn't a message, and isn't held.

`s` on a queued message, and the send-now key, always send now,
whatever holds the queue, yours or the guard's: idle, it goes at once;
mid-turn, the turn is stopped and it goes when it ends. Only what you
sent now goes then (`go_now` in the host): the hold stays for the
rest. A message the agent doesn't take (an image it can't read) is a
`deliver-failed` event and the session's error, and a turn it was to
start isn't left "working" with nothing running (which had a queue
wait for a turn's end that never came, and a send now stop nothing). A
queued image is sent from the copy made when it was queued, else from
where you put it; one gone from both is left out (`image-gone`), its
marker saying so, rather than keeping the queue from going. Joined,
each queued message's images are numbered on, so each marker still
names its own image.

What the guard holds, has moved and has past its pace is kept in
`guard-held.json`, so the next rush to lead lets go of its holds and
not of yours; it looks only once the accounts have been read. A host
that keeps a guard hold the guard no longer has (held before it slept)
is held again or let go at the next look; one held the old way, as
alt+h, is held the guard's way. alt+h on a session the guard holds lets
it through: it isn't held again while you keep it busy, until it has
sat idle for 10 minutes (`LET_THROUGH_FOR`). Held for the cap,
sessions go again in the order held as room frees.

Moves: when the account in use trips, new sessions switch (new sessions
only, as `n` does) to the account under `release` that the work it'd
take on (the tripped one's burn) wouldn't trip, of those the one whose
room would go unused soonest ((fair − burn) ÷ (1 + hours to reset ÷
24)), so room that would be lost at a reset days away counts for less;
the event says why ("bob resets in 4h with 38% left"). Work only ever
moves to an account of its own agent's kind: a Claude session never to
a Copilot account. With none of its kind, work waits. Then each session on a tripped account: a new one (no turns)
moves; one whose prompt cache is warm (`Info::cache_warm`) waits, as a
move writes its whole context again at full price; a cold one moves
(`relogin`), at most once in `moveHours` (6); one that moved already
waits. rush's own switching (auto-switch, other agents' accounts) never
moves to an account the guard has past its pace.

After an early switch (new sessions only), a ~/.claude session left on
the old login stays while its cache is warm, but only for `STAY_CAP`
(an hour, counted from the first turn end its host saw the move). One
busy for hours never cools, so without the cap it spent the old login's
room while the new one's went unused toward its reset. Past the cap it
moves at its next turn end (`account-move-capped`, then the usual
`relogin`: it rests once quiet and its next message starts on the new
login), writing its cache once there. Rust-only.

A switch with `move` readies the login first (`LoginKeeper::ready_login`):
its sign-in, if it has run out or will within 5 minutes, is refreshed
under Claude Code's own refresh lock before any session starts on it.
Four Claude Codes started together on an expired one each failed with
"OAuth session expired and could not be refreshed". The sessions are
then told on a thread each (`relogin_hosts`): one after another, each
taking about 4 s to stop and start, a switch of four took 18 s. A limit
belongs to the agent that hit it: an agent started again begins with
none, and a sign-in failure is never taken for the limit it hit before
(it was, so the new login showed the old one's weekly reset). Rust-only.

A session on an account past its pace is also refused new subagents and
workflows (`Plan::spawns_for`: the sessions on a tripped account, minus
any you let through with alt+h, whose spawns go while you keep it busy;
released, under 1.2×, lifts it). The refusal says plainly that the
user's runaway guard is pausing new agents because the account is past
its pace, and to finish the current work without starting new ones. It
goes through the same `guard.json` / `rush gate hook` path as away.

Said: the list row and queue card ("pauses after this turn: past your
pace on alex · 2.2× · frees at 20:52" while the session's turn runs, then
"held: past your pace on alex · 2.1× · frees at 14:20" once the turn has
finished and the next is waiting; `Hold::say_running`), the header's counts row, the queue card, the provider's
`pace` line and a chip on each account's row; news when an account
trips, warns, or you go away or come back; a desktop notification
(unless Notify is off) when one trips or every account is past its
pace. Events: `guard-tripped` (rush's own), and per session
`guard-held`, `guard-moved` (with the context size and whether its cache
was cold), `guard-released`, `guard-refused` (a spawn), so `rush why`
tells them. New subagents and workflows are refused through
`guard.json` in rush's folder, which `rush gate hook` reads (`refuse`:
for every session, away and the cap; `sessions`: by rush id, for an
account past its pace): Claude
Code's PreToolUse hook matches Bash|Agent|Task|Workflow; it lapses 2
minutes after the last look. A harness without that hook isn't
refused spawns.

Not yet: a session you start yourself isn't held (its first turn goes
on the account picked); the menu bar shows a held session only as
idle.

## Settings › Usage (Rust-only)

What rush does on its own to save tokens and money and to keep agents in
check, on one page after General (`PAGE_USAGE`, rush-ui-settings
`usage.rs`), in this order:

- **Prompt cache**: keeping idle conversations warm, compacting long
  waits, waiting subagents' caches and known-slow commands, each
  harness's subagents' cache life, and the two numbers they share (the
  table in "Keeping the prompt cache warm" below). config.json
  `cacheKeep` and `subagentCache`.
- **Context guard**: the bundled plugin's five rules and their numbers
  (the table in "The context guard"). Its own settings, read as the page
  opens (off the UI) and written as you change them, so its hook sees
  them at the next call. While the plugin is off the section's note says
  so and where to turn it on.
- **Runaway guard**: pace, agents at once, away (moved from General;
  config.json `guard`).
- **Advisor**: on or off (moved from General's Help and advice, which is
  now Help; config.json `advisor`). It has no other setting.
- Then what the transcripts say, once read: totals, the heaviest
  sessions, findings and handovers ("Where the figures show" below).

Left where they were, on purpose: General's Hibernate, Memory (its disk
rows went to Settings › Disk's "When space runs short"),
Stalls (the machine and the list, not tokens), and "#compact starts on"
(your own /compact's choice, not something rush does by itself); Config's
"At a usage limit" (it's the order of that page's grid); Claude Code's
"When a usage limit hits" and "Keep its cache warm" (that harness's own,
on its page). The harness pages keep "Keep its cache warm" and
"Subagents' cache" too, the latter the same value Usage shows.

## Keeping the prompt cache warm (Rust-only)

A provider caches a session's prompt for a while after its last request.
A message after it lapses pays to write the whole context again. Unless
turned off (it's on by default), just before an idle session's cache
lapses, rush sends one small request
that reads the whole cached context: the cache's life starts over at a
tenth of the price. That request is called a bump below.

Prices, as a share of the input price, per token of context:

| provider | cache write | cache read | cache lives |
|---|---|---|---|
| Anthropic, 5-minute cache | 1.25× | 0.1× | 5 min after each request |
| Anthropic, 1-hour cache | 2× | 0.1× | 1 h after each request |
| OpenAI (GPT-5 family) | 1× (no extra) | 0.1× | 5–10 min idle, up to 1 h |
| Gemini (implicit) | 1× (no extra) | 0.1–0.25× | minutes, not stated |
| DeepSeek | 1× (no extra) | 0.1× | hours (on disk) |

What one idle stretch costs, for a context of C tokens (Anthropic):

```
                       5-minute cache             1-hour cache
message, cache warm    0.1 C                      0.1 C
message, after lapse   1.25 C  (+1.15 C)          2 C  (+1.9 C)
one bump               0.1 C + ~300 tokens        0.1 C + ~300 tokens
bumps that equal one   ~11                        ~19
  lapse
```

A bump is worth it only if you come back while the cache is kept: 3
bumps (0.3 C) pay off if the chance you come back in those 15 minutes is
over 26% (0.3 / 1.15). That chance falls the longer a session sits, so
the rule keeps the cache for a short while after the turn ends and then
lets it go:

- A bump goes when the cache has under a minute left (`LEAD`), the
  session went idle less than **15 minutes** ago (Settings › Usage ›
  Prompt cache › for), its context is at least 20k tokens (Smallest worth keeping), and the bumps this idle stretch stay under
  half a rewrite (5 for a 5-minute cache, 9 for an hour's; Most refreshes
  per wait sets another number) and under the rewrite itself counting each bump's ~300
  tokens of question and answer.
- A 5-minute cache kept 15 minutes takes 3 bumps (at about 4, 8 and 12
  minutes idle) and lapses at about 17 minutes: 0.3 C spent to save 1.15
  C. Example: 150k tokens on Opus at $5/M input: a lapse adds $0.86, the
  3 bumps cost $0.23.
- An hour's cache (Claude Code signed in) is left alone at the default:
  it lapses at 60 minutes idle, past the 15. Set "for" to 2 hours and it
  gets one bump at 59 minutes (0.1 C to save 1.9 C if you're back in hour
  two).
- 20k tokens is the floor because below it a rewrite costs cents ($0.13
  at 20k on Opus at $5/M) and Claude Code's own instructions and tools are
  most of the context; the bump's own ~300 tokens matter only far below
  that.
- A cache that has lapsed already is never bumped: that bump would be
  the full rewrite it's there to save.

Not compacted instead, unless set. Compacting before the lapse costs a
read of the context, a summary of a few thousand output tokens (5× the
input price) and a write of the summary next time: about 0.3 C at 150k,
paid whether you come back or not, against a 1.15 C rewrite paid only if
you do. It also loses detail the agent then reads back from files, which
costs turns. Claude Code already compacts itself when its window fills.
So by default, past the 15 minutes the cache just lapses.

Compacting long waits (Settings › Usage › Prompt cache › compact long
waits: off, after 1 hour, after 2 hours; `cacheKeep.compactAfter` in
minutes). Past an hour or two idle, coming back to the session soon is
unlikely, so the 1.15–1.9 C rewrite is likely to be paid later anyway,
and a compaction now (about 0.3 C) makes the next message write the
summary instead. The rule, in `cachekeep::decide`: at the look a minute
before the cache lapses, with the context at least the smallest worth
keeping, a session whose cache would lapse once it has been idle about
that long (`warm_until − idle_since + LEAD ≥ compact_after`: within the
minute a bump goes early) is compacted (`Verdict::Compact`) rather than
bumped or let go. Main conversations only (Claude Code can't compact a
subagent from outside), and only an agent with `Feature::Compact`
(`KeepIn.compact`). Never one working, with a decision waiting (`needs`,
`decisions`), something running in its background (`tasks`,
`background`), whose cache has lapsed already, nor again until it has
had a turn of its own after the compaction's (`Stretch.compacted_turn`,
carried from one idle stretch to the next: the compaction is a turn of
its own, so the turn count must pass it by 2). An hour's cache (Claude
Code signed in) lapses at an hour idle, so "after 1 hour" compacts it at
about 59 minutes; set "for" to 2 hours as well and it's bumped once at 59
minutes and compacted at about 119 with "after 2 hours". A 5-minute
cache reaches an hour only if it's kept warm that long, which its bumps'
cap (5) doesn't allow at auto. How: the guard's `HostOps::compact` sends
`/compact` to the session's host, as the compact sheet's own compaction
does, and logs `cache-compacted` (context, ttl, idleFor, warmUntil, after
in minutes, why) for `rush why`; a failure logs `cache-compact-failed`.

Never bumped: a session asleep (its program has exited; waking it costs
more than the bump), done, working, with a queue, held by the runaway
guard or by you (alt+h), stopped by a limit or retrying an API error, on
an account past its pace, or while you're away (the guard's away
check). A rush id may be bumped once in 2 minutes (`RETRY`).

How. The pure rule is `rush_core::cachekeep` (`decide`, the multipliers,
`worth`). The leading rush's runaway guard look (every 5 s,
rush-ui-accounts `guard.rs keep_warm`, gated by `lead::leads` as the
guard is) weighs each idle hosted session and keeps per session its idle
stretch (when it went idle, its bumps). The host's `keep_warm` op (host
proto 12) sends the bump through the Conn's `CacheKeeper`, found only on
an agent with `Feature::KeepWarm`; it refuses a session that isn't idle,
has a queue, has no agent running, or whose cache has lapsed. The bump
isn't use: the idle wait to sleep runs on, no turn starts, nothing is
sent as a message or queued, no notification, and the op isn't logged as
a setting. Once back, the host sets `cacheWarm` to now plus the cache's
life and logs `cache-kept` (context, ttl, idleFor, warmUntil, costUsd
the read, savesUsd the lapse it avoids, at the agent's own prices); a
failure logs `cache-keep-failed`.

The cache's life: the host reads it from each request's usage. Any
5-minute write makes it 5 minutes (the newest part of the context lapses
first), else an hour's write makes it an hour; a request that wrote
nothing leaves it as it was. Unknown, `cacheWarm` stays an hour after the
last request, as before, and nothing is bumped. The header's "cache warm"
reads the host's `cacheWarm` when there is one.

Claude Code: the bump is a `side_question` control request with an empty
history. Claude Code answers it from the last request's own cache-safe
params (`getLastCacheSafeParams`: the same system prompt, tools and
messages), so it reads the main conversation's cache; nothing is written
to the transcript and no turn starts. A process that has made no request
yet (just woken) has nothing to answer from and replies null; that, or a
synthetic stand-in answer, is a failure, and `cacheWarm` stays. Other harnesses don't declare
`KeepWarm` yet and are skipped: Codex has no request outside a turn;
OpenAI, Gemini and DeepSeek charge no extra to write the cache, so a
lapse there costs 0.9 C at most and DeepSeek's cache lives for hours.

Settings: Usage › Prompt cache (its own page beside General, with the
context guard, the runaway guard and the advisor; see "Settings › Usage"
above), kept in config.json's `cacheKeep`; a config that says nothing is
today's rule (`CacheKeep::settings` gives `cachekeep::Settings::default`):

| row | choices | default | `cacheKeep` | read by |
|---|---|---|---|---|
| Keep idle conversations warm | on, off | on | `on` (written only as false) | the guard's look |
| ‧ for | 5, 15, 30, 60, 120 minutes | 15 | `minutes` | the guard's look |
| ‧ compact long waits | off, after 1 hour, after 2 hours | off | `compactAfter` | the guard's look |
| Keep waiting subagents' cache | on, off | on | `subagents` (written only as false) | the host, as a session starts |
| ‧ slow commands in background | on, off | on | `ahead` (written only as false) | the gate, every command |
| Claude Code subagents' cache | automatic, 5 minutes, 1 hour | automatic | `subagentCache` (by harness) | the host, as a session starts |
| Smallest worth keeping | 10k, 20k, 50k, 100k tokens | 20k | `minTokens` | both |
| Most refreshes per wait | auto (half a rewrite), 2, 3, 5, 9 | auto | `refreshes` | both |

"Keep idle conversations warm" is on by default: a bump is a request
rush makes on its own, and on a plan it counts against the account's
limits, but three bumps cost about a quarter of the rewrite they save.
Each harness that can has "Keep its cache warm" on its own page (as
Usage says, on, off; `harnesses`): off there is off for its subagents
too. "Claude Code subagents' cache" is the same stored value as the harness
page's "Subagents' cache"; only harnesses with `Feature::SubagentCache`
show it, labelled with the harness's name. The numbers that stay
constants: `LEAD` (a minute), `RETRY` (2 minutes), the prices, each
bump's ~300 tokens and each step-in's ~1,000.

### Subagents' cache (Rust-only)

Everything outside the main conversation (subagents, workflows,
background and helper requests) has a prompt cache of its own, 5 minutes
unless Claude Code is told otherwise (2.1.316: the environment variable
`CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL`, which wins, or the setting
`subagentPromptCacheTtl`: "5m" or "1h"; `ENABLE_PROMPT_CACHING_1H=1` makes the
unset case an hour). A subagent that waits on a long command past its
cache's life pays to write its whole context again (1.25× the input price
against 0.1× for a read). A 1-hour cache writes at 2× but lapses far less.

Measured. `rush_core::subcache` is the pure rule: a `Tracker` per
subagent takes its requests in order, with a way to price tokens (the
agent's own `Pricer`; the core holds no price). A request is a lapse when
more than the cache's life passed since the subagent's last request (5
minutes until a request wrote a 1-hour cache; the newest part lapses
first, so any 5-minute write makes it 5), it wrote the cache, and it read
back less than the last request sent. The tokens that lapsed are the last
request's size less what was read, up to what was written (at least 1,000);
the lapse costs their write less their read. `SubCache` adds up `lapses`,
`cost`, the part of it an hour's cache would have avoided (a gap under an
hour: `avoidable`), and `hour`: the dearer write (2× against 1.25×) on every
5-minute token written, bar the rewrites it would have avoided. An hour
would save `avoidable − hour` when that's positive (`hour_saves`).

Claude Code reports it from its transcripts: `Totals.track` follows each
transcript's requests as they are priced (a request begins at its first
line's time), and `spend.rs` adds a subagent's or workflow agent's into
`Spend.sub_cache` (the spend cache's version is 2 for it). Shown:

- the Overview's Cache section, a line from the session's own requests
  (any harness's, a run at a time): `subagents' cache  4 lapses · $1.40 ·
  1-hour would cost $0.60`, then ` · 1-hour would save $0.80 (Settings ›
  Claude Code)` when it would have paid and the harness can set it;
- the Projects list's section line, from each agent's `Spend.sub_cache`:
  `· $1.40 lapsed, 1-hour would save $0.80`.

There is no `rush spend` command in the port, so none shows it.

Set. `Feature::SubagentCache` ("subagentcache") is the capability: the
harness lets rush say how long its subagents' cache lives; only Claude
Code declares it. Models › Harnesses › Claude Code › Subagents' cache
(also on Settings › Usage › Prompt cache as "Claude Code subagents' cache", one stored value) is automatic (sets nothing, the default), 5 minutes or 1 hour, kept in
`config.subagentCache` by harness kind. The host reads it as a session
starts (its first start, a wake, or a move onto a new build), into
`StartOptions.subagent_cache`, and the Claude adapter puts
`CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL=5m|1h` in the environment it starts
Claude Code in; automatic sets nothing. A running session keeps what it
started with.

### Keeping a working subagent's cache (Rust-only)

A subagent waiting on a long command (a test run, a build) past its
cache's life pays to write its whole context again when the command
returns. Its next request is certain, so there's no bet on whether it
comes back: the only question is whether stepping in costs less than the
rewrite. Moving the command (b) needs no request of rush's own and no LLM
call; where that can't be done Claude Code is asked for one small request
against its cache (a).

What Claude Code 2.1.328 lets an outside process do, read from its
binary (the stream-json control protocol, the hooks and its plugin
modules):

- (a) A request against a subagent's own cache: through a plugin module
  only, whose `$.agent.spawn` may fork a subagent
  ("Refreshing a subagent's cache" below). No control request does it:
  `side_question` (the main keep-warm's bump) answers from
  `getLastCacheSafeParams`, the main conversation's last request, and
  takes no agent. `send_task_message` is refused in print mode (only a
  remote host has it).
- (b) Moving its running call to the background: yes. The
  `background_tasks` control request with a `tool_use_id` (ctrl+b's)
  looks through every foreground task, a subagent's included (a Bash or
  PowerShell call becomes one after 2 seconds, with its `agentId`), moves
  it and answers `{"backgrounded": true|false}`. The command runs on; the
  subagent's call returns at once ("Command was manually backgrounded by
  user with ID: …. Output is being written to: …"), it makes its next
  request while the cache is warm, and the command's end reaches it as a
  notification. A subagent's background command stops when it gives its
  final answer, and Claude Code tells it so.
- (c) Before a call: the PreToolUse hook's answer may set `updatedInput`
  (`run_in_background: true`) and `additionalContext`, and its input has
  `agent_id` for a subagent's call.

The rule is `rush_core::subkeep::decide`, beside `cachekeep::decide`: a
step-in goes when the subagent's cache has under a minute left (`LEAD`),
it waits on a call its agent can move, its context is at least 20k
tokens, and its step-ins in a row (a request that needed none starts the
count over) stay under half a rewrite (5 for a 5-minute cache, 9 for an
hour's): the same two numbers as the idle sessions' (Usage › Prompt cache's smallest worth keeping
and most refreshes per wait; `decide` takes `cachekeep::Settings`) and under the rewrite counting each
one's ~1,000 tokens beside its read (the call's new result, and the few
words the subagent says before it checks back). A cache already lapsed
or a subagent making its own request is let be. For 150k tokens on a 5-minute cache: a
step-in costs 0.1 C + 1k ≈ 16k tokens' worth, a lapse 1.15 C ≈ 172k;
at Opus's $5/M input, $0.08 against $0.86.

The host follows each subagent from its agent's own events
(server/subkeep.rs `SubWatch`): its messages carry the call that started
it as their parent, so it knows when its last request was, how long its
cache lives (by what that request wrote, as for the main conversation),
its context, the calls it waits on, and which of those its agent has
made a foreground task of (`TaskStarted`, not in the background).

What Claude Code 2.1.328 sends, and how each is read:

- A host reads its agent `lightly` (`StartOptions`): the main
  conversation's tool results are relayed unread. A subagent's are read
  (conn.rs `relay_only`), as only they say a call has returned. While
  they were skipped too, every call stayed open for the subagent's life
  and held all its moves. 4 hours of one session's events replayed: 645
  calls open at the end and nothing moved without the results, 6 open and
  every long shell call moved with them.
- Each block of a request is a message of its own, under the request's
  id. The first of a new id starts the cache's life over, and closes
  every call before it: a request is made only once they have returned. A
  call whose result never came (a reply dropped and asked for again)
  can't stay open.
- In Code Mode a subagent's own calls are REPL and Poll. A script's shell
  command is known by its `task_started` alone, whose `tool_use_id`
  (`repl_…`) no message has named, and whose `parent_task_id` is the
  subagent's own id. Claude's `Neutral` ties that id to the call that
  started the subagent by its messages' `agent_id`
  (`TaskStarted.subagent`). Moving the task gives the script, and then the
  subagent, its turn back. Only commands started since the REPL call it
  waits on are its.
- That call returns as soon as its script is sent off ("(dispatched #1)"), and
  the subagent's next request comes when the script has ended, or a Poll
  after it has returned. With no other call open it waits on the script, and
  its cache is refreshed: its commands are left alone.
- The message with a script's call comes once that call has ended, model
  `<synthetic>`, no usage. It is no request, and leaves the cache's life
  and the context as they were.
- A subagent woken by a message runs as a new task under that message's
  call, but its messages keep the call that first started it. It ends by
  its task's id.
- Of two shell commands made at once the second may wait for the first,
  and is no task until it runs. The first is moved, and the second as
  soon as it's a task: one step-in. Another kind of call made before the
  one that can move runs beside it and holds the turn, so nothing is
  moved ("another call it waits on can't be moved to the background").

A timer goes a minute before the soonest cache of a subagent waiting on a
call lapses, and again as it lapses where nothing could be done; the look
runs on a thread of its own, and the moves go through the Conn's `SubagentKeeper` (`Feature::SubagentKeepWarm`, Claude
Code's "by moving its long shell call to the background") off the
host's lock. Each move is a `subagent-cache-kept` event (how: "moved", agent, calls,
command, context, ttl, sinceRequest, steps, costUsd the extra request,
savesUsd the lapse), a move that found nothing `subagent-cache-keep-
failed` (not tried again), and a cache that did lapse with the subagent
still waiting `subagent-cache-let` with why, once a request. A call back
in time is no lapse: Code Mode's Poll returns by itself at about 4m30s.
Its row in the dock says `‹ moved to background to
keep its cache` (the host's `subKept`, by the subagent's call, until it
ends). It's on with Usage › Prompt cache's "Keep waiting
subagents' cache", its own switch apart from the idle sessions' (`cacheKeep.subagents`,
`CacheKeep::subagents_on_for`: off where the harness's own "Keep its cache
warm" is off), read as the agent starts.

(c) a step earlier: the host notes how long each shell command took
(`rush_state::took`, took.json under rush's folder, by the folder the
session started in, only those of 30 seconds or more, the newest 200 a
project), and puts that folder in its agent's environment as
`RUSH_PROJECT_DIR`. rush-gate's PreToolUse hook, for a subagent's Bash
call (`agent_id` set) not already in the background whose command took
at least its cache's life less a minute last time (`subkeep::ahead`;
the life from `CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL` or
`ENABLE_PROMPT_CACHING_1H` in its environment, else 5 minutes), answers
`run_in_background: true` with a note: it took that long, check on it at
least every 4 minutes (`check_back`) in short waits, and don't answer
before it ends. It's a `subagent-cache-ahead` event. Its switch is
Usage › Prompt cache's "slow commands in background"
(`cacheKeep.ahead`, `ahead_for`: only while the subagents' cache is kept),
read at every command; the threshold stays the cache's life less a
minute.

#### Refreshing a subagent's cache (Rust-only)

A subagent that waits on a call that can't be moved (an MCP tool, an agent
of its own, a question to you, Code Mode's Poll) pays for its whole context
again when the call returns past its cache's life. Claude Code can be asked for
a request that reads the subagent's cache and changes nothing else.

A subagent waits while a call of its own is open or, once it has ended,
while a job of its own runs, whose end wakes it. Of 1,102 lapses of over 20k
tokens and 5 minutes in 30 hours of one machine's sessions, 954 (87% of the
tokens) had a call open, and 95% of that was in waits under 27 minutes; 15
were ended and woken by a job. The other 133 were ended and sent a message:
most that end never are, and refreshing them, replayed over the same
sessions, cost about what it saved, so none of those is refreshed.

**Jobs.** They are what `background_tasks_changed` lists under the
subagent's task (`parent_task_id`): its commands and its own subagents in the
background, and its Monitors. One that ended with a job running is followed
as one that waits on a call, until its last job leaves the list. The
session's own jobs, and another subagent's, wake others. A Monitor with no
end (`persistent`) is no wait. A subagent started in the foreground has its
commands and Monitors stopped as it ends, so it waits on none. Claude Code
gives no subagent ScheduleWakeup, and one in the background no CronCreate.

**A known end** (`Sub::until`). A Monitor's `timeout_ms`, the `sleep`s a
command begins with, and how long the command took the last time
(`took.json`, below) say when a wait ends. One that ends after the last
refresh the rule allows would (27 minutes) gets none, rather than five and
the lapse too. Calls: the last of those open to end. Jobs: the first, and
only where every one's end is known. Past that end nothing is known of it.
Claude Code stops the background command of a subagent that has ended after
30 minutes, and 12 of those 15 waits lasted within a minute of that, 7 on a
Monitor set to 30 minutes and 5 on a command, whose end can't be known
beforehand. Those 5 get their refreshes and lapse as well: over the 15, what
the rule saves and what it spends are even.

**The module** (rush-claude `submod.rs`, `submod/register.ts`). rush writes
a plugin with one module to `claude-module/<hash of its files>/` in its
folder and passes it with `--plugin-dir`, beside your own plugins, where
the session keeps subagents' caches (`StartOptions.subagent_keep`) and the
cache isn't an hour's. The module reads its asks every 5 seconds from the
file `RUSH_SUBAGENT_KEEP` names (`.rush-subagents.json` in the session's
temp folder), from a subagent's first sign of life to 40 minutes after its
last. For each it checks the subagent runs or completed, then
`$.agent.spawn`s with `subagentType: "fork"` and `parentAgentId`: a copy
with the subagent's conversation, prompt, tools and model that answers "ok". Its request reads the whole cached context, which
starts its 5 minutes over, and writes about 500 tokens. Neither the
subagent's conversation nor its parent's gains a line. A fork's tool calls
are denied, a fork is never forked, and your SubagentStart and
SubagentStop hooks hear nothing of one (but where a managed plugin takes
those events first, as Claude Code's own `cc-plugin-sec-default` does). Where
it can't it says why in a `ui_log` line. rush waits for that word, or the
fork's start, until the cache would lapse and 30 seconds more: a loaded
computer took 44 seconds to start one, and a wait given up at 25 let two forks
of one subagent start.
**Changed instruction files.** Claude Code reads CLAUDE.md and all it imports
once, and again after a compaction of the main conversation. Each agent run
that begins after that is told of every file that differs from what its
transcript says, whole. A running subagent hears of it only when it ends and
is messaged, or compacts; a fork is a run that begins, and what it's told goes
with it, so every refresh of a subagent that moves between them wrote the
files again: 50k tokens each with 136 KB of files, for 63 of 211 refreshes in
three hours, over half their cost. The module's `prompt.attachment` hook leaves
them out of a fork, and only that: what its subagent was told stays, so the
request is the subagent's own, block for block, and the refresh's words. With
81 KB of files changed, a refresh after the compaction wrote 24,298 tokens
without the hook and none with it. Where `cc-plugin-sec-default` is seated
(a machine with managed settings, a Team or Enterprise organisation) it takes
the event first and forks are still told; Claude Code seats it unless managed
settings set `prependPlugins`.

**When** (`subkeep::decide`, `Step::Refresh`). A minute before the cache
lapses, then 30 seconds before (`REFRESH_LEAD`: a refresh's start is known
to the second), where nothing can be moved, only for a 5-minute cache of
the smallest context worth it or more, and while refreshes since its last
request cost under half a rewrite (5, about 27 minutes). What each did cost
counts too (`subkeep::cost`): one more goes only while the sum and another
like the last stay under half the rewrite. Its next request starts all of it
over. None is made while the account is at a limit. A held
queue holds none: the subagent works on. The kind of call doesn't matter,
nor how many are open, nor whether another subagent started this one. An
Agent call that returns while its subagent's task still runs (started in the
background, or moved there) ends nothing.

Code Mode's Poll returns by itself after 4 and a half minutes, before a
cache read as it began lapses. A subagent that waits on one alone is looked at
only 20 seconds before the lapse (`SubWatch::polls`, `POLL_LEAD`), when it has
nearly always returned, and refreshed if it hasn't. One request may hold a
chain of scripts and Polls, though, which run one after another: a Poll with
calls behind it, or begun more than 20 seconds into the cache's life, doesn't
give the subagent its turn back in time, and it's refreshed as for any other
call, as often as the chain needs.

**Rest and restarts.** Only the agent's running process can refresh. A
session with a subagent or a job running isn't idle, so it neither rests nor
moves onto a new build meanwhile; an idle one rests as any does. An agent
that is stopped takes its subagents' open calls and jobs with it.

**What isn't seen.** Claude Code 2.1.328 sends no messages of a subagent that
a Code Mode script starts in the foreground (`run_in_background: false`), only
its `task_progress`, so its cache isn't kept.

**A miss** (the refresh wrote more than it read, and read under half the
context: `subkeep::missed`) costs what the lapse would have. It ends
refreshes for that wait of its subagent; a second in a row ends them for the
subagent until it has compacted (its context under half of what it was). Two
subagents missing in a row, with no refresh kept between, end them for the
agent process: `subagent-cache-refresh-off` with why. One that failed cost
nothing, and is tried once more while over 3 seconds of the cache are left;
the module begins none later than that. A context as
big as Claude Code compacts at is compacted by the fork instead (it writes
less than half of it): that is no miss, but no context as full, up to 5%
over it, is refreshed again, so the subagent's refreshes go on once it has
compacted. A context further over lives in a bigger window. The same
event says, once, that this Claude Code didn't load the module. What makes a
fork miss is a tool list unlike its subagent's: in Code Mode, Claude Code
2.1.328 leaves `Poll` out of a fork of a subagent that was started with it.

**Nothing shows it.** The fork's lines are taken out of the session's
output before the tap and every event (`headless::Options.sift`,
`Refresher::take`): its task's start, progress and end, its messages, and
its entry in `background_tasks_changed`, which isn't passed on at all when
nothing else in it changed. So it's in no list or count, the session stays
idle, and it holds up no move to a new build. On disk its
transcript begins with a copy of its subagent's: 3 seconds after it ends
`tidy` cuts that down to the fork's own request and removes its meta file,
so its cost is in what the session spent and it's no run of the session's.
Until then every reader of the runs passes over its description (`MARK`),
and `transcript::consume` starts its count over where the fork begins.

**Where it can't**, `subagent-cache-let` says which it was: this Claude Code
hasn't the module running, the subagent's task isn't known, a refresh before
missed, too many failed, it came too late, or its context would be
compacted.

**Events.** `subagent-cache-kept` and `subagent-cache-keep-failed` with
`how: "fork"`: agent, context, ttl, sinceRequest, refreshes, read,
written, costUsd (from what it read and wrote) and savesUsd or err.
`subagent-cache-let` says `refreshes` too.

### Cheaper model for routine subagents (Rust-only)

Opt-in, off by default (Settings › Usage, its own section after Context
guard; `rush-ui-settings/src/cheap.rs`). Routine
subagent work (a described edit, a lookup, a search, running and reading
tests, a mechanical refactor) doesn't need the strongest model. rush calls
no model to decide; it only tells the agent and, optionally, sets one
environment variable.

What Claude Code really offers (read from 2.1.316's binary, and
`rush-efficiency`'s catalog already knew the variable):

- The Agent tool's `model` parameter: `sonnet`, `opus` or `haiku`.
  Per call, and it wins over everything below. This is the lever for
  "on".
- A subagent definition's `model:` frontmatter, under the call's.
- `CLAUDE_CODE_SUBAGENT_MODEL`: the default for every subagent that names
  none; `CLAUDE_CODE_SUBAGENT_MODEL_FORCE` overrides even a named one
  (rush never sets that). It would downgrade design and debugging too, so
  it is only the separate "all subagents" choice, never what "on" does.

Setting `config.cheapSubagents`: `mode` ("" off, `on`, `all`; "all" is
offered only while some harness has `Feature::SubagentModelAll`) and
`models` (harness kind to model). Each harness's choices come from
`Registry::cheaper_models`: the models in its own list that its pricer
prices below its default model, dearest first, so Claude Code offers
Sonnet (the default choice) then Haiku; a harness with none says "not
offered". Features: `SubagentModel` (the agent takes the model from
rush's words: Claude Code yes; Codex planned, its models aren't priced)
and `SubagentModelAll` (rush sets the one model for all: Claude Code,
through `StartOptions.subagent_model`, which the Claude adapter turns
into `CLAUDE_CODE_SUBAGENT_MODEL`).

"On" adds one part to the system prompt (`rush-host/src/cheap.rs`,
`prompt(model)`), word for word the same for the same model, after the
feed and before the worktree note (the parts a setting can change come
last, so the rest stays cached); off, nothing is added. rush's own
`spawn_agent` takes a model, so the same words cover it. The host reads
the setting as a session starts, like the subagents' cache.

The Efficiency place counts subagents whose model is Sonnet or Haiku
(`View.sub_cheap`, `sub_cheap_cost`) and the saving: the same tokens
priced at the agent's default model less what they cost
(`price::saved_against_default`, from the existing price tables). It is
an estimate: the strong model might have taken more or fewer turns. It
shows as a finding, and in the advisor's digest. Subagent rows in
sessions already show their model, read from the subagent's transcript.

### Every model as a harness's own subagents, and tiers (Rust-only)

Full detail is in `docs/native-agents.md`.

**What an adapter gets.** `StartOptions` carries `others` (an `OtherAgent` for each model or tier to offer, under its plain name with a description) and `delegate` (`rush_core::adapter::Delegate`, which runs one call and blocks until it's answered).

**How rush answers.** The host (`rush-host/src/native.rs`) builds the offers from `spawn_agent`'s own picks, so it respects the same enabled adapters and accounts. The Delegate runs the call through `SubAgents::spawn` as a hosted child of the session (Meta `spawnedBy`). Only harnesses in `native::NATIVE` get this:

- **Claude Code** registers each model as an `--agents` stand-in on haiku (`maxTurns` 1, no tools), plus SDK hook callbacks. PreToolUse swaps the task for a one-word one; PostToolUse runs the real task and returns the answer as `updatedToolOutput`. Each call costs one haiku turn.
- **Codex** gets a `run_agent` dynamic tool on `thread/start` and answers `item/tool/call` itself, with no extra hop.

Every other harness with MCP is told rush's `spawn_agent` is its own subagents (`OTHERS_NOTE`). Pi and Antigravity keep their shell stand-ins.

**Model tags and cache advice.** In Harnesses › Config open a cell and
select a model. `g` edits the tasks it suits, separated by commas. `c`
edits a note about cache windows and waiting. A blank answer clears that
field. `Config.modelGuides` stores both under provider/model, shared by
harnesses and billing methods. A current versioned Claude id resolves to
its matching Claude Code alias. `agents::runners_of` puts these preferences
in the descriptions used by native tools, MCP and shell instructions.
The caller chooses a model. Tier selection and quota checks stay the same.

The host tells every session to keep long waits with the lead and use
background completion notices. It distinguishes Claude Code's usual 1h
main cache from its native subagent cache, using the same 5m/1h choice and
environment precedence as the gate. A child hosted by rush has its own
main conversation. Native Claude workers and hosted children receive
the model's cache note too. These are planning hints. Actual cache writes
and the keep-warm rules below still determine when rush intervenes.

**Tiers.** `others::place` puts a model in a tier (top, workhorse, quick) with traits (long-context, vision, cheap) based on the words in its id. `Config.modelTiers` overrides that, and it's set in Models › Config with `t`.

**Models that run only by name.** `Tier::ByName` ("by-name" in `Config.modelTiers`) is in no tier. Nothing is there by default; the user puts a model there (`others::by_name`), and with none held back every list, tier and start is as if this didn't exist. Every list an agent sees describes it as "Only when the user asks for it by name". The host keeps which of these the user's newest message or answer asked for (`Config.asked_models`, `Host::note_asked`), taken as it's given to the agent. One in the same turn adds to it and one in a later turn (`Config.asked_turn`) takes its place, so an ask lasts through wake-ups to the next message. Another agent's message (it has an `Exchange`) and rush's own notes change nothing. Unless that message asked for it, `byname::refusal` turns down `spawn_agent`, `start_agent`, `run_agent`, the shell stand-ins and, through `Delegate::refuses` in the PreToolUse callback, Claude Code's own Agent calls. That callback isn't the context guard's hook, so `agent-model` off doesn't matter. A call that names no model is left alone. The name alone isn't an ask: `others::names_said` finds it and `adapter/asked.rs` says whether its sentence plainly asks for it, in English or Portuguese. "no fable" and "why fable?" end an ask, and what it can't place doesn't count. A program that puts words of its own around the user's gives theirs in the send op's `typed`, over HTTP too, or in `RUSH_TYPED` for `rush session send`; only those are read, and empty means none are. Which words were whose isn't saved, so a message still queued when its host is replaced, or edited while queued, asks for nothing.

**Picking a model for a tier.** A tier name, optionally followed by traits, is accepted wherever a model name is. `native::tier_pick` picks a ready model with quota, choosing the least-held provider, so parallel calls spread out. A process-wide hold list counts the calls that are running. The run's Meta gets `spawnLabel` = "top · astra", which the card, the Subagents panel and the board show.

**GLM fix.** `agents::takes` used to refuse a provider that rides the leader's own harness whenever the leader's cell for it wasn't on (GLM, whose ★ is ZCode). Now it falls through to the general rule, and the `*-claude` pairs list their provider's own models.

**One call, one row.** In Claude Code the stand-in and the hosted run share the Agent call's id: the PreToolUse hook starts the model, and the run's `spawnStep` is that `tool_use_id`. `Runs::rebuild` leaves out Claude Code's run for any call a hosted run answers. The Orchestrator lane for the call takes the hosted run's name ("top · astra") and its liveness.

**GLM in Claude Code, as Z.ai's guide sets it up** (`cross::zai_env`, for glm-claude only). On top of `claude_env`'s endpoint, key, empty API key and no nonessential traffic, it sets:

- opus, sonnet and fable to the model picked, or `glm-5.3[1m]` when none is picked
- haiku and `ANTHROPIC_SMALL_FAST_MODEL` to `glm-5.3-flash[1m]`, so background jobs run on Flash
- `ANTHROPIC_MODEL` to the model picked, with `[1m]`, which is also passed as `--model`
- `API_TIMEOUT_MS=3000000`, `CLAUDE_CODE_MAX_CONTEXT_TOKENS` and `CLAUDE_CODE_AUTO_COMPACT_WINDOW` at 1M, and `DISABLE_TELEMETRY=1`

The pair reports a 1M window (`ContextWindower`), where it used to fall back to the 200K default. DeepSeek and Ollama in Claude Code are unchanged.

### Images in tool results (Rust-only)

Go counted an image in a tool result as nothing (only its text parts'
bytes). An audit of two days (2026-11-07..09) found agents had Read 3,297
images, 1,680 of them a path the same session had read before, and one
subagent's context grew from 24k to 300k on 1,126 images. An image stays
in context, so every later request pays for it again as a cache read.

`image.rs` reads an image's size from the first bytes of its base64 (PNG
IHDR, GIF screen, WebP VP8/VP8L/VP8X, JPEG's first SOF found by walking
segment lengths), decoding only the 4-character groups those bytes are
in, never the whole image. Its tokens follow Anthropic's rule, from
platform.claude.com/docs/en/build-with-claude/vision ("Resolution and
token cost") and vision-coordinates ("How Claude resizes and pads
images"), read 2026-11-09:

- tokens = ⌈w/28⌉ × ⌈h/28⌉ (one visual token per 28×28 patch);
- first scaled down, aspect kept, to the largest size whose edges, padded
  to 28, fit the long-edge limit and whose tokens fit the budget (the
  docs' binary search, short edge rounded half to even);
- high-resolution tier (Claude 4.7 and later, Fable, Mythos, and a model
  it can't place): 2,576 px and 4,784 tokens; standard tier (the rest,
  Haiku 4.5, Sonnet 4.5, Opus 4.6 and older): 1,568 px and 1,568 tokens.
  So 1920×1080 is 2,691 tokens on Opus 5.5 and 1,560 on Haiku 4.5.
- An image whose size can't be read counts `UNREAD_TOKENS` (1,568, the
  standard tier's budget).

`image.rs` is the one copy of the rule: the context guard's copies and
contact sheets (rush-bundled `contextguard/images.rs`) take its patches,
resize and tiers' numbers rather than a port of their own.

The docs' older w×h/750 rule with a 1,568 px long edge is superseded by
the patch rule (1000×1000: 1,333 by the old, 1,296 by the new; small
images differ more, 200×200 being 53 against 64).

Per hour (`Bucket`, additive keys Go ignores): images `im`, their tokens
`it`, image tokens re-read `ik`, images read again `ix` and their re-read
tokens `ixk`. Re-read tokens are exact for the transcript: a request
re-reads every image already sent (an image is first sent by the request
after its result, as a cache write, and read by each one after), until a
compaction drops them. Per transcript (`File`): path → image reads
(`ird`), the open Read calls' paths, the image tokens held, and the most
held at once (`imx`). `rv` (`FILE_REV`) makes this build read again a
transcript an older one (or Go's, which drops the key) read, without
changing the cache's version Go checks.

Findings (costs at the transcript's cache-read price, said as estimates):
"N image reads were of an image the same session had read already"
(from 10 repeats; names the path read most) and "N sessions were heavy
on images" (50 images or more, or the images held a quarter of a peak
past 50k). Their fixes are rush's words: note what an image showed rather
than reading it again, batch them, a contact sheet, downscaling first, or
a fresh reviewer that reads each once.

### Codex in the Efficiency place (Rust-only)

Efficiency reads more than one agent: `source::sources()` is Claude
Code's and Codex's, and `Store::refresh` reads each profile through its
kind's Source (`source_for`; a profile naming no kind is Claude Code's,
an agent with none, as Kimi, is passed over). Each File says its agent
(`ag`, empty for Claude Code, so its files are as Go wrote them). Codex's
files are cached in `efficiency-agents.json`, apart from
`efficiency.json`, which Go's build reads and would count them in.

`codex.rs` reads `$CODEX_HOME/sessions/YYYY/MM/DD/rollout-*.jsonl` (the
profile's folder, else `$CODEX_HOME`, else `~/.codex`): session_meta for
the thread's id and folder (a `source.subagent` makes it a subagent),
turn_context for the model, and event_msg token_count for each request.
OpenAI's input_tokens includes the cached and cache-written tokens, so
input is what's left; output includes reasoning. Codex writes a count
again when only its rate limits move, so a count whose running total
(`total_token_usage.total_tokens`) hasn't changed is the same request;
an `info` of null is skipped. Codex has no Pricer (rush-codex), so its
tokens are counted and never priced: no dollars are made up.

A View splits by agent (`View.agents`, sessions, subagents and a Bucket
each), and `Query.agents` narrows it to some (none: every agent). The
advisor's digest says the split only when there's more than one agent,
so a Claude Code digest reads as before. There is no Efficiency place
in the Rust port; `rush efficiency` and Settings › Usage show the
figures (below).

Findings, in tokens: "N Codex sessions ran near their context window"
(a transcript with 20 requests or more that sent 90% of the window,
`NEAR_WINDOW`, `NEAR_REQS`) and "N long Codex sessions ran on <model>"
(200 requests or more on a frontier model that has a cheaper one:
`codex::FRONTIER`, the one place Codex's model names are, gpt-6-astra →
gpt-6.1-sol).

Counts in the findings (and the advisor's digest and `rush efficiency`)
have their thousands marked, "1,680", `findings::count`. That includes
the findings ported from Go, which printed plain numbers: a deliberate
departure from "keep Go's words exactly" (AGENTS.md), made at the
user's request so every finding reads alike.

### Where the figures show (Rust-only)

Go had no Efficiency screen or CLI in the end, so the findings had no
reader. `report.rs` (rush-efficiency) works out one `Report` for a
query: each agent's totals (requests; input split into uncached, cache
writes and cache reads; output; dollars where the agent has prices,
"not priced" for Codex), the five transcripts that processed most
tokens (input and output, not dollars) with their project, start → end,
peak context and requests, the findings biggest cost first in their own
words, and Emeritus's handovers.

- `rush efficiency [--since 7d] [--agent claude|codex] [--json]` reads
  what's new in every profile's transcripts (the same store and cache
  as the place's), prints a table of the agents, the sessions, the
  findings with their details wrapped under them, and the handovers.
  `--since` takes 90m, 24h, 2d or 1w; `--json` is the same report whole.
- Settings › Usage shows it under its rules, the last 7 days, read as
  the page opens (off the UI, one `Store` kept while rush runs): "Where
  tokens went", "Most tokens processed", "Findings" and "Emeritus
  handovers", a row each, drawn by the row itself so the rules' columns
  don't move; a row's About says the rest (a finding's detail, a
  session's model, cost and transcript, a handover's method). The
  sections are there only once the report has something, and a read
  that finds nothing never hides one shown. A page of its own would be
  new chrome for four short lists; Usage is where you go to change what
  they point at.

What a handover saved is an estimate, said as one wherever it shows:
A's context at the handover less B's at its first request, times B's
requests, as if A had done B's work at its own size, priced at the
cache-read rate. It leaves out a compaction A might have made and what
the baton cost to write. B's transcript is the one of the conversation
the event's `toSession` names, exactly (the same agent; its own
transcript over a subagent's). Only an older event without `toSession`
falls back to the heuristic: the same account and agent, not A's
conversation, begun from 30 minutes before the event to 5 after, whose
first context is nearest the event's `toContext` (within a quarter of
it or 5k); that one, and only that one, says so, in the handover's line
and so in its About, the digest and the CLI (`Saving::by_time`). An
event naming a conversation not read yet isn't matched by the heuristic:
it shows the per-request figure only, as does a fallback that found
nothing. The advisor's digest has a line for them, and one per handover
with its threshold and lineage, only when there were any.

## A session's runs

The Session follows the runs its session started (session_core's
`subs`, `running`, `workflow`, `subview`): its subagents listed beside its
transcript, a workflow's agents, the agents rush hosted for its shell or
`spawn_agent` calls, and those only a task says. One reader per session
reads them off the UI thread, a read at a time (`Model::later`), and the
frame takes in whole what it brought: the list, each run's numbers
(`RunStat`: what it's doing, its steps, tokens, cost and last words; the
transcripts stay with the reader), each task's output tail, a workflow's
files, and the run shown whole, as a slice of fresh lines its
`SessionView` takes. It reads once a second while something runs, at
once when asked (a run opened), and not at all
when nothing does. The dock shows the running ones (or the column beside
a wide conversation, or the top of the views panel while that's open);
a run opened is driven in its pane (below); ↑ from the box picks the
dock's runs and space opens one. The agents rush hosted for a session come from the
binary's `Hosts::spawned` (rush/hosted.rs `hosted_runs`, spawns.go
hostedRuns): the hosts whose meta says `spawnedBy` it, their prompt and
start from the request exchange, their transcript where their agent keeps
it.

A restart kills a session's runs: they work in its agent's process, and
none goes on in the next. So a run whose call the transcripts leave open
but which last wrote before the session's agent last started (its host's
`started_at`, or its agent's process's start if later: a 'revived' and
'host-started' leave both) is stopped, not quiet: `SubagentRuns::
set_since` and `cut` (rush-claude's subruns.rs), set by the fleet's
loader (no running tile, so nothing nudges it) and by the session's runs
(its row says stopped).

### Runs and tasks on the conversation's page

A session's runs and background tasks have no views of their own
(Rust-only, the owner's call 2026-11-14: Go, and the port before this,
had a Subagents tab and a Background tab). A run is opened from its step
(enter or → on the subagent's call), from the dock's or the column's
Running rows (space, a click), from a card's link or the views panel, or
with shift+↑↓, which step through them all (`subview::cycle_sub`); it
opens on the conversation's page (`openrun.rs`). Where there's room, it
takes the column right of the conversation, its whole height: from 149
wide, not the column's 171, the conversation keeping 90 to 124 cells and
laid out to what's left of the run, the run asking for 80 and having 56 at
least (`openrun::run_width`: 80 at 180, 133 at 260), a rule down its left and its top row the way
out ("tab back · esc closes", and ✕). Where it doesn't, or when Settings
asks for it (Interface › Look › Open a subagent: under its step,
`Config::runs_open = "peek"`), it's a peek, as an editor peeks at a
definition: a frame under the row of its step, three fifths of the
conversation's height (ten rows at least), its own conversation scrolling
inside and its box at its foot, the parent's conversation going on under
it (`conversation::splice_peek`); a step out of sight docks the frame over
the box. The run takes the keys as it opens, if it has a conversation or a
box; tab moves them between it and the conversation, and its edge lights
while it has them; esc (from either, its box empty) or its ✕ closes it,
the conversation's pick back on the row it was opened from. A workflow
opens the same way (`subview::flow_lines`): when it started, how it
stands, each phase and how far it got, its agents a row each that opens
that agent's run, esc on which comes back to the workflow. Its model,
worktree, steps, cost and effort show in the run's head. Where a run works
is the
worktree its own calls reached into most (`Session::worktree_most`): a
subagent's transcript only says the folder its parent was in when it
started it, so it's read for that only for agents rush hosts. Under the run is a box to message it: an agent rush hosts gets it from its own host
(`spawned::send_text`); a running subagent whose host has an inbox, into
that; any other Claude Code subagent has no line of its own, so the main
session is asked to pass it on with SendMessage (which resumes one that
finished), and the box says so; a workflow's agent without an inbox, or a
session rush doesn't run, can't be reached, and the box says why
(`relay::route`). One box is live at a time: while the run's pane has
the keys the session's own isn't drawn, and the foot names whose it is
("enter send to <run>"); without them it says "tab or click here".

### A run's pane

A run is never a screen of its own (the user's call, 2026-11-09: 93f00065
opened one full width; that's gone). Opened, or tab or a click in it,
gives its pane the keys (`subpane.rs`),
and then everything a session's conversation does works in it, at the
pane's width: ↑↓ pick rows (↑ from the empty box picks its queue's last
first, as a Session's), enter → ← open and close, ctrl+o shows all, o
opens a step's file or diff, PgUp/PgDn, Home and End (End follows its
tail), the pins and the "↓ N more" pill, a click picks or opens a row or
follows a link, dragged-over text copies. What's typed goes to the run's
own box (`subbox::run_key`), with its queue above it (picked with ↑,
edited, moved, merged, dropped, held, ctrl+enter sends now), routed by
`relay::route`; one nothing can reach says why, and what's typed goes
nowhere, the session's box neither. tab gives the keys back to the
conversation, the run left open; esc on its empty box closes it (and isn't
the first of esc-twice). The key guide's first section is the pane's keys
while it has them (`Ext::here_keys`).

/compact typed there: a child rush hosts is a session of its own, and it
goes to it as typed in its own box. Claude Code can't compact a subagent:
its control requests (interrupt, stop_task, set_permission_mode,
get_context_usage, rewind_files) have none for one, and SendMessage
passes words, not commands; each compacts on its own as it fills. The box
says so, and the pane's facts say how full its context is ("context 45k
of 200k · 22%", from its view's last request).

The run's conversation is the `SessionView` subs.rs reads for the run
picked (`Runs::detail`); `subpane::as_run` swaps it into `m.session`'s
place for the length of one call (`Core::as_run` makes
`views::view_name` say "conversation" meanwhile), its dragged-over text,
rows and row under the pointer into the session's, so the Session's
drawing (`conversation::rows_of`), keys (`Model::session_key_at`, at the
pane's size) and clicks (moved to where the conversation's text starts)
work on it unchanged. A swap of the two views moves a few hundred bytes;
nothing is copied or laid out again. A child rush hosts still opens as
its own session (`spawned::open_session`, alt+o); its header's first row
says `‹ <parent> › <child>`, and a click on the parent goes back to it
(`subpane::child_crumb`).

What it costs the UI thread (Rust-only, 2026-11-09). A subagent's run is
one turn: what it was asked, then thousands of calls, and the renderer
lays out a turn at a time, whole. Before, for a run of 5,000 steps:

- its reading was applied on the UI thread: a short one's (under 2 MB)
  a 512 KB slice at a time, a frame and a reading each, the pane showing
  its start growing; a long one's end as lines; and the reader's own
  copy taken over there (`seed_detail`, a stat of its file);
- its first frame laid the whole turn out on the UI thread;
- every key that moved the pick drew every part of the turn again: the
  pick was in each part's memo key (`units.rs unit_ctx`);
- the pane kept a scroll of its own and drew a plain body, so nothing a
  session's conversation does worked in it.

Now its first reading, and more of a long one, are built on the reader
(`read_detail`: a short one's copy topped up, or a short one whole at
once, or a long one's last 2 MB) and laid out there as the pane
last drew (`worker::warm` with the view's `drawn`, primed before the
reading's asked for); the frame takes them by a move (`seed`,
`take_end`, `take_whole_drawn`, which keeps the place). The pick is in a
part's key only when it comes to or leaves one of its rows, so a key
draws two parts. What's left per frame is a working run's: its turn is
walked again each tick, its finished parts copied, not drawn. `cargo
bench -p rush-convo --bench subrun` has the four; `rush events -k
ui-stall` the live UI's.

What the worker reads ahead is kept whole (2026-12-27). It read every
command for the files it wrote and every step for the agent it ran, but
the first was kept for its own thread and the second without which steps
it had looked at, so the first step to land after a conversation opened
had the drawing thread read them all again: 45 ms of a frame at 457
turns and 4,870 steps. Commands read are every thread's
(`shell_run_kept`), and the steps looked at come with the answer
(`SpawnSteps::seen`): 4.4 ms, the edits summed again. A load of the
list copies no agent (`look`) and asks the disk where /tmp is once, not
for each row. `RUSH_BENCH_TRANSCRIPT=<file> cargo bench -p
rush-ui-session-core --bench real` has the two on a transcript.

A long run isn't read whole once its end shows (2026-11-09): a run is
one turn, laid out whole, and one subagent's transcript here is 1 GB. Its
pane asks for more only once it's scrolled to within a screen of the top
of what it has ("reading earlier…", `subview::more_above`): four times as
much of its end, or the whole once that's most of it, swapped in with the
rows from the pane's top to the end kept (`SessionView::keep_rows_below`),
so nothing on screen moves. And a run opened doesn't wait behind every
run's numbers: while the subagents view showed they were all followed,
each a whole transcript (572 runs, 2.6 GB in one session here), and the
run's reading came after them in the same pass. `Runs::hurry` is set when a run
is picked or asks for more: a pass under way stops between runs (or part
way through one, `Tail::stop`, its numbers left as they were) and reads
the run picked; what it skipped is read in the next pass.

A run is finished only on a real end: its task-finished notice (an
interim one saying running or pending isn't), its session's process
gone, or a restart since it began. A quiet transcript isn't one while
the session's process lives (`SubagentRuns::set_alive`); a launch in
the background (`isAsync`) and a SendMessage to a run by its name wake
it.

A background command or monitor shows under the step that started it
(Rust-only, 2026-11-14; Go had a background view): what Go's background
view drew for it (list_extras::jobs `task_rows`, Go's jobLines block),
but its own first row, which is the step's, and the view's lead
(`running::task_rows`, handed to the conversation as `Options::bg` by
`taskcards::sync_out`, drawn by rush_convo's `bg_rows` on the step's
gutter). The step stays open, its mark spinning, while the task runs:
its facts, what it's doing and its last lines, or the file it writes
standing for its output. Its output opened (the step's live fold: from
the dock's row, the notice the task woke the agent with, or ▸) it's the
whole block: its recent output, the other files its command writes, the
processes under it, busiest first, and its launch script a d away on
the step (`job-details:<id>`). The turn a task woke says so on its notice
row, a ref of its own (`t<n>:woke`, from `Turn::woke_call`) that goes to
the step. From what the reader last brought: nothing is read to draw
it. A workflow opens on the conversation's page (above). x (ctrl+x) stops the picked task, b and
ctrl+b move what the turn waits on to the background, x on a run stops it
alone (session_core::jobkeys, the host link's `Op::StopTask` and
`Op::Background`). While a running task's step output is opened, the reader also
reads the machine's process table (session_core::jobprocs: one sysctl and
the agent's tree filled, the last table kept for CPU and let go once
nothing's open): the task's process, its CPU and memory, the processes
under it, and the shells its Bash calls run in, for the chain's command
running now. Rust-only, those processes read as commands
(`jobprocs::proc_words`, jobs' `proc_line`): a harness's eval wrapper
(Claude Code's source-the-snapshot … eval '…') as what it runs, home as
~, doubled slashes made one, the program bright, flags and redirects dim,
what joins commands orange, a long path with its middle left out. While any Bash call of the session runs (`Session::shell_running`)
the shells are read on every look too, opened or not, as Go read them on
every fleet read (snapload.go:60), so the conversation can say which command
of a chain runs. A shell whose own output file is empty is read from the
files its command writes (jobTailFrom), every other one listed once it's
opened; a plugin's card stands for a task it knows; a finished task's
rows are kept until what they're drawn from changes. The agents rush
hosted for a session are read whole (those in another format by their
own adapter, `read_history`), again only once their file grows: their
steps and replies go under the step that ran them, and Changes takes
their edits.

### What enter does while it works, and "all tasks" (Rust-only)

The box's edge says what enter does, not a name for it: "enter queues
it for when it's done", "enter guides it at its next step", "enter
stops it and sends", then "ctrl+t to guide" (the next way; not said
of an agent that only queues). Go's edge said "queuing · ctrl+t coalesce":
"coalesce" was the host's word for batching what's typed into the turn
under way, and nobody knew what it meant. The task row on the box no
longer has "all tasks ›" at its right, over the edge's words; it ends
the last row of the open list ("+12 more · all tasks ›"), a click on
any of whose rows opens Tasks as before, and all of the head opens and
shuts it.

The task row's head takes the cursor (`keys::stack_nav`, `tasks_keys`,
`TASKS_REF`): ↑ from the box lands on it, enter and space shut and open
the list, ← shuts it, → opens it and then the Tasks view, ↓ and esc are
back in the box, ↑ goes on up to the card, the queue, the dock and the
conversation ("Where the cursor goes", below). The
hints under the box say ctrl+t changes "what enter does while it
works" (Go named the four ways), and a message sent flashes "sent ·
ctrl+r lists what you've sent" (Go: "ctrl+r › Sent has it"); "The two
message boxes", below, has the rest.

### Where the cursor goes (Rust-only)

One model for an open Session, in every layout (alone at any width,
beside the list, wide with its column). Go's keys differed from place to
place; where they did, these five rules win
(`session_core::keys::stack_nav`, `side::focus_key`, tests in
`screens_tests/session_core/tests_cursor.rs`, a table of place × key →
place for each layout):

1. **↑ ↓ go through what's on screen, in the order it's drawn.** From
   the box up: the task list's head, the card that waits, the queue's
   messages last first, the dock's runs and tasks bottom to top, then
   the conversation's rows. ↓ undoes ↑ a stop at a time and ends in the
   box. No stop is passed over. (Go: a card took ↑ before the task
   list's head; ↑ from a card went to the conversation past the queue;
   ↓ from the conversation went to the box past the dock's bottom rows
   only by luck of which hook saw it first.) Rows drawn in the column
   beside a wide conversation are not in this walk: they are the
   column's.
2. **→ opens the thing under the cursor; ← shuts it, then steps back.** → on a thing
   already open goes into it (the task list's head: the Tasks view; a
   run: its pane). ← on a row shuts what's open round it; with nothing
   open it lets go of the row, and in an empty box with nothing picked
   it goes back to the list, as Go's ← did (esc is the agent's, so ← is
   the way back). (Go: → from the box went into the column and ← came
   out of it.) Kept from Go: → on an agent in the list opens
   it, and ← pushed three times against the start of typed text asks
   "Back to the list?".
3. **tab, and { }, change pane.** tab and } go on: list → conversation
   → the column or views panel beside it, if there is one → list. { goes
   back one. With nothing beside the conversation this is Go's tab.
4. **esc steps out a level at a time**: the column → the box (the row
   picked in the conversation still picked) → no row picked → the list.
5. **enter acts on the thing under the cursor and space does the same
   wherever enter acts** (the task list's head, a column item, a row
   that opens). In the box enter sends, as ever.

One mark for the cursor: `▍` in orange on the selection's ground
(`dock::picked1`, `conversation::cursor_mark`), on a conversation row
(Go: a grey `▏`), a queued message, a dock row, a column item and the
task list's head (was `▌`). While the column or the views panel has the
keys the conversation's mark goes faint and the box's top line says
"picking beside · typing or esc returns here", so one pane is lit. The
hint row names the moves from where the cursor is: on the task list's
head, on a row ("→ ← open · shut"), in the column ("↑↓ pick · enter ·
→ open · esc back to message · tab Agents"), and in the box "tab the
side" where → used to be.

A card that waits has the keys from the start while the box is empty
(its letters answer it), so with one up the walk starts on the card; a
card is a stop only over an empty box, as before. ctrl+n, from anywhere
in a conversation, opens the agent that has waited on you longest
(`needsjump`).

The column scrolls (`Side.top`, `Side::reveal`, `side::wheel`): it was
cut at its foot, so a pick could go below it. Its window follows the
pick, keeps to its ends, and says "↑ N more" / "↓ N more" on the rows
it gives up; the wheel over it moves it and not the conversation. The
pick is kept by the item's name from frame to frame, not its row, so
rows arriving above it don't move it.

Subagents with many shells (`running::running_preview`): the few runs
drawn (five) follow the run the pick is on *or whose task it is on*.
Go followed only a run picked, so stepping up through runs with shells
of their own, each step onto a shell of a run past the fifth drew the
first five again with the pick out of sight. Under a run at most four
of its tasks are drawn, round the pick, with "… N more above" and "+ N
more" (`DOCK_JOBS_SHOWN`); the column, which scrolls, draws them all
(`Ctx.whole`).

Switching between subagents: alt+↑ and alt+↓ open the previous and next
run of the session, from its box, from a run's pane, and from inside a
hosted child (`subview::cycle_sub`, `subpane::child_key`), without going
back to the list of them. esc from a child's empty box is its parent
with that run's pane open. The child's breadcrumb says so: "· subagent 2
of 5 · alt+↑↓ the others · esc back".

Queues round subagents say whose they are: the session's own is "queue
for the main session" while a run's pane is open beside it, a run's is
"queue for <its name>" with "one goes each time it ends a step", and
the count on a run's row is "✉2 queued" (was a bare "✉2").

### The two message boxes: one model, one set of words (Rust-only)

The Agents box under the list (`list_extras::prompt`) and a Session's
box (`session_core::keys`, `dock`, `sendmode`) take the same keys for
the same things and say them in the same words. Each thing has one word:

| word | what happens to your text | key | how it comes back |
|---|---|---|---|
| send / sent | goes to the agent now | enter (ctrl+enter while it works) | ctrl+r, the history |
| queued | waits for the turn under way to end | enter while it works | ↑ picks it |
| guide | goes into the turn, read at its next step | enter, once ctrl+t chose it | ctrl+r |
| clear / cleared | wiped from the box (esc, ctrl+c) | esc | cmd+z or ctrl+/ (undo) |
| set aside | out of the box, back in it after you send | ctrl+p | ctrl+p (the empty Agents box: #stash) |
| history | what you sent, set aside, cleared and replaced | ctrl+r (#stash) | enter puts one in the box |
| more | every key, as you have them | f1 | |

"Stash" stays the history's name (its sheet's title, #stash, Settings ›
Plugins) and the setting that can call it Drafts; nothing a key does is
called stashing any more (the drafts plugin's Stash words are "Set
aside", "set aside"; Go's were "Stashed", "stash", "your stash"). A
decision held off the box says "set aside and answer" (was "stash and
answer").

**Flashes.** Every way text leaves a box flashes where it went and the
one key that gets it back (`hooks::keep_sent` with `Went`, `hooks::
cleared`, the drafts book's `stash`): "sent · ctrl+r lists what you've
sent", "queued for when it's done · ↑ picks it to change" (Go said
"sent" of a queued message), "sent into the turn · it reads it at its
next step · ctrl+r …", "cleared · cmd+z or ctrl+/ brings it back" (Go
also named the history, a second way back), "set aside · back in the
box after you send · ctrl+p brings it back now". With something set
aside, sending adds "what you set aside is back in the box".

**The hint row** under either box, in a fixed order: what enter does now
(only with something typed), then at most two keys that matter most in
this state (`sendmode::box_keys`: typed and working, ctrl+enter and
ctrl+t; typed and idle, ctrl+p and ctrl+r; empty, the way back to what
was cleared, then to what was set aside, the queue's ctrl+enter, ctrl+x
where esc can't stop it, ctrl+r), then f1 and esc saying what it does
now (`sendmode::esc_word`: "clear" with text, "stop the turn" on a live
turn, else "back"; Go said "back" whatever esc did). The Agents box
says the same: ctrl+p set aside while typing, undo's keys for two
minutes after a clear, #stash with something set aside, and f1, not
Go's ?, which is a letter once something is typed. f1's rows say it in
the same words (the keymap's titles: "history: …", "… brings back what
you cleared", "what enter does while it works: …"), and #stash's
description names ctrl+p, not Go's ctrl+s, which does nothing of the
kind.

**The Agents screen's own row**, with nothing typed, is `enter open`, the
count that needs you, `ctrl+k go anywhere`, updates waiting (only when
there are some) and `f1 more`; every other key is in f1. The preview
beside the list is the last of the conversation, with no frame and no
token counts.

esc with a selection in the Agents box lets go of it first, as a
Session's box does (Go cleared at once).

Left as they differ, for the list's sake: with nothing typed in the
Agents box, ctrl+p and ctrl+r are the list's (split, rename), so #stash
is the way to the history there; ctrl+y redoes in a Session's box but
opens the pull request from the list (shift+cmd+z redoes in both).

### A turn waiting to be tried again (Rust-only)

A provider's error (529) has the host try the turn again, 15 s then
doubling, eight times. The header said "retrying · 1 of 8 in 12s" and
nothing else did, and no key stopped it. Over the box now
(`dock::retry_row`): "↻ trying again in 12s  try 1 of 8 · a message
goes now · ctrl+x gives up", gone while the try runs. ctrl+x there
sends the host `interrupt`, which with a retry waiting and no turn
running gives it up (`gave_up`, "you stopped it trying again", the
generation moved on so the timer's send is moot); the session stays
and your next message carries it on. The header says "now", not Go's
"in –", once the time has come. The header's folder is bright and
bold, so the project a session is in reads at a glance.

### What you open, counted (Rust-only)

`rush_ui_base::usage::opened` writes a `ui-open` event (`rush events
-k ui-open`) with two fields, `what` and `name`: a sheet's type as
`Model::open_sheet` takes it (`Sheet::type_name`), a session's view as
`show_view` changes it, a preset shown, a # command run, a / command
rush answered. Names of rush's own only (`tidy`: one short word, else
nothing is written): never what's typed, a session's name or a path.
It's there so what is never opened can be found and taken out; the
log said nothing of the UI before.

### The list's columns, some turned off (Rust-only)

`Model::col_widths` hid each column under a width worked out for all six
on (CPU and running under 96, tokens under 76, RAM under 64, cost under
44), so with only CPU on it was gone in a list RAM alone would still
show in. With any column turned off in Settings, those left go only
when the row has no room for them and 40 cells of name
(`ROOM_FOR_NAME`), in the same order. All six on, the widths are Go's.

### The list's WORK column and weights (Rust-only)

- A rush session's host counts what it has done as it hears its agent,
  never by reading a transcript: its task list's tasks done and in all
  (`taskwatch::Watch`, TodoWrite and TaskCreate/TaskUpdate) and the files
  its Edit and Write calls changed and weren't refused, its subagents'
  too, shell writes not (rush-host `work.rs`). They're kept in the
  session's `work.json`, so a woken host counts on, and said in
  info.json's `work` (`rush_core::agent::Work`), which the fleet puts on
  the row (`Agent::work`). Any other row, and a rush session that hasn't
  touched its list or a file since, has none: its cell is blank.
- The WORK column (`list.rs` `widths`, between TOKENS and COST, 13
  cells) says `13/18 · 42f`. It's on by default (Settings, "work") but
  only there while some row has work, so a list of none looks as Go's.
  Narrow, it goes before cost: with Go's six on, it first takes running
  and CPU's place, then goes too, the name keeping `ROOM_FOR_NAME`.
- A weight by each name, three cells (`Work::weight`): by the files
  changed plus the tasks still open, none for no count, one up to 5,
  two up to 20, three past that. Dim, faint where the row's mark is; drawn
  only where every row keeps `ROOM_FOR_NAME` for its name after it
  (`weighs`), the name column and the header's LATEST moved by it.
- "Sort rows by" takes `work` as it takes cost: like the others it marks
  the header (▾); rows within a section keep their section's order.

### One name for a model, and a new session's effort (Rust-only)

A Claude alias (`fable`, `opus[1m]`) is named as the model it runs now:
`rush_claude::modelname::model_name` reads `pricing::alias` first, so
"fable" is "Fable 5.2" wherever the agent's namer is asked
(`Registry::model_name`, `look::model_word`). Go said "Fable" for the
alias and "Fable 5.2" for the id, and the session's status row said
"fable 5.2" (PrettyModel) over a `/model` list of bare ids. The status
row's model now asks the namer too (its `· 1M` kept), and `/model`'s
rows say the name before their note (`rushcmd::named`). The other
`pretty_model` copies (the overview, the account's usage, the opening
card) still say ids their own way.

The New session sheet (shift+tab in the box, `newsheet.rs`) has a third
row, effort, where the route's harness takes one: ←→ go round its
efforts, the first "as Settings has it", and what's picked goes out as
`StartOver.effort` for that one session.

### A long Changes list (Rust-only)

Go lists every file a session changed in the order it first touched
them, whatever their number; a session of six thousand files, most of
them only what its shell commands seem to have written, was a wall with
its edits lost in it. Up to 30 files (`changes::FLAT`) the list is
Go's. Past that (rush-ui-session-core `changes.rs`, `folders`):

- The files with lines of their own come first, and the heading counts
  only them (files, lines, reviewed). What only shell commands wrote is
  under one row after them, shut: `▸ 4757 more by shell, their lines
  not counted` (`more:shell`).
- More than 30 files, in either part, go under their folders: one row a
  folder, by name, shut, with how many files it holds and what they add
  and delete; a file under it is said by its name alone. A folder (or
  the shell's row) holding the picked file is open, so a file picked
  from the column beside the conversation is always in sight.
- Space, enter or → opens and shuts these rows as it does a file's
  (`changes::opens`).

At any length, a row too narrow for all of a file's turns says the
first and the last (`#2 … #475`) where Go said neither turns nor counts,
and the counts alone when even that has no room (`turns_right`).
`shell_writes` no longer takes a URL or another machine's path for a
file of the folder (`file:///x`, `me@box:site/`: a colon before any
slash, `elsewhere`).

## Screens

rush-ui's frame (`src/frame/`) is what every screen hangs off: the
header and its place tabs, the pages row, key/mouse/paste routing, boxes
drawn over the screen, the Agents box and text editing. Screens are added
without editing it: each group of screens owns one module under
`src/screens/` (`session_core`, `session_cards`, `list_extras`, `cmdbar`,
`projects_machine`, `settings`, `accounts`, `plugin_ui`, `social`; turn
yours into a folder with a `mod.rs` if it grows) whose
`pub fn register(x: &mut frame::Ext)` the frame calls once as each Model
is made. Everything below is in `rush_ui::frame`.

- **Places.** `PlaceId::{Agents, Projects, Harnesses, Settings}`, in the
  bar's order. A top-level screen is a `Place` (`frame/places.rs`):
  `name`, `body(&mut self, m: &Model, w, h) -> Vec<Line>` (the rows
  under the header, `w` wide, indented two cells by the frame, which
  shows `h` of them scrolled so a row on `SEL_BG` stays in view: draw
  only those), `key(&mut self, m: &mut Model, k: &Press) -> Out`, and
  optional `mouse` (x, y within the body), `paste`, `hint` (the bottom
  row's keys; a flash replaces it), `pages`/`page`/`set_page` (the pages
  row and `[ ]`/tab), `pages_line` (a pages row drawn your own way, as
  Settings' tabs), `enter`/`leave`, `asking` (a question being typed:
  `, . < >` are text then) and `wake_at`. Register with
  `x.place(PlaceId::Projects, Box::new(MyPlace::default()))`; until then
  a placeholder says the place isn't here yet. Harnesses and Settings
  are both the settings group's. A page of Agents past its list (the
  Wall) is a `Place` too: `x.agents_page(Box::new(Wall))` replaces the
  placeholder of the same name. Navigation is the frame's: `, . < >`
  with nothing typed (and never in an open conversation, where they're
  text), `ctrl+\` always, esc back to Agents (Go's `setView`,
  `placeStep`, `landOnNeeds`), clicks on the tabs. `m.set_place(id)`,
  `m.step_page(d)`, `m.set_page(i)` do it from code.
- **Machines (Rust-only).** `rush-ui-base/src/heads.rs` holds which
  machine the Agents screen is for (`Heads.pick`: all, this one, or one
  connected), and `m.on_head()` says which one is acted on. An open
  conversation decides it by its own agent, whatever is picked. What would
  start there (`HeadStart`: folder, harness, model, effort) is kept per
  machine, read by `rush-ui-cmdbar/src/headsheet.rs` from that machine's
  serve; `Ext::commands_first` lets it take #new, #with, #model and #effort
  before this machine's own. `rush-remote/src/connect.rs` adds a machine;
  `attach::follow` keeps the connected ones listed while rush is open, one
  thread for all and one for each, and leaves one another process follows.
  The third place's id is still `PlaceId::Harnesses`; it's called Models.
- **Keys.** `Press { code, mods, s }` (`s` is Go's key name, cmd as
  `super`; `Press::of("ctrl+k")`, `k.text()` the char typed). Handlers
  return `Out`: `Pass` (not mine: the next in line has it), `Idle`,
  `Draw`, `Close` (a sheet closes; a place goes back to Agents), `Quit`.
  The order is Go's `key()`: `x.keys` hooks (every key, first: the
  command bar's ctrl+k, a remap), the key help, ctrl+q, a question, a
  sheet, place moves, then the screen showing: a Place's `key`, else
  with a conversation open `x.session_keys` then its own, else ctrl+c,
  `x.list_keys` then the list's own and the Agents box. To add a key to
  an existing screen push a `fn(&mut Model, &Press) -> Out` onto
  `x.list_keys` / `x.session_keys` / `x.keys`, returning `Pass` for keys
  that aren't yours. `m.press("enter")` presses a key through all of it.
- **Sheets.** A panel over the screen with every key until it closes:
  `trait Sheet: Any` (`frame/sheet.rs`) with `body(&mut self, m: &Model,
  w, h)`, `key(&mut self, m: &mut Model, k) -> Out` (`Close` closes;
  opening another sheet replaces it), optional `width` (0 is 112, never
  past the screen less 6), `mouse` (`Pass` leaves clicks to the frame,
  which presses the keys a click stands for: a row with `▍` is ↑/↓ then
  enter, a tab drawn by `sheet_tabs` is `]`, a key in a `keys(...)` row
  is that key, outside the box esc), `paste`, `wake_at`. Open with
  `m.open_sheet(Box::new(s))`; reach the open one with
  `m.sheet_as::<MySheet>()`. Pieces: `sheet_title`, `sheet_tabs`,
  `sheet_row`, `window`, `text_field`, `center`; `dialog::edged_box`,
  `paste_at`, `fade`, `Model::modal_over` for boxes of your own. Ready
  made: `Picker` (rows under headings, typing that narrows them,
  `Pick`, `on_pick`, `on_query` to look for more off the UI thread and
  set them through `m.picker()`), `ChoiceSheet` (/model's list, the one
  running marked). A question is `m.ask(Confirm::new(q, |m| …))` with
  `detail`, `on_no`/`no_text`, `on_bang`, `more` keys and `again`.
- **Text.** `Editor` (text, cursor, selection, undo; `key(&Press)` runs
  Go's editing keys, chips whole) and `InputBox` (the bordered box with
  labels, wrapped text, cursor, `at`/`near` for clicks). `m.input` is
  the Agents box's Editor; set `x.agents_box = true` and draw it with a
  `x.list_dock` hook, and typing in the list goes into it (the list's
  own j k g G h l q are text then, as in Go); enter runs a `#command`
  (`x.command(name, about, fn(&mut Model, &str) -> Out)`) or hands the
  text to `x.submit` hooks.
- **Rows and cards on existing screens.** `x.card_cells` (one more cell
  in the Agents dock card's footer, `fn(&Model, &Agent) -> Option<Line>`),
  `x.top_bar` (the header's right, rows 0–3: a `TopBar` of fns, the
  lines given each row's room, the gauges while the layout is the
  default, whether usage shows, what had no room, the orphans count;
  `Model::head_rows(w)` draws the header's own rows from `&Model`, for
  /statusline's preview), `x.list_dock` and
  `x.session_dock` (rows under the list or the conversation; the body
  gives them up: the Agents box, a Session's message box and cards),
  `x.session_body` (the open Session's body in place of the
  conversation, `w` wide and `rows` tall: its other views, and the
  conversation with its map; `SessionView::side` narrows the
  conversation for what's beside it), `x.session_head` (over the
  Session's five header rows once drawn: its tabs and the rule under
  them),
  `x.list_foot` (rows at the list's own foot, each with a key for the
  pointer and clicks; the first that has any is drawn: Getting started
  while the list keeps 8 rows, else the feed's dock), `x.start_tag` (the
  header's second row, what new sessions start on),
  `x.overlays` (drawn over the finished frame, under sheets and
  questions: the quick ask, the command bar), `x.on_fleet` (after each
  reading of the list), `x.mouse`, `x.paste`.
- **The cards and the session rush runs.** `session_cards` reads and
  acts on a hosted session through a `Host` of fns; the binary links
  `session_core::cards_host::host()` once at start (`register`), tests
  set their own on `Cards::host`. Its `info` is built from `&Model`
  alone (what x and k would stop included: `jobkeys::stops`), so the
  pickers it uses (`picked_job`, `picked_shell`, `picked_sub`,
  `views::view_name`, `subview::watching`) take `&Model`. Answers, a
  question's answers (`Op::Answer`), a permission mode
  (`Op::Permission`), a message, a decisions card set aside, #slim's
  without and a control request (`Op::Ask`, its `Said::Reply` handed to
  whoever asked by id) go to the host. A stop with why is one job: the
  work `session_core::later` is handed inside `in_order` is kept and run
  in order on one thread (tea.Sequence), so the message never overtakes
  the stop. Rewinds, compactions, forks and hand-offs are `Hosts` calls
  that wait off the UI thread (`carry.rs`): a rewind or compaction dials
  its own client and waits for the host to hang up, then the link is let
  go and dialled again, its message put back in the box. The host's
  count of the context (`Said::Context`) is kept on the session's
  `Conn`, with what it never used worked out once per count, not per
  frame. Renaming from enter's
  first answer is the list's `list_extras::rename::start_rename` (ctrl+r,
  #rename, and enter once you chose it renames). #compact's model list
  has Ollama's decision models to prune with (`Hosts::decision_models`,
  rush-ollama's in the binary) and what each summariser can't use
  (`Summarizer::summary_exclusions`). A rewind's message put back in a
  session beside the list opens it, as Go's paneFocus gives its box the
  keys.
  A decisions card that comes while you're typing (text in the box, a
  key within `hold::HOLD_MS`, 3 s) is held off the box
  (`session_cards::hold`, beyond Go): `decisions_card` skips it and the
  box's bottom edge counts what waits. It shows once the box is empty
  and 3 s pass without a key; with text left it waits for alt+j (open,
  text kept, hidden with the box) or alt+shift+j (the box's
  `Editor` set aside whole and put back once the card is answered or
  set aside). The list's needs-you marks don't read the hold.
  Enter on a decisions card's pick sends (beyond Go, which asked "Send
  these answers?" first): with several decisions it picks and moves on,
  and the pick that leaves none unanswered sends them all together
  (`answer_question` → `send_answers`, the combined `decision_answer`
  text). ⇧enter (`session.decide.edit`; alt+enter too, where the terminal
  can't tell it from enter, as ctrl+enter, the kitty keyboard in
  rush-draw) puts the answers in the box instead (`Act::Edit`, after any
  text there, a blank line between). Text left in the hidden box is
  neither sent over nor taken for an answer: a pick sends the pick, and
  the text is there once the card goes. The review
  page stays for ← and a digit to reach. The hint names the keys from the
  keymap (`Conn::q_edit_key`).
  A decisions card stays on a session rush doesn't run now when its
  answers would wake or resume it (`HostInfo::wakes`: asleep, as Go, or
  stopped with no host running, beyond Go, whose card vanished there and
  whose d said "can't take answers here"); `session_cards::card_info` is
  what its card, keys and clicks read. Its answers are `Act::Answer`:
  shown as sending, sent over the link, or waking or resuming it as a
  typed message does (`keys::send_offline_as`); answers that don't go
  bring the card back on its send page with them kept
  (`question::answer_failed`) rather than leaving a block that reads as
  answered. Set aside with no host, it's noted beside its info
  (`Hosts::dismiss_asleep`). The block the card is up for is the turn
  whose block reads as the card's (`question::owner_turn`, beyond Go,
  which took the last turn: a turn that woke on its own after the block
  left it drawn in full above its card, and d opened a fresh card), back
  no further than the last turn you began; a view reading from the start
  pins nothing until it has that turn, and the pin follows its turn when
  the view's turns are numbered afresh (`take_whole`).
  A decisions card's keys (beyond Go): each option's keycap is its
  letter, and the letter picks it (digits still do); p takes the
  agent's picks, offered only while a decision you haven't answered has
  one: with all answered it sends, else it fills those and moves to the
  first still open rather than sending part. s sets the card aside.
  In a session the card has no message box under it (beyond Go, whose
  card waited for ↑ above the box: two ways to answer read as one too
  many): it takes the keys as it comes (`up_only` leaves it out) and
  keeps them whenever no conversation row is picked; ↓ off its last row
  does nothing. Esc lets go of it (`Conn::q_let_go`; it did nothing at
  first, while the box said "esc returns here"): the box is drawn again
  and has the keys, for a message as ever, the card stays, no longer
  taking every key back, and ↑ from the empty box (or a click) is back
  on it. From the card, `{` and `}` go back to the list as they do
  from the box (the card took them: there was no way out to the list
  but answering), and so does esc twice, the let-go card's hint saying
  so. Something else (enter on its row, or any
  character not an option's letter: `question::own_typed`) brings the
  box up as the answer's own (yellow edge, ✎, "something else · enter
  gives your answer", `dock::message_box`), and esc or ↑ from it empty
  goes back to the choices, the draft kept. On a Wall tile esc closes
  the card with the tile still asking. A card set aside marks its block's Open
  (`render::decisions_gone`): the block says "set aside · d opens the
  card", and the column beside and the Orchestrator board no longer list it. The
  mark is the view's, as the sent mark is: a session opened afresh reads
  the block as open again until a message of yours comes after it.
  A card takes every decision (Go stopped at nine while the block's row
  said how many there were). A turn that asks the same block again keeps
  the host's card id (`server.rs` turn end), so what you'd answered on
  it stays.
- **Decisions blocks** (`rush_convo::decisions::decisions_in`; Go's
  host/decisions.go DecisionsIn, with its misreadings fixed). The block
  is the run of numbered items under the last "Decisions" heading
  (`Decisions:`, `Decisions (my picks: 1a):`, `## Decisions`,
  `**Decisions**`), else the last run with lettered options; a numbered
  list after it ("Next steps: 1. 2.") is left as text after it, not
  taken for the block. Options start only at a real `(a)`, `(A)`, `a)`
  or `A)`, not inside a word (`test(s)`) or inline code (`f(x)`); a
  letter before the first (a) (`(i)`) is the topic's, one out of
  sequence inside an option its text. Option lines may sit at any indent
  under their item, after a `- ` or `* ` bullet; a line naming an option
  the item already offered says more of it (its detail), or names the
  fence under it, which is that option's preview; fences close only on a
  run of the same mark at least as long. Numbered lines indented past the
  items are the item's own text, and lazy `1. 1. 1.` numbering is
  numbered as it comes. An item with no topic is "Decision n". Picks
  come from the heading and the first picks line after the block ("My
  picks: 1a", "My pick:", "I'd go with 1a", "Recommend: 2b"), which is
  left out of what's after wherever it is, else from the line just
  above; the whole text isn't searched. An answer counts as answering a
  block when any of its lines starts "1a"/"2:", not only its first.
- **Moving agents** (`session_core::rushmove`, `session_core::moveto`;
  rushmode.go moveToRush, picker.go). /rush, #rush and a message to a
  past session move it to rush mode through `Hosts::adopt` (the new
  session back; one mid-turn waits for its turn to end, in the rush that
  leads; the old row put away, its queue and name carried). ctrl+l picks
  where new sessions start (`list_extras::prompt::StartPick`), or with a
  # command typed where the agent moves; #cd moves it by name. A rush
  session is told mid-turn, then `Hosts::cd` has its host list it there
  and name it afresh. What's on disk for the pickers is read off the UI
  thread as they open and as what's typed changes. Their text opens on
  the folder you're in, to edit (`Picker::path`, past Go): ↑↓ put the
  row chosen in it while the rows stay as last typed, tab completes as
  a shell does (a chosen row whole with a /, else what the rows under
  it share), and enter takes the text when it's been edited past the
  row. The send bar's folder fits the room the own worktree chip and
  the model leave it, its middle then its start going first. Files
  dropped onto the terminal go to the side the pointer was last over
  (`split::drop_paste`, past Go): a drag from another window leaves the
  terminal unfocused, so the pointer crossing hadn't moved the keys.
- **A session's / commands and picker** (`session_core::rushcmd`,
  `session_core::slash`; sessionviews.go). A / command sent from the box
  goes through `rushcmd::run`: claudescreen's head (aliases, what's left
  out, claude:), rush's own, then Claude Code's screens; Pass sends it
  on. The picker over the box (`slash::slash_lines`, drawn before the
  task row) offers # commands, @ mentions, a command's values, else the
  / commands; its keys run before the box's (`slash::key`). The commands
  on disk are read off the UI thread at most every 30 seconds while a
  /word is typed (`Conn::local`, `local_at`). /model and /effort keep
  what was picked on the `Conn` (`picked`), put back when the host
  refuses it. The session's own commands come whole on
  `Session::command_list`.
- **Which step shows opened** (`render::draw`, `step_open`,
  `worth_opening`). Rust-only: Go opened the newest step whatever it was,
  so each read drew its file's lines as it went by. The newest step shows
  opened only when that's of use: one that failed or whose tests failed,
  an edit or a write (its diff), a picture, one still running, a question
  or any tool that isn't a look at the disk or the web. A read, a search,
  a listing, a fetch, a web search and a shell command that came back fine
  stay one row, as the steps above them are; enter opens it. A step you
  opened or closed stays as you left it, and verbose opens them all.
- **The row at the foot of a running turn** (`render::draw::live_line`).
  Rust-only words: Go picked one of a dozen phrases for each state by the
  time it began ("warming up", "switching it off and on again",
  "squinting at the output"), which said nothing of the state and read as
  a state of their own. Each state has one fixed phrase: `starting` (the
  turn has produced nothing yet), `thinking`, `writing`, `reading the
  results` (a step came back and the model has the floor), `working`
  (anything else), and `compacting the context`. After it, as before: how
  long, the turn's time, tokens streamed, tokens in and a cold cache, and
  under it the retry or stall line. Two things it says that Go's didn't:
  a turn that has produced nothing while something an earlier turn
  started still runs (a step still running there, else a task of the
  session's, one holding its turn before one in the background) leads
  with `waiting on <command> · <how long it has run>` and adds `your
  message has waited <time>` (`this turn has waited` when no message of
  yours started it), and is never called stalled (a task in the
  background needn't hold the agent, so the turn is said to wait on one
  only after 30 seconds of nothing, `HELD_AFTER`; until then it's named
  as beside a turn at work); and a turn at work
  beside a task of the session's that runs on (a command sent to the
  background, a monitor, a job) ends its facts with `<command> still
  running <time>`, `and N more` when there are others. A command is named
  by its first words, past a cd, cut to fit (`command_words`).
- **Pausing and killing a chain's command** (`session_core::jobkeys`,
  shells.go). k and p act on the command of a running Bash call's chain
  that runs now (`Session::running_part`): its processes are matched
  again by pid and start (the conversation keeps the start to the
  millisecond) and ended or signalled off the UI thread. What's paused
  lives in `projects_machine::shells`'s one map; the conversation marks
  it (`Options::paused`) and rush lets them all go on as it quits.
  In the conversation (`render::draw::chain`), a chain that runs is a
  list of its steps under the step's row (`chain_list`; Rust-only, Go drew
  the command's whole text): a row for each command with how it stands
  (`Session::part_marks`, partMarks: ✓ and how long it took, the spinner,
  how long it has run and the process busy under it, ⏸ paused, ✗ where it
  failed, ○ not started), the last two lines printed under the one
  running, then one row of keys, `▸ enter opens it · x stops the chain`
  (with "↑ pick this step, then" until it's picked). A heredoc's lines
  fold into the command's name (`python3 (59-line script)`), a pipeline is
  named by the command it starts with, and a name is cut to the width. k
  and p are in the hints at the foot of the screen. A chain of more than
  seven lists the six round the one running, with `⋯ 2 before` and
  `⋯ 4 to go`; a script that isn't a plain chain (a loop, an if) of more
  than six lines isn't drawn until enter opens it, as at 80×30 it left
  five rows for the conversation. A task is named by the description of
  the call that started it (`Session::job_description`) before the name
  its harness gave it, which can be the whole command. The step's row leaves
  out the place while the list shows. Enter opens the call as written, as
  a finished one is drawn and as Go drew a running one: the row says its
  place (`2/3 cargo test`, runningPart), each command has its time beside
  it, and under the commands a row of all the keys: k skips the command
  running now, x stops the whole chain, p pauses (new in the Rust port,
  Go showed them only in the hint row). A loop, an if and a script file
  keep that drawing while they run. Code's check line says the place too,
  Chat's bubble foot names it; Code shows the keys.
  A process that fits two commands of the chain equally (step 3's
  `| grep -n "a b"` beside step 2's `grep -n`) went to the earlier one
  (partOf's rule), so the chain said step 2 ran, from when step 3's
  pipeline started, while step 3's tests did. Rust-only: such a process is
  the later command's when another process seen in the same look can only
  be that command's (`Chain::watch`, `part_ties`).
  A pipeline is one command of the chain (one place, one time; k and p
  act on all its stages together) but drawn split by pipe
  (`shell::pipeline_stages`): the stage doing the work on the command's
  line, the filters under it behind a faint `│`, in the opened call and in
  a shell box's command list. The row's "2/3" names the first stage only.
  How a call's shell is found (`chainrun::runs_call`): Claude Code runs
  each Bash call as `zsh -c "source <snapshot> … && eval '<command>' <
  /dev/null && pwd -P >| <cwd file>"`, a quote in the command written
  `'"'"'`; the eval's word is unquoted (`eval_arg`) and compared whole. A
  call rush's gate ran as a script is found by its `rush-script
  …/<call id>.sh`; one another hook rewrote goes to the eval shell that
  started soonest after it. Shells are looked for right under the agent's
  process and under a sandbox there (bwrap, Codex's), for any harness.
  What a line runs (`render::shell::run_text`) is past do/then/if/while/!
  and brackets, its `\` lines joined and comment gone; a comment, a loop's
  head, done or fi runs nothing, and has no place ("2/3" counts only those
  that run) and no time. A comment's quote opens nothing. A loop or an if
  is laid out as written, each line given its command's time by what it
  runs. A call that runs one script file (bash build.sh, ./build.sh,
  source env.sh) has its commands read off the processes right under the
  script's (through its own subshells): the row says "now cargo test",
  the opened call lists the latest six with their times, and k kills the
  one running now ("then": "script"). A chain or script seen running is
  drawn opened in Normal wherever it is in the turn (another call beside
  it, or sent to the background with steps after it), not only as the
  newest step. k, p, x and b act on any harness's shell call
  (`Kind::Shell`), and on one returned whose command runs on.
- **A running command's output, live** (`convo::model::liveout`,
  `render::draw::liveout`, `session_core::livestep`; new in the Rust
  port). The agent sees a command's output only when it ends; rush shows
  it as it comes, under the running shell step: its last 8 lines, dim,
  colours dropped, `▸ N more lines` above them (enter on it opens up to
  400, `▾ fewer lines` folds them), and the real result in their place
  once the step ends. One generic model, filled however the harness
  allows: `Event::CallOutput` (a call's output so far, or what follows)
  kept on the session per running step, the last 256 KiB
  (`LIVE_KEPT`), dropped as the step ends; Codex sends
  `item/commandExecution/outputDelta`, an ACP agent its running execute
  call's text content (not Kimi's, whose content is the input). For a
  harness that streams nothing, rush looks itself: Claude Code sends a
  foreground Bash call's stdout and stderr to a file it reads at the end
  (`…/tasks/<id>.output`), so the call's shell's fd 1, asked of the
  kernel (`rush_sys::proc::fd_file`, proc_pidfdinfo
  PROC_PIDFDVNODEPATHINFO), is a regular file read on from where the last
  look left off (`livestep::read_out`, every LIVE_EVERY with the "now ·"
  line). A pipe, a terminal or /dev/null is never read: taking from a
  pipe would take the output from the agent. No wrapper around the
  command is needed, so the agent sees exactly what it would have.
- **Scripts** (`session_core::scripts`, scripts.go). A session's
  latest calls run as scripts are read off the UI thread every 300 ms
  while they run; each read's view goes to the open conversation's
  `Options::scripts`, worked out again only when a read or the call's
  state changes. A click on a line's number sets or takes away a
  breakpoint (the file written off the UI thread); p on a held one lets
  it go on.
- **The preview's live mirror** (`list_extras::live`, live.go). For an
  agent outside rush mode whose service runs it with a process, the
  Session beside the list attaches to its own screen
  (`Joiner::mirror`) and draws it from a terminal in memory
  (`list_extras::vt`, the visible screen only) under Go's strip
  (screen, summary; v swaps them). One mirror, for the agent the pane
  drew this frame, sized to it; let go as the pane closes or moves on,
  while `cmdbar::attach::attached` says a session's own screen has the
  terminal, and by attach itself (`Attached::close_live`). Attaching,
  asking whether the service runs (at most once a second) and closing
  are off the UI thread; the screen is read on a thread of its own that
  pokes the UI on a lane of one, so an idle session costs nothing.
  Typing into it (Go's embed.go): tab, → or a click on it gives it the
  keys, each sent as the bytes a terminal sends (a paste bracketed) by a
  thread of the mirror's own, in order; ctrl+] or a click on Agents takes
  them back. With the summary picked (v) the strip stays over it.
- **What rush says** (`frame/messages.rs`, Go's messages.go). An
  answer to a key is `m.flash(s)`, a refusal `m.flash_err(s)` (plain
  too, the way forward in its words), both on the line under the box
  for six seconds; `m.fail(s)` is for what broke: red, until the next
  key. What rush did on its own is `m.news(s, ref)`: never that line,
  but a count in the header, rows under the feed at the foot of the
  list, and `m.side_news` for the column beside the conversation, each
  a click to `ref` (`projects:<folder>` opens Projects there), until
  seen; `m.noted(s)` only logs it. Everything said is kept, the last
  50, and `#log` opens it newest first.
- **What the list reads besides the fleet** (`screens/list_extras`).
  With a loop running, after a fleet reading and off the UI thread: git
  about the projects it shows, every 15 s (`landing.rs`: what's left
  before a worktree's work lands, the To land section, alt+p); and
  turns.json, then one finished turn at a time read by the cheap model
  (`session_core/turnwants.rs`: what a turn wants of you puts it under
  Needs you, and ends its session's last answer with a Needs-you
  section).
- **A card left open on a working agent.** News or a check-in can wake
  an agent whose turn ended with decisions: that isn't your answer, so
  the host keeps the card. The fleet reads it as blocked with
  `Agent::at_work` set (Go read only a finished turn's card, leaving it
  in Working): Needs you, `ctrl+n`, the tally and notifications all
  follow from blocked; the row keeps its spinner and running time, says
  what it's doing after what it asks, and can still go stuck. A stuck
  queue or a limit asking says so instead.
  A model drawn once is handed both through `m.kept`.
- **State.** A group keeps its own state as a type of its own:
  `m.kept::<MyState>()` (made on first use) — no field on Model.
- **Work off the UI thread.** `m.later(work, apply)` runs `work` on a
  thread of its own and `apply(&mut Model, result) -> Out` back on the
  UI thread (Go's `later`/`sheetDo`); with no loop (tests, `--render`)
  both run at once, so tests never sleep. A worker of your own takes
  `m.sender()`, gives itself a lane (`tx.lane(1)`) and sends
  `Note::Apply(Box::new(|m| …))`; never send from the UI thread. Work
  from the background draws at most every 250 ms (`framehold.rs`),
  counted from the last frame background work drew, so a key's frame
  doesn't hold back what the key asked for; keys and the mouse draw at
  once. When what a key asked for lands (a placeholder such as "reading
  the conversation…" filled), call `m.answered()` and it's drawn at
  once. Show what's known at once and fill in the rest as it lands
  (Projects shows git's word on the worktrees before their sizes). Ask for a wake-up with
  `m.ask_wake(instant)` or a Place's/Sheet's `wake_at`, only while
  something on screen moves.
- **Keys and the command bar** (`screens/cmdbar`). Its `x.keys` hooks
  run first, in Go's order: every key goes through the keymap in force
  (`keybind::remap`: rush-keymap's Map, keybindings.json read off the UI
  thread once a loop runs; a moved key is pressed again as the default it
  stands for, a chord waits two seconds, a bound # command runs), then
  the keys guide (F1 anywhere, ? in the list) and the bar (ctrl+k, cmd+k,
  ctrl+f). Other screens read the map with `keybind::key_map(m)` and
  `bound_key(m, id)`; Settings, Keys takes the action the guide's enter
  picked from `m.kept::<keyhelp::ShowKey>()`. The bar searches
  transcripts after a 200 ms pause on threads of its own, in batches on
  a lane of one; with no loop it searches only on ctrl+j, as one Go
  frame never reaches the pause. Each list reading indexes the
  conversations in the background (`config::dir()/search`).

- **Settings.** `screens/settings` (the crate `rush-ui-settings`, re-exported there; its full-UI tests are in rush-ui's `settings_tests/`) is both settings places: Harnesses
  (Providers, Harnesses, Config) and Settings (General, Usage, Keys,
  Plugins, Updates, Remote), one dialog between them as in Go, its tabs drawn
  through `Place::pages_line`; its `register` makes the bundled plugins
  known (`rush_bundled::register`, Go's init). Pages read and write rush's config through
  a rush-state `Store` kept in the group's state (`settings::use_store`
  puts one in place, for tests), saved after each change; what's slow
  (models, definitions, an agent's settings file, plugins, versions,
  serve's devices) is read through `m.later` as a page opens or keys
  come, never while drawing. What other modules own reaches Settings
  through a `provide(…)` each, called once from their `register`:
  `settings::acct::provide(Accounts)` (account rows, who's signed in,
  limits' problems, switching, adding, reading limits),
  `settings::plugins::provide(Broker)` (the plugins running, changing
  one's setting) and `settings::statusline::provide(Header)` (the top
  bar's and agent header's segments, as bars.go draws them; the bars
  group's). Until then each has a stand-in (kept logins with no
  readings; nothing running). The sheets that change a session's
  settings open from code: `sheets::open_permissions`, `open_hooks`,
  `open_skills`, `statusline::open_status_line`; `#network` and
  `#statusline` are registered commands; `sheets::start_view` is the
  first-run layout question.
  Keys differ from Go's on purpose (rush-only): a value changes only by
  a pick, a typed value or space. `form::form_key` opens a row's choices
  in a `frame::picker::Picker` on enter or → (a typed row with choices
  takes a value typed there; one without asks in the input line), space
  switches a row of two values or on/off (and steps a row with a
  preview), and ← and h are never a row's: an open provider, harness or
  plugin backs out on them as on esc, Config moves a column left, a flat
  form does nothing. Go's ← stepped the value back, except on an open
  provider. The key lines say these (`form::change_keys`), and keymap's
  `page.in`, `page.back`, `page.switch` describe them in the guide.
  A harness's own settings go through rush-core's `HarnessSettings`
  (rush-only): `own_settings(profile, env)` says each setting's key,
  label, kind (`OwnKind`: choice, open choice, on/off, text, number,
  tokens, a variable, a new variable, a plugin), value, where it comes
  from (`ValueFrom`: env, the file's env block, the file, a state file,
  default) and its choices; `check_setting` refuses a value before it's
  written; `set_own_settings` writes edits by key. `settings::ownsettings`
  draws whatever a harness offers as sections of its Harnesses page
  (`Setting::source` after the value) and writes off the UI, reading
  back before the row shows it; a harness with none shows nothing.
  Claude Code's (`rush_claude::ownsettings` over `usersettings`) is
  settings.json, its env block and enabledPlugins, written to every
  distinct settings.json the accounts read (a home's link and its target
  are one), the rest of each file and its links kept, mode 0600.
  Codex's (`rush_codex::settings`) is config.toml's model, reasoning
  effort, approvals and sandbox, each key's line rewritten alone and the
  result read as TOML before it's written. files.rs's generic
  settings-file section is left for an agent that offers only a
  SettingsPage.

- **Models › Providers says who is signed in first** (`standing.rs`, one
  top section for every provider paid by a subscription; Rust-only). An
  `account` line: signed in or not, as whom, on which machine (rush may
  be open over ssh); for the logins agent how many accounts, which one
  new sessions run on, and which need signing in again. Then how its
  requests go, from health.json (`health::standing`): a login rush keeps
  answers for itself; a record under any other name (a folder's, a
  forgotten login's) counts only until something else of that harness has
  answered, as nothing clears it once its sessions run on a saved login.
  A "signed out" failure of an agent signed in again is said as over,
  with what it was; one that gave no reason (`failure::UNSAID`) isn't
  said at all then. The last answer is rewritten once it is an hour old
  (`ANSWERED_EVERY`), so "last answer" is right to the hour. An agent
  that signs in by itself has Sign in first when signed out, else Check
  again and Switch account; it is asked again each time its page opens.
  Its `AccountSummaryReader` and `QuotaSource` are all a new one needs.
  An answer that moves a provider up or down the list keeps the same one
  picked (`providers::keeping_picked`).
- **Plugins on screen** (`screens/plugin_ui`). Everything plugins add
  goes through `rush_plugind::hooks::Client`, kept in `m.plugins()`
  (`Plugins`) with a `Disk` for what's read and changed on disk
  (approvals, bundled plugins, offers, onboarding, the layout); nothing
  touches the broker or the disk until the binary calls
  `plugin_ui::start(m, Client::new())`, so a test or `--render` model
  never does, and tests swap in a fake Disk. A sheet that hands work off
  the UI thread uses `plugin_ui::sheet_do(m, work, done)` and, right
  after, `settled(self, m, done)`: done runs with the sheet itself,
  whether it's back in the model (a loop) or still running its key (no
  loop). `#plugin.command` goes through `x.hash` (frame/ext.rs), the
  frame's one addition for this group. The file editor
  (`plugin_ui::doc::DocEditor`) is a component for the memory and
  settings screens to embed. The views panel (`plugin_ui::views`) sits
  between the conversation's text and the map (`beside::views_beside`,
  `beside::paste`, called from session_core's conversation and side
  column), and has the pointer first (`beside::mouse`, pushed before the
  Session's own mouse hooks). Nothing reads view files on the UI thread:
  `read::follow` keeps one thread waiting (kqueue) on each drawn
  session's views folder (a grid's tiles each their own, kept while the
  session is drawn and let go a frame after it isn't; one handed from
  tile to tile restarted every frame), reading only when it changes, and the list's summaries
  are read after each fleet reading, only for folders whose time
  changed; host calls a click makes (drop, bring back, change a row)
  go through `Model::later`. rush's rows over the view
  (`ViewsState::live`) are the session's shells, monitors and tasks
  (`subs::panel_subs`; the subagents wait on runs being read), and
  `quiet` (`quiet_why`) is worked out only when the view or the turns
  change; folded
  beside the column, the views are its last part (`side_views`).
  **Stale views** (Rust-only; Go greyed by turns alone, and one long turn
  never ended, so a view from 3 h ago still read live). Why it wasn't
  greyed: `view_quiet` skips a view made in the turn still under way, and
  the host's put-away needs four ended turns. Now the clock counts too,
  in `rush_host::views`: untouched `STALE_MS` = 10 min (a build or
  benchmark between two updates is rarely longer; a longer wait is what
  the agent should say) the panel greys it, its foot reading "made by the
  agent · not updated · 3h" with the "not updated" part in the warning
  tone, and its busy marks (◐ ◉) drawn as quiet dots, so it doesn't
  pretend to be live; untouched `AWAY_MS` = 45 min the host puts it away
  among the past views, whether the session works or not, pinned ones
  aside. The host looks every minute (`VIEWS_EVERY`)
  only once a session works and while it keeps agent views, off the
  UI thread (`Host::sweep_views`, `views::sweep`). The first time a view
  is stale while the session works, the agent is told through rush's
  notice inbox (the hook output rush's other notices use, so only
  harnesses with an inbox), once per view per untouched period (keyed by
  the view's last update), never while idle or with views off.
  **Firmer at each turn's end** (2 Nov 2026, after "far too often the gen
  ui is not updated or no longer relevant"; 12 of 51 views were set once
  and never again): every limit and the rule live in
  `rush_host::viewstale`, plain functions tested by a table
  (`at_turn_end`, `by_clock`). When a turn ends the host
  (`views_at_turn_end`, off its thread) greys each agent view whose rows
  are all done ("all done": every row or item with a state good or
  ticked, bars full, none busy, failing or waiting; a view of plain facts
  isn't finished), one the whole turn left alone ("not updated for a
  turn"), and one the turn changed under it ("out of date": a `git push`,
  merge, rebase, commit or `gh pr merge` the host saw in the turn's shell
  calls, `change_of`, after the view's last set, and the view is of
  branches, PRs or CI or names what the command named). The reason is
  written into the view's file (`View::greyed`, its time left as the
  agent set it), which the panel's foot shows. A view still grey and
  untouched `AWAY_TURNS` = 2 turns later is put away (3 untouched turns,
  as before, counted from the grey). The clock greys the same way
  ("not updated"). Each grey and put-away is a `view-greyed` or
  `view-put-away` event (with what looked: "turn end" or "the clock") for
  `rush why`. The message that starts the agent's next turn ends with one
  line naming the grey views after a blank line, the same words but the
  names: `rush: stale views: prs, tests. Set each again with what's
  current, or clear it.` (about 20 tokens). It says it is rush's in plain
  words and never wears a harness's own tags (`<system-reminder>` is
  Claude Code's: an agent rightly distrusts a look-alike in a user's
  message). Never in the system prompt, which stays the same for the
  cache; the conversation leaves it out of your message
  (`transcript::STALE_VIEWS_LEAD`, only as the message's last
  paragraph). An agent that takes rush's notices at its tool calls
  (`Info.inbox`: Claude Code) gets the line there instead, once, headed
  as rush's word (`inbox::NOTICE_NOTE`), and your message goes as you
  wrote it: agents took the line at its end for yours (Rust-only). The agent's set clears the grey. **Views off** (Settings, Agent views;
  config `viewsOff`, on by default): the panel and list lines hide, the
  prompt part and the `view` MCP tool aren't given to agents started
  afterwards, a call is refused and no sweep or notice runs. The agent's
  instructions were trimmed: the system prompt part 1235 to 560
  characters, the tool's description and schema about 3.4k to 1.9k.
  **What the history showed** (2 Nov 2026: 934 Claude Code and Codex
  sessions that had the tool, read-only, by a throwaway script): 33 set
  a view, 257 sets in all (7.8 a session, at most 71; 1.5 views a
  session, at most 9). Kinds used: list 105, table 88, compare 44,
  checklist 41, steps 38, bars 30, callout 24, kv 18, board 7, stats 2,
  log 1; never chart, heatmap, timeline, tree, hero, code, text,
  progress. Agents get the shape right: no unknown fields or tones, and
  one failed call in all (`"trend": "up"`). What they miss: 29 of 33
  never ran `rush view guide` (1 before its first view), so the tool's
  description is the guide; 46 of 109 turns that set a view said 60% or
  more of its words in the reply too, and 6 of the 7 status asks that
  used the panel also put a table in the chat; 20% of row texts are over
  30 and 20% of metas over 20; 73 of 112 tables (median 53 columns
  wide) had a cell cut at 46 columns, 12 of them to under half; 12 of 51
  views were set once and never again. The user's words: "far too often
  the gen ui is not updated or no longer relevant", "prose duplicated on
  sidebar and in main view, hard to know where to look". So: the prompt
  part (908 characters with the stale and actions words, ~225 tokens) and the tool's description say the
  chat-or-view rule and the room (row text under 30, meta under 20,
  tables of 2 or 3 short columns); a view is read forgivingly
  (`viewparse::parse_view`: numbers as strings, words as numbers, one
  item for a list, tone and kind words like "success" or "stat", a
  string of JSON; what can't be meant, like a trend of "up", is left out
  and the agent told in the tool's answer), and what is still wrong
  names its field (`view.blocks[2].items[0].value`) with the smallest
  right block of that kind; a table's word cell too wide for its column
  wraps to a second line before it is cut; `rush view example` has
  branches, before-after and test-run.
  **Worked, not just read** (Rust-only, after "it's always a bit
  crammed… You can't scroll, you can't click"). The wheel scrolls the
  panel, and its bottom edge says "↑ n · ↓ n more" (the panel's own
  marker, Go's). Set again by the agent, a view keeps where you scrolled
  it; one that shrank keeps as much as it has, its end at the bottom.
  → from the box with nothing typed gives the panel the keys where it
  stands in place of the column (`beside::focus`, `ViewsState::take_focus`,
  as the column takes them): ↑↓ move a cursor over what a click does (a
  row, a heading, a row of buttons), drawn on the selection's ground as
  a picked row is; pgup and pgdn scroll a page; enter, space or → do what
  a click does (open a row: its detail and buttons; press a button);
  on a row of buttons ← → pick one, lit as under the pointer; ← or esc
  give the keys back, and any other key goes back to the box
  (`ViewsState::key`, `beside::focus_key`). The tool's description and
  `rush view guide` ask for each row's next step as an action (a branch:
  land it; a failing test: show the log), and the branches, test-run and
  before-after examples have them. A table narrower than it needs
  (its columns' widest cells and two spaces between) gives up its last
  column, then the next, down to two, before a cell is cut or wrapped;
  the header ends in a quiet "+n" where there's room, and a row opened
  shows every column's cell. The panel's goldens (`testdata/*.txt`,
  `testdata/wide/views.*`) are Rust's since; a test that differs prints
  the whole drawing to copy in.
  Its sheets, the editor, the panel and
  the artifacts view are checked against Go row by row, words and
  colours, at the widths 80, 120 and 200 column screens give them
  (`testdata/wide`), and the editor's JSON problems against jsontext's.
  A link's text is clickable in the terminal through rush-draw's OSC 8
  (see Links).
- **Provider usage and conversation density** (Rust-only). The top bar's
  Every account segment groups readings by provider, active account
  first and bold, using each account's first window or its cash balance.
  Single-plan providers such as Kimi supply their own row. GLM in several
  harnesses contributes the newest reading for its shared plan. Names
  give way to glyphs, then a count of further providers, as space runs
  out. The conversation title and speaker omit a handle that just repeats
  the title. Overview still has it. Tabs lose counts before whole tabs
  slide out of view, keeping the active tab and its underline together.
  Chat omits the second timestamp when both bubbles share a minute.
- **The bars** (`screens/bars`, bars.go, bars_quiet.go, usagebar.go,
  header_context.go). The top bar is the frame's `top_bar`: its lines
  down the header's right a row each (`top::top_rights`; the plan alone
  on a line takes the spare rows for each provider's queue of
  accounts), or the gauges while it's the default. The agent header
  goes over the Session's rows one and two through `session_head`,
  registered after session_core's: it draws the name's row again from
  `session::header` (the name cut to leave the low note room), then the
  bar's two lines, what the agent runs as and how it's reached, and
  keeps where the context and the permission mode landed; a click on
  the mode is `session_cards::permissions::permission_command`. Not in
  Go: `bar_line` keeps where each segment it drew landed (`Ctx::at`), and
  the model, effort, account and billing segments take clicks too
  (`agent::HeadAct`: /model's and /effort's lists, the switch sheet on
  its Account row), lit under the pointer (`style::light_cells`); a click
  on the agent label opens the switch sheet on the part clicked
  (harness, account, model). The same for the boxes' edges:
  `InputBox::edge_at` says where an edge's labels landed, cut or
  dropped for room, `EdgeAt::place` puts a label's parts there and
  `InputBox::lit` lights the one under the pointer. The Prompt's folder
  opens ctrl+l's picker, its chip's name, model and effort the Start
  sheet on that row (the other setups are picked, as in Go); a
  Session's box takes clicks on its permission mode (as #perm) and its
  send mode (as ctrl+t). The
  layout is the one being built in /statusline while its tab shows,
  else bars.json, read off the UI thread with the first list reading;
  what a line left out is kept by `which*10+line` for /statusline.
  Account readings: logins' through the logins agent's `PlanReader`
  (`accounts::state::readings`), others' from quotas.json; `fetch.rs`
  reads both again every `usage::EVERY` with a loop running, on a
  wake-up of its own (`arm`, Rust-only: the list is read again only when
  something changes, so on an idle machine nothing was read, rows grew
  old, and a sign-in nothing used was never renewed,
  a read being what renews one), every saved login among them, the one
  in use too (after a switch it isn't ~/.claude's). Each account is a
  job of its own (`read_one`), shown as it lands, so a slow or dead
  login holds none of the others; no round starts before rush's config
  is loaded, which would leave the logins for the next one. A hosted
  session's window reads none by itself, but shows quotas.json's as every
  window does, the account in use under `rush_host::kind::quota_key` in
  memory and on disk alike; Providers opening there, r and Check again
  read them as anywhere: a reading another window took less than
  `usage::EVERY` ago is kept, and only the rush that leads renews a
  sign-in. The saved
  logins and their last readings come from disk as the window opens
  (`accounts::state::load_now`), not with the first reading of the
  list: with 6,000 transcripts and a fifth of a core, Models ›
  Providers shows its accounts within 0.1 s of opening, where
  waiting for the list took 6 to 10 s. Nothing else starts then: asking each
  agent who is signed in runs its program, and that and the limits' reads
  took the processor from the first frame, so they wait for Providers to
  open (`asked_for`) or for the list. What moves sessions between
  accounts waits for that first reading. A reading older than 15 minutes shows its age and
  the numbers whose window hasn't reset since ("7d 63% · read 6h ago"),
  after why the last try failed when it did (`acct::old_limits`). A Claude
  plan without a 5-hour limit (Anthropic's top plan, since Go): its
  5-hour window, absent, null or sent with no reset time, is read as
  none (`rush_claude::usage::Window::five_hour`, also on usage.json
  Go wrote, and on a session's live report), so the switching, the
  order and the meters go by the weekly alone; a place drawn for the
  5-hour meter (Settings' account table, the provider's rows, the
  Usage tab, the limit card) says `usage::NO_FIVE_HOUR`
  (`Quota::no_five_hour`), the menu bar too (`feed::windows` places
  Claude's windows by name). The top bar, `nearly_out` and
  `switch_point` read a window whose reset has passed as empty
  (`Quota::since`); Go showed it full until the next reading. Every
  usage colour turns at `usage::level`'s 60/85 (Go's meters used 50/80,
  60/85 or 70/90). The plan's name is the sign-in's
  subscriptionType. Not yet:
  the other logins' own refresh (fetchLoginUsage), a kept sign-in's of
  an agent reading any account's, a session's billing and its host's
  rush version (no Info for them), the name's @handle, headerGit, the
  hover on the label and its click to switch.
- **ctrl+n from a conversation** (`header.rs` `waiting_elsewhere`;
  `session_core/needsjump.rs`). Rust-only: it opens the agent that has
  waited on you longest, the open one not counted (Go's ctrl+n is the
  list's and only picks its row). The header with a conversation open is
  the list's, as tall as Go's: a one-row header with a yellow chip was
  tried and undone as noisy.
- **Who waits next, once you've answered** (`nextup.rs`; Rust-only).
  Answering a card, or setting it aside, puts a row under what you sent:
  "2 more waiting · ctrl+n tax rounding: "Merge to main"". It names the
  agent ctrl+n goes to and what it asks (`needs_you_of`); a click on the
  row goes there too. It leaves when you type, in another conversation,
  or when nobody waits.
- **← in a conversation goes back** (`session_core/keys.rs`), as Go's
  leavePane: it shuts what's open round the picked row, then lets go of
  the row, then goes to the list. Making it only shut, with esc the way
  back, was tried and undone: esc is the agent's.
- **"Sort rows by" orders rows** (`list.rs` `rebuild`, `picked`).
  Rust-only: a column picked (recent, cost, cpu, ram, tokens, work,
  time) orders the rows inside each section, biggest first, ahead of the
  section's own order; "name", the default, keeps each section's own.
  Go's sortLess ran only under a plugin's own sections, so the setting
  moved the ▾ and no row.
- **clanker's reactions** (`clanker.rs`). What `session_core::finish`
  keeps (`Finish.fx`) is drawn on him as Go's clkFX: drawing the header
  moves the reaction on a frame for every 70 ms gone and asks for a wake
  at the next, only while one runs and he's shown; his beat (a shimmer
  at second 8 of 15 working, 25 of 45 idle) rides the tick and never
  wakes rush itself. His mix uses `mul_add`, as Go's compiler fuses it on
  arm64, so every cell matches Go's (a hashed dump of every frame).
- **Gaps.** Colours are written as the dark ground's constants and
  moved onto the ground picked as rush-draw paints (`ground.rs`,
  photon's theme). For Theme "match terminal" rush-draw asks the
  terminal's colours (OSC 10, 11, then DA1) as it takes the terminal,
  before the input thread reads, waiting at most 50 ms for it to start
  answering (Rust-only: Go's bubbletea applies them whenever they come).
  Replies are kept in rush's cache by terminal (`term-colours.json`);
  one that hasn't answered in time starts on what it said last time, and
  the input thread takes its late replies in as colours (rush-draw
  `reader.rs` LateOsc), which are applied then. They're asked again as the window comes back
  into focus and, on macOS, as the system goes light or dark (the
  global preferences file watched with kqueue, as the system's own
  notice reaches only a main thread's run loop): the next frame writes
  the query and the input thread takes the answers as late replies
  (`rush_draw::ask_colours_again`, rush-ui `appearance.rs`). Mode 2031
  reports aren't used: crossterm reads `CSI ?` until `u` or `c`, so one
  would swallow the keys after it.
  Handing the terminal to `$EDITOR` (Go's `editorCmd`) waits on
  rush-draw pausing its input reader: every $EDITOR use goes through
  `session_core::memedit::edit_then(m, path, done)`, which runs the
  frame's `set_editor` runner once there is one (done after the key
  that asked, so the memory review counts "edited" then) and until then
  says where the file is. The UI stall watch times each
  message and frame after the fact (no watchdog thread, no stack).
- **Links of a kind rush knows.** `rush_convo::linkinfo` asks each
  link's kind off the UI; the TUI turns lookups on as it starts
  (`cmdbar::linkkinds::start`: `look_links(true)`, and `on_lookup`
  sending a frame on a lane of one, never waiting), tests and `--render`
  leave them off. The kinds are a pull request, an issue and (Rust-only)
  an Actions run (`LINK_GITHUB_RUN`, `gh run view`, badged `▶ failed`);
  `rush_gh::ghpr::github_link` also reads a commit's and a repository's
  address, with nothing to look up.
- **A GitHub link's popover** (Rust-only; Go opened a pull request's
  whole sheet from its link). A click on a GitHub link of any of those
  kinds (`cmdbar::linkkinds::open_known_link`), its right-click menu or
  o on its step (`linkmenu::open_link_menu`) opens `cmdbar/linkpop.rs`:
  a box 52 wide at most, hung under the cell clicked (`Model::click_at`,
  set while a press is handled; above it when there's no room below)
  or, from a key, in the middle. The sheet frame draws it
  (`Sheet::popover`, `sheet::popover_box`/`popover_at`): its title and
  state in the top edge (`#482 Fix the login redirect ─── open`, a run's
  `CI · title ─── failed`), no blank rows, nothing behind faded while it
  hangs by a click. Inside: one quiet facts line (repo · branch → base ·
  checks; a run's branch and failed job), its parts dropped from the end
  to fit; the links out first (`↗ Open on GitHub`, a PR's Checks and
  Files, a run's Failed job, an issue's Comments, a repo's Pull requests,
  Actions and Issues), flowing onto more rows as the width needs, then
  `⧉ Copy link`; then the actions in groups, folded, each showing its
  rows as a faint hint cut to fit (`▸ Review  approve · request changes ·
  comment`, `▸ Merge  squash · merge commit · rebase`, `▸ In rush  PR
  sheet`, a finished run's `▸ Re-run  failed jobs · all jobs`). Keys:
  ↑↓ by row, ←→ along a row of links, → or enter unfolds a group, ← or
  esc folds it, esc with nothing unfolded closes; each row's letter (lit
  orange, an unfolded group's rows choosing first) does it; a click on a
  row does it, a click outside closes the box whole. Nothing is done
  without a key: approve and merge ask through the PR sheet's own
  questions (`prsheet::ask_approve_link`, `ask_merge_link`, the merge
  question's y being the way picked), comment and request changes open
  the PR sheet writing, and Re-run asks before `gh run rerun`. The whole
  PR sheet is In rush's PR sheet, never opened by itself. Any other link
  keeps the link menu.
- **#1234 links to its issue or pull request** (`rush_convo::issuelinks`,
  Rust-only). In a message's text, a #number that starts a word (not a
  URL's anchor, an entity, nor in `code` or a link) links to
  github.com/<owner>/<repo>/issues/N of the session's repository, which
  GitHub sends on to the pull request when N is one. The repository is
  the session folder's origin (`github_repo`: https, ssh, scp-like;
  GitHub only), asked of git once per folder on a thread of its own with
  lookups on, and drawn again once it lands (`linkinfo::landed`); the
  session being drawn holds it in scope (`Scope`, in `Renderer::render`
  and `window`).
- **The list and the Session side by side.** `list.rs` groups each
  section by project (Settings' split by project) and draws the rail look
  or the classic; `list_extras/split.rs` decides the layout as Go's
  `widths` does: the view setting (`split`, `agent`, `list`: View,
  ListOnly, ChatFull), `Model::full` (Go's m.full: ctrl+6 from the split,
  shift+←, #view agent), a Session on screen (`split::preview`: the
  opened one, or one beside the list for now), 170 columns splitting by
  itself, and room for an 84-column pane beside a list of at least 30
  columns. Not as Go, on purpose: the list goes down to 30 columns on
  any screen (Go's least is a quarter of it), by shift+← or dragging its
  edge, and a wide screen doesn't widen it to hold the Session under 128
  columns (Go's maxPane); rush's own width is still 28% up to 64, a
  share you set still kept (30 columns to three quarters). A Session
  wider than its text needs keeps the text at 124 columns; the column
  beside the conversation (`session_core/side.rs`: tasks, changes, what
  runs, folded views) takes the rest, its card's ground filling it and
  its rows laid out 79 wide at most at rush's own width, as wide as the
  column at one you set (`sidecol::text_width_with`). Its width is
  rush's own (three quarters of that room, 44 at least) until you set one:
  alt+←/→ in a Session, with nothing typed, make it two columns narrower
  or wider, between 44 and all the room left of the text, and keep it as
  `columnWidth` in config.json (`Config::column_width`, saved as the
  list's width is; `sidecol::side_width_with`); they do nothing while the
  column isn't showing, and jump a word while the box has text. Its left
  edge (the ▌ down its rows, or the cell before it) drags too, the width
  said as it goes ("side column 170 columns · release to keep") and kept
  when let go (`side::edge_mouse`); two clicks on the edge give it rush's
  own width again, as a width kept is in columns: one set on a narrower
  screen, or pushed to its least, stays that narrow on a wide one (a
  330-wide screen with `columnWidth` 44 showed a 44-column card at the
  right edge and 160 blank columns before it). The session's views, open,
  stand in its place: no column is squeezed in at its least between the
  text and them. shift+←/→
  move the list's edge, in a Session as in the list; alt+←/→ in the list
  move it too. The conversation's view stays on alt+s, and the hint under
  the box says so ("alt+s conversation view", from the key the keymap has
  for session.preset), and, with the column showing and nothing typed,
  "⌥←→ the side's width" after it; those are the first of the hint's keys
  to go when the row is too narrow. In the column's rows a run's or a
  task's name has the row before its facts: whole where it fits, and the
  facts go where they won't fit beside it, rather than both being cut. An opened Session (`Model::session`, with the
  keys) stands beside the list wherever there's room, as Go's focusPane
  does; it has the screen only when there isn't, or when the Session
  alone is your layout. esc, ←, { } and tab give the list the keys back
  and leave it beside the list as `Model::pane` (leavePane); esc in the
  list lets it go (leaveChat). The pane is drawn as an opened Session is
  (`Model::pane_frame`): the model narrowed to the pane's width while
  it's drawn and while it takes a key or the mouse (`split::in_pane`,
  `split::sw` the screen's width meanwhile), the pane's own swapped in
  with `pane_idle` when the list has the keys. The side without the keys
  fades 30% toward the ground (`split::fade_row`, Go's fadeRow), the
  pane's gutters kept; the divider is in the harness's grey. The
  Session's header carries Go's wash (`frame/headerwash.rs wash_head`)
  and its rule the harness's grey, lit orange only with the keys. A
  click on either side gives it the keys and is then that side's (in a
  box, the cursor goes where it landed), and the pointer crossing onto
  a side does too, once as it crosses, not on the way back from another
  window (`split::focus_at`, `split::pointer_at`; Go's focusAt). The
  Session's box is found on the finished frame past the list and its
  divider, the picked agent's too while the list has the keys
  (`dock::locate`), so one click both moves the keys and the cursor.
  ctrl+k and the keys guide have the mouse before the grid, the split
  and any Session under them, at screen columns (`Calls::overlay_mouse`,
  Go's overlayClick and overlayWheel); while they or a menu are open the
  pointer moves no keys. The wheel scrolls what's under the pointer: over
  the list, the list, though the Session beside it has the keys. A click
  on the Session first takes the keys from the column beside its
  conversation and drops an old selection (`keys::click_drops`, Go's
  `txt.on = false`); another session opened lets every column's keys go
  (`Ext::on_open`). The row of the agent a draft in its Session's box is
  for stays in its section and place while the draft's there
  (`Calls::typing_in`, `list::RowHold`; Go's typingIn and m.hold). A
  notification's or the menu bar's jump goes to Agents' list first, the
  Wall, a sheet or another place put away (`menubar_jump::jump_to`).
  Past Go, ctrl+enter for a session rush can't send to at once (open in
  a terminal, past, not connected) puts the text back in the box and
  says why (`queue::cant_send_now`); Go's sendQueueNow said nothing.
- **Images in the message box (Rust-only).** An image is a chip in the
  text (`[Image #1]`). Over the box, the images in its text are drawn
  small in a row, in the order their markers stand, each over its
  number (`dock.rs` `draft_pictures`, 16 by 4 cells, as many as fit and
  "and N more"). Backspace after a chip (or delete before one) picks it
  first and the next takes it, where Go took it at once: with the cursor
  drawn on the letter after an image, backspace read as joining the
  lines. A chip picked whole is lit as one block (orange, reversed) and
  no cursor is drawn (`InputBox::content`). Esc with something picked
  lets go of it; only the next clears the box. A HEIC or HEIF file
  (macOS's screenshots and photos, which no agent reads) is an image on
  macOS too: rush's copy of it is made a PNG by `sips` on a thread of
  its own as it's attached (`imagerefs::keep`, `as_png`), so a
  screenshot dragged from its corner preview is an image, not the path
  of a temporary file gone a moment later. A paste that is only an
  image's name or path with no such file here (`names_far_image`: a
  picture copied on another Mac comes through the shared clipboard to
  the terminal as its name) asks the clipboard for the picture itself
  (`clipimage::paste_named`) and attaches that; the name goes in as
  text only when the clipboard holds no picture, and over ssh, where
  the clipboard is out of reach, rush says only the name came through.
- **Pictures.** `screens/session_cards/pictures.rs` draws an image fitted
  to a box of cells in quarter blocks (Go's convo/picture.go and thumb.go
  where Kitty isn't there), each image and size made once on a thread of
  its own, two at a time, the frame after it's made having it; the image
  crate decodes PNG, JPEG, GIF and WebP, as Go does. Where the terminal
  takes Kitty graphics, your messages' pictures and the message sheet's
  are sharp (Go's termimg): the image scaled to the cells it takes, kept
  as a PNG in rush-draw (`kitty.rs`), and drawn as Unicode placeholders
  (U+10EEEE, row and column diacritics, the image's id its colour), so
  the rows cache, scroll, clip and diff as text does. rush-draw sends an
  image (`a=T,U=1`, PNG, chunked, quiet) the first frame one of its cells
  is written and never again: a warm frame with a picture on screen
  writes 0 bytes more than the same frame without it (kitty/tests.rs
  `a_picture_is_sent_once`). Sent again only after another program had
  the terminal; past 64 MB kept the oldest are let go and deleted
  (`a=d,d=I`). A placeholder whose colour isn't a picture rush has
  (faded behind a box or beside the list) is drawn blank, as Go's
  termimg.Blank. Whether the terminal takes them is asked as it's
  taken, with the colours: `ESC _G i=31,s=1,v=1,a=q,t=d,f=24;AAAA ST`
  before DA1, an `OK` before DA1's answer a yes. Not asked inside tmux
  or screen; an answer after the 50 ms wait (a slow, remote link) is
  taken in by the input thread and dropped, pictures staying blocks;
  `RUSH_GRAPHICS=kitty|blocks` says outright. The Pictures setting
  (pixelated) and a step's thumbnail are blocks always; the message
  sheet's s flips the one shown. A picture's cells link with a quiet
  link (`Link::quiet`): a click on one is rush's (it opens), never
  written as OSC 8, so the terminal neither underlines it nor offers
  its own menu; a right click on one does nothing. The cell is still
  taken as Go's 10×20 (Go asked CSI 16t; the terminal keeps the image's
  shape within its cells either way).

## Conversation views (Rust-only)

The Conversation tab has four views, one for every session, kept in
config.json as `convoView` ("" is Normal). Each answers one question:

- Normal: everything, as always.
- Chat, "what did we say?": your messages in bubbles on the right, the
  agent's words (markdown) in bubbles on the left, at most 3/5 of the
  width; no steps or output. Images are chips; open decisions, questions
  and waiting permissions are a line in the bubble. The last bubble's
  foot names the speaker, the time, the steps and files, and opens the
  turn in Normal.
- Code, "what did it change?": a heading a turn (its files, +a −d, or "no
  code changes"), each changed file's diff from the edits' own patches
  (the Normal diff's line numbers, highlighting and grounds), 12 rows a
  file until enter opens the whole diff, and a line for each check (tests,
  builds, linters) with its result, time, and "→ passed next run" when a
  later run of it passed.
- Orchestrator, "who's doing what?" (Rust-only): a lead's session as the
  agents it hands work to. Each turn you started is two labelled lines
  or a few: what you said (2 rows at most) and what the lead answered
  (3), opening the turn. Turns woken by an agent's news (a background
  subagent's notice, a "Codex (agent 21bcc40e) finished:" report) draw
  nothing. Under the last turn, a board: "Agents  2 working · 14 done ·
  $41.20" (what the agents whose cost is known cost), what needs you
  (`[answer]`, as Normal's needs), then every
  agent it started: its subagents (Agent/Task calls, how they stand from
  their background task, else their step) and those it started through
  rush's spawn_agent (at work from "as agent <id>" till that agent's
  report comes, or its own session while rush has it found). Those at
  work come first, oldest first, then those done, newest first, eight of
  them and "and N more before them". One row an agent, in columns
  (Rust-only, the live board): its mark (orange ✻ at work, yellow ?
  asks, dim ✓ done, red ✗ failed, ✕ stopped or lost), what it was given
  (the subagent's description, what the agent was asked), its model
  (`rush_claude::modelname`; a hosted run's "top · astra"), what it's
  doing, its cost and how long it has run or ran ("12m"). What it's
  doing is its newest step as tool and main argument ("Edit draw.rs",
  "Bash rg -n x crates": from its own session when rush hosts it, else
  the subagent call's own steps, else its background task's progress),
  "asks: …" when it waits, and once ended "done · " and its last words
  (its session's last answer, its report, else the lead's first
  sentence on it). Cost is its own session's (turns, else its list's,
  else its requests at list prices) or, for Claude Code's subagents, the
  requests made under the call at list prices; the model is those
  requests' or the call's `model`. Unknown, the cell is blank: a
  spawn_agent run rush hasn't found yet has no cost or step, and a
  subagent of a harness that reports no requests under its call has no
  model or cost. Narrower, the cost column goes, then the model; never
  the step. Enter on a row opens its step in Normal. Read from every
  turn, so the board costs what the session's steps do; it's drawn with
  the last turn only, its key holding every task's and found agent's
  state, and the clock while one works.

⌥s (session.preset, also ctrl+] g) goes through them; the tab row names
one other than Normal and a click on it opens a picker; enter or a click
on a turn or a step in any of them opens it in Normal. Changing view
keeps the picked row, else the turn at the top.

They are `Options.preset` (rush_convo::Preset), part of the renderer's
signature: the same parsed turns, drawn a turn at a time
(render/draw/presets.rs), so only the turns in view are drawn whichever
is picked. Checks are read from the command's words (cargo, go,
npm/pnpm/yarn/bun scripts, make, pytest, eslint, ruff, tsc, …) and its
exit code, never from one harness's own result shape.

`cargo bench -p rush-convo --bench render`, 3000 turns at 120 wide
(µs per frame), before Orchestrator (not measured yet):

| frame | Normal | Chat | Code |
|---|---|---|---|
| cold, at the end | 780 | 559 | 192 |
| warm, at the end | 4.3 | 5.8 | 2.2 |
| warm, mid-way | 4.0 | 5.5 | 1.9 |

Cold frames swing with the machine's load (a run under heavier load had
Code's at 3151 µs and Normal's main-bench one at 2925 µs); warm frames are
the steady cost.

Catch-up ("what happened while I was away?"), Trail ("where did the time
go?") and Live ("what is it doing?", a card a watcher model wrote) were
views until v0.1.0-beta.17; a `convoView` naming one now reads as Normal.

### Which view fits (Rust-only, off by default)

Settings › Interface › "Suggest a conversation view" (config.json
`viewSuggest`: "" off, "suggest", "switch" for "switch when I come
back"). Off, nothing runs: no per-session record, no question, no file.
On, rush looks only at two moments: you come back to a session (open it,
or look again after 10 minutes away or with finished turns you haven't
seen; a glance at the list and back isn't one), or a turn ends while it's
open. A moment waits while a key or the wheel moved in the last 3 s.

The rules (rush_convo::suggest, a pure function of a digest of counts
from the last finished turn, the session's agents and the time away)
pick first: a session that has handed work to three agents or more →
Orchestrator; files changed and checks run (the Code view's check
detection) → Code; mostly talk, two steps or fewer → Chat; a short turn
that changed nothing → Normal; anything else is unclear. Only then is the
session's harness's quick model asked, through the advisor's Ask (the
adapter's Querier, headless), off the UI thread, at most once per session
in 10 minutes, 30 s at most, with the digest's counts, the view in use
and the last views chosen, never the conversation's words; an answer that
fails or can't be read is no suggestion.

Suggest marks the view's tab with an orange ✦ and the line under the box
says `Code view fits · changed 4 files, ran tests  ⌥t take it`
(session.take_view_suggestion, ⌥t or ctrl+] T). Switch changes the view
only as you come back, never when a turn ends, and says so with ⌥t going
back. A suggestion left showing until the next moment, or another view
chosen, is turned down; per moment and view (`back:chat`) rush keeps
how often each was taken and turned down in view-suggest.json in rush's
folder, and after three turned down in a row it isn't made again (one
taken starts the count over). session-core viewsuggest.rs.

Not possible: Claude Code's Code Mode (`CLAUDE_CODE_EXPERIMENTAL_CODE_MODE`)
works only in an interactive terminal, not `-p` or the SDK, so no rush
session can run it.

## Rows for xcodebuild, simctl, xctrace, ffmpeg and gh run (Rust-only)

An agent's shell step that runs one of these gets a row of its own, read
from the command's words and what it printed only (convo render/tools.rs).

- **What the row says.** `xcodebuild test WalkTests/test01 on iPhone 17
  Pro`: the action (build when none is given), the scheme or the
  `-only-testing` tests, and where it runs (the destination's name, else
  its platform, else its id's first block). `-list` and
  `-showdestinations` say so. `xcrun` is dropped: `simctl boot 641A0D41`,
  `simctl screenshot shots/home.png`, `simctl install App.app`,
  `simctl launch red.forbes.app`. `xctrace record Time Profiler of rush`,
  `xctrace export t.trace`. `ffmpeg rec.mov → f_%03d.jpg`: its first
  input to its output.
- **How it came out.** xcodebuild is a build, or tests for `test`, like
  cargo's: `xcodebuild 2 errors in 2 files` (an error it says twice, once
  as it compiles and again at the end, is one, as is any problem said
  twice by any tool), `xcodebuild built`, `xcodebuild test 40 passed, 2
  failed` (XCTest's and Swift Testing's own lines, else XCTest's last
  "Executed n tests"). A build that says FAILED with no error rush can
  read has one. An XCTest failure in the problems table is named by its
  test. `gh run view`/`watch` count the run's jobs (`2 passed, 1
  failed`), `gh run list` its finished runs.
- **While it runs.** Above its last lines, how far it has got: cargo's
  `▰▰▰▱▱ 45/120 · now rush-convo` when it draws its bar, else `compiled
  12 crates · now rush-convo`, and its tests as they pass; xcodebuild's
  `compiled 42 files · 1 error`, then `tests 12 passed, 1 failed · now
  test03`; ffmpeg's `00:00:30 of 00:02:00 · 2.1x` with a bar.
- **What it made.** A screenshot (`simctl io … screenshot`,
  `screencapture`) that succeeded is a thumbnail under its row, as a read
  image is; it opens when clicked.

## Shell commands rush runs for you (Rust-only)

Two ways in, both only on your click or key, never by themselves:

- **A shell block in a reply** (```sh, bash, zsh, shell, console, or
  one whose first line is a `$ ` prompt) is drawn as a terminal box
  (rush-convo `render/draw/shellbox.rs`): `shell · <folder>` and ▶ run, ✎ edit,
  ⧉ copy on its top edge, the commands inside with a faint `$` (one the
  agent wrote is taken off; in a console block only the `$` lines are
  commands, the rest is example output and doesn't run). Its ref is
  `t<n>:sh:<item>:<k>` (the k-th shell block of item i of turn n,
  `shellbox::shell_blocks` finding them as the markdown does); picked,
  enter runs it, c copies it. The agent marks a block whose output it
  needs back with `send` after the fence's language (```sh send, also
  after bash, zsh, shell, console; `ShellBlock::send`, the word left out
  of the language); the host's `SHELL_PROMPT` tells it to, and to leave
  it plain otherwise.
- **`!` typed into the empty message box** turns it to running commands
  (`Conn::bang`): its edge orange, `! shell · <folder>` and `enter runs ·
  esc back` on it; esc, or backspace at its start, turns it back. enter
  runs what's typed without waiting for the agent or interrupting it; its
  box (`t<n>:bang:<start>`) is drawn after the items its turn had then.
  In a session with no turn yet it's turn 0's (`t0:bang:<start>`): the
  Renderer draws those boxes above the first turn (`pre`, counted with
  the header rows), so it's the whole conversation until a turn comes.

The boxes are in every view (presets.rs), the same box and keys:

- **Chat**: a reply is cut at its shell blocks (`shellbox::pieces`), each
  block a box in its place between its bubbles (the bubble before it
  ends there, as a shown drawing's does); a `!` run is a box on your
  side, right-aligned, where it ran. The last bubble of words carries
  the turn's foot.
- **Code**: the commands you ran in the turn (▶ run or `!`) are lines
  with a check's look (✓/✗/✕/✱, `$ command`, its code, its time);
  enter opens its box under its line. A block not run is its box, with
  ▶ run, under the turn's changes.
- **Orchestrator**: not shown; it's about the agents.

A run (`rush_convo::ShellRun`, kept by the UI in session_core's
`shellbox.rs` and handed to the view as `Options::shells`) is the
session's folder, `$SHELL -lc`, stdin closed, run by a small `/bin/sh`
runner (`RUNNER`) in a session of its own (setsid), so rush quitting
doesn't end it. stdout and stderr go to one file,
`shell-runs/<session>/<start>-<ref>.log`; as the command ends the runner
writes its code beside it (`.exit`, by way of a `.part` file), and
traps TERM, INT and HUP until then so ✕ still has the code written. A
thread follows the file (every 50 ms) until the exit file is there or
the process is gone, and each frame's dock takes in what it has. Its box shows
the newest 12 rows of what it wrote, colours kept (SGR read into
spans), "… N more lines" above them; enter opens all of it. The foot says
how long it has run (✕ stop ends the group: TERM, KILL 3s on), then ✓ or
✗ and its code and time, with → send, ✎ draft, ≈ summary, ↻ again and ✕ (let go of
it). A block of several commands is a chain: its processes are read every
500 ms (`jobprocs::kids`) and fed to the same `Chain` an agent's Bash
calls use (chainrun.rs, now a type of its own), so each command says how
long it ran, the one running now is marked, and k (skip it) and p (pause
it, kept with the other paused commands that rush lets go on as it quits)
work as on an agent's.

What it printed stays on your screen. Only output the agent asked for
goes back by itself: a run of a ```sh send block (`ShellRun::asked`)
whose output is short (`ShellRun::sends_itself`: 20 lines and 2000
characters at most, none let go, empty too: it goes as "(no output)"),
that ran the block as the agent wrote it (not edited), ended by itself
(not stopped, nor while rush was closed) and whose box hasn't been sent
before (`told_before`: an earlier run's `told`, kept across ↻ and ✕
while rush runs, so it goes once a box) is sent as it ends
(`keys::send_out` without a press): only to an agent rush runs now
(hosted, not asleep), as a plain `Op::Send` (now false) that the host
queues while it works, never guiding or stopping it, and never waking,
resuming or adopting an agent that isn't running: that one waits for
→ send. A run that ended while its session wasn't open (the dock only
syncs the open one) more than `LATE` (a minute) before it's seen, by
the time its reader saw the end (`Shared::at`), waits too. A flash says
which: "sent to the agent, which asked for it", or how to send it.
Settings › Message box › "Output of a command the agent asked for"
(`holdAskedOutput`; the old `holdShortOutput` is read as it) "waits for
→ send" has it wait instead. Any other block's run, and a `!` run, never
goes by itself: as it ends a flash says "done · s sends it to the
agent", the box still picked. Otherwise nothing goes to the agent until
you pick one of the three on a finished box's foot (their words shorten
as the box narrows: `→ send to agent`, `→ send`, `→`):

- **→ send** (s) sends "I ran `cmd` (exit 0):" and its last 80 lines
  (6000 characters at most) to the agent at once, as if typed and sent
  with enter (`keys::send_out` with a press): queued, guiding or
  stopping it as the send mode says, waking or resuming an agent rush
  isn't running, a cold cache asking first. It's built straight from
  the run, never through the message box: what you were typing, its
  pastes and images, and a queued message being edited there stay as
  they were, and it isn't kept in the sent history. The foot then says
  `✓ sent`, only once it went.
- **✎ draft** (d) puts the same text in the message box, after what's
  typed there, to change and send or not (`✓ in your message`).
- **≈ summary** (m) has the harness's quick model (the advisor's `Ask`,
  as view suggestions use, off the UI thread, 45 s at most) sum up its
  last 600 lines: whether it passed, each error and failing line with
  its path, counts (`SUMMARY_SYSTEM`). The summary goes to the agent at
  once under "A summary of a command I ran, `cmd` (exit 1):". While it
  runs the button says `≈ summing up…`; when it fails the box says why
  in red and nothing is sent.

Each goes through the session's own harness like any message.

**What a send says** (Rust-only). To a Claude agent, → send, a run that
sends itself, a background run's "send when done" and + with my next
message go as Claude Code writes a command you ran with `!`, in one
message: `<bash-input>cmd</bash-input>` then `<bash-stdout>` (the same
last 80 lines, 6000 characters, colours taken out) and `<bash-stderr>`
(empty for exit 0, else "Exit code N", "Stopped by you", "Killed" or
"Ended while rush was closed"; `ShellRun::bash_text`). The agent reads
it as a command you ran. To any other harness it goes as "I ran `cmd`
(exit 0):" as before (`session_core::shellbox::out_text`). ✎ draft
always puts the "I ran" text in the box, since it's yours to edit, and
≈ summary sends its summary as words. rush reads such a message back
(`shellbox::sent_runs`, in `Session::send`, so from the transcript and
from a host's echo alike) as your turn with a finished `you ran` step
for each command (`Session::shell_sent`, ids `you-<n>-sent-<k>`), its
prompt the words sent with them or else `! cmd`. So it's drawn as a
tool call, not a bubble repeating the output, and the "sending" line
shows that prompt too.

**+ with my next message** (a), on a finished box's foot beside
→ send: the run waits (`ShellRun::attached`, `✓ with your next
message` on its foot, a again takes it off) and goes in front of the
next message you send from the box, in the form above, oldest first
(`shellbox::with_attached`, called by `keys::send` after the stash
keeps what you typed). The agent isn't asked to answer it on its own.

**◐ background** (b), on a box's top edge before it's run (and b to
run it again so): the run is one row while it runs (`background_row`):
`◐ $ cmd`, its clock and chain step, ✕ stop, and ☐ send when done
(w, or a click), which has its output go to the agent as it ends as →
send would (`ShellRun::send_done`; only to an agent rush runs now, like
a run that sends itself). Once it ends it's a box again.

**A click on a command** edits it (the same ✎ edit), unless it runs
now. Letter keys on a picked box keep their actions.

**In a terminal, sudo and passwords** (Rust-only, opt-in). A run has
no terminal by default, so sudo fails with "a terminal is required to
read the password". Settings › General › Commands you run has three
rows, all off until you turn them on, and nothing offers them unasked:

- **Commands you run: in a terminal** (`shellTerminal`). The run is
  started as `rush pty-run <shell> <script> <exit> <in> <asks>` in place
  of the `/bin/sh` runner, in the same session of its own with its
  output to the same file (`ShellRun::tty`, kept). pty-run
  (rush_sys::pty) opens a pseudo-terminal (100×30, ONLCR off so a new
  line stays `\n`), starts `$SHELL -lc` on it as a session leader with
  it as its controlling terminal (TIOCSCTTY), stdin still /dev/null (a
  command reading stdin ends as before; sudo, ssh and the like open
  /dev/tty), TERM=xterm-256color, PAGER and GIT_PAGER `cat` (a pager
  would wait for keys). What the terminal writes goes to stdout through
  `Clean`: SGR colours kept, other CSI, OSC/DCS strings, charset picks,
  bells and other C0 controls taken out, a sequence cut between reads
  read whole; `\r` and `\n` stay. pty-run forwards TERM, INT, HUP and
  CONT to the command's group (✕ stop's TERM reaches it; a TERM it
  outlives 2.5 s is followed by KILL), reads for 300 ms after the shell
  ends, then writes the exit file itself (128 + signal when one ended
  the shell), so the follower never ends before the output is in.
  Running in a terminal, a command's background jobs get a hangup when
  its shell ends, as in a terminal window. Without the row, a run whose
  output has sudo's "a terminal is required…" (or the older "no tty
  present…") has rush say once while it runs which row gives it one.
- **Passwords commands ask for: typed in its box** (`shellPasswords`).
  pty-run reads the terminal's mode each pass (50 ms at most): echo off
  with line mode on (`pty::asks`; sudo's, ssh's and passwd's prompts,
  not a full-screen program's raw mode) makes `<log>.asks`, removed as
  it changes back. The follower turns that into `Shared::asks`; `sync`
  sets `ShellRun::asks` and picks the box when nothing is picked and the
  message box is empty (a `!` run just started). The box draws
  `password ••••` (`ShellRun::typed`, a count; the characters are only
  in session-core's `Kept::secret`, a `Vec<char>` zeroed when dropped)
  and "type it · enter gives it to the command · rush keeps none of
  it". While it asks, every character typed on the picked box (box keys
  like x, s, k, p too) and a paste's first line go into the field; ⌫
  rubs one out, ctrl+u all, ctrl+c stops the run, esc wipes it and
  unpicks. enter writes it and a new line, off the UI thread, to the
  run's FIFO `<log>.in` (`pty::send`, O_NONBLOCK, failing once pty-run
  has gone), whose bytes pty-run passes to the terminal and zeroes. It
  is never drawn, logged, saved or sent anywhere else. Without the row,
  a run that asks has rush say once which row lets you type it.
- **Touch ID for sudo** (macOS, shown once /etc/pam.d/sudo_local or its
  template is found; `rush_sys::touchid`). Read off the UI as General
  opens. On writes sudo_local as `turned_on` makes it: the file as it is
  (or the shipped `sudo_local.template`, or the template's text when
  neither is there) with its `#auth sufficient pam_tid.so` line
  uncommented, or such a line put in before the first rule that isn't
  pam_reattach's. Off comments that line out again. It's written as a
  temp file put in place by `osascript -e 'do shell script
  "/usr/bin/install -m 0444 -o root -g wheel <tmp>
  /etc/pam.d/sudo_local" with prompt "…" with administrator
  privileges'`: macOS's own dialog asks, rush never sees the password,
  and /etc/pam.d/sudo is never touched. Cancelled, the row stays as it
  was and says so. With it on, sudo in a box run in a terminal shows the
  Touch ID screen through pam_tid (in tmux it also needs pam_reattach).

**A rush watch in the background** (Rust-only): an agent's Bash call
that put `rush watch pr|run` in the background draws, in the
conversation, the watch's head row in place of `↳ running in the
background · <id>` and its output file (`Options::tasks`, set once a
frame by session-core's taskcards.rs, `jobs::watch_head`; part of each
turn's key, so the turn is drawn again as it moves), laid out as the
dock lays it out (below). Once the watch has ended it stays, one row
saying how it went (`passed in 8m · 2m ago`, `✗ check failed: <why> ·
30s ago`), for a day. The agent is told none of it: the watch says once,
briefly, how it ended.

### Task rows (Rust-only, 2026-11-15)

A background task is drawn the same in the dock and under the call that
started it (list_extras `taskrow.rs`): a mark (the spinner while it
runs, ✓ ✗ once done), what it is bold, where it is dim, and on the
right a slot that's never cut: a bar and its counts, then its clock.
The place gives way first, then the bar shrinks from 12 cells to 4 to
keep the name whole, then the name is cut (to 12 cells at least), then
the bar and its counts go, the clock last (`head_row`, `Right::lay`).
At 80 columns:

```
 ✶ Release  v0.1.0-beta.18 · 2683631                 ━━━━──────── ✓1 ✶2 6m / ~9m
     ✓ build x86_64-unknown-linux-… 4m12s   ✶ build aarch64-apple-darwin 5m58s
     ◌ publish
 ✗ CI  rush/beside-asks · 8379d25                       ━━━━━━━━──── ✓1 ✗1 ✶1 7m
     ✓ fmt 1m00s   ✗ check 6m00s   ✶ linux 7m00s
     ✗ check  test render::presets::orchestrator ... FAILED
 ✓ CI  rush/guests · 714c3c5                               passed in 4m · 2m ago
 ✻ cargo build --release                              212/430 ━━━━━─────── 1m04s
   › Compiling rush-convo v0.1.0 (/Users/me/src/rush/crates/rush-convo)
```

(the snapshots, crates/rush-ui/tests/snapshots/taskrow_*.txt, are the
exact rows at 80, 56 and 40 wide.)

- **A rush watch** (pr or run), from the watch plugin's card
  (`JobCard::task`, a `TaskCard`): the workflows' names (or `#<n>` for
  a pull request) and branch · sha (or its title); a bar of its checks
  (passed green, failed red, the rest faint) and ✓/✗/spinner counts;
  how long since its first check started and, from how long its
  workflows usually take (eta.rs, the record's `expectEnd`), `6m / ~9m`,
  yellow once past it. Under it its checks as chips (✓ ✗ ⊘ –, the
  spinner while one runs, ◌ before it starts; each one's time), on two
  rows at most: when they don't fit, those that passed are one `✓ N
  passed` chip and the rest end in `+N more`. A failed check is red,
  and under the chips (two at most) with the first line of its log that
  says why. A watch holding a failure until the rest finish has a red ✗
  for its mark. Picked in the dock, what it ends on and when GitHub was
  last asked come under it. Ended: one row, as above.
- **Any other command** (or monitor): its command shortened
  (`short_command`: no `cd … &&`, `2>&1`, redirect to /dev/null, `|
  tail`, `| head` or `| tee`), and when its output says how far it has
  got (rush_convo's `render::progress_any`: what `progress` knows of
  cargo, xcodebuild and ffmpeg; cargo test's results since its last
  `running N tests`; else a last line's `n/m` or `n%`) a bar with its
  counts; its CPU and memory when read, or `⚠ error in recent output`;
  its clock (42s, 1m04s, 12m, 1h05m). Under it, its last line that says
  something (`› …`, not a bar's or a spinner's leftovers). Under its call
  in the conversation, the same progress is a row above its facts
  (`taskrow::progress_row`).

The dock's heading says how many run (`Shell  2 running`), not "in the
background". What the watch keeps for it is additive in its record
(rush-watch live.rs): each job's name, state, start and end, and a
failed one's first cause (`first_cause`, its log read once a job, only
for a watch running as a background task); and as it ends, the record
again with `ended` and `outcome` in `watch/ended/<task>.json`, kept a day
(`save_ended`, `ended_for`), so `live_for` still says it has gone. The
UI reads a finished task's record only when its command was a rush
watch, a minute between looks for one that has none, never again once
read (prwatch card.rs `ended_card_for`).

Nothing draws more often for it: the frame's tick, which turns every
spinner, moves once a second (rush_ui_base `wake_draw`), and
taskcards.rs asks to be woken a second on (`EVERY`) while a task runs;
a running task's output is read once a second (`Runs::from_of`). The
dock is drawn each frame anyway; a turn with a card is drawn again when
its row changes, which is once a second while it runs, and never once
it has ended. `cargo bench -p rush-convo --bench progress` times
`progress_any` over a 30-line tail, which the dock asks of each command
it shows each frame.

Two running monitors or more go under one Monitors row in the dock
(`fold:monitors`, `jobs::monitors`), saying how many watch and how many
watches have a failure, which opens them under it.

**✎ edit** (e), on a box's top edge before it's run and after, turns the
box into an editor of its commands (`Options::shell_edit`, drawn by
`edit_box`): the message box's editing keys and undo, ⇧enter (alt+enter,
ctrl+j) a new line, ↑↓ between lines; enter runs the commands as they
stand, esc leaves them as they were. A run of edited commands is marked
(`ShellRun::edited`, `shell · edited` on its edge): the box shows, sends
and runs again (↻) what was edited; the agent's reply keeps what it
wrote. The runs are kept in rush's folder, `shell-runs/<session key>.json` (the newest 50), as
each starts and ends: a running one with its process (the runner's pid
and start time) and its file, not its output. Read back when the
session is opened again (`pick_up`), one that was running as rush went
is: still running when that pid is there with that start time (within
a second), its output read from the end of its file (the last 256 KiB,
the lines before counted) and followed on; done when its exit file is
there, with that code; else "ended while rush was closed". ✕ ends its
process group as before. A finished run's output is kept in the JSON
and its files go once that's written. Tests stand a fake in for the
shell (`shellbox::set_fake`), which also keeps nothing on disk.

## The context guard (Rust-only)

A bundled plugin, `context-guard` (rush-bundled `contextguard/`), on by
default, that steps into an agent's tool calls through its hooks to keep
what goes into its context lean. Seven rules, each its own setting, all on
by default, each with a number you can set (Settings › Usage › Context
guard; Settings › Plugins › context-guard turns the plugin on or off and
says where its rules are, not showing them twice). Each step-in is
logged in the session's events (`hook-denied` with `rule`, `why`,
`tool`, `path` or `command`; `hook-squeezed` with `before`, `after`,
`cut`; `hook-shrunk` with `path`, `copy`, `from`, `to`, `before`,
`after`, `tokens_before`, `tokens_after`; `hook-nudged` with `why`;
`hook-model` with `subagent_type`, `model`, `why`), so
`rush why <session>` and `rush events -k hook-denied` show what rush did
and why.

```
  agent ── Read ──▶ PreToolUse ─┐                     ┌─ deny + why
  agent ── Bash ──▶ PreToolUse ─┤                     ├─ input changed
  Agent, SendMessage,           │                     │
  agent_send ─────▶ PreToolUse ─┼─▶ rush gate hook ───┤
  (ran) ──────────▶ PostToolUse ┤   context guard     ├─ output squeezed
  (failed) ───────▶ ...Failure ─┤   first, then the   └─ nothing
  compact/clear ──▶ PreCompact, ┘   search guard, gate
                    SessionStart
```

How. `StartOptions.tool_hook` (rush-core) is a command for rush's
context guard; the host sets it to `rush gate hook`, the gate's own
command. A harness with hooks installs it: Claude Code's
`conn::context_hooks` adds PreToolUse `Read|SendMessage|mcp__rush__agent_send`, PostToolUse
`Read|Bash|Edit|Write|MultiEdit|NotebookEdit`, PostToolUseFailure `Bash`,
PreCompact `*` and SessionStart `compact|clear`, beside the inbox's
hooks; before a Bash or Agent call the gate's own PreToolUse hook asks it.
`gate_hook` hands every input to `Host::context_step` first; the guard's
answer wins (but for the runaway guard's refusal of a new agent, which
comes before it), and hooks after a call are never the gate's to rewrite.
After a Bash call the guard is given the command the agent asked for
(`hook::original`: the gate's wrap undone, a script run read back from
its script), not what ran in its place. The rules are pure functions
(`contextguard::rules`, `squeeze`); `contextguard::hook` reads the file
and the session's state (`<rush home>/context-guard/<session>.json`,
flock'd, as hooks for calls made at once run at once; let go after a week
untouched). The guard reads its switches and numbers at every hook, so a
change works at once, in running sessions too.

The settings are the plugin's own (`rush_plugin` settings.json, by its
manifest's keys), so the hook needs nothing else; `contextguard::rules_of`
turns them into `Rules`, which carries each rule's number to the pure
functions (`rules::read`, `rules::bash`, `squeeze::cap`, `rules::lane`,
`rules::agent_model`). Unset, or a
value its choices don't allow, is today's number:

| row | key | choices | default |
|---|---|---|---|
| Don't re-read unchanged files | `reread` | on, off | on |
| ‧ smallest file it applies to | `reread-kb` | 1, 2, 4, 8 KB | 2 KB |
| Don't read huge files whole | `big-read` | on, off | on |
| ‧ huge means over | `big-read-lines` | 500, 1,000, 2,000 lines (24, 48, 96 KB) | 1,000 lines or 48 KB |
| Stop repeated failures | `repeat-fail` | on, off | on |
| ‧ after | `repeat-after` | 2, 3, 5 in a row | 3 |
| Trim command output | `squeeze` | on, off | on |
| ‧ longer than | `squeeze-lines` | 300, 600, 1,200 lines (a third kept at each end) | 600: first and last 200 |
| ‧ or more than | `squeeze-kb` | 16, 32, 64 KB (a third kept at each end) | 16 KB |
| Shrink images agents read | `images` | on, off | on |
| ‧ images cost at most | `image-tokens` | 800, 1,568, 3,000 tokens | 1,568 |
| ‧ contact sheet after | `sheet-after` | 4, 8, 16 images | 8 |
| Stop messaging full subagents | `lane-cap` | over 100k, 150k, 250k tokens, off | 150k |
| Subagents that name no model | `agent-model` | sonnet, off | sonnet |

The numbers that stay constants: a read with no limit covers 2,000 lines
(Claude Code's Read), a failure's last 12 lines say whether two were the
same, a squeeze is logged once it saved 1 KB.

What it keeps is per agent: the main conversation, or a subagent by its
`agent_id`, as a subagent's context is its own.

**1. No re-reading unchanged files** (`reread`). A Read of a file the
same agent already read, the same lines or more (a whole read, or a
same-or-larger offset+limit), with the file unchanged since (size and
mtime, and an FNV-1a hash of its content when it's 256 KB or less), is
refused: `context-guard: <path> is unchanged since you read it at
14:03:12 (all of it). Use what that read gave you…`. Never for a file
changed since, one the agent edited since (any Edit, Write, MultiEdit,
NotebookEdit forgets the read), after a compaction (PreCompact forgets
that agent's reads; SessionStart `compact` everyone's, `clear` all), for
a file under 2 KB (refusing costs about what reading does), or for a
PDF or notebook. An image looked at again, unchanged, is refused too,
in its own words (`context-guard: <path> is unchanged since you looked
at it at 14:03:12. The image is still in your context: look back at it
there rather than paying for it again…`), but not one under 256 visual
tokens, nor one it was shown a smaller copy of just before (rule 5). A
read is taken note of after it went through
(PostToolUse), so one refused by anything else isn't counted. A read
with no limit covers 2,000 lines (Claude Code's Read), the file's end
when it has fewer.

Data (1,500 recent Claude Code transcripts on the machine rush is worked
on, 19,611 reads): 40% of what reads put in context was a whole file
read again by the same transcript with no edit of it between (by
the transcript alone: some of those files had changed on disk, which the
rule checks); 39% of whole reads were of files under 2 KB. Claude Code
2.1.316 itself already answers a read of exactly the same offset and
limit of an unchanged file with a short "File unchanged" stub; the guard
adds a smaller range inside one read before, works per subagent, and
works for any harness that runs hooks.

**2. No reading huge files whole** (`big-read`). A Read with no offset
and no limit of a text file over **1,000 lines or 48 KB** is refused once
per file per agent, steering to `rg -n <pattern> <path>` and
offset/limit; asked again, the whole read goes through. Images, PDFs and
notebooks (by name, or a NUL in the first 8 KB) are left alone. Data
(the same transcripts): whole reads' p50 is 83 lines (2.9 KB), p95 611
lines (20 KB), p99 853 lines (36 KB); reads over 1,000 lines are 0.5% of
whole reads but 4.1% of all read text, over 50 KB 3.2%. Claude Code's own
Read stops at 2,000 lines and refuses past 25k tokens, so the guard's
line sits well under where the harness steps in.

**3. Stopping repeat failures** (`repeat-fail`). Each agent's last shell
command and how it ended: PostToolUse is a success, PostToolUseFailure a
failure whose exit (`Exit code N`, else "error") and output's end (its
last 12 non-blank lines, terminal codes out, digits as 0, spaces single,
so timings and ids don't count) are kept. The same command (words
single-spaced) failing the same way **3 times in a row**, with no edit in
between, has its 4th run refused: `context-guard: this command failed
the same way 3 times in a row (exit 1, the same output)… change something
first`. Any edit, a success, another command, or another outcome starts
over; an interrupt counts for nothing. Asked again straight after the
refusal, it runs (something may have changed that rush can't see). Data:
of 131,735 Bash calls, 7 were the 4th or later identical failure in a
row: rare, but each is a turn spent for nothing.

**4. Squeezing command output** (`squeeze`). Claude Code 2.1.316's
PostToolUse hook may answer `updatedToolOutput`, which "replaces the tool
output before it is sent to the model" for any tool, checked against the
tool's output shape (a mismatch keeps the original). So a Bash call runs
exactly as asked (its exit code, pipes and redirects untouched) and only
what the agent reads changes: `stdout` and `stderr` replaced, every other
field kept. A failed call (PostToolUseFailure) can't be replaced and is
left as it is. What `squeeze` does, deterministic, and twice is the same
as once:

- terminal codes out (CSI colours and cursor moves, OSC titles, charset
  switches);
- a carriage-return redraw (progress bars, spinners) down to its last
  state; CRLF to LF;
- spaces at line ends out; runs of blank lines made one, none at the
  start or end;
- a line repeated in a row written once with ` (×N)`, where that's
  shorter;
- past **600 lines**, the first and last **200** kept around `… K lines
  left out (the whole output: <path>) …`; past **32 KB**, a third of
  that at each end (cut at a line's end where one is near, else inside
  the line, never inside a character) around `… K lines, N KB, left out
  (the whole output: <path>) …`. The whole (squeezed) output is in
  `$TMPDIR/rush-output/<tool_use_id>.out.txt` (the session's scratch
  folder), for the agent to read if it needs it.

Output that's a file's own text or a patch, whose exact spaces an Edit
needs (`cat`, `head`, `tail`, `sed`, `awk`, `nl`, `diff`, `jq`,
`grep`/`rg`/`ag`, `cut`, `tr`, `printf`…, `git
diff/show/blame/cat-file/grep`, `git log -p`, `git stash show`, anywhere
in the command), keeps its bytes: none of the above but the cut, whose
head and tail are the output's own. Never touched: an image, output
Claude Code already kept in a file (`persistedOutputPath`), a background
task's, and a Read: Read results are never touched. A squeeze is logged
when it saved 1 KB or cut.

Why the cut counts bytes and covers file text (`rush efficiency`, 20–27
Nov 2026 on the machine rush is worked on: 118,289 Bash results, 346 MB,
92% of it in subagents): 342 MB came from commands with one of the
programs above in them, which were then neither squeezed nor cut. Claude
Code keeps every result to 30,000 characters itself, and 9,274 of the
11,246 results over 16 KB were under 600 lines, so the line cut never
reached them. A cut at 32 KB saves almost nothing under Claude Code's
own limit (one result); at 16 KB it cuts 2,201 results, 10 MB; at 8 KB
10,475, 52 MB. The bulk is many results of a few KB each (agents reading
files with `sed -n` and `rg`), which only fewer such calls would save.

Measured (`squeeze::tests::measured_on_fixtures`, testdata/; tokens as
bytes / 4):

| output | bytes before | after | tokens before | after | saved |
|---|---|---|---|---|---|
| cargo build (105 crates, a progress bar, 12 warnings) | 16,168 | 5,542 | 4,042 | 1,386 | 66% |
| cargo test (240 tests, 1 failing) | 11,815 | 9,618 | 2,954 | 2,405 | 19% |
| npm install (spinner, deprecation warnings) | 34,414 | 325 | 8,604 | 82 | 99% |
| git log --oneline --color (60 commits) | 3,153 | 2,646 | 789 | 662 | 16% |
| pytest (412 tests, coloured) | 1,755 | 1,397 | 439 | 350 | 20% |
| a download's progress bar (curl -#) | 80,081 | 80 | 20,021 | 20 | 99.9% |

**5. Images** (`images`). Why: in two days agents read 3,297 PNGs, 1,680
of them a path read before; one reviewer subagent read 1,126 images in
188 calls, its context growing from 24k to 300k tokens. An image stays
in the context and is paid for again with every later request.

How an image is billed, by its pixels and not its bytes, and the
tiers' limits: see "Images in tool results" (rush-efficiency
`image.rs`, from platform.claude.com's Vision pages). Here,
`images::resized` ports the pages' reference resize (`resized_size`) and
`images::billed` is what the high-resolution tier spends on an image as
it is; the guard's budget defaults to the standard tier's 1,568 tokens,
a third of what the high tier spends on a big screenshot. So WebP alone
saves bytes (the request, the transcript, upload time), not tokens;
fewer pixels save tokens.

Before a Read of a `.png`, `.jpg`/`.jpeg`, `.gif` or `.webp`, the guard
makes a lossy WebP copy (libwebp through the `webp` crate, built from
source, quality 85; `image` 0.25's own WebP encoder is lossless only),
cut with Catmull-Rom to the largest size within **1,568 tokens** (as
set; the standard tier's long edge up to that budget, the high tier's
past it), in `$TMPDIR/rush-images/<hash>.webp` (the agent's scratch
folder; keyed by the path, size, mtime and budget, so asked again it's
the same file, not encoded again). It answers PreToolUse with
`permissionDecision: allow` and `updatedInput` (the call's input with
`file_path` the copy's), and `additionalContext`: `context-guard: you're
seeing a smaller copy of <path>: 1372×891 WebP, from 3024×1964 (about
1,568 tokens instead of 4,760). If you need it at full size, read <path>
again straight away: that read goes through as it is.` That is the
opt-out for the agent; the setting is yours. Turned as its EXIF says
first; an alpha channel kept only where it isn't opaque throughout.

"allow" because, with no decision, auto mode denies a call whose input
a hook changed (hooks › PreToolUse `updatedInput` in auto mode), and
Claude Code judges permission rules against the input the hook returns.
So the guard leaves a read as it is, never rewritten, when that could
let something through you'd be asked about: while your settings
(`$CLAUDE_CONFIG_DIR` or `~/.claude`, the project's `.claude/settings`
and `settings.local`) have a deny or ask rule about `Read`; and for an
image outside the agent's folder and its scratch folder, unless it runs
in `auto` or `bypassPermissions` mode.

Left alone, too: an image already within the budget and under 64 KB, a
WebP within the budget, one whose copy wouldn't save a quarter of its
bytes, anything that can't be read, decoded (512 MB at most) or encoded:
the guard never breaks a read; whatever goes wrong, the read goes ahead
as asked. Logged as `hook-shrunk`.

Contact sheets. `rush contact-sheet [-o out.webp] [--tokens N] <image>…`
and the rush MCP tool `contact_sheet` (`{images: [absolute paths], out}`;
it answers with the sheet itself as an image and where it's kept) tile
up to 48 images onto one WebP within the same budget: a grid of as many
columns as makes each image biggest (the images' median shape), each
under a caption of its number and file name (font8x8, twice its size
when cells are 320 px wide or more; a long name loses its middle), one
that can't be read saying so. The guard points an agent there, as a
word beside the read and never a refusal (`hook-nudged`), the first
time 3 image reads are under way at once, and once it has looked at
more than **8** images (as set) since its context last started over,
and again for every 8 more: `context-guard: that's 9 images you've
looked at in this conversation. Each one stays in your context and is
sent again with every request. To look over several, put them on one
contact sheet: mcp__rush__contact_sheet with their paths (or `rush
contact-sheet <image>…` in a shell) gives one image with each captioned
by its file name, for about what one screenshot costs. Read an image
alone when you need its detail.` A read under way 2 minutes is taken as
never finished.

Codex has no hook before a read (rush gives it no `tool_hook`), so none
of this reaches it yet; it can run `rush contact-sheet` and the MCP tool
(`rush mcp-tools`) like any agent.

Measured (`images::tests::measured_on_fixtures`: screenshots drawn by
the test; tokens as the high-resolution tier bills the original, and
the copy as sent):

| image | bytes before | after | tokens before | after | tokens saved |
|---|---|---|---|---|---|
| Retina terminal, 3024×1964 PNG (to 1372×891) | 625,652 | 257,312 | 4,760 | 1,568 | 67% |
| web page, 1920×1080 PNG (to 1456×819) | 184,638 | 149,226 | 2,691 | 1,560 | 42% |
| phone, 1179×2556 PNG (to 723×1568) | 124,644 | 95,022 | 3,956 | 1,456 | 63% |
| photo, 2000×1500 JPEG (to 1270×952) | 413,544 | 91,824 | 3,888 | 1,564 | 60% |
| icon, 128×128 PNG (left alone) | 681 | 681 | 25 | 25 | 0 |

The drawn screenshots are flat colour and bitmap text, which PNG
already packs well, so their bytes fall less than a real screenshot's
would; the tokens are exact either way, as they follow from the sizes.
On a standard-tier model (which cuts every image to 1,568 tokens
itself) the copy saves bytes, not tokens.

**6. No messaging full subagents** (`lane-cap`). Before SendMessage
(Claude Code's own subagents) or `mcp__rush__agent_send` (one rush
started), the guard looks up how many tokens the target's newest request
sent, and past **150k** (as set) refuses: `context-guard: <agent> is at
<N>k context; every resume re-sends all of it. Start a fresh agent with
a short brief instead.` A Claude Code subagent is found by `to`, its
agent id (`<transcript>/subagents/agent-<id>.jsonl`), or the name its
Agent call gave it (`rules::call_named` in the main transcript, then the
run whose `.meta.json` names that call); its tokens are the input, cache
writes and cache reads of the last assistant line in the last 4 MB of its
transcript (`rules::context_tokens`). A rush agent's are its host's
`contextTokens` (`<rush home>/sessions/<id>/info.json`), named by its
`name`. One that can't be found is let through. Logged as `hook-denied`
with `to` and `tokens`.

**7. Subagents that name no model** (`agent-model`). An Agent (or Task)
call with no `model`, of a type that would run on the session's model, is
given `model: "sonnet"`: PreToolUse answers `permissionDecision: allow`
with `updatedInput` (the call's input with the model added) and
`additionalContext` `context-guard: this <type> subagent runs on sonnet,
as the call named no model. Name one (model: "opus") when the work needs
it.` Logged as `hook-model`. Which types (`hook::agent_type`): Claude
Code's general-purpose, Plan and claude, no type at all, and a definition
in `<cwd>/.claude/agents/<type>.md`, `<claude dir>/agents/<type>.md` or a
plugin's `<claude dir>/plugins/cache/*/<plugin>/*/agents/<name>.md` with
no `model:` of its own (or `inherit`); a plugin's type whose definition
isn't found counts too. Left alone: opus, opus-1m, fable, sonnet, haiku
and Explore, a definition that names its model, and any other type
(rush's other makers' models, answered by rush), and every call while
your settings have a deny or ask rule about `Agent` or `Task` (an allow
would pass it by). The runaway guard's refusal of a new agent comes
first (`gate_hook`).

### A task list left behind (Rust-only)

Agents make a task list and then work on without it: several tasks "in
progress" for an hour, done ones never marked. Claude Code's own
reminder (a system-reminder after the task tools go unused a while)
names no task and says it may be ignored, and it is; nothing brings the
list back after a compaction either. rush's host watches the session's
own tool calls (rush-host `taskwatch.rs`, `Watch::saw`: TodoWrite and
any harness's plan call for the whole list, TaskCreate and TaskUpdate
for one task, a subagent's calls left out) and, 25 calls after the list
was last written or read (`AFTER`) with anything in it not done, tells
the agent once, as a notice at its next tool call (the inbox, so only a
harness that takes rush's notices): what the list still says it is in
the middle of, by name and id, or that nothing is in progress and how
many aren't done; and that the user reads the list. It says so again
every 100 calls more (`AGAIN`) while the list stays untouched. A list
all done, or none, is never mentioned. Each notice is a `tasks-stale`
event for `rush why`. The prompt's words on the task list are unchanged
(they are cached). Not yet: the open tasks given back after a
compaction; a turn that ends with tasks still in progress.

### A task list grown long (Rust-only)

Claude Code's own reminder repeats the whole task list, a line a task,
finished ones too, once 10 requests have gone by without a task tool. An
agent kept for weeks that never deletes a task pays for all of them each
time: one with 618 tasks, 444 finished, was sent about 100,000 characters
96 times in a day. rush deletes nothing. Once the list is over 50 tasks
(`taskwatch::LONG`) with at least 10 finished (`FINISHED`), it tells the
agent, as a notice at the call it is making (the inbox: appended to that
call's result, so it costs no turn and the cached conversation before it
stays), how many there are, to set the finished ones to deleted with
TaskUpdate, and to delete a task when it's finished from then on. A long
list of open work isn't mentioned. It is told once
(`taskwatch::Watch::long`), and again only when 50 more have finished
(`MORE`, from the fewest there were since) or the list was at 50 or under
in between; what it was told is in work.json, so a new host doesn't tell
it again. Each notice is a `tasks-long` event.

The list is counted from Claude Code's files (`rush-claude`
`tasklist.rs`: the config folder's `tasks/<session id>/`, a JSON file a
task, which the reminder reads afresh each time) and not from the calls
the host hears: a Code Mode script's calls don't reach it. It's counted
at a tool call of the main conversation, at most every 5 minutes. Subagents
share their session's list, so only the session is told. No other harness
keeps such a list (`Conn::task_counts` is None).

### What rush adds to an agent's context, word for word (Rust-only)

A provider caches the prompt in order: tools, system prompt, then the
conversation. A part that changes makes everything after it be written
again (1.25× or 2× the input price, against 0.1× for a read). The cached
parts are built as an agent's program starts (a new session, a wake from
sleep, a move to another account or build, a retry), so they must come
out the same word for word every time for the same session. Text added at
the end of the conversation (a tool's result, a hook's context, a
message) can't change what came before it, so times and counts there are
fine.

The cached parts, and what's done to keep them stable:

- **The system prompt rush adds** (`server::system_prompt`): constants
  (the task list, scratch folder, decisions, shell boxes, formatting for
  a harness that isn't Claude Code, the agents note), then the session's own prompt, then the parts a setting or a
  move changes, last: views (Settings), the feed (Settings), the
  worktree note (`workspace_note`). It reads no clock and no state;
  `system_prompt_is_word_for_word_stable` builds it twice and with each
  changing part on and off and checks the rest stays put.
- **spawn_agent's list of agents** (its tool description, always loaded)
  and **Pi's list of agents in its prompt** (`agents_prompt`): no longer
  say whether each is signed in ("Not available right now", "availability
  unverified, so don't run it"). Sign-ins come and go between starts;
  spawn_agent says "needs its account checked" when it's called, in the
  turn. `cached_parts_ignore_sign_ins` builds each with every agent
  signed in and with none, byte for byte the same.
- **The session's own subagent types** (`--agents`, `own_def`): no
  longer left out while signed out; the session runs them on its own
  sign-in.
- Still able to change between starts, by what you do: which agents and
  models Models › Config allows, programs installed or removed, a
  model list a harness keeps (Codex's cache, `ollama list`, an
  Antigravity snapshot older than a day), turning views or the feed on
  or off, a session moved to another worktree. JSON maps are written in
  key order (serde_json without `preserve_order`; `agent_defs` is a
  BTreeMap), so no part depends on a hash map's order.

At the end of the conversation (fine as they are): the inbox's
messages and rush's notices (`inbox.rs` `TELL_NOTE`, `NOTICE_NOTE`: a
view clicked, views gone stale, a stuck command stopped, the gate
stopping or pausing a run, a task list stale or long), reminders (their id and times), the away
check-in, long background tasks, a child agent's answer, revive, retry
and limit messages, pull request news, rush's own tools'
results (show, view, spawn_agent, agent_result, remind, contact_sheet), the gate's
waiting line in a command's output, and the hooks' refusals (runaway
guard, search guard, watch, context guard), squeezed output, and the
context guard's words beside an image read (a smaller copy, a contact
sheet).

### Every harness told and drawn as Claude Code is (Rust-only)

What rush tells an agent, and how its conversation is drawn, are the same
whichever harness runs it. The host builds one system prompt for every
session (`server::system_prompt`); each harness takes it by the channel
it reads:

| harness | where rush's prompt goes |
|---|---|
| Claude Code (and providers riding it) | `--append-system-prompt`, every start |
| Codex | the thread's `developerInstructions`: `thread/start`, `thread/resume` and `thread/fork` alike |
| ACP agents (Kimi, Copilot, Gemini, Grok, OpenCode, Vibe, dsh) | no system prompt in ACP (Kimi Code's `session/new` takes none; its `--agent-file` can't be combined with a resume): atop the first message of a new session, in `<system-reminder>`, which the conversation strips from what you said; a resume finds it in the agent's own history |

Claude Code's own prompt says how to write for its terminal (short,
GitHub-flavored Markdown in a monospace font, no emojis, `file:line`).
Codex's base instructions are written for an app (Mermaid, interactive
visuals, file links as `[app.py](/abs/app.py:12)`), so a watched session
whose program isn't Claude Code (`!reads_as_claude`, not headless) is
given rush's own part, after the shell boxes, `server::FORMAT_PROMPT`,
word for word:

> rush draws your replies in a terminal, in a monospace font, as
> GitHub-flavored Markdown (CommonMark): headings, lists, tables, links
> and fenced code blocks, each fence naming its language. Keep replies
> short and to the point. No emojis unless the user asks. Name code as
> `path/to/file.rs:42`, or link it as [file.rs](/abs/path/file.rs:42),
> which opens the file. rush draws no Mermaid, HTML, LaTeX or
> interactive visuals: for a diagram, a layout or a tree, use rush's show
> tool where you have it, else a plain ```text block; use a table to
> compare.

`server/prompt_tests.rs` starts a Claude Code, a Codex and a Kimi
session and checks each is told the task list, scratch folder,
decisions, shell boxes and views, the formatting part only where its
program isn't Claude Code, and Kimi's atop its first message once;
rush-codex's `rushs_prompt_is_the_threads_developer_instructions`
checks all three thread methods carry it.

Drawn the same (each of these Go dropped):

- **Codex's rollouts read back whole.** A turn with items is read from
  its items alone, and `McpToolCall`, `SubAgentActivity` and
  `CollabAgentToolCall` items were `Other`, so a session read back lost
  every MCP call (rush's view, show, spawn_agent, contact_sheet), every
  subagent it started and every wait on one. They are read as the
  app-server's `mcpToolCall`, `subAgentActivity` and
  `collabAgentToolCall` (`rollout_thread_item`; snake_case tool names
  made camelCase), drawn as a live session's are; a subagent's
  `completed` is no step, as live.
- **Images a tool gave back** come after its result in one message, as
  Claude Code's tool results carry theirs, so they're drawn under its
  step: an MCP tool's image content and a dynamic tool's input images in
  Codex (`items::images_of`, live and read back), an ACP tool call's
  image content (`update::result_images`).
- **File links with a line.** `[app.py](/abs/app.py:12)`, `:12:3`,
  `#L12-L20` and Codex's `[My Report.md](</abs/My Project/My
  Report.md:3>)` (spaces allowed inside `<…>` only) open the file
  (`markdown::link_target`); the line was part of the path, so the link
  opened nothing.

Not yet the same: an ACP agent's own compaction can summarise its first
message away, and with it rush's prompt, as Claude Code's and Codex's
system prompts never are; ACP sends no compaction rush could follow
with the prompt again. Codex's `commentary` messages are drawn as any
text, as Claude Code's between steps are; Codex folds them away once its
final answer comes.

## Emeritus: handing over near the end of a context (Rust-only)

docs/emeritus.md has it whole. Off until `emeritus.on`. The host owns the
trigger: past `emeritus.tokens` (300k) or `emeritus.percent` (70%) of the
model's window, whichever is smaller, one rule for main agents and
subagents, it nudges the agent once at a turn's end while its prompt cache
is warm (a rush-hosted subagent: when new work comes to it, the work
waiting behind the nudge). The agent writes a baton and calls `retire`;
at its turn's end the host freezes it, appends the git facts, starts a
successor on A's folder, model, mode and account, and commits once the
successor's first request is back: the session's config says it's
retired (terminal at spawn, ensure, the host's start and every op), what
it started and what was owed to it move to the successor, and the
handover goes to the Efficiency event log. A successor that can't start
is retired instead and the session carries on, told why. Each step is
journalled in `handover.json` and settled at the next start if a host is
cut short. Nothing you type is passed on: it's refused with the
successor's id. Claude Code's and Codex's own in-process subagents are out
of reach: rush doesn't own their lifecycle.

At most `emeritus.depth` (3) handovers in a row: a session that far down
its chain isn't nudged, and is marked capped once. An agent started while
Emeritus was off isn't nudged until its next start lists `retire`: a
running agent's tools are never changed, as that rewrites its whole
prompt cache. The settings are on Settings › Usage › Emeritus. In the
UI, rush_convo::emeritus reads its words back so the nudge, the notes and
a successor's start are rush's lines and the retire call a row with its
baton drawn as Markdown; a retired session's box is read-only, enter
opening its successor; the list folds a session retired over ten minutes
ago into its successor's row (rush_fleet's fold_retired), which shows
`↻n`; the successor's card names its predecessor, alt+o opening it. The
handover event carries both conversations (`fromSession`, `toSession`)
and `cwd`.

## A message goes where it was typed (differs from Go)

Go asked "Looks meant for … ?" before sending a message whose words
matched another live session's name or newest commits
(rushmode.go:4722 askMisdirected, misdirect.go). The guess was wrong far
more often than right, and saying yes sent the message to a session you
weren't looking at, so it seemed lost. rush sends every message to the
session it was typed in and never asks; the module is gone.

## Panics

Release builds unwind (`panic = "unwind"`), so one thread's panic ends
that thread, not rush: the host contains a panic in one session's thread
and the rest carry on. Threads whose work must outlive a panic catch it
(`catch_unwind` in rush-state's write-behind saves and rush-gh's PR
reads). The terminal is given back only when the UI thread panics; a
worker's panic is kept and printed once the terminal is given back
(rush-draw's term.rs), so it never scribbles over the screen.

## Menu bar

`rush-menubar` is Go's internal/menubar. The app is rush itself drawn
with AppKit through objc2 (Go's is Swift, compiled on the Mac): the
bundle at `<rush folder>/menubar/rush.app` holds a copy of the rush binary
as its program, so building it needs no compiler. The binary's main asks
`rush_menubar::bundled()` first and, when true, runs `app_main()`;
`rush menubar [off|feed]` is `rush_menubar::cli`. The app and its feed
speak Go's lines (`wire`), and the feed answers sessions through their
host's socket as Go's does, so either rush's app runs either rush's feed.
The feed waits on files (fswait), the app's ops and limits' readings
instead of Go's two-second tick: it reads again every two seconds only
while an agent works, asks for limits once a minute only while one is
live, and reads at most every two seconds however many files change.
The app's only timer is the icon's, while an agent works. It reads what
it can of the fleet today (`source::FleetSource`); hosted sessions, the
logins' own refresh and the fleet's accounts come with those modules.

A click on a notification, or an agent in the menu, comes back to the
rush already open: the view marks itself open in its terminal
(`rush_menubar::here`, held by the binary's main for the view's life,
not over SSH), the app leaves the agent's key in `open/<pid>.goto` and
brings that terminal forward, and the view opens the agent
(`session_core::menubar_jump`). Go read the key only with each reading
of the list; ours reads only when the list changes, so the view reads
the key again when its window comes back into focus. Each open rush also
leaves its terminal device (`open/<pid>.tty`, Rust-only): Terminal
Decline is asked for that tab with `decline://focus?tty=/dev/ttysN`;
other terminals, or a Decline that doesn't take the URL, are brought
forward as an app (`open -b`), which shows their front window, not
always the tab rush is in.

## Codex's approvals (Rust-only)

Codex asked about the same things again and again (87 asks in two
weeks of the user's sessions). Three causes, three fixes, in
`rush-codex` (`conn.rs`, `grants.rs`):

- Rush offered only "Yes, for this session", which Codex matches to the
  exact command, so a script piped in is new each time. When Codex
  proposes a rule (`proposedExecpolicyAmendment`, or a website in
  `proposedNetworkPolicyAmendments`) it's the first AllowAlways option,
  so rush's "always" keeps it: Codex writes it to its rules and asks no
  more, in any session.
- Codex keeps a session's yeses in the app-server's memory, which a
  session put to sleep and woken loses. Rush keeps them per thread in
  `<rush>/codex/granted/<thread>.json` (the command and folder, the
  folder to write to, or the permissions) and answers the same ask yes
  again, unasked.
- Rush's own commands (`rush feed`, `rush watch`, …) need its folders
  and socket, outside Codex's sandbox: each start writes
  `<CODEX_HOME>/rules/rush.rules`, a `prefix_rule` that allows `rush`.

What a turn asked ends with the turn: on the main thread's
`turn/completed` each of its open asks is an `ApprovalCancelled` before
the `TurnEnd`. Codex takes no answer to them after, and left open they
kept the host "working" past the turn's end (2026-11-11: a three-hour
turn stopped with an approval open left the host waiting on nothing,
every `rush queue send` stopping a turn that no longer ran).

## Background tasks an earlier turn left (Rust-only)

Codex says a command ended only as its item completing. A command still
running when its turn is interrupted gets no such word: Codex aborts the
call ("aborted by user") and the item never completes. Rush used to move
it to the background at `turn/completed`, where it stayed for good
(2026-11-12: two execs, a `node` check and a `cat >> NOTES.md` heredoc,
listed for 35 hours; the session "working" in the list, and the host's
check-ins waking the agent to ask about them every few hours, its
subagent row spinning while it answered). Now an interrupted turn's
unfinished commands end with it (`State::abandon`); one already in the
background (its call returned, the model read on) is a terminal of its
own and stays. Codex's tasks carry Claude Code's kind words
(`local_bash`, `local_agent`), so the list and the check-ins tell its
shells from its subagents.

Whatever the cause, a task an earlier turn left running doesn't make an
idle session working in the list, its row, the Working group or what its
lanes say (`HostInfo::left_running`). That's a shell or monitor (never a subagent or a
workflow, whose ends are always told) that began before the session's
latest turn (`Info.turnBegan`) and has run 30 minutes, the check-in's own
mark. It's a server or a watcher the agent has moved on from, or one
whose end was never told; it stays in the session's own tasks, where it
can be stopped. `subtool::finished` lets the same tasks go when it hands
a subagent's answer back, so the list and `agent_result` agree.

## A turn whose end was never seen (Rust-only)

Claude Code no longer writes `turn_duration`, so a transcript's turn
ends only at the next prompt. Any prompt now closes the live turn, not
only one with words of yours (Go closed only those): a `/compact`'s turn
has its prompt cleared to its cause, and left open it took every later
prompt as said mid-turn, one turn "warming up" for 56 hours. A command's
own output (`<local-command-stdout>`) is no prompt and opens nothing.

The last turn of a transcript is still open until the next prompt. A
live turn quiet past the stall mark (2 minutes) while the session is
between turns (its host asleep, idle or stopped; not hosted, its row not
working) is one whose end the conversation never saw
(`Turn::left_open`): it gets no live line, no stall and no "working ·
time" in the header. A real stall, the host working and the model
silent for 2 minutes, says what to do in the pane's own keys: "esc stops
the turn, then send again" where esc interrupts it (hosted, and the
harness can), and nothing more where nothing does.

## Messages to a working Codex (Rust-only)

Codex takes input mid-turn (`turn/steer`, images as `localImage`
parts), so nothing sent to a working Codex waits behind its turn
(owner, 2026-11-11, after a Codex agent's three-hour turn held every
message typed in its pane). `Adapter::steers` says an agent takes it so
(Codex only); `inbox::steers` asks it for a kind. While such an agent
works, or waits on an answer (blocked), the host puts a message after
what waits and steers all that may go of its queue in at once, as one
message where it can (`steer_queue`, `send_queue`): the user typing in
its pane or its own view, its parent's `agent_send`, and `rush queue
send` alike. It is never stopped for one: `cuts_in` is false for it,
the send-now key steers too, and `queue_send` steers the message named
rather than cutting in. Steered while blocked, the session stays
blocked on its answer and no new turn is counted. What a hold keeps
(yours, the runaway guard's, a handover's, a nudge to hand over) stays
queued as for any agent; what wasn't taken (the app-server didn't
answer) is tried again every 5 s (`STEER_RETRY`).

The queue's two-minute look (`late_queue`, Claude Code's way into a
long turn) no longer gives up: blocked on an answer or held, it looks
again in two minutes while the turn goes on, rather than leaving the
message behind the turn for good. `rush queue send` (plugind's
`queued`) gives the host 5 s from its op; one the host took but still
holds, its turn being stopped for it, isn't failed.

The sender is told what happened. `Hosts::send_images_to` says whether
a message waits in the queue or went in; a spawned agent's box says
"into its turn now" for Codex, "it goes into its turn within 2 minutes"
for Claude Code (the old "when its turn ends" was wrong: the two-minute
look hands it in), and one left waiting as a warning (`STEER_WAITS`,
yellow, flashed as a failure). `agent_send` asks the host
(`client::deliver_how`) and, when the message waits, tells the parent
why in its result (`subtool::stuck_behind`): held by the user, held by
the runaway guard, a turn that can't take it (Kimi), not taken yet, or
Claude Code's two minutes.

Images sent a spawned agent from its box go as images, for Codex and
Claude Code alike (`sending::take_images` on the box's `[image: path]`
tags, then `Hosts::send_images_to`); before, they went as words naming
the file, which Codex never opened. While that box has the keys its
edge and prompt are the queue's lavender (`QUEUE`), not the session's
orange, and its top edge reads "to <subagent> · the subagent, not the
main session", so a message typed there is never taken for the main
session's.

## Open files

The binary raises its soft limit on open files to the most allowed
(`kern.maxfilesperproc` on macOS) at startup, as Go's runtime does:
launchd starts programs at 256, and each watched folder and transcript
is a descriptor. Discovery watches folders of many through FSEvents
(Threads), so the list on a home of 1,200 sessions holds 42 open files,
not 1,391.

## Each rush home keeps its own sign-ins (Rust-only)

rush keeps the sign-ins of logins not in use, and providers' API keys,
in its vault (rush-state `vault.rs`): the login keychain on macOS, files
under `<home>/logins` elsewhere. Every provider goes through it
(`rush_state::vault()`), so the rule below holds for all of them.

- The normal rush home, `~/.config/rush` (or `~/.config/agtop` while
  that one is in use) of the user this runs as, keeps the keychain
  service `rush-login`, as Go and every earlier rush did: nothing is
  signed in again. A RUSH_HOME naming that same folder (a plugin, the
  remote service, a link to it) is the normal home too: homes are
  compared by canonical path. "The user" is the password file's home,
  not HOME, as the keychain is the account's whatever HOME says.
- Any other home has its own service, `rush-login-` and 8 hex of a
  SHA-256 of its canonical path (`vault::service_for`), which starts
  empty. Off macOS the files were per home already.
- So a copy of the user's rush home (a test, a trial run) never reads,
  renews or hands out the normal home's sign-ins: a login's home it
  makes is filled only from its own store, and with nothing there it
  says "rush has no sign-in for X; sign in to it again". Each login
  home still has the keychain item Claude Code names for it
  (`Claude Code-credentials-<hash>`), made by Claude Code's own rule.
- Who sets RUSH_HOME for their real rush sees, there, the logins in its
  config.json with no sign-ins behind them, and API keys rush kept
  (keys in their variables still work): sign in again in Settings ›
  Providers (`r` on a login signs in to it again, `l` adds another), and
  put API keys in again there. There is no import from the normal home on purpose: a
  sign-in copied to two stores is renewed by both, and the first renewal
  ends the other copy, which is what this keeps from happening.
- `rush serve` runs unattended, and security(1) opens a
  window and waits when the login keychain is locked or there is none
  (a HOME without one, over SSH). So serve asks `Keys::opens_silently`
  first, which asks the Security framework and never opens one, and keeps
  its token in `remote-token` until the keychain opens without.
- In a test (`rush_core::sandbox` active) `vault::keychain` is a map in
  the process, so tests exercise the keychain path without the real
  keychain. `keychain::set_pretend` has it refuse to open, as over SSH.

### A Mac whose Keychain won't open (Rust-only)

Over SSH, or on a Mac nobody has unlocked, macOS refuses programs the
login keychain (security(1) ends on 36, or 195 for a save). Claude Code then keeps a sign-in
in `<config dir>/.credentials.json`; rush looked only in the keychain, so
an account signed in to there was "not signed in" and never added.

- Measured on Claude Code 2.1.357: it writes to the keychain and removes
  the file, or writes the file when the keychain refuses; it reads the
  keychain's item over the file whenever it can read it. `login.rs`
  `read_creds`/`write_creds` keep to that order, except that a sign-in
  that's only in the file stays in it: rush serve can often open the
  keychain where an SSH session can't, and its refresh would take the
  sign-in out of the session's reach.
- The vault keeps a Claude sign-in the keychain refuses in
  `<home>/logins/<id>.json` (0600, folder 0700), and goes on keeping it
  there, so every session reads the same one. With a copy in each, the
  one whose token runs out later counts; `keep` never replaces a newer
  one with an older. Where the keychain opens nothing is written to a
  file. Another failure than a refusal does this only for a sign-in
  Claude Code has in a file itself, as it writes its file on any.
- Claude Code run where the keychain opens still moves its folder's file
  into it when it refreshes. SSH sessions get the sign-in back from the
  vault at the next switch or renewal.
- "Won't open" is said as such (`keychain::is_shut`,
  `OauthError::KeychainShut`), not as "rush has no sign-in": signing in
  again there is what puts it right. A sign-in Claude Code made but rush
  couldn't keep leaves its `signin-<hex>` folder, which the error names.
- API keys, machines' tokens and Codex's accounts go through `Keys` itself
  and aren't kept in files this way.

## Several rushes, one config.json (Rust-only)

A save writes the settings this rush changed (`Store::changes`), not its
whole copy, and another's change stays "from outside" until it's taken in,
whoever here reads the file first. Before, one rush saving its settings
could drop the account another had just added.

## Tests never reach the real home

Every crate's tests link `rush-testenv` (`rush_testenv::sandboxed!()` at
the crate root and atop each integration test). Its constructor runs
before any test and moves the whole process, every thread and child
included, into `/tmp/rush-test-<pid>-N`: HOME, RUSH_HOME, RUSH_CACHE,
XDG_*, CLAUDE_CONFIG_DIR, CODEX_HOME and TMPDIR inside it; PATH an empty
bin folder and `/usr/bin:/bin:/usr/sbin:/sbin`; every variable naming a
live session, host, socket or plugin dropped. `rush_core::sandbox` arms
the tripwires: in a test, rush's folder, its cache, the events log or a
host's socket resolving under the real home panics; agent programs
aren't looked for in `/opt/homebrew/bin`; `rush_sys::proc::kill` and
`kill_group` refuse anything the test didn't start. pid 1 and below
(init, -1 = every process, 0 = this group) are refused always, test or
not. A thread's own rush folder (`set_thread_dir`) still keeps tests
apart from each other; the sandbox keeps them all from the user's.

To check, run the tests under `sandbox-exec` with `tools/rush-tests.sb`
(through `tools/sbtest.sh cargo test -p <crate>`), a profile that denies
writes to the real `~/.config`, `~/.claude`, `~/.codex`,
`~/Library/Caches/{agtop,rush}`, unix-socket connects there and to Claude
Code's daemon for the real `~/.claude`, exec of the
user's claude, codex and rush, the keychain, and signals outside the sandbox: any
denial shows in `log show --predicate 'sender == "Sandbox"'`. The profile
needs `-D CLAUDE_DAEMON` and `-D CLAUDE_DAEMON_REAL` (sbtest.sh passes them). Under it,
these tests fail for the sandbox's own reasons (it won't run setuid `ps`
nor set a setuid bit):

- rush-sys `script::tests::breakpoint`
- rush-sys `actions::tests::signal_tree_pauses_and_resumes`
- rush-gate `watch::tests::watch_pauses_the_newest`
- rush-plugin `digest_is_gos`

Run rush-sys's process tests and rush-gate's watch test outside it.
rush-sys `actions::tests::end_tree_returns_once_the_tree_has_gone` passes
in it.

## Parity oracles

Go rush is gone from the tree; its last version is the `go-final` tag
(`git worktree add ../rush-go go-final` to run the Go side below).

- Agent list: Go `rush --dump` prints each agent as
  `ID State Name CPU Mem Cost Elapsed Age`; Rust `rush --dump` prints the
  same, so the two diff.
- Screens: Go `rush --render WxH [keys]` prints one frame; so does Rust.
- Conversation: Go `RUSH_DUMP=<file> go test ./internal/convo -run TestDump`
  writes every rendered line at widths 20/60/120/250; the Rust tests render
  the same transcripts and compare text.

## Performance testing

- `cargo bench -p rush-convo`: apply events, open a large transcript cold,
  warm frame of a 3,000-turn conversation, incremental tail.
- `cargo bench -p rush-claude`: spend scan, preview read.
- `cargo bench -p rush-convo --bench jobs`: the dock's scan of a
  session's tasks for each run it shows, each frame, with
  `Session::job_kind` as it is and as it was (the call looked up for
  every task).
- `cargo test -p rush-ui --test threads`: the headless view's threads,
  and an idle minute's wakes and frames ("Threads").
- `cargo bench -p rush-convo --bench search` (RUSH_BENCH_TRANSCRIPT=<a
  transcript>): an open conversation searched as the command bar does on
  each key, letter by letter: Session::search's instructions per key and
  a digest of its hits, then Session::search_top (the bar's This session
  and This chat: only the hits a section shows, with a memo kept from key
  to key and a vocabulary of the words typos are looked for among, made
  on another thread as the bar opens) checked hit for hit against it.
- A run followed while it writes (Rust-only): the Subagents tab's picked
  run woke a reading of every run on each write, many a second
  (rush-ui-session-core `subfollow.rs`); now what it writes in the next
  150 ms comes in one reading. A run read whole for the UI (an agent
  rush hosted for the session, or every run while Changes is open) was
  read again on every write, and as the UI holds the last reading each
  one copied the whole conversation first; it's now read again once a
  second at most (`subs.rs` FULL_EVERY). A transcript's tail reads into
  a buffer the size of what it gained rather than 64 KB a time, a list
  of runs no longer copies each run's meta twice to list it, and the
  pages of runs let go are given back to the system. `cargo bench -p
  rush-convo --bench follow` (a run of 2,642 lines, 18 MiB, written ten
  a second, 2026-11-02): read on each write 233 → 84 MiB allocated in
  36,866 allocations; read whole and shared each write 6,280,862
  allocations and 2,011 MiB, once a second 661,372 and 303 MiB.
- Codex's past threads listed (Rust-only, 2026-11-20): a rush view up
  19 hours sat at 110-120% CPU in `rush_codex::discover::Heads`. Each
  rush-hosted Codex run a session spawned had its transcript looked up
  (rush `hosted.rs` hosted_transcript: Codex has no transcript_path, so
  its `live` and `past` are searched) on every hosted-runs reading, every
  SPAWN_EVERY (2 s) while the session is busy, and every `past` walked
  all of `sessions/`, stat'd every rollout under one lock each, spawned
  up to 8 threads to do it, and read session_index.jsonl again. The heads
  were kept (by path, time and size), so no rollout was read twice; the
  walk itself was the cost, times the runs, times the ticks. Now, as
  rush-claude keeps Claude's, a profile's listing is kept and given as
  it was for PAST_EVERY (15 s), or until `Discoverer::changed` names
  something under its home; listed again, only rollouts new or changed
  since are read (threads only for those), heads of rollouts gone are
  forgotten, and the index is read again only when it changed.
  `Codex::past_reads` counts what is read. `cargo bench -p rush-codex
  --bench past` (3,000 rollouts in 100 day folders, footprint job,
  macos-latest, 2026-11-20): asked again 18.6 → 0.91 ms (a copy of the
  listing kept); told of a change, then asked, 26.9 → 22.3 ms, reading
  no rollout; cold 44 → 51 ms, the same within the runner's noise. A
  quiet minute was some 30 listings per hosted Codex run; it is now 4 at
  most a profile, each reading only what changed.
  2026-11-23, a sample of a view up 25 hours (1 ms, 1,812 samples a
  thread): the same lookup was still 739 of one `rush-later` thread's
  1,812 samples, 41% of a core, 318 in `fstatat` under `live` (never
  kept: seven day folders listed, sorted and stat'd each time), 234
  listing them and 53 copying `past`'s kept listing; the UI thread sat
  93% in its wait. `hosted_transcript` now keeps where it found each
  session (by kind, account and session id; checked with one `exists`),
  and one found nowhere isn't looked for again for 10 s, so `live` and
  `past` are walked once a hosted run, not every 2 s. Not measured
  after: the sampled process was gone.
- A drawn run's text (`rush_core::text::Span::text`) is a
  `CompactString` (Rust-only): up to 24 bytes held in place, so a glyph,
  a word or a time is made and copied without the heap, and a turn's
  memoized rows copied into a frame copy only their longer runs.
  2026-11-02, the render bench (300 turns, w120): a warm frame 116 → 75
  allocations, a cold frame at the end 1,775 → 1,396, laying out all
  turns 249,038 → 203,859 (3,000 turns 3.39 → 2.94 million), time and
  rows kept the same; the frame bench's Agents list 3,321 → 2,522
  allocations a frame, a key then the frame 3,702 → 2,897, with ctrl+k's
  bar open 5,504 → 3,814. What a warm frame still makes is the live
  turn drawn again for its clock: each new line's list of runs, the
  memoized rows' lists, and the times it formats.
- `cargo bench -p rush-ui --bench frame` (under `tools/sbtest.sh`): a frame
  of the Agents list, 300 agents at 160x48 — its rows, painted, and a key
  then the frame — in µs, instructions, bytes and allocations per frame.
  Then the same with ctrl+k's bar open over it. `-- profile` draws the
  list for 20 s instead, for `sample`; `-- profile-bar` the bar.
- A conversation keeps what's drawn, not what was sent: a step's
  structured result only for the keys something reads
  (`rush_convo::model::RESULT_KEYS`; no file contents, shell streams or
  MCP screenshots), and a shell's streams once when its output is them
  run together. The 125 MB "Scoping Trace Sharing" transcript read whole
  retains 12.7 MiB (30.2 before, 2026-10-30); its open TUI's footprint
  went 231-255 → 185-197 MB (the list and ctrl+k's held searches are
  most of the rest). ctrl+k lets go of what it held on Go's two-minute
  timer, not at the next search: 2-4 minutes after it, the live heap
  falls 124 → 79 MiB and the footprint 180 → 125 MB. A long
  conversation closed or replaced is freed on a thread of its own and
  its pages given back (`rush_sys::mem::let_go`).
- The open bench also counts allocations made and still held, splits the
  retained heap (steps, calls, raw input, output, turns, requests), prints
  the hot types' sizes, and reads the transcript's subagent runs whole as
  the session view's subagents reader does. Measured 2026-11-02, before →
  after the data-layout changes: Item 56 → 40 B; the 119 MiB transcript
  makes 244,187 → 235,155 allocations and keeps 44,628 → 41,487 of them
  (12.7 → 12.6 MiB); the 19.5 MiB one 61,608 → 59,801 and 11,428 → 10,821.
  Its subagent runs are the bigger part: 45 runs retain 20.4 MiB, another
  session's 221 runs 82 MiB, so the reader lets go of a run once its numbers
  aren't followed (rush-ui-session-core `subs.rs`).
- A step's call id is held once, in the step (Rust-only, rush-convo
  `model/byid.rs`): its call's copy is taken into it, and the index of
  steps by id holds each step's number only, finding it by the id the
  step holds. 2026-11-02: the 119 MiB transcript 12.6 → 12.3 MiB, its
  allocations kept 41,499 → 35,581 and made 235,169 → 229,251; the
  68 MiB one 9.7 → 9.5 MiB and 32,823 → 28,189 kept.
- A Claude Code call's input is held once (Rust-only, rush-convo
  `model/lean.rs`): its raw JSON says again what rush read from it (the
  command, a file's contents, an edit's old and new text, the prompt),
  so the step keeps the JSON with each such string cut out, a byte no
  JSON text holds in its place naming the call's field that goes there,
  and puts it back together when asked (`Step::input_json`, now a Cow;
  `Step::input_len` for its length without it). A string is cut only
  where the field written as serde_json writes it is the very bytes the
  agent sent, so what's put back is the JSON as sent. 2026-11-02: the
  119 MiB transcript 12.3 → 10.6 MiB (raw input held 1.9 → 0.0 MiB, the
  allocations kept the same), reading it 196 → 205 ms and 229,251 →
  237,647 allocations made; the 68 MiB one 9.5 → 8.0 MiB, 120 → 125 ms.
- A followed run's numbers (Rust-only, rush-ui-session-core `subs.rs`
  `follow_run`): the reader reads a run's transcript whole, works out its
  numbers (the row's words, steps, times, tokens and cost), and keeps its
  conversation read on only while the run works (written in the last
  90 s, or a call of its out). A quiet one keeps its numbers, its
  transcript's size and its calls' ids hashed (for which background
  tasks it started); it's read whole again only once it grows. The run
  picked in the Subagents tab is read whole on its own, and let go when
  unpicked. The open bench's "followed as the reader keeps them", with
  every run followed (the Subagents tab open), 2026-11-02: the 119 MiB
  transcript's 45 runs 20.4 → 0.43 MiB (one written lately, kept read
  on), 1,103 allocations kept; the 221 runs 82.0 → 0.19 MiB in 1,527,
  a peak of 2.7 MiB while reading.
- A session out of sight lets go of its runs (Rust-only; Go keeps every
  hostConn for the life of the process; rush-ui-session-core
  `evict.rs`, `subs.rs` `Runs::evict`). A session's side (`Core::conns`)
  was never dropped, and with it what it had read of its runs: each
  agent rush hosted for it, read whole while it shows (`Runs::full`,
  shared with the reader), every subagent run read whole once Changes
  was opened (kept after Changes closed), and the runs read on for their
  numbers while working, frozen as they were once the session was left
  (the reader reads only for the session shown). Measured with `cargo
  bench -p rush-ui --bench sessmem` (a counting allocator's live bytes;
  2026-11-23, Apple silicon): 30 sessions opened in turn, 5 of them
  5,000 turns with 30 hosted agents and 40 subagents each (two opening
  Changes), 25 of 40 turns with 2 hosted agents; each hosted agent or
  subagent 150 reads of 2 KB, 0.5 MiB read whole; a 5,000-turn session
  19.1 MiB read whole (one view's, bounded: the open one, the one beside
  the list, pinned tiles, the read-ahead's one). Back on the list, 267.2
  MiB held: the 280 runs read whole 150.8, the runs read on 107.9 (every
  run counts as working there: the files are newer than the model's
  clock), the rest 8.6 (4.2 of it the 30 sessions' sides). Now a sweep
  on each reading of the list notes the sessions shown and, of those
  out of sight for `EVICT_AFTER` (5 minutes: going back and forth
  between a few sessions comes back sooner, and a session with dozens
  of hosted agents takes a second or more to read them again), lets go
  of the runs read whole or read on, and the process table: 267.2 → 8.6
  MiB. What stays is what no transcript gives back: the draft in the
  box, the outbox and queue, the picks, the views, the runs' numbers and
  rows, and the run open on the page (`Runs::detail`, one a session,
  kept with its scroll). Not while a read of its runs is out. Opened
  again, every run due whole and not held is read at once, and runs read
  whole for Changes before are read whole again (`Runs::full_again`), so
  the conversation draws its hosted agents and Changes counts their edits
  as before (`tests_evict.rs`).
- `cargo bench -p rush-host --bench list` (`RUSH_REAL=1` for this home,
  read only; its lister follows, never reviving a host): the list's
  loader and a reading of it, the rows' and the loader's retained heap
  and allocations, and the row types' sizes. `RUSH_BENCH_PAUSE=1` holds
  it open for `heap` and `malloc_history`. Measured 2026-11-02 on a home
  of 774 rows, the loader alone retains 23.2 MiB in 175,376 allocations
  before, 16.6 MiB in 127,607 after: Agent 1616 → 1280 B (its PR and
  workspace boxed), Totals 480 → 448 B and Spend 320 → 304 B with their
  model and folder names shared (`rush_core::name::Name`: 16 bytes, a
  static str for the tool, role, level and media-type words known ahead,
  one shared copy for the rest) 23.2 → 21.0 MiB; the host lister keeping
  each session not awake as its HostInfo only, not its Info as well,
  21.0 → 18.0 MiB and 156,080 → 132,197 allocations; a Name in 16 bytes
  rather than 24, 18.0 → 17.8 MiB; the spend scanner holding each
  transcript's path once, 17.8 → 16.6 MiB and 132,091 → 127,607
  allocations. The subagent runs' follower (rush-claude `subruns.rs`)
  keeping each run once, in its meta files' order, by its id (the meta
  file's path made from it when it's read, not held beside it as its
  key and in the list), and no longer copying the list on every look:
  16.6 → 14.5 MiB and 127,680 → 120,318 allocations kept; a reading
  makes 78,768 → 60,326. The spend scanner keeping, of a transcript
  whose session isn't live, its stored price alone (the cost cache's
  totals: what it cost, and how far it was read and how big it was then),
  not its files' list and sizes as well: a scan looks at its files only
  when its transcript or its subagents' folders changed, then each whose
  size isn't the one stored is read on from where it was, and the stored
  prices are never dropped. The bench's figures with a second scan timed
  (the list makes one each reading): loader 14.5 → 13.7 MiB and 120,449
  → 117,121 allocations kept; the first scan 45 → 40 ms, a scan again
  7.8 → 5.9 ms. The loader's memo of idle rush sessions' rows (rush-fleet
  `IdleRow`) checking what a row was made from by a fingerprint of it,
  not by its profile, session, folder and state held again beside the
  row: 13.7 → 13.4 MiB and 117,209 → 110,184 allocations kept. The rows
  themselves are the rest of it (about 2.3 KiB a row).
- UI stalls (Rust-only, rush-ui-base `frame/uistall.rs`): every key,
  click, message, tick and frame the loop hands the model is timed (an
  Instant pair a turn); one that holds the UI thread past 25 ms is
  logged to rush's events log as kind `ui-stall`, with `phase`
  (key/mouse/msg/tick/draw), `what` (the key's name, a letter typed being
  `char`; the message's kind; `frame`), `piece` (the function whose
  `Model::later` apply or `Model::after` timer took longest that turn, or
  the part of the frame that did: header, list, conversation, dock, runs,
  changes…; one inside another is counted out of it) and `pieceMs`,
  `open` (the session open), `ms`, and `cpu`: how many of those ms the
  thread worked, the rest being a wait for a core or the disk (it was a
  wait in most of them until the screen had a priority of its own, see
  "Threads"). Ten lines in a burst, then one
  each 6 s; the stalls not logged are counted in the next line's
  `dropped`. The live UI's numbers: `rush events -k ui-stall --since 1h`.
  The Network sheet counts them and names the longest.
- Footprint: `/usr/bin/footprint -p <pid>` idle on the list, and with the
  largest transcript under `~/.claude/projects` open; side by side with Go.
- Idle: `top -l` CPU and wakeups over 60 s with nothing changing.
- `rush --soak [30s] [200x50]`, as Go's: the whole view run with no
  terminal, then CPU, max RSS and what reached the screen. Rust draws into
  memory and counts the rows that changed each frame as the bytes a
  terminal would get, so its "terminal" line is near Go's, not equal; it
  prints threads where Go prints goroutines, and has no heap or GC lines.
  Run it against a throwaway HOME under `tools/sbtest.sh` when testing.
- Timing log (Rust-only, off by default): `RUSH_PERF_LOG=<file>` writes the
  process's start time and one line per frame (what it handled, µs spent
  handling and drawing, the UI thread's own CPU µs for each (`ucpu`,
  `dcpu`: steady on a busy machine), cells changed, and a key's latency from its
  arrival to the frame written); `RUSH_PERF_MARK=<text>` notes the first
  frame showing that text, and `RUSH_PERF_WATCH=<a|b|…>` each frame
  each text shows in and leaves, to time a placeholder (rush-draw
  `perf.rs`). The sweep bench
  (`~/.local/share/rush-sweep/perf/bench.sh`) reads it for startup, key
  and scroll latency.

## Hosted sessions' memory

rush's own footprint is small next to the agents it hosts. Measured
2026-10-28 (physical footprint, macOS, Apple silicon), 13 Claude Code
sessions and one Codex session open:

| process                                      | each          | 13 sessions |
|----------------------------------------------|---------------|-------------|
| Claude Code 2.1.306 (Bun + bundled JS)       | ~150 MB       | 2.0 GB      |
| LangWatch MCP server via `npx` (user config) | ~110 MB       | 1.4 GB      |
| Codex 0.163.0 `app-server`, busy turn        | 100–340 MB    | —           |
| Codex `codex-code-mode-host`                 | ~20–27 MB     | —           |
| rush (Go)                                    | ~40 MB, once  | —           |

Every agent already runs headless (Claude `-p` stream-json, Codex
`app-server`, the ACP agents, Pi `--mode rpc`), so there is no terminal UI
left to strip. Where the memory goes, and what the host module does about it:

- **Idle sessions are most of it.** Most hosted processes sit at 0% CPU
  waiting for the user. The host stops an agent process after it has been
  idle a while and starts it again with its session id when the user comes
  back (`claude --resume <id>`, Codex `thread/resume`): about a second's wait,
  ~150 MB back per session. Same goal as "idle costs nothing", applied to
  what rush hosts.
- **Codex fragments its heap.** Idle, 55 MB of its 123 MB heap is in use.
  `MallocSpaceEfficient=1` in the app-server's environment: idle 80 → 36 MB,
  busy-turn peak 146 → 77 MB, after the turn 106 → 45 MB, CPU the same
  (5 turns without, 10 with, each ~670 shell commands; one of 12 with it
  stalled in `codex-code-mode-host`, not seen again). The commands Codex
  runs are kept from it (`shell_environment_policy.exclude`). No effect on
  Claude Code (Bun has its own allocator).
- **The host itself.** rush starts every host with `MallocSpaceEfficient=1`
  (the host takes it out of its environment, so its agent doesn't inherit
  it; Rust-only): after `flood 15000` on the live bench a host's footprint
  is 4.6 MB against 21 MB, idle fresh 4.2 against 5.5, for about 0.3 s more
  CPU per 15,000 streamed steps and none idle. `malloc_zone_pressure_relief`
  at a turn's end gives nothing back on macOS 27's malloc.
- **A streaming turn's info.json.** The host writes what a turn is doing
  (detail, context tokens, cache warmth, updatedAt) to info.json at most
  every 250 ms, the latest always; any other change, and every change while
  idle, at once, as Go does (Rust-only). Writing it on every message was
  ~90% of a busy host's time and woke every watcher of the folder: `flood
  15000`, host CPU 8.5 s → 1.9 s, folder writes 89,592 → 81.
- **One Codex app-server can hold many threads.** rush starts one per
  session today (`internal/adapters/codex/conn.go`); one per Codex account
  saves a process per extra session, at the cost of one crash ending them
  all and per-session environment (TMPDIR) needing care.
- **MCP servers started per session multiply.** A stdio MCP server in the
  user's config runs once per session (LangWatch: an `npm exec` wrapper plus
  node, ~110 MB, reported upstream as langwatch/langwatch#9161). Where rush
  can, it runs one and lets every session share it.
- **Claude Code: its engine's options, not its code.** A
  `BUN_OPTIONS=--preload` runs inside Claude Code; with it, JSC's sampling
  profiler and a heap snapshot show two thirds of its heap is its own code
  (25 MB of modules, 32 MB of bytecode), the conversation a few MB. CPU is
  a few seconds a busy turn, a fifth of it the file-read safety check
  (symlinks followed with lstat/realpath), so nothing to win there.
  `BUN_JSC_useDFGJIT=0` plus a `Bun.gc(true)` a minute from the preload:
  idle after a busy turn 103 MB every time, against 108–126, same CPU
  (Go: `internal/adapters/claude/lean.go`). The preload deletes both
  variables, so what Claude Code starts doesn't inherit them. No effect:
  `--smol`, `MallocSpaceEfficient`, `forceRAMSize`, FTL alone off;
  discarding old bytecode saves ~5 MB more for twice the CPU; the JIT
  entirely off won't start. A network proxy (`ANTHROPIC_BASE_URL`) gains
  visibility, not speed.
- **Quick start's traffic switch, measured again** (2026-11-14, Claude
  Code 2.1.322, Haiku, a Read turn then 65 s idle, 5 runs, medians;
  `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC` against flags left on):
  initialize 0.327 s against 0.331 (the 0.65 → 0.3 s it was turned on for
  is gone), idle footprint 137 MB against 143, CPU a turn 0.64 s against
  0.76, prompt 58.3k tokens against 59.5k (flags add the DesignSync and
  PushNotification tools). What it takes away, from `system/init`:
  /advisor, /ultrareview, /skill-doctor, /import, the design skills,
  claude.ai's synced skills and plugins, and telemetry. The lean preload
  measured the same way: idle 137 MB against 155 without it. `/fast` says
  "not available in the Agent SDK" with or without the switch. Measured
  and not worth it: `--exclude-dynamic-system-prompt-sections` across
  worktrees reads only ~1.4k more tokens from another session's cache (the
  rest of the first request differs by folder anyway), `--bare` can't use
  a keychain login, `CLAUDE_CODE_DISABLE_CFC_PROMPT` saves no tokens under
  `-p`, and `idleCompaction` applies only to interactive sessions.

## The gate: heavy builds take turns (Rust-only)

Agents used to warn each other on the feed ("starting a full typecheck,
the machine will crawl"). Now rush shows what keeps the machine busy and
paces it, and the feed prompt (`COMMUNITY_PROMPT`) tells agents not to
announce builds.

The rule is `share::turn_free`. A waiter may start, as far as CPU goes,
unless all of: it takes turns (a heavy run with a command on its ticket,
expected to need more than `SMALL_RUN`, 1 GiB, and not quick); the 1-minute load average
is above the core count; `places(cores)` = `max(cores / 4, 1)` such runs
already go, paused ones not counted; and it has waited less than
`TURN_CAP`, 90 seconds (agents' shell tools give up after 2 minutes, and
a cancelled command retried would start its wait over). Memory is then judged as below, among the waiters
not held for a turn, in the same fair order, so no small run queues behind
one that waits for the CPU. A holder that dies frees its place with its
ticket. A run inside a gated one never waits (`RUSH_GATE_HELD`, or a
running ticket's holder among its ancestors). The load average lags, so
runs asked together on an idle machine all start.

Quick is judged by time (`share::quick`): the median of the last 5 runs of
that very command line, in that folder, is under `QUICK`, 45 s. With no
run of it yet, it is quick when it names one package or test file (`cargo
-p`/`--test`, one go package, one JavaScript source file). `took.json`
won't do: it keeps only commands of 30 s or more, by the agent's whole
shell string, so quick and never run look alike. The gate keeps its own,
`times` beside `history` (`heavy::line` drops `-j`, `--color`, `-q`, `-v`;
a worktree's folder counts as its repository's; 256 lines, 512 characters
each). It is read once, as a run asks, and the ticket's seventh line says
`quick`.

The UI shows it above the feed (`rush-ui-social/src/busy.rs`): the gate is
read on a worker every 2 s and kept, so a draw never touches the disk. A
running ticket's file time is set when it is let in, which is where "how
long" counts from.

## The gate: backfilling and what a run expects (Rust-only)

The gate (rush-gate; `docs/gate-sharing.md`) queues builds, checks and
test runs and starts them by memory (and, for heavy ones, turns, above). Go rush (`internal/gate/share.go`,
`gate.go` at `go-final`) starts waiters strictly in the fair order: by
how few runs their agent has going, then by ticket. So while the first
waits for memory, everything behind it waits too, a 1 GiB lint behind a
4 GiB build behind a run that holds the rest: head-of-line blocking.

Rust starts waiters by EASY backfilling, as batch schedulers do
(`share::backfill`, `gate::try_start`):

- The first in the fair order keeps its place.
- While it waits for memory, one behind it starts ahead of it when it
  fits in the room now (`room() >= its memory`, admit's rule) and needs
  at most half what the first needs (`BACKFILL_SHARE`). Of those that
  may, the fair order says who goes first, so fairness by agent holds
  for backfillers too.
- Nothing starves the first: once it has waited 2 minutes
  (`BACKFILL_FOR`, from its ticket's time) nothing more starts ahead of
  it until it starts. A waiter that would fit then says so and why
  (`Wait::held`; "it would fit …, but the run first in line has waited
  over 2m0s, so nothing more starts ahead of it"), and `rush gate status`
  gives the same reason, or "starting ahead of the first" for one let
  past.

Batch schedulers backfill only jobs whose run time ends before the
first's reserved start; the gate knows no run times, so the size rule
(small next to the first) and the time limit stand in for it. A
backfilled run that grows past its estimate is the watchdog's, as any
run is (paused under critical pressure, stopped past its cap).

What a run expects to need was its program's rule figure (`rules.rs`).
Rust keeps what runs actually held: each run's peak footprint (what the
watchdog notes each tick) goes, on release, to `history` in the gate's
folder (`history.rs`), the last 5 runs per command (`cargo check`,
`go test`, `tsc`: `heavy::command`) per project (the main checkout of
the run's git repository, so worktrees share it; else its folder), 256
commands at most. A run then expects the most recent runs held and a
quarter more, never more than the rule (`share::estimate`): the rule is
the ceiling, and history only says a command is smaller, so a small
command is known to be small and backfills. A run shorter than the
watchdog's 2 s tick leaves no history. The cap the watchdog stops at
stays three times the rule's figure.

The ticket files keep Go's format: the estimate goes in the memory line
Go already reads, and `history` sits outside the tickets' folder, so Go
rush never sees it. A Go waiter first in line is backfilled past like a
Rust one; a Go waiter behind doesn't backfill.

## Background processes' memory (Rust-only)

What rush keeps running beside the view, measured 2026-11-02 on the
installed rush (0.1.0-beta.5; physical footprint, macOS 27, Apple
silicon) on a home of 1,244 rush sessions (987 asleep or stopped) and
about 900 rows in the list:

| process                         | footprint | threads |
|---------------------------------|-----------|---------|
| `rush menubar feed`             | 31 MB     | 5       |
| `rush serve`                    | 12 MB     | 11      |
| `rush host run <id>`, each      | 5–6 MB    | 11–13   |
| `rush watch run`                | 3 MB      | 2       |

- **The floor.** Any rush process is about 3 MB (`rush watch run`): the
  binary's own data and page tables. It links AppKit, AVFoundation,
  Speech and the rest for the menu bar app and push-to-talk; a C program
  linking the same frameworks sits at 1.9 MB idle against 1.7 MB with only
  CoreFoundation, CoreServices and IOKit, so a separate small binary for
  the background commands would save about 0.3 MB a process.
- **Thread stacks** are not where the memory is: pages a thread never
  touched aren't footprint. The feed's 5 stacks hold 128 KB, a host's 11
  hold 400 KB.
- **The feed** runs the list's own loader (rush-fleet), so it holds what
  the list holds of every row. `MallocStackLogging=lite` and
  `malloc_history -allBySize` on a second feed: ~40 MB live at its peak,
  ~12 MB of it rows of rush's sessions (the loader's idle rows, the whole
  reading's table of those asleep or stopped, and the rows made from
  them), 4.5 MB their infos as listed (rush-host's `Info` and the fleet's
  `HostInfo`, each session twice), 4.3 MB the spend scanner's state per
  transcript, 3.7 MB subagent runs counted.

What changed, each with its number:

- **A whole reading's idle table is boxed** (rush-fleet `partial.rs`
  `IdleEntry`): a slot held a session's info and row inline, 2,392 bytes,
  and 987 sessions take 2,048 slots, a 4.9 MB table. Boxed, a slot is 32
  bytes: 66 KB of table and 987 boxes, 2.6 MB; 2.3 MB less in the feed
  and in the list (`whole_reading_boxes_its_idle_rows`).
- **The feed keeps only the rows it can show** (rush-menubar
  `source::live_rows`), those working or waiting on you, the only ones the
  menu reads, and lets go of the reading before it waits: 900 rows, 5
  working, held 496,690 B, now 3,494 B (`tests/retained.rs`, run without
  the harness so it prints).
- **serve's notification watch lets go of its listing before it sleeps**
  (rush-remote `watch.rs`): every session's info, read every 4 seconds,
  was held through the sleep: 1,244 sessions, 2,378,662 B
  (`tests/listing.rs`).
- **Pull requests are asked about where they matter** (rush-gh
  `for_branch`, rush-fleet `find_pr`, Rust-only): each repository on the
  list is a `gh pr list` of its own. One with a session at work, or
  changed within the hour, is asked again each minute, any other each ten:
  one gh can't answer for, one whose sessions are quiet, and one you can't
  push to, unless the session's pull request is open there (from a fork). A
  view of one session (`rush open <id>`, `Loader::alone`) asks about that
  session's only until ctrl+6 lists every agent, and the feed asks nothing.
- **The feed leaves past conversations out** (rush-menubar
  `FleetSource::from_state`, the loader's skip_past), decided
  2026-11-02: a headless run linked to a closed conversation is a working
  row of its own rather than folded into that conversation's, and
  Copilot's cloud sessions, listed among the past ones, no longer count
  as live. The list bench's loader read as the feed reads, on a home of
  774 rows nearly all rush's own sessions: 13.7 → 13.0 MiB retained,
  117,209 → 112,921 allocations; a home with more past conversations
  outside rush saves more.

Found, not done:

- A reading of rush's sessions that are awake alone: the feed still
  reads every rush session's info, asleep or stopped, to show the few
  working.
- Each rush session's info is held twice, as rush-host's `Info` and the
  fleet's `HostInfo` (4.5 MB here); `HostInfo` could share `Info`.
- serve's watch reads all 1,244 info files every 4 seconds; a kept Lister
  would read again only the changed ones (CPU), for ~2 MB of infos kept.
- A host's heap is mostly its replay (`RING_MAX`, 8 MB at most); its tmp
  trim sleeps on a thread of its own that a timer could replace (left to
  the work on threads).

## A session named again when its direction changes (Rust-only)

Go named a session once: `name_from`'s first words of its first message,
swapped for a model's 3 to 5 word title (`title::title`) unless it had
been renamed meanwhile. A long session drifts from that. Now
(`server.rs`: `note_said`, `retitle_ask`, `retitle_again`, `take_title`;
`title.rs`: `retitle`, `again_prompt`, `same_title`):

- The session's saved config remembers the last name a model gave it
  (`autoTitle`), your latest messages (`titleRecent`, the last 4, each cut
  to 600 characters), how many came since it was last named
  (`titleSince`) and, for one named from its first message
  (`nameFirst`), that message (`titleFirst`). All default when absent, so
  an older config loads, and they survive the host sleeping. A successor
  (`emeritus::successor_config`) keeps the name and whose it is, not the
  messages.
- `send` counts a message of yours: not another agent's (an exchange),
  not rush's own notes to carry on after a restart
  (`revive::is_rush_note`), not the first message again. After every 4
  (`RETITLE_EVERY`; a subagent's lead's message counts too, and asks at
  once: docs/subagents.md), `Hooks::retitler` (a second hook of the titler's
  shape, None in tests' quiet hooks) is asked with the title it has, the
  first message and the latest ones under a second system prompt: reply
  with the SAME title unless the direction has changed or widened, else a
  new 3 to 5 word title that covers where it began and where it has gone.
  The models asked are the ones the first title asks.
- The answer is taken only when the session's name is still the one the
  model was asked about, and only when it differs (`same_title`: case,
  spaces and a full stop aside). Only a name a model gave, or the one
  made of the first message's words, is ever asked about: a name you set
  is neither, so it stays, with no call made. A new title is logged as a
  `retitled` event with `from` and `to`.
- A session's @handle follows its title, as it did after the first
  naming. A list sorted by name moves a retitled row.

## Footprint watch (Rust-only)

`.github/workflows/footprint.yml` measures rush after every push to main,
nightly (what changes outside rush: the runner, macOS) and by hand, so
memory and CPU creeping up as features land is seen the day it lands. A
report, not a gate: no number fails a build. Its scripts are in
`tools/footprint`.

What it measures, on a made-up home (`fixture.py`, a fixed seed: 241
Claude Code transcripts in 12 projects, one of 10 MB with 6 subagent runs,
and 400 stopped rush sessions; RUSH_REAL's real home is never read in CI):

- **Counts from the counting allocator**, which a busy runner doesn't
  change: the benches and tests above write theirs to `RUSH_BENCH_OUT`
  (a line each: name, kind, value). rush-host `--bench list` on that home
  (retained heap, allocations made and kept), rush-convo `--bench open` on
  its largest transcript (its subagent runs read whole and as the reader
  follows them), `--bench render` and `--bench follow` (its made-up run), rush-codex
  `--bench past` (criterion times, in the log only),
  rush-host's list again with past conversations left out (the menu bar
  feed's reading), rush-ui `--bench frame`
  (bytes and allocations per frame), rush-menubar `tests/retained.rs` and
  rush-remote `tests/listing.rs`.
- **Each long-lived process, idle** (`measure.py`), started in that home
  with nothing of the runner's (no RUSH_*/CLAUDE_* variables or tokens,
  PATH the system's and a fake `claude` that answers stream-json): the
  plugin broker (ready when its socket answers), `rush serve` (when it
  says where it listens), a host whose agent is the fake claude (when its
  first turn has ended: `rush session watch --until-idle`), `rush menubar
  feed` (its first reading) and the view with no terminal (`rush --soak`).
  Once each has used under 20 ms of CPU a second for 3 seconds running,
  60 seconds idle give its CPU (user and system, proc_pid_rusage) and its
  wake-ups (package idle and interrupt), each per minute; then its
  physical footprint (`/usr/bin/footprint`) and its threads (the fewest
  proc_pidinfo saw, sampled every 5 seconds: the long-lived ones).
- **The release binary's size.**

All of it is one `perf.json` (with the commit), compared two ways: with the
last main commit measured (the job summary's table, every run, before →
after for every number) and with the **baseline**, the numbers held to. A
number's baseline moves down when it gets better past its threshold, and
never up by itself, so a creep of 2% a commit is caught when the sum
passes the threshold. Thresholds, both parts needed:

| kind                         | past it when it rises by |
|------------------------------|--------------------------|
| allocations                  | 5%                       |
| bytes allocated (per frame)  | 5% and 1 KiB             |
| retained heap                | 5% and 256 KiB           |
| footprint                    | 10% and 1 MiB            |
| threads                      | any                      |
| idle CPU                     | 50% and 0.5 s a minute   |
| idle wake-ups                | 50% and 60 a minute      |
| binary size                  | 5%                       |

On main, a number past its threshold opens an issue, "Footprint went up:
…", labelled `performance`, or comments on the one this job has open and
updates its body; the run that finds them all back under comments so and
closes it. Closing it by hand (or running the workflow with `accept`)
takes the current numbers as the baseline. Each run's numbers are kept on
the `perf-history` branch: `runs/<time>-<commit>.json`, `latest.json`,
`baseline.json`. A run on another branch compares with main's and writes
only its summary. Runs on main wait for each other rather than cut one
short; GitHub keeps one waiting, so two pushes close together are measured
as one, and the comparison names the commits it spans.

## Removed (Rust-only)

Features taken out, each with no recorded use in 25 days of the event
log when it went.

- 2026-11-23: seven of the ts plugin's tools: `definition`,
  `implementation`, `hover`, `callers`, `callees`, `outline` and
  `find_symbol`. `references`, `diagnostics`, `rename`, `rename_file` and
  `rush ts status` stay (docs/typescript.md).
- 2026-11-23: guests in a conversation: `@kimi …` in a session's box
  and the `ask_guest` tool, with `rush-host`'s `guests` module (the
  roster, the chat, the write lease and its `rush guests hook`), the
  guest cards (an exchange of phase `guest`) and `docs/guests.md`. A
  message that starts with `@name` goes to the session's own agent as
  typed.
- 2026-11-23: the `answer_agent` tool, by which a session answered what
  an agent it started asked to be allowed, and `Info.parentAnswers`. What
  a child asks is the user's to answer again, on its card in the parent's
  session or in its own; the caller's wait says it waits on the user, as
  Go's did (docs/subagents.md).
- 2026-11-23: rooms and broadcasts: `#room`, `#discuss` (ctrl+] t),
  `#intervene` and `#broadcast`, the discuss way of sending (ctrl+t now
  goes round queue, guide and stop & send), room rows in the list, the
  room panel and verdict card on a session, `rush room` and
  `docs/room.md`; `rush-room`'s `room`, `driver`, `seen` and `doing`
  modules. `rush-room` keeps the feed (`rush feed`, `community`) and
  the @handles. A room's members saved before show as ordinary
  sessions; the `rooms` folder in rush's home is no longer read.

## Milestones (full plan: PLAN.md)

1. **Read-only Claude** (this): the agent list (header, rows, summaries,
   columns) for Claude sessions — live, background jobs and past — and
   opening one session read-only (turns, folded steps, markdown, code
   highlighting, diffs). `rush --dump`, `rush --render`.
2. Host Claude: start, send, interrupt, permissions, the message box.
3. Other adapters.
4. Remaining screens, plugins, pr, remote, menubar, update; then the Go
   version retires.

## Website captures

`tools/shots` can export the installed rush's `tmux capture-pane -e` output with
`-ansi-out DIR`, plus adjacent JSON terminal dimensions, rush version and capture
time. `-ansi-only` skips rasterisation and font loading. The website renders those
captures as selectable, styled terminal cells at build time. Its Agents before/
after and feed fixtures use Sam's isolated world and copies of the capture tool
named `claude` as inert workers, blocked on stdin. They never invoke a model or
read the real home; cleanup closes and reaps the fixture workers. The original
raster screenshot route remains available for the README.

## Asking a command how it's used (Rust-only)

`--help` or `-h` among a command's arguments prints its usage and runs
nothing (`help.rs`, looked at before `run` picks a command): most
commands take their arguments by hand, and `rush reload --help` must not
reload. Left alone are another program's arguments: all of `spawn`'s,
those after a `--`, and the command `gate run` and `gate shim` are given.
A plugin's command is answered from its manifest. `help.rs` has a usage
for every command, and its test reads `run`'s names, so a new command
without one fails.

## Reading the events log (where it parts from Go)

`rush events` and `rush why` (rush-events `cli.rs`, `query.rs`) read the
log as Go did, with these changes:

- A bad flag says what's wrong above the usage (`rush events: flag
  provided but not defined: -bogus`); `-n` below 0 is refused, and `-n 0`
  is all of them. `rush why -h` is the usage and exit 0.
- `-s` and `rush why` take the start of a session's id; a start two
  sessions share is refused, naming them.
- `--grep` matches a line's text with its strings unescaped, as well as
  the line as kept, so a quote is found as typed.
- An object value shows its short fields before its lists, so a `state`
  row says the state before its background tasks fill the row.
- `--since 1d12h` is a while back; Go took days only alone.
- `rush why` leaves out `state`, `task-started` and `task-done` lines
  unless one led to a line it keeps, saying how many; `--all` keeps them.
  They were three quarters of a busy session's story.
- The UI logs `stale-hosts` when a count changes or you asked, not at
  every look while a session can't move: Go wrote it every 30s for as
  long as one couldn't, 4,400 lines in a day and a half.
