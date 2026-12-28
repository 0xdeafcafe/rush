import PhotosUI
import SwiftUI

/// Where the sessions screen has gone. Every screen over it is pushed here,
/// never by a destination of a pushed screen's own: SwiftUI makes such a
/// screen again without end as it pushes another, and the app hangs.
@MainActor @Observable
final class Router {
    var path = NavigationPath()
    /// The list stays beside what's opened from it (iPad).
    var wide = false
    /// What waits on you, being gone through one after another.
    var review: [Session] = []

    /// The one after s, and how far along s is.
    func next(after s: Session) -> (at: Int, of: Int, next: Session?)? {
        guard review.count > 1, let i = review.firstIndex(where: { $0.key == s.key }) else { return nil }
        return (i + 1, review.count, i + 1 < review.count ? review[i + 1] : nil)
    }

    /// From the list: over it, or beside it in the place of what was there.
    func open(_ v: some Hashable) {
        if wide { path = NavigationPath() }
        path.append(v)
    }

    func go(to s: Session?) {
        if !path.isEmpty { path.removeLast() }
        if let s { path.append(s) } else { review = [] }
    }
}

/// A session's screens beside its conversation.
enum Pane: String, Identifiable, Hashable {
    case agents = "Agents", changes = "Changes", files = "Files", overview = "Overview"
    var id: String { rawValue }

    struct Of: Hashable {
        let pane: Pane
        let session: Session
    }
}

/// One of them.
struct PaneView: View {
    @Environment(AppModel.self) private var app
    let of: Pane.Of
    @State private var model: ConversationModel?

    var body: some View {
        Group {
            if let model {
                switch of.pane {
                case .agents: AgentsPane(model: model)
                case .changes: ChangesPane(model: model)
                case .files: FilesPane(model: model)
                case .overview: OverviewPane(model: model)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .navigationTitle(of.pane.rawValue)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.hidden, for: .tabBar)
        .onAppear { if model == nil { model = app.conversation(of.session) } }
    }
}

/// One session: its conversation, what it asks of you and a box to write
/// to it. Its agents, changes and numbers are in the menu, loaded only
/// when opened.
struct SessionView: View {
    @Environment(AppModel.self) private var app
    @Environment(\.scenePhase) private var phase
    let session: Session
    @State private var model: ConversationModel?
    @Environment(Router.self) private var router
    @State private var details = false
    @State private var finding = false
    /// Beside the conversation, where there's room.
    @State private var beside: Pane?

    var body: some View {
        Group {
            if let model { ConversationView(model: model, session: session) } else { Opening(machine: session.machine, slow: false) {} }
        }
        .navigationTitle(model?.info.name ?? session.name)
        .navigationSubtitle(subtitle)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.hidden, for: .tabBar)
        .toolbarTitleMenu { screens }
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Button("Find", systemImage: "magnifyingglass") { finding = true }
                    Divider()
                    screens
                } label: {
                    Label("More", systemImage: "ellipsis").foregroundStyle(Rush.text)
                }
            }
        }
        .onChange(of: model?.pane) { _, p in
            guard let p else { return }
            model?.pane = nil
            open(p)
        }
        .inspector(isPresented: Binding(get: { router.wide && beside != nil }, set: { if !$0 { beside = nil } })) {
            if let beside {
                NavigationStack {
                    PaneView(of: Pane.Of(pane: beside, session: session))
                        .id(beside)
                        .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close", systemImage: "xmark") { self.beside = nil } } }
                }
                .inspectorColumnWidth(min: 300, ideal: 360, max: 480)
            }
        }
        .sheet(isPresented: $finding) { if let model { FindSheet(model: model) } }
        .onChange(of: model?.hosted) { _, s in
            guard let s else { return }
            model?.hosted = nil
            router.path.append(app.session(s.id, on: s.machine) ?? s)
        }
        .sheet(isPresented: $details) { if let model { DetailsSheet(model: model) } }
        .onAppear {
            if model == nil { model = app.conversation(session) }
            model?.start()
            read()
            #if DEBUG
                show(ProcessInfo.processInfo.environment["RUSH_SHOW"])
            #endif
        }
        .onDisappear {
            model?.stop()
            read()
        }
        .onChange(of: phase) { _, p in
            if p == .active { model?.start() } else if p == .background { model?.stop() }
        }
    }

    #if DEBUG
        /// Opens one of its screens, for screenshots from a script.
        private func show(_ what: String?) {
            guard let what else { return }
            Task {
                try? await Task.sleep(for: .seconds(1))
                switch what {
                case "find": finding = true
                case "details": details = true
                default: if let p = Pane(rawValue: what.capitalized) { open(p) }
                }
            }
        }
    #endif

    /// What else there is of it.
    @ViewBuilder
    private var screens: some View {
        Button("Agents", systemImage: "person.2") { open(.agents) }
        Button("Changes", systemImage: "plusminus") { open(.changes) }
        Button("Files", systemImage: "square.grid.2x2") { open(.files) }
        Button("Overview", systemImage: "chart.bar") { open(.overview) }
        Divider()
        Button("Details", systemImage: "info.circle") { details = true }
    }

    private func open(_ p: Pane) {
        if router.wide { beside = beside == p ? nil : p } else { router.path.append(Pane.Of(pane: p, session: session)) }
    }

    /// What it finished with is read: as it's opened, and as it's left, for
    /// one that finished while you watched.
    private func read() {
        guard let s = app.session(session.id, on: session.machine), s.finished else { return }
        Task { await app.mark(s, .seen) }
    }

    /// Where it is; what it's doing is said at the end of the conversation.
    private var subtitle: String {
        going ?? [session.project, app.several ? session.machine : ""].filter { !$0.isEmpty }.joined(separator: " · ")
    }

    /// What's up with reading it, while something is.
    private var going: String? {
        switch model?.phase {
        case .loading: "Loading…"
        case .updating: "Updating…"
        case .lost: "Reconnecting…"
        case .failed, .live, nil: nil
        }
    }
}

/// The conversation and its box.
struct ConversationView: View {
    let model: ConversationModel
    var session: Session?
    @Environment(Router.self) private var router: Router?
    @Environment(AppModel.self) private var app: AppModel?
    /// It waited on you when it was opened: once answered, the next is offered.
    @State private var asked = false
    @State private var failure: String?
    @State private var place = ScrollPosition(edge: .bottom)
    @State private var atEnd = true
    @State private var touching = false
    /// The row just gone to, lit for a moment.
    @State private var lit: String?
    /// Older rows are going in above: what's on screen stays put.
    @State private var growing = false
    /// What it's waiting for has taken longer than it should.
    @State private var slow = false

    private var waiting: Bool { model.phase == .loading || model.phase == .updating }

    var body: some View {
        ScrollView {
            // Not lazy: the feed gives a few dozen rows at a time, and rows
            // of known height are what keeps scrolling still.
            VStack(alignment: .leading, spacing: 18) {
                if model.more { earlier }
                ForEach(model.rows) { r in
                    RowView(row: r).equatable()
                        .background { if r.id == lit { RoundedRectangle(cornerRadius: 14).fill(Rush.accent.opacity(0.18)).padding(-8) } }
                }
                Tail(model: model, failure: $failure)
            }
            .padding(.horizontal, Page.margin)
            .padding(.vertical, 12)
            .scrollTargetLayout()
            .readable()
        }
        .environment(\.assets, model.assets)
        .environment(model)
        .defaultScrollAnchor(.bottom)
        .defaultScrollAnchor(atEnd || growing ? .bottom : .top, for: .sizeChanges)
        .scrollPosition($place)
        .scrollDismissesKeyboard(.interactively)
        .onScrollGeometryChange(for: Edges.self) { g in
            Edges(
                end: g.contentSize.height + g.contentInsets.bottom - g.visibleRect.maxY < 60,
                top: g.contentOffset.y + g.contentInsets.top < 1500, height: g.contentSize.height)
        } action: { was, now in
            if touching {
                // Only a finger leaves the end; words arriving don't.
                atEnd = now.end
                if now.top && !now.end && (!was.top || now.height != was.height) { more() }
            } else if now.end {
                atEnd = true
            } else if atEnd {
                place.scrollTo(edge: .bottom)
            }
        }
        .onScrollPhaseChange { _, p in
            touching = p == .tracking || p == .interacting || p == .decelerating
            if p == .idle && atEnd { model.trim() }
        }
        .onChange(of: model.goTo) { _, id in
            guard let id else { return }
            model.goTo = nil
            atEnd = false
            withAnimation { place.scrollTo(id: id, anchor: .top); lit = id }
            Task {
                try? await Task.sleep(for: .seconds(1.6))
                withAnimation { lit = nil }
            }
        }
        // What its agents are doing, while it's at work and some are here.
        .task(id: "\(model.hasAgents)\(model.state.atWork)\(model.phase == .live)") {
            guard model.hasAgents, model.phase == .live else { return }
            repeat {
                await model.readSubs()
                try? await Task.sleep(for: .seconds(4))
            } while !Task.isCancelled && (model.state.atWork || model.subs.values.contains { SessionState(rawValue: $0["state"].string)?.atWork == true })
        }
        .sensoryFeedback(.success, trigger: model.state) { was, now in was.atWork && now == .idle }
        .onChange(of: model.sentTick) { atEnd = true; place.scrollTo(edge: .bottom) }
        .overlay { blank }
        .task(id: waiting) {
            slow = false
            guard waiting else { return }
            try? await Task.sleep(for: .seconds(5))
            if !Task.isCancelled { slow = true }
        }
        .safeAreaBar(edge: .bottom, spacing: 0) {
            Composer(model: model, failure: $failure)
                .readable()
                .overlay(alignment: .topTrailing) { if !atEnd { toEnd } }
        }
        .safeAreaBar(edge: .top, spacing: 0) {
            VStack(spacing: 8) {
                trouble
                if let router, let session, let r = router.next(after: session) { along(r, router) }
                else if let router, let session, asked, model.state != .blocked, model.decisions == nil, let n = app?.board.needs.first(where: { $0.session.key != session.key }) {
                    along("Next: \(n.session.name)", nil, "chevron.right") { router.go(to: app?.asker(n.session) ?? n.session) }
                }
            }
        }
        .onChange(of: model.state == .blocked || model.decisions != nil, initial: true) { _, on in if on { asked = true } }
        .scrollEdgeEffectStyle(.soft, for: .all)
        .background { Backdrop() }
        .sensoryFeedback(.warning, trigger: model.approvals.count + model.questions.count) { a, b in b > a }
    }

    private struct Edges: Equatable { var end: Bool, top: Bool, height: CGFloat }

    private var toEnd: some View {
        Button("Go to the latest", systemImage: "arrow.down") { atEnd = true; place.scrollTo(edge: .bottom) }
            .labelStyle(.iconOnly)
            .font(.body.weight(.semibold))
            .frame(width: 44, height: 44)
            .contentShape(.circle)
            .buttonStyle(.plain)
            .glassEffect(.regular.interactive(), in: .circle)
            .offset(x: -14, y: -50)
    }

    @ViewBuilder
    private var earlier: some View {
        Group {
            if let e = model.earlierFailed {
                Notice(text: "Couldn't load earlier messages. \(e)", action: "Retry", act: more)
            } else if model.loadingEarlier || model.filling {
                ProgressView().frame(maxWidth: .infinity)
            } else {
                Button("Show earlier", action: more).font(.subheadline).frame(maxWidth: .infinity)
            }
        }
        .frame(minHeight: 44)
    }

    private func more() {
        guard model.more, !model.loadingEarlier, model.phase == .live else { return }
        growing = true
        model.loadEarlier()
        Task {
            while model.loadingEarlier { try? await Task.sleep(for: .milliseconds(50)) }
            // The rows are laid out a frame after they're here.
            try? await Task.sleep(for: .milliseconds(120))
            growing = false
        }
    }

    @ViewBuilder
    private var blank: some View {
        if model.rows.isEmpty && model.outgoing.isEmpty && model.live.isEmpty {
            switch model.phase {
            case .loading, .updating, .lost: Opening(machine: model.info.machine, slow: slow, retry: again)
            case .failed(let e): Failed(title: "Couldn't Open It", text: e.localizedDescription) { model.retry() }
            case .live where model.approvals.isEmpty && model.questions.isEmpty && model.decisions == nil && !model.state.atWork:
                ContentUnavailableView("Nothing Said Yet", systemImage: "bubble.left", description: Text("Write to \(model.info.name) below."))
            // The end of it says what's going on: at work, or asking.
            case .live: EmptyView()
            }
        }
    }

    private func again() {
        slow = false
        model.retry()
        Task {
            try? await Task.sleep(for: .seconds(5))
            if waiting { slow = true }
        }
    }

    @ViewBuilder
    private var trouble: some View {
        if case .lost(let e) = model.phase {
            bar(Notice(text: e.localizedDescription, symbol: "wifi.exclamationmark", action: "Retry") { model.retry() })
        } else if slow && !model.rows.isEmpty {
            bar(Notice(text: "\(model.info.machine) is slow to answer. This is the conversation as it was.", symbol: "clock", action: "Retry", act: again))
        }
    }

    private func along(_ r: (at: Int, of: Int, next: Session?), _ router: Router) -> some View {
        along(r.next.map { "Next: \($0.name)" } ?? "Done", "\(r.at) of \(r.of)", r.next == nil ? "checkmark" : "chevron.right") { router.go(to: r.next) }
    }

    private func along(_ words: String, _ count: String?, _ symbol: String, _ go: @escaping () -> Void) -> some View {
        Button(action: go) {
            HStack(spacing: 8) {
                if let count { Text(count).foregroundStyle(.secondary).monospacedDigit() }
                Text(words).fontWeight(.semibold).lineLimit(1)
                Image(systemName: symbol).font(.caption.weight(.semibold))
            }
            .font(.footnote)
            .padding(.horizontal, 16)
            .frame(minHeight: 44)
            .contentShape(.capsule)
        }
        .buttonStyle(.plain)
        .glassEffect(.regular.interactive(), in: .capsule)
        .padding(.horizontal, 20)
        .padding(.top, 4)
    }

    private func bar(_ n: Notice) -> some View {
        n.padding(.horizontal, 16).padding(.vertical, 12)
            .glassEffect(.regular, in: .rect(cornerRadius: 20))
            .padding(.horizontal, 12).padding(.top, 4)
    }
}

/// The end of the conversation, which is what changes while an agent
/// writes: on its own, so the rows above aren't gone over each time.
private struct Tail: View {
    @Environment(AppModel.self) private var app
    let model: ConversationModel
    @Binding var failure: String?

    /// The last row already says what's being done.
    private var running: Bool {
        switch model.rows.last?.kind {
        case .steps(let s): s.contains { $0.running }
        case .agent(let s): s.running
        default: false
        }
    }

    var body: some View {
        if !model.live.isEmpty {
            MarkdownView(blocks: model.live).frame(maxWidth: .infinity, alignment: .leading)
        }
        // There for as long as it works, so it doesn't come and go between steps.
        if model.starting || model.state.atWork && model.phase == .live {
            working(running || !model.live.isEmpty ? "" : model.state.atWork ? model.info.detail.nonEmpty ?? "Working…" : "Working…")
        }
        ForEach(model.approvals, id: \.self) { ApprovalCard(ask: $0, model: model, failure: $failure) }
        ForEach(model.questions, id: \.self) { QuestionCard(ask: $0, model: model, failure: $failure) }
        if let d = model.decisions, !model.state.atWork {
            DecisionsCard(decisions: d, model: model, failure: $failure).id(d["ID"].string)
        }
        ForEach(Array(model.info.queue.enumerated()), id: \.offset) { i, q in
            Queued(at: i, text: q, model: model, failure: $failure)
        }
        ForEach(model.outgoing) { o in
            if let e = o.failure {
                VStack(alignment: .trailing, spacing: 6) {
                    YouBubble(text: o.text, images: o.pictures.count)
                    Text("Not confirmed: \(e) It may have arrived, so check before sending it again.")
                        .font(.footnote).foregroundStyle(Rush.failed).multilineTextAlignment(.trailing)
                    HStack(spacing: 20) {
                        Button("Remove", role: .destructive) { model.discard(o) }
                        Button("Send again") { model.sendAgain(o) }.fontWeight(.semibold)
                    }
                    .font(.footnote)
                    .buttonStyle(.borderless)
                    .frame(minHeight: 32)
                }
            } else {
                Bubble(text: o.text, images: o.pictures.count, reply: model.replyIn(o.text), note: model.waits(o) ? "Queued: sends when this turn ends" : o.late ? "Still sending…" : nil)
            }
        }
        if ended { signature; shortcuts }
        if stopped {
            Button("Continue") { model.send("Continue", pictures: [], steer: false) }
                .buttonStyle(Pill(ink: true, wide: false))
        }
    }

    /// It has had its say, and nothing waits on you but a reply.
    private var ended: Bool {
        guard model.phase == .live, !model.state.atWork, !model.starting, model.outgoing.isEmpty, model.approvals.isEmpty, model.questions.isEmpty, model.decisions == nil,
            case .say = model.rows.last?.kind else { return false }
        return true
    }

    /// It ended on an error, and nothing is trying again.
    private var stopped: Bool {
        guard model.phase == .live, !model.state.atWork, !model.starting, model.outgoing.isEmpty, case .error = model.rows.last?.kind else { return false }
        return true
    }

    /// The files this answer changed, since you last wrote.
    private var edits: (files: Int, added: Int, removed: Int) {
        var files = Set<String>(), a = 0, d = 0
        for r in model.rows.reversed() {
            if case .you = r.kind { break }
            guard case .steps(let l) = r.kind else { continue }
            for s in l where !s.failed && s.call.added + s.call.removed > 0 {
                files.insert(s.call.input["Path"].string)
                a += s.call.added
                d += s.call.removed
            }
        }
        return (files.count, a, d)
    }

    /// What there is to look at after an answer.
    @ViewBuilder
    private var shortcuts: some View {
        let e = edits, n = model.subs.count
        if e.files > 0 || n > 0 {
            HStack(spacing: 10) {
                if e.files > 0 {
                    shortcut("Changes", "plusminus", .changes) {
                        Text("\(e.files) file\(e.files == 1 ? "" : "s")").fontWeight(.semibold)
                        Counts(added: e.added, removed: e.removed)
                    }
                }
                if n > 0 {
                    let on = model.subs.values.count { SessionState(rawValue: $0["state"].string)?.atWork == true }
                    shortcut("Agents", "person.2", .agents) { Text(on > 0 ? "\(on) working" : "\(n) finished").fontWeight(.semibold) }
                }
            }
        }
    }

    private func shortcut(_ name: String, _ symbol: String, _ p: Pane, @ViewBuilder _ said: () -> some View) -> some View {
        Button { model.pane = p } label: {
            VStack(alignment: .leading, spacing: 3) {
                Label(name, systemImage: symbol).font(.footnote).foregroundStyle(.secondary)
                HStack(spacing: 6) { said() }.font(.subheadline).lineLimit(1)
            }
            .padding(14)
            .frame(maxWidth: .infinity, alignment: .leading)
            .pane(.rect(cornerRadius: 18, style: .continuous))
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
    }

    /// Whose words those were, and when.
    private var signature: some View {
        TimelineView(.everyMinute) { _ in
            let when = model.info.updatedAt.map { Date.now.timeIntervalSince($0) < 60 ? "just now" : $0.formatted(.relative(presentation: .named)) }
            // The list counts them; the conversation only has its own.
            let runs = max(model.info.workingRuns, app.session(model.info.id, on: model.info.machine)?.workingRuns ?? 0)
            HStack(spacing: 6) {
                if runs > 0 { ProgressView().controlSize(.mini) }
                Text(runs > 0 ? "\(runs) subagent\(runs == 1 ? "" : "s") still working"
                    : [model.info.modelName, model.state == .idle ? nil : model.info.stateWords, when].compactMap { $0?.nonEmpty }.joined(separator: " · "))
            }
        }
        .font(.footnote).foregroundStyle(.secondary)
    }

    private func working(_ words: String) -> some View {
        ThinkingLine(words: words)
    }
}

/// A message of yours that waits for the turn to end: said so, and yours to
/// change or take back until then.
private struct Queued: View {
    let at: Int
    let text: String
    let model: ConversationModel
    @Binding var failure: String?
    @State private var changing = false
    @State private var busy = false

    var body: some View {
        let reply = model.replyIn(text)
        VStack(alignment: .trailing, spacing: 6) {
            // Its own tap would send a second message, not change this one.
            Group { if let reply { ReplyBubble(reply: reply) } else { YouBubble(text: text, images: 0) } }
                .allowsHitTesting(false)
                .opacity(0.75)
            HStack(spacing: 16) {
                Label("Queued", systemImage: "clock").foregroundStyle(Rush.soft)
                    .accessibilityLabel("Queued: sends when this turn ends")
                Button("Change") { changing = true }.fontWeight(.semibold)
                Button("Remove", role: .destructive) {
                    busy = true
                    Task {
                        failure = await model.unqueue(at, text).map { "It wasn't removed: \($0)" }
                        busy = false
                    }
                }
            }
            .font(.footnote)
            .buttonStyle(.borderless)
            .frame(minHeight: 36)
            .disabled(busy)
        }
        .sheet(isPresented: $changing) { QueuedSheet(at: at, was: text, reply: reply, model: model) }
    }
}

/// Changes a queued message: its answers as they were picked, or its words.
private struct QueuedSheet: View {
    let at: Int
    let was: String
    let reply: Reply?
    let model: ConversationModel
    @Environment(\.dismiss) private var dismiss
    @State private var state = Deciding()
    @State private var words = ""
    @State private var busy = false
    @State private var failure: String?

    /// The whole message, as it will be.
    private var text: String {
        guard let reply else { return words.trimmingCharacters(in: .whitespacesAndNewlines) }
        return [words.trimmingCharacters(in: .whitespacesAndNewlines), Answers.text(reply.to.asks, state)].filter { !$0.isEmpty }.joined(separator: "\n\n")
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    if let failure { Notice(text: failure) }
                    if let reply { DecisionForm(asks: reply.to.asks, state: $state) }
                    if reply == nil || !(reply?.rest.isEmpty ?? true) {
                        TextField("Message", text: $words, axis: .vertical).lineLimit(3...20).padding(14).pane(.rect(cornerRadius: 18, style: .continuous))
                    }
                }
                .padding(20)
            }
            .scrollDismissesKeyboard(.interactively)
            .background { Backdrop() }
            .navigationTitle("Queued")
            .navigationSubtitle("Sends when this turn ends")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel", systemImage: "xmark") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save", systemImage: "checkmark") {
                        busy = true
                        Task {
                            failure = await model.requeue(at, was, as: text).map { "It wasn't changed: \($0)" }
                            busy = false
                            if failure == nil { dismiss() }
                        }
                    }
                    .buttonStyle(.glassProminent)
                    .tint(Rush.accent)
                    .disabled(busy || text.isEmpty || text == was)
                }
            }
        }
        .inked()
        .onAppear {
            words = reply?.rest ?? was
            if var d = reply?.to {
                d.answers = Dictionary((reply?.said ?? []).map { ($0.ref, $0) }) { $1 }
                state = Deciding(d)
            }
        }
    }
}

/// What you said and the conversation doesn't hold yet: as it will be.
private struct Bubble: View {
    let text: String
    var images = 0
    var reply: Reply?
    let note: String?

    var body: some View {
        VStack(alignment: .trailing, spacing: 4) {
            if let reply { ReplyBubble(reply: reply, images: images) } else { YouBubble(text: text, images: images) }
            if let note { Text(note).font(.caption).foregroundStyle(.secondary) }
        }
    }
}

/// The box: a message, images, send or steer, and stop while it works.
struct Composer: View {
    @Bindable var model: ConversationModel
    @Binding var failure: String?
    @State private var pictures: [Picture] = []
    @State private var picked: [PhotosPickerItem] = []
    @State private var preparing = false
    @State private var stopping = false
    @State private var camera = false
    @State private var picking = false
    @AppStorage(QuickReplies.key) private var replies = QuickReplies.usual

    /// Said often enough to have a button, while it waits for you to say
    /// anything.
    private var quick: [String] {
        guard !working, empty, asked, model.phase == .live, model.approvals.isEmpty, model.questions.isEmpty, model.decisions == nil, model.outgoing.isEmpty else { return [] }
        return QuickReplies.read(replies)
    }

    /// Its last words ask you something, so a word may answer it.
    private var asked: Bool {
        if case .say(_, let t) = model.rows.last?.kind { t.trimmingCharacters(in: .whitespacesAndNewlines.union(.init(charactersIn: "*_`"))).hasSuffix("?") } else { false }
    }

    private var working: Bool { model.state.atWork || model.starting }
    /// The decisions that wait on you, which what you write answers.
    private var waiting: JSON? { working ? nil : model.decisions }
    private var empty: Bool { model.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && pictures.isEmpty }

    var body: some View {
        GlassEffectContainer(spacing: 8) { box }
            .animation(.snappy(duration: 0.25), value: waiting != nil && !empty)
            .padding(.horizontal, 16)
            .padding(.top, 6)
            .padding(.bottom, 8)
    }

    private var box: some View {
        VStack(spacing: 8) {
            if let failure {
                Notice(text: failure, action: "Dismiss") { self.failure = nil }
                    .padding(10)
                    .glassEffect(.regular, in: .rect(cornerRadius: 18))
            }
            if let d = waiting, !empty { ReplyingBar(model: model, decisions: d) }
            if !pictures.isEmpty || preparing {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack {
                        ForEach(pictures) { p in Thumb(picture: p) { pictures.removeAll { $0.id == p.id } } }
                        if preparing { ProgressView().frame(width: 64, height: 64) }
                    }
                }
            }
            if !quick.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        ForEach(quick, id: \.self) { q in
                            Button(q) { model.send(q, pictures: [], steer: false) }
                                .font(.subheadline).buttonStyle(.plain)
                                .padding(.horizontal, 14).frame(minHeight: 36)
                                .glassEffect(.regular.interactive(), in: .capsule)
                        }
                    }
                }
                .scrollClipDisabled()
            }
            HStack(alignment: .bottom, spacing: 8) {
                Menu {
                    Button("Photo Library", systemImage: "photo.on.rectangle") { picking = true }
                    if UIImagePickerController.isSourceTypeAvailable(.camera) { Button("Take a Photo", systemImage: "camera") { camera = true } }
                    Button("Paste Picture", systemImage: "doc.on.clipboard", action: paste).disabled(!UIPasteboard.general.hasImages)
                } label: {
                    Image(systemName: "plus").font(.body.weight(.medium)).frame(width: 48, height: 48).contentShape(.circle)
                }
                .buttonStyle(.plain)
                .glassEffect(.regular.interactive(), in: .circle)
                .accessibilityLabel("Attach images")
                HStack(alignment: .bottom, spacing: 0) {
                MessageField(placeholder: working ? "Say what's next" : !model.approvals.isEmpty || !model.questions.isEmpty ? "Reply instead" : waiting == nil ? "Reply" : "Or in your own words", text: $model.draft)
                    .padding(.leading, 18)
                if working && !empty {
                    Menu("More ways to send", systemImage: "ellipsis") {
                        Button("Send Into This Turn", systemImage: "arrow.turn.right.up") { say(steer: true) }
                        Button("Stop the Agent", systemImage: "stop.fill", role: .destructive, action: stop)
                    }
                    .labelStyle(.iconOnly)
                    .foregroundStyle(.secondary)
                    .frame(width: 36, height: 48)
                }
                button
                }
                .glassEffect(.regular, in: .rect(cornerRadius: 24))
            }
        }
        .photosPicker(isPresented: $picking, selection: $picked, maxSelectionCount: 8, matching: .images)
        .fullScreenCover(isPresented: $camera) { Camera { add([$0]) }.ignoresSafeArea() }
        .sensoryFeedback(.impact(weight: .light), trigger: model.sentTick)
        .onChange(of: picked) { _, items in
            guard !items.isEmpty else { return }
            picked = []
            preparing = true
            Task {
                var bad = 0
                for i in items {
                    if let d = try? await i.loadTransferable(type: Data.self),
                        let p = await Task.detached(operation: { ImagePrep.picture(d) }).value { pictures.append(p) } else { bad += 1 }
                }
                preparing = false
                if bad > 0 { failure = "Couldn't read \(bad == 1 ? "a picture" : "\(bad) pictures")." }
            }
        }
    }

    @ViewBuilder
    private var button: some View {
        if working && empty {
            Button(action: stop) {
                round(Rush.raised) { if stopping { ProgressView() } else { Image(systemName: "stop.fill").font(.caption).foregroundStyle(Rush.text) } }
            }
            .buttonStyle(.plain)
            .disabled(stopping)
            .accessibilityLabel("Stop")
        } else if empty {
            // Nothing to send yet: nothing to press.
            Color.clear.frame(width: 18, height: 48)
        } else {
            Button { say(steer: false) } label: {
                round(Rush.accent) {
                    Image(systemName: "arrow.up").font(.subheadline.bold()).foregroundStyle(Rush.onAccent)
                }
            }
            .buttonStyle(.plain)
            .disabled(preparing)
            .accessibilityLabel(working ? "Queue" : waiting == nil ? "Send" : model.answersAlong ? "Send with your answers" : "Send just your message")
            .keyboardShortcut(.return, modifiers: .command)
        }
    }

    private func paste() { add(UIPasteboard.general.images ?? []) }

    private func add(_ l: [UIImage]) {
        preparing = true
        Task {
            for i in l {
                if let p = await Task.detached(operation: { i.jpegData(compressionQuality: 0.9).flatMap(ImagePrep.picture) }).value { pictures.append(p) }
            }
            preparing = false
        }
    }

    private func stop() {
        stopping = true
        Task {
            failure = await model.op(["op": "interrupt"])
            stopping = false
        }
    }

    private func round(_ c: Color, @ViewBuilder _ mark: () -> some View) -> some View {
        mark().frame(width: 32, height: 32).background(c, in: .circle).frame(width: 48, height: 48)
    }

    private func say(steer: Bool) {
        let text = model.draft.trimmingCharacters(in: .whitespacesAndNewlines)
        if let d = waiting { model.reply(text, pictures: pictures, to: d) } else { model.send(text, pictures: pictures, steer: steer) }
        model.draft = ""
        pictures = []
    }
}

struct Thumb: View {
    let picture: Picture
    let remove: () -> Void

    var body: some View {
        ZStack(alignment: .topTrailing) {
            if let ui = picture.thumb {
                Image(uiImage: ui).resizable().scaledToFill().frame(width: 64, height: 64).clipShape(.rect(cornerRadius: 12))
            }
            Button(action: remove) {
                Image(systemName: "xmark.circle.fill").symbolRenderingMode(.palette).foregroundStyle(.white, .black.opacity(0.6))
            }
            .offset(x: 6, y: -6)
        }
        .padding(6)
    }
}

/// Pictures as a send carries them: a type an agent takes, at most
/// 2000px, as JPEG when it's another type or big (picture in app.js).
enum ImagePrep {
    private static func thumb(_ d: Data) -> UIImage? {
        UIImage(data: d)?.preparingThumbnail(of: CGSize(width: 192, height: 192))
    }

    static func picture(_ data: Data) -> Picture? {
        let takes: [(String, [UInt8])] = [("image/png", [0x89, 0x50]), ("image/jpeg", [0xFF, 0xD8]), ("image/gif", [0x47, 0x49])]
        if data.count < 4_500_000, let t = takes.first(where: { data.starts(with: $0.1) }) {
            return Picture(type: t.0, data: data.base64EncodedString(), thumb: thumb(data))
        }
        guard let img = UIImage(data: data) else { return nil }
        let k = min(1, 2000 / max(img.size.width, img.size.height))
        let size = CGSize(width: (img.size.width * k).rounded(), height: (img.size.height * k).rounded())
        let fmt = UIGraphicsImageRendererFormat()
        fmt.scale = 1
        let out = UIGraphicsImageRenderer(size: size, format: fmt).image { _ in img.draw(in: CGRect(origin: .zero, size: size)) }
        guard let jpg = out.jpegData(compressionQuality: 0.85) else { return nil }
        return Picture(type: "image/jpeg", data: jpg.base64EncodedString(), thumb: thumb(jpg))
    }
}

/// What you say most, a tap from being said; yours to change in Settings.
enum QuickReplies {
    static let key = "quickReplies"
    static let usual = "Continue\nYes\nNo"

    static func read(_ s: String) -> [String] {
        s.split(separator: "\n").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
    }
}

private struct Camera: UIViewControllerRepresentable {
    let took: (UIImage) -> Void
    @Environment(\.dismiss) private var dismiss

    func makeUIViewController(context: Context) -> UIImagePickerController {
        let c = UIImagePickerController()
        c.sourceType = .camera
        c.delegate = context.coordinator
        return c
    }

    func updateUIViewController(_: UIImagePickerController, context: Context) {}
    func makeCoordinator() -> Coordinator { Coordinator(self) }

    final class Coordinator: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate {
        let of: Camera
        init(_ c: Camera) { of = c }

        func imagePickerController(_: UIImagePickerController, didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]) {
            if let i = info[.originalImage] as? UIImage { of.took(i) }
            of.dismiss()
        }

        func imagePickerControllerDidCancel(_: UIImagePickerController) { of.dismiss() }
    }
}
