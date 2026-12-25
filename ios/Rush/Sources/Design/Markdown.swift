import SwiftUI

/// The markdown agents write, as blocks: fenced code, headings, lists,
/// tables, quotes, rules and paragraphs (md in app.js). Inline marks go
/// through Foundation's markdown parser. All of it is done once, off the
/// UI thread: views only draw.
enum MDBlock: Hashable, Sendable {
    case paragraph(AttributedString)
    case heading(Int, AttributedString)
    case code(String)
    case list([AttributedString], ordered: Bool)
    case quote(AttributedString)
    case table([AttributedString], [[AttributedString]])
    case rule

    static func parse(_ src: String) -> [MDBlock] {
        let lines = src.components(separatedBy: "\n")
        var out: [MDBlock] = []
        var i = 0
        func cells(_ r: String) -> [String] {
            var t = r.trimmingCharacters(in: .whitespaces)
            if t.hasPrefix("|") { t.removeFirst() }
            if t.hasSuffix("|") { t.removeLast() }
            return t.components(separatedBy: "|").map { $0.trimmingCharacters(in: .whitespaces) }
        }
        func isRow(_ l: String) -> Bool {
            let t = l.trimmingCharacters(in: .whitespaces)
            return t.hasPrefix("|") && t.hasSuffix("|") && t.count > 1
        }
        func bullet(_ l: String) -> (String, Bool)? {
            let t = l.trimmingCharacters(in: .whitespaces)
            for p in ["- ", "* ", "+ "] where t.hasPrefix(p) { return (String(t.dropFirst(2)), false) }
            if let r = t.range(of: #"^\d+[.)]\s+"#, options: .regularExpression) { return (String(t[r.upperBound...]), true) }
            return nil
        }
        while i < lines.count {
            let l = lines[i]
            let t = l.trimmingCharacters(in: .whitespaces)
            if t.hasPrefix("```") || t.hasPrefix("~~~") {
                let fence = String(t.prefix(3))
                var body: [String] = []
                i += 1
                while i < lines.count, !lines[i].trimmingCharacters(in: .whitespaces).hasPrefix(fence) {
                    body.append(lines[i])
                    i += 1
                }
                i += 1
                out.append(.code(body.joined(separator: "\n")))
            } else if t.isEmpty {
                i += 1
            } else if let r = t.range(of: #"^#{1,6}\s+"#, options: .regularExpression) {
                let level = t[r].filter { $0 == "#" }.count
                out.append(.heading(level, inline(String(t[r.upperBound...]))))
                i += 1
            } else if t.range(of: #"^([-*_])(\s*\1){2,}$"#, options: .regularExpression) != nil {
                out.append(.rule)
                i += 1
            } else if isRow(l), i + 1 < lines.count,
                lines[i + 1].range(of: #"^\s*\|?\s*:?-{2,}"#, options: .regularExpression) != nil
            {
                let head = cells(l)
                var rows: [[String]] = []
                i += 2
                while i < lines.count, isRow(lines[i]) {
                    rows.append(cells(lines[i]))
                    i += 1
                }
                out.append(.table(head.map(inline), rows.map { $0.map(inline) }))
            } else if t.hasPrefix(">") {
                var q: [String] = []
                while i < lines.count, lines[i].trimmingCharacters(in: .whitespaces).hasPrefix(">") {
                    var x = lines[i].trimmingCharacters(in: .whitespaces).dropFirst()
                    if x.hasPrefix(" ") { x = x.dropFirst() }
                    q.append(String(x))
                    i += 1
                }
                out.append(.quote(inline(q.joined(separator: "\n"))))
            } else if let (first, ordered) = bullet(l) {
                var items = [first]
                i += 1
                while i < lines.count {
                    if let (x, o) = bullet(lines[i]), o == ordered {
                        items.append(x)
                    } else if !lines[i].trimmingCharacters(in: .whitespaces).isEmpty, lines[i].hasPrefix("  ") {
                        items[items.count - 1] += " " + lines[i].trimmingCharacters(in: .whitespaces)
                    } else {
                        break
                    }
                    i += 1
                }
                out.append(.list(items.map(inline), ordered: ordered))
            } else {
                var p: [String] = []
                while i < lines.count {
                    let x = lines[i].trimmingCharacters(in: .whitespaces)
                    if x.isEmpty || x.hasPrefix("```") || x.hasPrefix("#") || x.hasPrefix(">") || bullet(lines[i]) != nil
                        || (isRow(lines[i]) && p.isEmpty == false && false)
                    {
                        break
                    }
                    p.append(lines[i])
                    i += 1
                }
                if p.isEmpty {
                    p.append(l)
                    i += 1
                }
                out.append(.paragraph(inline(p.joined(separator: "\n"))))
            }
        }
        return out
    }
}

func inline(_ s: String) -> AttributedString {
    (try? AttributedString(
        markdown: s,
        options: .init(allowsExtendedAttributes: true, interpretedSyntax: .inlineOnlyPreservingWhitespace,
                       failurePolicy: .returnPartiallyParsedIfPossible)))
        ?? AttributedString(s)
}

struct MarkdownView: View {
    let blocks: [MDBlock]

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { _, b in block(b) }
        }
    }

    @ViewBuilder
    private func block(_ b: MDBlock) -> some View {
        switch b {
        case .paragraph(let s):
            Text(s).lineSpacing(2)
        case .heading(let n, let s):
            Text(s).font(n <= 1 ? .title3.bold() : .headline).padding(.top, 4)
        case .code(let s):
            CodeBlock(text: s)
        case .list(let items, let ordered):
            VStack(alignment: .leading, spacing: 6) {
                ForEach(Array(items.enumerated()), id: \.offset) { n, it in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(ordered ? "\(n + 1)." : "•").foregroundStyle(.secondary).monospacedDigit()
                        Text(it).lineSpacing(2)
                    }
                }
            }
        case .quote(let s):
            Text(s)
                .foregroundStyle(.secondary)
                .padding(.leading, 12)
                .overlay(alignment: .leading) { Rectangle().fill(.quaternary).frame(width: 3) }
        case .table(let head, let rows):
            ScrollView(.horizontal, showsIndicators: false) {
                Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 8) {
                    GridRow { ForEach(Array(head.enumerated()), id: \.offset) { Text($1).bold() } }
                    Divider()
                    ForEach(Array(rows.enumerated()), id: \.offset) { _, r in
                        GridRow { ForEach(Array(r.enumerated()), id: \.offset) { Text($1) } }
                    }
                }
                .font(.subheadline)
                .padding(12)
            }
            .background(Color.codeBackground, in: .rect(cornerRadius: 10))
        case .rule:
            Divider()
        }
    }
}

/// Code or output, its first lines; the rest a tap away.
struct CodeBlock: View {
    let text: String
    var lines = 14
    @State private var all = false

    var body: some View {
        let cut = all ? nil : Self.cut(text, lines)
        VStack(alignment: .leading, spacing: 0) {
            ScrollView(.horizontal, showsIndicators: false) {
                Text(cut?.shown ?? Substring(text))
                    .font(.system(.footnote, design: .monospaced))
                    .fixedSize()
                    .padding(12)
            }
            if let cut {
                Button("Show \(cut.more) more line\(cut.more == 1 ? "" : "s")") { all = true }
                    .font(.footnote.weight(.medium))
                    .frame(minHeight: 36)
                    .padding(.horizontal, 12)
                    .buttonStyle(.borderless)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.codeBackground, in: .rect(cornerRadius: 10))
        .contextMenu { Button("Copy", systemImage: "doc.on.doc") { UIPasteboard.general.string = text } }
    }

    private static func cut(_ s: String, _ most: Int) -> (shown: Substring, more: Int)? {
        var n = 0
        var at: String.Index?
        for i in s.indices where s[i] == "\n" {
            n += 1
            if n == most { at = i }
        }
        // Two more lines aren't worth a button.
        guard let at, n - most >= 2 else { return nil }
        return (s[..<at], n - most + 1)
    }
}

/// A diff, its added and removed lines coloured.
struct DiffView: View {
    let lines: [String]
    @State private var limit = 60

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(lines.prefix(limit).enumerated()), id: \.offset) { _, l in
                    Text(l.isEmpty ? " " : l)
                        .foregroundStyle(color(l))
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(bg(l))
                }
                if lines.count > limit {
                    Button("Show \(min(200, lines.count - limit)) more lines") { limit += 200 }
                        .buttonStyle(.borderless)
                        .frame(minHeight: 36)
                }
            }
            .font(.system(.caption, design: .monospaced))
            .padding(10)
        }
        .background(Color.codeBackground, in: .rect(cornerRadius: 10))
    }

    private func color(_ l: String) -> Color {
        if l.hasPrefix("+") { return .green }
        if l.hasPrefix("-") { return .red }
        if l.hasPrefix("@@") || l.hasPrefix("diff ") { return .indigo }
        return .primary.opacity(0.85)
    }

    private func bg(_ l: String) -> Color {
        if l.hasPrefix("+") && !l.hasPrefix("+++") { return .green.opacity(0.10) }
        if l.hasPrefix("-") && !l.hasPrefix("---") { return .red.opacity(0.10) }
        return .clear
    }
}
