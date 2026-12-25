import SwiftUI
import UIKit

@main
struct RushApp: App {
    @State private var app = AppModel()
    @Environment(\.scenePhase) private var phase

    init() {
        RushClient.deviceWord = UIDevice.current.userInterfaceIdiom == .pad ? "iPad" : "iPhone"
        Alerts.register()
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
            default: break
            }
        }
        .backgroundTask(.appRefresh(Alerts.refreshID)) {
            await Alerts.check()
        }
    }
}

struct RootView: View {
    @Environment(AppModel.self) private var app
    @State private var tab = "sessions"

    var body: some View {
        @Bindable var app = app
        Group {
            if app.accounts.isEmpty {
                NavigationStack { PairView(welcome: true) }
            } else {
                TabView(selection: $tab) {
                    Tab("Sessions", systemImage: "rectangle.stack", value: "sessions") {
                        SessionsView()
                    }
                    .badge(app.needsYou)
                    Tab("Feed", systemImage: "text.bubble", value: "feed") {
                        FeedView()
                    }
                    Tab("Settings", systemImage: "gearshape", value: "settings") {
                        SettingsView()
                    }
                }
            }
        }
        .sheet(item: $app.pendingPair) { l in
            NavigationStack { PairView(link: l) }
        }
        #if DEBUG
            .task { await debugLaunch() }
        #endif
    }

    #if DEBUG
        /// Drives the app from the launch environment, for screenshots in
        /// the simulator (which has no camera to scan with and no taps from
        /// a script): RUSH_PAIR a pairing link, RUSH_TAB a tab, RUSH_OPEN a
        /// session id, RUSH_FORGET to start with no machine.
        private func debugLaunch() async {
            let env = ProcessInfo.processInfo.environment
            if env["RUSH_FORGET"] != nil { app.accounts.forEach(app.remove) }
            if let l = env["RUSH_PAIR"].flatMap(Pairing.parse), let a = try? await Pairing.signIn(base: l.base, code: l.code) {
                app.add(a)
            }
            if let t = env["RUSH_TAB"] { tab = t }
            if let id = env["RUSH_OPEN"] {
                for _ in 0..<50 where app.session(id) == nil {
                    try? await Task.sleep(for: .milliseconds(100))
                }
                app.openSession = app.session(id)
            }
        }
    #endif
}

extension Pairing.Link: Identifiable {
    var id: String { base.absoluteString + code }
}
