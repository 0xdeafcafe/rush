import Foundation

/// A session as a list draws it, with a count of the runs it started
/// (they're in its Agents, not under it).
struct SessionRow: Identifiable, Hashable, Sendable {
    let session: Session
    var runs = 0
    var runsWorking = 0
    var id: String { session.key }
}

/// The sessions of one project, newest first.
struct ProjectGroup: Identifiable, Hashable, Sendable {
    let name: String
    let rows: [SessionRow]
    var id: String { name }
    var latest: Date? { rows.first?.session.updatedAt }
}

/// The sessions screen's content, worked out off the UI thread: what needs
/// you, what's working, then the rest by project.
struct Board: Equatable, Sendable {
    var needs: [SessionRow] = []
    var working: [SessionRow] = []
    var projects: [ProjectGroup] = []

    var isEmpty: Bool { needs.isEmpty && working.isEmpty && projects.isEmpty }

    static func build(_ lists: [[Session]]) -> Board {
        var b = Board()
        var rest: [Session] = []
        var runs: [String: (Int, Int)] = [:]
        for l in lists {
            let ids = Set(l.map(\.id))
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
                else { rest.append(s) }
            }
        }
        func count(_ r: SessionRow) -> SessionRow {
            let n = runs[r.id] ?? (0, 0)
            return SessionRow(session: r.session, runs: n.0, runsWorking: n.1)
        }
        // By name: what works changes every second, and rows that trade
        // places under a thumb are worse than any order.
        b.needs = b.needs.map(count).sorted { $0.session.name < $1.session.name }
        b.working = b.working.map(count).sorted { ($0.session.name, $0.id) < ($1.session.name, $1.id) }
        if lists.count > 1 { rest.sort { ($0.updatedAt ?? .distantPast) > ($1.updatedAt ?? .distantPast) } }
        var order: [String] = [], by: [String: [SessionRow]] = [:]
        for s in rest {
            if by[s.project] == nil { order.append(s.project) }
            by[s.project, default: []].append(count(SessionRow(session: s)))
        }
        b.projects = order.map { ProjectGroup(name: $0, rows: by[$0]!) }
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
