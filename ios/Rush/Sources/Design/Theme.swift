import SwiftUI

/// Rush's palette. The bottle owns the rich amber, yellow and red: the app
/// uses amber (the accent) for primary actions, yellow for what needs you,
/// and system red for what failed or destroys. Everything else is the
/// system's own adaptive surfaces and text.
enum Rush {
    /// What needs you: readable on light and dark.
    static let attention = Color(light: 0x96_60_00, dark: 0xFF_D6_0A)
    static let amber = Color.accentColor
    static let queue = Color.indigo
    /// Text on the accent: white on the light burnt orange, near-black on
    /// the dark mode's bright amber.
    static let onAccent = Color(light: 0xFFFFFF, dark: 0x241500)

    static func color(_ s: SessionState) -> Color {
        switch s {
        case .blocked: attention
        case .working, .starting: .orange
        case .idle: .green
        case .asleep: .indigo
        case .stopped: .secondary
        }
    }
}

extension Color {
    init(light: UInt32, dark: UInt32) {
        func c(_ v: UInt32) -> UIColor {
            UIColor(red: CGFloat((v >> 16) & 0xFF) / 255, green: CGFloat((v >> 8) & 0xFF) / 255,
                    blue: CGFloat(v & 0xFF) / 255, alpha: 1)
        }
        self.init(uiColor: UIColor { $0.userInterfaceStyle == .dark ? c(dark) : c(light) })
    }

    static let grouped = Color(uiColor: .systemGroupedBackground)
    static let surface = Color(uiColor: .secondarySystemGroupedBackground)
    static let canvas = Color(uiColor: .systemBackground)
    static let codeBackground = Color(uiColor: .secondarySystemBackground)
}

/// A static amber glow, behind the welcome bottle only.
struct Glow: View {
    var body: some View {
        RadialGradient(colors: [Color.accentColor.opacity(0.28), .clear], center: .top, startRadius: 10, endRadius: 420)
            .ignoresSafeArea()
    }
}

extension View {
    /// A solid content surface: content is never glass (glass is for the
    /// controls that float over it).
    func card(_ radius: CGFloat = 14) -> some View {
        padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color.surface, in: .rect(cornerRadius: radius))
    }

    func screenBackground() -> some View {
        background(Color.grouped.ignoresSafeArea())
    }
}

/// A session's state, as its symbol and words.
struct StatePill: View {
    let state: SessionState
    var words: String? = nil

    var body: some View {
        Label(words ?? state.rawValue, systemImage: state.symbol)
            .font(.subheadline)
            .foregroundStyle(Rush.color(state))
    }
}

/// The relative time, kept current.
struct Ago: View {
    let date: Date?
    var body: some View {
        TimelineView(.everyMinute) { _ in
            Text(Words.ago(date))
        }
    }
}

/// Lines where text will be, while it loads. Shown only once loading has
/// taken long enough to notice.
struct Skeleton: View {
    enum Shape { case list, talk }
    var shape: Shape = .list
    var rows = 7
    @State private var late = false
    @State private var dim = false
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        VStack(alignment: .leading, spacing: shape == .list ? 26 : 22) {
            ForEach(0..<rows, id: \.self) { n in
                if shape == .list {
                    HStack(alignment: .top, spacing: 12) {
                        Circle().frame(width: 10, height: 10).padding(.top, 5)
                        VStack(alignment: .leading, spacing: 9) {
                            bar([0.62, 0.45, 0.7, 0.52][n % 4], 15)
                            bar([0.85, 0.7, 0.55, 0.9][n % 4], 11)
                        }
                    }
                } else if n % 3 == 0 {
                    HStack {
                        Spacer()
                        RoundedRectangle(cornerRadius: 18).frame(width: 190, height: 40)
                    }
                } else {
                    VStack(alignment: .leading, spacing: 9) {
                        bar(0.95, 12)
                        bar(0.88, 12)
                        bar(0.5, 12)
                    }
                }
            }
        }
        .foregroundStyle(Color(uiColor: .systemGray4))
        .opacity(late ? (dim ? 0.55 : 1) : 0)
        .padding(.horizontal, 20)
        .padding(.top, 20)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .accessibilityElement()
        .accessibilityLabel("Loading")
        .task {
            try? await Task.sleep(for: .milliseconds(200))
            withAnimation(.easeOut(duration: 0.2)) { late = true }
            guard !still else { return }
            withAnimation(.easeInOut(duration: 0.9).repeatForever(autoreverses: true)) { dim = true }
        }
    }

    private func bar(_ w: CGFloat, _ h: CGFloat) -> some View {
        RoundedRectangle(cornerRadius: h / 2)
            .frame(height: h)
            .containerRelativeFrame(.horizontal, alignment: .leading) { l, _ in max(0, l - 80) * w }
    }
}

/// One line saying something's wrong, and what to do about it.
/// The machine something is on: its name, with a mark that says it's one.
struct DeviceTag: View {
    let name: String

    var body: some View {
        HStack(spacing: 4) {
            Image(systemName: Self.symbol(name)).imageScale(.small)
            Text(name).lineLimit(1)
        }
        .foregroundStyle(.primary.opacity(0.8))
        .fontWeight(.medium)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("On \(name)")
    }

    /// A laptop when its name says it's one: nothing else tells.
    static func symbol(_ name: String) -> String {
        let n = name.lowercased()
        return n.contains("book") || n.contains("mbp") || n.contains("laptop") ? "laptopcomputer" : "desktopcomputer"
    }
}

/// A conversation on its way: where from, and once it's taken longer than
/// it should, that it has, with a way to ask again.
struct Opening: View {
    let machine: String
    let slow: Bool
    let retry: () -> Void

    var body: some View {
        ZStack {
            Skeleton(shape: .talk, rows: 6)
            VStack(spacing: 12) {
                HStack(spacing: 10) {
                    ProgressView()
                    Text(machine.isEmpty ? "Opening…" : "Opening from \(machine)…")
                }
                if slow {
                    Text("It's slow to answer, so this is taking longer than usual.")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                    Button("Try Again", action: retry).buttonStyle(.bordered)
                }
            }
            .font(.subheadline)
            .padding(.horizontal, 20)
            .padding(.vertical, 14)
            .background(.regularMaterial, in: .rect(cornerRadius: 22))
            .padding(.horizontal, 32)
        }
    }
}

/// A line that says what's wrong, with what to do about it.
struct Notice: View {
    let text: String
    var symbol = "exclamationmark.triangle.fill"
    var action: String? = nil
    var act: () -> Void = {}

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Image(systemName: symbol).foregroundStyle(Rush.attention)
            Text(text).frame(maxWidth: .infinity, alignment: .leading)
            if let action { Button(action, action: act).fontWeight(.semibold).buttonStyle(.borderless) }
        }
        .font(.footnote)
    }
}

/// A whole screen that couldn't load.
struct Failed: View {
    let title: String
    let text: String
    var symbol = "wifi.exclamationmark"
    var retry: (() -> Void)?

    var body: some View {
        ContentUnavailableView {
            Label(title, systemImage: symbol)
        } description: {
            Text(text)
        } actions: {
            if let retry { Button("Try Again", action: retry).buttonStyle(.bordered) }
        }
    }
}
