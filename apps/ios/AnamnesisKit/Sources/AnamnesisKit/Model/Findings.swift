import AnamnesisCore
import Foundation

/// One thing that a scan or an agent suggests, as the user sees it. A medicine with its product and its dose is one thing.
struct Finding: Identifiable, Equatable, Sendable {
    /// Those that others need come first, so this is also the order to save them in.
    var proposals: [Proposal]
    /// Other findings that must be saved before this one.
    var needs: Set<String>
    /// Nothing about it is unsure, and it changes no record that exists.
    var isClear: Bool

    var id: String { proposals.map(\.proposed.id).min() ?? "" }
    var records: [Record] { proposals.map(\.proposed) }
    var notes: [String] { records.compactMap(\.envelope.note) }
    var isChange: Bool { proposals.contains { $0.current != nil } }
    /// Changes with every new version, so a page never saves something that the user has not seen.
    var version: String { records.map(\.envelope.versionId).joined(separator: "/") }

    /// A dose that nobody knows is asked about, never passed over.
    var lacksDose: Bool {
        records.contains {
            guard case .regimen(let regimen) = $0.body, regimen.change != .pause, regimen.change != .stop else { return false }
            if case .steps = regimen.schedule?.kind { return false }
            return regimen.dose == nil
        }
    }

    /// Groups the waiting suggestions. `needs`: for each one, the records it points to that are not confirmed yet.
    static func make(_ proposals: [Proposal], needs all: [String: [String]]) -> [Finding] {
        let byID = Dictionary(proposals.map { ($0.proposed.id, $0) }, uniquingKeysWith: { first, _ in first })
        let ids = proposals.map(\.proposed.id)
        let needs = byID.keys.reduce(into: [String: Set<String>]()) { result, id in result[id] = Set((all[id] ?? []).filter { byID[$0] != nil && $0 != id }) }
        var group = Dictionary(uniqueKeysWithValues: byID.keys.map { ($0, $0) })
        func join(_ a: String, _ b: String) {
            guard let from = group[a], let to = group[b], from != to else { return }
            for key in byID.keys where group[key] == from { group[key] = to }
        }
        // A medicine belongs together: its course, its instructions and the product they name. A product that two medicines share stays with the first.
        var placed: Set<String> = []
        for id in ids {
            guard case .regimen(let regimen) = byID[id]?.proposed.body else { continue }
            join(id, regimen.course)
            if let product = regimen.product, placed.insert(product).inserted { join(product, id) }
        }

        func groupNeeds() -> [String: Set<String>] {
            var result: [String: Set<String>] = [:]
            for (id, targets) in needs { result[group[id]!, default: []].formUnion(targets.map { group[$0]! }.filter { $0 != group[id] }) }
            return result
        }
        func reach(_ start: String, _ edges: [String: Set<String>]) -> Set<String> {
            var seen: Set<String> = [], open = Array(edges[start] ?? [])
            while let next = open.popLast() { if seen.insert(next).inserted { open += edges[next] ?? [] } }
            return seen
        }
        // Two that need each other can only be saved together.
        let edges = groupNeeds()
        for key in edges.keys where reach(key, edges).contains(key) {
            for other in reach(key, edges) where reach(other, edges).contains(key) { join(other, key) }
        }

        // The needed ones first, inside each finding and between them.
        func sorted(_ list: [String], _ edges: [String: Set<String>]) -> [String] {
            var result: [String] = [], seen: Set<String> = []
            func visit(_ id: String) {
                guard seen.insert(id).inserted else { return }
                for next in list where edges[id]?.contains(next) == true { visit(next) }
                result.append(id)
            }
            list.forEach(visit)
            return result
        }
        let final = groupNeeds()
        var keys: [String] = []
        for id in ids where !keys.contains(group[id]!) { keys.append(group[id]!) }
        var findings: [Finding] = [], names: [String: String] = [:], clear: Set<String> = []
        for key in sorted(keys, final) {
            let members = sorted(ids.filter { group[$0] == key }, needs).compactMap { byID[$0] }
            let targets = final[key] ?? []
            var finding = Finding(proposals: members, needs: Set(targets.compactMap { names[$0] }), isClear: false)
            finding.isClear = finding.notes.isEmpty && !finding.isChange && !finding.lacksDose && targets.isSubset(of: clear)
            if finding.isClear { clear.insert(key) }
            names[key] = finding.id
            findings.append(finding)
        }
        return findings
    }

    /// Everything that cannot be saved without this one.
    static func dependents(of finding: Finding, in all: [Finding]) -> [Finding] {
        var gone: Set<String> = [finding.id]
        // Sorted, so one pass finds the whole chain.
        return all.filter { other in
            guard other.id != finding.id, !other.needs.isDisjoint(with: gone) else { return false }
            gone.insert(other.id)
            return true
        }
    }

    // MARK: In plain words

    /// "Medicine A", also when only its dose changes.
    func title(_ names: [String: String]) -> String {
        for record in records { if case .course = record.body { return record.title } }
        for record in records { if case .regimen(let regimen) = record.body { return names[regimen.course] ?? record.title } }
        return records.last?.title ?? ""
    }

    /// "5 mg, every day at 08:00"
    func detail(edited: [String: RecordBody] = [:]) -> String? {
        for record in records {
            if case .regimen(let regimen) = edited[record.envelope.versionId] ?? record.body {
                let words = regimen.shortText
                return regimen.change == .start ? words : [regimen.change.name, words].compactMap { $0 }.joined(separator: ": ")
            }
        }
        return records.last?.subtitle
    }

    var kind: RecordKind { records.contains { $0.kind == .course || $0.kind == .regimen } ? .course : records.last?.kind ?? .document }
}

extension Regimen {
    /// Dose and times. A dose that is not known is said so, never left out.
    var shortText: String? {
        if change == .pause || change == .stop { return effectiveFrom.text }
        let dose: String? = if let dose { dose.text } else if case .steps = schedule?.kind { nil } else { String(localized: "Dose not known") }
        return [dose, schedule?.text].compactMap { $0 }.joined(separator: ", ")
    }
}

/// Where waiting suggestions came from. Each source is one row under "To check".
enum FindingSource: Hashable, Sendable {
    case document(String), agent(String), other

    init(_ proposal: Proposal) {
        if let name = proposal.agentName { self = .agent(name) }
        else if let document = proposal.proposed.envelope.documents.first { self = .document(document) }
        else { self = .other }
    }
}
