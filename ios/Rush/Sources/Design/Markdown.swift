import SwiftUI

/// The markdown agents write, as blocks: fenced code, headings, lists,
/// tables, quotes, rules and paragraphs (md in app.js). Inline marks go
/// through Foundation's markdown parser. All of it is done once, off the
/// UI thread: views only draw.
enum MDBlock: Hashable, Sendable {
    case paragraph(AttributedString)
    case heading(Int, AttributedString)
    case code(String, language: String)
    case list([ListItem])
    case image(String, alt: String)
    case quote(AttributedString)
    case table([AttributedString], [[AttributedString]])
    case rule

    /// One line of a list: how deep it is, its number, and whether it's done
    /// when it's a box to tick.
    struct ListItem: Hashable, Sendable {
        var text: AttributedString
        var depth = 0
        var number: Int?
        var ticked: Bool?
    }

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
        /// How far in a line begins, a tab as four.
        func indent(_ l: String) -> Int {
            var n = 0
            for c in l.utf8 { if c == 32 { n += 1 } else if c == 9 { n += 4 } else { break } }
            return n
        }
        func bullet(_ l: String) -> (String, Int?)? {
            let t = l.trimmingCharacters(in: .whitespaces)
            for p in ["- ", "* ", "+ "] where t.hasPrefix(p) { return (String(t.dropFirst(2)), nil) }
            if let c = t.utf8.first, c >= 48, c <= 57, let m = t.prefixMatch(of: /(\d{1,9})[.)]\s+/) { return (String(t[m.range.upperBound...]), Int(m.1)) }
            return nil
        }
        while i < lines.count {
            let l = lines[i]
            let t = l.trimmingCharacters(in: .whitespaces)
            if t.hasPrefix("```") || t.hasPrefix("~~~") {
                let fence = String(t.prefix(3))
                let language = t.drop { $0 == "`" || $0 == "~" }.prefix { $0.isLetter || $0.isNumber || "+#.-_".contains($0) }.lowercased()
                var body: [String] = []
                i += 1
                while i < lines.count, !lines[i].trimmingCharacters(in: .whitespaces).hasPrefix(fence) {
                    body.append(lines[i])
                    i += 1
                }
                i += 1
                out.append(.code(body.joined(separator: "\n"), language: language))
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
            } else if let m = t.wholeMatch(of: /!\[([^\]]*)\]\(([^)\s]+)(?:\s+"[^"]*")?\)/) {
                out.append(.image(String(m.2), alt: String(m.1)))
                i += 1
            } else if bullet(l) != nil {
                // Each deeper by how far in it begins than those around it.
                var items: [(String, Int, Int?)] = [], ins: [Int] = []
                while i < lines.count {
                    let x = lines[i], at = indent(x)
                    if let (words, n) = bullet(x) {
                        while let last = ins.last, at < last { ins.removeLast() }
                        if ins.last.map({ at > $0 + 1 }) ?? true { ins.append(at) }
                        items.append((words, ins.count - 1, n))
                    } else if x.trimmingCharacters(in: .whitespaces).isEmpty {
                        // A blank line between two of them isn't its end.
                        guard i + 1 < lines.count, bullet(lines[i + 1]) != nil else { break }
                    } else if at >= 2, !x.trimmingCharacters(in: .whitespaces).hasPrefix("```") {
                        items[items.count - 1].0 += " " + x.trimmingCharacters(in: .whitespaces)
                    } else { break }
                    i += 1
                }
                out.append(.list(items.map { words, depth, n in
                    let tick = words.prefixMatch(of: /\[([ xX])\]\s+/)
                    return ListItem(text: inline(tick.map { String(words[$0.range.upperBound...]) } ?? words), depth: depth, number: n,
                                    ticked: tick.map { $0.1 != " " })
                }))
            } else {
                var p: [String] = []
                while i < lines.count {
                    let x = lines[i].trimmingCharacters(in: .whitespaces)
                    if x.isEmpty || x.hasPrefix("```") || x.hasPrefix("#") || x.hasPrefix(">") || bullet(lines[i]) != nil
                        || x.hasPrefix("![") && !p.isEmpty
                        || !p.isEmpty && isRow(lines[i]) && i + 1 < lines.count && lines[i + 1].contains("--") && isRow(lines[i + 1])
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
    var a = (try? AttributedString(
        markdown: s,
        options: .init(allowsExtendedAttributes: true, interpretedSyntax: .inlineOnlyPreservingWhitespace,
                       failurePolicy: .returnPartiallyParsedIfPossible)))
        ?? AttributedString(s)
    for r in a.runs {
        // The code font is wider than the words around it: a size down.
        if r.inlinePresentationIntent?.contains(.code) == true { a[r.range].font = .system(.callout, design: .monospaced) }
        if r.link != nil { a[r.range].foregroundColor = Rush.accent }
    }
    return a
}

struct MarkdownView: View {
    let blocks: [MDBlock]

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { _, b in block(b) }
        }
    }

    @ViewBuilder
    private func block(_ b: MDBlock) -> some View {
        switch b {
        case .paragraph(let s):
            Text(s).lineSpacing(3)
        case .heading(let n, let s):
            Text(s).font(n <= 1 ? .title3.bold() : .headline).padding(.top, 8)
        case .code(let s, let language):
            CodeBlock(text: s, language: language)
        case .image(let src, let alt):
            // One on the web is a link: fetching it by itself would tell
            // whoever has it that you're reading.
            if src.contains("://"), let u = URL(string: src) {
                Link(destination: u) { Label(alt.nonEmpty ?? src, systemImage: "photo") }
            } else {
                PictureView(pic: Pic(source: .file(src)), height: 320)
            }
        case .list(let items):
            VStack(alignment: .leading, spacing: 6) {
                ForEach(Array(items.enumerated()), id: \.offset) { _, it in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        if let done = it.ticked {
                            Image(systemName: done ? "checkmark.square.fill" : "square").foregroundStyle(done ? AnyShapeStyle(.primary) : AnyShapeStyle(.secondary))
                        } else {
                            Text(it.number.map { "\($0)." } ?? ["•", "◦", "▪"][min(2, it.depth)]).foregroundStyle(.secondary).monospacedDigit()
                        }
                        Text(it.text).lineSpacing(3)
                    }
                    .padding(.leading, CGFloat(min(5, it.depth)) * 18)
                }
            }
        case .quote(let s):
            Text(s)
                .foregroundStyle(.secondary)
                .padding(.leading, 12)
                .overlay(alignment: .leading) { Rectangle().fill(.quaternary).frame(width: 3) }
        case .table(let head, let rows):
            TableView(head: head, rows: rows).padding(.vertical, 6)
        case .rule:
            Divider()
        }
    }
}

/// A table as wide as the page, ruled by hairlines: columns of numbers
/// against the right, and one too wide for the page scrolls.
struct TableView: View {
    let head: [AttributedString]
    let rows: [[AttributedString]]

    var body: some View {
        ViewThatFits(in: .horizontal) {
            grid
            ScrollView(.horizontal, showsIndicators: false) { grid }
        }
    }

    private var grid: some View {
        let numbers = head.indices.map(number)
        return Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 20, verticalSpacing: 0) {
            GridRow { ForEach(head.indices, id: \.self) { cell(head[$0], $0, numbers) } }
                .font(.footnote).foregroundStyle(.secondary).padding(.bottom, 8)
            ForEach(rows.indices, id: \.self) { r in
                Divider().gridCellUnsizedAxes(.horizontal)
                GridRow {
                    ForEach(head.indices, id: \.self) { cell(rows[r].indices.contains($0) ? rows[r][$0] : "", $0, numbers) }
                }
                .padding(.vertical, 10)
            }
        }
        .font(.callout)
        .monospacedDigit()
    }

    @ViewBuilder
    private func cell(_ s: AttributedString, _ n: Int, _ numbers: [Bool]) -> some View {
        let t = Capped(most: max(150, 330 / CGFloat(head.count))) { Text(s) }
        if n == 0 {
            t.frame(maxWidth: .infinity, alignment: .leading).gridColumnAlignment(.leading)
        } else {
            t.gridColumnAlignment(numbers[n] ? .trailing : .leading)
        }
    }

    private func number(_ n: Int) -> Bool {
        n > 0 && rows.allSatisfy { r in
            guard r.indices.contains(n), let c = r[n].characters.first else { return true }
            return c.isNumber || "+-−~<>$£€–—".contains(c)
        }
    }

    /// As wide as its words, to a point; then they wrap.
    private struct Capped: Layout {
        let most: CGFloat

        func sizeThatFits(proposal p: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
            guard let v = subviews.first else { return .zero }
            let own = v.sizeThatFits(.unspecified), w = min(most, p.width ?? most)
            return own.width <= w ? own : v.sizeThatFits(ProposedViewSize(width: w, height: nil))
        }

        func placeSubviews(in b: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
            subviews.first?.place(at: b.origin, proposal: ProposedViewSize(b.size))
        }
    }
}

/// Code or output, its first lines; the rest a tap away.
struct CodeBlock: View {
    let text: String
    var lines = 14
    var language = ""
    @State private var all = false
    @State private var wrap = false
    @State private var copied = false

    var body: some View {
        let cut = all ? nil : Self.cut(text, lines)
        // A few lines are only lines: held down, they copy.
        let titled = !language.isEmpty && text.utf8.count { $0 == 10 } >= 6
        VStack(alignment: .leading, spacing: 0) {
            if titled {
                HStack {
                    Text(language).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                    Spacer()
                    Button(copied ? "Copied" : "Copy", systemImage: copied ? "checkmark" : "doc.on.doc", action: copy)
                        .labelStyle(.iconOnly).font(.caption).foregroundStyle(.secondary)
                        .frame(width: 44, height: 32)
                        .contentTransition(.symbolEffect(.replace))
                }
                .padding(.leading, 14)
            }
            let shown = Text(Highlight.text(cut.map { String($0.shown) } ?? text, language)).font(.system(.footnote, design: .monospaced))
            if wrap {
                shown.frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 14).padding(.vertical, titled ? 4 : 12)
            } else {
                ScrollView(.horizontal, showsIndicators: false) {
                    shown.fixedSize().padding(.horizontal, 14).padding(.vertical, titled ? 4 : 12)
                }
            }
            if let cut {
                Button("Show \(cut.more) more line\(cut.more == 1 ? "" : "s")") { all = true }
                    .font(.footnote.weight(.medium))
                    .frame(minHeight: 36)
                    .padding(.horizontal, 14)
                    .buttonStyle(.borderless)
            } else if titled {
                Spacer().frame(height: 8)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.codeBackground, in: .rect(cornerRadius: 14, style: .continuous))
        .contextMenu {
            Button("Copy", systemImage: "doc.on.doc", action: copy)
            Button(wrap ? "Don't Wrap Lines" : "Wrap Lines", systemImage: "text.word.spacing") { wrap.toggle() }
            ShareLink(item: text)
        }
        .sensoryFeedback(.success, trigger: copied) { $1 }
    }

    private func copy() {
        UIPasteboard.general.string = text
        copied = true
        Task { try? await Task.sleep(for: .seconds(1.5)); copied = false }
    }

    private static func cut(_ s: String, _ most: Int) -> (shown: Substring, more: Int)? {
        var n = 0
        var at: String.Index?
        for i in s.utf8.indices where s.utf8[i] == 10 {
            n += 1
            if n == most { at = i }
        }
        // Two more lines aren't worth a button.
        guard let at, n - most >= 2 else { return nil }
        return (s[..<at], n - most + 1)
    }
}

/// A diff as its lines: numbered, what's added and removed tinted, the
/// code in its own colours.
struct DiffView: View {
    private struct Line {
        let sign: Character
        let text: String
        let number: Int?
    }

    private let lines: [Line]
    private let language: String
    private let wide: Int
    @State private var limit = 80

    init(_ p: Patch) { self.init(lines: p.lines, path: p.path, old: p.old, new: p.new) }

    init(lines raw: [String], path: String = "", old: Int = 0, new: Int = 0) {
        language = Highlight.language(path)
        var a = old, b = new, out: [Line] = []
        for l in raw {
            if l.hasPrefix("@@") {
                // @@ -12,7 +12,9 @@ the function it's in
                if let m = l.firstMatch(of: /-(\d+)(?:,\d+)? \+(\d+)/) { a = Int(m.1) ?? 0; b = Int(m.2) ?? 0 }
                out.append(Line(sign: "@", text: l.split(separator: "@@", maxSplits: 2).last.map { $0.trimmingCharacters(in: .whitespaces) } ?? "", number: nil))
                continue
            }
            let sign = l.first.map { "+- ".contains($0) ? $0 : " " } ?? " "
            let text = l.first.map { "+- ".contains($0) } == true ? String(l.dropFirst()) : l
            out.append(Line(sign: sign, text: text, number: a == 0 && b == 0 ? nil : sign == "-" ? a : b))
            if sign != "+" { a += a > 0 ? 1 : 0 }
            if sign != "-" { b += b > 0 ? 1 : 0 }
        }
        lines = out
        wide = out.compactMap(\.number).max().map { String($0).count } ?? 0
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ScrollView(.horizontal, showsIndicators: false) {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(lines.prefix(limit).enumerated()), id: \.offset) { _, l in line(l) }
                }
                .font(.system(.caption, design: .monospaced))
                .padding(.vertical, 8)
                .containerRelativeFrame(.horizontal, alignment: .leading) { w, _ in w }
                .fixedSize(horizontal: true, vertical: false)
            }
            if lines.count > limit {
                Button("Show \(min(200, lines.count - limit)) more lines") { limit += 200 }
                    .font(.footnote.weight(.medium)).buttonStyle(.borderless).frame(minHeight: 36).padding(.horizontal, 12)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.codeBackground, in: .rect(cornerRadius: 14, style: .continuous))
        .contextMenu {
            Button("Copy", systemImage: "doc.on.doc") {
                UIPasteboard.general.string = lines.map { ($0.sign == "@" ? "@@ " : String($0.sign)) + $0.text }.joined(separator: "\n")
            }
        }
    }

    private func line(_ l: Line) -> some View {
        HStack(spacing: 0) {
            if l.sign == "@" {
                Text(l.text.isEmpty ? "⋯" : "⋯ " + l.text).foregroundStyle(.secondary).padding(.horizontal, 10).padding(.vertical, 3)
            } else {
                if wide > 0 {
                    Text(l.number.map(String.init) ?? "").foregroundStyle(.tertiary)
                        .frame(width: CGFloat(wide) * 7.5 + 8, alignment: .trailing)
                }
                Text(String(l.sign)).foregroundStyle(l.sign == "+" ? AnyShapeStyle(Rush.done) : l.sign == "-" ? AnyShapeStyle(Rush.failed) : AnyShapeStyle(.secondary)).frame(width: 18)
                Text(l.text.isEmpty ? AttributedString(" ") : Highlight.text(l.text, language)).padding(.trailing, 12)
            }
            Spacer(minLength: 0)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(l.sign == "+" ? Rush.done.opacity(0.13) : l.sign == "-" ? Rush.failed.opacity(0.13) : .clear)
    }
}

/// How much an edit puts in and takes out.
struct Counts: View {
    let added: Int
    let removed: Int

    var body: some View {
        HStack(spacing: 5) {
            if added > 0 { Text("+\(added)").foregroundStyle(Rush.done) }
            if removed > 0 { Text("−\(removed)").foregroundStyle(Rush.failed) }
        }
        .font(.caption.weight(.medium)).monospacedDigit()
    }
}
