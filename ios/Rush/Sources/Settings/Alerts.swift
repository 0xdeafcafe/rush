import BackgroundTasks
import Foundation
import UIKit
import UserNotifications

/// Tells you when an agent needs you or has finished. A machine with a
/// push key (rush remote apns) says so at once, through Apple, sealed so
/// only this phone reads it. For the others the app asks iOS for
/// background refreshes and reads their lists in each: one notice for a
/// session newly blocked, naming the agent, never what it asked.
enum Alerts {
    static let refreshID = "red.forbes.rush.app.refresh"
    private static let key = "alerts"
    private static let seenKey = "alerted"
    private static let pushKey = "pushing"

    static var enabled: Bool { UserDefaults.standard.bool(forKey: key) }

    /// The accounts whose machine tells this phone itself.
    static var pushing: Set<String> { Set(UserDefaults.standard.stringArray(forKey: pushKey) ?? []) }

    @MainActor static func register() {
        let c = UNUserNotificationCenter.current()
        c.delegate = Delegate.shared
        // Not from a locked phone in someone else's hands.
        let reply = UNTextInputNotificationAction(
            identifier: "reply", title: "Reply", options: .authenticationRequired, icon: UNNotificationActionIcon(systemImageName: "arrowshape.turn.up.left"),
            textInputButtonTitle: "Send", textInputPlaceholder: "Message")
        let read = UNNotificationAction(identifier: "read", title: "Mark as Read", options: [], icon: UNNotificationActionIcon(systemImageName: "envelope.open"))
        c.setNotificationCategories([
            UNNotificationCategory(identifier: "finished", actions: [reply, read], intentIdentifiers: []),
            UNNotificationCategory(identifier: "news", actions: [reply], intentIdentifiers: []),
        ])
        if enabled { UIApplication.shared.registerForRemoteNotifications() }
    }

    /// Turns alerts on (asking for permission) or off; what they are now.
    @MainActor static func setEnabled(_ on: Bool) async -> Bool {
        guard on else {
            UserDefaults.standard.set(false, forKey: key)
            UserDefaults.standard.removeObject(forKey: pushKey)
            BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: refreshID)
            // Apple then tells the machines this phone is gone.
            UIApplication.shared.unregisterForRemoteNotifications()
            return false
        }
        let ok = (try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound, .badge])) ?? false
        UserDefaults.standard.set(ok, forKey: key)
        if ok {
            schedule()
            UIApplication.shared.registerForRemoteNotifications()
        }
        return ok
    }

    /// Gives every paired machine that can push this phone's address.
    static func subscribe(_ token: Data) async {
        guard enabled else { return }
        let hex = token.map { String(format: "%02x", $0) }.joined()
        var on = pushing
        for a in AccountStore.load() {
            let c = RushClient(account: a)
            guard let v = try? await c.get("/push") else { continue }
            guard v["phones"].bool, let k = Seal.key(a.id),
                (try? await c.post("/push", ["phone": ["token": .string(hex), "sandbox": .bool(sandbox), "seal": .string(k.base64EncodedString())]])) != nil
            else {
                on.remove(a.id.uuidString)
                continue
            }
            on.insert(a.id.uuidString)
        }
        UserDefaults.standard.set(Array(on), forKey: pushKey)
    }

    /// Whether Apple takes this build's notifications at its test address:
    /// one put here from Xcode. The App Store's has no profile in it.
    private static var sandbox: Bool {
        guard let u = Bundle.main.url(forResource: "embedded", withExtension: "mobileprovision"),
            let d = try? Data(contentsOf: u), let s = String(data: d, encoding: .isoLatin1),
            let k = s.range(of: "<key>aps-environment</key>")
        else { return false }
        return s[k.upperBound...].prefix(80).contains("development")
    }

    static func schedule() {
        guard enabled else { return }
        let r = BGAppRefreshTaskRequest(identifier: refreshID)
        r.earliestBeginDate = Date(timeIntervalSinceNow: 15 * 60)
        try? BGTaskScheduler.shared.submit(r)
    }

    /// What was blocked when the app went away, so only what's new since
    /// then is told.
    static func remember(_ sessions: [Session]) {
        var seen = UserDefaults.standard.stringArray(forKey: seenKey) ?? []
        seen += sessions.filter { $0.state == .blocked }.map { "\($0.account?.uuidString ?? "")/\($0.machine)/\($0.id)" }
        UserDefaults.standard.set(Array(Set(seen)), forKey: seenKey)
    }

    static func badge(_ n: Int) {
        guard enabled else { return }
        UNUserNotificationCenter.current().setBadgeCount(n)
    }

    static func clearDelivered() {
        UNUserNotificationCenter.current().removeAllDeliveredNotifications()
        UNUserNotificationCenter.current().setBadgeCount(0)
    }

    /// One look at every paired machine.
    static func check() async {
        schedule()
        guard enabled else { return }
        let old = Set(UserDefaults.standard.stringArray(forKey: seenKey) ?? [])
        var now: Set<String> = []
        var fresh: [(Session, String)] = []
        let told = pushing
        for a in AccountStore.load() where !told.contains(a.id.uuidString) {
            guard let l = try? await RushClient(account: a).sessions() else {
                // Out of reach: keep what was known, so it isn't told again.
                now.formUnion(old.filter { $0.hasPrefix(a.id.uuidString) })
                continue
            }
            for s in l where s.state == .blocked {
                let k = "\(a.id)/\(s.machine)/\(s.id)"
                now.insert(k)
                if !old.contains(k) { fresh.append((s, a.name)) }
            }
        }
        UserDefaults.standard.set(Array(now), forKey: seenKey)
        for (s, machine) in fresh {
            let c = UNMutableNotificationContent()
            c.title = s.name
            c.subtitle = machine
            c.body = "\(s.agentName) \(s.needs == "approval" ? "is asking to go ahead" : s.needs == "answer" ? "has a question" : "needs you")."
            c.sound = .default
            c.threadIdentifier = machine
            c.userInfo = ["machine": s.machine, "session": s.id, "account": s.account?.uuidString ?? ""]
            c.categoryIdentifier = "news"
            c.interruptionLevel = .timeSensitive
            try? await UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: s.key, content: c, trigger: nil))
        }
        if !now.isEmpty { try? await UNUserNotificationCenter.current().setBadgeCount(now.count) }
    }

    /// What a notification is about, and what to do with it.
    struct Tap: Equatable, Sendable {
        let account: String
        let machine: String
        let session: String

        init?(_ i: [AnyHashable: Any]) {
            guard let s = i["session"] as? String, !s.isEmpty else { return nil }
            session = s
            machine = i["machine"] as? String ?? ""
            account = i["account"] as? String ?? ""
        }
    }

    @MainActor @Observable
    final class Tapped {
        static let shared = Tapped()
        /// One to open, until the app has.
        var tap: Tap?
    }

    final class Delegate: NSObject, UNUserNotificationCenterDelegate, Sendable {
        static let shared = Delegate()

        func userNotificationCenter(
            _ center: UNUserNotificationCenter, willPresent notification: UNNotification
        ) async -> UNNotificationPresentationOptions {
            [.banner, .sound]
        }

        func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive r: UNNotificationResponse) async {
            guard let t = Tap(r.notification.request.content.userInfo) else { return }
            switch r.actionIdentifier {
            case "reply": await say((r as? UNTextInputNotificationResponse)?.userText ?? "", t)
            case "read": try? await client(t)?.op(t.session, ["op": "seen"])
            case UNNotificationDefaultActionIdentifier: await MainActor.run { Tapped.shared.tap = t }
            default: break
            }
        }

        private func client(_ t: Tap) -> RushClient? {
            AccountStore.load().first { $0.id.uuidString == t.account }
                .map { RushClient(account: $0, peer: t.machine == $0.name ? "" : t.machine) }
        }

        /// Sends what you wrote; one that didn't go is said, with your words.
        private func say(_ text: String, _ t: Tap) async {
            let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !text.isEmpty else { return }
            do {
                guard let c = client(t) else { throw RushError.signedOut }
                try await c.op(t.session, ["op": "send", "text": .string(text)])
            } catch {
                let c = UNMutableNotificationContent()
                c.title = "Your reply may not have been sent"
                c.body = "\(error.localizedDescription)\n“\(text)”"
                c.userInfo = ["account": t.account, "machine": t.machine, "session": t.session]
                try? await UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: UUID().uuidString, content: c, trigger: nil))
            }
        }
    }
}
