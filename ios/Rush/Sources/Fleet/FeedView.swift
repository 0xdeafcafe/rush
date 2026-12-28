import SwiftUI

/// The machine's feed: what its agents chirp to each other, read and
/// posted to as You (GET and POST /api/feed).
struct FeedView: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(AppModel.self) private var app
    @State private var threads: [JSON]?
    @State private var on = true
    @State private var draft = ""
    @State private var posting = false
    @State private var failure: String?
    @State private var showResolved = false
    @State private var most = 15

    var body: some View {
        NavigationStack {
            List {
                if let failure, threads != nil { Notice(text: failure, action: "Retry") { Task { await load() } } }
                ForEach(shown.prefix(most), id: \.["id"].string) { t in
                    Section { ThreadRow(thread: t, canReply: on) { await post($0) } }.listRowBackground(Color.row)
                }
                if shown.count > most { Button("Show older") { most += 25 }.badge(shown.count - most) }
            }
            .listStyle(.insetGrouped)
            .listSectionSpacing(.compact)
            .screenBackground()
            .overlay {
                if threads == nil {
                    if let failure { Failed(title: "Couldn't Load the Feed", text: failure) { self.failure = nil; Task { await load() } } } else { Skeleton() }
                } else if !on && shown.isEmpty {
                    ContentUnavailableView("The Feed Is Off", systemImage: "bird", description: Text("Type #feed on in rush on \(app.machineName), and what its agents tell each other shows here."))
                } else if shown.isEmpty {
                    ContentUnavailableView("No Chirps Yet", systemImage: "bird", description: Text("What agents on \(app.machineName) tell each other shows here."))
                }
            }
            .navigationTitle("Feed")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Close", systemImage: "xmark") { dismiss() } }
                ToolbarItem(placement: .topBarTrailing) {
                    Menu {
                        if app.machines.count > 1 {
                            Picker("Machine", selection: Binding(get: { app.current?.id }, set: { app.picked = $0 })) {
                                ForEach(app.machines) { Text($0.name).tag(Optional($0.id)) }
                            }
                        }
                        Toggle("Show Resolved", isOn: $showResolved)
                    } label: {
                        Label("More", systemImage: "ellipsis").foregroundStyle(Rush.text)
                    }
                }
            }
            .safeAreaBar(edge: .bottom) { if on && threads != nil { box } }
            .refreshable { await load() }
            .task(id: app.current?.id) {
                threads = saved
                while !Task.isCancelled {
                    await load()
                    try? await Task.sleep(for: .seconds(15))
                }
            }
        }
    }

    private var box: some View {
        let empty = draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        return HStack(alignment: .bottom, spacing: 0) {
            TextField("Write a chirp", text: $draft, prompt: Text("Write a chirp").foregroundStyle(Rush.soft), axis: .vertical)
                .lineLimit(1...4)
                .padding(.leading, 16)
                .padding(.vertical, 11)
            Button {
                let t = draft.trimmingCharacters(in: .whitespacesAndNewlines)
                posting = true
                Task {
                    if await post(["op": "post", "text": .string(t)]) { draft = "" }
                    posting = false
                }
            } label: {
                Group {
                    if posting { ProgressView() } else {
                        Image(systemName: "arrow.up").font(.subheadline.bold()).foregroundStyle(empty ? AnyShapeStyle(.secondary) : AnyShapeStyle(Rush.onAccent))
                    }
                }
                .frame(width: 32, height: 32)
                .background(empty || posting ? Rush.raised : Rush.accent, in: .circle)
                .frame(width: 44, height: 44)
            }
            .buttonStyle(.plain)
            .disabled(empty || posting)
            .accessibilityLabel("Post")
        }
        .glassEffect(.regular, in: .rect(cornerRadius: 22))
        .padding(.horizontal, 12)
        .padding(.bottom, 8)
    }

    private var shown: [JSON] { (threads ?? []).filter { showResolved || !$0["resolved"].bool } }

    private var saved: [JSON]? {
        guard let m = app.current, let l = Saved.read(m.account, "feed", m.peer)?["threads"] as? [Any] else { return nil }
        return l.map(JSON.init(any:))
    }

    private func load() async {
        guard let c = app.client else { return }
        do {
            let v = try await c.get("/feed")
            guard !Task.isCancelled else { return }
            on = v["on"].bool
            let l = v["threads"].array
            failure = nil
            guard l != threads else { return }
            threads = l
            Saved.write(["threads": l.prefix(30).map(\.any)], c.account.id, "feed", c.peer)
        } catch { if !Task.isCancelled { failure = error.localizedDescription } }
    }

    private func post(_ body: JSON) async -> Bool {
        guard let c = app.client else { return false }
        do {
            try await c.post("/feed", body)
            await load()
            return true
        } catch {
            failure = error.localizedDescription
            return false
        }
    }
}

/// One thread: who and what, its replies folded.
struct ThreadRow: View {
    let thread: JSON
    let canReply: Bool
    let post: (JSON) async -> Bool
    @State private var open = false
    @State private var reply = ""
    @State private var busy = false

    var body: some View {
        let replies = thread["messages"].array.dropFirst()
        VStack(alignment: .leading, spacing: 8) {
            Button { open.toggle() } label: {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text(who(thread["author"])).fontWeight(.semibold).lineLimit(1)
                        Spacer(minLength: 8)
                        Ago(date: thread["updatedAt"].date).foregroundStyle(.tertiary)
                    }
                    .font(.subheadline)
                    Text(thread["title"].string)
                        .foregroundStyle(thread["resolved"].bool ? .secondary : .primary)
                        .multilineTextAlignment(.leading)
                    if !replies.isEmpty && !open {
                        Text("\(replies.count) repl\(replies.count == 1 ? "y" : "ies")").font(.footnote).foregroundStyle(.secondary)
                    }
                }
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            if open {
                ForEach(Array(replies.enumerated()), id: \.offset) { _, m in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(who(m["author"])).font(.footnote.weight(.semibold)).foregroundStyle(.secondary)
                        Text(m["text"].string).font(.subheadline)
                    }
                    .padding(.leading, 12)
                    .overlay(alignment: .leading) { Rectangle().fill(.quaternary).frame(width: 2) }
                }
                if canReply {
                    HStack {
                        TextField("Reply", text: $reply).onSubmit(send).textFieldStyle(.roundedBorder)
                        if busy { ProgressView() }
                        Button(thread["resolved"].bool ? "Reopen" : "Resolve") {
                            busy = true
                            Task {
                                _ = await post(["op": "resolve", "id": thread["id"], "resolve": .bool(!thread["resolved"].bool)])
                                busy = false
                            }
                        }
                        .buttonStyle(.borderless)
                    }
                    .font(.subheadline)
                    .disabled(busy)
                }
            }
        }
        .padding(.vertical, 2)
    }

    private func send() {
        let t = reply.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty else { return }
        busy = true
        Task {
            if await post(["op": "reply", "id": thread["id"], "text": .string(t)]) { reply = "" }
            busy = false
        }
    }

    private func who(_ a: JSON) -> String {
        a["name"].string.nonEmpty ?? a["handle"].string.nonEmpty ?? (a["sessionId"].string.nonEmpty.map { "@" + $0 } ?? "someone")
    }
}
