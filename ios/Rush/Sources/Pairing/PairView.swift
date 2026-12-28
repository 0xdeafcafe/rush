import SwiftUI
import VisionKit

/// Pairing this phone with a machine: scan the QR code rush shows in
/// Settings › Remote › Pair a device, or type its address and code.
struct PairView: View {
    @Environment(AppModel.self) private var app
    @Environment(\.dismiss) private var dismiss
    /// A link already in hand (opened from the camera or a rush:// link).
    var link: Pairing.Link?
    var welcome = false

    @State private var scanning = false
    @State private var address = ""
    @State private var code = ""
    @State private var busy = false
    @State private var failure: String?
    @State private var paired: Account?
    @State private var manualOpen = !DataScannerViewController.isSupported
    @State private var helping = false
    @FocusState private var focus: Field?

    enum Field { case address, code }

    var body: some View {
        ScrollView {
            VStack(spacing: 26) {
                hero
                if let paired {
                    done(paired)
                } else {
                    scanButton
                    manual
                    Button("How do I get a code?") { helping = true }
                        .font(.subheadline)
                }
            }
            .padding(.horizontal, 24)
            .padding(.bottom, 40)
            .frame(maxWidth: 560)
            .frame(maxWidth: .infinity)
        }
        .scrollDismissesKeyboard(.interactively)
        .background { Backdrop() }
        .sheet(isPresented: $helping) {
            NavigationStack {
                help
                    .padding(24)
                    .frame(maxHeight: .infinity, alignment: .top)
                    .navigationTitle("Pairing")
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { helping = false } } }
            }
            .presentationDetents([.medium])
        }
        .toolbar {
            if !welcome {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel", systemImage: "xmark") { dismiss() }
                }
            }
        }
        .fullScreenCover(isPresented: $scanning) {
            ScannerSheet { text in
                scanning = false
                if let l = Pairing.parse(text) { Task { await pair(l.base, l.code) } }
                else { failure = "That QR code isn't a Rush pairing code." }
            }
        }
        .task {
            if let link { await pair(link.base, link.code) }
        }
        .sensoryFeedback(.success, trigger: paired)
        .sensoryFeedback(.error, trigger: failure)
    }

    private var hero: some View {
        VStack(spacing: 12) {
            Image("Hero")
                .resizable()
                .scaledToFit()
                .frame(width: 148)
                .padding(.top, welcome ? 48 : 12)
                .padding(.bottom, 8)
            Text(welcome ? "Welcome to Rush" : "Pair a Machine")
                .font(.largeTitle.weight(.heavy)).fontWidth(.expanded)
                .multilineTextAlignment(.center)
            Text("Connect to Rush on your Mac to follow your agents and approve their work.")
                .font(.body)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
        }
    }

    private var scanButton: some View {
        Button {
            failure = nil
            scanning = true
        } label: {
            Label("Scan Pairing Code", systemImage: "qrcode.viewfinder")
                .font(.headline)
                .frame(maxWidth: .infinity)
                .padding(.vertical, 6)
        }
        .buttonStyle(.glassProminent)
        .tint(Rush.accent)
        .controlSize(.extraLarge)
        .disabled(busy || !DataScannerViewController.isSupported)
    }

    private var manual: some View {
        DisclosureGroup("Enter Code Manually", isExpanded: $manualOpen) {
            VStack(alignment: .leading, spacing: 12) {
                TextField("mac.tailnet.ts.net", text: $address)
                    .textContentType(.URL)
                    .keyboardType(.URL)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .focused($focus, equals: .address)
                    .submitLabel(.next)
                    .onSubmit { focus = .code }
                    .padding(12)
                    .background(Rush.raised, in: .rect(cornerRadius: 12))
                    .overlay { RoundedRectangle(cornerRadius: 12).strokeBorder(Rush.hairline) }
                TextField("Pairing code, e.g. K7QM-3XHP", text: $code)
                    .textInputAutocapitalization(.characters)
                    .autocorrectionDisabled()
                    .font(.system(.body, design: .monospaced))
                    .focused($focus, equals: .code)
                    .submitLabel(.go)
                    .onSubmit(typed)
                    .padding(12)
                    .background(Rush.raised, in: .rect(cornerRadius: 12))
                    .overlay { RoundedRectangle(cornerRadius: 12).strokeBorder(Rush.hairline) }
                if let failure {
                    Label(failure, systemImage: "exclamationmark.triangle.fill")
                        .font(.footnote)
                        .foregroundStyle(Rush.failed)
                }
                Button(action: typed) {
                    HStack {
                        if busy { ProgressView() }
                        Text(busy ? "Pairing…" : "Pair")
                    }
                    .frame(maxWidth: .infinity)
                }
                .buttonStyle(.glass)
                .controlSize(.large)
                .disabled(busy || address.isEmpty || code.isEmpty)
            }
            .padding(.top, 12)
        }
        .tint(.primary)
        .card()
    }

    private var help: some View {
        VStack(alignment: .leading, spacing: 10) {
            step("1", "On the Mac, open rush and go to Settings › Remote. Turn on remote mode and Tailscale.")
            step("2", "Choose Pair a device. rush shows a QR code that works once, for 10 minutes.")
            step("3", "Scan it here. Machines you pair sync to your other devices through iCloud Keychain.")
        }
        .font(.body)
    }

    private func step(_ n: String, _ s: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Text(n).font(.footnote.bold()).foregroundStyle(Rush.onAccent).frame(width: 24, height: 24).background(Rush.accent, in: .circle)
            Text(s)
        }
    }

    private func done(_ a: Account) -> some View {
        VStack(spacing: 16) {
            Image(systemName: "checkmark.circle.fill")
                .font(.system(size: 56))
                .foregroundStyle(Rush.done)
                .symbolEffect(.bounce, value: paired)
            Text("Paired with \(a.name)").font(.title2.bold())
            Button("Done") { dismiss() }
                .buttonStyle(.glassProminent)
                .tint(Rush.accent)
                .controlSize(.large)
                .opacity(welcome ? 0 : 1)
        }
        .card()
    }

    private func typed() {
        // A whole pairing link pasted in the address field works too.
        if let l = Pairing.parse(address) {
            Task { await pair(l.base, l.code) }
            return
        }
        guard let base = Pairing.base(typed: address) else {
            failure = "That isn't an address."
            return
        }
        Task { await pair(base, code) }
    }

    private func pair(_ base: URL, _ code: String) async {
        busy = true
        failure = nil
        defer { busy = false }
        do {
            let a = try await Pairing.signIn(base: base, code: code)
            withAnimation(.bouncy) { paired = a }
            app.add(a)
        } catch {
            withAnimation { failure = error.localizedDescription }
        }
    }
}

/// The camera, looking for a pairing QR code.
struct ScannerSheet: View {
    let found: (String) -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        ZStack(alignment: .bottom) {
            Scanner(found: found).ignoresSafeArea()
            VStack(spacing: 14) {
                Text("Point at the code rush shows").font(.headline)
                Button("Cancel") { dismiss() }
                    .buttonStyle(.glass)
                    .controlSize(.large)
            }
            .padding(22)
            .glassEffect(.regular, in: .rect(cornerRadius: 28))
            .padding(.bottom, 30)
        }
    }
}

private struct Scanner: UIViewControllerRepresentable {
    let found: (String) -> Void

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let v = DataScannerViewController(
            recognizedDataTypes: [.barcode(symbologies: [.qr])],
            qualityLevel: .balanced,
            isHighFrameRateTrackingEnabled: false,
            isHighlightingEnabled: true
        )
        v.delegate = context.coordinator
        try? v.startScanning()
        return v
    }

    func updateUIViewController(_ v: DataScannerViewController, context: Context) {}

    func makeCoordinator() -> Coordinator { Coordinator(found: found) }

    final class Coordinator: NSObject, DataScannerViewControllerDelegate {
        let found: (String) -> Void
        var done = false
        init(found: @escaping (String) -> Void) { self.found = found }

        func dataScanner(_ s: DataScannerViewController, didAdd items: [RecognizedItem], allItems: [RecognizedItem]) {
            for case .barcode(let b) in items {
                guard !done, let text = b.payloadStringValue, Pairing.parse(text) != nil else { continue }
                done = true
                s.stopScanning()
                found(text)
            }
        }
    }
}
