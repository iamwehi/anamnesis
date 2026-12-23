import AnamnesisCore
import Foundation

/// Which proposals belong together, and the order to accept them in.
struct ProposalPlan: Equatable, Sendable {
    /// For each proposal, the other waiting proposals it points to.
    let needs: [String: [String]]
    /// Linked proposals side by side, each group with the records others depend on first.
    let groups: [[String]]

    init(ids: [String], needs all: [String: [String]]) {
        let known = Set(ids)
        let needs = Dictionary(uniqueKeysWithValues: known.map { id in (id, (all[id] ?? []).filter { known.contains($0) && $0 != id }) })
        self.needs = needs
        var group = Dictionary(uniqueKeysWithValues: known.map { ($0, $0) })
        for (id, targets) in needs {
            for target in targets {
                let from = group[id]!, to = group[target]!
                if from != to { for key in known where group[key] == from { group[key] = to } }
            }
        }
        var seen: Set<String> = []
        var result: [[String]] = []
        for id in ids where seen.insert(group[id]!).inserted {
            result.append(Self.sorted(ids.filter { group[$0] == group[id] }, needs: needs))
        }
        groups = result
    }

    /// The checked proposals in a safe order, or nil while one still needs an unchecked one.
    func order(_ checked: Set<String>) -> [String]? {
        guard checked.allSatisfy({ (needs[$0] ?? []).allSatisfy(checked.contains) }) else { return nil }
        return groups.flatMap { $0 }.filter(checked.contains)
    }

    private static func sorted(_ ids: [String], needs: [String: [String]]) -> [String] {
        var result: [String] = [], visited: Set<String> = []
        func visit(_ id: String) {
            guard visited.insert(id).inserted else { return }
            needs[id]?.forEach(visit)
            result.append(id)
        }
        ids.forEach(visit)
        return result
    }
}
