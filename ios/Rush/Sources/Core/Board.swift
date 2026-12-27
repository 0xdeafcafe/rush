import Foundation

/// A session as a list draws it, with a count of the runs it started
/// (they're in its Agents, not under it).
struct SessionRow: Identifiable, Hashable, Sendable {
    let session: Session
    var runs = 0
    var runsWorking = 0
    var id: String { session.key }
}

/// How the sessions that aren't at work are put together. Only matters
/// with more than one machine: with one, it's by project.
enum Grouping: String, CaseIterable, Identifiable, Sendable {
    case both, device, project
    var id: String { rawValue }
    var title: String {
        switch self {
        case .both: "Device, Then Project"
        case .device: "Device"
        case .project: "Project"
        }
    }
}

/// The sessions of one project, newest first.
struct ProjectGroup: Identifiable, Hashable, Sendable {
    let name: String
    /// The machine it's all on; nil when it's of every machine's.
    var machine: String?
    let rows: [SessionRow]
    /// The machines it has sessions on, by name.
    var machines: [String] { Set(rows.map(\.session.machine)).sorted() }
    var id: String { (machine ?? "") + "/" + name }
    var latest: Date? { rows.first?.session.updatedAt }
}

/// One heading of the list, and what's under it: projects that unfold, or
/// the sessions themselves.
struct BoardSection: Identifiable, Hashable, Sendable {
    /// The machine it's of; nil is all of them.
    let machine: String?
    var projects: [ProjectGroup] = []
    var rows: [SessionRow] = []
    var id: String { machine ?? "" }
}

/// The sessions screen's content, worked out off the UI thread: what needs
/// you, what's working, then the rest by project, by machine or by both.
struct Board: Equatable, Sendable {
    var needs: [SessionRow] = []
    var working: [SessionRow] = []
    var sections: [BoardSection] = []

    var isEmpty: Bool { needs.isEmpty && working.isEmpty && sections.isEmpty }

    static func build(_ lists: [[Session]], by grouping: Grouping = .project) -> Board {
        var b = Board()
        var rest: [[Session]] = []
        var runs: [String: (Int, Int)] = [:]
        for l in lists {
            let ids = Set(l.map(\.id))
            var quiet: [Session] = []
            for s in l {
                let run = !s.parent.isEmpty && ids.contains(s.parent)
                if run {
                    let k = s.machine + "/" + s.parent
                    runs[k, default: (0, 0)].0 += 1
                    if s.state.atWork { runs[k]!.1 += 1 }
                }
                // A run is its parent's business until it needs you.
                if s.state == .blocked { b.needs.append(SessionRow(session: s)) }
                else if run { continue }
                else if s.state.atWork { b.working.append(SessionRow(session: s)) }
                else { quiet.append(s) }
            }
            rest.append(quiet)
        }
        func count(_ r: SessionRow) -> SessionRow {
            let n = runs[r.id] ?? (0, 0)
            return SessionRow(session: r.session, runs: n.0, runsWorking: n.1)
        }
        // By name: what works changes every second, and rows that trade
        // places under a thumb are worse than any order.
        b.needs = b.needs.map(count).sorted { $0.session.name < $1.session.name }
        b.working = b.working.map(count).sorted { ($0.session.name, $0.id) < ($1.session.name, $1.id) }

        func projects(_ l: [Session], on machine: String?) -> [ProjectGroup] {
            var order: [String] = [], by: [String: [SessionRow]] = [:]
            for s in l {
                if by[s.project] == nil { order.append(s.project) }
                by[s.project, default: []].append(count(SessionRow(session: s)))
            }
            return order.map { ProjectGroup(name: $0, machine: machine, rows: by[$0]!) }
        }
        if grouping == .project || lists.count < 2 {
            var l = rest.flatMap { $0 }
            if lists.count > 1 { l.sort { ($0.updatedAt ?? .distantPast) > ($1.updatedAt ?? .distantPast) } }
            if !l.isEmpty { b.sections = [BoardSection(machine: nil, projects: projects(l, on: nil))] }
        } else {
            // In the machines' own order, which doesn't change.
            b.sections = rest.compactMap { l in
                guard let m = l.first?.machine else { return nil }
                return grouping == .both
                    ? BoardSection(machine: m, projects: projects(l, on: m))
                    : BoardSection(machine: m, rows: l.map { count(SessionRow(session: $0)) })
            }
        }
        return b
    }

    static func search(_ l: [Session], _ q: String) -> [Session] {
        let words = q.lowercased().split(separator: " ").map(String.init)
        return l.filter { s in
            let hay = [s.name, s.id, s.machine, s.cwd, s.kind, s.agentName, s.model, s.detail].joined(separator: " ").lowercased()
            return words.allSatisfy { hay.contains($0) }
        }
    }
}
