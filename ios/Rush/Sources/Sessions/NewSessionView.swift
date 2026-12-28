import SwiftUI

/// Starts a session on the picked machine: POST /api/sessions, the same
/// as rush session start there. The folder is the machine's own path.
struct NewSessionView: View {
    @Environment(AppModel.self) private var app
    @Environment(\.dismiss) private var dismiss
    var beside: Session?
    var started: (Session) -> Void

    @State private var cwd = ""
    @State private var agents: [JSON] = []
    @State private var loadingAgents = true
    @State private var loadingModels = false
    @State private var agent = ""
    @State private var models: [JSON] = []
    @State private var efforts: [String] = []
    @State private var model = ""
    @State private var effort = ""
    @State private var prompt = ""
    @State private var busy = false
    @State private var failure: String?
    @FocusState private var promptFocused: Bool

    private var folders: [String] {
        // The repositories, not each worktree in them.
        // Not a lazy filter: that runs twice, and what it had seen the first
        // time made the second differ, which crashed.
        var found: [String] = []
        for s in app.current?.sessions ?? [] {
            let r = Words.repository(s.cwd)
            if !r.isEmpty && !r.hasPrefix("/private/") && !found.contains(r) { found.append(r) }
        }
        return found
    }

    /// Its name alone, or with whose it is when two are called the same.
    private func short(_ f: String) -> String {
        let name = Words.project(f)
        return folders.count { Words.project($0) == name } > 1 ? Words.repo(f) : name
    }

    var body: some View {
        NavigationStack {
            Form {
                Group {
                    Section {
                        TextField("What should it do?", text: $prompt, axis: .vertical)
                            .font(.title3)
                            .lineLimit(3...12)
                            .focused($promptFocused)
                    }

                    Section {
                        if app.machines.count > 1 {
                            Picker("Machine", selection: Binding(get: { app.current?.id }, set: { app.picked = $0 })) {
                                ForEach(app.machines) { Text($0.name).tag(Optional($0.id)) }
                            }
                        }
                        NavigationLink {
                            FolderPicker(folders: folders, machine: app.machineName, cwd: $cwd)
                        } label: { FolderName(cwd: cwd) }
                        if !folders.isEmpty {
                            ScrollView(.horizontal, showsIndicators: false) {
                                HStack(spacing: 8) {
                                    ForEach(folders.prefix(8), id: \.self) { f in
                                        Button(short(f)) { cwd = Words.home(f) }.font(.footnote).buttonStyle(.glass)
                                    }
                                }
                            }
                        }
                    } header: {
                        Text("Where")
                    }

                    Section("Agent") {
                        Picker("Agent", selection: $agent) {
                            Text("Folder default").tag("")
                            ForEach(agents, id: \.self) { a in
                                Text(a["name"].string).tag(a["kind"].string)
                            }
                        }
                        if loadingAgents || loadingModels { ProgressView().frame(maxWidth: .infinity) }
                        if !agent.isEmpty && !loadingModels {
                            Picker("Model", selection: $model) {
                                Text("Default").tag("")
                                ForEach(models, id: \.self) { m in
                                    Text(m["note"].string.nonEmpty ?? m["id"].string).tag(m["id"].string)
                                }
                            }
                            if !efforts.isEmpty {
                                Picker("Effort", selection: $effort) {
                                    Text("Default").tag("")
                                    ForEach(efforts, id: \.self) { Text($0).tag($0) }
                                }
                                .pickerStyle(.segmented)
                            }
                        }
                    }

                    if let failure {
                        Section { Label(failure, systemImage: "exclamationmark.triangle.fill").foregroundStyle(Rush.failed) }
                    }
                }
                .listRowBackground(Color.row)
            }
            .screenBackground()
            .navigationTitle("Start Something New")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel", systemImage: "xmark") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(action: start) {
                        if busy { ProgressView() } else { Label("Start", systemImage: "arrow.up") }
                    }
                    .buttonStyle(.glassProminent)
                    .tint(Rush.accent)
                    .disabled(busy || cwd.trimmingCharacters(in: .whitespaces).isEmpty)
                }
            }
            .onAppear { promptFocused = true }
            .task(id: app.current?.id) {
                if let b = beside, let m = app.machines.first(where: { $0.name == b.machine && $0.account == b.account }),
                    app.machines.count > 1, app.current?.id != m.id
                {
                    // Its machine first; this runs again for that one.
                    app.picked = m.id
                    return
                }
                cwd = beside.map { Words.home(Words.repository($0.cwd)) } ?? folders.first.map(Words.home) ?? "~"
                agent = ""
                loadingAgents = true
                defer { loadingAgents = false }
                do {
                    agents = try await app.client?.get("/agents").array ?? []
                    failure = nil
                } catch { if !Task.isCancelled { failure = "Couldn't list the agents there. \(error.localizedDescription)" } }
            }
            .task(id: agent) {
                model = ""
                effort = ""
                models = []
                efforts = []
                guard !agent.isEmpty, let c = app.client else { return }
                loadingModels = true
                defer { loadingModels = false }
                let v = try? await c.get("/agents/\(c.escape(agent))/choices")
                models = v?["models"].array ?? []
                efforts = v?["efforts"].array.map(\.string) ?? []
            }
        }
        .presentationDetents([.large])
    }

    private func start() {
        guard let c = app.client else { return }
        busy = true
        failure = nil
        Task {
            defer { busy = false }
            do {
                let v = try await c.post("/sessions", [
                    "cwd": .string(cwd.trimmingCharacters(in: .whitespaces)), "agent": .string(agent),
                    "model": .string(model), "effort": .string(effort), "prompt": .string(prompt),
                ])
                var raw = v.object
                if raw["cwd"] == nil { raw["cwd"] = .string(cwd) }
                let s = Session(raw: .object(raw), machine: app.machineName, account: app.account?.id)
                dismiss()
                started(s)
            } catch {
                failure = error.localizedDescription
            }
        }
    }
}

/// A repository by its name, and in brackets where it is.
private struct FolderName: View {
    let cwd: String

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(Words.repo(cwd)).font(.headline).foregroundStyle(Rush.text)
            Text("(\(Words.home(cwd)))").font(.footnote).foregroundStyle(Rush.soft).lineLimit(1).truncationMode(.middle)
        }
        .accessibilityElement(children: .combine)
    }
}

/// Which repository: those the machine has worked in, by name, or a path.
private struct FolderPicker: View {
    let folders: [String]
    let machine: String
    @Binding var cwd: String
    @Environment(\.dismiss) private var dismiss
    @State private var typed = ""

    private var path: String? {
        let t = typed.trimmingCharacters(in: .whitespaces)
        return t.hasPrefix("~") || t.hasPrefix("/") ? t : nil
    }

    var body: some View {
        let found = folders.filter { Words.names(typed, $0) }
        List {
            Group {
                if let path { row(path, "Use this folder") }
                ForEach(found, id: \.self) { row($0) }
            }
            .listRowBackground(Color.row)
        }
        .screenBackground()
        .overlay {
            if found.isEmpty && path == nil {
                ContentUnavailableView("Not on \(machine) Yet", systemImage: "folder", description: Text("Rush knows the repositories it has worked in there. For another, type its path, such as ~/src/project."))
            }
        }
        .searchable(text: $typed, placement: .navigationBarDrawer(displayMode: .always), prompt: "Repository or path")
        .textInputAutocapitalization(.never)
        .autocorrectionDisabled()
        .onSubmit(of: .search) { if let p = path ?? found.first { pick(p) } }
        .navigationTitle("Where")
        .navigationBarTitleDisplayMode(.inline)
    }

    private func row(_ f: String, _ note: String? = nil) -> some View {
        Button { pick(f) } label: {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    if let note { Text(note).font(.footnote).foregroundStyle(Rush.accent) }
                    FolderName(cwd: f)
                }
                Spacer()
                if Words.home(f) == cwd { Image(systemName: "checkmark").foregroundStyle(Rush.accent).accessibilityLabel("Picked") }
            }
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
    }

    private func pick(_ f: String) {
        cwd = Words.home(f)
        dismiss()
    }
}

/// Sessions the machine's agents ran that Rush didn't start, to carry on
/// in Rush (GET /api/others, then POST /api/sessions {"resume": id}).
struct OthersView: View {
    @Environment(AppModel.self) private var app
    @Environment(\.dismiss) private var dismiss
    var started: (Session) -> Void
    @State private var others: [JSON]?
    @State private var failure: String?
    @State private var confirm: JSON?
    @State private var most = 30

    var body: some View {
        NavigationStack {
            List {
                Group {
                    if let failure { Text(failure).foregroundStyle(Rush.failed) }
                    ForEach((others ?? []).prefix(most), id: \.self) { o in
                        Button {
                            if o["live"].bool { failure = "It runs in a terminal there; carry it on in Rush once it ends." }
                            else { confirm = o }
                        } label: {
                            VStack(alignment: .leading, spacing: 4) {
                                HStack {
                                    Text(o["name"].string.nonEmpty ?? o["sessionId"].string).font(.headline).lineLimit(1)
                                    Spacer()
                                    Ago(date: o["updatedAt"].date).font(.caption).foregroundStyle(.secondary)
                                }
                                Text(Words.home(o["cwd"].string)).font(.subheadline).foregroundStyle(.secondary)
                                Text([Words.agent(o["agent"].string), o["account"].string, o["live"].bool ? "in a terminal" : ""]
                                    .filter { !$0.isEmpty }.joined(separator: " · "))
                                    .font(.caption).foregroundStyle(.secondary)
                            }
                        }
                    }
                    if let n = others?.count, n > most { Button("Show more") { most += 50 }.badge(n - most) }
                }
                .listRowBackground(Color.row)
            }
            .screenBackground()
            .overlay {
                if others == nil { Skeleton() }
                else if others?.isEmpty == true && failure == nil { ContentUnavailableView("Nothing Else Found", systemImage: "tray") }
            }
            .navigationTitle("Not started by Rush")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Close", systemImage: "xmark") { dismiss() } }
            }
            .task {
                do { others = try await app.client?.get("/others").array ?? [] } catch {
                    failure = error.localizedDescription
                    others = []
                }
            }
            .confirmationDialog(
                "Carry it on in Rush?", isPresented: Binding(get: { confirm != nil }, set: { if !$0 { confirm = nil } }),
                titleVisibility: .visible, presenting: confirm
            ) { o in
                Button("Carry on") { resume(o) }
            } message: { o in
                Text("\(o["name"].string.nonEmpty ?? "It") carries on as a Rush session on \(app.machineName), with its own agent and folder.")
            }
        }
    }

    private func resume(_ o: JSON) {
        guard let c = app.client else { return }
        Task {
            do {
                let v = try await c.post("/sessions", ["resume": o["sessionId"]])
                dismiss()
                started(Session(raw: v, machine: app.machineName, account: app.account?.id))
            } catch { failure = error.localizedDescription }
        }
    }
}
