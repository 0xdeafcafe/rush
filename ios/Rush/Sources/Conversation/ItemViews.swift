import SwiftUI

/// One row of the conversation. Equatable, so a new message doesn't draw
/// the old ones again.
struct RowView: View, Equatable {
    let row: Row

    nonisolated static func == (a: RowView, b: RowView) -> Bool { a.row == b.row }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            if let m = row.mark { MarkRow(mark: m) }
            said
        }
    }

    @ViewBuilder
    private var said: some View {
        switch row.kind {
        case .you(_, let images, let pics) where row.reply != nil:
            ReplyBubble(reply: row.reply!, images: images, pics: pics)
        case .you(let text, let images, let pics):
            YouBubble(text: text, images: images, pics: pics).padding(.top, 10)
        case .note(let from, let text, let failed):
            NoteRow(from: from, text: text, failed: failed)
        case .say(let blocks, let text):
            VStack(alignment: .leading, spacing: 10) {
                if !blocks.isEmpty {
                    MarkdownView(blocks: blocks)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .contentShape(.rect)
                        .contextMenu {
                            Button("Copy", systemImage: "doc.on.doc") { UIPasteboard.general.string = text }
                            ShareLink(item: text)
                        }
                }
                if let d = row.block {
                    DecidedRow(block: d)
                    if !d.after.isEmpty { MarkdownView(blocks: MDBlock.parse(d.after)).frame(maxWidth: .infinity, alignment: .leading) }
                }
                let files = FileChips.named(text)
                if !files.isEmpty { FileChips(paths: files) }
            }
        case .steps(let steps):
            StepsRow(steps: steps)
        case .agent(let step):
            AgentRow(step: step)
        case .plan(let todos):
            PlanRow(todos: todos)
        case .error(let e):
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Image(systemName: "exclamationmark.octagon.fill").foregroundStyle(Rush.failed)
                Text(e).frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled)
            }
            .font(.subheadline)
            .padding(14)
            .pane(.rect(cornerRadius: 16, style: .continuous), fill: Rush.failed.opacity(0.13))
        }
    }
}

/// Between messages said long apart: when what follows was said.
private struct MarkRow: View {
    let mark: Row.Mark

    var body: some View {
        HStack(spacing: 10) {
            line
            switch mark {
            case .time(let d): Text(Self.words(d))
            case .missing: Text("Loading what's between…")
            }
            line
        }
        .font(.caption.weight(.medium))
        .foregroundStyle(.secondary)
        .frame(maxWidth: .infinity)
        .padding(.top, 4)
        .accessibilityElement(children: .combine)
    }

    private var line: some View { Rectangle().fill(.quaternary).frame(height: 1) }

    static func words(_ d: Date) -> String {
        let c = Calendar.current, t = d.formatted(date: .omitted, time: .shortened)
        if c.isDateInToday(d) { return "Today, \(t)" }
        if c.isDateInYesterday(d) { return "Yesterday, \(t)" }
        if let n = c.dateComponents([.day], from: d, to: .now).day, n < 7 { return "\(d.formatted(.dateTime.weekday(.wide))), \(t)" }
        return "\(d.formatted(.dateTime.day().month(.wide))), \(t)"
    }
}

struct YouBubble: View {
    let text: String
    var images = 0
    var pics: [Pic] = []
    @State private var all = false

    /// Without the "[Image #1]" that stands for a picture: those are
    /// counted below.
    private var words: String {
        images == 0 ? text : text.replacing(/\[Image #\d+\] ?/, with: "").trimmingCharacters(in: .whitespacesAndNewlines)
    }

    var body: some View {
        HStack {
            Spacer(minLength: 44)
            VStack(alignment: .trailing, spacing: 6) {
                if !words.isEmpty { Text(words).lineLimit(all ? nil : 12) }
                if !pics.isEmpty {
                    PictureStrip(pics: pics)
                } else if images > 0 {
                    Label("\(images) image\(images == 1 ? "" : "s")", systemImage: "photo").font(.footnote).foregroundStyle(.secondary)
                }
                if long && !all {
                    Button("Show all") { all = true }.font(.footnote.weight(.medium)).buttonStyle(.borderless)
                }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 11)
            .pane(.rect(cornerRadius: 20, style: .continuous), fill: Rush.you)
            .contextMenu { Button("Copy", systemImage: "doc.on.doc") { UIPasteboard.general.string = text } }
        }
    }

    private var long: Bool { text.count > 480 || text.count { $0 == "\n" } > 11 }
}

/// What another agent handed this one, in a line; all of it in a sheet.
struct NoteRow: View {
    let from: String
    let text: String
    var failed = false
    @State private var open = false

    var body: some View {
        Button { open = true } label: {
            HStack(spacing: 8) {
                Image(systemName: failed ? "exclamationmark.triangle" : "arrow.turn.down.right")
                    .font(.footnote)
                    .foregroundStyle(failed ? AnyShapeStyle(Rush.failed) : AnyShapeStyle(.secondary))
                    .frame(width: 20)
                Text(from).fontWeight(.medium).lineLimit(1).layoutPriority(1)
                Text(first).foregroundStyle(.secondary).lineLimit(1)
                Spacer(minLength: 4)
                Image(systemName: "chevron.right").font(.caption.weight(.semibold)).foregroundStyle(.tertiary)
            }
            .font(.subheadline)
            .frame(minHeight: 44)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .sheet(isPresented: $open) {
            NavigationStack {
                ScrollView {
                    MarkdownView(blocks: MDBlock.parse(text)).padding(20).frame(maxWidth: .infinity, alignment: .leading)
                }
                .navigationTitle(from)
                .navigationBarTitleDisplayMode(.inline)
                .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close", systemImage: "xmark") { open = false } } }
            }
            .presentationDetents([.medium, .large])
        }
    }

    private var first: String {
        String(text.prefix { $0 != "\n" }.prefix(200)).replacing(/[*`#]+/, with: "")
    }
}

/// An agent this one put to work: what it's on or what came of it, its
/// whole conversation a tap away.
struct AgentRow: View {
    let step: Step
    @Environment(ConversationModel.self) private var model: ConversationModel?
    @State private var open: Wrapped?
    @State private var picked = false

    private var sub: JSON? { model?.subs[step.id] }

    /// One sent to the background has answered already, and is at work still.
    private var working: Bool {
        if let s = sub?["state"].string.nonEmpty { return SessionState(rawValue: s)?.atWork ?? (s == "running") }
        return step.running || model?.openTasks.contains { $0["CallID"].string == step.id } == true
    }

    private var asks: Bool { sub?["state"].string == "blocked" }

    var body: some View {
        Button(action: act) {
            HStack(alignment: .top, spacing: 10) {
                Group {
                    if working { ProgressView().controlSize(.small) } else {
                        Image(systemName: asks ? "exclamationmark.bubble.fill" : step.failed ? "xmark.circle.fill" : "checkmark.circle.fill")
                            .foregroundStyle(asks ? AnyShapeStyle(Rush.attention) : step.failed ? AnyShapeStyle(Rush.failed) : AnyShapeStyle(.secondary))
                    }
                }
                .frame(width: 20, height: 20)
                VStack(alignment: .leading, spacing: 3) {
                    Text(name).font(.subheadline.weight(.medium)).lineLimit(2).multilineTextAlignment(.leading)
                    Text(said).font(.footnote).foregroundStyle(asks ? AnyShapeStyle(Rush.attention) : AnyShapeStyle(.secondary)).lineLimit(2).multilineTextAlignment(.leading)
                }
                Spacer(minLength: 4)
                Image(systemName: "chevron.right").font(.caption.weight(.semibold)).foregroundStyle(.tertiary).frame(height: 20)
            }
            .padding(12)
            .pane(.rect(cornerRadius: 16, style: .continuous))
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .sheet(item: $open) { w in if let model { SubagentSheet(model: model, sub: w.v) } }
        .sheet(isPresented: $picked) { StepSheet(step: step) }
    }

    private var name: String { sub?["description"].string.nonEmpty ?? step.call.what }

    private var said: String {
        let who = [step.call.more, Words.model(sub?["model"].string ?? "")].filter { !$0.isEmpty }.joined(separator: " · ")
        let state = asks ? "Needs you" : working ? "Working" : step.failed ? "Failed" : "Finished"
        let now = sub?["activity"].string.split(separator: "\n").first.map(String.init)?.replacing(/[*`#]+/, with: "") ?? ""
        return [who, now.isEmpty ? state : asks || step.failed ? state + ": " + now : now].filter { !$0.isEmpty }.joined(separator: " · ")
    }

    private func act() {
        guard let sub, let model else { picked = true; return }
        if let h = sub["hosted"].string.nonEmpty { model.open(hosted: h, name: name) } else { open = Wrapped(v: sub) }
    }
}

/// A run of tool calls in one line: how many of what, or the one that's
/// running. Open, a line each; a call's own input and output is a sheet.
struct StepsRow: View {
    let steps: [Step]
    @State private var open = false
    @State private var most = 20
    @State private var picked: Step?
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                if steps.count == 1 { picked = steps[0] } else { open.toggle() }
            } label: {
                HStack(spacing: 6) {
                    mark
                    Text(words).lineLimit(1).truncationMode(words.hasPrefix("~/") ? .middle : .tail)
                    if failures > 0 { Text("\(failures) failed").foregroundStyle(Rush.failed) }
                    if running == nil { Counts(added: steps.reduce(0) { $0 + $1.call.added }, removed: steps.reduce(0) { $0 + $1.call.removed }) }
                    Image(systemName: "chevron.right")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.tertiary)
                        .rotationEffect(.degrees(open ? 90 : 0))
                }
                .font(.footnote)
                .foregroundStyle(.secondary)
                .padding(.horizontal, 12)
                .frame(minHeight: 32)
                .pane(.capsule)
                .frame(minHeight: 44)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            // As tall to a finger as ever, and a chip to the eye.
            .padding(.vertical, -6)
            if open {
                VStack(alignment: .leading, spacing: 0) {
                ForEach(steps.prefix(most)) { s in
                    Button { picked = s } label: { line(s) }.buttonStyle(.plain)
                }
                if steps.count > most {
                    Button("Show \(min(40, steps.count - most)) more") { most += 40 }
                        .font(.footnote)
                        .frame(minHeight: 44)
                        .padding(.leading, 28)
                        .buttonStyle(.borderless)
                }
                }
                .padding(.horizontal, 12)
                .pane(.rect(cornerRadius: 16, style: .continuous))
                .padding(.top, 10)
            }
            let pics = steps.flatMap { $0.output?.images ?? [] }
            if !pics.isEmpty { PictureStrip(pics: Array(pics.suffix(12))).padding(.vertical, 4) }
        }
        .sheet(item: $picked) { StepSheet(step: $0) }
    }

    private var running: Step? { steps.last { $0.running } }
    private var failures: Int { steps.count { $0.failed } }

    @ViewBuilder
    private var mark: some View {
        if running != nil {
            Image(systemName: "sparkle").font(.caption.weight(.bold)).foregroundStyle(Rush.accent)
                .symbolEffect(.pulse, isActive: !still)
        } else {
            Image(systemName: failures == steps.count ? "xmark" : steps.count == 1 ? steps[0].call.kind.symbol : "checkmark").font(.caption2.weight(.semibold))
        }
    }

    private var words: String {
        if let r = running { return r.call.what }
        if steps.count == 1 { return Self.one(steps[0].call) }
        var n: [String: Int] = [:], order: [String] = []
        for s in steps {
            let w = switch s.call.kind {
            case .shell: "command"
            case .read, .note: "read"
            case .edit, .write, .delete, .move: "edit"
            case .search, .glob: "search"
            case .fetch, .web: "web"
            case .agent: "agent"
            default: "other"
            }
            if n[w] == nil { order.append(w) }
            n[w, default: 0] += 1
        }
        return order.sorted { n[$0]! > n[$1]! }.prefix(3).map { w in
            let c = n[w]!, s = c == 1 ? "" : "s"
            return switch w {
            case "command": "ran \(c) command\(s)"
            case "read": "read \(c) file\(s)"
            case "edit": "made \(c) edit\(s)"
            case "search": "searched \(c == 1 ? "once" : "\(c) times")"
            case "web": "opened \(c) web page\(s)"
            case "agent": "started \(c) agent\(s)"
            default: "used \(c) other tool\(s)"
            }
        }.joined(separator: ", ").firstUp
    }

    /// One call as something done: "Edited checkout.test.ts". The whole path
    /// is a tap away.
    private static func one(_ c: Call) -> String {
        let file = c.input["Path"].string.split(separator: "/").last.map(String.init) ?? ""
        if file.isEmpty { return c.what }
        return switch c.kind {
        case .read, .note: "Read \(file)"
        case .edit: "Edited \(file)"
        case .write: "Wrote \(file)"
        case .delete: "Deleted \(file)"
        default: c.what
        }
    }

    private func line(_ s: Step) -> some View {
        HStack(spacing: 8) {
            Image(systemName: s.failed ? "xmark" : s.call.kind.symbol)
                .font(.caption)
                .foregroundStyle(s.failed ? AnyShapeStyle(Rush.failed) : AnyShapeStyle(.tertiary))
                .frame(width: 20)
            Text(s.call.what).font(.footnote).lineLimit(1).truncationMode(s.call.what.hasPrefix("~/") ? .middle : .tail)
            Spacer(minLength: 4)
            if s.running { ProgressView().controlSize(.mini) }
            if s.call.added + s.call.removed > 0 { Counts(added: s.call.added, removed: s.call.removed) }
            else { Text(s.call.more).font(.caption).foregroundStyle(.tertiary).lineLimit(1) }
        }
        .foregroundStyle(.secondary)
        .frame(minHeight: 44)
        .contentShape(.rect)
    }
}

/// One call: what went in and what came out.
struct StepSheet: View {
    let step: Step
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    // What came of an edit shows the same lines, numbered.
                    if step.output?.patches.isEmpty ?? true { CallBody(call: step.call) }
                    if let o = step.output { OutputView(output: o, language: step.call.kind == .read ? Highlight.language(step.call.input["Path"].string) : "") }
                    else if step.running { Label("Still running", systemImage: "hourglass").foregroundStyle(.secondary) }
                    else { Text("No output was kept.").foregroundStyle(.secondary) }
                }
                .padding(20)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .navigationTitle(step.call.title.nonEmpty ?? Words.tool(step.call.name))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close", systemImage: "xmark") { dismiss() } } }
        }
        .presentationDetents([.medium, .large])
    }
}

struct CallBody: View {
    let call: Call
    /// Wrap the command and show all of it: an approval hides nothing.
    var wrap = false

    var body: some View {
        let i = call.input
        VStack(alignment: .leading, spacing: 8) {
            switch call.kind {
            case .shell:
                if !i["Cwd"].string.isEmpty {
                    Text(Words.home(i["Cwd"].string) + (i["Background"].bool ? " · in the background" : ""))
                        .font(.footnote).foregroundStyle(.secondary)
                }
                if wrap { WrappedCode(text: i["Command"].string) } else { CodeBlock(text: i["Command"].string, lines: 30, language: "sh") }
            case .edit:
                ForEach(Array(i["Edits"].array.enumerated()), id: \.offset) { _, e in
                    let p = e["Path"].string.nonEmpty ?? i["Path"].string
                    path(p)
                    DiffView(Patch(path: p, lines: Patch.changed(e["Old"].string, e["New"].string)))
                }
                if i["Edits"].array.isEmpty { path(i["Path"].string) }
            case .write:
                path(i["Path"].string)
                if !i["Content"].string.isEmpty { CodeBlock(text: i["Content"].string, lines: 30, language: Highlight.language(i["Path"].string)) }
            case .read, .note, .delete:
                path(i["Path"].string)
            case .move:
                path(i["Path"].string)
                path(i["To"].string)
            case .fetch:
                if let u = URL(string: i["URL"].string) { Link(i["URL"].string, destination: u).font(.footnote) }
                if !i["Prompt"].string.isEmpty { Text(i["Prompt"].string).font(.footnote).foregroundStyle(.secondary) }
            case .web:
                Text(i["Query"].string)
            case .search, .glob:
                CodeBlock(text: i["Pattern"].string + (i["Path"].string.isEmpty ? "" : "\nin " + Words.home(i["Path"].string)))
            case .todo:
                Todos(todos: i["Todos"].array.map(Todo.init))
            case .agent:
                Text(i["Agent"].string.nonEmpty ?? call.name).font(.subheadline.bold())
                if !i["Prompt"].string.isEmpty { Text(i["Prompt"].string).font(.footnote).foregroundStyle(.secondary) }
            default:
                if !call.title.isEmpty { Text(call.title).foregroundStyle(.secondary) }
                // A tool the app doesn't know: say what it was given, so
                // an approval is never blind.
                if !i.isNull, let d = try? JSONSerialization.data(withJSONObject: i.any, options: [.prettyPrinted, .fragmentsAllowed, .withoutEscapingSlashes]) {
                    let t = String(decoding: d, as: UTF8.self)
                    if wrap { WrappedCode(text: t) } else { CodeBlock(text: t) }
                }
            }
        }
    }

    private func path(_ p: String) -> some View {
        Text(Words.home(p)).font(.footnote.monospaced()).foregroundStyle(.secondary)
    }
}

struct WrappedCode: View {
    let text: String
    var body: some View {
        Text(text)
            .font(.system(.footnote, design: .monospaced))
            .textSelection(.enabled)
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Rush.raised, in: .rect(cornerRadius: 10))
    }
}

struct OutputView: View {
    let output: CallOutput
    /// What its text is written in, for one that read a file.
    var language = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let x = output.exit, x != 0 { Text("Exit \(x)").font(.footnote.bold()).foregroundStyle(Rush.failed) }
            ForEach(Array(output.patches.enumerated()), id: \.offset) { _, p in
                Text(Words.home(p.path)).font(.footnote.monospaced()).foregroundStyle(.secondary)
                DiffView(p)
            }
            PictureStrip(pics: output.images)
            if !output.text.isEmpty {
                CodeBlock(text: output.text, lines: 40, language: language)
                if output.cut { Text("The rest is in rush on the machine.").font(.footnote).foregroundStyle(.secondary) }
            }
            if output.isError, !output.stderr.isEmpty, output.stderr != output.text { CodeBlock(text: output.stderr, lines: 40) }
        }
    }
}

/// The agent's plan in a line, its steps folded.
struct PlanRow: View {
    let todos: [Todo]
    @State private var open = false

    var body: some View {
        let done = todos.count { $0.status == "completed" }
        let now = todos.first { $0.status == "in_progress" }
        VStack(alignment: .leading, spacing: 10) {
            Button { open.toggle() } label: {
                HStack(spacing: 8) {
                    Image(systemName: "checklist").font(.footnote).frame(width: 20).foregroundStyle(.secondary)
                    Text(now?.active.nonEmpty ?? now?.label ?? (done == todos.count ? "Plan finished" : "Plan")).lineLimit(1)
                    Spacer(minLength: 4)
                    Text("\(done) of \(todos.count)").foregroundStyle(.secondary).monospacedDigit()
                    Image(systemName: "chevron.right")
                        .font(.caption.weight(.semibold)).foregroundStyle(.tertiary)
                        .rotationEffect(.degrees(open ? 90 : 0))
                }
                .font(.subheadline)
                .frame(minHeight: 44)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            if open { Todos(todos: todos).padding(.leading, 28) }
        }
    }
}

struct Todos: View {
    let todos: [Todo]

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(todos.enumerated()), id: \.offset) { _, t in
                let done = t.status == "completed", now = t.status == "in_progress"
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Image(systemName: done ? "checkmark.circle.fill" : now ? "circle.inset.filled" : "circle")
                        .foregroundStyle(now ? AnyShapeStyle(Rush.accent) : AnyShapeStyle(.tertiary))
                    Text(t.label).foregroundStyle(done ? .secondary : .primary)
                }
                .font(.subheadline)
            }
        }
    }
}

extension String {
    /// With its first letter a capital, the rest as it is.
    var firstUp: String { prefix(1).uppercased() + dropFirst() }
}
