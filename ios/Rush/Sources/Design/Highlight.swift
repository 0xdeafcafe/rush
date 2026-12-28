import SwiftUI

/// Code by weight, not colour: the words the language owns are bold and
/// comments step back, so red and green are left to mean a diff. One small reader for every language agents write; it needn't be
/// right about all of them, only never wrong about the text.
enum Highlight {
    enum Mark: Equatable { case word, string, comment, number, name }

    /// What a file or a fence is written in, by its name or its extension.
    static func language(_ path: String) -> String {
        let n = path.split(separator: "/").last.map(String.init) ?? path
        if ["Dockerfile", "Makefile", "justfile"].contains(n) { return "sh" }
        return (n.contains(".") ? String(n.split(separator: ".").last ?? "") : n).lowercased()
    }

    private static let words: [String: Set<String>] = {
        func s(_ x: String) -> Set<String> { Set(x.split(separator: " ").map(String.init)) }
        let c = "if else for while do switch case default break continue return struct enum const static void int char bool float double long unsigned true false sizeof typedef include define extern "
        let js = s("import export from default const let var function return if else for while do switch case break continue new class extends implements interface type enum async await try catch finally throw typeof instanceof in of this super null undefined true false void yield static public private protected readonly as satisfies keyof declare namespace")
        let rust = s("as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while macro_rules Some None Ok Err")
        let swift = s("actor as associatedtype async await break case catch class continue default defer deinit do else enum extension fallthrough false fileprivate final for func guard if import in init inout internal is lazy let mutating nil nonisolated open override private protocol public repeat rethrows return self Self some any static struct subscript super switch throw throws true try typealias var weak where while")
        let py = s("and as assert async await break class continue def del elif else except False finally for from global if import in is lambda None nonlocal not or pass raise return self True try while with yield match case")
        let go = s("break case chan const continue default defer else fallthrough for func go goto if import interface map package range return select struct switch type var nil true false string int error bool byte any")
        let sh = s("if then else elif fi for while do done case esac in function return export local set unset cd echo exit source alias trap sudo true false")
        let sql = s("select from where insert into values update set delete create table index view join left right inner outer on group by order limit offset having as and or not null is in like between distinct union all primary key references default alter drop begin commit SELECT FROM WHERE INSERT INTO VALUES UPDATE SET DELETE CREATE TABLE INDEX VIEW JOIN LEFT RIGHT INNER OUTER ON GROUP BY ORDER LIMIT OFFSET HAVING AS AND OR NOT NULL IS IN LIKE BETWEEN DISTINCT UNION ALL PRIMARY KEY REFERENCES DEFAULT ALTER DROP BEGIN COMMIT")
        let java = s(c + "class interface extends implements public private protected final abstract new this super null import package try catch finally throw throws var val fun when object override sealed data companion using namespace string async await get set")
        let ruby = s("def end if elsif else unless while until do return class module self nil true false require include attr_accessor yield begin rescue ensure raise then case when and or not")
        let data = s("true false null yes no on off")
        var m: [String: Set<String>] = [:]
        for (k, v) in [
            ("js jsx ts tsx mjs cjs javascript typescript vue svelte", js), ("rs rust", rust), ("swift", swift), ("py python", py), ("go golang", go),
            ("sh bash zsh shell console fish dockerfile makefile", sh), ("sql", sql), ("java kt kotlin cs csharp scala dart", java),
            ("c h cc cpp hpp cxx m mm", s(c + "class public private protected virtual override template typename namespace using new delete this nullptr auto")),
            ("rb ruby", ruby), ("json jsonc yaml yml toml ini env conf", data), ("css scss html xml svg", []), ("php", js.union(java)),
        ] { for n in k.split(separator: " ") { m[String(n)] = v } }
        return m
    }()

    static func knows(_ language: String) -> Bool { words[language] != nil }

    /// The parts of s that have a colour, in order, over its UTF-8.
    static func marks(_ s: String, _ language: String) -> [(Range<Int>, Mark)] {
        guard let own = words[language] else { return [] }
        let b = Array(s.utf8), n = b.count
        let hash = ["sh", "bash", "zsh", "shell", "console", "fish", "py", "python", "rb", "ruby", "yaml", "yml", "toml", "ini", "env", "conf", "dockerfile", "makefile"].contains(language)
        let dashes = language == "sql", markup = ["html", "xml", "svg"].contains(language)
        let slashes = !hash && !dashes && !markup && language != "json"
        let ticks = ["js", "jsx", "ts", "tsx", "mjs", "cjs", "javascript", "typescript", "vue", "svelte", "go", "golang"].contains(language)
        let single = !["rs", "rust", "json", "swift", "html", "xml", "svg"].contains(language)
        let config = ["json", "jsonc", "yaml", "yml", "toml"].contains(language)
        func letter(_ c: UInt8) -> Bool { c >= 65 && c <= 90 || c >= 97 && c <= 122 || c == 95 || c >= 128 }
        func digit(_ c: UInt8) -> Bool { c >= 48 && c <= 57 }
        var out: [(Range<Int>, Mark)] = [], i = 0
        func line(_ from: Int) -> Int { b[from...].firstIndex(of: 10) ?? n }
        while i < n {
            let c = b[i], next = i + 1 < n ? b[i + 1] : 0
            if slashes, c == 47, next == 47, i == 0 || b[i - 1] != 58 {
                let e = line(i)
                out.append((i..<e, .comment)); i = e
            } else if slashes, c == 47, next == 42 {
                var e = i + 2
                while e < n, !(b[e] == 47 && b[e - 1] == 42 && e > i + 2) { e += 1 }
                e = min(n, e + 1)
                out.append((i..<e, .comment)); i = e
            } else if hash, c == 35, i == 0 || b[i - 1] <= 32 {
                let e = line(i)
                out.append((i..<e, .comment)); i = e
            } else if dashes, c == 45, next == 45 {
                let e = line(i)
                out.append((i..<e, .comment)); i = e
            } else if c == 34 || c == 39 && single || c == 96 && ticks {
                var e = i + 1
                while e < n, b[e] != c, c == 96 || b[e] != 10 { e += b[e] == 92 ? 2 : 1 }
                e = min(n, e + 1)
                // A key in a config file reads as its name.
                var k = e
                while k < n, b[k] == 32 { k += 1 }
                out.append((i..<e, config && k < n && b[k] == 58 ? .name : .string)); i = e
            } else if digit(c) {
                var e = i + 1
                while e < n, digit(b[e]) || letter(b[e]) || b[e] == 46 && e + 1 < n && digit(b[e + 1]) { e += 1 }
                out.append((i..<e, .number)); i = e
            } else if letter(c) {
                var e = i + 1
                while e < n, letter(b[e]) || digit(b[e]) { e += 1 }
                if own.contains(String(decoding: b[i..<e], as: UTF8.self)) { out.append((i..<e, .word)) }
                else if e < n, b[e] == 40 || (config && b[e] == 58) || (config && language == "toml" && b[e...].prefix(3).contains(61)) { out.append((i..<e, .name)) }
                i = e
            } else {
                i += 1
            }
        }
        return out
    }

    nonisolated(unsafe) private static let cache: NSCache<NSString, Box> = {
        let c = NSCache<NSString, Box>()
        c.countLimit = 400
        return c
    }()
    private final class Box {
        let s: AttributedString
        init(_ s: AttributedString) { self.s = s }
    }

    static func text(_ s: String, _ language: String) -> AttributedString {
        guard knows(language), s.utf8.count < 60_000 else { return AttributedString(s) }
        let k = (language + "\n" + s) as NSString
        if let b = cache.object(forKey: k) { return b.s }
        var a = AttributedString()
        let u = s.utf8
        var at = u.startIndex, done = 0
        func piece(_ to: Int) -> String {
            let e = u.index(at, offsetBy: to - done)
            defer { at = e; done = to }
            return String(s[at..<e])
        }
        for (r, m) in marks(s, language) {
            if r.lowerBound > done { a += AttributedString(piece(r.lowerBound)) }
            var p = AttributedString(piece(r.upperBound))
            switch m {
            case .word: p.inlinePresentationIntent = .stronglyEmphasized
            case .comment: p.foregroundColor = .secondary
            case .string, .number, .name: break
            }
            a += p
        }
        if done < u.count { a += AttributedString(piece(u.count)) }
        cache.setObject(Box(a), forKey: k)
        return a
    }
}
