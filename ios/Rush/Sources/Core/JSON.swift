import Foundation

/// Any JSON value. rush serve's payloads are wide and grow often (a host's
/// info file carries dozens of fields), so the app reads them through this
/// rather than through rigid Codable structs: a field the app doesn't know
/// is ignored, a missing one reads as empty.
enum JSON: Sendable, Hashable {
    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([JSON])
    case object([String: JSON])

    subscript(_ key: String) -> JSON {
        if case .object(let o) = self { return o[key] ?? .null }
        return .null
    }

    subscript(_ index: Int) -> JSON {
        if case .array(let a) = self, a.indices.contains(index) { return a[index] }
        return .null
    }

    var string: String {
        switch self {
        case .string(let s): return s
        case .number(let n): return n == n.rounded() ? String(Int(n)) : String(n)
        case .bool(let b): return b ? "true" : "false"
        default: return ""
        }
    }

    var double: Double {
        switch self {
        case .number(let n): return n
        case .string(let s): return Double(s) ?? 0
        case .bool(let b): return b ? 1 : 0
        default: return 0
        }
    }

    var int: Int { Int(double) }

    var bool: Bool {
        switch self {
        case .bool(let b): return b
        case .number(let n): return n != 0
        case .string(let s): return s == "true"
        default: return false
        }
    }

    var array: [JSON] {
        if case .array(let a) = self { return a }
        return []
    }

    var object: [String: JSON] {
        if case .object(let o) = self { return o }
        return [:]
    }

    var isNull: Bool {
        if case .null = self { return true }
        return false
    }

    /// A Go-style time ("2026-12-21T10:00:00.123456789Z"); nil for the
    /// zero time Go writes for "never".
    var date: Date? { RushTime.parse(string) }

    /// JSONSerialization, not JSONDecoder: trying each case of an enum in
    /// turn throws for every wrong guess, which took seconds on a real
    /// machine's list.
    static func parse(_ data: Data) throws -> JSON {
        JSON(any: try JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed]))
    }

    func encoded() throws -> Data {
        try JSONSerialization.data(withJSONObject: any, options: [.fragmentsAllowed])
    }

    init(any v: Any) {
        switch v {
        case let s as String: self = .string(s)
        case let n as NSNumber:
            self = CFGetTypeID(n) == CFBooleanGetTypeID() ? .bool(n.boolValue) : .number(n.doubleValue)
        case let a as [Any]: self = .array(a.map(JSON.init(any:)))
        case let o as [String: Any]: self = .object(o.mapValues(JSON.init(any:)))
        default: self = .null
        }
    }

    var any: Any {
        switch self {
        case .null: NSNull()
        case .bool(let b): b
        case .number(let n): n == n.rounded() && abs(n) < 1e15 ? Int(n) as Any : n as Any
        case .string(let s): s
        case .array(let a): a.map(\.any)
        case .object(let o): o.mapValues(\.any)
        }
    }
}

extension JSON: ExpressibleByStringLiteral, ExpressibleByBooleanLiteral, ExpressibleByIntegerLiteral,
    ExpressibleByFloatLiteral, ExpressibleByDictionaryLiteral, ExpressibleByArrayLiteral, ExpressibleByNilLiteral
{
    init(stringLiteral v: String) { self = .string(v) }
    init(booleanLiteral v: Bool) { self = .bool(v) }
    init(integerLiteral v: Int) { self = .number(Double(v)) }
    init(floatLiteral v: Double) { self = .number(v) }
    init(dictionaryLiteral elements: (String, JSON)...) {
        self = .object(Dictionary(elements, uniquingKeysWith: { _, b in b }))
    }
    init(arrayLiteral elements: JSON...) { self = .array(elements) }
    init(nilLiteral: ()) { self = .null }
}

/// Times as serve writes them: RFC 3339 with up to nine fractional digits.
/// Read by hand: a list has thousands, and a date formatter takes longer
/// over them than everything else together.
enum RushTime {
    static func parse(_ s: String) -> Date? {
        var s = s
        return s.withUTF8 { b -> Date? in
            func num(_ at: Int, _ n: Int) -> Int? {
                guard at + n <= b.count else { return nil }
                var v = 0
                for i in at..<at + n {
                    guard b[i] >= 48, b[i] <= 57 else { return nil }
                    v = v * 10 + Int(b[i] - 48)
                }
                return v
            }
            guard b.count >= 20, let y = num(0, 4), y > 1, let mo = num(5, 2), let d = num(8, 2),
                let h = num(11, 2), let mi = num(14, 2), let sec = num(17, 2), (1...12).contains(mo)
            else { return nil }
            var i = 19, frac = 0.0, unit = 0.1
            if b[i] == 46 {
                i += 1
                while i < b.count, b[i] >= 48, b[i] <= 57 {
                    frac += Double(b[i] - 48) * unit
                    unit /= 10
                    i += 1
                }
            }
            var off = 0
            guard i < b.count else { return nil }
            if b[i] == 43 || b[i] == 45 {
                guard let oh = num(i + 1, 2), let om = num(i + 4, 2) else { return nil }
                off = (oh * 3600 + om * 60) * (b[i] == 45 ? -1 : 1)
            } else if b[i] != 90, b[i] != 122 {
                return nil
            }
            // Days since 1970 of a civil date (Hinnant's algorithm).
            let yy = mo <= 2 ? y - 1 : y
            let era = yy / 400, yoe = yy - era * 400
            let doy = (153 * (mo + (mo > 2 ? -3 : 9)) + 2) / 5 + d - 1
            let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
            return Date(timeIntervalSince1970: Double(days * 86400 + h * 3600 + mi * 60 + sec - off) + frac)
        }
    }

    static func iso(_ d: Date) -> String {
        d.formatted(Date.ISO8601FormatStyle(includingFractionalSeconds: true))
    }
}
