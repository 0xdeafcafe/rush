import SwiftUI

/// Rush's palette: the bottle. Its amber glass gives the browns and creams
/// everything lies on, and the accent; its yellow and red label is kept for
/// one thing, an agent that waits on you, and never decorates.
enum Rush {
    static let text = Color(light: 0x21180F, dark: 0xF7EFE4)
    static let soft = Color(light: 0x5F5245, dark: 0xBFB2A0)
    static let faint = Color(light: 0x7B6C5C, dark: 0x9A8C7B)
    static let hairline = Color(light: 0x7A4A10, dark: 0xFFE2B8, 0.16, 0.13)
    /// What sits on a card or the page: code, a step, a choice. Clear
    /// enough for the light behind it.
    static let raised = Color(light: 0x7A4A10, dark: 0xFFE2B8, 0.09, 0.10)
    static let pane = Color(light: 0xFFFFFF, dark: 0xFFE2B8, 0.62, 0.07)
    /// The lit edge of a pane.
    static let rim = Color(light: 0xFFFFFF, dark: 0xFFEBCF, 0.95, 0.24)
    /// What you said.
    static let you = Color(light: 0xF2A23A, dark: 0xFFA62B, 0.28, 0.22)
    static let done = Color(light: 0x2F7D3B, dark: 0x86C98A)
    static let failed = Color(light: 0xC4211C, dark: 0xFF7A6B)
    /// Words about what needs you, off the label itself.
    static let attention = Color(light: 0x8A5A00, dark: 0xFFDD00)
    /// The label: the same by day and night, as on the bottle.
    static let label = Color(light: 0xFFDD00, dark: 0xFFDD00)
    static let labelInk = Color(light: 0x1A1205, dark: 0x1A1205)
    static let labelLine = Color(light: 0xE3222B, dark: 0xE3222B)
    /// The accent, said here as well as in the asset catalog: Color.accentColor
    /// came out system blue on a phone.
    static let accent = Color(light: 0xB45309, dark: 0xFFB340)
    /// Text on the accent.
    static let onAccent = Color(light: 0xFFFFFF, dark: 0x241500)

    /// The big titles are set wide and heavy, as the label is.
    @MainActor static func dress() {
        let big = UIFont.systemFont(ofSize: 28, weight: .heavy, width: .expanded)
        let ink = UIColor(text)
        UINavigationBar.appearance().largeTitleTextAttributes = [
            .font: UIFontMetrics(forTextStyle: .largeTitle).scaledFont(for: big, maximumPointSize: 44), .foregroundColor: ink,
        ]
        // The cursor, which takes the system's blue otherwise.
        UITextField.appearance().tintColor = UIColor(accent)
        UITextView.appearance().tintColor = UIColor(accent)
        UINavigationBar.appearance().titleTextAttributes = [.foregroundColor: ink]
    }
}

extension Color {
    /// The last two are how solid it is, light and dark.
    init(light: UInt32, dark: UInt32, _ l: CGFloat = 1, _ d: CGFloat = 1) {
        func c(_ v: UInt32, _ a: CGFloat) -> UIColor {
            UIColor(red: CGFloat((v >> 16) & 0xFF) / 255, green: CGFloat((v >> 8) & 0xFF) / 255,
                    blue: CGFloat(v & 0xFF) / 255, alpha: a)
        }
        self.init(uiColor: UIColor { $0.userInterfaceStyle == .dark ? c(dark, d) : c(light, l) })
    }

    /// The page.
    static let canvas = Color(light: 0xFBF6EE, dark: 0x120D08)
    static let codeBackground = Rush.raised
    /// A card, on the page.
    static let row = Color(light: 0xFFFFFF, dark: 0x2A1F14, 0.66, 0.62)
}

/// What every screen lies on: light through the bottle. It's drawn once and
/// stays put, so what scrolls over it, clear or frosted, picks it up.
struct Backdrop: View {
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let dark = scheme == .dark
        ZStack {
            Color.canvas
            RadialGradient(colors: [Color(light: 0xFFC766, dark: 0xB86A12).opacity(dark ? 0.42 : 0.5), .clear], center: UnitPoint(x: 0.1, y: -0.05), startRadius: 0, endRadius: 460)
            RadialGradient(colors: [Color(light: 0xF2A65A, dark: 0x7A2E0C).opacity(dark ? 0.4 : 0.3), .clear], center: UnitPoint(x: 1.1, y: 0.95), startRadius: 0, endRadius: 520)
        }
        .ignoresSafeArea()
        .accessibilityHidden(true)
    }
}

/// How a session stands, on a small tile at the head of its row: a spark
/// while it works, a tick when it finished and you haven't looked, a hand on
/// the label when it waits on you. One that's only resting is faint.
struct StateMark: View {
    let state: SessionState
    /// It finished and you haven't looked.
    var news = false
    var failed = false
    @ScaledMetric(relativeTo: .headline) private var size = 30

    private var look: (String, Color) {
        if state == .blocked { return ("hand.raised.fill", Rush.labelInk) }
        if state.atWork { return ("sparkle", Rush.accent) }
        if failed { return ("exclamationmark", Rush.failed) }
        return ("checkmark", news ? Rush.done : Rush.faint)
    }

    var body: some View {
        Image(systemName: look.0)
            .font(.footnote.weight(.bold))
            .foregroundStyle(look.1)
            .frame(width: min(size, 44), height: min(size, 44))
            .background(state == .blocked ? Rush.label : Rush.raised, in: .rect(cornerRadius: 9, style: .continuous))
            .accessibilityElement()
            .accessibilityLabel(failed && !state.atWork ? "Failed" : news ? "Finished, unread" : state.title)
    }
}

/// The page's margins, and where words begin beside a mark.
enum Page { static let margin: CGFloat = 16, words: CGFloat = 58 }

/// Words with their mark at the head of them.
struct Hung<Mark: View, Words: View>: View {
    @ViewBuilder let mark: Mark
    @ViewBuilder let words: Words

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            mark.padding(.top, 1)
            words.frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, Page.margin)
        .alignmentGuide(.listRowSeparatorLeading) { _ in Page.words }
    }
}

/// One reflection across the bevel, catching the light again at the far edge.
private let needRim = LinearGradient(
    colors: [.white.opacity(0.95), .white.opacity(0.06), .white.opacity(0.01), .white.opacity(0.87)],
    startPoint: .topLeading, endPoint: .bottomTrailing
)

/// The bottle's yellow label under the lip of the glass. Its red rule
/// follows the curve of the paper.
struct NeedLabel: View {
    static let detail = Color(light: 0x422D1D, dark: 0xFBE7CF)
    let words: String
    let symbol: String
    var note: Text?
    let solid: Bool
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        let shape = UnevenRoundedRectangle(topLeadingRadius: 20, bottomLeadingRadius: 8,
                                           bottomTrailingRadius: 8, topTrailingRadius: 20)
        let stacked = size.isAccessibilitySize
        let layout = stacked ? AnyLayout(VStackLayout(alignment: .leading, spacing: 2)) : AnyLayout(HStackLayout(spacing: 6))
        layout {
            HStack(spacing: 6) {
                Image(systemName: symbol).accessibilityHidden(true)
                Text(words.uppercased()).fontWidth(.expanded).italic().fontWeight(.black)
                    .lineLimit(stacked ? nil : 1).minimumScaleFactor(0.7)
            }
            if !stacked { Spacer(minLength: 8) }
            if let note { note.fontWeight(.semibold).monospacedDigit().layoutPriority(1) }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .font(.footnote)
        .foregroundStyle(Rush.labelInk)
        .padding(.horizontal, 11)
        .padding(.vertical, 6)
        .background {
            shape.fill(Rush.labelLine).offset(y: 2.5)
            shape.fill(Rush.label)
            if !solid {
                shape.fill(LinearGradient(
                    colors: [.orange.opacity(0.24), .white.opacity(0.6), .clear, .clear, .orange.opacity(0.24), .white.opacity(0.24)],
                    startPoint: .topLeading, endPoint: .bottomTrailing
                ))
                shape.strokeBorder(needRim, lineWidth: 0.75)
            }
        }
        .padding(.bottom, 2.5)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }
}

/// A single pane of glass. Bound the light behind the type even where
/// the glass crosses a black or white row. Answered, it peels off.
struct NeedCard<Content: View>: View {
    let words: String
    let symbol: String
    var note: Text?
    @ViewBuilder var content: Content
    @Environment(\.accessibilityReduceMotion) private var still
    @Environment(\.accessibilityReduceTransparency) private var opaque
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        let solid = opaque || contrast == .increased
        let shape = RoundedRectangle(cornerRadius: 25, style: .continuous)
        VStack(alignment: .leading, spacing: 0) {
            NeedLabel(words: words, symbol: symbol, note: note, solid: solid)
                .padding([.top, .horizontal], 5)
            content
                .foregroundStyle(Rush.text)
                .padding(.horizontal, 15).padding(.top, 9).padding(.bottom, 11)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .background {
            if solid {
                shape.fill(Color.canvas)
                shape.strokeBorder(Rush.soft, lineWidth: 1)
            } else {
                shape.fill(LinearGradient(colors: [
                    Color(light: 0xFFDE92, dark: 0x663004, 0.8, 0.9),
                    Color(light: 0xFFF9E6, dark: 0x291501, 0.7, 0.77),
                    Color(light: 0xFFFFFF, dark: 0x120802, 0.69, 0.74),
                    Color(light: 0xFFF3DC, dark: 0x301907, 0.72, 0.8),
                    Color(light: 0xFFCF80, dark: 0x603104, 0.82, 0.9),
                ], startPoint: .topLeading, endPoint: .bottomTrailing))
                .glassEffect(.regular, in: shape)
                .shadow(color: .brown.opacity(0.15), radius: 5, y: 3)
                shape.strokeBorder(LinearGradient(
                    colors: [.white.opacity(0.35), .clear, .clear, .orange.opacity(0.32)],
                    startPoint: .topLeading, endPoint: .bottomTrailing
                ), lineWidth: 3)
                shape.strokeBorder(needRim, lineWidth: 1)
            }
        }
        .transition(still ? .opacity : .asymmetric(insertion: .opacity, removal: .move(edge: .top).combined(with: .opacity)))
    }
}

/// Catch the same light as the card without another layer of glass.
struct NeedButton: ButtonStyle {
    var prominent = false
    var wide = true
    @Environment(\.isEnabled) private var enabled
    @Environment(\.accessibilityReduceTransparency) private var opaque
    @Environment(\.colorSchemeContrast) private var contrast

    func makeBody(configuration c: Configuration) -> some View {
        let solid = opaque || contrast == .increased
        let amber = Color(light: 0xFFA61A, dark: 0xFFB340)
        let quiet = Color(light: 0xF0DFC7, dark: 0x543819)
        let primary = prominent && enabled
        c.label
            .font(.callout.weight(.semibold))
            .lineLimit(nil)
            .multilineTextAlignment(.center)
            .padding(.horizontal, wide ? 10 : 20)
            .padding(.vertical, 8)
            .frame(maxWidth: wide ? .infinity : nil, minHeight: 44)
            .foregroundStyle(primary ? Rush.labelInk : Rush.text)
            .background {
                if solid {
                    Capsule().fill(primary ? amber : quiet)
                    Capsule().strokeBorder(enabled ? Rush.text : Rush.soft, lineWidth: 1)
                } else {
                    Capsule().fill(primary ? amber.opacity(0.97) : quiet.opacity(0.76))
                        .shadow(color: .brown.opacity(0.21), radius: 3, y: 2)
                    if enabled {
                        Capsule().fill(LinearGradient(
                            colors: [.white.opacity(primary ? 0.46 : 0.09), .clear, .clear, .orange.opacity(0.16)],
                            startPoint: .topLeading, endPoint: .bottomTrailing
                        ))
                        Capsule().strokeBorder(needRim, lineWidth: 1)
                    }
                }
                if c.isPressed { Capsule().fill(.black.opacity(0.12)) }
            }
            .contentShape(.capsule)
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
            Text(text).font(.footnote.bold()).foregroundStyle(.secondary).accessibilityAddTraits(.isHeader)
            Spacer()
            if let action { Button(action, action: act).font(.footnote).buttonStyle(.borderless) }
        }
        .padding(.horizontal, Page.margin)
        .padding(.top, 22)
        .padding(.bottom, 4)
        .listRowSeparator(.hidden)
        .id(text)
    }
}

/// A button within content: amber for the thing to do, a quiet fill for the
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
            .foregroundStyle(ink ? Rush.onAccent : Rush.text)
            .background(ink ? Rush.accent : Rush.raised, in: .capsule)
            .contentShape(.capsule)
            .opacity(c.isPressed ? 0.6 : on ? 1 : 0.4)
    }
}

extension View {
    /// A solid content surface: content is never glass (glass is for the
    /// controls that float over it).
    func card(_ radius: CGFloat = 20) -> some View {
        padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .pane(.rect(cornerRadius: radius, style: .continuous))
    }

    /// Glass for what scrolls by the dozen: a clear fill and a lit rim, with
    /// none of the blur real glass costs each frame. Real glass is for what
    /// floats, and the few cards that wait on you.
    func pane(_ shape: some InsettableShape, fill: Color = Rush.pane) -> some View {
        background(fill, in: shape)
            .overlay { shape.strokeBorder(LinearGradient(colors: [Rush.rim, Rush.rim.opacity(0.25)], startPoint: .top, endPoint: .bottom), lineWidth: 0.75) }
    }

    /// The app's own inks for primary, secondary and tertiary. A sheet
    /// may begin again from the system's, so each says it too.
    func inked() -> some View { foregroundStyle(Rush.text, Rush.soft, Rush.faint) }

    /// Lines of a length that's read easily, in the middle of a wide screen.
    func readable() -> some View { frame(maxWidth: 720).frame(maxWidth: .infinity) }

    /// List rows drawn on the page itself.
    func hungRows() -> some View {
        listRowInsets(EdgeInsets())
            .listRowBackground(Color.clear)
            .listRowSeparatorTint(Rush.hairline)
    }

    func screenBackground() -> some View {
        inked().scrollContentBackground(.hidden).background { Backdrop() }
    }
}

/// A session's state in words, marked when it waits on you.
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
        .foregroundStyle(Rush.raised)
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
