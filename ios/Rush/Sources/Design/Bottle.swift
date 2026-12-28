import SwiftUI

/// The three cutouts share a 240 × 330 canvas. BottleFull is just the paper
/// that moves to the cards asking for an answer, leaving the glass behind.
struct Bottle: View {
    var height: CGFloat
    var working = false
    var bare = false
    var strong = false
    @Environment(\.accessibilityReduceMotion) private var still
    @Environment(\.scenePhase) private var phase

    var body: some View {
        let animate = !still && phase == .active
        let lift: CGFloat = strong ? 1.35 : 1
        ZStack {
            // A small pool of reflected amber anchors the tilted base.
            Ellipse().fill(Color.brown.opacity(0.32))
                .frame(width: height * 0.45, height: height * 0.055)
                .blur(radius: height * 0.035)
                .offset(x: height * 0.11, y: height * 0.46)
            Image("BottleGlass").resizable().interpolation(.high)
            Image("BottleFull").resizable().interpolation(.high)
                .mask(Wrap(amount: bare ? 0 : 1))
                .animation(animate ? .easeInOut(duration: 0.42) : nil, value: bare)
            if working {
                Fumes(size: height, strong: strong, animate: animate)
                    .position(x: height * 0.29, y: height * 0.30)
                    .transition(.opacity)
            }
            Image("BottleCap").resizable().interpolation(.high)
                .rotationEffect(.degrees(working ? 32 * lift : 0), anchor: UnitPoint(x: 0.35, y: 0.17))
                .offset(x: working ? height * 0.30 * lift : 0, y: working ? -height * 0.17 * lift : 0)
                .shadow(color: .black.opacity(working ? 0.18 : 0), radius: 1.5, y: 1.5)
        }
        .frame(width: height * 8 / 11, height: height)
        .animation(animate ? .spring(duration: 0.42, bounce: 0.24) : nil, value: working)
        .animation(animate ? .spring(duration: 0.38, bounce: 0.3) : nil, value: strong)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

/// Follow the slant of the bottle. The paper moves fastest across the
/// front of the cylinder and turns out of sight at either edge.
private struct Wrap: Shape {
    var amount: CGFloat
    var animatableData: CGFloat {
        get { amount }
        set { amount = newValue }
    }

    func path(in rect: CGRect) -> Path {
        let x = rect.midX + cos(amount * .pi) * rect.height * 0.32
        var path = Path()
        path.move(to: CGPoint(x: x - rect.height * 0.125, y: 0))
        path.addLine(to: CGPoint(x: x + rect.height * 0.125, y: rect.height))
        path.addLine(to: CGPoint(x: rect.maxX, y: rect.height))
        path.addLine(to: CGPoint(x: rect.maxX, y: 0))
        path.closeSubpath()
        return path
    }
}

/// Two translucent ribbons share the mouth. A wave travels up each one,
/// widening and fading as it rises. Only this small canvas needs a clock.
private struct Fumes: View {
    let size: CGFloat
    let strong: Bool
    let animate: Bool

    var body: some View {
        TimelineView(.animation(minimumInterval: 1 / 30, paused: !animate)) { tick in
            let time = animate ? tick.date.timeIntervalSinceReferenceDate : 0
            Canvas { context, box in
                context.translateBy(x: box.width / 2, y: box.height / 2)
                let rise = size * 0.56
                let amber = Color(light: 0xD46208, dark: 0xFFAD36)
                let gold = Color(light: 0xF99B08, dark: 0xFFE080)
                for main in [true, false] {
                    let length = main ? rise : rise * 0.74
                    let light = GraphicsContext.Shading.linearGradient(
                        Gradient(colors: [amber.opacity(0.9), gold.opacity(0.78), amber.opacity(0.4), .clear]),
                        startPoint: .zero, endPoint: CGPoint(x: 0, y: -length)
                    )
                    var path = Path()
                    // Up one edge, back down the other.
                    for i in 0...64 {
                        let p = Double(min(i, 64 - i)) / 32
                        let wave = sin(8 * p - 2.5 * time + (main ? 0 : 0.6))
                        let drift = -0.13 * sin(.pi * p) - 0.04 * p
                        let center = drift + (main ? -0.025 : 0.052) + wave * 0.12 * p
                        let width = (main ? 0.049 : 0.027) * sin(.pi * sqrt(p))
                        let x = center + (i < 32 ? width : -width)
                        let point = CGPoint(x: size * x, y: -length * p)
                        if i == 0 { path.move(to: point) } else { path.addLine(to: point) }
                    }
                    context.opacity = main ? 1 : 0.72
                    context.fill(path, with: light)
                }
            }
            .frame(width: size, height: size * 1.2)
            .blur(radius: size * 0.012)
            .scaleEffect(x: strong ? 1.75 : 1, y: strong ? 1.7 : 1)
        }
    }
}

struct ThinkingLine: View {
    let words: String
    @Environment(\.dynamicTypeSize) private var type

    var body: some View {
        HStack(alignment: .bottom, spacing: 10) {
            if !type.isAccessibilitySize {
                Bottle(height: 44, working: true).padding(.top, 14)
            }
            if !words.isEmpty || type.isAccessibilitySize {
                Text(words.nonEmpty ?? "Working…")
                    .font(.footnote).lineLimit(type.isAccessibilitySize ? nil : 1)
                    .modifier(Glint()).padding(.bottom, type.isAccessibilitySize ? 0 : 8)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(words.nonEmpty ?? "Working")
    }
}

/// Words with light going across them, while what they say goes on.
struct Glint: ViewModifier {
    @Environment(\.accessibilityReduceMotion) private var still
    @Environment(\.scenePhase) private var phase

    func body(content: Content) -> some View {
        content.foregroundStyle(Rush.soft).overlay {
            if !still && phase == .active {
                content.foregroundStyle(Rush.accent).mask {
                    GeometryReader { g in
                        LinearGradient(colors: [.clear, .black, .clear], startPoint: .leading, endPoint: .trailing)
                            .frame(width: 90)
                            .phaseAnimator([false, true]) { stripe, on in
                                stripe.offset(x: on ? g.size.width + 40 : -130)
                            } animation: { on in on ? .linear(duration: 2.4) : nil }
                    }
                }
                .accessibilityHidden(true)
            }
        }
    }
}
