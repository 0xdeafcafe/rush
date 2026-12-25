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
    var failure: String?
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
    private(set) var approvals: [JSON] = []
    private(set) var questions: [JSON] = []
    private(set) var openTasks: [JSON] = []
    private(set) var more = false
    private(set) var filling = false
    private(set) var loadingEarlier = false
    private(set) var earlierFailed: String?
    private(set) var outgoing: [Outgoing] = []
    /// Bumped when you send, for the view to go to the end.
    private(set) var sentTick = 0
    /// What's written and not sent, kept while you look elsewhere.
    var draft = ""
    private var decisionsDismissed = ""

    @ObservationIgnored private var feed: ConversationFeed!
    @ObservationIgnored private var task: Task<Void, Never>?

    init(client: RushClient, session: Session) {
        self.client = client
        id = session.id
        info = session
        feed = ConversationFeed(client: client, id: session.id) { [weak self] s in self?.show(s) }
    }

    var state: SessionState { info.state }

    var decisions: JSON? {
        let d = info.decisions
        guard !d.isNull, d["ID"].string != decisionsDismissed, !d["Asks"].array.isEmpty else { return nil }
        return d
    }

    func start() {
        guard task == nil else { return }
        let f = feed!
        task = Task.detached(priority: .userInitiated) { await f.run() }
    }

    func stop() {
        task?.cancel()
        task = nil
        let f = feed!
        Task { await f.save() }
    }

    func retry() {
        task?.cancel()
        task = nil
        if rows.isEmpty { phase = .loading }
        start()
    }

    /// Only what changed is set: each is watched on its own.
    func show(_ s: Shown) {
        if phase != s.phase { phase = s.phase }
        if rows != s.rows { rows = s.rows }
        if !(live.isEmpty && s.live.isEmpty) { live = s.live }
        if approvals != s.approvals { approvals = s.approvals }
        if questions != s.questions { questions = s.questions }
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
        let o = Outgoing(text: text, pictures: pictures, steer: steer)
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
        if let e = await op(.object(body)) {
            mark(o.id) { $0.failure = e }
            return
        }
        mark(o.id) { $0.taken = true }
        settleOutgoing()
        // serve has it: if the stream never says so, don't keep it here.
        try? await Task.sleep(for: .seconds(8))
        outgoing.removeAll { $0.id == o.id && $0.taken }
    }

    private func mark(_ id: UUID, _ f: (inout Outgoing) -> Void) {
        if let i = outgoing.firstIndex(where: { $0.id == id }) { f(&outgoing[i]) }
    }

    /// Drops what the conversation or the queue now shows itself.
    private func settleOutgoing() {
        guard !outgoing.isEmpty else { return }
        var said = Set(info.queue)
        for r in rows.suffix(8) { if case .you(let t, _) = r.kind { said.insert(t) } }
        outgoing.removeAll { $0.taken && said.contains($0.text) }
    }

    func allow(_ ask: JSON, always: Bool = false) async -> String? {
        await op(["op": "allow", "id": ask["ID"], "always": .bool(always)])
    }

    func deny(_ ask: JSON) async -> String? {
        await op(["op": "deny", "id": ask["ID"]])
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
        return await op(["op": "allow", "id": q["ID"], "input": .object(input)])
    }

    /// Sends the decisions picked as your next message, in the block's
    /// numbering ("1a. Topic: label", "2: your words").
    func decide(_ d: JSON, picks: [Int: String], own: [Int: String]) async -> String? {
        let text = d["Asks"].array.enumerated().compactMap { n, q -> String? in
            if let w = own[n]?.trimmingCharacters(in: .whitespacesAndNewlines), !w.isEmpty {
                return "\(q["ID"].string): \(w)"
            }
            guard let pick = picks[n], let o = q["Options"].array.first(where: { $0["Label"].string == pick }) else {
                return nil
            }
            return "\(q["ID"].string)\(o["Key"].string). \(q["Header"].string): \(o["Label"].string)"
        }.joined(separator: "\n\n")
        return await settle(d, text.isEmpty ? ["op": "decisions_dismiss", "id": d["ID"]] : ["op": "send", "text": .string(text)])
    }

    func dismissDecisions(_ d: JSON) async -> String? {
        await settle(d, ["op": "decisions_dismiss", "id": d["ID"]])
    }

    /// They're put away once it's gone through, so none is lost to a bad line.
    private func settle(_ d: JSON, _ body: JSON) async -> String? {
        let failed = await op(body)
        if failed == nil { decisionsDismissed = d["ID"].string }
        return failed
    }

    // MARK: the tabs

    func changes() async throws -> (diff: String, untracked: [String]) {
        async let d = git(["diff", "HEAD", "--no-color", "--no-ext-diff"])
        async let u = git(["ls-files", "--others", "--exclude-standard", "--full-name", "--", ":/"])
        let (diff, un) = try await (d, u)
        return (diff, un.split(separator: "\n").map(String.init))
    }

    private func git(_ args: [String]) async throws -> String {
        let v = try await client.post("/git", ["cwd": .string(info.cwd), "args": .array(args.map { .string($0) })])
        let out = Data(base64Encoded: v["out"].string).flatMap { String(data: $0, encoding: .utf8) } ?? ""
        return v["error"].string.isEmpty ? out : out + "\n" + v["error"].string
    }

    func overview() async throws -> JSON {
        try await client.get("/sessions/\(client.escape(id))/overview")
    }

    func subagents() async throws -> [JSON] {
        try await client.get("/sessions/\(client.escape(id))/subagents")["subagents"].array
    }

    func subagentRows(_ sub: String) async throws -> [Row] { try await feed.subagent(sub) }
}
