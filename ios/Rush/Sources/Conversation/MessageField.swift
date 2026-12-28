import SwiftUI

/// The box's own text view: it grows a line at a time to six, then scrolls.
/// SwiftUI's growing TextField puts back what it held when an autocorrection
/// lands after it's cleared, and stays as tall as it was; here what's sent
/// is gone, and the box one line again.
struct MessageField: UIViewRepresentable {
    let placeholder: String
    @Binding var text: String
    private static let lines: CGFloat = 6

    func makeUIView(context: Context) -> Field {
        let v = Field()
        v.delegate = context.coordinator
        v.font = .preferredFont(forTextStyle: .body)
        v.adjustsFontForContentSizeCategory = true
        v.backgroundColor = .clear
        v.textContainerInset = UIEdgeInsets(top: 13, left: 0, bottom: 13, right: 0)
        v.textContainer.lineFragmentPadding = 0
        v.isScrollEnabled = false
        v.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        v.text = text
        v.hint.text = placeholder
        return v
    }

    func updateUIView(_ v: Field, context: Context) {
        context.coordinator.text = $text
        if v.hint.text != placeholder {
            v.hint.text = placeholder
            v.accessibilityHint = placeholder
        }
        if v.text != text {
            v.put(text)
            v.invalidateIntrinsicContentSize()
        }
        v.hint.isHidden = !v.text.isEmpty
    }

    func sizeThatFits(_ p: ProposedViewSize, uiView v: Field, context: Context) -> CGSize? {
        guard let w = p.width, w.isFinite, w > 0 else { return nil }
        let line = v.font?.lineHeight ?? 20, most = (line * Self.lines + 26).rounded(.up)
        let h = v.sizeThatFits(CGSize(width: w, height: .greatestFiniteMagnitude)).height
        let over = h > most
        if v.isScrollEnabled != over { v.isScrollEnabled = over }
        return CGSize(width: w, height: max(48, min(h, most)))
    }

    func makeCoordinator() -> Coordinator { Coordinator(text: $text) }

    final class Coordinator: NSObject, UITextViewDelegate {
        var text: Binding<String>
        init(text: Binding<String>) { self.text = text }

        func textViewDidChange(_ v: UITextView) {
            guard let v = v as? Field, !v.putting else { return }
            v.hint.isHidden = !v.text.isEmpty
            text.wrappedValue = v.text
        }
    }

    final class Field: UITextView {
        let hint = UILabel()
        /// It's being set, not typed in: an autocorrection that lands as it
        /// is isn't something you wrote.
        private(set) var putting = false

        override init(frame: CGRect, textContainer: NSTextContainer?) {
            super.init(frame: frame, textContainer: textContainer)
            hint.font = .preferredFont(forTextStyle: .body)
            hint.adjustsFontForContentSizeCategory = true
            hint.textColor = UIColor(Rush.soft)
            hint.isAccessibilityElement = false
            addSubview(hint)
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) { fatalError() }

        func put(_ t: String) {
            putting = true
            unmarkText()
            text = t
            putting = false
            if t.isEmpty { setContentOffset(.zero, animated: false) }
        }

        override func layoutSubviews() {
            super.layoutSubviews()
            hint.frame = CGRect(x: 0, y: textContainerInset.top, width: bounds.width, height: font?.lineHeight ?? 20)
        }
    }
}
