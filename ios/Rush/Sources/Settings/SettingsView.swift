import SwiftUI

/// The paired machines, iCloud sync and alerts.
struct SettingsView: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(AppModel.self) private var app
    @State private var pairing = false
    @State private var sync = AccountStore.syncsWithICloud
    @State private var alerts = Alerts.enabled
    @AppStorage(QuickReplies.key) private var replies = QuickReplies.usual

    /// How each paired machine tells this phone.
    private var how: String {
        let slow = app.accounts.filter { !Alerts.pushing.contains($0.id.uuidString) }.map(\.name)
        if !alerts { return "When an agent needs you, finishes or fails." }
        if slow.isEmpty { return "At once, sealed so that only this phone can read them." }
        return "\(slow.formatted(.list(type: .and))): checked now and then, when iOS allows it. To hear at once, set up a push key there with rush remote apns."
    }

    var body: some View {
        NavigationStack {
            Form {
                Group {
                    Section {
                        ForEach(app.machines) { m in
                            if m.peer.isEmpty {
                                NavigationLink(value: m.id) { MachineRow(machine: m) }
                            } else {
                                MachineRow(machine: m)
                            }
                        }
                        Button("Pair another machine", systemImage: "qrcode.viewfinder") { pairing = true }
                    } header: {
                        Text("Machines")
                    } footer: {
                        Text("Sessions run on your machines, not on this phone. Keep Tailscale connected to reach them.")
                    }

                    Section {
                        Toggle("Notifications", isOn: $alerts)
                            .onChange(of: alerts) { _, v in Task { alerts = await Alerts.setEnabled(v) } }
                    } footer: {
                        Text(how)
                    }

                    Section {
                        TextField("One on each line", text: $replies, axis: .vertical).lineLimit(2...8)
                    } header: {
                        Text("Quick Replies")
                    } footer: {
                        Text("Buttons over the message box when an agent ends with a question. One on each line.")
                    }

                    Section {
                        Toggle("Sync with iCloud Keychain", isOn: $sync)
                            .onChange(of: sync) { _, v in
                                AccountStore.syncsWithICloud = v
                                AccountStore.resave(app.accounts)
                            }
                    } footer: {
                        Text("Your other devices get these machines without pairing. They share this phone's pairing, so unpairing it signs them all out.")
                    }

                    Section {
                        LabeledContent("Version", value: version)
                        Link("Rush on GitHub", destination: URL(string: "https://github.com/0xdeafcafe/rush")!)
                    }
                }
                .listRowBackground(Color.row)
            }
            .screenBackground()
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Close", systemImage: "xmark") { dismiss() } }
            }
            .navigationDestination(for: String.self) { MachineView(id: $0) }
            .sheet(isPresented: $pairing) { NavigationStack { PairView() } }
        }
    }

    private var version: String {
        let i = Bundle.main.infoDictionary
        return "\(i?["CFBundleShortVersionString"] as? String ?? "") (\(i?["CFBundleVersion"] as? String ?? ""))"
    }
}

private struct MachineRow: View {
    let machine: Machine

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(machine.name)
            HStack(spacing: 6) {
                Circle().fill(mark.0).frame(width: 7, height: 7)
                Text(mark.1).font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
            }
        }
    }

    private var mark: (Color, String) {
        switch machine.link {
        case .live:
            let n = Board.tally(machine.sessions)
            return (Rush.done, "\(n.working) working · \(n.sessions.formatted()) sessions")
        case .connecting: return (.gray, "Connecting…")
        case .lost: return (Rush.failed, machine.heard.map { "Out of reach · seen " + $0.formatted(.relative(presentation: .named)) } ?? "Out of reach")
        case .signedOut: return (Rush.failed, "Not paired any more")
        }
    }
}

/// One paired machine: where it is, and the devices paired with it.
private struct MachineView: View {
    @Environment(AppModel.self) private var app
    @Environment(\.dismiss) private var dismiss
    let id: String
    @State private var devices: [Device]?
    @State private var failure: String?
    @State private var unpair: Device?
    @State private var forgetting = false
    @State private var busy = false

    private var machine: Machine? { app.machines.first { $0.id == id } }
    private var account: Account? { app.accounts.first { $0.id == machine?.account } }

    var body: some View {
        Form {
            Group {
                if let machine, let account {
                    Section {
                        LabeledContent("Address", value: account.base.host() ?? account.base.absoluteString)
                        if case .lost(let e, _) = machine.link {
                            Notice(text: e.localizedDescription, symbol: "wifi.exclamationmark", action: "Retry") { app.retry(machine) }
                        }
                    }
                    Section("Paired devices") {
                        if let failure { Notice(text: failure, action: "Retry") { Task { await load() } } }
                        ForEach(devices ?? []) { d in
                            VStack(alignment: .leading, spacing: 2) {
                                Text(d.id == account.deviceID ? "\(d.name) (this one)" : d.name)
                                Text(seen(d)).font(.subheadline).foregroundStyle(.secondary)
                            }
                            .swipeActions { Button("Unpair", role: .destructive) { unpair = d } }
                        }
                        if devices == nil && failure == nil { ProgressView().frame(maxWidth: .infinity) }
                    }
                    Section {
                        Button("Unpair and Forget \(machine.name)", role: .destructive) { forgetting = true }.disabled(busy)
                    }
                }
            }
            .listRowBackground(Color.row)
        }
        .screenBackground()
        .navigationTitle(machine?.name ?? "")
        .navigationBarTitleDisplayMode(.inline)
        .task { await load() }
        .refreshable { await load() }
        .confirmationDialog(
            "Unpair \(unpair?.name ?? "")?", isPresented: Binding(get: { unpair != nil }, set: { if !$0 { unpair = nil } }),
            titleVisibility: .visible, presenting: unpair
        ) { d in
            Button("Unpair", role: .destructive) { Task { await revoke(d) } }
        } message: { d in
            Text(d.id == account?.deviceID ? "This phone is signed out. You'll need a new pairing code to come back." : "It's signed out at once.")
        }
        .confirmationDialog("Forget \(machine?.name ?? "")?", isPresented: $forgetting, titleVisibility: .visible) {
            Button("Unpair and Forget", role: .destructive) { Task { await forget() } }
        }
    }

    private func seen(_ d: Device) -> String {
        var parts: [String] = []
        if let c = d.created { parts.append("Paired " + c.formatted(date: .abbreviated, time: .omitted)) }
        if let l = d.lastSeen { parts.append("seen " + l.formatted(.relative(presentation: .named))) }
        return parts.joined(separator: " · ")
    }

    private func load() async {
        guard let account else { return }
        do {
            devices = try await RushClient(account: account).get("/devices").array.map(Device.init)
            failure = nil
        } catch { if !Task.isCancelled { failure = error.localizedDescription } }
    }

    private func revoke(_ d: Device) async {
        guard let a = account else { return }
        let c = RushClient(account: a)
        do {
            try await c.post("/devices/\(c.escape(d.id))/revoke", [:])
            if d.id == a.deviceID { app.remove(a); dismiss() } else { await load() }
        } catch { failure = error.localizedDescription }
    }

    /// Unpairs this phone from the machine (best effort: it may be out of
    /// reach), then forgets it.
    private func forget() async {
        guard let a = account else { return }
        busy = true
        let c = RushClient(account: a)
        if !a.deviceID.isEmpty { _ = try? await c.post("/devices/\(c.escape(a.deviceID))/revoke", [:]) }
        app.remove(a)
        dismiss()
    }
}
