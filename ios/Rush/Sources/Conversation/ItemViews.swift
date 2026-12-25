import SwiftUI

/// One row of the conversation. Equatable, so a new message doesn't draw
/// the old ones again.
struct RowView: View, Equatable {
    let row: Row

    nonisolated static func == (a: RowView, b: RowView) -> Bool { a.row == b.row }

    var body: some View {
        switch row.kind {
        case .you(let text, let images):
            YouBubble(text: text, images: images)
        case .note(let from, let text, let failed):
            NoteRow(from: from, text: text, failed: failed)
        case .say(let blocks, let text):
            MarkdownView(blocks: blocks)
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(.rect)
                .contextMenu {
                    Button("Copy", systemImage: "doc.on.doc") { UIPasteboard.general.string = text }
                    ShareLink(item: text)
                }
        case .steps(let steps):
            StepsRow(steps: steps)
        case .plan(let todos):
            PlanRow(todos: todos)
        case .error(let e):
            Notice(text: e, symbol: "xmark.octagon.fill")
        }
    }
}

struct YouBubble: View {
    let text: String
    var images = 0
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
                if images > 0 {
                    Label("\(images) image\(images == 1 ? "" : "s")", systemImage: "photo").font(.footnote).foregroundStyle(.secondary)
                }
                if long && !all {
                    Button("Show all") { all = true }.font(.footnote.weight(.medium)).buttonStyle(.borderless)
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 9)
            .background(Color.accentColor.opacity(0.15), in: .rect(cornerRadius: 18))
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
                    .foregroundStyle(failed ? AnyShapeStyle(.red) : AnyShapeStyle(.secondary))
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

/// A run of tool calls in one line: how many of what, or the one that's
/// running. Open, a line each; a call's own input and output is a sheet.
struct StepsRow: View {
    let steps: [Step]
    @State private var open = false
    @State private var most = 20
    @State private var picked: Step?

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                if steps.count == 1 { picked = steps[0] } else { open.toggle() }
            } label: {
                HStack(spacing: 8) {
                    mark
                    Text(words).lineLimit(1).truncationMode(words.hasPrefix("~/") ? .middle : .tail)
                    if failures > 0 { Text("\(failures) failed").foregroundStyle(.red) }
                    Spacer(minLength: 4)
                    Image(systemName: "chevron.right")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.tertiary)
                        .rotationEffect(.degrees(open ? 90 : 0))
                }
                .font(.subheadline)
                .foregroundStyle(.secondary)
                .frame(minHeight: 44)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            if open {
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
        }
        .sheet(item: $picked) { StepSheet(step: $0) }
    }

    private var running: Step? { steps.last { $0.running } }
    private var failures: Int { steps.count { $0.failed } }

    @ViewBuilder
    private var mark: some View {
        if running != nil {
            ProgressView().controlSize(.small).frame(width: 20)
        } else {
            Image(systemName: steps.count == 1 ? steps[0].call.kind.symbol : "square.stack.3d.up")
                .font(.footnote)
                .frame(width: 20)
        }
    }

    private var words: String {
        if let r = running { return r.call.what }
        if steps.count == 1 { return steps[0].call.what }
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
            case "command": "\(c) command\(s)"
            case "read": "\(c) file\(s) read"
            case "edit": "\(c) edit\(s)"
            case "search": "\(c) search\(c == 1 ? "" : "es")"
            case "web": "\(c) web page\(s)"
            case "agent": "\(c) agent\(s)"
            default: c == 1 ? "1 other tool" : "\(c) other tools"
            }
        }.joined(separator: " · ")
    }

    private func line(_ s: Step) -> some View {
        HStack(spacing: 8) {
            Image(systemName: s.failed ? "xmark" : s.call.kind.symbol)
                .font(.caption)
                .foregroundStyle(s.failed ? AnyShapeStyle(.red) : AnyShapeStyle(.tertiary))
                .frame(width: 20)
            Text(s.call.what).font(.footnote).lineLimit(1).truncationMode(s.call.what.hasPrefix("~/") ? .middle : .tail)
            Spacer(minLength: 4)
            if s.running { ProgressView().controlSize(.mini) }
            Text(s.call.more).font(.caption).foregroundStyle(.tertiary).lineLimit(1)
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
                    CallBody(call: step.call)
                    if let o = step.output { OutputView(output: o) }
                    else if step.running { Label("Still running", systemImage: "hourglass").foregroundStyle(.secondary) }
                    else { Text("No output was kept.").foregroundStyle(.secondary) }
                }
                .padding(20)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .navigationTitle(step.call.name)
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
                if wrap { WrappedCode(text: i["Command"].string) } else { CodeBlock(text: i["Command"].string, lines: 30) }
            case .edit:
                ForEach(Array(i["Edits"].array.enumerated()), id: \.offset) { _, e in
                    path(e["Path"].string.nonEmpty ?? i["Path"].string)
                    DiffView(lines: e["Old"].string.split(separator: "\n", omittingEmptySubsequences: false).map { "- " + $0 }
                        + e["New"].string.split(separator: "\n", omittingEmptySubsequences: false).map { "+ " + $0 })
                }
                if i["Edits"].array.isEmpty { path(i["Path"].string) }
            case .write:
                path(i["Path"].string)
                if !i["Content"].string.isEmpty { CodeBlock(text: i["Content"].string, lines: 30) }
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
            .background(Color(uiColor: .tertiarySystemBackground), in: .rect(cornerRadius: 10))
    }
}

struct OutputView: View {
    let output: CallOutput

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let x = output.exit, x != 0 { Text("Exit \(x)").font(.footnote.bold()).foregroundStyle(.red) }
            ForEach(Array(output.patches.enumerated()), id: \.offset) { _, p in
                Text(Words.home(p.path)).font(.footnote.monospaced()).foregroundStyle(.secondary)
                DiffView(lines: p.lines)
            }
            if !output.text.isEmpty {
                CodeBlock(text: output.text, lines: 40)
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
                        .foregroundStyle(now ? AnyShapeStyle(Color.accentColor) : AnyShapeStyle(.tertiary))
                    Text(t.label).foregroundStyle(done ? .secondary : .primary)
                }
                .font(.subheadline)
            }
        }
    }
}
