import SwiftUI

/// The home screen: a sentence that says where things stand, over one list
/// ordered by what each session wants from you. What waits is answered
/// here; the rest is a tap away.
struct SessionsView: View {
    @Environment(AppModel.self) private var app
    @Environment(\.horizontalSizeClass) private var width
    @Environment(\.dynamicTypeSize) private var type
    @State private var router = Router()
    @State private var sheet: Sheet?
    /// The session a new one is started beside: same machine, same project.
    @State private var from: Session?

    private enum Sheet: String, Identifiable {
        case new, others, feed, settings
        var id: String { rawValue }
    }
    private struct Searching: Hashable {}

    var body: some View {
        Group {
            if width == .regular {
                NavigationSplitView {
                    home.navigationSplitViewColumnWidth(min: 320, ideal: 370, max: 440)
                } detail: {
                    NavigationStack(path: $router.path) {
                        places(ContentUnavailableView("Pick a Session", systemImage: "sparkle", description: Text("It opens here, beside the list."))
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                            .background { Backdrop() })
                    }
                }
            } else {
                NavigationStack(path: $router.path) { places(home) }
            }
        }
        .environment(router)
        .scrollEdgeEffectStyle(.soft, for: .all)
        .onChange(of: width, initial: true) { _, w in router.wide = w == .regular }
    }

    /// The list, and what's done from it.
    private var home: some View {
            SessionList(startIn: { from = $0; sheet = .new }, review: review)
                .navigationTitle(sentence)
                .navigationSubtitle(going)
                .toolbarTitleDisplayMode(.large)
                .toolbar { toolbar }
                .safeAreaBar(edge: .bottom) { start }
                .sheet(item: $sheet, onDismiss: { from = nil; app.picked = nil }) { s in
                    Group {
                        switch s {
                        case .new: NewSessionView(beside: from) { router.open($0) }
                        case .others: OthersView { router.open($0) }
                        case .feed: FeedView()
                        case .settings: SettingsView()
                        }
                    }
                    .inked()
                }
                .onChange(of: app.openSession, initial: true) { _, s in
                    if let s { sheet = nil; router.open(s); app.openSession = nil }
                }
                .onChange(of: router.path.isEmpty) { _, home in if home { router.review = [] } }
                #if DEBUG
                    .task {
                        let env = ProcessInfo.processInfo.environment
                        if let s = (env["RUSH_TAB"] ?? env["RUSH_SHOW"]).flatMap(Sheet.init) { sheet = s }
                        if env["RUSH_SNIFF"] != nil { try? await Task.sleep(for: .seconds(3)); app.sniff() }
                        if env["RUSH_SEARCH"] != nil { router.open(Searching()) }
                        if env["RUSH_SHOW"] == "review" { try? await Task.sleep(for: .seconds(1)); review() }
                    }
                #endif
    }

    /// Every screen that's gone to, on the one path.
    private func places(_ root: some View) -> some View {
        root
            // Its own for each: one put in the place of another would keep
            // showing, and answering, the first.
            .navigationDestination(for: Session.self) { SessionView(session: $0).id($0.key) }
            .navigationDestination(for: Pane.Of.self) { PaneView(of: $0) }
            .navigationDestination(for: Searching.self) { _ in SearchView() }
            .navigationDestination(for: Place.self) { p in
                if let m = app.conversation(p.session) {
                    PastView(model: m, hit: p.hit, query: p.query)
                        .toolbar { ToolbarItem(placement: .primaryAction) { NavigationLink("Open", value: p.session) } }
                }
            }
    }

    /// Where it all stands, as you'd say it.
    private var sentence: String {
        let b = app.board, n = b.needs.count, stopped = b.finished.count { $0.session.failed }
        if n > 0 { return "\(Self.word(n)) need\(n == 1 ? "s" : "") you" }
        if stopped > 0 { return "\(Self.word(stopped)) stopped" }
        return b.isEmpty ? "Rush" : "Nothing needs you"
    }

    private static func word(_ n: Int) -> String {
        let l = ["One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine", "Ten"]
        return n <= l.count ? l[n - 1] : "\(n)"
    }

    /// The rest of it, in a line under that.
    private var going: String {
        let b = app.board, stopped = b.finished.count { $0.session.failed }
        let counts = [(b.needs.isEmpty ? 0 : stopped, "stopped"), (b.working.count, "working"), (b.finished.count - stopped, "unread")]
            .filter { $0.0 > 0 }.map { "\($0.0) \($0.1)" }
        return ((app.filter == nil ? [] : [app.machineName]) + counts).joined(separator: " · ")
    }

    private func review() {
        let l = app.board.needs.map { app.asker($0.session) }
        guard let first = l.first else { return }
        router.review = l
        router.open(first)
    }

    /// Always at the bottom, where a conversation's box is: here it starts
    /// a new one.
    private var start: some View {
        Button { sheet = .new } label: {
            HStack {
                Text("Start something new").foregroundStyle(.secondary).padding(.leading, type.isAccessibilitySize ? 0 : 46)
                Spacer()
                Image(systemName: "plus").fontWeight(.semibold).foregroundStyle(Rush.accent)
            }
            .padding(.horizontal, 18)
            .frame(minHeight: 48)
            .contentShape(.capsule)
        }
        .buttonStyle(.plain)
        // Tinted, or the rows passing under it are read through its words.
        .glassEffect(.regular.tint(Color.canvas.opacity(0.88)).interactive(), in: .capsule)
        .overlay(alignment: .bottomLeading) {
            if !type.isAccessibilitySize {
                Bottle(
                    height: 60, working: !app.board.working.isEmpty || app.sniffing,
                    bare: !app.board.needs.isEmpty, strong: app.sniffing
                )
                .padding(.leading, 9)
                .padding(.bottom, 5)
            }
        }
        .sensoryFeedback(.impact(flexibility: .rigid), trigger: app.sniffing) { $1 }
        .padding(.horizontal, 16)
        .padding(.top, 6)
        .padding(.bottom, 8)
    }

    @ToolbarContentBuilder
    private var toolbar: some ToolbarContent {
        ToolbarItem(placement: .topBarLeading) {
            @Bindable var app = app
            Menu {
                if app.several {
                    Picker("Device", selection: $app.filter) {
                        Text("All Devices").tag(String?.none)
                        ForEach(app.machines) { Label($0.name, systemImage: DeviceTag.symbol($0.name)).tag(Optional($0.id)) }
                    }
                    if app.filter == nil {
                        Menu("Group By", systemImage: "square.stack.3d.up") {
                            Picker("Group By", selection: $app.grouping) {
                                ForEach(Grouping.allCases) { Text($0.title).tag($0) }
                            }
                        }
                    }
                }
                Section {
                    Button("Feed", systemImage: "text.bubble") { sheet = .feed }
                    Button("Sessions Rush Didn't Start", systemImage: "clock.arrow.circlepath") { sheet = .others }
                    Button("Settings", systemImage: "gearshape") { sheet = .settings }
                }
            } label: {
                Label("Menu", systemImage: "line.3.horizontal").foregroundStyle(Rush.text)
            }
            .labelStyle(.iconOnly)
        }
        ToolbarItem(placement: .topBarTrailing) {
            Button("Search", systemImage: "magnifyingglass") { router.open(Searching()) }
        }
    }
}

/// Everything said, on every machine, a tap from home.
private struct SearchView: View {
    @State private var query = ""
    @State private var typing = true

    var body: some View {
        Group {
            if query.trimmingCharacters(in: .whitespaces).isEmpty {
                ContentUnavailableView("Search Everything", systemImage: "magnifyingglass", description: Text("Names, and every word said, on all your machines."))
            } else { SearchResults(query: query) }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background { Backdrop() }
        .navigationTitle("Search")
        .navigationBarTitleDisplayMode(.inline)
        .searchable(text: $query, isPresented: $typing, prompt: "Search everything said")
        #if DEBUG
            .task { if let q = ProcessInfo.processInfo.environment["RUSH_SEARCH"] { query = q } }
        #endif
    }
}

private struct SessionList: View {
    @Environment(AppModel.self) private var app
    @Environment(Router.self) private var router
    /// The projects unfolded, and how many of each show.
    @State private var open: [String: Int] = [:]
    @State private var failure: String?
    /// How many projects show under a heading, past the first few.
    @State private var shows: [String: Int] = [:]
    let startIn: (Session) -> Void
    let review: () -> Void
    private static let page = 8, projects = 12, asks = 4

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
        let stopped = b.finished.filter(\.session.failed), unread = b.finished.filter { !$0.session.failed }
        return ScrollViewReader { place in
            rows(b, shown, stopped, unread)
                #if DEBUG
                    .task {
                        guard let at = ProcessInfo.processInfo.environment["RUSH_AT"] else { return }
                        try? await Task.sleep(for: .seconds(2))
                        place.scrollTo(at, anchor: .top)
                    }
                #endif
        }
    }

    private func rows(_ b: Board, _ shown: [Machine], _ stopped: [SessionRow], _ unread: [SessionRow]) -> some View {
        List {
            Group {
                ForEach(shown) { m in LinkNotice(machine: m).padding(.horizontal, Page.margin) }
                if let failure { Notice(text: failure, action: "OK") { self.failure = nil }.padding(.horizontal, Page.margin) }
                #if DEBUG
                    if ProcessInfo.processInfo.environment["RUSH_NEED"] != nil { SampleNeeds() }
                #endif
                if !b.needs.isEmpty {
                    let n = open["needs"] ?? Self.asks
                    if b.needs.count > 2 { reviewAll(b.needs.count) }
                    ForEach(b.needs.prefix(n)) { r in
                        NeedRow(row: r, asker: app.asker(r.session), whence: Whence(project: r.session.project, machine: app.shown.count > 1 ? r.session.machine : ""), failure: $failure)
                            .listRowSeparator(.hidden)
                            .contextMenu { Button("New Session in \(r.session.project)", systemImage: "plus") { startIn(r.session) } }
                    }
                    if b.needs.count > n { more("Show \(b.needs.count - n) more") { open["needs"] = b.needs.count } }
                    if b.needs.count == 2 { reviewAll(2) }
                }
                if !stopped.isEmpty {
                    ListTitle("Stopped · \(stopped.count)")
                    some(stopped, of: "stopped", project: true)
                }
                if !b.working.isEmpty {
                    ListTitle("Working · \(b.working.count)")
                    some(b.working, of: "working", project: true)
                }
                if !unread.isEmpty {
                    ListTitle("Finished since you looked · \(unread.count)", action: "Clear") { all(unread, .seen) }
                    some(unread, of: "finished", project: true)
                }
                ForEach(b.sections) { s in
                    ListTitle(s.machine ?? "Projects")
                    if s.projects.isEmpty { some(s.rows, of: s.id, told: true, project: true) }
                    ForEach(s.projects.prefix(shows[s.id] ?? Self.projects)) { p in
                        ProjectRow(project: p, devices: app.several && app.filter == nil && s.machine == nil, open: open[p.id] != nil) {
                            withAnimation(.snappy) { open[p.id] = open[p.id] == nil ? Self.page : nil }
                        }
                        if open[p.id] != nil { some(p.rows, of: p.id, told: s.machine != nil) }
                    }
                    if s.projects.count > shows[s.id] ?? Self.projects {
                        more("Show more projects") { shows[s.id, default: Self.projects] += 25 }
                    }
                }
                if !b.away.isEmpty {
                    ListTitle("Put away")
                    ProjectRow(name: "\(b.away.count) session\(b.away.count == 1 ? "" : "s")", open: open["away"] != nil) {
                        withAnimation(.snappy) { open["away"] = open["away"] == nil ? Self.page : nil }
                    }
                    if open["away"] != nil { some(b.away, of: "away", project: true) }
                }
            }
            .hungRows()
        }
        .listStyle(.plain)
        .environment(\.defaultMinListRowHeight, 1)
        .scrollContentBackground(.hidden)
        .background { Backdrop() }
        .animation(.snappy, value: b.needs)
        .overlay {
            if b.isEmpty {
                ContentUnavailableView("No Sessions", systemImage: "rectangle.stack", description: Text("Start one below, or in rush on \(app.machineName)."))
            }
        }
        .refreshable {
            app.sniff()
            shown.forEach(app.retry)
            // Until it's answered, or it's plain that it won't soon.
            for _ in 0..<30 where app.shown.contains(where: { $0.link == .connecting }) {
                try? await Task.sleep(for: .milliseconds(100))
            }
        }
    }

    /// One after another, for when it's more than a glance.
    private func reviewAll(_ n: Int) -> some View {
        Button(n == 2 ? "Review Both" : "Review All \(n)", action: review)
            .buttonStyle(Pill())
            .padding(.horizontal, Page.margin)
            .padding(.vertical, 6)
            .listRowSeparator(.hidden)
    }

    private func more(_ t: String, _ act: @escaping () -> Void) -> some View {
        Button(t, action: act)
            .font(.subheadline).foregroundStyle(.secondary).buttonStyle(.borderless)
            .frame(minHeight: 44)
            .padding(.leading, Page.margin)
            .listRowSeparator(.hidden)
    }

    /// The first of l, and a way to more. told is whether the heading above
    /// already says which machine; project whether each row says its own.
    @ViewBuilder
    private func some(_ l: [SessionRow], of id: String, told: Bool = false, project: Bool = false) -> some View {
        let n = open[id] ?? Self.page
        ForEach(l.prefix(n)) { r in
            row(r, Whence(project: project ? r.session.project : "", machine: !told && app.shown.count > 1 ? r.session.machine : ""))
        }
        if l.count > n { more("Show \(min(Self.page * 3, l.count - n)) more") { open[id] = n + Self.page * 3 } }
    }

    private func row(_ r: SessionRow, _ whence: Whence) -> some View {
        // The whole row opens it, without a chevron on each.
        Button { router.open(app.asker(r.session)) } label: { SessionRowView(row: r, whence: whence) }
            .buttonStyle(.plain)
            .swipeActions(edge: .leading) {
                if r.session.state.atWork {
                    Button("Stop", systemImage: "stop.fill") { stop(r.session) }.tint(.red)
                } else if r.session.finished {
                    Button("Read", systemImage: "envelope.open") { mark(r.session, .seen) }.tint(.blue)
                } else if r.session.state != .blocked, !r.session.done {
                    Button("Unread", systemImage: "envelope.badge") { mark(r.session, .unseen) }.tint(.blue)
                }
            }
            .swipeActions(edge: .trailing) {
                if r.session.done {
                    Button("Bring Back", systemImage: "tray.and.arrow.up") { mark(r.session, .undone) }.tint(.indigo)
                } else if !r.session.state.atWork {
                    Button("Put Away", systemImage: "archivebox") { mark(r.session, .done) }.tint(.indigo)
                }
                Button("New Here", systemImage: "plus") { startIn(r.session) }.tint(.gray)
            }
            .contextMenu {
                Button("New Session in \(r.session.project)", systemImage: "plus") { startIn(r.session) }
                if r.session.finished { Button("Mark as Read", systemImage: "envelope.open") { mark(r.session, .seen) } }
                if r.session.done {
                    Button("Bring Back", systemImage: "tray.and.arrow.up") { mark(r.session, .undone) }
                } else if !r.session.state.atWork {
                    Button("Put Away", systemImage: "archivebox") { mark(r.session, .done) }
                }
                if r.session.state.atWork { Button("Stop", systemImage: "stop.fill", role: .destructive) { stop(r.session) } }
            }
    }

    private func mark(_ s: Session, _ m: AppModel.Mark) {
        Task { if let e = await app.mark(s, m) { failure = "\(s.name) wasn't changed. \(e)" } }
    }

    private func all(_ l: [SessionRow], _ m: AppModel.Mark) {
        for r in l { mark(r.session, m) }
    }

    private func stop(_ s: Session) {
        guard let c = app.client(for: s) else { return }
        Task {
            do { try await c.op(s.id, ["op": "interrupt"]) } catch { failure = "\(s.name) wasn't stopped. \(error.localizedDescription)" }
        }
    }
}

/// One that waits on you: what it asks is the biggest thing in it, and the
/// answer is beside it when all of what you'd allow fits here. Anything
/// longer is opened: nothing is allowed that you can't see.
private struct NeedRow: View {
    @Environment(AppModel.self) private var app
    @Environment(Router.self) private var router
    @Environment(\.scenePhase) private var phase
    @Environment(\.dynamicTypeSize) private var size
    let row: SessionRow
    /// The run below it that asks, or itself.
    let asker: Session
    let whence: Whence
    @Binding var failure: String?
    @State private var model: ConversationModel?
    @State private var busy = false

    /// What it asks comes with its conversation, and its decisions with the
    /// list too from a newer serve.
    private var decisions: [JSON] {
        // Once its conversation is in, that knows what you've just answered
        // and the list doesn't yet: the card would stay up, answered.
        if let model, model.phase == .live { return model.decisions?["Asks"].array ?? [] }
        let l = asker.decisions["Asks"].array
        return l.isEmpty ? model?.decisions?["Asks"].array ?? [] : l
    }

    /// What the label says.
    private var label: (String, String) {
        if !decisions.isEmpty { return (decisions.count == 1 ? "Your decision" : "\(decisions.count) decisions", "signpost.right.and.left.fill") }
        if model?.approvals.isEmpty == false { return ("Needs approval", "hand.raised.fill") }
        if model?.questions.isEmpty == false { return ("Has a question", "questionmark.bubble.fill") }
        return ("Needs you", "hand.raised.fill")
    }

    var body: some View {
        NeedCard(words: label.0, symbol: label.1, note: Text(Words.ago(row.session.updatedAt))) {
            VStack(alignment: .leading, spacing: 10) {
                VStack(alignment: .leading, spacing: 2) {
                    if !whence.isEmpty { whence }
                    Text(row.session.name).font(.title3.bold()).lineLimit(size.isAccessibilitySize ? nil : 2)
                }
                asked
            }
        }
        .padding(.horizontal, Page.margin)
        .padding(.vertical, 5)
        .contentShape(.rect)
        .onTapGesture { router.open(asker) }
        .accessibilityAction(named: "Open") { router.open(asker) }
        .onAppear { follow() }
        .onDisappear { model?.stop(for: .home) }
        .onChange(of: phase) { _, p in if p == .active { follow() } else if p == .background { model?.stop(for: .home) } }
    }

    private func follow() {
        model = app.conversation(asker)
        model?.start(for: .home)
    }

    @ViewBuilder
    private var asked: some View {
        if !decisions.isEmpty {
            question(decisions.count == 1 ? decisions[0]["Header"].string.nonEmpty ?? "One decision" : "\(decisions.count) decisions",
                more: decisions.count == 1 ? nil : decisions.compactMap { $0["Header"].string.nonEmpty }.joined(separator: ", "), "Decide")
        } else if let a = model?.approvals.first {
            approval(a, Call(raw: a["Call"]), alone: model?.approvals.count == 1)
        } else if let q = model?.questions.first {
            question(q["Asks"].array.first?["Text"].string.nonEmpty ?? q["Title"].string.nonEmpty ?? "It has a question", more: nil, "Answer")
        } else if model?.starting == true {
            Text("Answered").font(.subheadline).foregroundStyle(NeedLabel.detail)
        } else {
            question(row.session.activity, more: row.session.detail.nonEmpty, "Open")
        }
    }

    private func question(_ t: String, more: String?, _ act: String) -> some View {
        let stacked = size.isAccessibilitySize
        let layout = stacked ? AnyLayout(VStackLayout(alignment: .leading, spacing: 10)) : AnyLayout(HStackLayout(spacing: 12))
        return layout {
            VStack(alignment: .leading, spacing: 4) {
                Text(t).font(.body.weight(.medium)).lineLimit(stacked ? nil : 3)
                if let more { Text(more).font(.subheadline).foregroundStyle(NeedLabel.detail).lineLimit(stacked ? nil : 2) }
            }
            if !stacked { Spacer(minLength: 0) }
            Button(act) { router.open(asker) }
                .buttonStyle(NeedButton(prominent: true, wide: stacked))
                .fixedSize(horizontal: !stacked, vertical: true)
        }
    }

    @ViewBuilder
    private func approval(_ a: JSON, _ call: Call, alone: Bool) -> some View {
        let command = call.input["Command"].string
        // Whole, or not here: a command is as long as it likes.
        let whole = alone && call.kind == .shell && !command.isEmpty && command.count <= 160 && command.count { $0 == "\n" } < 4
        let why = a["Reason"].string.nonEmpty ?? call.input["Description"].string.nonEmpty
        if whole {
            VStack(alignment: .leading, spacing: 12) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(why?.firstUp ?? ApprovalCard.title(call)).font(.body.weight(.medium))
                }
                Text(command)
                    .font(.system(.callout, design: .monospaced))
                    .lineLimit(nil).fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 14).padding(.vertical, 11)
                    .background(Color.codeBackground, in: .rect(cornerRadius: 12, style: .continuous))
                Choice {
                    Button("Deny") { act { await model?.deny(a) } }.buttonStyle(NeedButton())
                } yes: {
                    Button("Allow Once") { act { await model?.allow(a) } }.buttonStyle(NeedButton(prominent: true))
                }
                .disabled(busy)
                .sensoryFeedback(.success, trigger: busy) { $1 }
            }
        } else {
            question(ApprovalCard.title(call), more: why ?? call.what, "Look")
        }
    }

    private func act(_ f: @escaping () async -> String?) {
        busy = true
        Task {
            if let e = await f() { failure = "\(row.session.name) wasn't answered. \(e)" }
            busy = false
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

/// Something that unfolds: a project, or what you've put away.
private struct ProjectRow: View {
    let name: String
    var devices: [String] = []
    var count: Int?
    var latest: Date?
    let open: Bool
    let toggle: () -> Void

    init(name: String, open: Bool, toggle: @escaping () -> Void) {
        self.name = name
        self.open = open
        self.toggle = toggle
    }

    /// devices is whether to say which machines it's on.
    init(project p: ProjectGroup, devices: Bool, open: Bool, toggle: @escaping () -> Void) {
        self.init(name: p.name, open: open, toggle: toggle)
        self.devices = devices ? p.machines : []
        count = p.rows.count
        latest = p.latest
    }

    var body: some View {
        Button(action: toggle) {
            HStack(spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(name).font(open ? .headline : .body).lineLimit(1)
                    if !devices.isEmpty { Text(devices.joined(separator: ", ")).font(.footnote).foregroundStyle(.secondary).lineLimit(1) }
                }
                Spacer(minLength: 8)
                if let count { Text(count, format: .number).font(.footnote).monospacedDigit().foregroundStyle(.secondary) }
                Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundStyle(.tertiary).rotationEffect(.degrees(open ? 90 : 0))
            }
            .frame(minHeight: 28)
            .padding(.horizontal, Page.margin)
            .padding(.vertical, 8)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .alignmentGuide(.listRowSeparatorLeading) { _ in Page.margin }
        .accessibilityValue(open ? "Open" : "Folded")
    }
}

/// Something found in a conversation, to open there.
struct Place: Hashable {
    let session: Session
    let hit: Hit
    let query: String
}

/// What matches: sessions by name, then everything said in them, on every
/// machine shown.
private struct SearchResults: View {
    @Environment(AppModel.self) private var app
    let query: String
    @State private var rows: [SessionRow] = []
    @State private var most = 5
    @State private var found: [AppModel.Found] = []
    @State private var looking = true
    @State private var failed: [String] = []

    private var words: String { query.trimmingCharacters(in: .whitespaces) }

    var body: some View {
        List {
            Group {
                if !rows.isEmpty {
                    Section("Sessions") {
                        ForEach(rows.prefix(most)) { r in
                            NavigationLink(value: r.session) { SessionRowView(row: r, whence: Whence(project: r.session.project, machine: app.shown.count > 1 ? r.session.machine : "")) }
                        }
                        if rows.count > most { Button("Show more") { most += 40 }.badge(rows.count - most) }
                    }
                }
                if words.count > 1 {
                    Section {
                        if !failed.isEmpty { Notice(text: "Couldn't search on \(failed.joined(separator: ", ")).") }
                        ForEach(found) { f in
                            NavigationLink(value: f.session) {
                                HStack {
                                    Text(f.session.name).font(.subheadline.weight(.semibold)).lineLimit(1)
                                    Spacer(minLength: 8)
                                    if app.shown.count > 1 { DeviceTag(name: f.session.machine).font(.footnote) }
                                }
                            }
                            .listRowSeparator(.hidden, edges: .bottom)
                            ForEach(f.hits.prefix(3)) { h in
                                // Its time says where in the conversation it is.
                                if h.at > 0 {
                                    NavigationLink(value: Place(session: f.session, hit: h, query: words)) { HitRow(hit: h, query: words) }
                                } else {
                                    NavigationLink(value: f.session) { HitRow(hit: h, query: words) }
                                }
                            }
                            .padding(.leading, 12)
                        }
                    } header: {
                        HStack {
                            Text("In Conversations")
                            if looking { ProgressView().controlSize(.mini) }
                        }
                    }
                }
            }
            .listRowBackground(Color.clear)
        }
        .screenBackground()
        .listStyle(.plain)
        .overlay { if !looking && rows.isEmpty && found.isEmpty && failed.isEmpty { ContentUnavailableView.search(text: query) } }
        .task(id: words) {
            // Not for each letter.
            try? await Task.sleep(for: .milliseconds(120))
            let l = await app.search(words)
            guard !Task.isCancelled else { return }
            most = 5
            rows = l
            found = []
            failed = []
            looking = words.count > 1
            guard looking else { return }
            try? await Task.sleep(for: .milliseconds(250))
            guard !Task.isCancelled else { return }
            let q = words
            let bad = await app.searchTalk(q) { f in
                guard q == words else { return }
                let at = f.session.updatedAt ?? .distantPast
                found.insert(f, at: found.firstIndex { ($0.session.updatedAt ?? .distantPast) < at } ?? found.endIndex)
            }
            guard !Task.isCancelled else { return }
            failed = bad
            looking = false
        }
    }
}

#if DEBUG
    /// The cards that wait on you, with made-up words (RUSH_NEED): a real one
    /// is gone as soon as it's answered.
    private struct SampleNeeds: View {
        var body: some View {
            card("Your decision", "signpost.right.and.left.fill", "Polish the app icon", "studio", "MacBook Pro") {
                HStack {
                    Text("Bottle colour").font(.body.weight(.medium))
                    Spacer()
                    Button("Decide") {}.buttonStyle(NeedButton(prominent: true, wide: false)).fixedSize()
                }
            }
            card("Needs approval", "hand.raised.fill", "Check the offline cache", "atlas", "Desktop") {
                Text("Run the cache tests").font(.body.weight(.medium))
                Choice { Button("Deny") {}.buttonStyle(NeedButton()) } yes: {
                    Button("Allow Once") {}.buttonStyle(NeedButton(prominent: true))
                }
            }
        }

        private func card(_ label: String, _ symbol: String, _ name: String, _ project: String, _ machine: String, @ViewBuilder _ asked: () -> some View) -> some View {
            NeedCard(words: label, symbol: symbol, note: Text("2m")) {
                VStack(alignment: .leading, spacing: 10) {
                    VStack(alignment: .leading, spacing: 2) {
                        Whence(project: project, machine: machine)
                        Text(name).font(.title3.bold())
                    }
                    asked()
                }
            }
            .padding(.horizontal, Page.margin)
            .padding(.vertical, 5)
            .listRowSeparator(.hidden)
        }
    }
#endif

/// One session in a list: its name, what it's doing or said, and where.
struct SessionRowView: View {
    let row: SessionRow
    var whence = Whence()

    var body: some View {
        let s = row.session
        let state: SessionState = row.runsWorking > 0 && s.state != .blocked ? .working : s.state
        let loud = state == .blocked || state.atWork || s.finished || s.failed
        Hung {
            StateMark(state: state, news: s.finished, failed: s.failed)
        } words: {
            VStack(alignment: .leading, spacing: 2) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    if whence.isEmpty { name(s, loud) } else { whence }
                    Spacer(minLength: 4)
                    if !state.atWork { Ago(date: s.updatedAt).font(.footnote).monospacedDigit().foregroundStyle(.secondary) }
                }
                if !whence.isEmpty { name(s, loud) }
                if let w = words(s) {
                    Text(Hit.plain(w)).font(.subheadline).foregroundStyle(state == .blocked ? AnyShapeStyle(Rush.attention) : s.failed && !state.atWork ? AnyShapeStyle(Rush.failed) : AnyShapeStyle(Rush.soft)).lineLimit(2)
                }
                let under = runs(s)
                if !under.isEmpty { Text(under).font(.footnote).foregroundStyle(Rush.faint).lineLimit(1) }
            }
        }
        .padding(.vertical, 12)
        .contentShape(.rect)
        .accessibilityElement(children: .combine)
    }

    private func name(_ s: Session, _ loud: Bool) -> some View {
        Text(s.name).font(loud ? .headline : .body).lineLimit(2)
    }

    /// What it's doing, or what became of it, when there's anything to say.
    private func words(_ s: Session) -> String? {
        if s.state == .blocked { return s.activity }
        if s.state.atWork { return s.detail.hasSuffix(" working") && row.runsWorking > 0 ? nil : s.activity }
        if s.failed { return s.detail.nonEmpty?.firstUp ?? "Stopped with an error" }
        // Finished: how its last answer began.
        if s.finished { return s.detail.nonEmpty?.firstUp }
        return nil
    }

    private func runs(_ s: Session) -> String {
        let n = row.runsWorking
        return n > 0 ? "\(n) subagent\(n == 1 ? "" : "s") working" : s.state.atWork ? "" : s.modelName
    }
}
