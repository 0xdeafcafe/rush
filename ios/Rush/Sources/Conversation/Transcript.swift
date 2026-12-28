import Foundation

/// One tool call and what it gave back.
struct Step: Identifiable, Hashable, Sendable {
    var call: Call
    var output: CallOutput?
    var running = false
    var id: String { call.id }
    var failed: Bool { output?.isError ?? false }
}

/// One thing said or done, as it's kept.
struct Item: Identifiable, Sendable {
    enum Kind: Sendable {
        case you(String, images: Int, pics: [Pic])
        case note(from: String, String, failed: Bool)
        /// What it said, and the decisions that ended with, when it did.
        case say(String, Decided?)
        case step(Step)
        case plan([Todo])
        case error(String)
    }

    let id: String
    var kind: Kind
    /// Goes up when a call changes, so its row can tell cheaply.
    var rev = 0
    /// When it was said, when that's known.
    var at: Date?
}

/// One row of the conversation: an item, or a run of tool calls folded
/// into one line.
struct Row: Identifiable, Hashable, Sendable {
    enum Kind: Sendable {
        case you(String, images: Int, pics: [Pic])
        case note(from: String, String, failed: Bool)
        case say([MDBlock], text: String)
        case steps([Step])
        /// An agent it put to work, on a row of its own.
        case agent(Step)
        case plan([Todo])
        case error(String)
    }

    /// What a row has above it, when it doesn't follow on.
    enum Mark: Hashable, Sendable {
        /// Said long after what's before it.
        case time(Date)
        /// There's more between that isn't here yet.
        case missing
    }

    var id: String
    var rev: Int
    let kind: Kind
    var at: Date?
    /// When the last of it was said.
    var till: Date?
    var mark: Mark?
    /// The decisions it ends with, and how they stand.
    var block: Decided?
    /// The answers it gives, when it's yours and gives some.
    var reply: Reply?

    static func == (a: Row, b: Row) -> Bool { a.id == b.id && a.rev == b.rev }
    func hash(into h: inout Hasher) { h.combine(id) }
}

/// Who said what of a text an agent was told as your message (said in
/// session.js): you, several of yours queued at once, another agent's
/// result, or a note.
enum Said: Equatable {
    case you(String)
    case other(from: String, String, failed: Bool)

    static func read(_ text: String) -> [Said] {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if let m = t.prefixMatch(of: /(\d+) messages, queued while you worked\. Each is its own message; take them in order\.\n\n/),
            let n = Int(m.1), n > 1, let l = parts(t[m.range.upperBound...], n) {
            return l.flatMap(read)
        }
        if let m = t.prefixMatch(of: /([^\n]{1,60}?) \(agent [\w-]{4,40}\)(?: "?([^\n]*?)"?)? finished(, failing: |:\n\n)/) {
            let name = m.2.map(String.init)?.nonEmpty ?? String(m.1)
            return [.other(from: name, String(t[m.range.upperBound...]), failed: m.3.hasPrefix(","))]
        }
        if t.prefix(700).contains("This session is being continued from a previous conversation") {
            return [.other(from: "Summary of what came before", t, failed: false)]
        }
        for (tag, from) in [("<task-notification>", "A background task"), ("<agent-message", "A subagent"),
                            ("<cross-session-message", "Another session"), ("<rush-pr-news", "Pull request news"),
                            ("<system-reminder", "Note to the agent")] where t.hasPrefix(tag) {
            let words = t.replacing(/<[^>\n]*>/, with: "").trimmingCharacters(in: .whitespacesAndNewlines)
            return [.other(from: from, words, failed: false)]
        }
        return [.you(t)]
    }

    private static func parts(_ s: Substring, _ n: Int) -> [String]? {
        var rest = s, out: [String] = []
        for i in 1...n {
            let head = "[Message \(i) of \(n)]\n"
            guard rest.hasPrefix(head) else { return nil }
            rest = rest.dropFirst(head.count)
            if i == n { out.append(String(rest)); break }
            guard let next = rest.range(of: "\n\n[Message \(i + 1) of \(n)]\n") else { return nil }
            out.append(String(rest[..<next.lowerBound]))
            rest = rest[next.lowerBound...].dropFirst(2)
        }
        return out
    }
}

/// A conversation built from its events, the way the web app builds it
/// (sessionScreen in crates/rush-remote/web/app.js). A plain value: the
/// feed keeps one, a page of history is another, set above it.
struct Transcript: Sendable {
    private(set) var items: [Item] = []
    /// The answer being written, delta by delta.
    private(set) var live = ""
    private(set) var approvals: [JSON] = []
    private(set) var questions: [JSON] = []
    private(set) var tasks: [String: JSON] = [:]
    private(set) var info: Session?
    /// There's older history to page back to, from here.
    var more = false
    var cursor: String?
    /// Outputs whose call is in a page not loaded yet.
    private var orphans: [String: CallOutput] = [:]
    private var ids: Set<String> = []
    private var count = 0
    /// When what comes now was said, by the last that told.
    private var clock: Date?

    /// The event types that change what's drawn; the rest needn't be read.
    static let drawn: Set<String> = [
        "stamp", "cut", "sent", "delta", "message", "call_updated", "approval", "question", "approval_cancelled", "answered",
        "task_started", "task_updated", "task_done", "task_progress", "background", "plan", "turn_end", "error", "info",
    ]

    init() {}

    private mutating func put(_ k: Item.Kind, id: String = "") {
        count += 1
        var i = id.isEmpty ? "n\(count)" : id
        if ids.contains(i) { i += "#\(count)" }
        ids.insert(i)
        items.append(Item(id: i, kind: k, at: clock))
    }

    /// at is when it was said, in ms, as serve tells of what's from before.
    mutating func apply(_ t: String, _ v: JSON, at: Double = 0, machine: String, account: UUID?) {
        if at > 0 { clock = Date(timeIntervalSince1970: at / 1000) }
        switch t {
        case "stamp":
            clock = v["At"].date ?? clock
        case "cut":
            more = true
            cursor = v["cursor"].string.nonEmpty
        case "sent":
            live = ""
            let x = v["Exchange"]
            if x.isNull {
                you(v["Text"].string, images: v["Images"].array.count, pics: v["Images"].array.compactMap(Pic.init), id: "")
            } else {
                note(from: x["Sender"]["Name"].string.nonEmpty ?? Words.agent(x["Sender"]["Kind"].string), v["Text"].string, id: "")
            }
        case "delta":
            if v["Kind"].int == 0 { live += v["Text"].string }
        case "message":
            message(v)
        case "call_updated":
            let c = Call(raw: v["Call"])
            change(c.id) { $0.call = c }
        case "approval", "question":
            answered(v["ID"].string)
            if t == "approval" { approvals.append(v) } else { questions.append(v) }
        case "approval_cancelled", "answered":
            answered(v["ID"].string)
        case "task_started", "task_updated", "task_done", "task_progress", "background":
            task(t, v)
        case "plan":
            let todos = v["Todos"].array.map(Todo.init)
            // One plan, where it was last changed.
            items.removeAll { if case .plan = $0.kind { true } else { false } }
            if !todos.isEmpty { put(.plan(todos)) }
        case "turn_end":
            live = ""
            if !v["Err"].string.isEmpty { fail(v["Err"].string) }
        case "error":
            fail(v["Error"].string)
        case "info":
            let s = Session(raw: v, machine: machine, account: account)
            info = s
            if s.state != .blocked {
                approvals = []
                questions = []
            }
        default:
            break
        }
    }

    private mutating func message(_ v: JSON) {
        guard v["Parent"].string.isEmpty else { return }
        let mid = v["ID"].string
        let mine = v["Role"].string == "assistant"
        let parts = v["Parts"].array
        // Pictures you sent come beside your words, each its own part.
        let pics = mine || v["Injected"].bool ? [] : parts.filter { $0["Kind"].int == 4 }.compactMap { Pic($0["Image"]) }
        var shown = pics.isEmpty
        for (n, p) in parts.enumerated() {
            let id = mid.isEmpty ? "" : "\(mid):\(n)"
            switch p["Kind"].int {
            case 0:
                let text = p["Text"].string.trimmingCharacters(in: .whitespacesAndNewlines)
                if text.isEmpty { continue }
                if mine {
                    live = ""
                    put(.say(text, Decided(id: id, p["Decisions"])), id: id)
                } else if !v["Injected"].bool {
                    you(text, images: shown ? 0 : pics.count, pics: shown ? [] : pics, id: id)
                    shown = true
                }
            case 2 where mine && !p["Call"].isNull:
                let c = Call(raw: p["Call"])
                put(.step(Step(call: c, output: orphans.removeValue(forKey: c.id))), id: c.id)
            case 3 where !p["Output"].isNull:
                let o = CallOutput(raw: p["Output"]), id = p["Output"]["CallID"].string
                if !change(id, { $0.output = o }) { orphans[id] = o }
            default: break
            }
        }
        if !shown { you("", images: pics.count, pics: pics, id: mid.isEmpty ? "" : mid + ":pics") }
    }

    /// Your message: said once, though the host tells of it when it's sent
    /// and the agent again when it takes it.
    private mutating func you(_ text: String, images: Int, pics: [Pic] = [], id: String) {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if t.isEmpty && images == 0 { return }
        // An agent is told everything as a message of yours: each is put as
        // whoever's it is.
        for (n, s) in Said.read(t).enumerated() {
            let id = id.isEmpty || n == 0 ? id : "\(id).\(n)"
            switch s {
            case .you(let t):
                let had = items.indices.suffix(6).last {
                    switch items[$0].kind {
                    case .you(let x, _, _), .note(_, let x, _): x == t
                    default: false
                    }
                }
                if let i = had {
                    // Told again, now with its pictures.
                    if case .you(let x, _, let was) = items[i].kind, was.isEmpty, !pics.isEmpty {
                        items[i].kind = .you(x, images: pics.count, pics: pics)
                    }
                } else { put(.you(t, images: images, pics: pics), id: id) }
            case .other(let from, let t, let failed): note(from: from, t, failed: failed, id: id)
            }
        }
    }

    /// What another agent handed it, or a note that's nobody's.
    private mutating func note(from: String, _ text: String, failed: Bool = false, id: String) {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        for i in items.indices.suffix(6) {
            switch items[i].kind {
            case .note(_, let x, _) where x == t: return
            // Drawn as yours before it was said whose it is.
            case .you(let x, _, _) where x == t:
                items[i].kind = .note(from: from, t, failed: failed)
                return
            default: break
            }
        }
        put(.note(from: from, t, failed: failed), id: id)
    }

    private mutating func fail(_ e: String) {
        if e.isEmpty { return }
        if case .error(let was)? = items.last?.kind, was == e { return }
        put(.error(e))
    }

    @discardableResult
    private mutating func change(_ call: String, _ f: (inout Step) -> Void) -> Bool {
        // From the end: an output follows close on its call.
        guard let i = items.lastIndex(where: { if case .step(let s) = $0.kind { s.id == call } else { false } }),
            case .step(var s) = items[i].kind
        else { return false }
        f(&s)
        items[i].kind = .step(s)
        items[i].rev += 1
        return true
    }

    private mutating func answered(_ id: String) {
        approvals.removeAll { $0["ID"].string == id }
        questions.removeAll { $0["ID"].string == id }
    }

    private mutating func task(_ t: String, _ v: JSON) {
        let id = v["ID"].string
        var o = tasks[id]?.object ?? ["ID": v["ID"]]
        switch t {
        case "task_started":
            tasks[id] = v
            return
        case "task_progress":
            guard tasks[id] != nil else { return }
            o["status"] = .string(v["Summary"].string.nonEmpty ?? v["LastTool"].string)
        case "background":
            let now = v["Tasks"].array
            let ids = Set(now.map { $0["ID"].string })
            for (k, x) in tasks where !ids.contains(k) {
                var o = x.object
                o["done"] = true
                tasks[k] = .object(o)
            }
            for x in now {
                var o = tasks[x["ID"].string]?.object ?? [:]
                o.merge(x.object) { $1 }
                o["done"] = false
                tasks[x["ID"].string] = .object(o)
            }
            return
        default:
            if !v["Status"].string.isEmpty || t == "task_done" {
                o["done"] = true
                o["status"] = .string(v["Err"].string.nonEmpty ?? v["Summary"].string)
            }
            if !v["Label"].string.isEmpty { o["Label"] = v["Label"] }
        }
        tasks[id] = .object(o)
    }

    /// Its first n items, on their own.
    func first(_ n: Int) -> Transcript {
        var x = Transcript()
        x.items = Array(items.prefix(n))
        return x
    }

    /// Sets a page of older history above, without what's here already.
    mutating func prepend(_ old: Transcript) {
        let has = !items.isEmpty && items.contains { if case .plan = $0.kind { true } else { false } }
        var up = old.items.filter { i in
            if ids.contains(i.id) && !i.id.hasPrefix("n") { return false }
            if case .plan = i.kind { return !has }
            return true
        }
        for n in up.indices {
            if case .step(var s) = up[n].kind, s.output == nil, let o = orphans.removeValue(forKey: s.id) {
                s.output = o
                up[n].kind = .step(s)
            }
        }
        // A page numbers what has no id of its own from 1 again.
        count += 1
        let page = count
        up = up.map { $0.id.hasPrefix("n") ? Item(id: "p\(page)\($0.id)", kind: $0.kind, rev: $0.rev, at: $0.at) : $0 }
        ids.formUnion(up.map(\.id))
        items = up + items
        more = old.more
        cursor = old.cursor
    }

    // MARK: rows

    /// The rows, the last `most` of them, and how many are above. blocks
    /// gives a text's formatting, for those shown only.
    func rows(last most: Int, atWork: Bool, blocks: (String) -> [MDBlock]) -> (rows: [Row], above: Int) {
        // Back from the end, only as far as shown: a long session has
        // thousands of items.
        var out: [Row] = [], steps: [Step] = [], rev = Hasher()
        var began: Date?, till: Date?
        let (asked, replies) = Answers.find(items)
        var running = atWork
        var n = items.count
        func flush() {
            guard let first = steps.last else { return }
            out.append(Row(id: "s" + first.id, rev: rev.finalize(), kind: .steps(steps.reversed()), at: began, till: till))
            steps = []
            began = nil
            till = nil
            rev = Hasher()
        }
        while n > 0 {
            let i = items[n - 1]
            if case .step(var s) = i.kind {
                s.running = running && s.output == nil
                if s.call.spawns {
                    flush()
                    if out.count >= most { break }
                    var h = Hasher()
                    h.combine(s.call); h.combine(i.rev); h.combine(s.running)
                    out.append(Row(id: "a" + s.id, rev: h.finalize(), kind: .agent(s), at: i.at, till: i.at))
                    n -= 1
                    continue
                }
                steps.append(s)
                began = i.at ?? began
                till = till ?? i.at
                rev.combine(s.call)
                rev.combine(i.rev)
                rev.combine(s.running)
                rev.combine(s.output == nil)
                n -= 1
                continue
            }
            flush()
            if out.count >= most { break }
            switch i.kind {
            case .you(let t, let c, let p):
                running = false
                let r = replies[n - 1]
                out.append(Row(id: i.id, rev: t.hashValue ^ p.hashValue ^ r.hashValue, kind: .you(t, images: c, pics: p), at: i.at, till: i.at, reply: r))
            case .note(let f, let t, let bad):
                running = false
                out.append(Row(id: i.id, rev: t.hashValue ^ f.hashValue, kind: .note(from: f, t, failed: bad), at: i.at, till: i.at))
            case .say(let t, _):
                let d = asked[n - 1]
                out.append(Row(id: i.id, rev: t.hashValue ^ d.hashValue, kind: .say(blocks(d?.before ?? t), text: t), at: i.at, till: i.at, block: d))
            case .plan(let t): out.append(Row(id: i.id, rev: t.hashValue, kind: .plan(t), at: i.at, till: i.at))
            case .error(let e): out.append(Row(id: i.id, rev: e.hashValue, kind: .error(e), at: i.at, till: i.at))
            case .step: break
            }
            n -= 1
        }
        flush()
        return (Self.marked(out.reversed()), n)
    }

    /// A pause this long is said between the rows it's between.
    private static let pause: TimeInterval = 30 * 60

    /// Rows with the time above each that came long after the one before,
    /// and above the first.
    static func marked(_ rows: [Row]) -> [Row] {
        var rows = rows, was: Date?
        for i in rows.indices {
            guard let at = rows[i].at else { continue }
            let far = was.map { at.timeIntervalSince($0) > pause || !Calendar.current.isDate(at, inSameDayAs: $0) } ?? true
            if far, rows[i].mark == nil {
                rows[i].mark = .time(at)
                rows[i].rev ^= at.hashValue
            }
            was = rows[i].till ?? at
        }
        return rows
    }

    // MARK: the saved copy

    /// The items the last `rows` rows are made of, at most `most` of them:
    /// a run of a hundred calls is one row, so counting items alone could
    /// keep hardly anything to look at.
    func saved(rows: Int, most: Int) -> [[String: Any]] {
        saved(last: min(most, items.count - self.rows(last: rows, atWork: false) { _ in [] }.above))
    }

    /// Long outputs are cut: they're to look at while the rest loads.
    private static func short(_ v: Any) -> Any {
        switch v {
        case let s as String: s.utf8.count > 4000 ? String(s.prefix(4000)) + "…" : s
        case let l as [Any]: l.map(short)
        case let o as [String: Any]: o.mapValues(short)
        default: v
        }
    }

    func saved(last most: Int) -> [[String: Any]] {
        items.suffix(most).map { i in
            var o = kept(i)
            if let at = i.at { o["at"] = at.timeIntervalSince1970 * 1000 }
            return o
        }
    }

    private func kept(_ i: Item) -> [String: Any] {
        switch i.kind {
        case .you(let t, let n, let p): ["id": i.id, "you": t, "images": n, "pics": p.map(\.json)]
        case .note(let f, let t, let bad): ["id": i.id, "note": t, "from": f, "failed": bad]
        case .say(let t, let d): d.map { ["id": i.id, "say": t, "asks": ["Asks": $0.asks.map(\.any), "Before": $0.before, "After": $0.after] as [String: Any]] } ?? ["id": i.id, "say": t]
        case .step(let s): ["id": i.id, "call": Self.short(s.call.raw.any), "output": Self.short(s.output?.json.any ?? NSNull())]
        case .plan(let t): ["id": i.id, "plan": t.map { ["Label": $0.label, "Active": $0.active, "Status": $0.status] }]
        case .error(let e): ["id": i.id, "error": e]
        }
    }

    init(saved l: [[String: Any]]) {
        for o in l {
            clock = (o["at"] as? Double).map { Date(timeIntervalSince1970: $0 / 1000) }
            let k: Item.Kind
            if let t = o["you"] as? String {
                k = .you(t, images: o["images"] as? Int ?? 0, pics: (o["pics"] as? [Any] ?? []).compactMap { Pic(JSON(any: $0)) })
            }
            else if let t = o["note"] as? String { k = .note(from: o["from"] as? String ?? "", t, failed: o["failed"] as? Bool ?? false) }
            else if let t = o["say"] as? String { k = .say(t, o["asks"].flatMap { Decided(id: o["id"] as? String ?? "", JSON(any: $0)) }) }
            else if let c = o["call"] {
                let out = JSON(any: o["output"] ?? NSNull())
                k = .step(Step(call: Call(raw: JSON(any: c)), output: out.isNull ? nil : CallOutput(raw: out)))
            }
            else if let p = o["plan"] { k = .plan(JSON(any: p).array.map(Todo.init)) }
            else if let e = o["error"] as? String { k = .error(e) }
            else { continue }
            put(k, id: o["id"] as? String ?? "")
        }
    }
}
