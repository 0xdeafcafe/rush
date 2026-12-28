import CryptoKit
import Foundation
import Security

/// The keys notifications are sealed with: one for each paired machine,
/// made here and told only to it, so Apple, which passes them on, can't
/// read them. The app and its notification extension share them, on this
/// phone only.
enum Seal {
    private static let service = "red.forbes.rush.seal"

    /// The account's key, made the first time it's asked for.
    static func key(_ account: UUID) -> Data? {
        if let k = all()[account.uuidString] { return k }
        let k = SymmetricKey(size: .bits256).withUnsafeBytes { Data($0) }
        var item = query
        item[kSecAttrAccount as String] = account.uuidString
        item[kSecValueData as String] = k
        // A notification comes with the phone locked.
        item[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        return SecItemAdd(item as CFDictionary, nil) == errSecSuccess ? k : nil
    }

    static func forget(_ account: UUID) {
        var q = query
        q[kSecAttrAccount as String] = account.uuidString
        SecItemDelete(q as CFDictionary)
    }

    /// What a machine sealed, and which: the one whose key opens it.
    static func open(_ sealed: String) -> (account: String, note: [String: String])? {
        guard let d = Data(base64Encoded: sealed), let box = try? AES.GCM.SealedBox(combined: d) else { return nil }
        return open(box, all())
    }

    static func open(_ box: AES.GCM.SealedBox, _ keys: [String: Data]) -> (account: String, note: [String: String])? {
        for (a, k) in keys {
            if let p = try? AES.GCM.open(box, using: SymmetricKey(data: k)),
                let o = (try? JSONSerialization.jsonObject(with: p)) as? [String: String] { return (a, o) }
        }
        return nil
    }

    private static func all() -> [String: Data] {
        var q = query
        q[kSecMatchLimit as String] = kSecMatchLimitAll
        q[kSecReturnAttributes as String] = true
        q[kSecReturnData as String] = true
        var out: CFTypeRef?
        guard SecItemCopyMatching(q as CFDictionary, &out) == errSecSuccess, let l = out as? [[String: Any]] else { return [:] }
        return Dictionary(l.compactMap { i in
            guard let a = i[kSecAttrAccount as String] as? String, let d = i[kSecValueData as String] as? Data else { return nil }
            return (a, d)
        }, uniquingKeysWith: { $1 })
    }

    private static var query: [String: Any] {
        var q: [String: Any] = [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service]
        // The team's id is in front of the shared group's name; both
        // Info.plists have it from the build.
        if let g = Bundle.main.object(forInfoDictionaryKey: "RushSharedKeychain") as? String, !g.hasPrefix(".") {
            q[kSecAttrAccessGroup as String] = g
        }
        return q
    }
}
