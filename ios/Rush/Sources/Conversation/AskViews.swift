import SwiftUI

/// What an agent asks of you, on the page itself under an orange dot: what
/// it asks is the biggest thing there, and nothing is boxed in.
private struct AskPanel<Content: View>: View {
    let title: String
    let symbol: String
    @ViewBuilder var content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    Circle().frame(width: 7, height: 7)
                    Text("Waiting for you")
                }
                .font(.footnote.weight(.semibold))
                .foregroundStyle(Rush.attention)
                Text(title).font(.title3.weight(.semibold))
            }
            .accessibilityElement(children: .combine)
            content
        }
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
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
        AskPanel(title: Self.title(call), symbol: "hand.raised.fill") {
            if !ask["Reason"].string.isEmpty {
                Text(ask["Reason"].string).font(.subheadline).foregroundStyle(.secondary)
            }
            CallBody(call: call, wrap: true)
            HStack(spacing: 10) {
                Button { act { await model.deny(ask) } } label: {
                    Text("Don't Allow").frame(maxWidth: .infinity)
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
            .buttonBorderShape(.capsule)
            .disabled(busy)
        }
    }

    static func title(_ c: Call) -> String {
        switch c.kind {
        case .shell: "May it run this command?"
        case .edit, .write: "May it change this file?"
        case .delete: "May it delete this file?"
        case .move: "May it move this file?"
        case .read, .note: "May it read this file?"
        case .fetch, .web: "May it look this up on the web?"
        default: "May it use \(Words.tool(c.name))?"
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
            .buttonBorderShape(.capsule)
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

/// The decisions a turn ended with: the agent's picks to start with, sent
/// as your next message.
struct DecisionsCard: View {
    let decisions: JSON
    @Bindable var model: ConversationModel
    @Binding var failure: String?
    @State private var busy = false

    var body: some View {
        let asks = decisions["Asks"].array
        AskPanel(title: asks.count == 1 ? "Your Decision" : "\(asks.count) Decisions", symbol: "signpost.right.and.left.fill") {
            DecisionForm(asks: asks, state: $model.deciding)
            HStack(spacing: 10) {
                Button("Not Now") {
                    busy = true
                    Task {
                        failure = await model.dismissDecisions(decisions)
                        busy = false
                    }
                }
                .buttonStyle(.bordered)
                Button { model.decide(decisions) } label: {
                    Text(send(asks)).lineLimit(1).frame(maxWidth: .infinity).foregroundStyle(Rush.onAccent)
                }
                .buttonStyle(.borderedProminent)
                .disabled(model.deciding.empty)
            }
            .controlSize(.large)
            .buttonBorderShape(.capsule)
            .disabled(busy)
        }
        .onAppear {
            let id = decisions["ID"].string
            if model.deciding.id != id { model.deciding = Deciding(id: id, asks: asks) }
        }
    }

    /// What the button would send, when it's short enough to say.
    private func send(_ asks: [JSON]) -> String {
        let said = Answers.read(Answers.text(asks, model.deciding), asks).said.map(\.text).joined(separator: ", ")
        return said.isEmpty || said.count > 30 || said.contains("\n") ? asks.count == 1 ? "Send Answer" : "Send Answers" : said.firstUp
    }
}

/// Options to choose from, each checked when picked; the agent's own pick is
/// marked "suggested".
struct ChoiceRows: View {
    let options: [JSON]
    let selected: Set<String>
    let pick: (String) -> Void

    var body: some View {
        VStack(spacing: 8) {
            ForEach(Array(options.enumerated()), id: \.offset) { _, o in
                let label = o["Label"].string
                let on = selected.contains(label)
                VStack(alignment: .leading, spacing: 0) {
                    Button { pick(label) } label: {
                        HStack(spacing: 12) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(label.firstUp).font(.body.weight(.medium))
                                if let d = o["Description"].string.nonEmpty { Text(d.firstUp).font(.footnote).foregroundStyle(.secondary) }
                                if o["Picked"].bool { Text("Its pick").font(.caption.weight(.medium)).foregroundStyle(.secondary).padding(.top, 2) }
                            }
                            .multilineTextAlignment(.leading)
                            Spacer(minLength: 0)
                            Image(systemName: on ? "checkmark.circle.fill" : "circle").font(.title3).foregroundStyle(on ? AnyShapeStyle(.primary) : AnyShapeStyle(.tertiary))
                        }
                        .padding(.horizontal, 16)
                        .padding(.vertical, 12)
                        .frame(minHeight: 48)
                        .contentShape(.rect)
                    }
                    .buttonStyle(.plain)
                    .sensoryFeedback(.selection, trigger: on)
                    .accessibilityAddTraits(on ? .isSelected : [])
                    if on, let p = o["Preview"].string.nonEmpty {
                        Divider().padding(.leading, 16)
                        ScrollView(.horizontal, showsIndicators: false) {
                            Text(p).font(.system(.caption, design: .monospaced)).fixedSize().padding(.horizontal, 16).padding(.vertical, 12)
                        }
                    }
                }
                .background(Color.codeBackground, in: .rect(cornerRadius: 16, style: .continuous))
                .overlay { if on { RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(.primary, lineWidth: 1.5) } }
            }
        }
    }
}
