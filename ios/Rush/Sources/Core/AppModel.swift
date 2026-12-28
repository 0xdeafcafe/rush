import Foundation
import Network
import Observation

/// The app's state: the machines it's paired with and their peers, each
/// followed live, and what the sessions screen shows of them. The work is
/// in MachineFeed and Board; this only holds what they give.
@MainActor @Observable
final class AppModel {
    private(set) var accounts: [Account] = []
    /// Every machine: the paired ones, then the peers they reach.
    private(set) var machines: [Machine] = []
    private(set) var board = Board()
    private(set) var needsYou = 0
    /// The machine a new session or the feed is of, when it isn't the one the
    /// list is narrowed to: picking it there leaves the list as it was.
    var picked: String?
    /// The list was just pulled down: the bottle's cap is off for a moment.
    private(set) var sniffing = false

    func sniff() {
        guard !sniffing else { return }
        sniffing = true
        Task {
            try? await Task.sleep(for: .seconds(2.2))
            sniffing = false
        }
    }
    /// The machine the lists are narrowed to; nil is all of them.
    var filter: String? {
        didSet {
            UserDefaults.standard.set(filter, forKey: "machine")
            picked = nil
            if filter != oldValue { rebuild(now: true) }
        }
    }
    /// How the list is grouped, with more than one machine.
    var grouping = Grouping(rawValue: UserDefaults.standard.string(forKey: "grouping") ?? "") ?? .both {
        didSet {
            UserDefaults.standard.set(grouping.rawValue, forKey: "grouping")
            if grouping != oldValue { rebuild(now: true) }
        }
    }
    /// A pairing link opened from outside (the camera, a rush:// link).
    var pendingPair: Pairing.Link?
    /// A session to open, asked for from outside the list.
    var openSession: Session?

    @ObservationIgnored private var feeds: [String: (feed: MachineFeed, task: Task<Void, Never>)] = [:]
    @ObservationIgnored private var peerTasks: [UUID: Task<Void, Never>] = [:]
    @ObservationIgnored private var conversations: [(key: String, model: ConversationModel)] = []
    @ObservationIgnored private var building: Task<Void, Never>?
    @ObservationIgnored private var again = false
    @ObservationIgnored private var running = false
    @ObservationIgnored private let paths = NWPathMonitor()

    init() {
        filter = UserDefaults.standard.string(forKey: "machine")
        accounts = AccountStore.load()
        for a in accounts { place(RushClient(account: a)) }
        // What was there last time, in the first frame.
        board = Board.build(Self.once(shown), by: grouping)
        needsYou = Board.build(Self.once(machines)).needs.count
        paths.pathUpdateHandler = { [weak self] p in
            guard p.status == .satisfied else { return }
            Task { @MainActor in self?.retryLost() }
        }
        paths.start(queue: .global(qos: .utility))
    }

    private static func once(_ l: [Machine]) -> [[Session]] { Board.fold(l.map { ($0.sessions, $0.link == .live) }) }

    // MARK: which machine

    var shown: [Machine] { filter.map { f in machines.filter { $0.id == f } }.flatMap { $0.isEmpty ? nil : $0 } ?? machines }
    /// The machine a new session, the feed and the devices are of.
    var current: Machine? { machines.first { $0.id == picked ?? filter } ?? machines.first }
    var account: Account? { accounts.first { $0.id == current?.account } ?? accounts.first }
    var client: RushClient? { current.flatMap(client(for:)) }
    var machineName: String { current?.name ?? "" }

    /// Whether what's on screen says which machine it's on: with one, there's
    /// nothing to tell apart.
    var several: Bool { machines.count > 1 }

    func client(for m: Machine) -> RushClient? {
        accounts.first { $0.id == m.account }.map { RushClient(account: $0, peer: m.peer) }
    }

    /// The client for the machine a session is on, through the pairing it
    /// was read from.
    func client(for s: Session) -> RushClient? {
        guard let a = accounts.first(where: { $0.id == s.account }) ?? account else { return nil }
        return RushClient(account: a, peer: s.machine == a.name ? "" : s.machine)
    }

    func session(_ id: String, on machine: String? = nil) -> Session? {
        for m in machines where machine == nil || m.name == machine {
            if let s = m.sessions.first(where: { $0.id == id }) { return s }
        }
        return nil
    }

    /// Where a session's question is answered: the run below it that asks,
    /// or itself.
    func asker(_ s: Session) -> Session {
        s.asking.isEmpty ? s : session(s.asking, on: s.machine) ?? s
    }

    /// Opens what a notification is about, on its machine, whether or not
    /// its list has come yet.
    func open(_ t: Alerts.Tap) {
        let m = machines.first { $0.account.uuidString == t.account && $0.name == t.machine } ?? machines.first { $0.name == t.machine }
        openSession = m?.sessions.first { $0.id == t.session }
            ?? Session(raw: ["id": .string(t.session)], machine: t.machine, account: m?.account ?? UUID(uuidString: t.account))
    }

    // MARK: pairing

    func add(_ a: Account) {
        var a = a
        // Pairing the same machine again replaces it.
        if let old = accounts.first(where: { $0.base == a.base }) {
            a.id = old.id
            a.added = old.added
            drop(old.id)
        }
        accounts.append(a)
        AccountStore.save(a)
        follow(a)
        filter = nil
    }

    func remove(_ a: Account) {
        AccountStore.delete(a.id)
        accounts.removeAll { $0.id == a.id }
        drop(a.id)
        Saved.forget(a.id)
        Seal.forget(a.id)
        rebuild(now: true)
    }

    private func drop(_ account: UUID) {
        accounts.removeAll { $0.id == account }
        peerTasks.removeValue(forKey: account)?.cancel()
        for m in machines where m.account == account { feeds.removeValue(forKey: m.id)?.task.cancel() }
        machines.removeAll { $0.account == account }
        conversations.removeAll { $0.key.hasPrefix(account.uuidString) }
        if filter?.hasPrefix(account.uuidString) == true { filter = nil }
    }

    /// Picks up machines paired on another device, through iCloud Keychain.
    private func reloadAccounts() {
        let now = AccountStore.load()
        for a in accounts where !now.contains(where: { $0.id == a.id }) { drop(a.id) }
        for a in now {
            if let i = accounts.firstIndex(where: { $0.id == a.id }) {
                if accounts[i].token != a.token || accounts[i].base != a.base {
                    drop(a.id)
                    accounts.append(a)
                }
            } else {
                accounts.append(a)
            }
        }
    }

    // MARK: following

    func resume() {
        running = true
        reloadAccounts()
        accounts.forEach(follow)
    }

    func stop() {
        running = false
        fetching?.cancel()
        fetching = nil
        peerTasks.values.forEach { $0.cancel() }
        peerTasks = [:]
        for (f, t) in feeds.values {
            t.cancel()
            Task { await f.save() }
        }
        feeds = [:]
    }

    /// Tries again now, rather than when its wait is over.
    func retry(_ m: Machine) {
        guard let c = client(for: m) else { return }
        feeds.removeValue(forKey: m.id)?.task.cancel()
        change(m.id) { $0.link = .connecting }
        follow(c)
    }

    private func retryLost() {
        guard running else { return }
        for m in machines { if case .lost = m.link { retry(m) } }
    }

    private func follow(_ a: Account) {
        running = true
        follow(RushClient(account: a))
        guard peerTasks[a.id] == nil else { return }
        peerTasks[a.id] = Task { [weak self] in
            while !Task.isCancelled {
                if let names = try? await RushClient(account: a).peers() {
                    guard let self, !Task.isCancelled else { return }
                    // One this phone is paired with itself is asked directly.
                    let own = Set(self.accounts.map(\.name))
                    for n in names where !own.contains(n) && !n.isEmpty { self.follow(RushClient(account: a, peer: n)) }
                    return
                }
                try? await Task.sleep(for: .seconds(15))
            }
        }
    }

    @discardableResult
    private func place(_ c: RushClient) -> String {
        var m = Machine(name: c.machineName, account: c.account.id, peer: c.peer)
        guard !machines.contains(where: { $0.id == m.id }) else { return m.id }
        if let old = MachineFeed.saved(c) {
            m.sessions = old.sessions
            m.heard = old.at
        }
        machines.append(m)
        return m.id
    }

    private func follow(_ c: RushClient) {
        let id = place(c)
        guard feeds[id] == nil else { return }
        let f = MachineFeed(client: c) { [weak self] n in self?.hear(n, id, c.account.id) }
        feeds[id] = (f, Task.detached(priority: .userInitiated) { await f.run() })
    }

    private func hear(_ n: MachineFeed.News, _ id: String, _ account: UUID) {
        guard feeds[id] != nil else { return }
        switch n {
        case .me(let d):
            guard let i = accounts.firstIndex(where: { $0.id == account }), accounts[i].deviceID != d, id.hasSuffix("/") else { return }
            accounts[i].deviceID = d
            AccountStore.save(accounts[i])
        case .list(let l):
            change(id) {
                $0.sessions = l
                $0.link = .live
                $0.heard = .now
            }
            rebuild()
        case .link(let k):
            change(id) {
                // Keep when it was lost, not the last time it was tried.
                if case .lost(let e, _) = k, case .lost(_, let since) = $0.link { $0.link = .lost(e, since: since) } else { $0.link = k }
            }
        }
    }

    private func change(_ id: String, _ f: (inout Machine) -> Void) {
        guard let i = machines.firstIndex(where: { $0.id == id }) else { return }
        var m = machines[i]
        f(&m)
        machines[i] = m
    }

    /// Works the board out again, at most every so often: what an agent is
    /// doing changes many times a second.
    private func rebuild(now: Bool = false) {
        if now { building?.cancel(); building = nil }
        guard building == nil else { again = true; return }
        again = false
        let lists = shown.map { ($0.sessions, $0.link == .live) }, by = grouping, old = board
        // The badge counts what every machine asks, whichever is shown.
        let every = filter == nil ? nil : machines.map { ($0.sessions, $0.link == .live) }
        building = Task { [weak self] in
            let (b, asking) = await Task.detached(priority: .userInitiated) { () -> (Board?, Int) in
                let b = Board.build(Board.fold(lists), by: by)
                return (b == old ? nil : b, every.map { Board.build(Board.fold($0)).needs.count } ?? b.needs.count)
            }.value
            guard !Task.isCancelled, let self else { return }
            if self.needsYou != asking { self.needsYou = asking }
            if let b {
                self.board = b
                self.ahead(b)
            }
            try? await Task.sleep(for: .milliseconds(600))
            guard !Task.isCancelled else { return }
            self.building = nil
            if self.again { self.rebuild() }
        }
    }

    /// Everything matching q, newest first: every machine's whole list is here.
    func search(_ q: String) async -> [SessionRow] {
        let l = shown.flatMap(\.sessions)
        return await Task.detached(priority: .userInitiated) {
            Board.search(l, q)
                .sorted { ($0.updatedAt ?? .distantPast) > ($1.updatedAt ?? .distantPast) }
                .map { SessionRow(session: $0) }
        }.value
    }

    /// What was said that holds q, in every conversation of every machine
    /// shown: each as it's found, and how many machines are still looking.
    func searchTalk(_ q: String, _ found: @escaping @MainActor (Found) -> Void) async -> [String] {
        let l = shown.compactMap { m in client(for: m).map { (m.name, $0) } }
        return await withTaskGroup(of: String?.self) { g in
            for (name, c) in l {
                g.addTask {
                    do {
                        for try await b in c.events("/search?q=\(c.escape(q))", lastID: nil) {
                            for f in b where f.type == "found" {
                                let e = f.json["e"], hits = e["hits"].array.map(Hit.init)
                                let (id, said, total) = (e["id"].string, e["name"].string, e["total"].int)
                                await MainActor.run {
                                    let s = self.session(id, on: name) ?? Session(raw: ["id": .string(id), "name": .string(said)], machine: name, account: c.account.id)
                                    found(Found(session: s, hits: hits, total: max(total, hits.count)))
                                }
                            }
                            if b.contains(where: { $0.type == "done" }) { return nil }
                        }
                        return nil
                    } catch { return Task.isCancelled ? nil : name }
                }
            }
            var failed: [String] = []
            for await n in g { if let n { failed.append(n) } }
            return failed
        }
    }

    /// One conversation with what was searched for in it.
    struct Found: Identifiable, Hashable, Sendable {
        let session: Session
        let hits: [Hit]
        let total: Int
        var id: String { session.key }
    }

    /// Marks a session read or unread, put away or brought back: here at
    /// once, and on its machine, where rush's own list has it too.
    @discardableResult
    func mark(_ s: Session, _ m: Mark) async -> String? {
        set(s, m)
        guard let c = client(for: s) else { return nil }
        do {
            try await c.op(s.id, ["op": .string(m.rawValue)])
            return nil
        } catch {
            set(s, m.undo)
            return error.localizedDescription
        }
    }

    enum Mark: String {
        case seen, unseen, done, undone
        var undo: Mark {
            switch self {
            case .seen: .unseen
            case .unseen: .seen
            case .done: .undone
            case .undone: .done
            }
        }
    }

    private func set(_ s: Session, _ m: Mark) {
        guard let i = machines.firstIndex(where: { $0.account == s.account && $0.name == s.machine }),
            let n = machines[i].sessions.firstIndex(where: { $0.id == s.id })
        else { return }
        switch m {
        case .seen: machines[i].sessions[n].finished = false
        case .unseen: machines[i].sessions[n].finished = true
        case .done: machines[i].sessions[n].done = true
        case .undone: machines[i].sessions[n].done = false
        }
        rebuild(now: true)
    }

    // MARK: conversations

    @ObservationIgnored private var fetched: [String: String] = [:]
    @ObservationIgnored private var fetching: Task<Void, Never>?

    /// Fetches what you'll open next before you do: what asks something of
    /// you and what has just finished. Each once for each time it changes,
    /// one at a time, and not on a line you pay for by the byte.
    private func ahead(_ b: Board) {
        guard running, fetching == nil, !paths.currentPath.isConstrained else { return }
        let l = (b.needs + b.finished).prefix(6).map(\.session).filter { fetched[$0.key] != $0.updatedStamp }
        guard !l.isEmpty else { return }
        for s in l { fetched[s.key] = s.updatedStamp }
        let jobs = l.compactMap { s in client(for: s).map { ($0, s.id) } }
        fetching = Task(priority: .utility) { [weak self] in
            for (c, id) in jobs where !Task.isCancelled { await ConversationFeed.prefetch(c, id) }
            self?.fetching = nil
        }
    }

    /// A session's conversation. The last few stay in memory, so going
    /// back to one is instant and only what's new is fetched.
    func conversation(_ s: Session) -> ConversationModel? {
        guard let c = client(for: s) else { return nil }
        let k = c.account.id.uuidString + "/" + s.key
        if let i = conversations.firstIndex(where: { $0.key == k }) {
            let e = conversations.remove(at: i)
            conversations.append(e)
            return e.model
        }
        let m = ConversationModel(client: c, session: s)
        conversations.append((k, m))
        if conversations.count > 10 { conversations.removeFirst().model.end() }
        return m
    }
}
