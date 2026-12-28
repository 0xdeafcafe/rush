import SwiftUI

/// Rush's palette: ink on paper. The accent is ink itself, black on white
/// and white on black; a colour is there only when it means something:
/// orange waits on you, red failed or destroys, blue is unread or a link,
/// green is added. No gradients, no tinted surfaces.
enum Rush {
    /// What needs you: readable on light and dark.
    static let attention = Color(light: 0xB8_4A_00, dark: 0xFF_9F_0A)
    /// Text on the accent.
    static let onAccent = Color(uiColor: .systemBackground)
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
    /// The one quiet surface content sits on: code, what you said, a choice.
    static let codeBackground = Color(light: 0x000000, dark: 0xFFFFFF).opacity(0.075)
    /// A card in a list.
    static let row = Color(uiColor: .secondarySystemGroupedBackground)
}

/// What every screen lies on: the system's own plain background, the one
/// its grouped lists are drawn for. Colour here would mean nothing.
struct Backdrop: View {
    var body: some View {
        Color(uiColor: .systemGroupedBackground).ignoresSafeArea().accessibilityHidden(true)
    }
}

/// How a session stands, as a small mark in the margin: orange waits on
/// you, a ring turns while it works, red stopped, blue is unread. One that's
/// only resting has none, so a still screen means nothing is running.
struct StateMark: View {
    let state: SessionState
    /// It finished and you haven't looked.
    var news = false
    var failed = false

    var body: some View {
        Group {
            if state == .blocked { dot(.orange) }
            else if state.atWork { Ring() }
            else if failed { Image(systemName: "exclamationmark.circle.fill").font(.caption).foregroundStyle(.red) }
            else if news { dot(.blue) }
            else { Color.clear.frame(width: 1, height: 1) }
        }
        .accessibilityElement()
        .accessibilityLabel(failed && !state.atWork ? "Failed" : news ? "Finished, unread" : state.title)
    }

    private func dot(_ c: Color) -> some View { Circle().fill(c).frame(width: 8, height: 8) }
}

/// Work going on: the only thing in the app that turns.
struct Ring: View {
    @State private var on = false
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        Circle().trim(from: 0.22, to: 1)
            .stroke(.secondary, style: StrokeStyle(lineWidth: 1.75, lineCap: .round))
            .frame(width: 10, height: 10)
            .rotationEffect(.degrees(on ? 360 : 0))
            .animation(still ? nil : .linear(duration: 1.1).repeatForever(autoreverses: false), value: on)
            .onAppear { on = !still }
    }
}

/// Words with their mark hung in the margin, level with the first line, so
/// text never shifts to make room for it.
struct Hung<Mark: View, Words: View>: View {
    static var margin: CGFloat { 22 }
    @ViewBuilder let mark: Mark
    @ViewBuilder let words: Words
    @ScaledMetric(relativeTo: .headline) private var line = 22

    var body: some View {
        HStack(alignment: .top, spacing: 0) {
            ZStack { mark }.frame(width: Self.margin, height: line)
            words.frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.trailing, 20)
    }
}

/// What a run of hung rows is: a quiet line over them, and what can be
/// done to them all.
struct ListTitle: View {
    let text: String
    var action: String?
    var act: () -> Void = {}

    init(_ text: String, action: String? = nil, _ act: @escaping () -> Void = {}) {
        (self.text, self.action, self.act) = (text, action, act)
    }

    var body: some View {
        HStack {
            Text(text).font(.footnote.weight(.semibold)).foregroundStyle(.secondary).accessibilityAddTraits(.isHeader)
            Spacer()
            if let action { Button(action, action: act).font(.footnote).buttonStyle(.borderless).foregroundStyle(.secondary) }
        }
        .padding(.leading, Hung<EmptyView, EmptyView>.margin)
        .padding(.trailing, 20)
        .padding(.top, 26)
        .padding(.bottom, 4)
        .listRowSeparator(.hidden)
        .id(text)
    }
}

/// A button within content: ink for the thing to do, a quiet fill for the
/// other. Glass is for what floats.
struct Pill: ButtonStyle {
    var ink = false
    var wide = true
    @Environment(\.isEnabled) private var on

    func makeBody(configuration c: Configuration) -> some View {
        c.label
            .font(.callout.weight(.semibold))
            .lineLimit(1)
            .padding(.horizontal, 20)
            .frame(maxWidth: wide ? .infinity : nil, minHeight: 44)
            .foregroundStyle(ink ? Color.canvas : .primary)
            .background(ink ? Color.primary : Color(uiColor: .tertiarySystemFill), in: .capsule)
            .contentShape(.capsule)
            .opacity(c.isPressed ? 0.6 : on ? 1 : 0.4)
    }
}

extension View {
    /// A solid content surface: content is never glass (glass is for the
    /// controls that float over it).
    func card(_ radius: CGFloat = 24) -> some View {
        padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color.row, in: .rect(cornerRadius: radius, style: .continuous))
    }

    /// List rows drawn on the page itself, their marks in the margin.
    func hungRows() -> some View {
        listRowInsets(EdgeInsets())
            .listRowBackground(Color.canvas)
            .alignmentGuide(.listRowSeparatorLeading) { _ in Hung<EmptyView, EmptyView>.margin }
    }

    func screenBackground() -> some View {
        scrollContentBackground(.hidden).background { Backdrop() }
    }
}

/// A session's state in words, orange when it waits on you.
struct StatePill: View {
    let state: SessionState
    var words: String? = nil

    var body: some View {
        Text((words ?? state.rawValue).firstUp)
            .foregroundStyle(state == .blocked ? AnyShapeStyle(Rush.attention) : AnyShapeStyle(.secondary))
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
                    Button("Try Again", action: retry).buttonStyle(.glass)
                }
            }
            .font(.subheadline)
            .padding(.horizontal, 20)
            .padding(.vertical, 14)
            .glassEffect(.regular, in: .rect(cornerRadius: 24))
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
            if let retry { Button("Try Again", action: retry).buttonStyle(.glass) }
        }
    }
}
