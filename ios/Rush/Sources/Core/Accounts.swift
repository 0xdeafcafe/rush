import Foundation
import Security

/// A machine this phone is paired with: where its rush serve is reached and
/// the device token serve gave this phone when it paired (the web app's
/// sign-in cookie). Never the machine's own token.
struct Account: Codable, Identifiable, Hashable, Sendable {
    var id: UUID = UUID()
    /// The machine's name, as serve says it at sign-in.
    var name: String
    /// rush serve's address: its tailnet name over HTTPS, as the pairing
    /// QR code carries it (https://mac.tailnet.ts.net:8443).
    var base: URL
    /// This device's token, sent as the rush_token cookie.
    var token: String
    /// This device's id on that machine, once serve has said it.
    var deviceID: String = ""
    var added: Date = .now
}

/// The paired machines, kept in the Keychain. With iCloud sync on they are
/// synchronizable items, so every iPhone, iPad and Mac signed in to the same
/// Apple Account gets them through iCloud Keychain: pair once, open Rush
/// anywhere. Off, they stay on this device only.
enum AccountStore {
    static let service = "red.forbes.rush.accounts"
    private static let syncKey = "iCloudSync"

    static var syncsWithICloud: Bool {
        get { UserDefaults.standard.object(forKey: syncKey) as? Bool ?? true }
        set { UserDefaults.standard.set(newValue, forKey: syncKey) }
    }

    static func load() -> [Account] {
        let q: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrSynchronizable as String: kSecAttrSynchronizableAny,
            kSecMatchLimit as String: kSecMatchLimitAll,
            kSecReturnData as String: true,
        ]
        var out: CFTypeRef?
        guard SecItemCopyMatching(q as CFDictionary, &out) == errSecSuccess,
            let items = out as? [Data]
        else { return [] }
        let dec = JSONDecoder()
        var seen = Set<UUID>()
        return items.compactMap { try? dec.decode(Account.self, from: $0) }
            .filter { seen.insert($0.id).inserted }
            .sorted { $0.added < $1.added }
    }

    static func save(_ a: Account) {
        delete(a.id)
        guard let data = try? JSONEncoder().encode(a) else { return }
        var item: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: a.id.uuidString,
            kSecAttrLabel as String: "Rush · \(a.name)",
            kSecValueData as String: data,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlock,
        ]
        if syncsWithICloud {
            item[kSecAttrSynchronizable as String] = kCFBooleanTrue
            if SecItemAdd(item as CFDictionary, nil) == errSecSuccess { return }
            // No iCloud Keychain here (a simulator, a device signed out):
            // keep it on this device.
            item[kSecAttrSynchronizable as String] = kCFBooleanFalse
        }
        SecItemAdd(item as CFDictionary, nil)
    }

    static func delete(_ id: UUID) {
        let q: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: id.uuidString,
            kSecAttrSynchronizable as String: kSecAttrSynchronizableAny,
        ]
        SecItemDelete(q as CFDictionary)
    }

    /// Writes every account again under the current sync choice.
    static func resave(_ all: [Account]) {
        all.forEach(save)
    }
}
