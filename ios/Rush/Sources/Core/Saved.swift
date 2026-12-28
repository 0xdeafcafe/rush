import CryptoKit
import Foundation

/// What the app last saw, kept on this device so it opens with something
/// to read and stays useful out of reach. In Caches: iOS may clear it, it's
/// never backed up, and forgetting a machine deletes its part.
enum Saved {
    private static let root = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
        .appending(path: "rush", directoryHint: .isDirectory)

    private static func file(_ account: UUID, _ kind: String, _ key: String) -> URL {
        // Hashed: a machine's or session's name isn't always a file name.
        let h = SHA256.hash(data: Data(key.utf8)).prefix(12).map { String(format: "%02x", $0) }.joined()
        return root.appending(path: "\(account.uuidString)/\(kind)/\(h).json")
    }

    static func read(_ account: UUID, _ kind: String, _ key: String) -> [String: Any]? {
        guard let d = try? Data(contentsOf: file(account, kind, key)) else { return nil }
        return (try? JSONSerialization.jsonObject(with: d)) as? [String: Any]
    }

    static func write(_ v: [String: Any], _ account: UUID, _ kind: String, _ key: String, keep: Int = 80) {
        let f = file(account, kind, key)
        let dir = f.deletingLastPathComponent()
        guard let d = try? JSONSerialization.data(withJSONObject: v) else { return }
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try? d.write(to: f, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        prune(dir, keep: keep)
    }

    /// Pictures already fetched, by what they are.
    static func blob(_ account: UUID, _ key: String, in kind: String = "pictures") -> Data? {
        try? Data(contentsOf: file(account, kind, key))
    }

    static func keep(_ d: Data, _ account: UUID, _ key: String, in kind: String = "pictures", most: Int = 150) {
        let f = file(account, kind, key), dir = f.deletingLastPathComponent()
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try? d.write(to: f, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        prune(dir, keep: most)
    }

    static func forget(_ account: UUID) {
        try? FileManager.default.removeItem(at: root.appending(path: account.uuidString))
    }

    private static func prune(_ dir: URL, keep: Int) {
        let k: Set<URLResourceKey> = [.contentModificationDateKey]
        guard let l = try? FileManager.default.contentsOfDirectory(at: dir, includingPropertiesForKeys: Array(k)), l.count > keep
        else { return }
        let old = l.map { ($0, (try? $0.resourceValues(forKeys: k).contentModificationDate) ?? .distantPast) }
            .sorted { $0.1 > $1.1 }.dropFirst(keep)
        for (u, _) in old { try? FileManager.default.removeItem(at: u) }
    }
}
