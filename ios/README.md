# Rush for iPhone and iPad

A native SwiftUI client for `rush serve`. It runs nothing itself: every
session lives on your Mac (or a peer of it), and the app is a window onto
them over your tailnet, the same API rush on another computer uses
(`crates/rush-remote`, see `docs/remote.md`).

What it does:

- **Pairs** by scanning the QR code rush shows in Settings › Remote ›
  *Pair a device* (the machine's address with `#pair=CODE`), or by typing
  the address and code. The code is traded at `/api/login` for a device
  token of the app's own, kept in the Keychain; the machine's token never
  reaches the phone. `rush://pair?url=…&code=…` links work too.
- **iCloud**: paired machines are synchronizable Keychain items (on by
  default, Settings › Sync with iCloud Keychain), so every iPhone, iPad
  and Mac on the same Apple Account gets them, end-to-end encrypted. They
  share one device token: unpairing it signs them all out.
- **Sessions**, live from `/api/sessions/stream`: what needs you and what's
  working, then the rest folded by project, older ones a page at a time;
  every paired machine and what a hub reaches through its `/m/<name>` proxy.
  With more than one machine each says which it's on, and the menu at the
  top left shows one device or all, grouped by device then project, by
  device, or by project; both are remembered.
- **A session**: the conversation from `/events?resume=1&tail=1`
  (Server-Sent Events, resumed with `Last-Event-ID`), history paged back
  from `/events/before`; approvals, questions and decisions answered in
  place; a box that sends, queues, steers, attaches images and stops; and
  its agents, changes (git through `/api/git`) and overview.
  Until serve says a replay is over it's shown as on its way, with the
  machine's name and, after 5 seconds, that it's slow and a way to ask
  again; a copy saved from last time stays up meanwhile. Silence never
  counts as an empty conversation.
- **Feed** (read, chirp, reply,
  resolve) and **Settings** (machines, devices with unpairing, alerts).
- **Alerts**: serve pushes only Web Push, so the app asks iOS for
  background refreshes and posts a local notice when a session newly
  needs you, naming the agent, never what it asked.

## Build

```sh
brew install xcodegen
cd ios && xcodegen generate && open Rush.xcodeproj
```

iOS 26.1 or later (Liquid Glass). `project.yml` is the source of truth;
the `.xcodeproj` is generated from it.

Tests: `xcodebuild -project Rush.xcodeproj -scheme Rush -destination
'platform=iOS Simulator,name=<a simulator>' test`.

### Trying it against a scratch serve

```sh
RH=$(mktemp -d); python3 crates/rush-remote/testdata/mkfixture.py $RH $RH/acct $RH/proj
RUSH_HOME=$RH CLAUDE_CONFIG_DIR=$RH/acct rush serve -listen 127.0.0.1:7979 &
curl -s -X POST -H "Authorization: Bearer $(RUSH_HOME=$RH rush remote token)" \
  -H 'Content-Type: application/json' -d '{}' http://127.0.0.1:7979/api/pair
```

Debug builds read `RUSH_PAIR` (a pairing link), `RUSH_TAB`, `RUSH_OPEN` (a
session id) and `RUSH_FAKE_ASK` from the launch environment, so the
simulator (no camera, no scripted taps) can be driven with
`SIMCTL_CHILD_RUSH_…` variables and `xcrun simctl launch`.

## TestFlight

Team `6Z49PF6642`, bundle id `red.forbes.rush.app`. With an App Store
Connect API key in `ASC_KEY_ID` / `ASC_ISSUER_ID`
(`~/.appstoreconnect/private_keys/AuthKey_<id>.p8`):

```sh
cd ios && ./testflight.sh
```

It bumps the build number, archives with automatic signing through the
key, and uploads; App Store Connect then processes the build for
TestFlight.

## Keeping it fast

A real machine lists thousands of sessions (3-4 MB) and replays conversations
of 5-8 MB, so test with that much, not with a handful:

- Nothing is decoded, sorted or formatted on the UI thread. `MachineFeed`
  (the list) and `ConversationFeed` (a conversation) do it and hand over
  finished values, at most every 600 ms and 100 ms.
- Little is laid out: 30 rows of a conversation, 10 sessions of an open
  project. The rest comes a page at a time, from memory and then from serve.
- What was last seen is kept in Caches (`Saved`), so screens open with it.
- The list is `?rows=1` and a conversation `tail=1&slim=1`. An older serve
  ignores what it doesn't know of these and sends more; the app must stay
  quick with that too.
