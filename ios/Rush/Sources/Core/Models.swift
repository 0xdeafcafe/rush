import CryptoKit
import Foundation

// Typed views over serve's JSON. Field names follow the host's info file
// (crates/rush-host/src/wire.rs Info) and the web app that reads them
// (crates/rush-remote/web/app.js), which this app mirrors.

/// A session's state as the lists group it.
enum SessionState: String, CaseIterable, Sendable {
    case blocked, working, starting, idle, asleep, stopped

    /// The groups the lists draw, in order: what needs you first.
    static let groups: [SessionState] = [.blocked, .working, .idle, .asleep, .stopped]

    var group: SessionState { self == .starting ? .working : self }
    var atWork: Bool { self == .working || self == .starting }

    var title: String {
        switch self {
        case .blocked: "Needs you"
        case .working, .starting: "Working"
        case .idle: "Idle"
        case .asleep: "Asleep"
        case .stopped: "Stopped"
        }
    }

    /// The TUI's mark for it.
    var mark: String {
        switch self {
        case .blocked: "●"
        case .working, .starting: "✻"
        case .idle: "◆"
        case .asleep: "◇"
        case .stopped: "·"
        }
    }
}

/// One session as serve lists it, read once into what the app uses.
struct Session: Identifiable, Hashable, Sendable {
    let id: String
    let name: String
    let cwd: String
    let model: String
    let effort: String
    let kind: String
    let detail: String
    let needs: String
    let cost: Double
    /// What it may do without asking.
    let mode: String
    let updatedAt: Date?
    /// updatedAt as serve wrote it, for the saved copy.
    let updatedStamp: String
    let parent: String
    let state: SessionState
    /// Its last turn ended in an error, which detail says.
    let failed: Bool
    /// It finished within the day and you haven't looked at it since.
    var finished: Bool
    /// You put it away: it's out of the list until it needs you.
    var done: Bool
    /// The runs below it, however deep, that are at work.
    let workingRuns: Int
    /// The run below it that asks what `needs` says; "" when it does itself.
    let asking: String
    let queue: [String]
    let away: JSON
    let limit: JSON
    let decisions: JSON
    /// The machine it's really on, when this is another machine's stand-in
    /// for it (attach.rs in crates/rush-remote).
    let remote: String
    /// The project it's in, for grouping.
    let project: String
    /// The machine it's on (this serve, or a peer's name).
    var machine: String
    /// The pairing it was read through, so it opens there whichever
    /// machine is picked.
    var account: UUID?

    init(raw: JSON, machine: String = "", account: UUID? = nil) {
        self.init(raw.object, machine: machine, account: account, string: { $0.string }, json: { $0 })
    }

    /// From JSONSerialization's own dictionary, skipping JSON: the way a
    /// whole list is read.
    init(fields o: [String: Any], machine: String, account: UUID?) {
        self.init(o, machine: machine, account: account, string: { $0 as? String ?? "" }, json: { JSON(any: $0) })
    }

    private init<V>(_ o: [String: V], machine: String, account: UUID?, string: (V) -> String, json: (V) -> JSON) {
        func s(_ k: String) -> String { o[k].map(string) ?? "" }
        func j(_ k: String) -> JSON { o[k].map(json) ?? .null }
        id = s("id")
        name = s("name").nonEmpty ?? s("id")
        cwd = s("cwd")
        model = s("model")
        effort = s("effort")
        mode = s("permissionMode")
        kind = s("kind")
        detail = s("detail")
        needs = s("needs")
        cost = j("costUsd").double
        updatedStamp = s("updatedAt")
        updatedAt = RushTime.parse(updatedStamp)
        parent = s("parent").nonEmpty ?? j("meta")["spawnedBy"].string
        failed = j("failed").bool
        finished = j("finished").bool
        done = j("done").bool
        workingRuns = j("workingRuns").int
        asking = s("asking")
        queue = j("queue").array.map(\.string)
        away = j("away")
        limit = j("limit")
        decisions = j("decisions")
        remote = s("remote")
        let alive = j("alive")
        // What it needs stands whether or not its host is up: a decision can
        // be left for you by one that's stopped.
        state = !needs.isEmpty ? .blocked : workingRuns > 0 ? .working : !alive.isNull && !alive.bool
            ? (j("sleeping").bool ? .asleep : .stopped)
            : SessionState(rawValue: s("state")) ?? .idle
        project = Words.project(s("cwd"))
        self.machine = machine
        self.account = account
    }

    /// Back to serve's own shape, for the saved copy.
    var fields: [String: Any] {
        var o: [String: Any] = [
            "id": id, "name": name, "cwd": cwd, "model": model, "effort": effort, "kind": kind, "detail": detail,
            "needs": needs, "costUsd": cost, "state": state.rawValue, "alive": state != .asleep && state != .stopped,
            "sleeping": state == .asleep,
        ]
        if !parent.isEmpty { o["parent"] = parent }
        if failed { o["failed"] = true }
        if finished { o["finished"] = true }
        if done { o["done"] = true }
        if !remote.isEmpty { o["remote"] = remote }
        if !mode.isEmpty { o["permissionMode"] = mode }
        if workingRuns > 0 { o["workingRuns"] = workingRuns }
        if !asking.isEmpty { o["asking"] = asking }
        if !updatedStamp.isEmpty { o["updatedAt"] = updatedStamp }
        return o
    }

    var stateWords: String {
        state == .blocked ? "needs " + (needs.isEmpty ? "you" : needs) : state.rawValue
    }

    var agentName: String { Words.agent(kind) }

    /// The model as people say it, else the agent.
    var modelName: String { model.isEmpty ? agentName : Words.model(model) }

    /// What the row's second line says.
    var activity: String {
        switch state {
        case .blocked: stateWords.prefix(1).uppercased() + stateWords.dropFirst()
        case .working, .starting: detail.isEmpty ? "Working…" : detail.prefix(1).uppercased() + detail.dropFirst()
        default: detail.isEmpty ? Words.home(cwd) : detail
        }
    }

    var key: String { machine + "/" + id }

    /// The id a stand-in for machine's session id has: it's made of them
    /// (local_id in attach.rs), as the list doesn't say whose it is.
    static func standIn(for id: String, on machine: String) -> String {
        SHA256.hash(data: Data("\(machine)/\(id)/0".utf8)).prefix(4).map { String(format: "%02x", $0) }.joined()
    }

    func hash(into h: inout Hasher) { h.combine(id); h.combine(machine) }
}

/// An event on a session's stream: {"t": type, "e": body}.
struct RushEvent: Sendable {
    let t: String
    let e: JSON
}

/// A call's kind as rush numbers it (core's KINDS).
enum CallKind: Int, Sendable {
    case other = 0, shell, read, edit, write, delete, move, search, glob, fetch, web, agent, todo, ask, plan, mcp, note, think

    var symbol: String {
        switch self {
        case .shell: "terminal"
        case .read, .note: "doc.text"
        case .edit, .write: "pencil"
        case .delete: "trash"
        case .move: "arrow.right.doc.on.clipboard"
        case .search, .glob: "magnifyingglass"
        case .fetch, .web: "globe"
        case .agent: "person.2.wave.2"
        case .todo: "checklist"
        case .ask: "questionmark.bubble"
        case .plan: "list.bullet.rectangle"
        case .mcp: "puzzlepiece.extension"
        case .think: "brain"
        case .other: "circle.dotted"
        }
    }
}

/// A tool call as the conversation draws it, its line worked out once.
struct Call: Sendable, Hashable {
    let raw: JSON
    let id: String
    let name: String
    let title: String
    let kind: CallKind
    /// What it works on, in a line (callWhat in app.js).
    let what: String
    /// The small note beside it (callMore in app.js).
    let more: String
    /// The lines an edit puts in and takes out.
    let added: Int
    let removed: Int
    var input: JSON { raw["Input"] }

    init(raw: JSON) {
        self.raw = raw
        id = raw["ID"].string
        name = raw["Name"].string
        title = raw["Title"].string
        kind = CallKind(rawValue: raw["Kind"].int) ?? .other
        let i = raw["Input"]
        what = String((Self.what(kind, i).nonEmpty ?? title.nonEmpty ?? Words.tool(name)).prefix(300))
        (added, removed) = kind == .edit || kind == .write ? Self.lines(i) : (0, 0)
        more = kind == .edit || kind == .write ? "+\(added) −\(removed)" : kind == .agent ? i["Agent"].string : ""
    }

    /// Another agent put to work: rush's own tool for it, too.
    var spawns: Bool { kind == .agent || name.hasSuffix("spawn_agent") || name.hasSuffix("start_agent") }

    static func == (a: Call, b: Call) -> Bool { a.id == b.id && a.what == b.what && a.more == b.more && a.kind == b.kind }
    func hash(into h: inout Hasher) { h.combine(id); h.combine(what); h.combine(more) }

    private static func what(_ kind: CallKind, _ i: JSON) -> String {
        switch kind {
        // What it's for, in the agent's own words, reads better than the
        // start of a long command; the whole command is a tap away.
        case .shell: return i["Description"].string.nonEmpty ?? firstLine(i["Command"].string)
        case .read, .edit, .write, .note: return Words.home(i["Path"].string)
        case .move: return "\(Words.home(i["Path"].string)) → \(Words.home(i["To"].string))"
        case .search, .glob: return i["Pattern"].string
        case .fetch: return i["URL"].string
        case .web: return i["Query"].string
        case .agent: return i["Description"].string.nonEmpty ?? firstLine(i["Prompt"].string).nonEmpty ?? "subagent"
        case .todo:
            let t = i["Todos"].array.first { $0["Status"].string == "in_progress" }
            return t.map { $0["Active"].string.nonEmpty ?? $0["Label"].string } ?? "task list"
        default:
            return i["Description"].string.nonEmpty ?? Words.home(i["Path"].string).nonEmpty
                ?? i["Pattern"].string.nonEmpty ?? firstLine(i["Command"].string)
        }
    }

    private static func lines(_ i: JSON) -> (Int, Int) {
        let n = { (s: String) in s.isEmpty ? 0 : s.utf8.reduce(1) { $1 == 10 ? $0 + 1 : $0 } }
        var a = n(i["Content"].string), d = 0
        for e in i["Edits"].array {
            let c = Patch.changed(e["Old"].string, e["New"].string)
            a += c.count { $0.hasPrefix("+") }
            d += c.count { $0.hasPrefix("-") }
        }
        return (a, d)
    }

    private static func firstLine(_ s: String) -> String {
        String(s.prefix { $0 != "\n" })
    }
}

/// What a call gave back. A call can print megabytes: only what a phone
/// can show of it is kept.
struct CallOutput: Sendable, Hashable {
    static let most = 4000

    let text: String
    let cut: Bool
    let stderr: String
    let isError: Bool
    let exit: Int?
    let patches: [Patch]
    let images: [Pic]

    init(raw: JSON) {
        let t = raw["Text"].string.nonEmpty ?? raw["Stdout"].string
        text = String(t.prefix(Self.most))
        cut = t.utf8.count > text.utf8.count
        stderr = String(raw["Stderr"].string.prefix(1500))
        exit = raw["Exit"].isNull ? nil : raw["Exit"].int
        isError = raw["IsError"].bool || (raw["Exit"].isNull ? false : raw["Exit"].int != 0)
        patches = raw["Patches"].array.map { p in
            Patch(path: p["path"].string, lines: p["lines"].array.prefix(400).map(\.string),
                  old: p["oldStart"].int, new: p["newStart"].int)
        }
        images = raw["Images"].array.compactMap(Pic.init)
    }

    var json: JSON {
        var o: [String: JSON] = ["Text": .string(text), "Stderr": .string(stderr), "IsError": .bool(isError)]
        if let exit { o["Exit"] = .number(Double(exit)) }
        if !patches.isEmpty {
            o["Patches"] = .array(patches.map {
                ["path": .string($0.path), "lines": .array($0.lines.map { .string($0) }), "oldStart": .number(Double($0.old)), "newStart": .number(Double($0.new))]
            })
        }
        if !images.isEmpty { o["Images"] = .array(images.map { JSON(any: $0.json) }) }
        return .object(o)
    }
}

/// Some lines of a file as they changed: each begins with "+", "-" or " ".
struct Patch: Sendable, Hashable {
    let path: String
    let lines: [String]
    /// The line of the file it begins at, before and after; 0 when not said.
    var old = 0
    var new = 0

    /// What turns old into new, line by line, what's the same in both kept
    /// around it.
    static func changed(_ old: String, _ new: String) -> [String] {
        let a = old.isEmpty ? [] : old.components(separatedBy: "\n"), b = new.isEmpty ? [] : new.components(separatedBy: "\n")
        // Past this, working out what's the same takes longer than it's worth.
        guard a.count * b.count < 400_000 else { return a.map { "-" + $0 } + b.map { "+" + $0 } }
        let d = b.difference(from: a)
        var gone: Set<Int> = [], come: Set<Int> = []
        for c in d {
            switch c {
            case .remove(let i, _, _): gone.insert(i)
            case .insert(let i, _, _): come.insert(i)
            }
        }
        var out: [String] = [], i = 0, j = 0
        while i < a.count || j < b.count {
            if i < a.count, gone.contains(i) { out.append("-" + a[i]); i += 1 }
            else if j < b.count, come.contains(j) { out.append("+" + b[j]); j += 1 }
            else { out.append(" " + a[i]); i += 1; j += 1 }
        }
        return out
    }
}

struct Todo: Hashable, Sendable, Identifiable {
    let label: String
    let active: String
    let status: String
    var id: String { label }

    init(_ j: JSON) {
        label = j["Label"].string
        active = j["Active"].string
        status = j["Status"].string
    }
}

/// A device paired with a machine.
struct Device: Identifiable, Hashable, Sendable {
    let raw: JSON
    var id: String { raw["id"].string }
    var name: String { raw["name"].string.nonEmpty ?? "a device" }
    var kind: String { raw["kind"].string }
    var created: Date? { raw["created"].date }
    var lastSeen: Date? { raw["lastSeen"].date }
}

extension String {
    var nonEmpty: String? { isEmpty ? nil : self }
}

/// The words rush uses, as the web app says them.
enum Words {
    static func agent(_ k: String) -> String {
        [
            "": "Claude", "claude": "Claude", "codex": "Codex", "gemini": "Gemini", "kimi": "Kimi", "grok": "Grok",
            "glm": "GLM", "glm-claude": "GLM (Claude Code)", "glm-pi": "GLM (Pi)", "antigravity": "Antigravity",
        ][k] ?? k
    }

    /// A tool's name as words: ToolSearch is "Tool search", and
    /// mcp__rush__contact_sheet "Contact sheet".
    static func tool(_ name: String) -> String {
        let own = name.hasPrefix("mcp__") ? name.split(separator: "__").last.map(String.init) ?? name : name
        let w = own.replacing("_", with: " ").replacing(/([a-z])([A-Z])/) { "\($0.output.1) \($0.output.2.lowercased())" }
        return w.prefix(1).uppercased() + w.dropFirst()
    }

    /// A path with the home folder as ~.
    static func home(_ p: String) -> String {
        for root in ["/Users/", "/home/"] where p.hasPrefix(root) {
            let rest = p.dropFirst(root.count)
            return "~" + (rest.firstIndex(of: "/").map { String(rest[$0...]) } ?? "")
        }
        return p
    }

    static func repository(_ cwd: String) -> String {
        var p = Substring(cwd)
        for mark in ["/.claude/worktrees/", "/.worktrees/", "/.rush/worktrees/"] {
            if let r = p.range(of: mark) { p = p[..<r.lowerBound] }
        }
        while p.hasSuffix("/") { p = p.dropLast() }
        return String(p)
    }

    /// The project a folder is in: its last part, with rush's worktrees
    /// counted as the repository they're of.
    static func project(_ cwd: String) -> String {
        let p = repository(cwd)
        if p.isEmpty { return "Other" }
        if home(p) == "~" { return "Home" }
        return p.split(separator: "/").last.map(String.init) ?? "Other"
    }

    /// A repository as GitHub names it, when it's kept under its host:
    /// ~/src/github.com/sam/rush is sam/rush. Else its folder's name.
    static func repo(_ cwd: String) -> String {
        let parts = repository(cwd).split(separator: "/").map(String.init)
        if let host = parts.firstIndex(where: { $0.contains(".") && !$0.hasPrefix(".") }), parts.count > host + 2 {
            return parts[(host + 1)...].joined(separator: "/")
        }
        return project(cwd)
    }

    /// Whether what was typed, a name, a GitHub link or part of a path, is
    /// this repository.
    static func names(_ typed: String, _ cwd: String) -> Bool {
        var t = typed.trimmingCharacters(in: .whitespaces)
        for p in ["https://", "http://", "git@", "github.com/", "github.com:"] where t.lowercased().hasPrefix(p) { t = String(t.dropFirst(p.count)) }
        if t.hasSuffix(".git") { t = String(t.dropLast(4)) }
        while t.hasSuffix("/") { t = String(t.dropLast()) }
        return t.isEmpty || repo(cwd).localizedCaseInsensitiveContains(t) || home(cwd).localizedCaseInsensitiveContains(t)
    }

    /// A model id as people say it: claude-opus-5-5 is Opus 5.5,
    /// gpt-6.2-sol is GPT 6.2 Sol.
    static func model(_ id: String) -> String {
        var parts = id.split(separator: "-").map(String.init)
        if parts.first == "claude" { parts.removeFirst() }
        var out: [String] = []
        for p in parts {
            if let last = out.last, Int(p) != nil, last.last?.isNumber == true {
                out[out.count - 1] = last + "." + p
            } else if p.lowercased() == "gpt" || p.count <= 2 && p.first?.isLetter == true {
                out.append(p.uppercased())
            } else {
                out.append(p.prefix(1).uppercased() + p.dropFirst())
            }
        }
        return out.joined(separator: " ")
    }

    static func money(_ n: Double) -> String {
        n > 0 ? String(format: "$%.2f", n) : ""
    }

    static func tokens(_ n: Int) -> String {
        let d = Double(n)
        if n >= 1_000_000 { return String(format: "%.1fM", d / 1e6) }
        if n >= 10_000 { return "\(Int((d / 1e3).rounded()))k" }
        if n >= 1_000 { return String(format: "%.1fk", d / 1e3) }
        return "\(n)"
    }

    static func ago(_ d: Date?, now: Date = .now) -> String {
        guard let d else { return "" }
        let s = now.timeIntervalSince(d)
        if s < 45 { return "now" }
        if s < 3600 { return "\(Int((s / 60).rounded()))m" }
        if s < 86400 { return "\(Int((s / 3600).rounded()))h" }
        if s < 7 * 86400 { return "\(Int((s / 86400).rounded()))d" }
        return d.formatted(.dateTime.day().month(.abbreviated))
    }

    static func duration(ms: Int) -> String {
        let m = Int((Double(ms) / 60000).rounded())
        return m >= 60 ? "\(m / 60)h \(m % 60)m" : "\(m)m"
    }
}
