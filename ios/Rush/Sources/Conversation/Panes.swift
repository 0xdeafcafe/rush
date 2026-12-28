import SwiftUI

/// The session's subagents: each one's state, model and last words, its
/// own conversation a sheet away (or its own session, when rush hosts it).
struct AgentsPane: View {
    let model: ConversationModel
    @Environment(AppModel.self) private var app
    @State private var subs: [JSON]?
    @State private var failure: String?
    @State private var open: JSON?
    @Environment(Router.self) private var router
    @State private var most = 25

    var body: some View {
        List {
            Group {
                if let failure, subs != nil { Notice(text: failure) }
                let shown = (subs ?? []).prefix(most)
                let on = shown.filter(SubagentRow.works), off = shown.filter { !SubagentRow.works($0) }
                if !on.isEmpty { ListTitle("Working"); ForEach(on, id: \.["id"].string, content: row) }
                if !off.isEmpty { ListTitle("Finished"); ForEach(off, id: \.["id"].string, content: row) }
                if let n = subs?.count, n > most {
                    Button("Show \(n - most) more") { most += 50 }
                        .font(.subheadline).foregroundStyle(.secondary).buttonStyle(.borderless)
                        .padding(.leading, Page.margin).padding(.vertical, 12)
                }
            }
            .hungRows()
        }
        .listStyle(.plain)
        .environment(\.defaultMinListRowHeight, 1)
        .scrollContentBackground(.hidden)
        .background { Backdrop() }
        .overlay {
            if subs == nil {
                if let failure { Failed(title: "Couldn't Load Agents", text: failure) { self.failure = nil; Task { await load() } } } else { Skeleton() }
            } else if subs?.isEmpty == true {
                ContentUnavailableView("No Agents", systemImage: "person.2", description: Text("Agents this session starts show here."))
            }
        }
        .task {
            while !Task.isCancelled {
                await load()
                try? await Task.sleep(for: .seconds(model.state.atWork ? 5 : 20))
            }
        }
        .sheet(item: Binding(get: { open.map(Wrapped.init) }, set: { open = $0?.v })) { w in
            SubagentSheet(model: model, sub: w.v)
        }
    }

    private func row(_ s: JSON) -> some View {
        Button {
            if let h = s["hosted"].string.nonEmpty {
                router.path.append(app.session(h, on: model.info.machine)
                    ?? Session(raw: ["id": .string(h), "name": s["description"]], machine: model.info.machine, account: model.info.account))
            } else {
                open = s
            }
        } label: {
            SubagentRow(sub: s)
        }
        .buttonStyle(.plain)
    }

    private func load() async {
        do {
            let l = try await model.subagents()
            if l != subs { subs = l }
            failure = nil
        } catch { if !Task.isCancelled { failure = error.localizedDescription } }
    }
}

struct Wrapped: Identifiable {
    let v: JSON
    var id: String { v["id"].string }
}

struct SubagentRow: View {
    let sub: JSON

    /// Whether it's at work, or waits on you to go on.
    static func works(_ s: JSON) -> Bool {
        SessionState(rawValue: s["state"].string).map { $0.atWork || $0 == .blocked } ?? false
    }

    var body: some View {
        let st = SessionState(rawValue: sub["state"].string)
        let model = Words.model(sub["model"].string)
        Hung {
            StateMark(state: st ?? .stopped)
        } words: {
            VStack(alignment: .leading, spacing: 2) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(sub["description"].string.nonEmpty ?? sub["type"].string.nonEmpty ?? sub["id"].string)
                        .font(Self.works(sub) ? .headline : .body).lineLimit(2)
                    Spacer(minLength: 4)
                    if st?.atWork != true {
                        Ago(date: sub["modified"].date ?? sub["born"].date).font(.footnote).monospacedDigit().foregroundStyle(.secondary)
                    }
                }
                if let a = sub["activity"].string.nonEmpty { Text(Hit.plain(a)).font(.subheadline).foregroundStyle(.primary.opacity(0.75)).lineLimit(2) }
                if !model.isEmpty { Text(model).font(.footnote).foregroundStyle(.secondary).lineLimit(1) }
            }
        }
        .padding(.vertical, 12)
        .contentShape(.rect)
        .accessibilityElement(children: .combine)
    }
}

struct SubagentSheet: View {
    let model: ConversationModel
    let sub: JSON
    @State private var rows: [Row]?
    @State private var most = 30
    @State private var failure: String?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    if let rows, rows.count > most {
                        Button("Show earlier") { most += 40 }.font(.subheadline).frame(maxWidth: .infinity)
                    }
                    ForEach((rows ?? []).suffix(most)) { RowView(row: $0).equatable() }
                }
                .padding(16)
            }
            .defaultScrollAnchor(.bottom)
            .background { Backdrop() }
            .overlay {
                if let failure { Failed(title: "Couldn't Load It", text: failure) { Task { await load() } } }
                else if rows == nil { Skeleton(shape: .talk, rows: 6) }
                else if rows?.isEmpty == true { ContentUnavailableView("Nothing Said Yet", systemImage: "bubble.left") }
            }
            .navigationTitle(sub["description"].string.nonEmpty ?? "Agent")
            .navigationSubtitle(Words.model(sub["model"].string))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close", systemImage: "xmark") { dismiss() } } }
            .task { await load() }
        }
    }

    private func load() async {
        failure = nil
        do { rows = try await model.subagentRows(sub["id"].string) } catch { failure = error.localizedDescription }
    }
}

/// The working tree against HEAD, read through serve's git.
struct ChangesPane: View {
    let model: ConversationModel
    @State private var files: [Changed]?
    @State private var untracked: [String] = []
    @State private var failure: String?
    @State private var most = 30
    @State private var news = 10
    /// Its folder isn't in git.
    @State private var bare = false

    struct Changed: Identifiable, Sendable {
        let id: Int
        let name: String
        var lines: [String] = []
        var add = 0, del = 0
    }

    var body: some View {
        List {
            Group {
                if let failure, files != nil { Notice(text: failure, action: "Retry") { Task { await load() } } }
                if let files, !files.isEmpty {
                    Section("\(files.count) changed since the last commit in \(Words.project(model.info.cwd))") {
                        ForEach(files.prefix(most)) { FileDiff(file: $0) }
                        if files.count > most { Button("Show more") { most += 50 }.badge(files.count - most) }
                    }
                }
                if !untracked.isEmpty {
                    Section("\(untracked.count) new, not in git yet") {
                        ForEach(untracked.prefix(news), id: \.self) { Text($0).font(.subheadline).lineLimit(1).truncationMode(.head) }
                        if untracked.count > news { Button("Show more") { news += 100 }.badge(untracked.count - news) }
                    }
                }
            }
            .listRowBackground(Color.row)
        }
        .screenBackground()
        .listStyle(.insetGrouped)
        .overlay {
            if files == nil {
                if let failure { Failed(title: "Couldn't Read Changes", text: failure, symbol: "exclamationmark.triangle") { Task { await load() } } }
                else { Skeleton() }
            } else if files?.isEmpty == true && untracked.isEmpty {
                let folder = Words.home(model.info.cwd)
                if bare {
                    ContentUnavailableView("Not in Git", systemImage: "folder", description: Text(folder + " isn't a git repository, so there's nothing to compare with."))
                } else {
                    ContentUnavailableView("No Changes", systemImage: "checkmark", description: Text(folder + " matches its last commit."))
                }
            }
        }
        .refreshable { await load() }
        .task { if files == nil { await load() } }
    }

    private func load() async {
        failure = nil
        do {
            guard let (d, u) = try await model.changes() else { return (files, untracked, bare) = ([], [], true) }
            bare = false
            files = await Task.detached(priority: .userInitiated) { Self.split(d) }.value
            untracked = u
        } catch { if !Task.isCancelled { failure = error.localizedDescription } }
    }

    /// The diff split per file.
    nonisolated private static func split(_ d: String) -> [Changed] {
        var out: [Changed] = []
        for l in d.split(separator: "\n", omittingEmptySubsequences: false) {
            if l.hasPrefix("diff --git ") {
                out.append(Changed(id: out.count, name: l.range(of: " b/", options: .backwards).map { String(l[$0.upperBound...]) } ?? String(l)))
            } else if !out.isEmpty, !l.hasPrefix("index "), !l.hasPrefix("--- "), !l.hasPrefix("+++ ") {
                let n = out.count - 1
                if l.hasPrefix("+") { out[n].add += 1 } else if l.hasPrefix("-") { out[n].del += 1 }
                if out[n].lines.count < 3000 { out[n].lines.append(String(l)) }
            }
        }
        return out
    }
}

/// One file's name and counts; its diff only once opened.
struct FileDiff: View {
    let file: ChangesPane.Changed

    var body: some View {
        DisclosureGroup {
            DiffView(lines: file.lines, path: file.name).listRowSeparator(.hidden)
        } label: {
            HStack {
                Text(file.name).font(.subheadline).lineLimit(1).truncationMode(.head)
                Spacer(minLength: 8)
                Text("+\(file.add)").foregroundStyle(Rush.done)
                Text("−\(file.del)").foregroundStyle(Rush.failed)
            }
            .font(.footnote.monospacedDigit())
        }
    }
}

/// A session's numbers from its whole transcript.
struct OverviewPane: View {
    let model: ConversationModel
    @State private var v: JSON?
    @State private var loaded = false
    @State private var failure: String?

    var body: some View {
        ScrollView {
            if let v, v["turns"].int > 0 || v["window"].int > 0 {
                VStack(spacing: 12) {
                    if v["context"].int > 0 || v["cost"].double > 0 { context(v) }
                    facts(v)
                    if ["input", "output", "cacheRead", "cacheWrite"].contains(where: { v[$0].int > 0 }) { tokens(v) }
                    models(v)
                    tools(v)
                }
                .padding(16)
            }
        }
        .screenBackground()
        .overlay {
            if let failure { Failed(title: "Couldn't Load the Overview", text: failure) { Task { await load() } } }
            else if !loaded { Skeleton() }
            else if v.map({ $0["turns"].int == 0 && $0["window"].int == 0 }) ?? true {
                ContentUnavailableView("No Overview", systemImage: "chart.bar", description: Text("This agent doesn't keep the numbers it needs."))
            }
        }
        .task { if !loaded { await load() } }
    }

    private func load() async {
        failure = nil
        do {
            v = try await model.overview()
            loaded = true
        } catch { if !Task.isCancelled { failure = error.localizedDescription } }
    }

    private func context(_ v: JSON) -> some View {
        let window = v["window"].int, ctx = v["context"].int
        let pct = window > 0 ? min(1, Double(ctx) / Double(window)) : 0
        return HStack(spacing: 18) {
            Gauge(value: pct) {
                Text("context")
            } currentValueLabel: {
                Text("\(Int(pct * 100))%").font(.title3.bold())
            }
            .gaugeStyle(.accessoryCircularCapacity)
            .tint(pct >= 0.8 ? Rush.failed : Rush.accent)
            .scaleEffect(1.4)
            .frame(width: 80, height: 80)
            VStack(alignment: .leading, spacing: 4) {
                Text("In context").font(.caption).foregroundStyle(.secondary)
                Text(Words.tokens(ctx)).font(.title.bold()).monospacedDigit()
                if window > 0 { Text("of \(Words.tokens(window))").font(.subheadline).foregroundStyle(.secondary) }
            }
            Spacer()
            if v["cost"].double > 0 {
                VStack(alignment: .trailing, spacing: 4) {
                    Text("Spent").font(.caption).foregroundStyle(.secondary)
                    Text(Words.money(v["cost"].double)).font(.title2.bold()).monospacedDigit()
                }
            }
        }
        .card()
    }

    private func facts(_ v: JSON) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            fact("Agent", [model.info.agentName, Words.model(v["model"].string), model.info.effort].filter { !$0.isEmpty }.joined(separator: " · "))
            fact("Folder", Words.home(v["cwd"].string.nonEmpty ?? model.info.cwd))
            fact("Turns", "\(v["turns"].int) · \(Words.duration(ms: v["workingMs"].int)) working")
            if !v["version"].string.isEmpty { fact("Version", v["version"].string) }
            if !v["mcp"].array.isEmpty { fact("MCP", v["mcp"].array.map(\.string).joined(separator: ", ")) }
        }
        .card()
    }

    private func tokens(_ v: JSON) -> some View {
        let rows: [(String, Int)] = [("Input", v["input"].int), ("Output", v["output"].int), ("Cache read", v["cacheRead"].int), ("Cache write", v["cacheWrite"].int)]
        return VStack(alignment: .leading, spacing: 10) {
            Text("Tokens").font(.headline)
            let most = Double(max(1, rows.map(\.1).max() ?? 1))
            ForEach(rows, id: \.0) { r in
                VStack(alignment: .leading, spacing: 5) {
                    HStack {
                        Text(r.0).foregroundStyle(.secondary)
                        Spacer()
                        Text(Words.tokens(r.1)).monospacedDigit()
                    }
                    .font(.subheadline)
                    Capsule().fill(Rush.raised).frame(height: 6)
                        .overlay(alignment: .leading) {
                            Capsule().fill(Rush.accent).frame(height: 6).scaleEffect(x: r.1 > 0 ? max(0.02, Double(r.1) / most) : 0, anchor: .leading)
                        }
                        .accessibilityHidden(true)
                }
                .accessibilityElement(children: .combine)
            }
        }
        .card()
    }

    @ViewBuilder
    private func models(_ v: JSON) -> some View {
        let ms = v["models"].object.filter { $0.value.double > 0 }.sorted { $0.value.double > $1.value.double }
        if !ms.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                Text("Models").font(.headline)
                ForEach(ms, id: \.key) { k, c in
                    HStack {
                        Text(Words.model(k)).lineLimit(1)
                        Spacer()
                        Text(Words.money(c.double)).monospacedDigit().foregroundStyle(.secondary)
                    }
                    .font(.subheadline)
                }
            }
            .card()
        }
    }

    @ViewBuilder
    private func tools(_ v: JSON) -> some View {
        let ts = v["tools"].array
        if !ts.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                Text("Tools · \(ts.reduce(0) { $0 + $1["calls"].int }) calls").font(.headline)
                ForEach(ts, id: \.self) { t in
                    HStack {
                        Text(t["name"].string).lineLimit(1)
                        Spacer()
                        if t["failed"].int > 0 { Text("✗\(t["failed"].int)").foregroundStyle(Rush.failed) }
                        Text("\(t["calls"].int)").monospacedDigit()
                        if t["secs"].double > 0 {
                            Text("\(Int(t["secs"].double))s").foregroundStyle(.secondary).frame(width: 50, alignment: .trailing)
                        }
                    }
                    .font(.subheadline)
                }
            }
            .card()
        }
    }

    private func fact(_ k: String, _ v: String) -> some View {
        HStack(alignment: .firstTextBaseline) {
            Text(k).font(.subheadline).foregroundStyle(.secondary).frame(width: 74, alignment: .leading)
            Text(v).font(.subheadline)
        }
    }
}

/// How the session is, and what can be done with it from here: its usage
/// limit, being away, what runs in the background, and its queue.
struct DetailsSheet: View {
    let model: ConversationModel
    @Environment(\.dismiss) private var dismiss
    @State private var failure: String?
    @State private var choices: JSON?

    /// What it runs as, changed here as in rush's own menus.
    @ViewBuilder
    private var picks: some View {
        let info = model.info
        if let c = choices {
            let models = c["models"].array, efforts = c["efforts"].array.map(\.string), modes = c["modes"].array
            Section("Runs As") {
                if !models.isEmpty {
                    Picker("Model", selection: pick(info.model, "model")) {
                        if !models.contains(where: { $0["id"].string == info.model }) { Text(Words.model(info.model).nonEmpty ?? "Default").tag(info.model) }
                        ForEach(models, id: \.self) { Text($0["note"].string.nonEmpty ?? Words.model($0["id"].string)).tag($0["id"].string) }
                    }
                }
                if !efforts.isEmpty {
                    Picker("Effort", selection: pick(info.effort, "effort")) {
                        if !efforts.contains(info.effort) { Text(info.effort.nonEmpty ?? "Default").tag(info.effort) }
                        ForEach(efforts, id: \.self) { Text($0.capitalized).tag($0) }
                    }
                }
                if !modes.isEmpty {
                    Picker("Permissions", selection: pick(info.mode, "mode")) {
                        if !modes.contains(where: { $0["id"].string == info.mode }) { Text(info.mode.nonEmpty ?? "Default").tag(info.mode) }
                        ForEach(modes, id: \.self) { Text($0["id"].string).tag($0["id"].string) }
                    }
                }
            }
            .disabled(info.state == .stopped)
        }
    }

    private func pick(_ now: String, _ op: String) -> Binding<String> {
        Binding(get: { now }, set: { v in if v != now { act(["op": .string(op), op: .string(v)]) } })
    }

    var body: some View {
        let info = model.info
        NavigationStack {
            Form {
                Group {
                    picks
                    Section {
                        LabeledContent("State") { StatePill(state: info.state, words: info.stateWords) }
                        // The model and effort are above once they can be picked.
                        LabeledContent("Agent", value: ([info.agentName] + (choices == nil ? [Words.model(info.model), info.effort] : [])).filter { !$0.isEmpty }.joined(separator: " · "))
                        if info.cost > 0 { LabeledContent("Spent", value: Words.money(info.cost)) }
                        LabeledContent("Folder", value: Words.home(info.cwd))
                        LabeledContent("Machine", value: info.machine)
                    }
                    if !info.limit.isNull {
                        let lim = info.limit
                        Section("Usage limit") {
                            if let d = lim["resetsAt"].date {
                                Text("Until \(d.formatted(date: .omitted, time: .shortened)); \(lim["continue"].bool ? "carries on then" : "waits for you")")
                            }
                            Button(lim["continue"].bool ? "Don't carry on" : "Carry on then") {
                                act(["op": "limit", "now": .bool(!lim["continue"].bool)])
                            }
                        }
                    }
                    Section("Away") {
                        let away = info.away
                        if !away.isNull && !away["ended"].bool {
                            Text(awayWords(away))
                            Button("I'm back") { act(["op": "away"]) }
                        } else if !away.isNull {
                            Text("Your away is over")
                            Button("OK") { act(["op": "away"]) }
                        } else {
                            Text("The agent carries on, checked on every 30 minutes.").foregroundStyle(.secondary)
                            HStack {
                                ForEach([1, 2, 4, 8] as [Int], id: \.self) { h in
                                    Button("\(h)h") { goAway(hours: h) }.buttonStyle(.glass)
                                }
                            }
                        }
                    }
                    let tasks = model.openTasks
                    if !tasks.isEmpty {
                        Section("In the background") {
                            ForEach(tasks, id: \.self) { t in
                                HStack {
                                    VStack(alignment: .leading) {
                                        Text(t["Label"].string.nonEmpty ?? t["ID"].string).lineLimit(1)
                                        if !t["status"].string.isEmpty { Text(t["status"].string).font(.caption).foregroundStyle(.secondary) }
                                    }
                                    Spacer()
                                    Button("Stop", role: .destructive) { act(["op": "stop_task", "id": t["ID"]]) }
                                }
                            }
                        }
                    }
                    if !info.queue.isEmpty {
                        Section("Queue · sends when this turn ends") {
                            ForEach(Array(info.queue.enumerated()), id: \.offset) { i, m in
                                Text(m).lineLimit(3)
                                    .swipeActions {
                                        Button("Remove", role: .destructive) {
                                            act(["op": "queue_remove", "index": .number(Double(i)), "was": .string(m)])
                                        }
                                        Button("Now") {
                                            act(["op": "queue_send", "index": .number(Double(i)), "was": .string(m)])
                                        }
                                        .tint(Rush.accent)
                                    }
                            }
                        }
                    }
                    Section {
                        Button("Stop this session", systemImage: "stop.circle", role: .destructive) { act(["op": "stop"]) }
                    }
                    if let failure { Section { Text(failure).foregroundStyle(Rush.failed) } }
                }
                .listRowBackground(Color.row)
            }
            .screenBackground()
            .navigationTitle(info.name)
            .navigationBarTitleDisplayMode(.inline)
            .task { choices = try? await model.client.get("/agents/\(model.client.escape(info.kind))/choices") }
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done", systemImage: "checkmark") { dismiss() } }
            }
        }
        .presentationDetents([.medium, .large])
    }

    private func awayWords(_ away: JSON) -> String {
        guard let d = away["until"].date else { return "You're away" }
        let t: String = d.formatted(date: .omitted, time: .shortened)
        return "You're away until " + t
    }

    private func act(_ body: JSON) {
        Task { failure = await model.op(body) }
    }

    private func goAway(hours: Int) {
        let now = Date.now
        act([
            "op": "away",
            "away": [
                "from": .string(RushTime.iso(now)), "until": .string(RushTime.iso(now.addingTimeInterval(Double(hours) * 3600))),
                "next": "0001-01-01T00:00:00Z",
            ],
        ])
    }
}
