import Foundation
import UIKit

/// What went wrong talking to serve, in words the screens can show.
enum RushError: LocalizedError, Equatable {
    /// The device was unpaired, or its token is no longer good.
    case signedOut
    /// serve answered with an error of its own.
    case server(Int, String)
    /// serve couldn't be reached at all.
    case unreachable(host: String, reason: String)
    case badAnswer

    var errorDescription: String? {
        switch self {
        case .signedOut:
            "This phone isn't paired with that machine any more. Pair it again from Settings › Remote in rush."
        case .server(_, let m): m
        case .unreachable(let host, let reason):
            host.hasSuffix(".ts.net")
                ? "Can't reach \(host). Is Tailscale connected on this phone, and is rush serve running on the Mac?"
                : "Can't reach \(host): \(reason)"
        case .badAnswer: "serve sent something this app couldn't read."
        }
    }
}

/// A picture as a send carries it: its type and its bytes in base64.
struct Picture: Sendable, Hashable, Identifiable {
    let id = UUID()
    let type: String
    let data: String
    /// Small, to show by the box.
    let thumb: UIImage?

    static func == (a: Picture, b: Picture) -> Bool { a.id == b.id }
    func hash(into h: inout Hasher) { h.combine(id) }
    var json: JSON { ["type": .string(type), "data": .string(data)] }
}

/// One machine's API, through the serve this phone paired with: the
/// machine itself, or a peer of it through the hub's /m/<name> proxy.
/// Requests carry the device token as the cookie the web app gets, so
/// serve treats the app as the device it paired as. Writes are sent once
/// and never retried (docs/remote.md: ops have no acknowledgement).
struct RushClient: Sendable {
    let account: Account
    /// The peer to reach through the hub, or "" for serve itself.
    var peer: String = ""

    /// What the device is, for the name serve gives it ("iPhone · Rush
    /// app"); the app sets it at launch from UIKit's idiom.
    nonisolated(unsafe) static var deviceWord = "iPhone"

    static var userAgent: String {
        let v = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "1"
        return "RushApp/\(v) (\(deviceWord))"
    }

    static let session: URLSession = {
        let c = URLSessionConfiguration.default
        c.httpShouldSetCookies = false
        c.httpCookieAcceptPolicy = .never
        c.timeoutIntervalForRequest = 20
        c.waitsForConnectivity = false
        c.urlCache = nil
        c.httpAdditionalHeaders = ["User-Agent": userAgent]
        return URLSession(configuration: c)
    }()

    /// Streams stay open: serve sends a keepalive every 15s.
    static let streaming: URLSession = {
        let c = URLSessionConfiguration.default
        c.httpShouldSetCookies = false
        c.httpCookieAcceptPolicy = .never
        c.timeoutIntervalForRequest = 40
        c.timeoutIntervalForResource = 24 * 3600
        c.httpAdditionalHeaders = ["User-Agent": userAgent]
        return URLSession(configuration: c)
    }()

    func url(_ path: String) -> URL {
        let prefix = peer.isEmpty ? "" : "/m/" + (peer.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? peer)
        var s = account.base.absoluteString
        while s.hasSuffix("/") { s.removeLast() }
        return URL(string: s + prefix + "/api" + path)!
    }

    func request(_ path: String, method: String = "GET", body: JSON? = nil) throws -> URLRequest {
        var r = URLRequest(url: url(path))
        r.httpMethod = method
        r.setValue("rush_token=\(account.token)", forHTTPHeaderField: "Cookie")
        if let body {
            r.setValue("application/json", forHTTPHeaderField: "Content-Type")
            r.httpBody = try body.encoded()
        }
        return r
    }

    func get(_ path: String) async throws -> JSON {
        try await send(try request(path))
    }

    @discardableResult
    func post(_ path: String, _ body: JSON) async throws -> JSON {
        try await send(try request(path, method: "POST", body: body))
    }

    private func send(_ r: URLRequest) async throws -> JSON {
        let data = try await raw(r)
        return data.isEmpty ? .null : (try? JSON.parse(data)) ?? .null
    }

    /// Something that isn't JSON: a picture, a file.
    func data(_ path: String) async throws -> Data {
        var r = try request(path)
        r.timeoutInterval = 60
        return try await raw(r)
    }

    private func raw(_ r: URLRequest) async throws -> Data {
        let (data, resp): (Data, URLResponse)
        do {
            (data, resp) = try await Self.session.data(for: r)
        } catch let e as URLError where e.code != .cancelled {
            throw RushError.unreachable(host: account.base.host() ?? "", reason: e.localizedDescription)
        }
        try Self.check(resp, data)
        return data
    }

    static func check(_ resp: URLResponse, _ data: Data) throws {
        guard let h = resp as? HTTPURLResponse else { throw RushError.badAnswer }
        if h.statusCode == 401 { throw RushError.signedOut }
        if !(200..<300).contains(h.statusCode) {
            let msg = (try? JSON.parse(data))?["error"].string.nonEmpty
                ?? String(data: data, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                ?? HTTPURLResponse.localizedString(forStatusCode: h.statusCode)
            throw RushError.server(h.statusCode, msg)
        }
    }

    // MARK: the API

    /// The peers this serve reaches, by name; itself left out.
    func peers() async throws -> [String] {
        try await get("/machines").array.filter { !$0["self"].bool }.map { $0["name"].string }
    }

    var machineName: String { peer.isEmpty ? account.name : peer }

    /// The list once: the first thing its stream says, or from a serve with
    /// no stream, all of it.
    func sessions() async throws -> [Session] {
        do {
            for try await batch in events(Self.rows) {
                for f in batch {
                    let o = (try? JSONSerialization.jsonObject(with: f.data)) as? [String: Any]
                    if let l = o?["rows"] ?? o?["sessions"] { return read(l) }
                }
            }
        } catch RushError.server(404, _) {}
        return read(try JSONSerialization.jsonObject(with: try await raw(try request("/sessions"))))
    }

    /// The list's stream: slim rows, then what changes (rows.rs). An older
    /// serve doesn't know rows=1, and sends all it has each time.
    static let rows = "/sessions/stream?rows=1"

    func read(_ l: Any?) -> [Session] {
        (l as? [Any] ?? []).compactMap { $0 as? [String: Any] }
            .map { Session(fields: $0, machine: machineName, account: account.id) }
    }

    func op(_ id: String, _ body: JSON) async throws {
        try await post("/sessions/\(escape(id))/op", body)
    }

    func escape(_ s: String) -> String {
        s.addingPercentEncoding(withAllowedCharacters: .alphanumerics.union(.init(charactersIn: "-._~"))) ?? s
    }

    /// Server-Sent Events from path, in batches as they arrive. lastID is
    /// the checkpoint to resume from (Last-Event-ID). The stream ends when
    /// serve closes it or the task is cancelled.
    func events(_ path: String, lastID: String? = nil) -> AsyncThrowingStream<[SSEFrame], Error> {
        AsyncThrowingStream { cont in
            do {
                var r = try request(path)
                r.setValue("text/event-stream", forHTTPHeaderField: "Accept")
                r.cachePolicy = .reloadIgnoringLocalCacheData
                if let lastID, !lastID.isEmpty { r.setValue(lastID, forHTTPHeaderField: "Last-Event-ID") }
                let t = Self.streaming.dataTask(with: r)
                t.delegate = StreamReader(host: account.base.host() ?? "", out: cont)
                cont.onTermination = { _ in t.cancel() }
                t.resume()
            } catch {
                cont.finish(throwing: error)
            }
        }
    }
}

/// Hands on a stream's frames as chunks of it arrive. (URLSession's
/// AsyncBytes gives a byte at a time, slow over megabytes.)
private final class StreamReader: NSObject, URLSessionDataDelegate, @unchecked Sendable {
    // URLSession calls a task's delegate one call at a time.
    private let host: String
    private let out: AsyncThrowingStream<[SSEFrame], Error>.Continuation
    private var parser = SSEParser()
    private var failed: HTTPURLResponse?
    private var body = Data()

    init(host: String, out: AsyncThrowingStream<[SSEFrame], Error>.Continuation) {
        self.host = host
        self.out = out
    }

    func urlSession(_ s: URLSession, dataTask: URLSessionDataTask, didReceive r: URLResponse,
                    completionHandler done: @escaping (URLSession.ResponseDisposition) -> Void) {
        if let h = r as? HTTPURLResponse, h.statusCode != 200 { failed = h } else { out.yield([]) }
        done(.allow)
    }

    func urlSession(_ s: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        if failed != nil {
            if body.count < 4096 { body.append(data) }
            return
        }
        let got = parser.feed(data)
        if !got.isEmpty { out.yield(got) }
    }

    func urlSession(_ s: URLSession, task: URLSessionTask, didCompleteWithError e: Error?) {
        if let failed {
            do { try RushClient.check(failed, body) } catch { return out.finish(throwing: error) }
        }
        if let e = e as? URLError {
            return out.finish(throwing: e.code == .cancelled
                ? CancellationError() : RushError.unreachable(host: host, reason: e.localizedDescription))
        }
        out.finish(throwing: e)
    }
}

/// One Server-Sent Events message, its data not yet read.
struct SSEFrame: Sendable {
    var id: String?
    var data: Data

    var json: JSON { (try? JSON.parse(data)) ?? .null }

    /// A session event's type, told from its first or last bytes (serve
    /// writes "t" at either end) without reading the event. Most of a
    /// replay is types the app never draws, megabytes of them.
    var type: String? {
        let open = Data("{\"t\":\"".utf8), key = Data("\"t\":\"".utf8)
        if data.starts(with: open) {
            let rest = data.dropFirst(open.count).prefix(40)
            return rest.firstIndex(of: 0x22).map { String(decoding: rest[..<$0], as: UTF8.self) }
        }
        let end = data.suffix(48)
        guard let r = end.range(of: key, options: .backwards), end.hasSuffix(Data("\"}".utf8)) else { return nil }
        return String(decoding: end[r.upperBound...].dropLast(2), as: UTF8.self)
    }
}

private extension Data {
    func hasSuffix(_ d: Data) -> Bool { suffix(d.count) == d }
}

/// Reads an event stream from chunks that break anywhere.
struct SSEParser {
    private var buffer = Data()
    private var id: String?
    private var data = Data()
    private var hasData = false

    mutating func feed(_ chunk: Data) -> [SSEFrame] {
        // Only the new chunk is searched: a list is one line of megabytes.
        var out: [SSEFrame] = []
        var from = chunk.startIndex
        while let nl = chunk[from...].firstIndex(of: 0x0A) {
            if buffer.isEmpty {
                line(chunk[from..<nl], &out)
            } else {
                buffer.append(chunk[from..<nl])
                let l = buffer
                buffer = Data()
                line(l, &out)
            }
            from = chunk.index(after: nl)
        }
        if from < chunk.endIndex { buffer.append(chunk[from...]) }
        return out
    }

    private mutating func line(_ l: Data, _ out: inout [SSEFrame]) {
        var l = l
        if l.last == 0x0D { l = l.dropLast() }
        if l.isEmpty {
            if hasData { out.append(SSEFrame(id: id, data: data)) }
            data = Data()
            hasData = false
            id = nil
        } else if let v = value(l, "data:") {
            if hasData { data.append(0x0A) }
            data.append(v)
            hasData = true
        } else if let v = value(l, "id:") {
            id = String(decoding: v, as: UTF8.self)
        }
    }

    private func value(_ l: Data, _ field: String) -> Data? {
        guard l.starts(with: field.utf8) else { return nil }
        let v = l.dropFirst(field.utf8.count)
        return v.first == 0x20 ? v.dropFirst() : v
    }
}

/// Pairing: the QR code rush shows (Settings › Remote › Pair a device) is
/// the web app's address with the one-time code after #pair=. The app
/// takes the address and code apart and trades the code for a device
/// token at /api/login, as the web app does (pair.rs).
enum Pairing {
    struct Link: Equatable, Sendable {
        var base: URL
        var code: String
    }

    /// The address and code in what a QR code or a link holds: the web
    /// app's https://host:port/#pair=CODE, or rush://pair?url=…&code=….
    static func parse(_ text: String) -> Link? {
        let s = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let u = URLComponents(string: s) else { return nil }
        if u.scheme == "rush" {
            let q = u.queryItems ?? []
            guard let base = q.first(where: { $0.name == "url" })?.value.flatMap(URL.init(string:)),
                let code = q.first(where: { $0.name == "code" })?.value, !code.isEmpty
            else { return nil }
            return Link(base: base, code: code)
        }
        guard let frag = u.fragment, frag.hasPrefix("pair="), u.scheme == "https" || u.scheme == "http" else { return nil }
        let code = String(frag.dropFirst(5))
        var b = u
        b.fragment = nil
        b.query = nil
        guard !code.isEmpty, let base = b.url else { return nil }
        return Link(base: base, code: code)
    }

    /// An address as typed: a bare tailnet name gets https and serve's
    /// tailnet port.
    static func base(typed: String) -> URL? {
        var s = typed.trimmingCharacters(in: .whitespacesAndNewlines)
        if s.isEmpty { return nil }
        if !s.contains("://") {
            s = "https://" + s
            if let u = URLComponents(string: s), u.port == nil, u.host?.hasSuffix(".ts.net") == true {
                s += ":8443"
            }
        }
        return URL(string: s)
    }

    /// Trades a code (or the machine's token) for this device's own token.
    static func signIn(base: URL, code: String) async throws -> Account {
        var s = base.absoluteString
        while s.hasSuffix("/") { s.removeLast() }
        var r = URLRequest(url: URL(string: s + "/api/login")!)
        r.httpMethod = "POST"
        r.setValue("application/json", forHTTPHeaderField: "Content-Type")
        let c = code.trimmingCharacters(in: .whitespacesAndNewlines)
        // A machine's token is 64 hex characters; a code is 8 letters.
        let body: JSON = c.count > 20 ? ["token": .string(c)] : ["code": .string(c)]
        r.httpBody = try body.encoded()
        let (data, resp): (Data, URLResponse)
        do {
            (data, resp) = try await RushClient.session.data(for: r)
        } catch let e as URLError {
            throw RushError.unreachable(host: base.host() ?? "", reason: e.localizedDescription)
        }
        guard let h = resp as? HTTPURLResponse else { throw RushError.badAnswer }
        if h.statusCode == 401 {
            throw RushError.server(401, "That code has been used or has run out. Show a new one in rush: Settings › Remote › Pair a device.")
        }
        try RushClient.check(resp, data)
        guard let token = cookie(h, named: "rush_token") else { throw RushError.badAnswer }
        let name = (try? JSON.parse(data))?["name"].string.nonEmpty ?? base.host() ?? "Mac"
        return Account(name: name, base: URL(string: s)!, token: token)
    }

    static func cookie(_ h: HTTPURLResponse, named name: String) -> String? {
        for (k, v) in h.allHeaderFields {
            guard (k as? String)?.lowercased() == "set-cookie", let v = v as? String else { continue }
            for part in v.components(separatedBy: ";") {
                let kv = part.trimmingCharacters(in: .whitespaces)
                if kv.hasPrefix(name + "=") { return String(kv.dropFirst(name.count + 1)) }
            }
        }
        return nil
    }
}
