import QuickLook
import SwiftUI

/// A file the session's agent made, as serve lists it.
struct MadeFile: Identifiable, Hashable, Sendable {
    enum Kind: String, CaseIterable, Sendable {
        case image, page, document, code, data, video, audio, archive, other

        var title: String {
            switch self {
            case .image: "Pictures"
            case .page: "Pages"
            case .document: "Documents"
            case .code: "Code"
            case .data: "Data"
            case .video: "Videos"
            case .audio: "Audio"
            case .archive: "Archives"
            case .other: "Other"
            }
        }

        var symbol: String {
            switch self {
            case .image: "photo"
            case .page: "globe"
            case .document: "doc.text"
            case .code: "chevron.left.forwardslash.chevron.right"
            case .data: "tablecells"
            case .video: "film"
            case .audio: "waveform"
            case .archive: "archivebox"
            case .other: "doc"
            }
        }
    }

    let path: String
    let name: String
    /// From the folder it's in: the project, or the one kept for it.
    let folder: String
    let kept: Bool
    let bytes: Int
    let modified: Date
    let kind: Kind
    var width = 0
    var height = 0
    /// More than serve sends.
    var big = false
    var id: String { path }

    var ext: String { name.contains(".") ? String(name.split(separator: ".").last ?? "").lowercased() : "" }

    /// Drawn as itself in the gallery.
    var pictured: Bool {
        kind == .image && !big && ["png", "jpg", "jpeg", "gif", "webp", "heic", "bmp", "tif", "tiff"].contains(ext)
    }

    /// Its first lines show in the gallery.
    var worded: Bool {
        guard bytes > 0, bytes <= 48 << 10, ext != "pdf", !["doc", "docx", "rtf", "pages", "xls", "xlsx", "db", "sqlite", "parquet"].contains(ext) else { return false }
        return [.document, .code, .data, .page].contains(kind) || ["", "conf", "env", "lock"].contains(ext)
    }

    /// Opened by the app itself; the rest by the phone's own viewer.
    var ours: Bool { pictured || ![.video, .audio, .archive].contains(kind) && !["pdf", "doc", "docx", "rtf", "pages", "xls", "xlsx", "svg"].contains(ext) }
}

extension MadeFile {
    init?(_ j: JSON) {
        guard let p = j["path"].string.nonEmpty else { return nil }
        self.init(
            path: p, name: j["name"].string.nonEmpty ?? p, folder: j["folder"].string, kept: j["root"].string == "kept",
            bytes: j["bytes"].int, modified: Date(timeIntervalSince1970: j["modified"].double / 1000),
            kind: Kind(rawValue: j["type"].string) ?? .other, width: j["width"].int, height: j["height"].int, big: j["big"].bool)
    }
}

/// How the gallery is laid out.
enum FileGrouping: String, CaseIterable, Identifiable {
    case kind, folder, recent
    var id: String { rawValue }
    var title: String { self == .kind ? "Type" : self == .folder ? "Folder" : "Recent" }

    struct Group: Identifiable, Equatable {
        let id: String
        let title: String
        let symbol: String
        var files: [MadeFile]
    }

    /// Files, newest first, under their headings; only those query names.
    func groups(_ files: [MadeFile], matching query: String = "", now: Date = .now, calendar: Calendar = .current) -> [Group] {
        let q = query.trimmingCharacters(in: .whitespaces)
        let l = files.filter { q.isEmpty || $0.name.localizedStandardContains(q) || $0.folder.localizedStandardContains(q) || $0.kind.title.localizedStandardContains(q) }
            .sorted { ($0.modified, $1.path) > ($1.modified, $0.path) }
        var out: [Group] = []
        var at: [String: Int] = [:]
        func add(_ f: MadeFile, _ id: String, _ title: String, _ symbol: String) {
            if let i = at[id] { out[i].files.append(f) } else {
                at[id] = out.count
                out.append(Group(id: id, title: title, symbol: symbol, files: [f]))
            }
        }
        switch self {
        case .kind:
            for f in l { add(f, f.kind.rawValue, f.kind.title, f.kind.symbol) }
            let order = MadeFile.Kind.allCases.map(\.rawValue)
            out.sort { order.firstIndex(of: $0.id)! < order.firstIndex(of: $1.id)! }
        case .folder:
            // The folder with the newest file first.
            for f in l {
                let top = f.kept ? "Kept for This Session" : "Project"
                add(f, (f.kept ? "k/" : "p/") + f.folder, f.folder.isEmpty ? top : f.folder, f.kept ? "tray.full" : "folder")
            }
        case .recent:
            for f in l {
                let days = calendar.dateComponents([.day], from: calendar.startOfDay(for: f.modified), to: calendar.startOfDay(for: now)).day ?? 0
                let t = days <= 0 ? "Today" : days == 1 ? "Yesterday" : days < 7 ? "This Week" : days < 31 ? "This Month" : "Earlier"
                add(f, t, t, "clock")
            }
        }
        return out
    }
}

/// What the session made, to look through: pictures as themselves, the rest
/// by their first lines, by type, by folder or by when.
struct FilesPane: View {
    let model: ConversationModel
    @AppStorage("filesBy") private var by = FileGrouping.kind
    @State private var files: [MadeFile]?
    @State private var cut = false
    @State private var failure: String?
    @State private var query = ""
    /// The sections showing all they have.
    @State private var whole: Set<String> = []
    @State private var open: MadeFile?
    @State private var look: URL?
    @State private var fetching: String?

    private static let some = 12

    private var assets: Assets { Assets(client: model.client, session: model.id) }

    var body: some View {
        let groups = by.groups(files ?? [], matching: query)
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 26) {
                if let failure, files != nil { Notice(text: failure, action: "Retry") { Task { await load() } }.card() }
                ForEach(groups) { section($0) }
                if cut && !groups.isEmpty {
                    Text("Only the newest are listed: there are more on \(model.info.machine).")
                        .font(.footnote).foregroundStyle(.secondary).frame(maxWidth: .infinity)
                }
            }
            .padding(16)
        }
        .screenBackground()
        .safeAreaBar(edge: .top) {
            if files?.isEmpty == false {
                Picker("Group By", selection: $by.animation(.snappy)) {
                    ForEach(FileGrouping.allCases) { Text($0.title).tag($0) }
                }
                .pickerStyle(.segmented)
                .padding(.horizontal, 16).padding(.bottom, 8)
            }
        }
        .scrollEdgeEffectStyle(.soft, for: .top)
        .searchable(text: $query, prompt: "Find a file")
        .overlay {
            if files == nil {
                if let failure { Failed(title: "Couldn't Load Files", text: failure, symbol: "exclamationmark.triangle") { self.failure = nil; Task { await load() } } }
                else { Skeleton() }
            } else if files?.isEmpty == true {
                ContentUnavailableView("No Files Yet", systemImage: "square.grid.2x2", description: Text("What this session writes or keeps shows here."))
            } else if groups.isEmpty {
                ContentUnavailableView.search(text: query)
            }
        }
        .environment(\.assets, assets)
        .sheet(item: $open) { FileSheet(path: $0.path).environment(\.assets, assets) }
        .quickLookPreview($look)
        .refreshable { await load() }
        .task { if files == nil { await load() } }
    }

    private func section(_ g: FileGrouping.Group) -> some View {
        let all = whole.contains(g.id) || g.files.count <= Self.some + 2
        return VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Image(systemName: g.symbol).font(.subheadline).foregroundStyle(.secondary)
                Text(g.title).font(.headline).lineLimit(1).truncationMode(.head)
                Text("\(g.files.count)").font(.subheadline).monospacedDigit().foregroundStyle(.secondary)
            }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 150), spacing: 12)], spacing: 12) {
                ForEach(all ? g.files : Array(g.files.prefix(Self.some))) { f in
                    Button { show(f) } label: { FileTile(file: f, fetching: fetching == f.path) }
                        .buttonStyle(.plain)
                        .disabled(f.big)
                        .contextMenu { menu(f) }
                }
            }
            if !all {
                Button("Show \(g.files.count - Self.some) More") { withAnimation(.snappy) { _ = whole.insert(g.id) } }
                    .buttonStyle(.glass).frame(maxWidth: .infinity)
            }
        }
    }

    @ViewBuilder
    private func menu(_ f: MadeFile) -> some View {
        if !f.big { Button("Open", systemImage: "eye") { show(f) } }
        Button("Copy Path", systemImage: "doc.on.doc") { UIPasteboard.general.string = f.path }
        ShareLink("Share Path", item: f.path)
        if !f.big { Button("Share File", systemImage: "square.and.arrow.up") { quickLook(f) } }
    }

    private func show(_ f: MadeFile) {
        if f.ours { open = f } else { quickLook(f) }
    }

    /// Fetched, then shown by the phone's own viewer, which can share it.
    private func quickLook(_ f: MadeFile) {
        guard fetching == nil else { return }
        fetching = f.path
        Task {
            defer { fetching = nil }
            do {
                let d = try await assets.data(.file(f.path))
                let dir = FileManager.default.temporaryDirectory.appending(path: "files", directoryHint: .isDirectory)
                try? FileManager.default.removeItem(at: dir)
                try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
                let u = dir.appending(path: f.name)
                try d.write(to: u, options: .completeFileProtection)
                look = u
            } catch { failure = error.localizedDescription }
        }
    }

    private func load() async {
        do {
            let v = try await model.files()
            files = v["files"].array.compactMap { MadeFile($0) }
            cut = v["cut"].bool
            failure = nil
        } catch RushError.server(404, _) {
            failure = "\(model.info.machine) runs a rush from before this. Update it there to see its files."
        } catch { if !Task.isCancelled { failure = error.localizedDescription } }
    }
}

/// One file: what it looks like, its name, and what it is.
private struct FileTile: View {
    let file: MadeFile
    let fetching: Bool
    @Environment(\.assets) private var assets
    @State private var image: UIImage?
    @State private var words: String?
    @State private var tried = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            face
                .frame(height: 118)
                .frame(maxWidth: .infinity)
                .clipped()
                .overlay { if fetching { ProgressView().padding(12).glassEffect(.regular, in: .circle) } }
            VStack(alignment: .leading, spacing: 3) {
                Text(file.name).font(.footnote.weight(.semibold)).lineLimit(1).truncationMode(.middle)
                HStack(spacing: 4) {
                    Text(file.big ? "Too big to send" : ByteCountFormatter.string(fromByteCount: Int64(file.bytes), countStyle: .file))
                    Spacer(minLength: 4)
                    Ago(date: file.modified)
                }
                .font(.caption2).foregroundStyle(.secondary).lineLimit(1)
            }
            .padding(.horizontal, 12).padding(.vertical, 9)
        }
        .background(Color.row)
        .clipShape(.rect(cornerRadius: 18, style: .continuous))
        .overlay { RoundedRectangle(cornerRadius: 18, style: .continuous).strokeBorder(.quaternary, lineWidth: 0.5) }
        .contentShape(.rect(cornerRadius: 18))
        .contentShape(.contextMenuPreview, .rect(cornerRadius: 18, style: .continuous))
        .opacity(file.big ? 0.6 : 1)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(file.name), \(file.kind.title), \(ByteCountFormatter.string(fromByteCount: Int64(file.bytes), countStyle: .file))")
        .accessibilityAddTraits(.isButton)
        .task(id: "\(file.path)\(file.modified)") { await load() }
    }

    @ViewBuilder
    private var face: some View {
        if let image {
            Color.clear.overlay { Image(uiImage: image).resizable().scaledToFill() }
                .overlay(alignment: .bottomTrailing) {
                    if file.width > 0 {
                        Text("\(file.width) × \(file.height)").font(.system(size: 10, weight: .medium)).monospacedDigit()
                            .padding(.horizontal, 7).padding(.vertical, 3).background(.ultraThinMaterial, in: .capsule).padding(6)
                    }
                }
        } else if let words {
            Text(words)
                .font(.system(size: 8, design: file.kind == .document ? .default : .monospaced))
                .foregroundStyle(.secondary)
                .lineSpacing(1.5)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .padding(11)
                .mask { LinearGradient(stops: [.init(color: .black, location: 0.6), .init(color: .clear, location: 1)], startPoint: .top, endPoint: .bottom) }
                .background(Color.codeBackground)
                .overlay(alignment: .bottomTrailing) { kindMark(13).padding(8) }
        } else {
            ZStack {
                Color.codeBackground
                if tried || !(file.pictured || file.worded) { kindMark(26) } else { kindMark(26).opacity(0.35) }
            }
        }
    }

    /// Not "badge": SwiftUI's own badge(_: Int) is a closer match for a
    /// whole number, and drew the tile inside itself without end.
    private func kindMark(_ size: CGFloat) -> some View {
        VStack(spacing: 6) {
            Image(systemName: file.kind.symbol).font(.system(size: size, weight: .medium)).foregroundStyle(.secondary)
            if size > 20 && !file.ext.isEmpty { Text(file.ext.uppercased()).font(.caption2.weight(.bold)).foregroundStyle(.secondary) }
        }
    }

    private func load() async {
        guard let assets, image == nil, words == nil else { return }
        // Not for one only scrolled past.
        try? await Task.sleep(for: .milliseconds(80))
        guard !Task.isCancelled else { return }
        if file.pictured { image = try? await assets.thumb(file) } else if file.worded { words = try? await assets.start(file) }
        if !Task.isCancelled { tried = true }
    }
}

extension Assets {
    private static let starts: NSCacheBox = NSCacheBox()

    /// The file's own look, small, kept on the phone until it changes.
    func thumb(_ f: MadeFile) async throws -> UIImage {
        let key = "\(client.peer)/\(session)/\(f.path)/\(f.modified.timeIntervalSince1970)"
        if let i = Self.starts.image(key) { return i }
        let account = client.account.id
        let had = await Task.detached { Saved.blob(account, key, in: "thumbs").flatMap { UIImage(data: $0)?.preparingForDisplay() } }.value
        if let i = had { Self.starts.set(i, key); return i }
        let d = try await data(.file(f.path))
        let i = try await Task.detached(priority: .utility) {
            let i = try Assets.small(d, most: 480)
            if let j = i.jpegData(compressionQuality: 0.8) { Saved.keep(j, account, key, in: "thumbs", most: 400) }
            return i
        }.value
        Self.starts.set(i, key)
        return i
    }

    /// Its first lines, as they'd read.
    func start(_ f: MadeFile) async throws -> String? {
        let key = "\(client.peer)/\(session)/\(f.path)/\(f.modified.timeIntervalSince1970)"
        if let s = Self.starts.text(key) { return s }
        let d = try await data(.file(f.path))
        guard let s = String(data: d, encoding: .utf8) else { return nil }
        let lines = s.split(whereSeparator: \.isNewline).lazy.filter { !$0.allSatisfy(\.isWhitespace) }.prefix(14).map { String($0.prefix(90)) }
        let t = (f.kind == .document ? lines.map { Hit.plain($0) } : lines.map { $0 }).joined(separator: "\n")
        guard !t.isEmpty else { return nil }
        Self.starts.set(t, key)
        return t
    }
}

/// What the gallery last drew.
private final class NSCacheBox: @unchecked Sendable {
    private let images = NSCache<NSString, UIImage>()
    private let texts = NSCache<NSString, NSString>()

    init() {
        images.totalCostLimit = 60 << 20
        texts.countLimit = 500
    }

    func image(_ k: String) -> UIImage? { images.object(forKey: k as NSString) }
    func text(_ k: String) -> String? { texts.object(forKey: k as NSString) as String? }
    func set(_ i: UIImage, _ k: String) { images.setObject(i, forKey: k as NSString, cost: Int(i.size.width * i.size.height * i.scale * i.scale) * 4) }
    func set(_ t: String, _ k: String) { texts.setObject(t as NSString, forKey: k as NSString) }
}
