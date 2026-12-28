# Plugins

A plugin adds to every rush-mode session: tools Claude can call, subagents, text in the system prompt, a memory it keeps across sessions. It can also run agents of its own: start them, follow what they say, message them. Any MCP server can be one, unchanged.

Every plugin runs sandboxed and does only what you approved. It can't read your files, reach the internet (except hosts it named and you approved), start programs, or take over your agents.

Plugins you install run on macOS only for now. Elsewhere rush won't run them rather than run them unsandboxed. [Bundled plugins](#bundled-plugins) run everywhere.

| | |
|---|---|
| [Using plugins](#using-plugins) | install, approve, list, revoke |
| [What a plugin can't do](#what-a-plugin-cant-do) | the sandbox, in short |
| [Taking part in rush's screen](#taking-part-in-rushes-screen) | events, overview sections, commands, settings, intercepts |
| [Writing one](#writing-one) | with Claude and the skill, or by hand |
| [What plugins do](#what-plugins-do) | the kinds rush lists them under |
| [Examples](examples) | `neighbours`, `kanban`, `delegate`, `memory`, and `autodrafts` and `reconnect` (UI hooks), in Rust on [`rush-plugin-sdk`](sdk) |
| [ARCHITECTURE.md](ARCHITECTURE.md) | the processes, the boundaries, why it's built this way |
| [Protocol](skills/write-rush-plugin/references/protocol.md) · [Manifest](skills/write-rush-plugin/references/manifest.md) · [Sandbox](skills/write-rush-plugin/references/sandbox.md) | the reference |

## Using plugins

A plugin is a folder in `~/.config/rush/plugins/<name>` holding a `plugin.json` and its program. Nothing runs until you approve it:

```sh
rush plugin list            # what's installed, approved and running
rush plugin check <name>    # is it valid, and what would approving it allow
rush plugin approve <name>  # read what it may do, and say yes
rush plugin revoke <name>   # stop it
rush plugin logs <name>     # where its output goes
```

Approving shows, in plain words, what the plugin can read, write and reach, and what it adds to your sessions. It also records every file in the folder: if one changes, the plugin stops until you approve it again. The prompt text, subagents and tools your sessions get come from the manifest as you approved it, not as it is on disk now.

A repository can ship plugins for whoever works in it: a folder `.rush/plugins/<name>` with a `plugin.json` and an `install.sh` that builds the plugin into `$RUSH_PLUGIN_DIR` (by hand, `$(rush plugin dir)/<name>`). When a session is open in that repository, rush offers to install it, showing the script it would run, as you, and then asks you to approve it as above. rush records where each plugin came from (the repository, its origin and the commit) and shows it on the approval card, in `rush plugin list` and in Settings, Plugins.

A plugin installed from a repository stays at the commit it was installed at. rush offers an update only when a newer commit changes its sources: its folder, and any paths its `plugin.json` names in `"builtFrom"`, relative to that folder (`["../../../cmd/my-plugin"]`, say, for code kept elsewhere in the repository). A checkout behind the commit installed, such as a worktree on an older branch, doesn't offer to go back. "Not now" holds until a newer commit changes it again. A plugin installed before rush kept the commit is offered an update when its `version` changes, as before.

While you work on a plugin, turn on development mode (`rush plugin dev <name> on`, or Development in Settings, Plugins): whenever a file in its sources changes, committed or not, the broker runs its `install.sh` again and runs what it built, without asking, as long as it asks for no more than you approved. One that asks for more (another host, program or capability) waits on your approval as usual.

New sessions pick up approved plugins. A running session picks them up the next time its Claude Code starts, which happens after it rests. Each of a plugin's tools asks you before it runs, like any tool, unless you allow it.

Plugins run under `rush plugind`, one small process rush starts once a plugin is approved or bundled and on, and that ends when none is.

### Bundled plugins

Some plugins come with rush. Their code is rush's own, so they need no approval and run without the sandbox, on every system, as `rush plugin run <name>`; what they may do in rush's screen and to your sessions is still their manifest's, checked by the broker as for any plugin. Each is on until you turn it off, in Settings, Plugins, or with `rush plugin off <name>` (`on` to turn it back). A plugin you install with the name of a bundled one doesn't run.

**gate** (off until you turn it on) shares the machine between the intensive programs your agents run, as an OS would rather than a queue (see [docs/gate-sharing.md](../docs/gate-sharing.md)). Each session rush starts finds a shim for each gated program first on its PATH, whatever the agent, and Claude Code sessions also get a hook that puts a Bash call running one (`npx tsc`, `pnpm exec vitest` too) under `rush gate run`. A run starts once there's memory for what it's expected to need, or at once when nothing else gated runs; waiters go fairly, the agent with the fewest runs going first. Only a heavy build on a loaded machine waits for CPU (load above the cores, and one heavy run per four cores already going; 90 seconds at most, and never a quick or small one). Its processes are reniced as it ages (5 after 30s, 10 after 2m, 15 after 10m), so short checks finish first. A watchdog stops a run past its time or three times its memory, or whose agent is gone, and while memory is critical pauses the newest run until it's back to normal, telling the agent why. `rush gate status` shows each run's program, agent, age, nice and memory, and each waiter's place and why. `rush gate run [--name N] -- cmd…` does the same by hand. Its settings, in Settings, Plugins:

- **Programs**: the names to gate (default `tsc, tsgo, tsrs, go, cargo, rustc, webpack, vite, next, vitest, jest, playwright, golangci-lint, oxlint, eslint, biome`).
- **Time limit**: how long a run may go (default 30m). **Kept free**: the share of memory no run starts into (default 15%).
- **Per program**: `name=memory/time limit`, either left out, such as `tsc=6G/45m, vitest=4G`. Defaults: tsc and tsgo 4G, vitest, jest, next, webpack and vite 3G, playwright, go, cargo and rustc 2G, the lint tools 1G.

A ticket is a locked file, so it frees itself however its holder ends. A program run from inside a gated one (`go vet` under `go test`) isn't gated again. The slot pool's old settings (shared across, at once, between starts, busy above) are ignored.

Past the gate, a guard stops the largest program under any agent, or named as a gated program wherever it runs, once the memory left falls to the floor or the kernel calls it critical (**Last resort**, default 5%, or off).

**ts** (off until you turn it on) gives every agent TypeScript code intelligence: `references` and `diagnostics`, and `rename` and `rename_file`, which write every use and import they change, as tools in rush-mode sessions and as `rush ts <tool> --file F --line N --symbol S` from a shell. One language server answers for each checkout, shared by every agent in it: [tsrs](https://github.com/maschwenk/tsrs) where it's installed (`npm i -g @maschwenk/tsrs`, or in the project), else the project's tsgo. It starts through the gate, and is stopped past its memory cap (**Memory cap**, default 4G) or once idle (**Idle**, default 10m); `rush ts status` shows them. Why: [docs/typescript.md](../docs/typescript.md).

**drive** (off until you turn it on) drives pull requests for your agents. `rush pr follow <pr>` gives an agent what's left before merge, in the order to do it, then rush follows the PR and wakes the agent only with news it can act on: a failed check with its log, a trusted review finding, a conflict, ready for approval. `rush pr reply` and `rush pr resolve` answer review threads, and agents are told to use them. Off, `rush pr` says so, and the PRs rush follows stop being followed.

**watch** (off until you turn it on) has agents wait on a pull request's checks with `rush watch pr`, and on a GitHub Actions run with no pull request (a pushed branch, a commit, a run id) with `rush watch run`, which ask GitHub cheaply and say once what happened, instead of polling it. Every agent on the machine watching the same pull request or run shares one answer, an unchanged answer costs none of the rate limit, and when GitHub says the limit is spent they all wait for it to reset. Agents are told to use it, and in Claude Code sessions `gh pr checks --watch` becomes `rush watch pr`, `gh run watch` becomes `rush watch run`, and a sleep before asking GitHub is turned back. Off, agents aren't told and their commands go as they are.

**yap** (on until you turn it off) shows a [yap](https://github.com/0xdeafcafe/yap) dictation in the message box as you speak. yap is dictation for macOS on Apple's own speech model: hold fn, talk, let go and it pastes. While you talk, the box with the keys shows the words it's sure of, the ones it's still guessing dimmer with a light passing over them, a cursor that brightens as you speak, and a light running round the box's edge. When you let go, yap's paste goes in as typed, never folded into a chip. It shows only while rush's terminal has the keys and yap is pasting into it. yap says what it hears on `~/.config/yap/live.sock`, which only your user can open; without yap running the plugin does nothing.

**apple voice** (`apple-voice`, on until you turn it off) is rush's own push-to-talk, for when yap isn't there. Hold ctrl+space and speak, let go and the words go into the message box at the cursor, as typed; nothing is sent until you send it. A quick tap instead keeps it listening hands-free until you press ctrl+space again, and esc drops what it heard. In a terminal that can't tell rush when a key is let go, each press starts or stops it. It hears the microphone you pick in Settings › General › Microphone (the Mac's input unless you choose one) with Apple's on-device speech model, through a small helper app of rush's own that macOS asks you to allow the microphone and speech recognition for; nothing leaves your Mac. While it listens the box shows it the way it shows a yap dictation. Needs macOS 26. With both on, fn is yap's and ctrl+space is rush's; the box shows whichever is listening.

**apple intelligence** (`apple-intelligence`, off until you turn it on) answers rush's small jobs with Apple Intelligence's on-device model: naming sessions, summing up messages for the feed, and quick ask. It's free, private and works offline; rush asks it first, and Claude's cheapest model or Ollama's only when it can't answer or a message is too big for it (it holds 4096 tokens, so rush cuts long messages to fit). It runs `fm`, the command macOS 27 ships for the model. Turned on, it says whether the model can be used and, if not, how to fix it: macOS 27 or later; Apple's terms agreed, by running `fm license` in a terminal; and Apple Intelligence on, in System Settings › Apple Intelligence & Siri, which its page in Settings › Plugins opens. Until then it stays out of the way.

**search-guard** (off until you turn it on) refuses an agent's wasteful searches in Claude Code sessions rush starts, through the same Bash hook as the gate, and tells the agent the cheaper command: a recursive `grep -r` (use `rg` or `git grep`, which skip nested worktrees and ignored files), a `git grep` or `rg` pattern with more than 15 alternatives, and a loop or script that runs one whole-tree `git grep` per name (write the words to a file and run one `rg -F -w -f words.txt` pass). Turn it on with `rush plugin on search-guard`.

**context-guard** (on until you turn it off) keeps what goes into an agent's context lean, from its tool calls' hooks in sessions rush starts. Each rule is a setting of its own (Settings, Plugins, context-guard), all on: no reading a file again that hasn't changed since the agent read it (files under 2 KB go through; an edit, a change on disk or a compaction lets it read again); no reading a text file over 1,000 lines or 48 KB whole without being pointed to `rg -n` and offset/limit first (asked again, it reads it); no running a command a fourth time that failed the same way three times in a row with no edit between; and a command's output without colour codes, progress-bar redraws, trailing spaces, runs of blank lines and repeated lines, cut to its first and last 200 lines past 600 (the whole kept in a file it's pointed to). Never a file's text (Read, `cat`, `sed`, `git diff`, `rg`…), whose exact spaces an edit needs. `rush why <session>` shows each time it stepped in, and why.

**hex** (off until you turn it on) adds a hex view of what agents' steps print and read: `v` on a step cycles to its bytes, coloured by kind, with an ASCII column, and binary output opens in it. With it off, `v` still switches between text, pretty and image.

## What plugins do

A plugin can do anything its manifest allows, so rush doesn't go by what it can do but by what it says it's for: its manifest's `category`. Settings, Plugins and `rush plugin list` show plugins under these, in this order; one that names none is under Other. It grants nothing.

| Category | | Plugins |
|---|---|---|
| `messages` | Messages: what you type and send | drafts, queue, autodrafts |
| `voice` | Voice: talk instead of typing | yap, apple-voice |
| `agents` | Agents: start, follow, arrange and continue them | delegate, neighbours, reconnect |
| `code` | Code: help agents read and change code | ts |
| `pull-requests` | Pull requests and their checks | drive, watch |
| `machine` | Your machine: its CPU, memory and disk | gate, git-clean, go-clean, js-clean, rust-clean |
| `views` | Views: how rush shows what agents do | hex |
| `memory` | Memory across sessions | memory |
| `integrations` | Other tools: other apps and services | kanban |
| `other` | Other | apple-intelligence |

## What a plugin can't do

- **Your files.** It reads its own folder and the system's libraries, and writes only its data folder, `~/.config/rush/plugin-data/<name>`, plus any other paths its manifest names under `read` and `write`.
- **The network.** It has none, unless its manifest names `host:port` pairs. Those it reaches through rush's proxy, over HTTPS only, and never your machine or your network, whatever a name resolves to.
- **Programs.** It can't start any. It can ask rush to run the ones its manifest names under `exec`, which run outside the sandbox, as you. Approval lists each.
- **Your environment.** It gets a clean one: none of your tokens or Claude Code settings.
- **Your agents.** It may list and watch them, and see their folder, branch, state, cost and context use, never what was said. It may message, follow and stop only agents it started. Those run in folders you approved (in a new worktree, if it asks), never in a mode that skips asking you, with at most 4 at once and 30 an hour. With `queue` it may also queue a message, marked as its own, to other agents in those folders that still ask you before acting, and with `queued` send now, or drop, a message you queued in one, by its place, without seeing it.
- **Your agent list.** With `sidebar` it may arrange it: its own sections, and a name for each agent it knows by Claude Code session id. The list offers that as a group-by mode, and your own renames win. It sees nothing more by it.
- **Your machine's time.** It runs at utility QoS, and is ended if it grows past its memory limit (256 MB by default).

The full list is in [the sandbox reference](skills/write-rush-plugin/references/sandbox.md), and how each rule is enforced is in [ARCHITECTURE.md](ARCHITECTURE.md#the-boundaries).

## Taking part in rush's screen

A plugin can also take part in rush's own window, as far as its manifest's `ui` list says, and approval names each:

- **`events`**: hear what the agent list shows happen: a session opened or left, a turn started or ended, a session stopped by an error and of what kind, the network going away and coming back. Never what was said.
- **`input`**: see what you type in a message box, and set it. It's everything you type, so approve it with care.
- **`intercept`** (needs `input`): be asked before a message you send goes, and change it or hold it back with a reason. All plugins together get 400 ms; after that the message goes as it was, and one that misses three times in a row isn't asked again until it restarts.
- **`overview`**: add sections to a session's overview, and a short status to its row.
- **`notify`**: show a short message at the bottom of the screen, a few at a time.
- **`send`** (needs `events`): send a message as if you'd typed it, only to sessions in its workspaces that still ask you before acting, ten a minute at most.
- **`views`**: draw up to two views of its own beside a session's conversation, as an agent does with `rush view set`: tabs, numbers, charts and rows a click opens. The panel names the plugin that made each, and they show only while it runs.

A plugin needs no capability to have the *agent* keep a view: its `prompt` can tell the agent what to track and how (`rush view guide` says what makes a good one). `views` is for a plugin that knows something the agent doesn't, such as a CI dashboard, and draws it itself.

`commands` adds commands to the `#` commands, the command bar and the keymap, as `plugin:<name>.<command>`. `settings` adds settings under Settings, Plugins; rush keeps their values where the plugin can't write, and tells it when you change one. `cli` adds commands to rush's CLI, as `rush <plugin> <command>`: the plugin runs them, with what it may do, and rush prints what it answers; `rush help` lists them.

### Models for rush's small jobs

A plugin with `"models": true` offers language models for rush's own small jobs: naming sessions, summing up messages for the feed, quick ask, and memory notes. rush asks a plugin's model first for these, and Claude's cheapest model, then Ollama's, only when it can't answer: it isn't running, it's unavailable, or what it's given is too big for it. The sidekick, which wants a stronger model, never asks one. `#compact` lists them among the models it can sum up with. They are never agents: nothing starts a session with one, and none shows under accounts or profiles.

The bundled `apple-intelligence` is one: Apple Intelligence's on-device model.

None of it can slow rush down. rush hands the broker events without waiting, draws what plugins added from a copy it already holds, and a plugin that falls behind only loses its own oldest events. What a plugin added goes when it stops.

## Writing one

### With Claude

The [`write-rush-plugin`](skills/write-rush-plugin) skill teaches Claude to write, test and debug plugins. It knows the protocol, the manifest and the sandbox, starts from a template in Rust, Python or Node, checks its work with `rush plugin check`, and tests the tools with its `call.py`. Approving stays with you.

```
/plugin marketplace add 0xdeafcafe/rush
/plugin install rush-plugin-dev@rush
```

Then ask: *"write me a rush plugin that …"*.

### By hand

1. Copy a template: [`rust`](skills/write-rush-plugin/templates/rust) (one binary, the sturdiest), [`python`](skills/write-rush-plugin/templates/python) or [`node`](skills/write-rush-plugin/templates/node). Each offers three tools: two keep notes in the data folder, and one calls rush back to list agents. The Python and Node ones are one file with no dependencies; the Rust one is a small crate on [`rush-plugin-sdk`](sdk), rush's crate for plugins. Any other language works too: it only has to speak the protocol below.
2. Rename it, change its tools, and keep the plumbing.
3. Put it in `~/.config/rush/plugins/<name>/`, run `rush plugin check <name>`, then `rush plugin approve <name>`.
4. Call its tools without a session: `python3 skills/write-rush-plugin/scripts/call.py <name> list`, then `… call <tool> '{"arg": "value"}'`.

In short, it talks to rush on **fd 3**, one end of a socket pair rush made for it. Each message is JSON-RPC 2.0 behind a 4-byte big-endian length. rush calls `initialize`, `tools.list` and `tools.call`; the plugin can call `sessions.list`, `sessions.watch`, `sessions.start`, `sessions.send`, `sessions.queue`, `sessions.subscribe`, `sessions.stop`, `exec`, `sidebar.set` and the `ui.*` methods, if its manifest asks for them. A manifest with `"protocol": "mcp"` makes it an ordinary MCP server on stdin and stdout instead.

```jsonc
{
  "name": "delegate",                 // lowercase, digits, dashes; the folder's name
  "command": ["delegate"],            // a path in the folder, or absolute (an interpreter)
  "tools": true,                      // offer its tools to sessions (always, for "mcp")
  "sidebar": true,                    // may arrange rush's agent list
  "sessions": ["list", "start", "read", "send", "control"],
  "workspaces": ["~/Source"],         // where it may start agents
  "network": ["api.example.com:443"], // what it may reach
  "memoryMB": 64,
  "agents": { "reviewer": { "description": "…", "prompt": "…" } },  // as delegate:reviewer
  "prompt": "…"                       // added to every session's system prompt
}
```

Every method and event: [protocol](skills/write-rush-plugin/references/protocol.md). Every field: [manifest](skills/write-rush-plugin/references/manifest.md). When something won't start: [sandbox § troubleshooting](skills/write-rush-plugin/references/sandbox.md#troubleshooting).

## Examples

The examples are Rust, built on [`rush-plugin-sdk`](sdk) (`plugins/sdk`): rush's crate for writing plugins, with the connection on fd 3, the protocol's shapes, `plugin.json` and the check rush makes of a `sidebar.set`. It needs nothing of rush's own crates. The examples and the crate are in rush's Cargo workspace, so CI formats, lints and tests them with the rest, and rush's own tests run `neighbours`, `reconnect`, `delegate` and `kanban` in the real sandbox. Build them from the top of rush's repository. On Apple Silicon, build for arm64 (`--target aarch64-apple-darwin` if `rustc -vV` says x86_64): an x86_64 plugin can't start in the sandbox, which blocks Rosetta.

- [`neighbours`](examples/neighbours) is the smallest useful plugin, and the one to read first: one tool that tells Claude which other agents are working in the same repository, and on which branch, so it doesn't trip over them. About 100 lines of Rust, with only the `list` capability.

  ```sh
  cargo build --release -p neighbours
  mkdir -p ~/.config/rush/plugins/neighbours
  cp target/release/neighbours plugins/examples/neighbours/plugin.json ~/.config/rush/plugins/neighbours/
  rush plugin approve neighbours
  ```

- [`kanban`](examples/kanban) connects rush to [kanban-code](https://github.com/langwatch/kanban-code), the board that shows coding agents as cards. It shows how a plugin works with another tool on your machine: it reads the tool's files and drives its CLI through `exec`. With it:
  - Claude can read the board, and the card it's working on, with the issue, the PR, failing checks and unresolved review threads.
  - Claude can start an agent on a card, in the card's worktree or a new one, tagged with the card. The plugin then has kanban-code link the card to the agent's conversation (`kanban relink`), so the card follows it across the board.
  - When a card's PR fails a check or gets a new review thread, the agent working on it is sent a message when its turn ends.
  - rush's agent list can show the board: `ctrl+s` (or `/by plugin:kanban`) groups agents by column, In Progress, Waiting, In Review, Backlog and Done, in board order, under their cards' names. Agents with no card go to Other, folded. The plugin reads `links.json` every 2 seconds and sends `sidebar.set` when the board changed.

  It needs kanban-code's app running for the link, and its CLI at `~/.local/bin/kanban`, where the app installs it. Change `workspaces` in `plugin.json` to where your projects are.

  ```sh
  cargo build --release -p kanban
  mkdir -p ~/.config/rush/plugins/kanban
  cp target/release/kanban plugins/examples/kanban/plugin.json ~/.config/rush/plugins/kanban/
  rush plugin approve kanban
  ```

- [`delegate`](examples/delegate) lets Claude hand work to agents of its own, follow them and message them. It uses every session capability, and brings a `reviewer` subagent.

  ```sh
  cargo build --release -p delegate
  mkdir -p ~/.config/rush/plugins/delegate
  cp target/release/delegate plugins/examples/delegate/plugin.json ~/.config/rush/plugins/delegate/
  rush plugin approve delegate
  ```

- [`memory`](examples/memory) is the reference MCP memory server, `@modelcontextprotocol/server-memory`, run unchanged: a knowledge graph Claude keeps across sessions, stored in the plugin's data folder.

  ```sh
  mkdir -p ~/.config/rush/plugins/memory && cd ~/.config/rush/plugins/memory
  npm install @modelcontextprotocol/server-memory
  cp <rush>/plugins/examples/memory/plugin.json .
  rush plugin approve memory
  ```

- [`autodrafts`](examples/autodrafts) and [`reconnect`](examples/reconnect) rebuild two of rush's own features with the UI hooks, to show they're enough: `autodrafts` keeps what you typed and didn't send and puts it back (`ui: events, input, notify`; it sees everything you type), and `reconnect` sends `continue` to a session an outage stopped once the network is back, with backoff (`ui: events, send, notify`). rush's built-in drafts and retry stay as they are. Each says how to install it in its README.
