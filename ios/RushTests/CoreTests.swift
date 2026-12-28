import CryptoKit
import Foundation
import Testing

@testable import Rush

struct PairingTests {
    @Test(arguments: [
        ("https://mac.tail1234.ts.net:8443/#pair=K7QM-3XHP", "https://mac.tail1234.ts.net:8443/", "K7QM-3XHP"),
        ("https://rush.example.org/#pair=ABCDEFGH", "https://rush.example.org/", "ABCDEFGH"),
        ("rush://pair?url=https://mac.ts.net:8443&code=K7QM3XHP", "https://mac.ts.net:8443", "K7QM3XHP"),
    ])
    func parsesLinks(_ text: String, _ base: String, _ code: String) {
        let l = Pairing.parse(text)
        #expect(l?.base.absoluteString == base)
        #expect(l?.code == code)
    }

    @Test(arguments: ["https://mac.ts.net:8443/", "https://mac.ts.net/#/s/a/b", "ftp://x/#pair=A", "", "pair=ABC"])
    func refusesOthers(_ text: String) {
        #expect(Pairing.parse(text) == nil)
    }

    @Test(arguments: [
        ("mac.tail1234.ts.net", "https://mac.tail1234.ts.net:8443"),
        ("https://mac.tail1234.ts.net:9000", "https://mac.tail1234.ts.net:9000"),
        ("rush.example.org", "https://rush.example.org"),
        ("http://100.64.0.1:7878", "http://100.64.0.1:7878"),
    ])
    func typedAddresses(_ typed: String, _ want: String) {
        #expect(Pairing.base(typed: typed)?.absoluteString == want)
    }

    @Test func readsTheCookie() {
        let h = HTTPURLResponse(
            url: URL(string: "https://x")!, statusCode: 200, httpVersion: nil,
            headerFields: ["Set-Cookie": "rush_token=abc123; Path=/; Max-Age=34560000; HttpOnly; Secure; SameSite=Strict"])!
        #expect(Pairing.cookie(h, named: "rush_token") == "abc123")
        #expect(Pairing.cookie(h, named: "other") == nil)
    }
}

struct SSETests {
    /// However the network cuts it up, the same frames come out.
    @Test(arguments: [1, 2, 7, 1000])
    func framesFromAnyChunks(_ size: Int) {
        let text = ": keepalive\n\nid: 7\ndata: {\"t\":\"sent\",\"e\":{\"Text\":\"é\"}}\r\n\r\ndata: {\"e\":{},\"t\":\"info\"}\n\n"
        let all = Array(text.utf8)
        var p = SSEParser(), got: [SSEFrame] = []
        for i in stride(from: 0, to: all.count, by: size) { got += p.feed(Data(all[i..<min(all.count, i + size)])) }
        #expect(got.count == 2)
        #expect(got.first?.id == "7")
        #expect(got.first?.json["e"]["Text"].string == "é")
        #expect(got.map(\.type) == ["sent", "info"])
    }

    @Test(arguments: [("{\"t\":\"ready\"}", "ready"), ("{\"e\":null,\"t\":\"reset\"}", "reset"), ("{\"sessions\":[]}", nil)])
    func typesWithoutReading(_ data: String, _ type: String?) {
        #expect(SSEFrame(id: nil, data: Data(data.utf8)).type == type)
    }
}

struct WordsTests {
    @Test(arguments: [
        ("2026-12-21T10:00:00Z", true), ("2026-12-21T10:00:00.123456789Z", true),
        ("2026-12-21T10:00:00.5+01:00", true), ("0001-01-01T00:00:00Z", false), ("", false),
    ])
    func times(_ s: String, _ ok: Bool) {
        #expect((RushTime.parse(s) != nil) == ok)
    }

    @Test(arguments: [("/Users/sam/src/rush", "~/src/rush"), ("/home/x", "~"), ("/srv/app", "/srv/app")])
    func home(_ p: String, _ want: String) {
        #expect(Words.home(p) == want)
    }

    @Test(arguments: [
        ("/Users/sam/src/github.com/sam/rush", "sam/rush"), ("/Users/sam/src/github.com/sam/rush/.claude/worktrees/a1", "sam/rush"),
        ("~/src/github.com/sam/rush", "sam/rush"), ("/Users/sam/src/rush", "rush"), ("/srv/my.app", "my.app"), ("/Users/sam", "Home"),
    ])
    func repo(_ p: String, _ want: String) {
        #expect(Words.repo(p) == want)
    }

    @Test(arguments: [
        ("rush", true), ("Sam/Rush", true), ("https://github.com/sam/rush.git", true), ("git@github.com:sam/rush.git", true),
        ("~/src", true), ("", true), ("other", false),
    ])
    func names(_ typed: String, _ want: Bool) {
        #expect(Words.names(typed, "/Users/sam/src/github.com/sam/rush") == want)
    }

    @Test(arguments: [(999, "999"), (1500, "1.5k"), (25_000, "25k"), (1_200_000, "1.2M")])
    func tokens(_ n: Int, _ want: String) {
        #expect(Words.tokens(n) == want)
    }
}

struct ListTests {
    private func s(_ id: String, _ state: String, parent: String = "", alive: Bool = true, at: String = "2026-12-21T10:00:00Z") -> Session {
        Session(raw: ["id": .string(id), "state": .string(state), "alive": .bool(alive), "updatedAt": .string(at),
                      "meta": ["spawnedBy": .string(parent)]], machine: "mac")
    }

    @Test func needsAndWorkingFirstThenProjects() {
        func at(_ x: Session, _ cwd: String) -> Session {
            var f = x.fields
            f["cwd"] = cwd
            return Session(fields: f, machine: x.machine, account: nil)
        }
        let b = Board.build([[
            at(s("a", "idle"), "/Users/x/src/shop"), s("b", "blocked"), s("c", "working", parent: "a"),
            at(s("d", "idle", at: "2026-12-21T09:00:00Z"), "/Users/x/src/shop/.claude/worktrees/zz"),
            s("e", "working"), at(s("f", "idle", at: "2026-12-20T09:00:00Z"), "/Users/x/src/blog"),
        ]])
        #expect(b.needs.map(\.session.id) == ["b"])
        #expect(b.working.map(\.session.id) == ["a", "e"])
        let l = b.sections[0].projects
        #expect(b.sections.count == 1 && l.map(\.name) == ["shop", "blog"])
        #expect(l[0].rows.map(\.session.id) == ["d"])
        #expect(b.working[0].runsWorking == 1)
    }

    /// One agent, listed by its own machine and by one connected to that, is
    /// one row: by whichever way it's reached.
    @Test(arguments: [(true, true, ["box/40930664"]), (false, true, ["mac/6a8f3a5e"]), (true, false, ["box/40930664"]), (false, false, ["box/40930664"])])
    func aStandInIsFolded(_ box: Bool, _ mac: Bool, _ want: [String]) {
        let there = Session(fields: ["id": "40930664", "state": "blocked", "alive": true], machine: "box", account: nil)
        let here = Session(fields: ["id": Session.standIn(for: "40930664", on: "box"), "state": "blocked", "alive": true, "remote": "box"], machine: "mac", account: nil)
        #expect(Board.build(Board.fold([([here], mac), ([there], box)])).needs.map(\.id) == want)
        // The machine isn't on this phone: the stand-in is all there is.
        #expect(Board.fold([([here], mac)]).flatMap { $0 }.count == 1)
        #expect(Session(fields: here.fields, machine: "mac", account: nil).remote == "box")
    }

    /// Each session once, where it belongs: serve says what's finished, how
    /// many runs work below one, and which of them asks.
    @Test func eachSessionIsWhereItBelongs() {
        func x(_ id: String, _ state: String, _ more: [String: Any] = [:]) -> Session {
            Session(fields: ["id": id, "state": state, "alive": true, "cwd": "/w/shop", "updatedAt": "2026-12-21T10:00:00Z"].merging(more) { $1 },
                    machine: "mac", account: nil)
        }
        let b = Board.build([[
            x("finished", "idle", ["finished": true]), x("read", "idle"),
            x("away", "idle", ["done": true, "finished": false]),
            x("away-asks", "blocked", ["done": true, "needs": "approval"]),
            x("parent", "working", ["workingRuns": 2, "alive": false]), x("run", "working", ["parent": "parent"]),
            x("asks-for", "blocked", ["needs": "Fix it asks: Bash", "asking": "asker"]),
            x("asker", "blocked", ["parent": "asks-for", "needs": "Bash"]),
            // An older serve says nothing of a run on its parent.
            x("old", "idle"), x("old-run", "working", ["parent": "old"]),
            x("old2", "idle"), x("old2-run", "blocked", ["parent": "old2", "needs": "approval"]),
        ]])
        #expect(b.needs.map(\.session.id) == ["asks-for", "away-asks", "old2-run"])
        #expect(b.working.map { "\($0.session.id) \($0.runsWorking)" } == ["old 1", "parent 2"])
        #expect(b.finished.map(\.session.id) == ["finished"])
        #expect(b.sections.flatMap(\.projects).flatMap(\.rows).map(\.session.id) == ["read", "old2"])
        #expect(b.away.map(\.session.id) == ["away"])
    }

    /// The same project on two machines: one group that names both, or one
    /// under each.
    @Test(arguments: [
        (Grouping.project, ["-: shop(book+box) blog(box)"]),
        (.both, ["book: shop(book)", "box: shop(box) blog(box)"]),
        (.device, ["book: a", "box: b c"]),
    ])
    func groupsByProjectDeviceOrBoth(_ by: Grouping, _ want: [String]) {
        func on(_ m: String, _ id: String, _ cwd: String, _ at: String) -> Session {
            Session(fields: ["id": id, "state": "idle", "alive": true, "cwd": cwd, "updatedAt": at], machine: m, account: nil)
        }
        let b = Board.build([
            [on("book", "a", "/Users/x/shop", "2026-12-21T09:00:00Z")],
            [on("box", "b", "/home/x/shop", "2026-12-21T10:00:00Z"), on("box", "c", "/home/x/blog", "2026-12-20T10:00:00Z")],
            [],
        ], by: by)
        let got = b.sections.map { s in
            (s.machine ?? "-") + ": " + (s.projects.map { "\($0.name)(\($0.machines.joined(separator: "+")))" } + s.rows.map(\.session.id)).joined(separator: " ")
        }
        #expect(got == want)
        let ids = b.sections.flatMap(\.projects).map(\.id)
        #expect(Set(ids).count == ids.count, "folded and unfolded each on its own")
    }

    @Test func oneMachineIsByProject() {
        let b = Board.build([[s("a", "idle")]], by: .both)
        #expect(b.sections.map(\.machine) == [nil])
    }

    @Test func searchLooksInRuns() {
        let l = Board.search([s("parent", "idle"), s("needle", "working", parent: "parent")], "NEED")
        #expect(l.map(\.id) == ["needle"])
    }

    /// serve's slim rows: a run's parent is the row's own, and what needs you
    /// does so whether or not its host is up.
    @Test func readsSlimRows() {
        let x = Session(fields: ["id": "r", "parent": "p", "alive": false, "state": "blocked", "needs": "a decision"], machine: "mac", account: nil)
        #expect(x.parent == "p" && x.state == .blocked)
        let y = Session(fields: ["id": "r", "alive": false, "state": "idle", "failed": true, "detail": "no credit"], machine: "mac", account: nil)
        #expect(y.failed && y.state == .stopped)
        #expect(Session(fields: x.fields, machine: "mac", account: nil) == x)
    }

    @Test func aSavedSessionReadsBack() {
        let x = s("a", "working", parent: "p")
        #expect(Session(fields: x.fields, machine: "mac", account: nil) == x)
    }
}

/// What a conversation's screen is given as its stream comes.
@MainActor
struct FeedTests {
    private final class Screen { var got: [Shown] = [] }

    private func feed() -> (ConversationFeed, Screen) {
        let screen = Screen()
        let c = RushClient(account: Account(name: "mac", base: URL(string: "https://mac.test")!, token: "t"))
        return (ConversationFeed(client: c, id: "a") { screen.got.append($0) }, screen)
    }

    private func f(_ s: String, id: String? = nil) -> SSEFrame { SSEFrame(id: id, data: Data(s.utf8)) }
    private var said: SSEFrame { f(#"{"t":"message","e":{"Role":"assistant","ID":"m","Parts":[{"Kind":0,"Text":"hello"}]}}"#, id: "1") }

    /// A busy serve says it has begun and then nothing for seconds. That
    /// was taken for the end of an empty conversation: a black screen.
    @Test(arguments: [#"{"t":"reset","e":{"replay":true}}"#, #"{"e":null,"t":"reset"}"#])
    func silenceIsntAnEmptyConversation(_ reset: String) async {
        let (feed, screen) = feed()
        await feed.hear([f(reset)])
        await feed.silence()
        #expect(!screen.got.contains { $0.phase == .live })
        await feed.hear([said, f(#"{"t":"ready"}"#)])
        await feed.settled()
        #expect(screen.got.last?.phase == .live)
        #expect(screen.got.last?.rows.count == 1)
    }

    /// One that says when it's done is waited for, however little came.
    @Test func halfOfItIsntShownAsAll() async {
        let (feed, screen) = feed()
        await feed.hear([f(#"{"t":"reset","e":{"replay":true}}"#), said])
        await feed.silence()
        #expect(!screen.got.contains { $0.phase == .live })
    }

    /// One that doesn't is done once it has said something and gone quiet.
    @Test func anOlderServeIsDoneWhenQuiet() async {
        let (feed, screen) = feed()
        await feed.hear([f(#"{"e":null,"t":"reset"}"#), said])
        await feed.silence()
        #expect(screen.got.last?.phase == .live)
        #expect(screen.got.last?.rows.count == 1)
    }

    /// Fetched again, what's drawn stays until the new one is whole.
    @Test func whatsDrawnStaysWhileItLoadsAgain() async {
        let (feed, screen) = feed()
        await feed.hear([f(#"{"t":"reset","e":{"replay":true}}"#), said, f(#"{"t":"ready"}"#)])
        await feed.settled()
        await feed.hear([f(#"{"t":"reset","e":{"replay":true}}"#)])
        await feed.silence()
        #expect(screen.got.last?.phase == .updating)
        #expect(screen.got.last?.rows.count == 1)
    }
}

struct TranscriptTests {
    private func play(_ l: [(String, JSON)]) -> Transcript {
        var t = Transcript()
        for (k, v) in l { t.apply(k, v, machine: "mac", account: nil) }
        return t
    }

    private func call(_ id: String, _ kind: Int = 1) -> JSON {
        ["Role": "assistant", "Parts": [["Kind": 2, "Call": ["ID": .string(id), "Name": "Bash", "Kind": .number(Double(kind)), "Input": ["Command": "ls"]]]]]
    }

    private func output(_ id: String) -> JSON {
        ["Role": "user", "Parts": [["Kind": 3, "Output": ["CallID": .string(id), "Text": "a", "Exit": 0]]]]
    }

    private func say(_ id: String) -> JSON { ["Role": "assistant", "ID": .string(id), "Parts": [["Kind": 0, "Text": .string("said " + id)]]] }

    @Test func callsFoldIntoOneRow() {
        let t = play([
            ("sent", ["Text": "hi"]), ("message", ["Role": "user", "Parts": [["Kind": 0, "Text": "hi"]]]),
            ("message", call("c1")), ("message", output("c1")), ("message", call("c2")), ("message", say("m1")), ("delta", ["Kind": 0, "Text": "more"]),
        ])
        let r = t.rows(last: 10, atWork: true) { MDBlock.parse($0) }
        #expect(r.above == 0)
        #expect(r.rows.count == 3, "your message once, the calls as one, what it said")
        guard case .steps(let s) = r.rows[1].kind else { Issue.record("no steps"); return }
        #expect(s.map(\.id) == ["c1", "c2"])
        #expect(s[0].output?.text == "a")
        #expect(!s[0].running && s[1].running)
        #expect(t.live == "more")
    }

    private func mine(_ id: String, _ t: String) -> JSON { ["Role": "user", "ID": .string(id), "Parts": [["Kind": 0, "Text": .string(t)]]] }

    @Test func eachIsSaidByWhoSaidIt() {
        let x: JSON = ["Text": "Port the menus", "Exchange": ["Sender": ["Name": "The lead", "Kind": "codex"]]]
        let t = play([
            ("message", mine("a", "2 messages, queued while you worked. Each is its own message; take them in order.\n\n[Message 1 of 2]\nfix it\n\n[Message 2 of 2]\nClaude Code (agent 48dd3f28) finished:\n\nAll done")),
            ("message", mine("b", "Port the menus")), ("sent", x),
            ("message", mine("c", "This session is being continued from a previous conversation that ran out of context.")),
            ("message", mine("d", "Codex (agent 48dd3f28) \"Checks\" finished, failing: no credit")),
            ("sent", ["Text": "go"]), ("message", mine("e", "go")),
        ])
        let l = t.items.map { i -> String in
            switch i.kind {
            case .you(let t, _, _): "you: \(t)"
            case .note(let f, let t, let bad): "\(f)\(bad ? "!" : ""): \(t.prefix(20))"
            default: "?"
            }
        }
        #expect(l == ["you: fix it", "Claude Code: All done", "The lead: Port the menus", "Summary of what came before: This session is bein", "Checks!: no credit", "you: go"])
    }

    @Test(arguments: [
        "2 messages, queued while you worked. Each is its own message; take them in order.\n\n[Message 1 of 2]\nonly one",
        "it finished:\n\nfine", "<div>mine</div>",
    ])
    func yoursStaysYours(_ t: String) { #expect(Said.read(t) == [.you(t)]) }

    @Test func onlyTheEndIsLaidOut() {
        let t = play((0..<100).map { ("message", say("m\($0)")) })
        var formatted = 0
        let r = t.rows(last: 30, atWork: false) { formatted += 1; return MDBlock.parse($0) }
        #expect(r.rows.count == 30 && r.above == 70 && formatted == 30)
        #expect(r.rows.last?.id == "m99:0")
    }

    @Test func aPageGoesAboveOnce() {
        // The output of a call whose page wasn't loaded finds it.
        var t = play([("message", output("c1")), ("message", say("m2")), ("cut", ["cursor": "x"])])
        var old = play([("message", say("m1")), ("message", call("c1")), ("message", say("m2"))])
        old.more = false
        t.prepend(old)
        #expect(t.items.map(\.id) == ["m1:0", "c1", "m2:0"])
        if case .step(let s) = t.items[1].kind { #expect(s.output?.text == "a") }
        #expect(!t.more)
    }

    @Test func savedAndReadBack() {
        let t = play([("message", say("m1")), ("message", call("c1")), ("message", output("c1")), ("error", ["Error": "no"])])
        let b = Transcript(saved: t.saved(last: 10))
        #expect(b.items.map(\.id) == t.items.map(\.id))
        #expect(b.rows(last: 9, atWork: false) { _ in [] }.rows.map(\.id) == t.rows(last: 9, atWork: false) { _ in [] }.rows.map(\.id))
    }

    @Test func callsReadAsWords() {
        let call = { (o: JSON) in Call(raw: o).what }
        #expect(call(["Kind": 1, "Name": "Bash", "Input": ["Command": "cd /a/b; cargo test", "Description": "Run the tests"]]) == "Run the tests")
        #expect(call(["Kind": 1, "Name": "Bash", "Input": ["Command": "cargo test\necho done"]]) == "cargo test")
        #expect(call(["Kind": 0, "Name": "ToolSearch", "Input": [:]]) == "Tool search")
        #expect(call(["Kind": 0, "Name": "mcp__rush__contact_sheet", "Input": [:]]) == "Contact sheet")
    }

    @Test func asksComeAndGo() {
        var t = play([("approval", ["ID": "q1", "Call": ["Name": "Bash"]])])
        #expect(t.approvals.count == 1)
        t.apply("answered", ["ID": "q1"], machine: "mac", account: nil)
        #expect(t.approvals.isEmpty)
    }
}

struct ShowingTests {
    private func play(_ l: [(String, JSON)]) -> Transcript {
        var t = Transcript()
        for (k, v) in l { t.apply(k, v, machine: "mac", account: nil) }
        return t
    }

    private let shot: JSON = ["MediaType": "image/png", "Ref": "abc.png", "Width": 640, "Height": 480]

    @Test func picturesComeWithWhatTheyreIn() {
        let t = play([
            ("sent", ["Text": "look", "Images": ["/tmp/a.png"]]),
            ("message", ["Role": "user", "ID": "u", "Parts": [["Kind": 0, "Text": "look"], ["Kind": 4, "Image": shot]]]),
            ("message", ["Role": "user", "ID": "v", "Parts": [["Kind": 4, "Image": shot]]]),
            ("message", ["Role": "assistant", "Parts": [["Kind": 2, "Call": ["ID": "c", "Kind": 2, "Name": "Read", "Input": ["Path": "/a/b.png"]]]]]),
            ("message", ["Role": "user", "Parts": [["Kind": 3, "Output": ["CallID": "c", "Text": "", "Images": [shot]]]]]),
        ])
        #expect(t.items.count == 3, "told twice, once with its picture; one with only a picture; the read")
        for i in t.items.prefix(2) {
            guard case .you(_, _, let p) = i.kind else { Issue.record("not yours"); return }
            #expect(p == [Pic(source: .ref("abc.png"), width: 640, height: 480)])
        }
        // And in the copy it's saved as.
        guard case .step(let s)? = Transcript(saved: t.saved(last: 9)).items.last?.kind else { Issue.record("no step"); return }
        #expect(s.output?.images.first?.width == 640)
    }

    @Test func anAgentHasItsOwnRow() {
        func call(_ id: String, _ kind: Int, _ name: String) -> (String, JSON) {
            ("message", ["Role": "assistant", "Parts": [["Kind": 2, "Call": ["ID": .string(id), "Kind": .number(Double(kind)), "Name": .string(name), "Input": ["Description": "find it"]]]]])
        }
        let r = play([call("a", 1, "Bash"), call("b", 11, "Task"), call("c", 15, "mcp__rush__spawn_agent"), call("d", 1, "Bash")]).rows(last: 9, atWork: true) { MDBlock.parse($0) }.rows
        let kinds = r.map { row in
            switch row.kind {
            case .steps(let l): "steps \(l.count)"
            case .agent(let s): "agent \(s.id)"
            default: "?"
            }
        }
        #expect(kinds == ["steps 1", "agent b", "agent c", "steps 1"])
    }

    @Test(arguments: [
        ("a\nb\nc", "a\nx\nc", [" a", "-b", "+x", " c"]), ("", "new", ["+new"]), ("gone", "", ["-gone"]),
        ("a\nb", "a\nb\nc", [" a", " b", "+c"]), ("same", "same", [" same"]),
    ])
    func aDiffIsWhatChanged(_ old: String, _ new: String, _ want: [String]) { #expect(Patch.changed(old, new) == want) }

    @Test(arguments: [
        ("rs", "let x = \"héllo\"; // done — ok"), ("swift", "/* open"), ("py", "s = 'it\\'s' # 日本"), ("ts", "const a = `x ${y}` + 0x1F"),
        ("json", "{\"a\": [1, true, \"b\\"), ("sh", "echo $HOME # x"), ("sql", "select 1 -- all"), ("", "plain"), ("rs", "'"), ("c", "\""), ("yaml", "a: b"), ("rs", ""),
    ])
    func coloursNeverChangeTheText(_ language: String, _ code: String) {
        #expect(String(Highlight.text(code, language).characters) == code)
        var end = 0
        for (r, _) in Highlight.marks(code, language) {
            #expect(r.lowerBound >= end && r.upperBound <= code.utf8.count && !r.isEmpty)
            end = r.upperBound
        }
    }

    @Test func codeIsReadAsItsLanguage() {
        let s = "let n = 42 // http://x", b = Array(s.utf8)
        let m = Highlight.marks(s, "rs").map { (String(decoding: b[$0.0], as: UTF8.self), $0.1) }
        #expect(m.map(\.0) == ["let", "42", "// http://x"])
        #expect(m.map(\.1) == [.word, .number, .comment])
        #expect(Highlight.language("/a/b.d/main.rs") == "rs" && Highlight.language("Dockerfile") == "sh" && Highlight.language("LICENSE") == "license")
    }

    @Test func listsKeepTheirShape() {
        let b = MDBlock.parse("- one\n  - deep\n    more of it\n    1. deeper\n- [x] done\n\n- [ ] not yet\n\nafter")
        guard case .list(let l)? = b.first else { Issue.record("no list"); return }
        #expect(l.map { String($0.text.characters) } == ["one", "deep more of it", "deeper", "done", "not yet"])
        #expect(l.map(\.depth) == [0, 1, 2, 0, 0])
        #expect(l.map(\.ticked) == [nil, nil, nil, true, false])
        #expect(l[2].number == 1)
        #expect(b.count == 2)
    }

    @Test func fencesPicturesAndTables() {
        let b = MDBlock.parse("See:\n```rust\nfn a() {}\n```\n![the list](/tmp/list.png)\nWord\n| a | b |\n|---|---|\n| 1 | 2 |")
        #expect(b.count == 5, "\(b)")
        guard b.count == 5, case .code(let c, let l) = b[1], case .image(let p, let alt) = b[2] else { Issue.record("\(b)"); return }
        #expect(c == "fn a() {}" && l == "rust" && p == "/tmp/list.png" && alt == "the list")
    }

    @Test(arguments: [
        ("Saved `/a/shot.png` and [notes](docs/plan.md), again `/a/shot.png`.", ["/a/shot.png", "docs/plan.md"]),
        ("On [the web](https://x.y/a.md), `*.png`, `cargo test`", []),
    ])
    func filesNamed(_ t: String, _ want: [String]) { #expect(FileChips.named(t) == want) }

    @Test func aHitIsFoundInItsRow() {
        let rows = play([
            ("message", ["Role": "assistant", "ID": "a", "Parts": [["Kind": 0, "Text": "nothing here"]]]),
            ("message", ["Role": "assistant", "ID": "b", "Parts": [["Kind": 0, "Text": "The  Quick\nbrown fox jumps"]]]),
        ]).rows(last: 9, atWork: false) { MDBlock.parse($0) }.rows
        let hit = { (s: String) in Hit(["who": "agent", "snippet": .string(s), "at": 5, "ref": "t1"]) }
        #expect(PastView.place(hit("…quick brown fox"), "brown", rows) == "b:0")
        #expect(PastView.place(hit("said otherwise"), "fox quick", rows) == "b:0", "by the words when the text differs")
        #expect(PastView.place(hit("zzz"), "zzz", rows) == nil)
    }

    /// As serve seals it: nonce, words, tag (body in apns.rs).
    @Test func onlyItsKeyOpensANotice() throws {
        let mine = Data(repeating: 7, count: 32), other = Data(repeating: 8, count: 32)
        let words = Data(#"{"title":"fix","session":"ab"}"#.utf8)
        let sealed = try AES.GCM.seal(words, using: SymmetricKey(data: mine)).combined!
        let box = try AES.GCM.SealedBox(combined: sealed)
        let got = Seal.open(box, ["x": other, "y": mine])
        #expect(got?.account == "y" && got?.note["session"] == "ab")
        #expect(Seal.open(box, ["x": other]) == nil)
    }
}

struct OutgoingTests {
    private func out(_ t: String, held: Set<String> = [], queued: Int = 0) -> Outgoing {
        var o = Outgoing(text: t, pictures: [], steer: false)
        o.held = held
        o.queued = queued
        return o
    }

    private func you(_ id: String, _ t: String) -> Row { Row(id: id, rev: 0, kind: .you(t, images: 0, pics: [])) }

    /// What you sent stays on screen until the conversation has it, and
    /// then isn't there twice.
    @Test func itGoesOnceTheConversationHasIt() {
        #expect(Outgoing.left([out("Yes")], rows: [], queue: []).count == 1)
        #expect(Outgoing.left([out("Yes")], rows: [you("a", "Yes")], queue: []).isEmpty)
        #expect(Outgoing.left([out("look")], rows: [you("a", "[Image #1] look ")], queue: []).isEmpty)
    }

    /// An older message that says the same isn't this one.
    @Test func anOlderOneLikeItIsNotIt() {
        #expect(Outgoing.left([out("Yes", held: ["a"])], rows: [you("a", "Yes")], queue: []).count == 1)
        #expect(Outgoing.left([out("Yes", held: ["a"])], rows: [you("a", "Yes"), you("b", "Yes")], queue: []).isEmpty)
        #expect(Outgoing.left([out("Yes", queued: 1)], rows: [], queue: ["Yes"]).count == 1)
    }

    /// Said twice is twice: each arrival takes one away.
    @Test func eachArrivalIsOne() {
        #expect(Outgoing.left([out("Yes"), out("Yes")], rows: [you("a", "Yes")], queue: []).count == 1)
        #expect(Outgoing.left([out("Yes"), out("Yes")], rows: [], queue: ["Yes"]).count == 1)
        #expect(Outgoing.left([out("Yes"), out("Yes")], rows: [], queue: ["Yes", "Yes"]).isEmpty)
    }
}

struct FilesTests {
    private func file(_ path: String, _ kind: MadeFile.Kind, _ hoursAgo: Double, kept: Bool = false) -> MadeFile {
        let p = path.split(separator: "/").map(String.init)
        return MadeFile(
            path: "/w/" + path, name: p.last!, folder: p.dropLast().joined(separator: "/"), kept: kept, bytes: 10,
            modified: now.addingTimeInterval(-hoursAgo * 3600), kind: kind)
    }

    private let now = Date(timeIntervalSince1970: 1_790_000_000)
    private var all: [MadeFile] {
        [file("src/a.rs", .code, 30), file("shots/b.png", .image, 50, kept: true), file("shots/c.png", .image, 1, kept: true), file("plan.md", .document, 24 * 60, kept: true)]
    }

    /// Each file is under one heading, the newest first in it.
    @Test(arguments: [
        (FileGrouping.kind, ["Pictures: c.png b.png", "Documents: plan.md", "Code: a.rs"]),
        (FileGrouping.folder, ["shots: c.png b.png", "src: a.rs", "Kept for This Session: plan.md"]),
        (FileGrouping.recent, ["Today: c.png", "Yesterday: a.rs", "This Week: b.png", "Earlier: plan.md"]),
    ])
    func grouped(_ by: FileGrouping, _ want: [String]) {
        var utc = Calendar(identifier: .gregorian)
        utc.timeZone = TimeZone(identifier: "UTC")!
        #expect(by.groups(all, now: now, calendar: utc).map { "\($0.title): \($0.files.map(\.name).joined(separator: " "))" } == want)
    }

    @Test func foundByNameFolderOrType() {
        func found(_ q: String) -> Set<String> { Set(FileGrouping.kind.groups(all, matching: q).flatMap(\.files).map(\.name)) }
        #expect(found("SHOTS") == ["b.png", "c.png"])
        #expect(found("plan") == ["plan.md"])
        #expect(found("code") == ["a.rs"])
        #expect(found("nothing").isEmpty)
    }
}

struct HitTests {
    /// What was found reads as words, and what was looked for is still there.
    @Test(arguments: [
        ("/Users/me/src/app/src/theme.rs", "theme", "src/theme.rs"),
        ("/Users/me/marmalade/app/src/theme.rs", "marmalade", "marmalade/app/src/theme.rs"),
        ("see https://a.example/b/c/d for it", "see", "see https://a.example/b/c/d for it"),
        ("... - The background follows the **theme**, in `src/theme.rs` - light stays white", "theme", "... The background follows the theme, in src/theme.rs · light stays white"),
        ("## What changed\n| Screen | Before |\n|---|---|\n| Settings | 61 ms |", "settings", "What changed · Screen · Before · Settings · 61 ms"),
        ("- [x] Redraw [the plan](docs/plan.md)", "plan", "Redraw the plan"),
        ("a well-known 3 * 4 and x-y", "known", "a well-known 3 * 4 and x-y"),
        ("plain words", "", "plain words"),
    ])
    func readsAsWords(_ s: String, _ q: String, _ want: String) {
        #expect(Hit.plain(s, finding: q) == want)
    }
}
