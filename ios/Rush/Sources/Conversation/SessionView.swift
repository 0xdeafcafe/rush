import PhotosUI
import SwiftUI

/// One session: its conversation, what it asks of you and a box to write
/// to it. Its agents, changes and numbers are in the menu, loaded only
/// when opened.
struct SessionView: View {
    @Environment(AppModel.self) private var app
    @Environment(\.scenePhase) private var phase
    let session: Session
    @State private var model: ConversationModel?
    @State private var pane: Pane?
    @State private var details = false

    enum Pane: String, Identifiable, Hashable {
        case agents = "Agents", changes = "Changes", overview = "Overview"
        var id: String { rawValue }
    }

    var body: some View {
        Group {
            if let model { ConversationView(model: model) } else { Opening(machine: session.machine, slow: false) {} }
        }
        .navigationTitle(model?.info.name ?? session.name)
        .navigationSubtitle(subtitle)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.hidden, for: .tabBar)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Menu("More", systemImage: "ellipsis") {
                    Button("Agents", systemImage: "person.2") { pane = .agents }
                    Button("Changes", systemImage: "plusminus") { pane = .changes }
                    Button("Overview", systemImage: "chart.bar") { pane = .overview }
                    Divider()
                    Button("Details", systemImage: "info.circle") { details = true }
                }
            }
        }
        .navigationDestination(item: $pane) { p in
            if let model {
                Group {
                    switch p {
                    case .agents: AgentsPane(model: model)
                    case .changes: ChangesPane(model: model)
                    case .overview: OverviewPane(model: model)
                    }
                }
                .navigationTitle(p.rawValue)
                .navigationBarTitleDisplayMode(.inline)
                .toolbar(.hidden, for: .tabBar)
            }
        }
        .sheet(isPresented: $details) { if let model { DetailsSheet(model: model) } }
        .onAppear {
            if model == nil { model = app.conversation(session) }
            model?.start()
        }
        .onDisappear { model?.stop() }
        .onChange(of: phase) { _, p in
            if p == .active { model?.start() } else if p == .background { model?.stop() }
        }
    }

    /// Which machine it's on, with more than one, then how it's going.
    private var subtitle: String {
        [app.several ? session.machine : "", going].filter { !$0.isEmpty }.joined(separator: " · ")
    }

    private var going: String {
        guard let model else { return "" }
        switch model.phase {
        case .loading: return "Loading…"
        case .updating: return "Updating…"
        case .lost: return "Reconnecting…"
        case .failed: return ""
        case .live:
            return [model.info.stateWords.prefix(1).uppercased() + model.info.stateWords.dropFirst(), model.info.modelName]
                .joined(separator: " · ")
        }
    }
}

/// The conversation and its box.
struct ConversationView: View {
    let model: ConversationModel
    @State private var failure: String?
    @State private var place = ScrollPosition(edge: .bottom)
    @State private var atEnd = true
    @State private var touching = false
    /// Older rows are going in above: what's on screen stays put.
    @State private var growing = false
    /// What it's waiting for has taken longer than it should.
    @State private var slow = false

    private var waiting: Bool { model.phase == .loading || model.phase == .updating }

    var body: some View {
        ScrollView {
            // Not lazy: the feed gives a few dozen rows at a time, and rows
            // of known height are what keeps scrolling still.
            VStack(alignment: .leading, spacing: 14) {
                if model.more { earlier }
                ForEach(model.rows) { RowView(row: $0).equatable() }
                Tail(model: model, failure: $failure)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
        }
        .defaultScrollAnchor(.bottom)
        .defaultScrollAnchor(atEnd || growing ? .bottom : .top, for: .sizeChanges)
        .scrollPosition($place)
        .scrollDismissesKeyboard(.interactively)
        .onScrollGeometryChange(for: Edges.self) { g in
            Edges(
                end: g.contentSize.height + g.contentInsets.bottom - g.visibleRect.maxY < 60,
                top: g.contentOffset.y + g.contentInsets.top < 300, height: g.contentSize.height)
        } action: { was, now in
            if touching {
                // Only a finger leaves the end; words arriving don't.
                atEnd = now.end
                if now.top && !was.top && !now.end { more() }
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
                .overlay(alignment: .topTrailing) { if !atEnd { toEnd } }
        }
        .safeAreaInset(edge: .top, spacing: 0) { trouble }
        .sensoryFeedback(.warning, trigger: model.approvals.count + model.questions.count) { a, b in b > a }
    }

    private struct Edges: Equatable { var end: Bool, top: Bool, height: CGFloat }

    private var toEnd: some View {
        Button("Go to the latest", systemImage: "arrow.down") { atEnd = true; place.scrollTo(edge: .bottom) }
            .labelStyle(.iconOnly)
            .font(.body.weight(.semibold))
            .frame(width: 40, height: 40)
            .background(.regularMaterial, in: .circle)
            .overlay { Circle().strokeBorder(.quaternary) }
            .buttonStyle(.plain)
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

    private func bar(_ n: Notice) -> some View {
        n.padding(.horizontal, 16).padding(.vertical, 10).background(.bar)
    }
}

/// The end of the conversation, which is what changes while an agent
/// writes: on its own, so the rows above aren't gone over each time.
private struct Tail: View {
    let model: ConversationModel
    @Binding var failure: String?

    /// The last row already says what's being done.
    private var running: Bool {
        if case .steps(let s)? = model.rows.last?.kind { s.contains { $0.running } } else { false }
    }

    var body: some View {
        if !model.live.isEmpty {
            MarkdownView(blocks: model.live).frame(maxWidth: .infinity, alignment: .leading)
        } else if model.state.atWork && model.phase == .live && !running {
            HStack(spacing: 8) {
                ProgressView().controlSize(.small).frame(width: 20)
                Text(model.info.detail.nonEmpty ?? "Working…").font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
            }
            .frame(minHeight: 36)
        }
        ForEach(model.approvals, id: \.self) { ApprovalCard(ask: $0, model: model, failure: $failure) }
        ForEach(model.questions, id: \.self) { QuestionCard(ask: $0, model: model, failure: $failure) }
        if let d = model.decisions, !model.state.atWork {
            DecisionsCard(decisions: d, model: model, failure: $failure).id(d["ID"].string)
        }
        ForEach(Array(model.info.queue.enumerated()), id: \.offset) { _, q in
            OutgoingBubble(text: q, note: "Queued: sends when this turn ends")
        }
        ForEach(model.outgoing) { o in
            if let e = o.failure {
                VStack(alignment: .trailing, spacing: 6) {
                    YouBubble(text: o.text, images: o.pictures.count)
                    Text("Not confirmed: \(e) It may have arrived, so check before sending it again.")
                        .font(.footnote).foregroundStyle(.red).multilineTextAlignment(.trailing)
                    HStack(spacing: 20) {
                        Button("Remove", role: .destructive) { model.discard(o) }
                        Button("Send again") { model.sendAgain(o) }.fontWeight(.semibold)
                    }
                    .font(.footnote)
                    .buttonStyle(.borderless)
                    .frame(minHeight: 32)
                }
            } else {
                OutgoingBubble(text: o.text, images: o.pictures.count, note: o.taken ? "Sent" : "Sending…")
            }
        }
    }
}

private struct OutgoingBubble: View {
    let text: String
    var images = 0
    let note: String

    var body: some View {
        VStack(alignment: .trailing, spacing: 4) {
            YouBubble(text: text, images: images).opacity(0.6)
            Text(note).font(.caption).foregroundStyle(.secondary)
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

    private var working: Bool { model.state.atWork }
    private var empty: Bool { model.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && pictures.isEmpty }

    var body: some View {
        VStack(spacing: 8) {
            if let failure {
                Notice(text: failure, action: "Dismiss") { self.failure = nil }
                    .padding(10)
                    .background(Color.codeBackground, in: .rect(cornerRadius: 12))
            }
            if !pictures.isEmpty || preparing {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack {
                        ForEach(pictures) { p in Thumb(picture: p) { pictures.removeAll { $0.id == p.id } } }
                        if preparing { ProgressView().frame(width: 64, height: 64) }
                    }
                }
            }
            HStack(alignment: .bottom, spacing: 0) {
                PhotosPicker(selection: $picked, maxSelectionCount: 8, matching: .images) {
                    Image(systemName: "plus").font(.body.weight(.medium)).foregroundStyle(.secondary).frame(width: 44, height: 44)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Attach images")
                TextField(working ? "Queue a message" : "Message", text: $model.draft, axis: .vertical)
                    .lineLimit(1...6)
                    .padding(.vertical, 11)
                if working && !empty {
                    Menu("More ways to send", systemImage: "ellipsis") {
                        Button("Send Into This Turn", systemImage: "arrow.turn.right.up") { say(steer: true) }
                        Button("Stop the Agent", systemImage: "stop.fill", role: .destructive, action: stop)
                    }
                    .labelStyle(.iconOnly)
                    .foregroundStyle(.secondary)
                    .frame(width: 36, height: 44)
                }
                button
            }
            .glassEffect(.regular, in: .rect(cornerRadius: 22))
        }
        .padding(.horizontal, 12)
        .padding(.top, 6)
        .padding(.bottom, 8)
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
                round(.primary) { if stopping { ProgressView().tint(Color.canvas) } else { Image(systemName: "stop.fill").font(.caption).foregroundStyle(Color.canvas) } }
            }
            .buttonStyle(.plain)
            .disabled(stopping)
            .accessibilityLabel("Stop")
        } else {
            Button { say(steer: false) } label: {
                round(empty ? Color(uiColor: .systemFill) : .accentColor) {
                    Image(systemName: "arrow.up").font(.subheadline.bold()).foregroundStyle(empty ? AnyShapeStyle(.secondary) : AnyShapeStyle(Rush.onAccent))
                }
            }
            .buttonStyle(.plain)
            .disabled(empty || preparing)
            .accessibilityLabel(working ? "Queue" : "Send")
            .keyboardShortcut(.return, modifiers: .command)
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
        mark().frame(width: 32, height: 32).background(c, in: .circle).frame(width: 44, height: 44)
    }

    private func say(steer: Bool) {
        model.send(model.draft.trimmingCharacters(in: .whitespacesAndNewlines), pictures: pictures, steer: steer)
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
