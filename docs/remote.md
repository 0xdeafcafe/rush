# Remote rush

Agents already run in detached hosts that outlive every view and accept many
clients at once (`internal/host`). Remote rush puts an authenticated HTTP
server in front of those hosts. This is the simpler plan that replaced
[remote-rush-plan.md](remote-rush-plan.md); that plan is kept as research.

```
 rush elsewhere, iPhone ──https──▶ rush serve (hub) ──▶ its own hosts (unix sockets)
 rush session --on box  ──https──▶        │
                                          └──proxy /m/<name>/…──▶ rush serve on <name> ──▶ its hosts
```

## Pieces

- **`rush serve`** (`internal/remote`) runs on every machine. It listens on
  `127.0.0.1:7878` by default, and only ever runs work on its own machine.
  - `GET /api/sessions` lists sessions, like `rush session list`.
  - `GET /api/agents` lists installed session agents on the chosen machine,
    each with its `kind` and `name`. This checks installation only. A session
    can still require a sign-in or key. `GET /api/agents/{kind}/choices`
    returns that agent's `models` (each with `id`, `note` and `context` in
    tokens, zero when unknown) and `efforts` (ids). An unavailable kind
    answers 404. Neither endpoint returns account details.
  - `POST /api/sessions` starts one, through `rush session start`'s own code.
    It takes `cwd`, `prompt`, `agent`, `model` and `effort`. Blank choices
    keep the machine's defaults, and a model may be any id.
  - `GET /api/sessions/{id}/events` is a Server-Sent Events stream. A running
    host's lines are decoded and sent as neutral events (`{"t":…,"e":…}`),
    with the host's replay first. A host that isn't running sends its saved
    transcript tail instead. Reading never wakes a sleeping host. History
    starts with the transcript's last 600 events (a `cut` event says there's
    more). `?full=1` sends up to 50,000 events, from the start, then
    `ready`: for `rush remote attach`. A view never draws those as they
    come. It opens at the bottom on the last messages (the app's
    `?resume=1&tail=1&slim=1`, asked for beside it), puts the whole
    together out of sight, and swaps it in once `ready` is said, with
    what's on screen staying where it is. A connection cut part way leaves
    the last messages up.
    An app uses `?resume=1&tail=1`. A fresh load shows up to 80 recent
    messages, sent prompts and turn ends at `ready`. The server keeps the
    page within 256 KiB unless the newest record alone exceeds it. Pending
    questions, task state, the latest plan and partial text travel separately.
    This applies to live hosts and saved transcripts. Older records load on
    scroll or through *show earlier*.
    On reconnect, it sends its last checkpoint in `Last-Event-ID`.
    A match returns `resume` and only the events after that checkpoint,
    preserving earlier pages and scroll position. A rewritten or shifted
    prefix returns `restart` for a new snapshot.
  - `GET /api/sessions/{id}/events/before?cursor=…&limit=…` pages that history
    back: one page a call, each page's events oldest first (the app sets them
    above the seam it cut at), the answer carrying the next cursor and whether
    there's more. A `cut` can supply a `replay-<digest>` cursor for earlier
    records in the replay. The server scans up to that record locally and
    returns one page, even when no transcript is available. Once the replay
    runs out the transcript takes over. A byte cursor is `<end>-<at>` — two
    byte lengths into the transcript — while the adapter has a history window
    (Claude Code, Codex); without one it is `<drop>`, a count of the newest
    events to skip, which follows appends but not rewrites: a transcript that
    shrank under a byte cursor answers `{"reset":true}`, and the app asks for
    the stream again. A cursor can't reach inside a line, so a page overruns
    its limit rather than split one.
  - `GET /api/sessions/{id}/overview` is a session's numbers read from its
    whole transcript: turns (with each one's cost), the model and cwd, tokens
    in and out with cache reads and writes, the context it holds and its
    window (the transcript's, else the one its agent runs the model with),
    what it has spent, its models with what each has cost, and its tools by
    count.
  - `GET /api/sessions/{id}/subagents` returns Claude sidechains, Codex
    child threads and Rush-hosted children, with model and recent activity,
    those at work first. Each has a `state`: a Claude subagent's is
    `working` when its session's host lists it as running, or the turn under
    way waits on it, else `done`.
    `GET /api/sessions/{id}/subagents/{sub}/events` reads a native child's
    own transcript, scoped to that parent. Hosted children carry a `hosted`
    session id and open directly. The Agents tab also shows live subagent
    tasks while their transcripts are still unavailable.
  - `GET /api/sessions/{id}/files` lists the files a session made that can
    be looked at, newest first: what it wrote in the folder it works in, and
    what's in the folder kept for it. It lists nothing hidden and nothing
    outside those two; `GET /api/sessions/{id}/file` sends one, by the same
    rules.
  - `GET /api/feed` serves rush's shared local board (`rush feed list`)
    whole — threads with their messages, each author backfilled with the
    project its session says when the chirp didn't carry one — and whether
    the feed is on. `POST /api/feed` posts as You: `{"op":"post","text":…}`
    (the first line is the title), `{"op":"reply","id":…,"text":…}` and
    `{"op":"resolve","id":…,"resolve":bool}`; mentions are kept by their ids
    as the CLI keeps them, and a feed that's off answers 400 (the user turns
    it on with `#feed on`).
  - `POST /api/sessions/{id}/op` sends one host op from an allowlist: send,
    allow/deny, interrupt, stop, model/effort/mode, stop_task, background,
    queue ops, away/back, limit (carry on at the reset or not), context,
    tell (a subagent) and without. `send` wakes a sleeping host first
    (`host.Ensure`), as `rush session send` does. A send's images come as
    bytes (`pictures`: png, jpeg, gif or webp, at most 8, each under 20 MB, 64 MB a message);
    serve writes them to the session's scratch folder and the host reads them
    from there, so no client path ever reaches the agent.
    The answer is 202 once the session's host has done the op, 409 with why
    when it refuses, 504 when it doesn't answer in 15 seconds and 502 when it
    closes on it. A host from before protocol 13 answers nothing: there 202
    says only that the op was written to it.
    A host has them from `proto` 13 on (`GET /api/sessions`).
    A send may name its message with a `key` of the client's own (at most 200
    bytes): after an error or no answer, send it again under the same key.
    - A key the host has queued, or has handed the agent, answers 202 and does
      nothing. Only the key counts: a new key with the same text runs.
    - It holds for a session's last 200 keys and across its hosts: the next
      host takes the queue over with its keys, and remembers what was handed
      over once the agent has answered since. A host or an agent that goes
      between the hand-over and that answer leaves a key that runs again: the
      message may then be read twice, never lost.
    - One taken off the queue (`queue_remove`) is let go of: sent again, it
      runs. One edited or merged in the queue stays taken.
    - A turn that failed keeps its key: to have the message read again on
      purpose, send it under a new one.
    Four more ops need no host, and change what this machine's own list
    shows: `seen`/`unseen` (a finished session read or not) and
    `done`/`undone` (put away, or brought back).
  - `GET /api/sessions/{id}/events/before?at=MS&near=WORDS` is the page
    around a time, half of it from after: a search hit opened where it is.
    The place is found by halves of the transcript, not by paging to it;
    `near` finds what was said later in the same turn.
  - `GET /api/search?q=…` looks in every conversation on the machine, by the
    word indexes rush's own search keeps: a stream of
    `{"t":"found","e":{id,name,rank,total,hits}}` as each is found, then
    `done`. `&in=ID` is one conversation, for more of its hits.
  - `GET /api/pictures/{name}` is a picture from a conversation. A `slim`
    event says its `Ref`, `Width` and `Height` in place of its bytes; they're
    kept by what they are, at most 300 MB for 7 days. `GET
    /api/sessions/{id}/file?path=…` is a file in the session's own folder or
    what its agent kept: at most 24 MB, nothing hidden, no link that leads
    out, and never rush's own folder. `GET /api/sessions/{id}/files` lists
    the ones worth looking at, newest first: what its agent wrote with its
    edits, and what's in the folder kept for it, each `{path, name, folder,
    root: project|kept, bytes, modified, type}`, a picture with its width and
    height, and `big` on one too big to send. Builds and tools' own folders
    are left out; `cut` says there were more than 400, or more than it looked
    through.
  - `POST /api/git` runs one read-only git command (`rev-parse`, `diff`,
    `ls-files`, `log`, `show` and the like) in a session's folder, or its
    repository's top. It's how an attached session's changes view reads the
    remote's working tree.
  - `GET /api/others` lists the machine's agents' sessions that Rush didn't
    start (what the local list finds with each agent's discovery), and
    `POST /api/sessions` with `{"resume": SESSION}` carries a past one on in
    Rush with its own agent and folder. One still running in a terminal is
    only listed.
- **Hub = a serve with peers.** `remote.json` in the state folder lists other
  machines (`name`, `url`, `token`). The hub proxies `/m/<name>/api/…` to them
  with their token. Peers come from local config only, never from requests.
  Machines reach each other over Tailscale, with no enrolment or node channel.
- **Rush on the machine itself** asks serve for a pairing code, the paired
  devices and to unpair one over `serve.sock` in rush's folder, which only
  you can open: over SSH macOS won't give it the token. A machine connected
  over SSH has its sign-in put in the keychain by serve the same way; the
  socket never says one.
- **Auth.** Each serve has one random token in the keychain, or `remote-token` (0600) where there's none. Native
  clients (rush on another machine, a hub) send it as `Authorization: Bearer`.
  A device signs in once, with the token or a pairing code, at `/api/login`,
  and becomes a **device** of its own (`remote-devices.json`, 0600): its
  `HttpOnly; SameSite=Strict` cookie (`Secure` behind HTTPS) is its own random
  token, stored hashed. A cookie from before devices (the machine token) is
  made a device at the app's first request. Requests that change anything must
  be JSON POSTs, and a present `Origin` must match the host. That blocks
  cross-site form posts and other cross-site requests.
- **Remote mode** (Settings › Remote in rush) keeps serve running from login
  on, as a LaunchAgent (`com.github.0xdeafcafe.rush.serve`, log `serve.log`
  in rush's folder), reached over Tailscale unless you chose another way.
  SSH is a switch of its own. Off stops it and takes its tailnet mappings down. It
  asks launchd for an ordinary program's priority (`ProcessType` Interactive);
  as a daemon it waited behind every build: with the machine at a load of 125
  a conversation took 0.91 s to open, 6.74 s at worst, and takes 0.03 s, 0.05 s
  at worst (n = 38). The rush you open moves an older LaunchAgent onto it, once. macOS
  only; elsewhere run `rush serve` as a service of your own.
- **Serve moves onto a newer rush by itself** (`crates/rush/src/serve.rs`,
  Rust-only). Every 30 seconds it looks at its own binary; once another is
  there (an update, a build), whole, and answers `--version`, it stops
  taking requests, lets each write under way be answered (5 s at most) and
  runs the installed one in the same process. One that doesn't start leaves
  it as it was, saying so in the log. It waits while a device is using rush
  over its SSH.
- **Updating by itself.** Settings › General › *When a new rush is out*
  (`installUpdates`, off unless you set it, each machine its own) has serve
  install a release within the hour, by brew or the download as `rush
  update` does, then move onto it. The new rush has to answer `--version`;
  one that doesn't is taken out, the one before put back
  (`rust-update-before`), and that release isn't tried again
  (`rust-update-undone`). A rush built from source is never replaced. With
  it off, installing is yours: the terminal's update key, or `rush update`.
  Homebrew is ended once it says nothing for 10 minutes, and tried again
  later: on a drive that never answers it would wait for ever.
- **Sessions move with nobody there.** While no rush is open to do it,
  serve asks the sessions on an older rush to move onto the installed one,
  in place, each minute until none is left that can.
- **Pairing a device.** Settings › Remote › *Pair a device* asks serve
  (`POST /api/pair`, with the token) for a one-time code: 8 characters
  (`K7QM-3XHP`, no letters that read as others), working once, for 10
  minutes. The sheet shows it as a QR code of the machine's address with
  `#pair=CODE` (the rush bottle in its middle; error correction H, or Q from
  the size that puts an alignment pattern there), and typed, for SSH. A
  fragment never reaches a server log. The device trades the code for its cookie
  at `/api/login`. Ten wrong codes in a row void every live one. The sheet
  watches the device list and says *Paired* when the device turns up.
- **Devices.** `GET /api/devices` lists them (kind web or ssh, name from the
  app or SSH client, created, last seen, what it has open now);
  `POST /api/devices/{id}/revoke` unpairs one and ends what it has open (its
  event streams, its SSH connection and rush) at once. Last seen is written
  at most once a minute while in use, and when an SSH connection ends. Settings
  › Remote lists them; `x` twice unpairs one.
- **SSH** (`"ssh": true`): serve's own SSH server (`sshd.go`,
  golang.org/x/crypto/ssh) on `127.0.0.1:2222` (`sshListen`), and on the
  tailnet's port 2222 (`sshPort`) through `tailscale serve --tcp` while
  serve is reached over Tailscale. Its host key is ed25519, in `remote-ssh-host-key`;
  the pair sheet shows its fingerprint. Only public keys get in: a paired
  key's straight away; any other, once it has proven it holds the key, is
  asked for a pairing code (keyboard-interactive), which pairs that key. A
  session is rush itself, the whole TUI, on a pty: one rush per device, kept
  30 minutes after its connection drops. Connecting again shows the same rush
  (the terminal modes it set are sent again and a SIGWINCH has it draw it all),
  so it needs no tmux; a second connection takes it over from the first.
  `ssh host command` is refused: there's no shell, only rush.
  It never takes the one-view lock (`RUSH_VIA=ssh`): while a rush on the Mac
  holds it (`instances.Led`, read every 2s) it follows that one
  (`ui.Model.Follow`), showing and doing what you ask but leaving switching
  logins, sleep, orphans, tidying and notifications to it; with none, it
  leads, and a rush opened on the Mac later takes over.
- **No web pages** (since 2026-12-26). serve answers rush and the iPhone app
  only; anything else, a pairing link opened in a browser too, gets a line
  of text saying so. What the pages used stays, as the apps do:
  `GET /api/sessions/stream?rows=1` is a stream of slim rows (`rows.rs`),
  then only what changed, without sessions you hid or runs over for a minute,
  and `{}` every 15s when nothing does; events asked with `slim=1` leave out
  agents' raw records and pictures' data (`slim.rs`) and carry the decisions an
  answer ends with apart from its words (a part's `Decisions`), and a stream asked with
  `zip=1` is compressed.
- **The iPhone and iPad app** (`ios/`, SwiftUI, iOS 26.1+) is a native
  client of the same API, with no inference of its own. It pairs from the
  same QR code (or `rush://pair?url=…&code=…`), trading the code at
  `/api/login` for a device token it sends as the `rush_token` cookie, so
  serve treats it as any paired device (listed as `iPhone · Rush app` from its
  `RushApp/<version> (iPhone)` user agent; unpaired like any other).
  Its requests carry no `Origin`, which the origin check lets through as
  same-origin. Paired machines live in the Keychain as synchronizable
  items, so iCloud Keychain carries them to the user's other Apple
  devices. Its streams split SSE lines on bytes themselves: Foundation's
  `AsyncBytes.lines` drops the empty line that ends an event. serve sends
  only Web Push unless it has a push key (below); without one the app's alerts are local notices from background
  refreshes that read each machine's list (see `ios/README.md`).
- **Native terminal, two ways.** `rush session --on <name> list|start|send|interrupt|stop|info|watch`
  goes over HTTP; `<name>` is a peer in `remote.json` (`rush remote add`), or `self`.
  `list --others` lists sessions Rush didn't start there, and `start --resume SESSION`
  carries one on.
  And **`rush remote attach <name>`** puts that machine's sessions in this
  machine's own rush view: they list, open, show history, and take messages,
  approvals, answers, stop and queue edits like local ones (`internal/remote/attach.go`).
  Images pasted in an attached session's box are read here and sent as bytes.
  Its changes view reads the remote's git through serve (`convo.RemoteGit`,
  set to `remote.Git`), with paths kept under the placeholder folder below.
  It does it by standing in for their hosts: per remote session a local folder
  with an info file and a host socket, speaking the host protocol to the view
  and serve's HTTP to the machine, so the view is unchanged. Each shows as
  `name @machine`, marked remote (`Info.Remote`) so the view and host refuse
  local actions on it. Its folder is shown under a permissionless placeholder
  folder of rush's own (`remote-cwd/<machine>/…`), which nothing can enter, so
  a path that also exists here is never the session's. Each stand-in folder
  holds a `bridge.json` marker; attach touches or removes only folders with
  its own marker, taking another id when a derived one is already someone's.
  Attach runs in a terminal until ended (one per machine), then removes its
  folders.
- **Connecting a machine** (Rust-only, `rush-remote/src/connect.rs`). On the
  other machine: Settings › Remote › *Pair a device*, and `ctrl+y` copies its
  link. Here: `#connect LINK`, or Settings › Remote › Other machines ›
  *Connect a machine* (`HOST:PORT CODE` does too). The link's one-time code is
  traded at that machine's `/api/login` for a sign-in of this rush's own,
  kept in remote.json with `"paired": true` and sent as the cookie a device
  sends, so it works with any serve that pairs phones. That machine lists it
  under Devices and can end it; its own token never leaves it. The code goes
  to no address the link redirects to, and only over https (or to this
  machine itself). Connecting a machine again is a new sign-in, not a second
  one. `x` twice on its row takes it away.
  An open rush follows the connected machines itself, so this one needs no
  serve; where a serve or another rush follows one already, it's left to that.
  `rush remote add NAME URL TOKEN`, with the machine's token, still works.
- **What a connection can and can't do** (Rust-only). A sign-in to a machine
  lets its holder run agents there, so commands too. So:
  - *On the way.* It's sent over https, checked against the public
    authorities, or to this machine itself; plain `http://` is refused, even
    on a tailnet (`client::unsafe_url`). It follows no redirect, and a plain
    one uses no proxy.
  - *One way.* Connecting gives this rush a way in there. It gives that
    machine no way in here.
  - *A stolen sign-in.* It can't make a pairing code, here or through a hub
    (`/m/<name>/`, which passes on only named routes), so unpairing it ends
    it. Taking a machine away, or connecting again, signs the old one out
    there (`/api/logout` revokes), and says so when that couldn't be done, to
    unpair it there by hand; one unused for 90 days runs out. Pairings
    and their ends are in events.jsonl.
  - *A machine that's been taken over.* It can say anything, so what it says
    is put right as it comes in (`attach.rs`: `local_info`, `local_event`),
    before any screen has it: its folders are made clean and put under a
    placeholder nothing can enter, in its records and in its conversations'
    own events; the logins, sessions, profiles, plugins, pictures' paths and
    output files it names are dropped; its agents are all under one account,
    `@NAME`, that no login here has. Its ids are letters, digits, `-`, `_`
    and `:`; lines and lists have a limit; control characters never reach the
    terminal. Then each place that acts asks again (`Model::peer_of`, true
    even once the row has gone): ▶ and `!` run nothing, its usage limit moves
    no login, resume, fork and hand over start nothing, no process here is
    signalled for it, `/permissions`, `/hooks` and the like, and Memory,
    aren't opened on this machine's own. A link it wrote opens only when
    it's a web page's, else it's copied; a path in a reply it suggests isn't
    turned into a picture sent to it. What you click can still send it words.
  - *What an agent writes, wherever it is.* A suggested reply that is itself
    a command (`#…`, `/…`, `!…`) waits in the message box instead of going on
    the click, and "opens the link" opens web pages only.
  - *Sharing a connection.* What's in front of serve may put several people's
    requests on one connection, so a request whose body's end isn't plain
    (`Transfer-Encoding`, two lengths, one too long) is refused and its
    connection closed (`http.rs`): a body never becomes the next request.
  - *Keeping the keys.* On a Mac the sign-in to each machine is in the
    keychain, one item a sign-in, and so is this machine's own token
    (`rush_state::vault`); remote.json says only which item. A plain one from
    before is moved there and its file removed. A keychain that won't answer
    is said to be so; it never makes another token by itself. With no
    keychain (Linux) both are in files only you can read. serve keeps only a
    hash of what its devices sign in with, and a `Peer` printed says no token.
  - *Unpairing.* A device could run agents here, and an agent reads what you
    can, this machine's token too. So unpairing one also changes that token
    (`rush remote token new` does it by hand): whoever signed in with it, a
    machine added with `rush remote add` for one, is let go. What the device's
    agents already did, or read, stays done: if it was stolen, stop those
    agents and unpair this machine from others too. A device that takes
    itself away only signs out.
  - *Strangers.* Before it's signed in, a request may send 1 MB; a request's
    head has 10 seconds in all and its body a minute and what 50 KB a second
    takes; 512 connections are open at most. Ten wrong pairing codes void the
    live ones; a new one starts with all its guesses.
  - *Through a hub.* A machine's answer comes from the hub's address, so only
    its content headers pass, as JSON, events, plain text or bytes: it sets no
    cookie there and is no page. A path with a step up in it is refused.
  - *Your own sign-in provider (optional).* Pairing is how machines are let in,
    and most need no more. If you run an OpenID Connect provider (Pocket ID,
    Authelia, Authentik, Keycloak…), a machine can take its sign-in, so its
    passkey, in place of a code. On the machine to be let into:
    `rush remote oidc ISSUER CLIENT_ID` checks the provider and prints the
    callback to add there, for a public client with PKCE and no secret;
    `rush remote oidc allow YOU@EMAIL` (an address it has checked, or its id
    for you) says who's let in: nobody till you do. `#connect` with that
    machine's address alone then says enter signs you in in your browser,
    where that machine asks whether to let yours in; a code still works. Without it set, none of it is there or shown.
    serve asks the provider itself and keeps nothing of it: what comes out is a
    device of its own, listed and unpaired as any, and unpairing is what
    ends it, not the provider. Each step holds the next to the rush, the
    machine and the sign-in it began with (`oidc.rs` says how).
  - *What's left.* A program running as you can ask the keychain as rush does,
    and read what you can. And a machine you connect to sees what you send it.
- **Which machine you're on.** With a machine connected, the rule under the
  header of the Agents screen is a switch: all machines, this one, or one
  other (click it, `ctrl+] e` or `alt+e` for the next, or `#on MACHINE`). With another
  picked, the list is that machine's agents only, the rule says `ON STUDIO
  not on this machine`, and the rule, the box and its rows are in that
  machine's colour. It says "connected" only while that machine answers at
  the address remote.json has (within the last 20s), else "○ studio offline".
  Settings, Projects and Models are always this machine's, and say so while
  another is picked. A stopped agent of another machine is read from that
  machine, and shows its folder there.
- **What starts there.** With another machine picked, the box, `#new`,
  `#with`, `#model`, `#effort` and the New session sheet (shift+tab, alt+m)
  are about that machine: its harnesses, models and efforts, read from
  `/api/agents` and each one's `choices`, and its folder, the selected
  agent's project there. The box's edge says which it would start. Once
  started, the agent opens when it's listed.
- **Starting an agent there from the TUI.** In the Prompt, `#on MACHINE
  [folder] [agent=KIND] task…` sends one `POST /api/sessions` to that peer
  (the same as `rush session --on MACHINE start`). The folder is typed as the
  *machine's* path (`~` is its home, the default) and is validated there
  (absolute, allowed by its `workspaces`, not rush's own folder); it is never
  resolved as a local path. The agent, its account, model and files stay on
  that machine, which uses its own defaults. This machine's start options
  (`#new`/`#with`/`#preset`, the start sheet) and pasted images are not sent;
  images are refused. Local starts are unchanged. The session shows in the view
  once that machine is followed (within about 3s); if it isn't answering,
  `#on` says so. Nothing is retried, and while one `#on` waits another
  isn't sent (the box gets its text back). On any failure the whole command
  goes back in the Prompt, unless something was typed there meanwhile, which
  is never overwritten (the flash then carries the command). A refusal shows
  the machine's reason. If the request went out but no whole answer came back
  (a timeout, a dropped link, or a 2xx reply that couldn't be read), it says
  the session *may or may not have started*: check the list before sending it
  again.
- **Plugins and choices**, all set from Settings › Remote, and all off by
  default, so nothing is reachable from elsewhere until you say so. The
  switches are Optional bundled plugins (`internal/remote/plugins.go`), so
  Settings › Plugins and `rush plugin on|off` turn them too:
  - `remote`: remote mode, above. Turning it on or off installs or removes
    serve's LaunchAgent (the bundle's `Switched`).
  - `remote-tailscale` and `remote-cloudflared`: how other devices get to
    serve. Neither is this machine only.
  - `remote-ssh`: rush itself over SSH, above: the terminal, kept like tmux.

  And in remote.json:
  - `attachPeers`: follows each peer, as `rush remote attach` does, from serve
    and from an open rush, one of them at a time. Connecting a machine turns
    it on (shown in Settings only once there is one).

  A remote.json from before, with `reach` or `ssh`, has them moved into the
  plugins the first time it's read, and remote mode found running turns the
  `remote` plugin on. `rush serve` reads the switches every 3s
  (`remote.Expose`) and exposes itself as they say. Only the one `rush serve`
  that holds the listen port does, so two serves never compete:
  - Tailscale: `tailscale serve --bg --https=8443 http://127.0.0.1:<serve port>`
    (`tailscalePort` in remote.json picks another). It first reads `tailscale serve
    status --json` and, if that https port already serves anything, leaves it and
    says so. It removes the mapping only if it made it and it still reads as it
    made it; a failed start cleans nothing up; off-then-on waits for the old
    worker to finish first.
  - Cloudflared: a `cloudflared tunnel run --token-file` child. Turning it off
    stops only that child.

  Neither touches agents, other serve mappings, DNS, or the user's own tunnels.
- **The iPhone app's notifications** go through Apple (APNs), which takes
  them only from whoever publishes the app: `rush remote apns
  AuthKey_<ID>.p8 TEAM` keeps that key in the vault, and `off` forgets it.
  What one says is sealed (AES-256-GCM) with a key the phone made for this
  machine alone, and opened on the phone by the app's notification
  extension: Apple sees only that there's news. The phone sends its address
  and key to `POST /api/push` (`{"phone":{token,sandbox,seal}}`), and
  `GET /api/push` says whether this machine can (`phones`). Without a key
  the app looks now and then itself. A session whose subagents are still at
  work isn't told as finished. One attached from another machine is told of
  as that machine's, once; when both machines notify the phone, the later
  alert takes the earlier one's place. While you're at the serving Mac (its
  screen unlocked, a key or the mouse used within two minutes) nothing is
  sent, as the Mac tells you itself; once you've left, what still waits on
  you or stands failed is. Linux can't tell, and always sends.
- **Notifications.** serve can send Web Push (VAPID) to a browser that
  subscribed when there were pages; nothing subscribes now, and the iPhone app
  makes its own alerts. It sends
  a short notice when an agent asks for approval, asks a question, or fails. The
  notice says which agent, never what it asked.

## Safety boundaries

- There are no pages; everything under `/api` and `/m` needs a sign-in, bar
  signing in itself.
  A request with a cookie that isn't a GET must be JSON, from serve's own
  origin (`Origin` equals the configured origin or the Host; a cross-site
  `Sec-Fetch-Site` with no Origin is refused). Bearer requests (rush, a hub)
  carry no ambient credential, so they skip the origin check. CSP allows no
  script, style or frame.
- A hub forwards only `/m/<peer>/api/…`, to peers in `remote.json`, with the
  peer's token; the browser's cookie and Origin never reach a peer.
- Remote ops are an allowlist (`remoteOps`); rewinds, compacting, restarts,
  relogin and anything carrying a file path stay with the terminal there (they
  work on transcripts or accounts of the machine the view is on). An away's
  check-ins can't be less than a minute apart.
- Images cross only as bytes of an allowed type and size, written under the
  session's own scratch folder with a random name.
- Remote git runs only commands from `gitReads`, in a folder of one of the
  machine's sessions (or its repository's top), with options that write, run
  something or move the repository (`--output`, `--ext-diff`, `--textconv`,
  `-c`, `-C`, `--git-dir`, `--work-tree`, …) refused, every path or revision
  argument inside that repository, and `core.fsmonitor` and external diffs off.
  It is a reader for the changes views, not a sandbox: the token can already
  start an agent that runs anything there.
- A paired device is trusted as the token is: a web device can do what the
  app does, and an SSH device runs rush itself as you, with everything rush can
  do on this machine. Pair only your own devices; unpair a lost one in
  Settings › Remote. SSH takes no passwords: a key must prove itself before a
  code is even asked for. Serve's SSH and its tailnet mapping are tailnet only,
  like the app.
- Resuming takes only a session id from the machine's own listing of others,
  never a path.
- A remote client can't start a session in rush's own folder (tokens, push
  key), and when `remote.json` has `"workspaces": [...]` only in those folders
  (symlinks resolved).
- The iPhone app and `rush session --on` send each op once and never retry; the
  events stream (GET, which does reconnect) shows whether it landed. A send
  retried by another client carries a `key` so it's done once.
- Push: payloads follow RFC 8291 (checked against its appendix A vector in
  `push_test.go`), VAPID per RFC 8292, and only known push services' hosts are
  ever sent to.

## Deliberately left out (add when needed)

- Command journals. A send retried without a `key` can duplicate, as it can
  locally.
- Renaming devices, and pairing without rush open on the machine (a code
  comes only from Settings there, or `POST /api/pair` with the token). Rotate
  a machine's token with `rush remote token new` and restarting serve; that
  doesn't sign out devices, which have their own.
- SSH port forwarding, `exec`, subsystems (sftp) and agent forwarding: a
  session is rush and nothing else.
- SQLite, node channels, connection fencing.
- Choosing a machine on the view's other new-agent keys, the start sheet, or
  with images/presets/accounts: only `#on` targets a machine. `host.Spawn` is
  untouched and always local.
- Rewind, fork, compact and restart of an attached session: each needs the
  transcript on the view's machine, so serve would need ops of its own for them.
- Sessions Rush didn't start in the attached view's list: they're in the web
  app and `rush session --on … list --others`. A resume uses the agent's
  default account there, not necessarily the one the session was found under.

## Custom domain (e.g. `rush.example.com` over Tailscale)

A Tailscale certificate only covers `*.ts.net`. Either use the `.ts.net` name
that serve prints when reached over Tailscale, or put your own reverse proxy (Caddy and
similar) on the hub's tailnet address. Give that proxy a certificate for the
exact name, or for `*.example.com`, issued with ACME DNS-01. Point DNS
for the name at the hub's tailnet IP, either DNS-only public records or split
DNS, and proxy to `127.0.0.1:7878`. Set `"origin": "https://rush.example.com"`
in `remote.json` so push subscriptions use that one origin. A pairing link
still gives the `.ts.net` address while serve is reached over Tailscale: the
iPhone app and rush sign in to serve itself, which a proxy with a sign-in of
its own doesn't let them. Your tailnet's access rules have to let your devices
reach that port (8443 unless `remote.json` says another). Web Push
on an iPhone works only after the app is added to the Home Screen, and the
phone needs the tailnet to open the app.

## Tested, and not

Tests (`go test ./internal/remote`, run with `-race`): auth, origin and
CSRF; the hub proxy; the op allowlist and workspace rules; RFC 8291 and VAPID;
the tailscale fake binary (happy path, conflicting mapping, failed start,
mapping changed underneath, competing serves, rapid toggle, the reach switch);
`Run` ending when serving fails; every web control reaching a fake host as the
browser sends it (create, send, steer, stop, approve, always, deny, answer,
stop task, queue ops, limit, tell, away and back, an image as a file in the
session's scratch folder, bad images refused, no paths through); history as a
600-event tail with `cut`, then whole with `?full=1`; remote git's checks
(writes, options, paths outside, folders no session has) and the view's own
`convo.WorkingTree` reading a real repository through serve; others listed
newest first without Rush's own, and resumed with their own agent and folder;
and `rush remote attach` end to end as two homes and two processes, with the
host client the view uses (it lists, opens, receives the approval, allows it,
sends an image that arrives as bytes in a file on the remote while its local
path doesn't cross, is told a disallowed op isn't available, a second attach is
refused, folders go on exit).

`#on` is covered by dispatch-level tests (`internal/ui/oncmd_test.go`: a
failure puts the command back, a pending start isn't doubled, typing meanwhile
survives) and was smoked in a real TUI under tmux, in a scratch `RUSH_HOME`,
against a fake serve with plugins unused: `#on box /srv/app fix it` made one
POST, and the session showed as `fixit @box` through `rush remote attach`.
Then `rush open <alias-id> --hosted` in a second tmux window, text typed in its
composer and enter, reached the fake serve as exactly one `send` op
(`{"op":"send","text":"hello fake host"}`), with no other POST and no local
agent started. (An earlier run sent via `rush session send` instead; this one
is the typed composer.) Typing into the fleet-list Prompt too fast after
startup can drop the `#on ` prefix and start a local session: the smoke sent
keys literally, one second apart.

The real view (`rush open <id> --hosted` in tmux) opened an
attached session and a message typed there reached the fake host.

Real Tailscale (the Mac app's CLI, 2026-10-09): serve run by launchd mapped
https 8443 to itself, and the page and an authorised `/api/sessions` answered
over the tailnet name. Run outside a terminal, the app's binary is a CLI only
with `TAILSCALE_BE_CLI=1`, which serve sets.

Devices and SSH (`devices_test.go`, `sshd_test.go`): each sign-in is its own
device with its own cookie, named from its browser; revoking one locks out
only it and ends what it has open; an old cookie becomes a device. Over SSH,
with x/crypto's client against serve's server: an unpaired key is refused, a
wrong code is refused, a right one (typed in lower case with its dash) pairs
the key; reconnecting needs no code and reaches the same rush, which gets its
modes again and redraws; revoking ends that rush and the key can't get back
in. Ten wrong codes void a live one. The QR code with the bottle decodes in
OpenCV, full size and at 0.4×, for short and long tailnet names
(`TestQRLinesPNG`).

Real SSH (2026-10-09, the real `ssh` client in tmux against a serve in a
scratch `RUSH_HOME`): the unpaired key was asked for the code, the code
paired it, and rush's whole TUI drew; after the connection was killed, a new
one at another width got in with no code and showed the same rush (the
first-run dialog still open, the same process), redrawn at its width; revoking
over the API closed the connection and ended that rush.

Not verified: a real cloudflared tunnel, SSH from a phone app over the tailnet, push through Apple/Google/Mozilla, a phone, DNS, and
a live agent reading an image sent remotely,
and the attached session's changes view in a real TUI (tested through
`convo.WorkingTree`, not drawn). Not built: rewind, fork, compact and restart
on attached sessions answer "isn't available"; the attached view's list doesn't
show sessions Rush didn't start; notifications poll every 4s; peers that are
offline are skipped.

## Open questions

- **The feed is one machine's.** The list spans every peer's sessions, but
  the feed is the board of the one serve asked — each machine's board is its own (`rush-room` keeps one per
  home), and nothing merges them. Right thing or not: should the fleet
  ask each machine and interleave the boards, or is one board the point
  (agents you share a home with)? Left as one machine's for now, the
  simplest reading of "the feed" on a phone.
- **`?full=1` and the paged history are two doors to the same room.** The
  stream's whole-history mode is what *Show earlier* used; the app now
  pages instead, but `rush remote attach` still asks for `full`. Whether
  `full` should go (and attach page too) is open; both work today.
