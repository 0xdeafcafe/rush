import UserNotifications

/// Opens what a machine sealed for this phone before a notification is
/// shown: Apple only ever saw "An agent has news for you."
final class NotificationService: UNNotificationServiceExtension {
    private var shown: (UNNotificationContent) -> Void = { _ in }
    private var content: UNNotificationContent?

    override func didReceive(_ request: UNNotificationRequest, withContentHandler done: @escaping (UNNotificationContent) -> Void) {
        shown = done
        content = request.content
        if let c = request.content.mutableCopy() as? UNMutableNotificationContent, let s = c.userInfo["sealed"] as? String,
            let (account, n) = Seal.open(s)
        {
            c.title = n["title"] ?? c.title
            c.body = n["body"] ?? c.body
            c.threadIdentifier = n["tag"] ?? ""
            var info: [String: String] = ["account": account]
            for k in ["machine", "session", "about"] { info[k] = n[k] }
            c.userInfo = info
            if info["session"] != nil { c.categoryIdentifier = info["about"] == "finished" ? "finished" : "news" }
            if info["about"] == "needs you" { c.interruptionLevel = .timeSensitive }
            content = c
        }
        shown(content ?? request.content)
    }

    override func serviceExtensionTimeWillExpire() {
        if let content { shown(content) }
    }
}
