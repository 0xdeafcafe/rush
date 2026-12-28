import CryptoKit
import ImageIO
import SwiftUI

/// A picture in a conversation: serve says where to ask for it and how big
/// it is, and it's fetched once it's on screen.
struct Pic: Hashable, Sendable, Identifiable {
    enum Source: Hashable, Sendable {
        /// Kept by serve, by what it is.
        case ref(String)
        /// A file in the session's folders.
        case file(String)
    }

    let source: Source
    var width = 0
    var height = 0
    var id: Source { source }

    init(source: Source, width: Int = 0, height: Int = 0) {
        self.source = source
        self.width = width
        self.height = height
    }

    /// From an event's picture; nil when an older serve left it out.
    init?(_ j: JSON) {
        guard let r = j["Ref"].string.nonEmpty else { return nil }
        self.init(source: .ref(r), width: j["Width"].int, height: j["Height"].int)
    }

    var json: [String: Any] {
        guard case .ref(let r) = source else { return [:] }
        return ["Ref": r, "Width": width, "Height": height]
    }

    var name: String {
        if case .file(let p) = source { p.split(separator: "/").last.map(String.init) ?? p } else { "Picture" }
    }

    /// Wide over tall, for its place while it loads: never so tall or wide
    /// that it's a sliver.
    var ratio: CGFloat { width > 0 && height > 0 ? min(3, max(0.4, CGFloat(width) / CGFloat(height))) : 4 / 3 }
}

/// Where a conversation's pictures and files come from.
struct Assets: Sendable, Equatable {
    let client: RushClient
    let session: String

    static func == (a: Assets, b: Assets) -> Bool {
        a.session == b.session && a.client.peer == b.client.peer && a.client.account.id == b.client.account.id
    }

    func path(_ s: Pic.Source) -> String {
        switch s {
        case .ref(let r): "/pictures/\(client.escape(r))"
        case .file(let p): "/sessions/\(client.escape(session))/file?path=\(client.escape(p))"
        }
    }

    func data(_ s: Pic.Source) async throws -> Data {
        // By what it is, a kept picture never changes: once is enough.
        guard case .ref(let r) = s else { return try await client.data(path(s)) }
        if let d = Saved.blob(client.account.id, r) { return d }
        let d = try await client.data(path(s))
        Saved.keep(d, client.account.id, r)
        return d
    }

    /// Drawn at most `most` pixels across, off the UI thread: a screenshot
    /// is 20 MB opened whole.
    func image(_ s: Pic.Source, most: Int) async throws -> UIImage {
        let k = "\(client.account.id)/\(client.peer)/\(path(s))/\(most)" as NSString
        if let i = Self.memory.object(forKey: k) { return i }
        let d = try await data(s)
        let i = try await Task.detached(priority: .userInitiated) { try Self.small(d, most: most) }.value
        Self.memory.setObject(i, forKey: k, cost: Int(i.size.width * i.size.height) * 4)
        return i
    }

    /// The picture in d, at most `most` pixels across.
    static func small(_ d: Data, most: Int) throws -> UIImage {
        let o: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: most, kCGImageSourceShouldCacheImmediately: true,
        ]
        guard let src = CGImageSourceCreateWithData(d as CFData, nil),
            let c = CGImageSourceCreateThumbnailAtIndex(src, 0, o as CFDictionary)
        else { throw RushError.badAnswer }
        return UIImage(cgImage: c)
    }

    nonisolated(unsafe) private static let memory: NSCache<NSString, UIImage> = {
        let c = NSCache<NSString, UIImage>()
        c.totalCostLimit = 120 << 20
        return c
    }()
}

extension EnvironmentValues {
    @Entry var assets: Assets?
}

/// A picture in its place in the conversation; a tap opens it.
struct PictureView: View {
    let pic: Pic
    var height: CGFloat = 240
    @Environment(\.assets) private var assets
    @State private var image: UIImage?
    @State private var failed: String?
    @State private var seen = false
    @State private var open = false
    @State private var tries = 0

    var body: some View {
        Button { if failed != nil { failed = nil; tries += 1 } else { open = true } } label: {
            ZStack {
                RoundedRectangle(cornerRadius: 12).fill(Color.codeBackground)
                if let image {
                    Image(uiImage: image).resizable().scaledToFit()
                } else if let failed {
                    VStack(spacing: 4) {
                        Image(systemName: "photo.badge.exclamationmark")
                        Text(failed).font(.caption2).multilineTextAlignment(.center).lineLimit(3)
                    }
                    .foregroundStyle(.secondary)
                    .padding(8)
                } else {
                    ProgressView().controlSize(.small)
                }
            }
            .aspectRatio(image.map { $0.size.width / max(1, $0.size.height) }.map { min(3, max(0.4, $0)) } ?? pic.ratio, contentMode: .fit)
            .frame(maxHeight: height)
            .clipShape(.rect(cornerRadius: 12))
            .overlay { RoundedRectangle(cornerRadius: 12).strokeBorder(.quaternary, lineWidth: 0.5) }
        }
        .buttonStyle(.plain)
        .accessibilityLabel(pic.name)
        .onScrollVisibilityChange(threshold: 0.01) { if $0 { seen = true } }
        .task(id: "\(seen)\(tries)") {
            guard seen, image == nil, let assets else { return }
            do { image = try await assets.image(pic.source, most: 1200) } catch {
                if !Task.isCancelled { failed = error.localizedDescription }
            }
        }
        .fullScreenCover(isPresented: $open) { PictureScreen(pic: pic, small: image).environment(\.assets, assets) }
    }
}

/// Several pictures side by side, one alone in full.
struct PictureStrip: View {
    let pics: [Pic]

    var body: some View {
        if pics.count == 1 {
            PictureView(pic: pics[0]).frame(maxWidth: .infinity, alignment: .leading)
        } else if !pics.isEmpty {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) { ForEach(Array(pics.enumerated()), id: \.offset) { PictureView(pic: $1, height: 170) } }
            }
            .frame(height: 170)
        }
    }
}

/// One picture, the whole screen: pinched, dragged, doubled with two taps,
/// shared.
struct PictureScreen: View {
    let pic: Pic
    let small: UIImage?
    @Environment(\.assets) private var assets
    @Environment(\.dismiss) private var dismiss
    @State private var full: UIImage?
    @State private var failure: String?

    var body: some View {
        NavigationStack {
            ZStack {
                Color.black.ignoresSafeArea()
                if let i = full ?? small { ZoomView(image: i).ignoresSafeArea() } else if let failure {
                    Text(failure).foregroundStyle(.white)
                } else { ProgressView().tint(.white) }
            }
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Close", systemImage: "xmark") { dismiss() } }
                if let i = full ?? small {
                    ToolbarItem(placement: .primaryAction) {
                        ShareLink(item: Image(uiImage: i), preview: SharePreview(pic.name, image: Image(uiImage: i)))
                    }
                }
            }
            .toolbarColorScheme(.dark, for: .navigationBar)
        }
        .task {
            do { full = try await assets?.image(pic.source, most: 4096) } catch { failure = error.localizedDescription }
        }
    }
}

private struct ZoomView: UIViewRepresentable {
    let image: UIImage

    func makeUIView(context: Context) -> Scroll { Scroll() }
    func updateUIView(_ v: Scroll, context: Context) { v.show(image) }

    final class Scroll: UIScrollView, UIScrollViewDelegate {
        private let view = UIImageView()

        init() {
            super.init(frame: .zero)
            delegate = self
            maximumZoomScale = 6
            showsVerticalScrollIndicator = false
            showsHorizontalScrollIndicator = false
            contentInsetAdjustmentBehavior = .never
            view.contentMode = .scaleAspectFit
            addSubview(view)
            let two = UITapGestureRecognizer(target: self, action: #selector(double(_:)))
            two.numberOfTapsRequired = 2
            addGestureRecognizer(two)
        }

        required init?(coder: NSCoder) { nil }

        func show(_ i: UIImage) { if view.image !== i { view.image = i; setNeedsLayout() } }

        override func layoutSubviews() {
            super.layoutSubviews()
            if zoomScale == 1 { view.frame = bounds; contentSize = bounds.size }
        }

        func viewForZooming(in s: UIScrollView) -> UIView? { view }

        @objc private func double(_ g: UITapGestureRecognizer) {
            if zoomScale > 1 { return setZoomScale(1, animated: true) }
            let p = g.location(in: view), w = bounds.width / 2.5, h = bounds.height / 2.5
            zoom(to: CGRect(x: p.x - w / 2, y: p.y - h / 2, width: w, height: h), animated: true)
        }
    }
}

/// A file the agent named or made, to look at: a picture, a page of
/// markdown, or its text.
struct FileSheet: View {
    let path: String
    @Environment(\.assets) private var assets
    @Environment(\.dismiss) private var dismiss
    @State private var text: String?
    @State private var blocks: [MDBlock]?
    @State private var failure: String?
    @State private var plain = false

    static let pictures: Set<String> = ["png", "jpg", "jpeg", "gif", "webp", "heic", "bmp", "tif", "tiff"]
    private var kind: String { Highlight.language(path) }

    var body: some View {
        NavigationStack {
            Group {
                if Self.pictures.contains(kind) {
                    ScrollView { PictureView(pic: Pic(source: .file(path)), height: 2000).padding(16) }
                } else if let failure {
                    Failed(title: "Couldn't Open It", text: failure) { Task { await load() } }
                } else if let blocks, !plain {
                    ScrollView { MarkdownView(blocks: blocks).padding(20).frame(maxWidth: .infinity, alignment: .leading) }
                } else if let text {
                    ScrollView { CodeBlock(text: text, lines: 400, language: kind).padding(16) }
                } else {
                    Skeleton(shape: .talk, rows: 6)
                }
            }
            .navigationTitle(path.split(separator: "/").last.map(String.init) ?? path)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Close", systemImage: "xmark") { dismiss() } }
                if let text {
                    ToolbarItemGroup(placement: .primaryAction) {
                        if blocks != nil { Button(plain ? "Read" : "Source", systemImage: plain ? "doc.richtext" : "chevron.left.forwardslash.chevron.right") { plain.toggle() } }
                        ShareLink(item: text)
                    }
                }
            }
            .task { await load() }
        }
    }

    private func load() async {
        guard !Self.pictures.contains(kind), let assets else { return }
        failure = nil
        do {
            let d = try await assets.data(.file(path)), md = ["md", "markdown", "mdx"].contains(kind)
            guard let s = String(data: d, encoding: .utf8) else { failure = "It isn't text or a picture."; return }
            blocks = md ? await Task.detached { MDBlock.parse(s) }.value : nil
            text = s
        } catch { failure = error.localizedDescription }
    }
}

/// The files an answer names, a tap from being looked at.
struct FileChips: View {
    let paths: [String]
    @State private var open: Named?
    private struct Named: Identifiable { let id: String }

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 10) {
                ForEach(paths, id: \.self) { p in
                    Button { open = Named(id: p) } label: { FileCard(path: p) }
                        .buttonStyle(.plain)
                        .containerRelativeFrame(.horizontal, count: 2, spacing: 10)
                }
            }
        }
        .scrollClipDisabled()
        .sheet(item: $open) { FileSheet(path: $0.id) }
    }

    /// The files text names in backticks or as a link, that the app can
    /// show, each once.
    nonisolated static func named(_ text: String) -> [String] {
        guard text.contains("`") || text.contains("](") else { return [] }
        var out: [String] = []
        for m in text.matches(of: /`([^`\n\s]{3,300}\.(?:png|jpe?g|gif|webp|md|mdx|html|txt|csv|json))`|\]\(([^)\s]{3,300}\.(?:png|jpe?g|gif|webp|md|mdx|html|txt|csv|json))\)/) {
            guard let p = (m.1 ?? m.2).map(String.init), !p.contains("://"), !p.contains("*"), !p.hasPrefix("."), !out.contains(p) else { continue }
            out.append(p)
        }
        return Array(out.prefix(8))
    }
}

/// A file as something to pick up: its picture or its kind, and its name.
private struct FileCard: View {
    let path: String
    @Environment(\.assets) private var assets
    @State private var image: UIImage?

    private var kind: String { Highlight.language(path) }
    private var picture: Bool { FileSheet.pictures.contains(kind) }

    var body: some View {
        HStack(spacing: 10) {
            Color.codeBackground
                .overlay {
                    if let image { Image(uiImage: image).resizable().scaledToFill() } else {
                        Image(systemName: picture ? "photo" : "text.alignleft").font(.subheadline).foregroundStyle(.secondary)
                    }
                }
                .frame(width: 38, height: 38)
                .clipShape(.rect(cornerRadius: 9, style: .continuous))
            VStack(alignment: .leading, spacing: 1) {
                Text(path.split(separator: "/").last.map(String.init) ?? path).font(.subheadline.weight(.medium)).lineLimit(1).truncationMode(.middle)
                Text(picture ? "Picture" : ["csv", "json"].contains(kind) ? "Data" : kind == "html" ? "Page" : "Document").font(.caption).foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
        }
        .padding(8)
        .background(Color.codeBackground, in: .rect(cornerRadius: 16, style: .continuous))
        .contentShape(.rect)
        .task(id: path) { if picture { image = try? await assets?.image(.file(path), most: 160) } }
    }
}
