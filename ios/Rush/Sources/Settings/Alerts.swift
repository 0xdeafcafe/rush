import BackgroundTasks
import Foundation
import UserNotifications

/// Local alerts when an agent needs you. serve's own push is Web Push for
/// the browser app; a native app would need APNs, which serve doesn't
/// send. Instead the app asks iOS for background refreshes and, in each,
/// reads every paired machine's list: a session newly blocked gets one
/// notice naming the agent, never what it asked (as serve's push does).
enum Alerts {
    static let refreshID = "red.forbes.rush.app.refresh"
    private static let key = "alerts"
    private static let seenKey = "alerted"

    static var enabled: Bool { UserDefaults.standard.bool(forKey: key) }

    static func register() {
        UNUserNotificationCenter.current().delegate = Delegate.shared
    }

    /// Turns alerts on (asking for permission) or off; what they are now.
    static func setEnabled(_ on: Bool) async -> Bool {
        guard on else {
            UserDefaults.standard.set(false, forKey: key)
            BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: refreshID)
            return false
        }
        let ok = (try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound, .badge])) ?? false
        UserDefaults.standard.set(ok, forKey: key)
        if ok { schedule() }
        return ok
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
        for a in AccountStore.load() {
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
            c.userInfo = ["machine": s.machine, "id": s.id]
            c.interruptionLevel = .timeSensitive
            try? await UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: s.key, content: c, trigger: nil))
        }
        if !now.isEmpty { try? await UNUserNotificationCenter.current().setBadgeCount(now.count) }
    }

    final class Delegate: NSObject, UNUserNotificationCenterDelegate, Sendable {
        static let shared = Delegate()

        func userNotificationCenter(
            _ center: UNUserNotificationCenter, willPresent notification: UNNotification
        ) async -> UNNotificationPresentationOptions {
            [.banner, .sound]
        }
    }
}
