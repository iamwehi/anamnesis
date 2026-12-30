import AnamnesisCore
import Foundation

/// Plain-English lines for any record, used by details, reviews, conflicts and search results.
public struct RecordText: Equatable, Sendable {
    public struct Field: Equatable, Sendable, Identifiable {
        public var label: String
        public var value: String
        public var id: String { label }
    }
    public struct Link: Equatable, Hashable, Sendable {
        public var label: String
        public var target: String
    }

    public private(set) var fields: [Field] = []
    public private(set) var links: [Link] = []

    private mutating func add(_ label: LocalizedStringResource, _ value: String?) {
        guard let value, !value.isEmpty else { return }
        fields.append(Field(label: String(localized: label), value: value))
    }
    private mutating func add(_ label: LocalizedStringResource, _ values: [String]) {
        add(label, values.joined(separator: "\n"))
    }
    private mutating func link(_ label: LocalizedStringResource, _ target: String?) {
        guard let target, !target.isEmpty else { return }
        links.append(Link(label: String(localized: label), target: target))
    }
    private mutating func link(_ label: LocalizedStringResource, _ targets: [String]) {
        for target in targets { link(label, target) }
    }

    public init(_ body: RecordBody) {
        switch body {
        case .product(let r):
            add("Brand", r.brand?.text)
            add("Active ingredients", r.ingredients.map { [$0.name.text, $0.strength?.text].compactMap { $0 }.joined(separator: " ") })
            add("Form", r.form.name)
            add("How you get it", r.category.name)
            add("Bought in", r.country.map { Locale.current.localizedString(forRegionCode: $0) ?? $0 })
        case .course(let r):
            add("Active ingredients", r.ingredients.map(\.text))
            add("Goal", r.goal)
            link("Taken for", r.reasons)
            link("Started by", r.startedBy)
        case .regimen(let r):
            add("Change", r.change.name)
            add("From", r.effectiveFrom.text)
            if r.change != .pause, r.change != .stop { add("Dose", r.dose?.text ?? String(localized: "Not known")) }
            add("When", r.schedule?.text)
            add("How", r.route?.text)
            add("Instructions as written", r.instructions?.text)
            add("Why", r.reason)
            switch r.decidedBy {
            case .provider(let id): link("Decided by", id)
            case .myself: add("Decided by", String(localized: "You"))
            case .unknown: add("Decided by", String(localized: "Not known"))
            }
            link("Because of", r.becauseOf)
            link("Decided at", r.decidedIn)
            link("Product", r.product)
            link("Medicine", r.course)
        case .intake(let r):
            add("What happened", r.status.name)
            add("When", r.happenedAt.text)
            add("Planned for", r.plannedFor.map { Date(timestamp: $0).formatted(date: .abbreviated, time: .shortened) })
            add("Amount", r.amount?.text)
            switch r.reason {
            case .text(let term): add("Why", term.text)
            case .symptom(let id): link("Why", id)
            case nil: break
            }
            add("Effect", r.effect?.name)
            link("Product", r.product)
            link("Medicine", r.course)
        case .provider(let r):
            add("Name", r.name)
            add("Kind", r.kind.name)
            add("Specialty", r.specialty?.text)
            add("Contact", r.contact)
            add("Languages", r.languages.map { Locale.current.localizedString(forIdentifier: $0) ?? $0 })
            link("Works at", r.partOf)
        case .appointment(let r):
            add("Kind", r.kind.name)
            add("When", r.plannedFor?.text)
            add("Status", r.status.name)
            add("To prepare", r.preparation)
            add("Questions", r.questions.map { [$0.question, $0.answer].compactMap { $0 }.joined(separator: "\n") })
            link("With", r.provider)
            link("Reason", r.reasons)
            link("Visit", r.visit)
            link("Replaces", r.replaces)
        case .visit(let r):
            add("When", r.happenedAt.text)
            add("How", r.mode.name)
            add("Ended", r.endedAt?.text)
            add("What was said", r.summary?.text)
            link("With", r.provider)
            link("Reason", r.reasons)
            link("Diagnosis", r.diagnoses)
        case .recommendation(let r):
            add("Kind", r.kind.name)
            add("In their words", r.text.text)
            add("Due", r.due?.text)
            add("Repeats", r.repeats?.text)
            add("Status", r.status.name)
            add("Why this status", r.statusReason)
            if let by = r.givenBy { link("Given by", by) } else { add("Given by", String(localized: "Not known")) }
            link("Given at", r.givenIn)
            link("For", r.reasons)
            link("Done through", r.actedOnBy)
            link("Disagrees with", r.conflictsWith)
        case .allergy(let r):
            add("Substance", r.substance.text)
            add("Kind", r.kind.name)
            add("Reaction", r.reaction?.text)
            add("Severity", r.severity.name)
            add("Certainty", r.certainty.name)
            add("First seen", r.firstSeen?.text)
            add("Status", r.status.name)
        case .condition(let r):
            add("Name", r.name.text)
            add("Status", r.status.name)
            add("Began", r.began?.text)
            add("Ended", r.ended?.text)
            add("Part of the body", r.bodySite?.text)
            link("Diagnosed at", r.diagnosedIn)
        case .symptom(let r):
            add("Name", r.name.text)
            add("Began", r.began?.text)
            add("Ended", r.ended?.text)
            add("Part of the body", r.bodySite?.text)
            add("Pattern", r.pattern)
            add("Check-in", r.checkIn?.text)
            link("Suspected cause", r.suspectedCauses)
        case .symptomEntry(let r):
            add("When", r.happenedAt.text)
            add("Severity", r.severity.map { $0 == 0 ? String(localized: "0 of 10, not present") : String(localized: "\(Int($0)) of 10") })
            add("Count", r.count.map { Int($0).formatted() })
            add("Possible triggers", r.triggers.map(\.text))
            link("Symptom", r.symptom)
            link("Related", r.related)
        case .labResult(let r):
            add("Test", r.test.text)
            add("Result", r.value.text)
            add("Lab’s own range", r.referenceRange)
            add("Lab’s flag", r.flag?.name)
            add("Sample taken", r.takenAt?.text)
            add("Reported", r.reportedAt?.text)
            add("Method", r.method)
            link("Lab", r.lab)
            link("Visit", r.visit)
        case .measurement(let r):
            add("Kind", r.kind.text)
            add("Value", r.value.text)
            add("When", r.happenedAt.text)
            add("Device", r.device.map { "\($0.maker) \($0.model)" })
        case .vaccination(let r):
            add("Vaccine", r.vaccine.text)
            add("Protects against", r.targets.map(\.text))
            add("Dose number", r.doseNumber.map { Int($0).formatted() })
            add("Lot", r.lot)
            add("When", r.givenAt.text)
            add("Country", r.country.map { Locale.current.localizedString(forRegionCode: $0) ?? $0 })
            link("Given by", r.givenBy)
        case .procedure(let r):
            add("Name", r.name.text)
            add("When", r.happenedAt.text)
            add("Part of the body", r.bodySite?.text)
            add("Outcome", r.outcome)
            add("Complications", r.complications)
            link("Done by", r.provider)
        case .imaging(let r):
            add("Kind", r.kind.text)
            add("Part of the body", r.bodySite?.text)
            add("When", r.happenedAt.text)
            add("Report", r.report?.text)
            add("Conclusion", r.conclusion?.text)
        case .implant(let r):
            add("Name", r.name.text)
            add("Model", r.model)
            add("Serial number", r.serial)
            add("Placed", r.placedAt?.text)
            add("Removed", r.removedAt?.text)
            add("Part of the body", r.bodySite?.text)
        case .familyHistory(let r):
            add("Relation", r.relation)
            add("Condition", r.condition.text)
            add("Age when it began", r.ageAtOnset.map { Int($0).formatted() })
            add("Status", r.status.name)
        case .habit(let r):
            add("Kind", r.kind.text)
            add("Amount", r.amount)
            add("From", r.from?.text)
            add("Until", r.until?.text)
        case .sectionStatus(let r):
            add("Section", String(localized: r.section.plural))
            add("Answer", r.known.name)
            add("Asked", Date(timestamp: r.askedAt).formatted(date: .abbreviated, time: .omitted))
        case .document(let r):
            add("Title", r.title)
            add("Kind", r.kind)
            add("Issued", r.issuedAt?.text)
            add("Language", r.language.map { Locale.current.localizedString(forIdentifier: $0) ?? $0 })
            add("Pages", r.pages.map { Int($0).formatted() })
            add("Expires", r.expiresAt?.text)
            link("Issued by", r.issuer)
        case .stream(let r):
            add("Kind", r.metric)
            add("Device", "\(r.device.maker) \(r.device.model)")
            add("Arrives through", r.via.name)
        case .dailySummary(let r):
            add("Kind", r.name)
            add("Day", r.dayText)
            add("Lowest", r.text(r.minimum))
            add("Average", r.text(r.average))
            add("Highest", r.text(r.maximum))
            add("Total", r.text(r.total))
            add("Part of the day with data", r.coverage.map { String(localized: "\(Int($0))%") })
        case .session(let r):
            add("Kind", r.kind.name)
            add("Began", Date(timestamp: r.began).formatted(date: .abbreviated, time: .shortened))
            add("Ended", Date(timestamp: r.ended).formatted(date: .abbreviated, time: .shortened))
        case .deviceAlert(let r):
            add("Kind", r.kind)
            add("When", r.happenedAt.text)
            add("In the device’s words", r.text)
            add("Device", "\(r.device.maker) \(r.device.model)")
        }
    }
}

public extension ResultValue {
    var text: String {
        switch self {
        case .number(let quantity): quantity.text
        case .coded(let code): code.label
        case .text(let text): text
        case .positive: String(localized: "Positive")
        case .negative: String(localized: "Negative")
        }
    }
}

public extension Product {
    var name: String {
        if let brand, !brand.text.isEmpty { return brand.text }
        let names = ingredients.map(\.name.text).filter { !$0.isEmpty }
        return names.isEmpty ? String(localized: "Unnamed product") : names.formatted(.list(type: .and))
    }
}

public extension Record {
    var id: String { envelope.id }
    var kind: RecordKind { body.kind }
    var isSensitive: Bool { envelope.collection != .general }
    var title: String { body.title }
    var subtitle: String? { body.subtitle }
}

public extension RecordBody {
    var kind: RecordKind {
        switch self {
        case .product: .product
        case .course: .course
        case .regimen: .regimen
        case .intake: .intake
        case .provider: .provider
        case .appointment: .appointment
        case .visit: .visit
        case .recommendation: .recommendation
        case .allergy: .allergy
        case .condition: .condition
        case .symptom: .symptom
        case .symptomEntry: .symptomEntry
        case .labResult: .labResult
        case .measurement: .measurement
        case .vaccination: .vaccination
        case .procedure: .procedure
        case .imaging: .imaging
        case .implant: .implant
        case .familyHistory: .familyHistory
        case .habit: .habit
        case .sectionStatus: .sectionStatus
        case .document: .document
        case .stream: .stream
        case .dailySummary: .dailySummary
        case .session: .session
        case .deviceAlert: .deviceAlert
        }
    }

    var title: String {
        let text: String = switch self {
        case .product(let r): r.name
        case .course(let r): r.ingredients.map(\.text).formatted(.list(type: .and))
        case .regimen(let r): [r.change.name, r.dose?.text].compactMap { $0 }.joined(separator: ": ")
        case .intake(let r): r.status.name
        case .provider(let r): r.name
        case .appointment(let r): r.kind.name
        case .visit(let r): String(localized: "Visit, \(r.happenedAt.text)")
        case .recommendation(let r): r.text.text
        case .allergy(let r): r.substance.text
        case .condition(let r): r.name.text
        case .symptom(let r): r.name.text
        case .symptomEntry(let r): r.severity.map { String(localized: "\(Int($0)) of 10") } ?? kind.name
        case .labResult(let r): r.test.text
        case .measurement(let r): r.kind.text
        case .vaccination(let r): r.vaccine.text
        case .procedure(let r): r.name.text
        case .imaging(let r): r.kind.text
        case .implant(let r): r.name.text
        case .familyHistory(let r): r.condition.text
        case .habit(let r): r.kind.text
        case .sectionStatus(let r): String(localized: r.section.plural)
        case .document(let r): r.title ?? r.kind
        case .stream(let r): r.metric
        case .dailySummary(let r): r.name
        case .session(let r): r.kind.name
        case .deviceAlert(let r): r.kind
        }
        return text.isEmpty ? kind.name : text
    }

    /// The one line that helps most in a list.
    var subtitle: String? {
        let parts: [String?] = switch self {
        case .product(let r): [r.form.name, r.ingredients.first?.strength?.text]
        case .course(let r): [r.goal]
        case .regimen(let r): [r.effectiveFrom.text, r.schedule?.text]
        case .intake(let r): [r.happenedAt.text, r.amount?.text]
        case .provider(let r): [r.kind.name, r.specialty?.text]
        case .appointment(let r): [r.plannedFor?.text, r.status.name]
        case .visit(let r): [r.mode.name, r.summary?.text]
        case .recommendation(let r): [r.kind.name, r.status.name, r.due?.text]
        case .allergy(let r): [r.reaction?.text, r.severity == .unknown ? nil : r.severity.name, r.certainty == .confirmed ? nil : r.certainty == .unknown ? String(localized: "Certainty not stated") : r.certainty.name]
        case .condition(let r): [r.status.name, r.began?.text]
        case .symptom(let r): [r.bodySite?.text, r.pattern]
        case .symptomEntry(let r): [r.happenedAt.text]
        case .labResult(let r): [r.value.text, r.flag?.name, r.takenAt?.text]
        case .measurement(let r): [r.value.text, r.happenedAt.text]
        case .vaccination(let r): [r.givenAt.text, r.doseNumber.map { String(localized: "Dose \(Int($0))") }]
        case .procedure(let r): [r.happenedAt.text, r.bodySite?.text]
        case .imaging(let r): [r.bodySite?.text, r.happenedAt.text]
        case .implant(let r): [r.bodySite?.text, r.placedAt?.text]
        case .familyHistory(let r): [r.relation]
        case .habit(let r): [r.amount]
        case .sectionStatus(let r): [r.known.name]
        case .document(let r): [r.title == nil ? nil : r.kind, r.issuedAt?.text]
        case .stream, .session, .deviceAlert: []
        case .dailySummary(let r): [r.text(r.total ?? r.average), r.dayText]
        }
        let text = parts.compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
        return text.isEmpty ? nil : text
    }

    /// When it happened, for sorting. Nil for records without a date.
    var date: Date? {
        switch self {
        case .regimen(let r): r.effectiveFrom.startDate
        case .intake(let r): r.happenedAt.startDate
        case .appointment(let r): r.plannedFor?.startDate
        case .visit(let r): r.happenedAt.startDate
        case .recommendation(let r): r.due?.startDate
        case .allergy(let r): r.firstSeen?.startDate
        case .condition(let r): r.began?.startDate
        case .symptom(let r): r.began?.startDate
        case .symptomEntry(let r): r.happenedAt.startDate
        case .labResult(let r): (r.takenAt ?? r.reportedAt)?.startDate
        case .measurement(let r): r.happenedAt.startDate
        case .vaccination(let r): r.givenAt.startDate
        case .procedure(let r): r.happenedAt.startDate
        case .imaging(let r): r.happenedAt.startDate
        case .implant(let r): r.placedAt?.startDate
        case .habit(let r): r.from?.startDate
        case .document(let r): r.issuedAt?.startDate
        default: nil
        }
    }
}

/// One line of a side-by-side comparison.
public struct FieldChange: Equatable, Sendable, Identifiable {
    public var label: String
    public var old: String?
    public var new: String?
    public var id: String { label }
    public var isChanged: Bool { old != new }

    /// Every field of either version, in reading order. Links are compared through `names`, or by "another record".
    public static func compare(old: RecordBody?, new: RecordBody, names: [String: String] = [:]) -> [FieldChange] {
        func lines(_ body: RecordBody) -> [(String, String)] {
            let text = RecordText(body)
            var result = text.fields.map { ($0.label, $0.value) }
            for link in text.links {
                let value = names[link.target] ?? String(localized: "Another record")
                if let index = result.firstIndex(where: { $0.0 == link.label }) { result[index].1 += "\n" + value }
                else { result.append((link.label, value)) }
            }
            return result
        }
        let before = old.map(lines) ?? [], after = lines(new)
        let previous = Dictionary(before, uniquingKeysWith: { first, _ in first })
        let present = Set(after.map(\.0))
        return after.map { FieldChange(label: $0.0, old: previous[$0.0], new: $0.1) }
            + before.filter { !present.contains($0.0) }.map { FieldChange(label: $0.0, old: $0.1, new: nil) }
    }
}
