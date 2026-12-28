import SwiftUI
import UIKit

@main
struct RushApp: App {
    @UIApplicationDelegateAdaptor(Starter.self) private var starter
    @State private var app = AppModel()
    @Environment(\.scenePhase) private var phase

    init() {
        RushClient.deviceWord = UIDevice.current.userInterfaceIdiom == .pad ? "iPad" : "iPhone"
        Rush.dress()
    }

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(app)
                .onOpenURL { url in
                    if let l = Pairing.parse(url.absoluteString) { app.pendingPair = l }
                }
                .onContinueUserActivity(NSUserActivityTypeBrowsingWeb) { a in
                    if let u = a.webpageURL, let l = Pairing.parse(u.absoluteString) { app.pendingPair = l }
                }
        }
        .onChange(of: phase) { _, p in
            switch p {
            case .active:
                app.resume()
                Alerts.clearDelivered()
            case .background:
                app.stop()
                Alerts.remember(app.machines.flatMap(\.sessions))
                Alerts.schedule()
                Alerts.badge(app.needsYou)
            default: break
            }
        }
        .backgroundTask(.appRefresh(Alerts.refreshID)) {
            await Alerts.check()
        }
    }
}

/// Told by iOS of this phone's address for notifications.
final class Starter: NSObject, UIApplicationDelegate {
    func application(_: UIApplication, didFinishLaunchingWithOptions _: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        Alerts.register()
        return true
    }

    func application(_: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data) {
        Task { await Alerts.subscribe(token) }
    }
}

struct RootView: View {
    @Environment(AppModel.self) private var app

    var body: some View {
        @Bindable var app = app
        Group {
            if app.accounts.isEmpty {
                NavigationStack { PairView(welcome: true) }
            } else {
                SessionsView()
            }
        }
        .inked()
        .onChange(of: Alerts.Tapped.shared.tap, initial: true) { _, t in
            guard let t else { return }
            Alerts.Tapped.shared.tap = nil
            app.open(t)
        }
        .sheet(item: $app.pendingPair) { l in
            NavigationStack { PairView(link: l) }.inked()
        }
        #if DEBUG
            .preferredColorScheme(ProcessInfo.processInfo.environment["RUSH_DARK"] == nil ? nil : .dark)
            .task { await debugLaunch() }
        #endif
    }

    #if DEBUG
        /// Drives the app from the launch environment, for screenshots in
        /// the simulator (which has no camera to scan with and no taps from
        /// a script): RUSH_PAIR a pairing link, RUSH_TAB feed or settings, RUSH_OPEN a
        /// session id, RUSH_SHOW one of its screens or a new session,
        /// RUSH_SEARCH what to look for, RUSH_FORGET to start with no machine,
        /// RUSH_DARK for the night colours, RUSH_SNIFF as if the list were pulled,
        /// RUSH_GRAB how many seconds to wait before Rush draws its own window
        /// to Documents/grab.png: never the phone's screen, which may by then
        /// show another app.
        private func debugLaunch() async {
            let env = ProcessInfo.processInfo.environment
            if env["RUSH_FORGET"] != nil { app.accounts.forEach(app.remove) }
            if let l = env["RUSH_PAIR"].flatMap(Pairing.parse), let a = try? await Pairing.signIn(base: l.base, code: l.code) {
                app.add(a)
            }
            if let id = env["RUSH_OPEN"] {
                for _ in 0..<50 where app.session(id) == nil {
                    try? await Task.sleep(for: .milliseconds(100))
                }
                app.openSession = app.session(id)
            }
            if let secs = env["RUSH_GRAB"].flatMap(Double.init) {
                try? await Task.sleep(for: .seconds(secs))
                grab()
            }
        }

        /// Only while Rush is in front, and only what Rush itself draws.
        private func grab() {
            guard let scene = UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene })
                .first(where: { $0.activationState == .foregroundActive }), let window = scene.keyWindow else { return }
            let png = UIGraphicsImageRenderer(bounds: window.bounds).pngData { _ in
                window.drawHierarchy(in: window.bounds, afterScreenUpdates: false)
            }
            try? png.write(to: URL.documentsDirectory.appending(path: "grab.png"))
        }
    #endif
}

extension Pairing.Link: Identifiable {
    var id: String { base.absoluteString + code }
}
