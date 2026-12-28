import SwiftUI

/// What an agent asks of you, on a card under the label: what it asks is the
/// biggest thing there.
private struct AskPanel<Content: View>: View {
    let label: String
    var title: String = ""
    let symbol: String
    var note: Text?
    @ViewBuilder var content: Content

    var body: some View {
        NeedCard(words: label, symbol: symbol, note: note) {
            VStack(alignment: .leading, spacing: 14) {
                if !title.isEmpty { Text(title).font(.title3.bold()) }
                // Nested forms use .secondary, which halves the foreground
                // alpha. Keep those hints near full strength over glass.
                content.foregroundStyle(Rush.text.opacity(1.8))
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.top, 6)
    }
}

/// No and yes, yes the wider; one over the other when the text is large.
struct Choice<No: View, Yes: View>: View {
    @ViewBuilder let no: No
    @ViewBuilder let yes: Yes
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        if size.isAccessibilitySize {
            VStack(spacing: 10) { yes; no }
        } else {
            Shares { no; yes }
        }
    }

    /// Two to five of the width, and the rest.
    private struct Shares: Layout {
        private var gap: CGFloat { 10 }
        func sizeThatFits(proposal p: ProposedViewSize, subviews s: Subviews, cache: inout ()) -> CGSize {
            let w = p.width ?? 320
            return CGSize(width: w, height: zip(s, widths(w)).map { $0.sizeThatFits(.init(width: $1, height: nil)).height }.max() ?? 0)
        }
        func placeSubviews(in b: CGRect, proposal: ProposedViewSize, subviews s: Subviews, cache: inout ()) {
            var x = b.minX
            for (v, w) in zip(s, widths(b.width)) {
                v.place(at: CGPoint(x: x, y: b.minY), proposal: .init(width: w, height: b.height))
                x += w + gap
            }
        }
        private func widths(_ w: CGFloat) -> [CGFloat] {
            let no = ((w - gap) * 0.38).rounded()
            return [no, w - gap - no]
        }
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
        let at = model.approvals.firstIndex(of: ask), n = model.approvals.count
        let why = ask["Reason"].string.nonEmpty ?? call.input["Description"].string.nonEmpty
        AskPanel(label: "Needs your OK", title: why?.firstUp ?? Self.title(call), symbol: "hand.raised.fill",
                 note: n > 1 ? at.map { Text("\($0 + 1) of \(n)") } : nil) {
            // Where it would happen, beside what: a glance is all this gets.
            Text("\(Words.tool(call.name)) on \(model.info.machine), in \(Words.home(model.info.cwd))")
                .font(.subheadline).foregroundStyle(NeedLabel.detail).padding(.top, -10)
            CallBody(call: call, wrap: true)
            HStack(spacing: 10) {
                Choice {
                    Button("Deny") { act { await model.deny(ask) } }.buttonStyle(NeedButton())
                } yes: {
                    Button("Allow Once") { act { await model.allow(ask) } }.buttonStyle(NeedButton(prominent: true))
                }
                Menu {
                    Button("Always Allow \(call.name) in This Session", systemImage: "checkmark.seal") {
                        act { await model.allow(ask, always: true) }
                    }
                } label: {
                    Image(systemName: "ellipsis").frame(width: 44, height: 44).background(Rush.raised, in: .circle).contentShape(.circle)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("More choices")
            }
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
        AskPanel(label: "Has a question", title: ask["Title"].string, symbol: "questionmark.bubble.fill") {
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
            } label: { Text("Answer") }
            .buttonStyle(NeedButton(prominent: true))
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
        AskPanel(label: asks.count == 1 ? "Your decision" : "\(asks.count) decisions", symbol: "signpost.right.and.left.fill") {
            DecisionForm(asks: asks, state: $model.deciding)
            Choice {
                Button("Not Now") {
                    busy = true
                    Task {
                        failure = await model.dismissDecisions(decisions)
                        busy = false
                    }
                }
                .buttonStyle(NeedButton())
            } yes: {
                Button(send(asks)) { model.decide(decisions) }
                    .buttonStyle(NeedButton(prominent: true))
                    .disabled(model.deciding.empty)
            }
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
                            Image(systemName: on ? "checkmark.circle.fill" : "circle").font(.title3).foregroundStyle(on ? AnyShapeStyle(Rush.accent) : AnyShapeStyle(.tertiary))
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
                .background(on ? Rush.accent.opacity(0.14) : Rush.raised, in: .rect(cornerRadius: 14, style: .continuous))
                .overlay { if on { RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(Rush.accent, lineWidth: 1.5) } }
            }
        }
    }
}
