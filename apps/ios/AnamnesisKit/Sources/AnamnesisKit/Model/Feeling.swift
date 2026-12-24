import AnamnesisCore
import Foundation

/// 0 to 10, with the words that go with it.
enum Strength {
    static let groups: [ClosedRange<Int>] = [0...0, 1...3, 4...6, 7...10]
    static func word(_ value: Int) -> String {
        switch value {
        case ...0: String(localized: "None")
        case 1...3: String(localized: "Mild")
        case 4...6: String(localized: "Moderate")
        default: String(localized: "Severe")
        }
    }
}

/// A symptom to choose from. A common one has no record until it is noted.
struct FeelingChoice: Identifiable, Hashable, Sendable {
    var name: String
    var record: Record?
    var id: String { record?.id ?? "new/" + name }
    static func == (a: Self, b: Self) -> Bool { a.id == b.id }
    func hash(into hasher: inout Hasher) { hasher.combine(id) }

    static var common: [String] {
        [String(localized: "Headache"), String(localized: "Tiredness"), String(localized: "Pain"), String(localized: "Dizziness"),
         String(localized: "Nausea"), String(localized: "Poor sleep"), String(localized: "Cough"), String(localized: "Fever")]
    }

    /// Used lately first, without those that are gone, then common ones that are not among them.
    static func load(_ core: any HealthCore) async throws -> (recent: [FeelingChoice], common: [FeelingChoice]) {
        let last = Lately(try await core.list(kind: .symptomEntry))
        let symptoms = try await core.list(kind: .symptom)
        let now = symptoms.filter { if case .symptom(let symptom) = $0.body { symptom.ended == nil } else { false } }
            .sorted { last.isBefore($0.id, $1.id) }
        return (now.prefix(6).map { FeelingChoice(name: $0.title, record: $0) }, common.filter { find($0, in: now) == nil }.map { FeelingChoice(name: $0, record: find($0, in: symptoms)) })
    }

    /// One that has the same name is used again, so a headache has one chart and not two.
    static func find(_ name: String, in symptoms: [Record]) -> Record? {
        symptoms.first { $0.title.compare(name.trimmingCharacters(in: .whitespacesAndNewlines), options: [.caseInsensitive, .diacriticInsensitive]) == .orderedSame }
    }
}

/// The symptom felt last comes first. A time has no seconds, so within one minute the one written down last does.
struct Lately {
    private var last: [String: (felt: Date, written: Int64)] = [:]

    init(_ entries: [Record]) {
        for record in entries {
            guard case .symptomEntry(let entry) = record.body else { continue }
            let this = (felt: entry.happenedAt.startDate ?? .distantPast, written: record.envelope.recordedAt)
            if let known = last[entry.symptom], known >= this { continue }
            last[entry.symptom] = this
        }
    }

    func isBefore(_ a: String, _ b: String) -> Bool {
        let a = (last[a]?.felt ?? .distantPast, last[a]?.written ?? 0, a), b = (last[b]?.felt ?? .distantPast, last[b]?.written ?? 0, b)
        return a > b
    }
}

/// Noting one symptom. Choosing a strength saves at once; everything after that changes what was saved.
@MainActor @Observable final class FeelingNote {
    let name: String
    private let core: any HealthCore
    private(set) var symptom: Record?
    private(set) var entry: Record?
    private(set) var isGone = false
    private(set) var isBusy = false
    /// To put back with "Undo". Nil when the symptom was made here.
    private let before: Record?

    init(core: any HealthCore, choice: FeelingChoice) {
        self.core = core
        name = choice.name.trimmingCharacters(in: .whitespacesAndNewlines)
        symptom = choice.record
        before = choice.record
    }

    var strength: Int? { if case .symptomEntry(let value) = entry?.body { value.severity.map(Int.init) } else { nil } }
    var note: String { entry?.envelope.note ?? "" }
    var date: Date { if case .symptomEntry(let value) = entry?.body { value.happenedAt.startDate ?? .now } else { .now } }

    private func once(_ work: () async throws -> Void) async throws {
        guard !isBusy else { return }
        isBusy = true
        defer { isBusy = false }
        try await work()
    }

    func choose(_ strength: Int, now: Date = .now) async throws {
        try await once {
            if let entry, case .symptomEntry(var value) = entry.body {
                value.severity = UInt8(strength)
                self.entry = try await core.update(id: entry.id, baseVersionId: entry.envelope.versionId, draft: Draft(changing: entry, to: .symptomEntry(value: value)))
                return
            }
            func body(_ id: String) -> RecordBody {
                .symptomEntry(value: SymptomEntry(symptom: id, happenedAt: .minute(now), severity: UInt8(strength), count: nil, triggers: [], related: []))
            }
            if let symptom {
                // It is back.
                if case .symptom(var value) = symptom.body, value.ended != nil {
                    value.ended = nil
                    self.symptom = try await core.update(id: symptom.id, baseVersionId: symptom.envelope.versionId, draft: Draft(changing: symptom, to: .symptom(value: value)))
                }
                entry = try await core.create(draft: Draft(body(symptom.id), collection: symptom.envelope.collection))
            } else {
                let new = Symptom(name: Term(name), began: nil, ended: nil, bodySite: nil, pattern: nil, suspectedCauses: [], checkIn: nil)
                let made = try await core.createAll(drafts: [Draft(.symptom(value: new)), Draft(body("@0"))])
                symptom = made.first { $0.kind == .symptom }
                entry = made.first { $0.kind == .symptomEntry }
            }
        }
    }

    func change(note: String, date: Date) async throws {
        try await once {
            guard let entry, case .symptomEntry(var value) = entry.body else { return }
            let text = note.trimmingCharacters(in: .whitespacesAndNewlines)
            let isMoved = FuzzyDate.minute(date).start != FuzzyDate.minute(self.date).start
            guard text != self.note || isMoved else { return }
            if isMoved { value.happenedAt = .minute(date) }
            var draft = Draft(changing: entry, to: .symptomEntry(value: value))
            draft.note = text.isEmpty ? nil : text
            self.entry = try await core.update(id: entry.id, baseVersionId: entry.envelope.versionId, draft: draft)
        }
    }

    func setGone(_ gone: Bool, now: Date = .now) async throws {
        try await once {
            guard let symptom, case .symptom(var value) = symptom.body else { return }
            value.ended = gone ? .day(now) : nil
            self.symptom = try await core.update(id: symptom.id, baseVersionId: symptom.envelope.versionId, draft: Draft(changing: symptom, to: .symptom(value: value)))
            isGone = gone
        }
    }

    /// Leaves the lists and charts as if nothing had been chosen. Deleting forever would need the network.
    func undo() async throws {
        try await once {
            if let entry { try await core.markError(id: entry.id, versionId: entry.envelope.versionId) }
            entry = nil
            if let before {
                if let symptom, symptom.envelope.versionId != before.envelope.versionId {
                    self.symptom = try await core.update(id: symptom.id, baseVersionId: symptom.envelope.versionId, draft: Draft(changing: before, to: before.body))
                }
            } else if let symptom {
                try await core.markError(id: symptom.id, versionId: symptom.envelope.versionId)
                self.symptom = nil
            }
            isGone = false
        }
    }
}

/// One line of "My health now".
struct SymptomGlance: Identifiable, Sendable {
    var symptom: Record
    var series: SymptomSeries
    var last: SymptomSeries.Point
    var id: String { symptom.id }

    static let days = 30

    /// Symptoms with a strength noted in the last 30 days, the latest first. Those that are gone are left out.
    static func load(_ core: any HealthCore, now: Date = .now, zone: TimeZone = .current) async throws -> [SymptomGlance] {
        let entries = try await core.list(kind: .symptomEntry), lately = Lately(entries), from = Day.adding(1 - days, to: now, zone: zone)
        return try await core.list(kind: .symptom).compactMap { symptom in
            guard case .symptom(let value) = symptom.body, value.ended == nil else { return nil }
            let series = SymptomSeries.make(symptom: symptom.id, entries: entries, courses: [], from: from, to: now, zone: zone)
            return series.points.last.map { SymptomGlance(symptom: symptom, series: series, last: $0) }
        }.sorted { lately.isBefore($0.id, $1.id) }
    }
}
