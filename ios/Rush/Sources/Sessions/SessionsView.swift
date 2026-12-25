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
        ToolbarItem(placement: .topBarTrailing) {
            Menu("More", systemImage: "ellipsis") {
                if app.machines.count > 1 {
                    @Bindable var app = app
                    Picker("Machine", selection: $app.filter) {
                        Text("All Machines").tag(String?.none)
                        ForEach(app.machines) { Text($0.name).tag(Optional($0.id)) }
                    }
                }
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
    @State private var projects = 12
    let startIn: (Session) -> Void
    private static let page = 10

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
            if !b.projects.isEmpty {
                Section("Projects") {
                    ForEach(b.projects.prefix(projects)) { p in
                        ProjectRow(project: p, open: open[p.name] != nil) {
                            open[p.name] = open[p.name] == nil ? Self.page : nil
                        }
                        if let n = open[p.name] {
                            rows(p.rows.prefix(n))
                            if p.rows.count > n {
                                Button("Show \(min(Self.page * 2, p.rows.count - n)) more") { open[p.name] = n + Self.page * 2 }
                                    .font(.subheadline)
                                    .padding(.leading, 22)
                            }
                        }
                    }
                    if b.projects.count > projects {
                        Button("Show more projects") { projects += 25 }.badge(b.projects.count - projects)
                    }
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

    private func rows(_ l: ArraySlice<SessionRow>) -> some View {
        ForEach(l) { r in
            NavigationLink(value: r.session) { SessionRowView(row: r, showMachine: app.shown.count > 1) }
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
                Text(project.name).fontWeight(open ? .semibold : .regular).lineLimit(1)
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
                Text(second(s))
                    .font(.subheadline)
                    .foregroundStyle(s.state == .blocked ? Rush.attention : s.failed && !s.state.atWork ? .red : .secondary)
                    .lineLimit(1)
            }
        }
        .padding(.vertical, 2)
    }

    private func second(_ s: Session) -> String {
        if s.state == .blocked || s.state.atWork {
            let runs = row.runsWorking > 0 ? " · \(row.runsWorking) run\(row.runsWorking == 1 ? "" : "s")" : ""
            return (showMachine ? "\(s.machine) · " : "") + s.activity + runs
        }
        if s.failed { return s.detail.nonEmpty ?? "Stopped with an error" }
        return [showMachine ? s.machine : "", s.modelName, Words.money(s.cost)].filter { !$0.isEmpty }.joined(separator: " · ")
    }
}
