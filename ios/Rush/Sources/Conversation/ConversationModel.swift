import Foundation
import Observation

/// A message on its way to serve.
struct Outgoing: Identifiable, Hashable {
    let id = UUID()
    let text: String
    let pictures: [Picture]
    let steer: Bool
    /// serve took it.
    var taken = false
    /// It's taken long enough to say so.
    var late = false
    var failure: String?
    /// Your messages the conversation already held when it was sent, and
    /// how many like it were queued: neither is this one.
    var held: Set<String> = []
    var queued = 0

    /// Those of out the conversation or the queue doesn't show yet. Each
    /// message there stands for one of them: "Yes" said twice is twice.
    static func left(_ out: [Outgoing], rows: [Row], queue: [String]) -> [Outgoing] {
        var out = out
        func drop(_ i: Int) { out.remove(at: i) }
        for r in rows.suffix(24) {
            guard case .you(let t, _, _) = r.kind, let i = out.firstIndex(where: { !$0.held.contains(r.id) && same($0.text, t) }) else { continue }
            drop(i)
            for n in out.indices { out[n].held.insert(r.id) }
        }
        for t in Set(queue) {
            let n = queue.count { $0 == t }
            while let i = out.firstIndex(where: { same($0.text, t) && $0.queued < n }) {
                drop(i)
                for m in out.indices where same(out[m].text, t) { out[m].queued += 1 }
            }
        }
        return out
    }

    /// Alike but for what stands for a picture, and the space around.
    private static func same(_ a: String, _ b: String) -> Bool { words(a) == words(b) }

    private static func words(_ s: String) -> String {
        s.replacing(/\[Image #\d+\] ?/, with: "").trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

/// A session's conversation as its screen reads it. The stream, and
/// everything that takes time, is ConversationFeed's; this holds what it
/// gives and sends what you do.
@MainActor @Observable
final class ConversationModel {
    let client: RushClient
    let id: String
    private(set) var info: Session
    private(set) var phase = Shown.Phase.loading
    private(set) var rows: [Row] = []
    /// The answer being written.
    private(set) var live: [MDBlock] = []
    private var allApprovals: [JSON] = []
    private var allQuestions: [JSON] = []
    private(set) var openTasks: [JSON] = []
    private(set) var more = false
    private(set) var filling = false
    private(set) var loadingEarlier = false
    private(set) var earlierFailed: String?
    private(set) var outgoing: [Outgoing] = []
    /// What you've answered that the machine hasn't taken in yet: gone from
    /// the screen as you answer, back if that fails.
    private var answered: Set<String> = []
    /// Bumped when you send, for the view to go to the end.
    private(set) var sentTick = 0
    /// One of its screens, asked for from the conversation: whoever shows it
    /// opens it and sets this back.
    var pane: Pane?
    /// What's written and not sent, kept while you look elsewhere, and
    /// when the app is gone.
    var draft = "" { didSet { if draft != oldValue { keepDraft() } } }
    /// The agents it put to work, by the call that did.
    private(set) var subs: [String: JSON] = [:]
    /// One of them with a session of its own, to go to.
    var hosted: Session?
    /// A row to go to: one of your messages, or what a search found.
    var goTo: String?
    private var decisionsDismissed = ""
    /// What you've picked on the decisions that wait.
    var deciding = Deciding()

    @ObservationIgnored private var feed: ConversationFeed!
    @ObservationIgnored private var task: Task<Void, Never>?

    init(client: RushClient, session: Session) {
        self.client = client
        id = session.id
        info = session
        draft = UserDefaults.standard.string(forKey: "draft/" + session.key) ?? ""
        feed = ConversationFeed(client: client, id: session.id) { [weak self] s in self?.show(s) }
    }

    var state: SessionState { info.state }
    var approvals: [JSON] { allApprovals.filter { !answered.contains($0["ID"].string) } }
    var questions: [JSON] { allQuestions.filter { !answered.contains($0["ID"].string) } }

    /// You've said or answered something and its own state doesn't show it
    /// yet: it's as good as at work.
    var starting: Bool {
        guard !state.atWork, phase == .live else { return false }
        if outgoing.contains(where: { $0.failure == nil }) { return true }
        return !answered.isEmpty && approvals.isEmpty && questions.isEmpty
    }

    /// It was sent while the agent was busy, so it waits for the turn.
    func waits(_ o: Outgoing) -> Bool { o.taken && !o.steer && state.atWork }
    var assets: Assets { Assets(client: client, session: id) }

    private func keepDraft() {
        UserDefaults.standard.set(draft.isEmpty ? nil : draft, forKey: "draft/" + info.key)
    }

    /// Whether any row is an agent's, which what's known of them is for.
    var hasAgents: Bool { rows.contains { if case .agent = $0.kind { true } else { false } } }

    func readSubs() async {
        guard let l = try? await subagents() else { return }
        let now = Dictionary(l.compactMap { s in s["toolUseId"].string.nonEmpty.map { ($0, s) } }, uniquingKeysWith: { $1 })
        if now != subs { subs = now }
    }

    func open(hosted h: String, name: String) {
        hosted = Session(raw: ["id": .string(h), "name": .string(name)], machine: info.machine, account: info.account)
    }

    /// Your own messages in what's loaded, the latest first.
    var prompts: [(id: String, text: String)] {
        rows.reversed().compactMap { r in
            if case .you(let t, _, _) = r.kind, !t.isEmpty { (r.id, t) } else { nil }
        }
    }

    /// What holds q in this conversation, all of it, not just what's here.
    func find(_ q: String) async throws -> [Hit] {
        var out: [Hit] = []
        for try await b in client.events("/search?q=\(client.escape(q))&in=\(client.escape(id))", lastID: nil) {
            for f in b where f.type == "found" { out += f.json["e"]["hits"].array.map(Hit.init) }
            if b.contains(where: { $0.type == "done" }) { break }
        }
        return out
    }

    /// The conversation as it was around a moment.
    func around(_ h: Hit) async throws -> [Row] { try await feed.around(h) }

    var decisions: JSON? {
        let d = info.decisions
        guard !d.isNull, d["ID"].string != decisionsDismissed, !d["Asks"].array.isEmpty else { return nil }
        return d
    }

    /// Your message goes with the answers on the card: once you've picked
    /// something yourself, unless you say otherwise. What's only suggested
    /// never goes without your word.
    var answersAlong: Bool { !deciding.empty && (deciding.along ?? deciding.touched) }

    /// Sends what you wrote, with your answers when they go along.
    func reply(_ text: String, pictures: [Picture], to d: JSON) {
        let l = [text, answersAlong ? Answers.text(d["Asks"].array, deciding) : ""].filter { !$0.isEmpty }
        decisionsDismissed = d["ID"].string
        deciding = Deciding()
        send(l.joined(separator: "\n\n"), pictures: pictures, steer: false)
    }

    /// The answers in a message not in the conversation yet.
    func replyIn(_ text: String) -> Reply? {
        guard let d = rows.last(where: { $0.block != nil })?.block else { return nil }
        let (said, rest) = Answers.read(text, d.asks)
        return said.isEmpty ? nil : Reply(to: d, said: said, rest: rest, changes: false)
    }

    /// The screens that show it: it's followed while any does. The home
    /// screen reads what it asks while the conversation itself can be open
    /// over it.
    enum Holder { case screen, home }
    @ObservationIgnored private var holders: Set<Holder> = []

    func start(for h: Holder = .screen) {
        holders.insert(h)
        run()
    }

    func stop(for h: Holder = .screen) {
        holders.remove(h)
        if holders.isEmpty { end() }
    }

    private func run() {
        guard task == nil else { return }
        let f = feed!
        task = Task.detached(priority: .userInitiated) { await f.run() }
    }

    func end() {
        task?.cancel()
        task = nil
        let f = feed!
        Task { await f.save() }
    }

    func retry() {
        task?.cancel()
        task = nil
        if rows.isEmpty { phase = .loading }
        run()
    }

    /// Only what changed is set: each is watched on its own.
    func show(_ s: Shown) {
        if phase != s.phase { phase = s.phase }
        if rows != s.rows { rows = s.rows }
        if !(live.isEmpty && s.live.isEmpty) { live = s.live }
        if allApprovals != s.approvals { allApprovals = s.approvals }
        if allQuestions != s.questions { allQuestions = s.questions }
        if !answered.isEmpty { answered.formIntersection((s.approvals + s.questions).map { $0["ID"].string }) }
        if openTasks != s.tasks { openTasks = s.tasks }
        if more != s.more { more = s.more }
        if filling != s.filling { filling = s.filling }
        if let i = s.info, i != info { info = i }
        settleOutgoing()
    }

    func loadEarlier() {
        guard more, !loadingEarlier else { return }
        loadingEarlier = true
        earlierFailed = nil
        let f = feed!
        Task {
            do { try await f.earlier() } catch { earlierFailed = error.localizedDescription }
            loadingEarlier = false
        }
    }

    func trim() {
        let f = feed!
        Task { await f.trim() }
    }

    // MARK: what you do

    @discardableResult
    func op(_ body: JSON) async -> String? {
        do {
            try await client.op(id, body)
            return nil
        } catch {
            return error.localizedDescription
        }
    }

    /// Sends a message. It shows at once; it's sent once, never retried
    /// by itself: a send that failed may still have arrived.
    func send(_ text: String, pictures: [Picture], steer: Bool) {
        var o = Outgoing(text: text, pictures: pictures, steer: steer)
        o.held = Set(rows.compactMap { if case .you = $0.kind { $0.id } else { nil } })
        o.queued = info.queue.count { $0 == text }
        outgoing.append(o)
        sentTick += 1
        Task { await deliver(o) }
    }

    func sendAgain(_ o: Outgoing) {
        mark(o.id) { $0.failure = nil }
        Task { await deliver(o) }
    }

    func discard(_ o: Outgoing) { outgoing.removeAll { $0.id == o.id } }

    private func deliver(_ o: Outgoing) async {
        var body: [String: JSON] = ["op": "send", "text": .string(o.text), "guide": .bool(o.steer)]
        if !o.pictures.isEmpty { body["pictures"] = .array(o.pictures.map(\.json)) }
        let slow = Task {
            try await Task.sleep(for: .seconds(4))
            mark(o.id) { $0.late = true }
        }
        let e = await op(.object(body))
        slow.cancel()
        mark(o.id) { $0.failure = e; $0.taken = e == nil; $0.late = false }
        guard e == nil else { return }
        settleOutgoing()
        // serve has it: if the stream never says so, don't keep it here.
        try? await Task.sleep(for: .seconds(30))
        outgoing.removeAll { $0.id == o.id && $0.taken }
    }

    private func mark(_ id: UUID, _ f: (inout Outgoing) -> Void) {
        if let i = outgoing.firstIndex(where: { $0.id == id }) { f(&outgoing[i]) }
    }

    /// Drops what the conversation or the queue now shows itself.
    private func settleOutgoing() {
        guard !outgoing.isEmpty else { return }
        let l = Outgoing.left(outgoing, rows: rows, queue: info.queue)
        if l.count != outgoing.count { outgoing = l }
    }

    func allow(_ ask: JSON, always: Bool = false) async -> String? {
        await reply(ask, ["op": "allow", "id": ask["ID"], "always": .bool(always)])
    }

    /// Answers what it asks: gone from the screen at once, back if it
    /// didn't get there.
    private func reply(_ ask: JSON, _ body: JSON) async -> String? {
        let id = ask["ID"].string
        answered.insert(id)
        let e = await op(body)
        if e != nil { answered.remove(id) }
        return e
    }

    func deny(_ ask: JSON) async -> String? {
        await reply(ask, ["op": "deny", "id": ask["ID"]])
    }

    /// Answers a question with labels picked per question's text: the input
    /// AskUserQuestion takes.
    func answer(_ q: JSON, _ picks: [String: String]) async -> String? {
        let questions: [JSON] = q["Asks"].array.map { a in
            [
                "question": a["Text"], "header": a["Header"], "multiSelect": .bool(a["Multi"].bool),
                "options": .array(a["Options"].array.map { o in
                    ["label": o["Label"], "description": o["Description"]]
                }),
            ]
        }
        var input: [String: JSON] = [
            "answers": .object(picks.mapValues { .string($0) }), "questions": .array(questions),
        ]
        if !q["Title"].string.isEmpty { input["title"] = q["Title"] }
        return await reply(q, ["op": "allow", "id": q["ID"], "input": .object(input)])
    }

    /// Changes a message that waits for the turn, where it stands. nil when
    /// it did, else why not: it may have just been sent.
    func requeue(_ i: Int, _ was: String, as text: String) async -> String? {
        await op(["op": "queue_edit", "index": .number(Double(i)), "was": .string(was), "text": .string(text)])
    }

    /// Takes one back before it's sent.
    func unqueue(_ i: Int, _ was: String) async -> String? {
        await op(["op": "queue_remove", "index": .number(Double(i)), "was": .string(was)])
    }

    /// Sends the decisions picked as your next message.
    func decide(_ d: JSON) {
        let text = Answers.text(d["Asks"].array, deciding)
        guard !text.isEmpty else { return }
        decisionsDismissed = d["ID"].string
        deciding = Deciding()
        send(text, pictures: [], steer: false)
    }

    func dismissDecisions(_ d: JSON) async -> String? {
        let was = decisionsDismissed
        decisionsDismissed = d["ID"].string
        let failed = await op(["op": "decisions_dismiss", "id": d["ID"]])
        if failed != nil { decisionsDismissed = was }
        return failed
    }

    // MARK: the tabs

    func changes() async throws -> (diff: String, untracked: [String])? {
        async let d = git(["diff", "HEAD", "--no-color", "--no-ext-diff"])
        async let u = git(["ls-files", "--others", "--exclude-standard", "--full-name", "--", ":/"])
        let (diff, un) = try await (d, u)
        guard let un else { return nil }
        // With nothing committed yet there's no HEAD to differ from.
        return (diff ?? "", un.split(separator: "\n").map(String.init))
    }

    /// What git said, or nil when it wouldn't.
    private func git(_ args: [String]) async throws -> String? {
        let v = try await client.post("/git", ["cwd": .string(info.cwd), "args": .array(args.map { .string($0) })])
        guard v["error"].string.isEmpty else { return nil }
        return Data(base64Encoded: v["out"].string).map { String(decoding: $0, as: UTF8.self) } ?? ""
    }

    func overview() async throws -> JSON {
        try await client.get("/sessions/\(client.escape(id))/overview")
    }

    /// The files its agent made (serve's list, newest first).
    func files() async throws -> JSON {
        try await client.get("/sessions/\(client.escape(id))/files")
    }

    func subagents() async throws -> [JSON] {
        try await client.get("/sessions/\(client.escape(id))/subagents")["subagents"].array
    }

    func subagentRows(_ sub: String) async throws -> [Row] { try await feed.subagent(sub) }
}
