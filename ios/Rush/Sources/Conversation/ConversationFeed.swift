import Foundation

/// What a conversation's screen draws, worked out whole off the UI thread.
struct Shown: Sendable {
    enum Phase: Equatable, Sendable {
        /// Nothing to draw yet.
        case loading
        /// The saved copy, while the current one loads.
        case updating
        case live
        /// The stream broke; what's drawn stays.
        case lost(RushError)
        /// There's nothing to draw and why.
        case failed(RushError)
    }

    var phase: Phase = .loading
    var rows: [Row] = []
    var live: [MDBlock] = []
    var approvals: [JSON] = []
    var questions: [JSON] = []
    var tasks: [JSON] = []
    var info: Session?
    /// There's more above: held back here, or on the machine.
    var more = false
    /// It's fetching what's above by itself, to fill the screen.
    var filling = false
}

/// Follows one session's stream off the UI thread, and gives what to draw
/// at most ten times a second however fast it comes. A replay is given
/// once, when it's all here, not event by event.
actor ConversationFeed {
    private static let first = 30, page = 40
    /// Fewer rows than this leave a screen part empty.
    private static let enough = 16
    private static let gap = Duration.milliseconds(100)

    private let client: RushClient
    private let id: String
    private let tell: @MainActor @Sendable (Shown) -> Void
    private var t = Transcript()
    /// What a replay builds, taken over when it's done.
    private var fresh: Transcript?
    /// serve says when this replay is over, so silence only means it's busy.
    private var says = false
    private var phase = Shown.Phase.loading
    private var last: String?
    private var most = first
    private var pending: Task<Void, Never>?
    private var quiet: Task<Void, Never>?
    private var filling = false
    private var by: ContinuousClock.Instant?
    /// Something came while the last draw was still resting.
    private var dirty = false
    /// By text: formatting it is the slow part of drawing it.
    private var formatted: [String: [MDBlock]] = [:]
    private var savedKey: String { client.peer + "/" + id }

    init(client: RushClient, id: String, tell: @escaping @MainActor @Sendable (Shown) -> Void) {
        self.client = client
        self.id = id
        self.tell = tell
    }

    func run() async {
        if t.items.isEmpty, let o = Saved.read(client.account.id, "talk", savedKey), let l = o["items"] as? [[String: Any]] {
            t = Transcript(saved: l)
            t.more = true
            phase = .updating
            await give()
        }
        var failures = 0
        while !Task.isCancelled {
            // A replay that was cut off isn't what's drawn: carrying on from
            // the middle of it would leave its start out.
            if fresh != nil {
                fresh = nil
                last = nil
            }
            do {
                let path = "/sessions/\(client.escape(id))/events?resume=1&tail=1&slim=1"
                for try await batch in client.events(path, lastID: last) {
                    if !batch.isEmpty {
                        failures = 0
                        await hear(batch)
                    }
                }
                try Task.checkCancellation()
                // Closed with nothing said but an error: it isn't there.
                if t.info == nil, fresh == nil, case .error(let e)? = t.items.last?.kind {
                    phase = .failed(.server(404, e))
                    return await give()
                }
            } catch let e as RushError {
                if Task.isCancelled { return }
                quiet?.cancel()
                phase = t.items.isEmpty ? .failed(e) : .lost(e)
                await give()
                switch e {
                case .signedOut, .server(404, _): return
                default: break
                }
            } catch { return }
            failures += 1
            try? await Task.sleep(for: .seconds(min(20, failures * 2)))
        }
    }

    /// What came on the stream, in one go.
    func hear(_ batch: [SSEFrame]) async {
        let was = phase
        for f in batch { take(f) }
        // It's back: what's said of the line is no longer so.
        if phase != was, fresh != nil { await give() }
        changed()
    }

    private func take(_ f: SSEFrame) {
        if let i = f.id { last = i.isEmpty ? nil : i }
        guard let type = f.type else { return }
        switch type {
        case "restart": last = nil
        case "reset":
            fresh = Transcript()
            says = f.json["e"]["replay"].bool
            by = nil
            phase = t.items.isEmpty ? .loading : .updating
        case "resume": phase = .live
        case "ready": settle()
        default:
            guard Transcript.drawn.contains(type) else { return }
            if fresh == nil { phase = .live }
            // The info ends an older serve's replay, near enough.
            if type == "info", fresh != nil, by == nil { by = .now + .milliseconds(400) }
            let v = f.json["e"]
            if fresh != nil { fresh!.apply(type, v, machine: client.machineName, account: client.account.id) }
            else { t.apply(type, v, machine: client.machineName, account: client.account.id) }
        }
    }

    /// The replay is all here: it takes the place of what was drawn.
    private func settle() {
        quiet?.cancel()
        quiet = nil
        phase = .live
        guard let f = fresh else { return }
        fresh = nil
        t = f
        save()
        if !filling { Task { await fill() } }
    }

    /// The end of a session that ran many tools is a few rows: what's
    /// above is fetched without being asked for, until a screen is full.
    private func fill() async {
        filling = true
        for _ in 0..<3 where t.more && t.rows(last: Self.enough, atWork: false, blocks: { _ in [] }).rows.count < Self.enough {
            await give()
            do { try await page() } catch { break }
        }
        filling = false
        await give()
    }

    private func changed() {
        if fresh != nil {
            if says { return }
            // An older serve doesn't say when its replay is over: it is
            // when nothing has come for a moment, or soon after its info
            // when an agent never stops talking.
            quiet?.cancel()
            let at = min(.now + .milliseconds(300), by ?? .now + .seconds(60))
            quiet = Task {
                try? await Task.sleep(until: at)
                guard !Task.isCancelled else { return }
                await silence()
            }
            return
        }
        guard pending == nil else {
            dirty = true
            return
        }
        dirty = false
        pending = Task {
            await give()
            try? await Task.sleep(for: Self.gap)
            pending = nil
            if dirty { changed() }
        }
    }

    /// Nothing has come for a moment, from a serve that doesn't say when
    /// it's done. With nothing here yet it hasn't begun: what's drawn stays,
    /// and the wait goes on.
    func silence() async {
        guard let f = fresh, !says, f.info != nil || !f.items.isEmpty else { return }
        settle()
        await give()
    }

    /// Once what's come has been given.
    func settled() async {
        while let p = pending { await p.value }
    }

    private func give() async {
        var s = Shown()
        s.phase = phase
        s.info = t.info
        let r = t.rows(last: most, atWork: t.info?.state.atWork ?? false) { text in
            if let b = formatted[text] { return b }
            let b = MDBlock.parse(text)
            formatted[text] = b
            return b
        }
        s.rows = r.rows
        s.more = r.above > 0 || t.more
        s.filling = filling
        s.live = t.live.isEmpty ? [] : MDBlock.parse(t.live)
        s.approvals = t.approvals
        s.questions = t.questions
        s.tasks = t.tasks.values.filter { !$0["done"].bool }.sorted { $0["ID"].string < $1["ID"].string }
        await tell(s)
    }

    /// Shows what's above: held back here, then a page from the machine.
    func earlier() async throws {
        let above = t.rows(last: most, atWork: false) { _ in [] }.above
        if above == 0 {
            guard t.more else { return }
            try await page()
        }
        most += Self.page
        await give()
    }

    /// Puts a page from the machine above.
    private func page() async throws {
        var q = "?limit=120&slim=1"
        let from = t.cursor
        if let from { q += "&cursor=\(client.escape(from))" }
        let v = try await client.get("/sessions/\(client.escape(id))/events/before\(q)")
        // Another page, or a fresh replay, was quicker.
        guard t.cursor == from else { return }
        if v["reset"].bool {
            t.more = false
            return
        }
        var old = Transcript()
        for e in v["events"].array { old.apply(e["t"].string, e["e"], machine: client.machineName, account: client.account.id) }
        old.more = v["more"].bool
        old.cursor = v["cursor"].string.nonEmpty
        t.prepend(old)
    }

    /// Back to the end: what was paged in needn't be laid out any more.
    func trim() async {
        guard most > Self.first + Self.page else { return }
        most = Self.first
        await give()
    }

    func save() {
        guard phase == .live, !t.items.isEmpty else { return }
        Saved.write(["items": t.saved(last: 60)], client.account.id, "talk", savedKey, keep: 60)
    }

    func subagent(_ sub: String) async throws -> [Row] {
        let v = try await client.get("/sessions/\(client.escape(id))/subagents/\(client.escape(sub))/events?limit=400")
        var x = Transcript()
        for e in v["events"].array { x.apply(e["t"].string, e["e"], machine: client.machineName, account: client.account.id) }
        return x.rows(last: 200, atWork: false) { MDBlock.parse($0) }.rows
    }
}
