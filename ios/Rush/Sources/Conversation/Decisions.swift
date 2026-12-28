import SwiftUI

/// One answer of yours to a decision: the option you took, or your words.
struct Answer: Hashable, Sendable {
    let ref: String
    let topic: String
    var label: String?
    var words: String?

    var text: String { label ?? words ?? "" }
}

/// The decisions an answer ended with, and how they stand now.
struct Decided: Hashable, Sendable {
    /// The id of the item that asked.
    let id: String
    let asks: [JSON]
    let before: String
    let after: String
    /// What you've answered, the last word on each, by its number.
    var answers: [String: Answer] = [:]
    /// Something of yours came after it.
    var replied = false
    /// No later message asks for others.
    var latest = true

    init?(id: String, _ d: JSON) {
        guard !d["Asks"].array.isEmpty else { return nil }
        self.id = id
        asks = d["Asks"].array
        before = d["Before"].string
        after = d["After"].string
    }

    var count: String { asks.count == 1 ? "1 decision" : "\(asks.count) decisions" }
}

/// A message of yours that answers decisions.
struct Reply: Hashable, Sendable {
    /// What it answers.
    var to: Decided
    let said: [Answer]
    /// Words of yours beside the answers.
    let rest: String
    /// It answers what was answered before.
    let changes: Bool
}

/// Your answers as the message that carries them, and read back from one.
/// The numbering is the block's: "1a. Topic: label", "2: your words"
/// (decision_answer in crates/rush-host/src/decisions.rs).
enum Answers {
    /// Above answers to the decisions asked last, given again.
    static let again = "Changing my answer:"
    /// Above answers to decisions from before those. No numbers: they'd be
    /// taken as answers to the latest.
    static let earlier = "Changing my answers to earlier decisions:"

    static func text(_ asks: [JSON], _ s: Deciding) -> String {
        chosen(asks, s).map { q, a, key in
            a.label.map { "\(a.ref)\(key). \(q["Header"].string): \($0)" } ?? "\(a.ref): \(a.text)"
        }.joined(separator: "\n\n")
    }

    /// Only what's different from how d stands.
    static func change(_ d: Decided, _ s: Deciding) -> String {
        let new = chosen(d.asks, s).filter { d.answers[$0.1.ref]?.text != $0.1.text }
        if new.isEmpty { return "" }
        if d.latest {
            let l = new.map { q, a, key in
                a.label.map { "\(a.ref)\(key). \(q["Header"].string): \($0)" } ?? "\(a.ref): \(a.text)"
            }
            return ([d.answers.isEmpty ? nil : again].compactMap { $0 } + l).joined(separator: "\n\n")
        }
        return ([earlier] + new.map { "- \($0.1.topic): \($0.1.text)" }).joined(separator: "\n\n")
    }

    private static func chosen(_ asks: [JSON], _ s: Deciding) -> [(JSON, Answer, String)] {
        asks.enumerated().compactMap { n, q in
            let ref = q["ID"].string, topic = q["Header"].string
            if let w = s.own[n]?.trimmingCharacters(in: .whitespacesAndNewlines), !w.isEmpty {
                return (q, Answer(ref: ref, topic: topic, words: w), "")
            }
            guard let p = s.picks[n], let o = q["Options"].array.first(where: { $0["Label"].string == p }) else { return nil }
            return (q, Answer(ref: ref, topic: topic, label: p), o["Key"].string)
        }
    }

    /// The answers to asks in a message, and what else it says.
    static func read(_ text: String, _ asks: [JSON]) -> (said: [Answer], rest: String) {
        var said: [Answer] = [], rest: [String] = []
        var own = false
        func ask(_ r: Substring) -> JSON? { asks.first { $0["ID"].string == r } }
        for l in text.components(separatedBy: "\n") {
            let t = l.trimmingCharacters(in: .whitespaces)
            // "1a 2b", with nothing said beside it.
            let tokens = t.split(whereSeparator: { " ,.".contains($0) }).compactMap { w -> Answer? in
                let ref = w.prefix { $0.isASCII && $0.isNumber }, key = w.dropFirst(ref.count).lowercased()
                guard let q = ask(ref), let o = option(q, key) else { return nil }
                return Answer(ref: String(ref), topic: q["Header"].string, label: o["Label"].string)
            }
            let ref = t.prefix { $0.isASCII && $0.isNumber }
            var after = t.dropFirst(ref.count)
            if !tokens.isEmpty, tokens.count == t.split(whereSeparator: { " ,.".contains($0) }).count {
                said += tokens
                own = false
            } else if let q = ask(ref), after.first == ":" {
                said.append(Answer(ref: String(ref), topic: q["Header"].string, words: after.dropFirst().trimmingCharacters(in: .whitespaces)))
                own = true
            } else if let q = ask(ref), let k = after.first, let o = option(q, k.lowercased()), after.dropFirst().first.map({ !$0.isLetter && !$0.isNumber }) ?? true {
                after = after.dropFirst()
                said.append(Answer(ref: String(ref), topic: q["Header"].string, label: o["Label"].string))
                own = false
            } else if own, let i = said.indices.last {
                // Words of your own go on over lines.
                said[i].words = (said[i].words ?? "") + "\n" + l
            } else {
                rest.append(l)
            }
        }
        for i in said.indices { said[i].words = said[i].words?.trimmingCharacters(in: .whitespacesAndNewlines) }
        return (said, rest.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines))
    }

    private static func option(_ q: JSON, _ key: String) -> JSON? {
        key.isEmpty ? nil : q["Options"].array.first { $0["Key"].string.lowercased() == key }
    }

    /// The decisions among items and your replies to them, by where they
    /// are. Decisions are what a turn ends with: with more of it after them,
    /// they're only words.
    static func find(_ items: [Item]) -> (asked: [Int: Decided], replies: [Int: Reply]) {
        var asked: [Int: Decided] = [:], replies: [Int: Reply] = [:]
        var order: [Int] = [], maybe: (Int, Decided)?
        func stands() {
            guard let (n, d) = maybe else { return }
            if let was = order.last { asked[was]?.latest = false }
            asked[n] = d
            order.append(n)
            maybe = nil
        }
        for (n, i) in items.enumerated() {
            switch i.kind {
            case .say(_, let d): maybe = d.map { (n, $0) }
            case .step: maybe = nil
            case .plan, .error: break
            case .note: stands()
            case .you(let t, _, _):
                stands()
                guard let last = order.last else { continue }
                asked[last]?.replied = true
                if t.hasPrefix(earlier) {
                    // One reply may be to several: it opens the first's.
                    var to: Int?, said: [Answer] = []
                    for l in t.dropFirst(earlier.count).components(separatedBy: "\n\n- ").dropFirst() {
                        guard let c = l.range(of: ": "),
                            let b = order.dropLast().last(where: { asked[$0]!.asks.contains { $0["Header"].string == l[..<c.lowerBound] } }),
                            let q = asked[b]!.asks.first(where: { $0["Header"].string == l[..<c.lowerBound] })
                        else { continue }
                        let v = String(l[c.upperBound...])
                        let known = q["Options"].array.contains { $0["Label"].string == v }
                        let a = Answer(ref: q["ID"].string, topic: q["Header"].string, label: known ? v : nil, words: known ? nil : v)
                        asked[b]!.answers[a.ref] = a
                        said.append(a)
                        to = to ?? b
                    }
                    if let to { replies[n] = Reply(to: asked[to]!, said: said, rest: "", changes: true) }
                    continue
                }
                var (said, rest) = read(t, asked[last]!.asks)
                if said.isEmpty { continue }
                let changes = rest.hasPrefix(again)
                if changes { rest = rest.dropFirst(again.count).trimmingCharacters(in: .whitespacesAndNewlines) }
                for a in said { asked[last]!.answers[a.ref] = a }
                replies[n] = Reply(to: asked[last]!, said: said, rest: rest, changes: changes)
            }
        }
        stands()
        // A reply opens them as they stand, not as they did.
        let now = Dictionary(uniqueKeysWithValues: asked.values.map { ($0.id, $0) })
        for (n, r) in replies { replies[n]!.to = now[r.to.id] ?? r.to }
        return (asked, replies)
    }

    /// What's being written, without decisions half there: they come whole
    /// once they're written.
    static func cut(_ live: String) -> String {
        guard live.contains("ecisions") else { return live }
        let l = live.components(separatedBy: "\n")
        guard let n = l.lastIndex(where: { $0.trimmingCharacters(in: CharacterSet(charactersIn: " *#:_\r")).lowercased() == "decisions" }) else { return live }
        return l[..<n].joined(separator: "\n")
    }
}

/// What you're picking, kept with the conversation: scrolling away from it,
/// or typing, loses none of it.
struct Deciding: Hashable {
    var id = ""
    var picks: [Int: String] = [:]
    var own: [Int: String] = [:]
    /// You've picked or written something: it's not only what's suggested.
    var touched = false
    /// What you type goes with your answers. nil until you say.
    var along: Bool?

    /// Starts from what the agent suggests.
    init(id: String = "", asks: [JSON] = []) {
        self.id = id
        for (n, q) in asks.enumerated() {
            if let p = q["Options"].array.first(where: { $0["Picked"].bool }) { picks[n] = p["Label"].string }
        }
    }

    /// Starts from what you answered.
    init(_ d: Decided) {
        self.init(id: d.id, asks: d.answers.isEmpty ? d.asks : [])
        for (n, q) in d.asks.enumerated() {
            guard let a = d.answers[q["ID"].string] else { continue }
            if let l = a.label { picks[n] = l } else { own[n] = a.words }
        }
    }

    var empty: Bool { picks.isEmpty && own.values.allSatisfy { $0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty } }
}

/// Decisions to make: each one's topic, what's at stake, its options with
/// what they'd look like, and room for words of your own.
struct DecisionForm: View {
    let asks: [JSON]
    @Binding var state: Deciding

    /// What's at stake, without the numbered title it can end with: that's
    /// the heading above it.
    private static func text(_ q: JSON) -> String {
        var l = q["Text"].string.trimmingCharacters(in: .whitespacesAndNewlines).components(separatedBy: "\n")
        let h = q["Header"].string
        if !h.isEmpty, let e = l.last, e == h || e.hasSuffix(". " + h) { l.removeLast() }
        return l.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 28) {
            ForEach(Array(asks.enumerated()), id: \.offset) { n, q in
                VStack(alignment: .leading, spacing: 10) {
                    if !q["Header"].string.isEmpty { Text(q["Header"].string).font(.headline) }
                    if let t = Self.text(q).nonEmpty { Text(t).font(.subheadline).foregroundStyle(.secondary) }
                    ChoiceRows(options: q["Options"].array, selected: state.picks[n].map { [$0] } ?? []) {
                        state.picks[n] = $0
                        state.own[n] = nil
                        state.touched = true
                    }
                    TextField("Or in your own words", text: Binding(
                        get: { state.own[n] ?? "" },
                        set: { new in
                            guard new != state.own[n] ?? "" else { return }
                            state.own[n] = new
                            if !new.isEmpty { state.picks[n] = nil }
                            state.touched = true
                        }), axis: .vertical)
                        .font(.subheadline)
                        .padding(.horizontal, 16)
                        .padding(.vertical, 13)
                        .background(Color.codeBackground, in: .rect(cornerRadius: 14, style: .continuous))
                }
            }
        }
    }
}

/// Where decisions were asked, once they aren't waiting on the card: how
/// they stand, and the way back to them.
struct DecidedRow: View {
    let block: Decided
    @Environment(ConversationModel.self) private var model: ConversationModel?
    @State private var open = false

    /// Their card is up, below: that says it all.
    private var onCard: Bool { block.latest && !block.replied && model?.decisions != nil }
    private var done: Bool { !block.answers.isEmpty }

    var body: some View {
        if !onCard {
            Button { open = true } label: {
                HStack(spacing: 6) {
                    Image(systemName: done ? "checkmark" : "circle").font(.caption2.weight(.semibold))
                    Text(done ? "\(block.count), answered" : "\(block.count), not answered")
                    Text(done ? "Review" : "Answer").fontWeight(.semibold).foregroundStyle(.primary).padding(.leading, 4)
                    Spacer(minLength: 0)
                }
                .font(.footnote)
                .foregroundStyle(.secondary)
                .frame(minHeight: 44)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .padding(.vertical, -10)
            .sheet(isPresented: $open) { DecidedSheet(block: block) }
        }
    }
}

/// Your answers as you gave them: each decision's topic and what you chose.
/// A tap opens them, to review or change.
struct ReplyBubble: View {
    let reply: Reply
    var images = 0
    var pics: [Pic] = []
    @State private var open = false

    var body: some View {
        VStack(alignment: .trailing, spacing: 6) {
            if !reply.rest.isEmpty || images > 0 { YouBubble(text: reply.rest, images: images, pics: pics) }
            HStack {
                Spacer(minLength: 44)
                Button { open = true } label: {
                    VStack(alignment: .leading, spacing: 12) {
                        if reply.changes {
                            Label("Changed", systemImage: "arrow.uturn.backward").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                        }
                        ForEach(Array(reply.said.enumerated()), id: \.offset) { _, a in
                            HStack(alignment: .firstTextBaseline, spacing: 10) {
                                Image(systemName: a.label == nil ? "text.bubble" : "checkmark").font(.footnote.weight(.semibold)).foregroundStyle(.secondary)
                                VStack(alignment: .leading, spacing: 2) {
                                    if !a.topic.isEmpty { Text(a.topic).font(.footnote).foregroundStyle(.secondary) }
                                    Text(a.text.firstUp).fontWeight(.medium).lineLimit(6)
                                }
                                .multilineTextAlignment(.leading)
                            }
                            .accessibilityElement(children: .combine)
                        }
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 12)
                    .pane(.rect(cornerRadius: 20, style: .continuous), fill: Rush.you)
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityHint("Review or change your answers")
            }
        }
        .sheet(isPresented: $open) { DecidedSheet(block: reply.to) }
    }
}

/// Decisions asked before, whole: every option with your answers marked,
/// to look over, answer after all, or answer otherwise.
struct DecidedSheet: View {
    let block: Decided
    @Environment(ConversationModel.self) private var model: ConversationModel?
    @Environment(\.dismiss) private var dismiss
    @State private var state = Deciding()

    private var message: String { Answers.change(block, state) }

    var body: some View {
        NavigationStack {
            ScrollView {
                DecisionForm(asks: block.asks, state: $state).padding(20)
            }
            .scrollDismissesKeyboard(.interactively)
            .background { Backdrop() }
            .navigationTitle(block.answers.isEmpty ? "Decisions" : "Your Answers")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close", systemImage: "xmark") { dismiss() } } }
            .safeAreaBar(edge: .bottom) {
                if let model {
                    VStack(spacing: 8) {
                        Button {
                            model.send(message, pictures: [], steer: false)
                            dismiss()
                        } label: {
                            Text(block.answers.isEmpty ? "Send Answers" : "Send Changes").frame(maxWidth: .infinity).foregroundStyle(Rush.onAccent)
                        }
                        .buttonStyle(.glassProminent)
                        .tint(Rush.accent)
                        .controlSize(.large)
                        .disabled(message.isEmpty)
                        Text(block.answers.isEmpty ? "Sent as a message." : "Pick something else to change an answer. It's sent as a new message; work already done isn't undone by it.")
                            .font(.caption).foregroundStyle(.secondary).multilineTextAlignment(.center)
                    }
                    .padding(.horizontal, 20)
                    .padding(.bottom, 8)
                }
            }
        }
        .onAppear { if state.id != block.id { state = Deciding(block) } }
    }
}

/// Above the message box while decisions wait and you're writing: what the
/// send button will do with them, and the choice.
struct ReplyingBar: View {
    @Bindable var model: ConversationModel
    let decisions: JSON

    private var asks: [JSON] { decisions["Asks"].array }

    var body: some View {
        let along = model.answersAlong
        VStack(alignment: .leading, spacing: 10) {
            Label(asks.count == 1 ? "Replying to the decision above" : "Replying to the \(asks.count) decisions above", systemImage: "arrowshape.turn.up.left.fill")
                .font(.footnote.weight(.semibold))
            if !model.deciding.empty {
                Picker("Send", selection: Binding(get: { along }, set: { model.deciding.along = $0 })) {
                    Text("Just My Message").tag(false)
                    Text("With My Answers").tag(true)
                }
                .pickerStyle(.segmented)
                .labelsHidden()
            }
            Text(along ? "Sends your message and: \(picked)." : "Only your message is sent, not the choices above. You can still answer them afterwards.")
                .font(.footnote).foregroundStyle(.primary.opacity(0.75)).lineLimit(3)
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .glassEffect(.regular, in: .rect(cornerRadius: 20, style: .continuous))
        .transition(.move(edge: .bottom).combined(with: .opacity))
    }

    private var picked: String {
        Answers.read(Answers.text(asks, model.deciding), asks).said.map { $0.topic.isEmpty ? $0.text : "\($0.topic), \($0.text)" }.joined(separator: "; ")
    }
}
