import SwiftUI

/// What an agent asks of you, on a neutral panel with an attention-yellow
/// heading: what's being asked is the content, the choices are plain.
private struct AskPanel<Content: View>: View {
    let title: String
    let symbol: String
    @ViewBuilder var content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Label {
                Text(title).foregroundStyle(.primary)
            } icon: {
                Image(systemName: symbol).foregroundStyle(Rush.attention)
            }
            .font(.system(size: 18, weight: .semibold))
            content
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.codeBackground, in: .rect(cornerRadius: 20, style: .continuous))
    }
}

/// An agent asking to run something: allow once, or deny; always (for
/// this tool, in this session) is a step further away.
struct ApprovalCard: View {
    let ask: JSON
    let model: ConversationModel
    @Binding var failure: String?
    @State private var busy = false

    var body: some View {
        let call = Call(raw: ask["Call"])
        AskPanel(title: "Allow \(call.name)?", symbol: "hand.raised.fill") {
            if !ask["Reason"].string.isEmpty {
                Text(ask["Reason"].string).font(.subheadline).foregroundStyle(.secondary)
            }
            CallBody(call: call, wrap: true)
            HStack(spacing: 10) {
                Button { act { await model.deny(ask) } } label: {
                    Text("Deny").frame(maxWidth: .infinity)
                }
                .buttonStyle(.bordered)
                Button { act { await model.allow(ask) } } label: {
                    Text("Allow Once").frame(maxWidth: .infinity).foregroundStyle(Rush.onAccent)
                }
                .buttonStyle(.borderedProminent)
                Menu {
                    Button("Always Allow \(call.name) in This Session", systemImage: "checkmark.seal") {
                        act { await model.allow(ask, always: true) }
                    }
                } label: {
                    Image(systemName: "ellipsis").frame(height: 22)
                }
                .buttonStyle(.bordered)
                .accessibilityLabel("More choices")
            }
            .controlSize(.large)
            .disabled(busy)
        }
    }

    private func act(_ f: @escaping () async -> String?) {
        busy = true
        Task {
            failure = await f()
            busy = false
        }
    }
}

/// An agent's question: each one's options as rows to check.
struct QuestionCard: View {
    let ask: JSON
    let model: ConversationModel
    @Binding var failure: String?
    @State private var picks: [String: String] = [:]
    @State private var busy = false

    var body: some View {
        AskPanel(title: ask["Title"].string.nonEmpty ?? "Question", symbol: "questionmark.bubble.fill") {
            ForEach(Array(ask["Asks"].array.enumerated()), id: \.offset) { _, q in
                VStack(alignment: .leading, spacing: 8) {
                    Text(q["Text"].string).font(.body)
                    ChoiceRows(options: q["Options"].array, selected: selected(q)) { pick(q, $0) }
                }
            }
            Button {
                busy = true
                Task {
                    failure = await model.answer(ask, picks)
                    busy = false
                }
            } label: {
                Text("Answer").frame(maxWidth: .infinity).foregroundStyle(Rush.onAccent)
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.large)
            .disabled(busy || picks.isEmpty)
        }
    }

    private func selected(_ q: JSON) -> Set<String> {
        Set((picks[q["Text"].string] ?? "").components(separatedBy: ", ").filter { !$0.isEmpty })
    }

    private func pick(_ q: JSON, _ label: String) {
        let k = q["Text"].string
        if q["Multi"].bool {
            var s = selected(q)
            if s.contains(label) { s.remove(label) } else { s.insert(label) }
            let ordered = q["Options"].array.map(\.["Label"].string).filter(s.contains)
            picks[k] = ordered.isEmpty ? nil : ordered.joined(separator: ", ")
        } else {
            picks[k] = label
        }
    }
}

/// The decisions block a turn ended with: the agent's picks to start with,
/// sent as your next message.
struct DecisionsCard: View {
    let decisions: JSON
    let model: ConversationModel
    @Binding var failure: String?
    @State private var picks: [Int: String] = [:]
    @State private var own: [Int: String] = [:]
    @State private var busy = false

    /// What's at stake, without the numbered title it can end with: that's
    /// the heading above it.
    private static func text(_ q: JSON) -> String {
        var l = q["Text"].string.trimmingCharacters(in: .whitespacesAndNewlines).components(separatedBy: "\n")
        let h = q["Header"].string
        if !h.isEmpty, let e = l.last, e == h || e.hasSuffix(". " + h) { l.removeLast() }
        return l.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
    }

    var body: some View {
        AskPanel(title: "Decide", symbol: "signpost.right.and.left.fill") {
            ForEach(Array(decisions["Asks"].array.enumerated()), id: \.offset) { n, q in
                VStack(alignment: .leading, spacing: 8) {
                    if !q["Header"].string.isEmpty {
                        Text(q["Header"].string).font(.headline)
                    }
                    if let t = Self.text(q).nonEmpty { Text(t).font(.subheadline).foregroundStyle(.secondary) }
                    ChoiceRows(options: q["Options"].array, selected: picks[n].map { [$0] } ?? []) { picks[n] = $0; own[n] = nil }
                    TextField("Or in your own words", text: Binding(get: { own[n] ?? "" }, set: { own[n] = $0; if !$0.isEmpty { picks[n] = nil } }), axis: .vertical)
                        .font(.subheadline)
                        .padding(10)
                        .background(Color(uiColor: .tertiarySystemBackground), in: .rect(cornerRadius: 10, style: .continuous))
                }
            }
            HStack(spacing: 10) {
                Button("Dismiss") { Task { failure = await model.dismissDecisions(decisions) } }
                    .buttonStyle(.bordered)
                Button {
                    busy = true
                    Task {
                        failure = await model.decide(decisions, picks: picks, own: own)
                        busy = false
                    }
                } label: {
                    Text("Send Answers").frame(maxWidth: .infinity).foregroundStyle(Rush.onAccent)
                }
                .buttonStyle(.borderedProminent)
                .disabled(picks.isEmpty && own.values.allSatisfy { $0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty })
            }
            .controlSize(.large)
            .disabled(busy)
        }
        .onAppear {
            for (n, q) in decisions["Asks"].array.enumerated() {
                if let p = q["Options"].array.first(where: { $0["Picked"].bool }) { picks[n] = p["Label"].string }
            }
        }
    }
}

/// Options as rows, each checked when picked; the agent's own pick is
/// marked "suggested".
struct ChoiceRows: View {
    let options: [JSON]
    let selected: Set<String>
    let pick: (String) -> Void

    var body: some View {
        VStack(spacing: 0) {
            ForEach(Array(options.enumerated()), id: \.offset) { n, o in
                let label = o["Label"].string
                let on = selected.contains(label)
                if n > 0 { Divider().padding(.leading, 40) }
                Button {
                    pick(label)
                } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 12) {
                        Image(systemName: on ? "checkmark.circle.fill" : "circle")
                            .foregroundStyle(on ? Color.accentColor : Color.secondary)
                            .font(.body)
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 6) {
                                Text(label).foregroundStyle(.primary)
                                if o["Picked"].bool {
                                    Text("Suggested").font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
                                }
                            }
                            if !o["Description"].string.isEmpty {
                                Text(o["Description"].string).font(.footnote).foregroundStyle(.secondary)
                            }
                        }
                        Spacer(minLength: 0)
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 10)
                    .frame(minHeight: 44)
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .sensoryFeedback(.selection, trigger: on)
            }
        }
        .background(Color(uiColor: .tertiarySystemBackground), in: .rect(cornerRadius: 12, style: .continuous))
    }
}
