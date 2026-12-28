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
- **Home**, live from `/api/sessions/stream`: the title says where things
  stand ("Two need you"), over one list and no tabs. What needs you comes
  first, with its answer beside it: a command is allowed there only when all
  of it shows and nothing else is asked, anything longer is opened first.
  *Review Both* goes through them one after another, and one answered on its own
  offers the next. Then what stopped, what's
  working (a session is while any subagent below it is), what has finished
  and you haven't looked at, then the rest by project, and what you put
  away. Swipe to read, put away, stop, or start another beside it: the marks
  are the machine's own, so rush there shows the same. With more than one
  machine each says which it's on, and the menu at the top left shows one
  device or all, grouped by device then project, by device, or by project.
- **Search** looks at names here and, through `/api/search`, in everything
  said on every machine; a hit opens at its place, however long ago.
- **A session**: the conversation from `/events?resume=1&tail=1`
  (Server-Sent Events, resumed with `Last-Event-ID`), history paged back
  from `/events/before`; approvals, questions and decisions answered in
  place; a box that sends, queues, steers, attaches images and stops; and
  its agents, changes (git through `/api/git`), files and overview.
  Until serve says a replay is over it's shown as on its way, with the
  machine's name and, after 5 seconds, that it's slow and a way to ask
  again; a copy saved from last time stays up meanwhile. Silence never
  counts as an empty conversation.
  Pictures come after the words, once on screen, and are kept. An agent it
  started has a row of its own that opens its conversation; edits show as
  numbered diffs; code marks its language's words by weight; files an answer names open
  in place. *Find* searches all of one conversation and goes back to your own
  messages. *Files* is a gallery of what it
  made: pictures as themselves, the rest by their first lines, by type, folder
  or how recent. *Details* changes its model, effort and permissions. What you're
  writing is kept, and quick replies (yours, in Settings) are over the box when it ends on a question.
- **Feed** (read, chirp, reply,
  resolve) and **Settings**, in the menu at the top left, (machines, devices with unpairing, alerts).
- **Notifications**: at once from a machine with a push key (`rush remote
  apns`, docs/remote.md), sealed so only this phone reads them: `RushNotify`,
  the notification extension, opens them with the key both share in the
  Keychain. A tap opens the session; Reply and Mark as Read are on the
  notification (Reply asks for Face ID). Allowing something isn't: you'd be
  allowing what you can't see. For a machine without a key the app asks iOS
  for background refreshes and says when a session newly needs you.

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
session id), `RUSH_SHOW` (`agents`, `changes`, `files`, `overview`, `details`,
`find`, `new` or `review`), `RUSH_AT` (a heading to scroll to), `RUSH_SEARCH`, `RUSH_NEED` (sample cards that wait on you), `RUSH_DARK`, `RUSH_SNIFF` (as if
the list were pulled) and `RUSH_GRAB` (seconds, then Rush draws its own window
to `Documents/grab.png`) from the launch environment, so the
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

## How it looks

The bottle. Warm browns by night and creams by day, with light through amber
glass behind everything (`Backdrop`, drawn once, never moving). The accent is
that amber. The bottle's yellow and red label (`NeedLabel`) is on one thing
only, an agent that waits on you, and never decorates; red says failed or
removes, green finished or added.

A row begins with where its agent is (`Whence`): the project, then the
machine, each with its own mark. It's left out where the heading says it.

Real glass is for what floats (the bars and the box) and the few cards that
wait on you. What scrolls by the dozen, a step, a card, what you said, is a
`pane`: a clear fill with a lit rim, which looks the part and costs no blur.
Primary, secondary and tertiary text are the app's own inks (`inked`).

The logo's bottle (`Bottle`) says how your agents are, in the bar that starts
a session and at the end of a conversation: its cap is off and it fumes while
one works, and its label is gone while something waits on you, as it's on the
card that asks. Pulling the list down pops the cap too. It's drawn again only
while it fumes, Rush is in front and Reduce Motion is off.

On an iPad, or any wide window, the list stays at the left, the conversation
is in the middle at a readable width, and Agents, Changes, Files or Overview
open beside it.

## Moving between screens

Every screen over the sessions list is pushed onto the one `Router.path`,
never by a `navigationDestination` of a pushed screen's own: from there,
SwiftUI made the conversation again without end and the app hung as Agents or
Changes opened. A session's screen has the session's own `id`: put in the
place of another without one, it kept showing the first.

## Keeping it fast

A real machine lists thousands of sessions (3-4 MB) and replays conversations
of 5-8 MB, so test with that much, not with a handful:

- Nothing is decoded, sorted or formatted on the UI thread. `MachineFeed`
  (the list) and `ConversationFeed` (a conversation) do it and hand over
  finished values, at most every 600 ms and 100 ms.
- Little is laid out: 30 rows of a conversation, 10 sessions of an open
  project. The rest comes a page at a time, from memory and then from serve.
- What was last seen is kept in Caches (`Saved`), so screens open with it.
- What asks something of you or has just finished is fetched before you open
  it (`ConversationFeed.prefetch`), not on a Low Data line.
- The list is `?rows=1` and a conversation `tail=1&slim=1`. An older serve
  ignores what it doesn't know of these and sends more; the app must stay
  quick with that too.
