import SwiftUI

/// Every session: what needs you and what's working open, the rest folded
/// by project.
struct SessionsView: View {
    @Environment(AppModel.self) private var app
    @State private var query = ""
    @State private var path = NavigationPath()
    @State private var newSession = false
    /// The session a new one is started beside: same machine, same project.
    @State private var from: Session?
    @State private var others = false

    var body: some View {
        NavigationStack(path: $path) {
            Group {
                if query.trimmingCharacters(in: .whitespaces).isEmpty { SessionList { from = $0; newSession = true } } else { SearchResults(query: query) }
            }
            .navigationTitle(app.filter == nil ? "Sessions" : app.machineName)
            .searchable(text: $query, prompt: "Search all sessions")
            .toolbar { toolbar }
            .navigationDestination(for: Session.self) { SessionView(session: $0) }
            .sheet(isPresented: $newSession, onDismiss: { from = nil }) { NewSessionView(beside: from) { path.append($0) } }
            .sheet(isPresented: $others) { OthersView { path.append($0) } }
            .onChange(of: app.openSession, initial: true) { _, s in
                if let s { path.append(s); app.openSession = nil }
            }
        }
    }

    @ToolbarContentBuilder
    private var toolbar: some ToolbarContent {
        if app.several {
            ToolbarItem(placement: .topBarLeading) {
                @Bindable var app = app
                Menu("Devices and Grouping", systemImage: app.filter == nil ? "line.3.horizontal.decrease" : "line.3.horizontal.decrease.circle.fill") {
                    Picker("Device", selection: $app.filter) {
                        Text("All Devices").tag(String?.none)
                        ForEach(app.machines) { Label($0.name, systemImage: DeviceTag.symbol($0.name)).tag(Optional($0.id)) }
                    }
                    if app.filter == nil {
                        Section("Group By") {
                            Picker("Group By", selection: $app.grouping) {
                                ForEach(Grouping.allCases) { Text($0.title).tag($0) }
                            }
                        }
                    }
                }
                .labelStyle(.iconOnly)
            }
        }
        ToolbarItem(placement: .topBarTrailing) {
            Menu("More", systemImage: "ellipsis") {
                Button("Sessions Rush Didn't Start", systemImage: "clock.arrow.circlepath") { others = true }
            }
        }
        ToolbarItem(placement: .topBarTrailing) {
            Button("New Session", systemImage: "plus") { newSession = true }
        }
    }
}

private struct SessionList: View {
    @Environment(AppModel.self) private var app
    /// The projects unfolded, and how many of each show.
    @State private var open: [String: Int] = [:]
    @State private var failure: String?
    /// How many projects show under a heading, past the first few.
    @State private var shows: [String: Int] = [:]
    let startIn: (Session) -> Void
    private static let page = 10, projects = 12

    var body: some View {
        let b = app.board, shown = app.shown
        if b.isEmpty, let m = shown.first(where: { $0.link == .signedOut }) {
            Failed(title: "Not Paired", text: RushError.signedOut.localizedDescription + " (\(m.name))", symbol: "lock.slash")
        } else if b.isEmpty, let m = shown.first, case .lost(let e, _) = m.link, shown.allSatisfy({ !$0.known }) {
            Failed(title: "Can't Reach \(m.name)", text: e.localizedDescription) { shown.forEach(app.retry) }
        } else if b.isEmpty, shown.contains(where: { !$0.known }) {
            Skeleton()
        } else {
            list(b, shown)
        }
    }

    private func list(_ b: Board, _ shown: [Machine]) -> some View {
        List {
            ForEach(shown) { m in LinkNotice(machine: m) }.listRowSeparator(.hidden)
            if let failure { Notice(text: failure, action: "OK") { self.failure = nil } }
            if !b.needs.isEmpty {
                Section("Needs You") { rows(b.needs[...]) }
            }
            if !b.working.isEmpty {
                Section("Working") { rows(b.working[...]) }
            }
            ForEach(b.sections) { s in
                Section {
                    if s.projects.isEmpty { some(s.rows, of: s.id, from: Self.page, project: true) }
                    ForEach(s.projects.prefix(shows[s.id] ?? Self.projects)) { p in
                        ProjectRow(project: p, devices: app.several && app.filter == nil && s.machine == nil, open: open[p.id] != nil) {
                            open[p.id] = open[p.id] == nil ? Self.page : nil
                        }
                        if open[p.id] != nil { some(p.rows, of: p.id, from: Self.page, told: s.machine != nil).padding(.leading, 22) }
                    }
                    if s.projects.count > shows[s.id] ?? Self.projects {
                        Button("Show more projects") { shows[s.id, default: Self.projects] += 25 }
                            .badge(s.projects.count - (shows[s.id] ?? Self.projects))
                    }
                } header: {
                    if let m = s.machine { Label(m, systemImage: DeviceTag.symbol(m)) } else { Text("Projects") }
                }
            }
        }
        .listStyle(.plain)
        .listSectionSpacing(.compact)
        .overlay {
            if b.isEmpty {
                ContentUnavailableView("No Sessions", systemImage: "rectangle.stack", description: Text("Start one with +, or in rush on \(app.machineName)."))
            }
        }
        .refreshable {
            shown.forEach(app.retry)
            // Until it's answered, or it's plain that it won't soon.
            for _ in 0..<30 where app.shown.contains(where: { $0.link == .connecting }) {
                try? await Task.sleep(for: .milliseconds(100))
            }
        }
    }

    /// The first of l, and a way to more.
    @ViewBuilder
    private func some(_ l: [SessionRow], of id: String, from least: Int, told: Bool = true, project: Bool = false) -> some View {
        let n = open[id] ?? least
        rows(l.prefix(n), told: told, project: project)
        if l.count > n {
            Button("Show \(min(Self.page * 2, l.count - n)) more") { open[id] = n + Self.page * 2 }.font(.subheadline)
        }
    }

    /// told is whether the heading above already says which machine; project
    /// whether each row says its own, as no heading does.
    private func rows(_ l: ArraySlice<SessionRow>, told: Bool = false, project: Bool = false) -> some View {
        ForEach(l) { r in
            NavigationLink(value: r.session) { SessionRowView(row: r, showMachine: !told && app.shown.count > 1, showProject: project) }
                .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                    if r.session.state.atWork { Button("Stop", systemImage: "stop.fill", role: .destructive) { stop(r.session) } }
                    Button("New Here", systemImage: "plus") { startIn(r.session) }.tint(.indigo)
                }
                .contextMenu {
                    Button("New Session in \(r.session.project)", systemImage: "plus") { startIn(r.session) }
                    if r.session.state.atWork { Button("Stop", systemImage: "stop.fill", role: .destructive) { stop(r.session) } }
                }
        }
    }

    private func stop(_ s: Session) {
        guard let c = app.client(for: s) else { return }
        Task {
            do { try await c.op(s.id, ["op": "interrupt"]) } catch { failure = "\(s.name) wasn't stopped. \(error.localizedDescription)" }
        }
    }

}

/// Says a machine is out of reach and how old what shows is; nothing when
/// all's well.
private struct LinkNotice: View {
    @Environment(AppModel.self) private var app
    let machine: Machine

    var body: some View {
        switch machine.link {
        case .lost:
            Notice(
                text: "Can't reach \(machine.name)." + (machine.heard.map { " Showing it as it was \($0.timeIntervalSinceNow > -60 ? "a moment ago" : $0.formatted(.relative(presentation: .named)))." } ?? ""),
                symbol: "wifi.exclamationmark", action: "Retry"
            ) { app.retry(machine) }
        case .signedOut:
            Notice(text: "\(machine.name) no longer knows this phone. Pair it again in Settings.", symbol: "lock.slash")
        case .connecting, .live:
            EmptyView()
        }
    }
}

private struct ProjectRow: View {
    let project: ProjectGroup
    /// Say which machines it's on.
    let devices: Bool
    let open: Bool
    let toggle: () -> Void

    var body: some View {
        Button(action: toggle) {
            HStack(spacing: 12) {
                Image(systemName: "chevron.right")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(.tertiary)
                    .rotationEffect(.degrees(open ? 90 : 0))
                    .frame(width: 10)
                VStack(alignment: .leading, spacing: 2) {
                    Text(project.name).fontWeight(open ? .semibold : .regular).lineLimit(1)
                    if devices {
                        HStack(spacing: 10) { ForEach(project.machines, id: \.self) { DeviceTag(name: $0) } }.font(.footnote)
                    }
                }
                Spacer(minLength: 8)
                Text(project.rows.count, format: .number).foregroundStyle(.secondary).monospacedDigit()
                Ago(date: project.latest).font(.footnote).monospacedDigit().foregroundStyle(.secondary).frame(minWidth: 40, alignment: .trailing)
            }
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityValue(open ? "Open" : "Folded")
    }
}

/// What matches, on every machine shown.
private struct SearchResults: View {
    @Environment(AppModel.self) private var app
    let query: String
    @State private var rows: [SessionRow] = []
    @State private var done = false
    @State private var most = 40

    var body: some View {
        List {
            ForEach(rows.prefix(most)) { r in
                NavigationLink(value: r.session) { SessionRowView(row: r, showMachine: app.shown.count > 1) }
            }
            if rows.count > most {
                Button("Show more") { most += 40 }.badge(rows.count - most)
            }
        }
        .listStyle(.plain)
        .overlay { if done && rows.isEmpty { ContentUnavailableView.search(text: query) } }
        .task(id: query) {
            // Not for each letter.
            try? await Task.sleep(for: .milliseconds(120))
            let found = await app.search(query)
            guard !Task.isCancelled else { return }
            most = 40
            rows = found
            done = true
        }
    }
}

/// One session in a list: a dot for its state, its name, what it's doing.
struct SessionRowView: View {
    let row: SessionRow
    var showMachine = false
    var showProject = false

    var body: some View {
        let s = row.session
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Circle()
                .fill(Rush.color(s.state))
                .frame(width: 10, height: 10)
                .opacity(s.state.atWork || s.state == .blocked ? 1 : 0.35)
                .accessibilityLabel(s.state.title)
            VStack(alignment: .leading, spacing: 3) {
                HStack(alignment: .firstTextBaseline) {
                    Text(s.name).font(.body.weight(.medium)).lineLimit(1)
                    Spacer(minLength: 8)
                    if !s.state.atWork {
                        Ago(date: s.updatedAt).font(.footnote).monospacedDigit().foregroundStyle(.secondary)
                    }
                }
                HStack(spacing: 8) {
                    if showMachine { DeviceTag(name: s.machine).layoutPriority(1) }
                    Text(second(s)).foregroundStyle(s.state == .blocked ? Rush.attention : s.failed && !s.state.atWork ? .red : .secondary)
                }
                .font(.subheadline)
                .lineLimit(1)
            }
        }
        .padding(.vertical, 2)
    }

    private func second(_ s: Session) -> String {
        if s.state == .blocked || s.state.atWork {
            let runs = row.runsWorking > 0 ? " · \(row.runsWorking) run\(row.runsWorking == 1 ? "" : "s")" : ""
            return s.activity + runs
        }
        if s.failed { return s.detail.nonEmpty ?? "Stopped with an error" }
        return [showProject ? s.project : "", s.modelName, Words.money(s.cost)].filter { !$0.isEmpty }.joined(separator: " · ")
    }
}
