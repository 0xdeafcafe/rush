import Foundation

/// One machine the app shows: a paired serve, or a peer reached through it.
struct Machine: Identifiable, Hashable, Sendable {
    enum Link: Equatable, Sendable {
        /// Nothing heard yet this time.
        case connecting
        case live
        /// Out of reach since then; what shows is from before.
        case lost(RushError, since: Date)
        /// The pairing is no longer good.
        case signedOut
    }

    let name: String
    let account: UUID
    /// The peer's name, or "" for the paired serve itself.
    let peer: String
    var link: Link = .connecting
    /// Newest first.
    var sessions: [Session] = []
    /// When it last said anything, across launches.
    var heard: Date?

    var id: String { account.uuidString + "/" + peer }
    /// Whether there's anything to draw yet: a list, or word it's empty.
    var known: Bool { heard != nil }

    static func == (a: Machine, b: Machine) -> Bool {
        a.id == b.id && a.link == b.link && a.heard == b.heard && a.sessions == b.sessions
    }
    func hash(into h: inout Hasher) { h.combine(id) }
}

/// Follows one machine's session list, off the UI thread: reads the
/// stream, keeps the list, saves it, and says only what changed.
///
/// serve starts with a slim row a session and then sends what changes
/// (rows.rs). An older one sends the whole list, megabytes, on each change;
/// it's read here just the same.
actor MachineFeed {
    enum News: Sendable {
        case me(String)
        case list([Session])
        case link(Machine.Link)
    }

    let client: RushClient
    private var byID: [String: Session] = [:]
    /// Whether the list has been told at all: an empty one is news once.
    private var said = false
    private var savedAt = Date.distantPast
    private var dirty = false
    private let tell: @MainActor @Sendable (News) -> Void

    init(client: RushClient, tell: @escaping @MainActor @Sendable (News) -> Void) {
        self.client = client
        self.tell = tell
    }

    static func saved(_ c: RushClient) -> (sessions: [Session], at: Date)? {
        guard let o = Saved.read(c.account.id, "list", c.peer), let l = o["sessions"] as? [[String: Any]] else { return nil }
        return (c.read(l), Date(timeIntervalSince1970: o["at"] as? Double ?? 0))
    }

    func run() async {
        var failures = 0
        while !Task.isCancelled {
            do {
                for try await batch in client.events(RushClient.rows) {
                    for f in batch {
                        if await take(f.data) { failures = 0 }
                    }
                }
                // serve closed it: it's restarting, most likely.
            } catch let e as RushError {
                if Task.isCancelled { return }
                if case .signedOut = e { return await tell(.link(.signedOut)) }
                if case .server(404, _) = e { return await poll() }
                await tell(.link(.lost(e, since: .now)))
            } catch {
                if Task.isCancelled { return }
            }
            failures += 1
            try? await Task.sleep(for: .seconds(min(30, 1 << min(failures, 5))))
        }
    }

    /// A serve with no stream is asked now and then.
    private func poll() async {
        while !Task.isCancelled {
            do {
                await replace(try await client.sessions())
            } catch let e as RushError {
                if case .signedOut = e { return await tell(.link(.signedOut)) }
                await tell(.link(.lost(e, since: .now)))
            } catch {}
            try? await Task.sleep(for: .seconds(10))
        }
    }

    private func take(_ data: Data) async -> Bool {
        guard let o = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else { return false }
        if let me = o["me"] as? String {
            await tell(.me(me))
            return true
        }
        if let l = o["rows"] ?? o["sessions"] {
            await replace(client.read(l))
            return true
        }
        // Nothing new, and it's there: {} every 15 seconds. Its other words
        // ("app") are for the web app.
        let changed = client.read(o["changed"]), gone = o["gone"] as? [String] ?? []
        guard said, !changed.isEmpty || !gone.isEmpty else { return said }
        for s in changed { byID[s.id] = s }
        for id in gone { byID[id] = nil }
        await say()
        return true
    }

    /// A fresh start of the list.
    private func replace(_ l: [Session]) async {
        let now = Dictionary(l.map { ($0.id, $0) }, uniquingKeysWith: { $1 })
        let same = said && now == byID
        byID = now
        if same { await tell(.link(.live)) } else { await say() }
    }

    private func say() async {
        let l = sorted()
        said = true
        await tell(.list(l))
        dirty = true
        if savedAt.timeIntervalSinceNow < -15 { save(l) }
    }

    private func sorted() -> [Session] {
        byID.values.sorted { a, b in
            let x = a.updatedAt ?? .distantPast, y = b.updatedAt ?? .distantPast
            return x == y ? a.id > b.id : x > y
        }
    }

    func save() { if dirty { save(sorted()) } }

    private func save(_ l: [Session]) {
        savedAt = .now
        dirty = false
        let top = l.prefix(120) + l.dropFirst(120).filter { $0.state.atWork || $0.state == .blocked }
        Saved.write(
            ["at": Date.now.timeIntervalSince1970, "sessions": top.map(\.fields)],
            client.account.id, "list", client.peer)
    }
}
