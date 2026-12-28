import SwiftUI

/// A place in a conversation that holds what was searched for.
struct Hit: Hashable, Sendable, Identifiable {
    let who: String
    let snippet: String
    /// When, in ms; 0 when it isn't known.
    let at: Double
    let ref: String
    var id: String { "\(ref)/\(at)/\(snippet.prefix(40))" }

    init(_ j: JSON) {
        who = j["who"].string
        snippet = String(j["snippet"].string.prefix(400))
        at = j["at"].double
        ref = j["ref"].string
    }

    var date: Date? { at > 0 ? Date(timeIntervalSince1970: at / 1000) : nil }
    var by: String { who == "you" ? "You" : who == "agent" ? "Agent" : Words.tool(who) }

    /// s as it would read: a path by its file and folder, and no markdown
    /// marks. A path keeps as much as has a word of q in it, so what was
    /// found still shows.
    static func plain(_ s: String, finding q: String = "") -> String {
        let words = q.split(separator: " ").map(String.init).filter { $0.count > 1 }
        var t = s.replacing(/(\w+:\/)?((?:~|\/)(?:[\w.@+\-]+\/)+[\w.@+\-]+)/) { m -> String in
            if m.1 != nil { return String(m.0) } // an address
            let parts = m.2.split(separator: "/")
            guard parts.count > 2 else { return String(m.2) }
            let hit = parts.firstIndex { p in words.contains { String(p).localizedStandardContains($0) } } ?? parts.count
            return parts[min(hit, parts.count - 2)...].joined(separator: "/")
        }
        t = t.replacing(/!?\[([^\]\n]*)\]\([^)\s]*\)/) { String($0.1) }
        t = t.replacing(/\|?(?:\s*:?-{3,}:?\s*\|)+(?:\s*:?-{3,}:?)?/, with: " ")
        t = t.replacing(/```\w*|\*\*|`/, with: "")
        t = t.replacing(/(^|\s)#{1,6}\s+/) { String($0.1) }
        t = t.replacing(/^\s*[-*]\s+(?:\[[ x]\]\s+)?/, with: "")
        t = t.replacing(/^((?:\.\.\.|…)\s*)[-*]\s+/) { String($0.1) }
        t = t.replacing(/(?:\s+-|\s*\n\s*[-*])\s+(?:\[[ x]\]\s+)?|\s*\|\s*/, with: " · ")
        t = t.replacing(/(?:\s*·\s*){2,}/, with: " · ")
        return t.trimmingCharacters(in: CharacterSet(charactersIn: " ·\n\t"))
    }

    /// s with each word of q in it made to stand out.
    static func lit(_ s: String, _ q: String) -> AttributedString {
        var a = AttributedString(s)
        for w in q.split(separator: " ") where w.count > 1 && !w.contains(":") {
            var from = a.startIndex
            while from < a.endIndex, let r = a[from...].range(of: w, options: [.caseInsensitive, .diacriticInsensitive]) {
                a[r].font = .footnote.bold()
                a[r].foregroundColor = .primary
                from = r.upperBound
            }
        }
        return a
    }
}

struct HitRow: View {
    let hit: Hit
    let query: String

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack {
                Text(hit.by).font(.caption.weight(.semibold)).foregroundStyle(hit.who == "you" ? AnyShapeStyle(Color.accentColor) : AnyShapeStyle(.secondary))
                Spacer()
                Ago(date: hit.date).font(.caption).foregroundStyle(.tertiary)
            }
            Text(Hit.lit(Hit.plain(hit.snippet, finding: query), query)).font(.footnote).foregroundStyle(.secondary).lineLimit(3)
        }
        .contentShape(.rect)
    }
}

/// Finds in one conversation: all of it, on its machine. Before anything's
/// typed, your own messages, to go back to.
struct FindSheet: View {
    let model: ConversationModel
    @Environment(\.dismiss) private var dismiss
    @State private var query = ""
    @State private var hits: [Hit]?
    @State private var failure: String?
    @State private var open: Hit?

    private var words: String { query.trimmingCharacters(in: .whitespaces) }

    var body: some View {
        NavigationStack {
            List {
                Group {
                    if words.count < 2 {
                        Section("Your Messages") {
                            ForEach(model.prompts, id: \.id) { p in
                                Button {
                                    dismiss()
                                    model.goTo = p.id
                                } label: {
                                    Text(p.text).lineLimit(2).font(.subheadline)
                                }
                                .buttonStyle(.plain)
                            }
                        }
                    } else {
                        if let failure { Notice(text: failure) }
                        ForEach(hits ?? []) { h in
                            Button { open = h } label: { HitRow(hit: h, query: words) }.buttonStyle(.plain)
                        }
                    }
                }
                .listRowBackground(Color.row)
            }
            .screenBackground()
            .listStyle(.insetGrouped)
            .overlay {
                if words.count < 2 { if model.prompts.isEmpty { ContentUnavailableView("Find in This Conversation", systemImage: "magnifyingglass") } }
                else if hits == nil, failure == nil { ProgressView() }
                else if hits?.isEmpty == true { ContentUnavailableView.search(text: words) }
            }
            .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always), prompt: "Find in \(model.info.name)")
            .navigationTitle("Find")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close", systemImage: "xmark") { dismiss() } } }
            .navigationDestination(item: $open) { h in PastView(model: model, hit: h, query: words) }
            .task(id: words) {
                hits = nil
                failure = nil
                guard words.count > 1 else { return }
                try? await Task.sleep(for: .milliseconds(250))
                guard !Task.isCancelled else { return }
                do { hits = try await model.find(words) } catch { if !Task.isCancelled { failure = error.localizedDescription } }
            }
        }
    }
}

/// A conversation around something found in it, however long ago.
struct PastView: View {
    let model: ConversationModel
    let hit: Hit
    let query: String
    @State private var rows: [Row]?
    @State private var lit: String?
    @State private var failure: String?

    var body: some View {
        ScrollViewReader { to in
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    ForEach(rows ?? []) { r in
                        RowView(row: r).equatable()
                            .background { if r.id == lit { RoundedRectangle(cornerRadius: 14).fill(Color.accentColor.opacity(0.18)).padding(-8) } }
                    }
                }
                .padding(16)
            }
            .background { Backdrop() }
            .environment(\.assets, model.assets)
            .environment(model)
            .overlay {
                if let failure { Failed(title: "Couldn't Open It", text: failure) { Task { await load(to) } } } else if rows == nil { Skeleton(shape: .talk, rows: 6) }
            }
            .task { if rows == nil { await load(to) } }
        }
        .navigationTitle(hit.date?.formatted(date: .abbreviated, time: .shortened) ?? model.info.name)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.hidden, for: .tabBar)
    }

    private func load(_ to: ScrollViewProxy) async {
        failure = nil
        do {
            let l = try await model.around(hit)
            rows = l
            guard let i = Self.place(hit, query, l) else { return }
            lit = i
            try? await Task.sleep(for: .milliseconds(80))
            to.scrollTo(i, anchor: UnitPoint(x: 0, y: 0.2))
        } catch { failure = error.localizedDescription }
    }

    /// The row a hit is in: the one with its words, else with the query's.
    nonisolated static func place(_ h: Hit, _ q: String, _ rows: [Row]) -> String? {
        func flat(_ s: String) -> String { s.split(whereSeparator: \.isWhitespace).joined(separator: " ").lowercased() }
        let near = String(flat(h.snippet.trimmingCharacters(in: ["…"])).prefix(60)), words = flat(q).split(separator: " ")
        func text(_ r: Row) -> String {
            switch r.kind {
            case .you(let t, _, _), .say(_, let t), .note(_, let t, _), .error(let t): flat(t)
            case .steps(let l): flat(l.map { $0.call.what + " " + ($0.output?.text ?? "") }.joined(separator: " "))
            case .agent(let s): flat(s.call.what + " " + s.call.input["Prompt"].string)
            case .plan(let l): flat(l.map(\.label).joined(separator: " "))
            }
        }
        let all = rows.map { ($0.id, text($0)) }
        return (all.first { !near.isEmpty && $0.1.contains(near) } ?? all.first { t in !words.isEmpty && words.allSatisfy { t.1.contains($0) } })?.0
    }
}
