import AnamnesisCore
import Foundation

public extension Draft {
    /// A record the user typed in.
    init(_ body: RecordBody, collection: RecordCollection = .general, documents: [String] = [], note: String? = nil) {
        self.init(collection: collection, source: Source(kind: .myself, person: nil, confidence: nil), documents: documents, note: note, body: body)
    }

    /// A new version of `record`: everything outside the body stays as it was.
    init(changing record: Record, to body: RecordBody) {
        self.init(collection: record.envelope.collection, source: record.envelope.source, documents: record.envelope.documents, note: record.envelope.note, body: body)
    }
}

/// Records the screens write, kept apart from the views so they can be tested.
enum Writing {
    /// The product, course and first instructions of a new medicine. "@0" and "@1" point at the earlier drafts.
    static func newMedicine(product: Product, course: Course, regimen: Regimen, collection: RecordCollection, note: String? = nil) -> [Draft] {
        var course = course
        if course.ingredients.isEmpty {
            course.ingredients = product.ingredients.isEmpty ? [product.brand].compactMap { $0 } : product.ingredients.map(\.name)
        }
        var regimen = regimen
        regimen.change = .start
        regimen.product = "@0"
        regimen.course = "@1"
        regimen = tidied(regimen)
        return [Draft(.product(value: product), collection: collection), Draft(.course(value: course), collection: collection, note: note),
                Draft(.regimen(value: regimen), collection: collection)]
    }

    /// With a product that exists already, only the intake is new.
    static func oneTime(product: Product, existing: String?, amount: Quantity?, at: FuzzyDate, reason: String, effect: IntakeEffect? = nil, collection: RecordCollection) -> [Draft] {
        let intake = Intake(
            product: existing ?? "@0", course: nil, regimen: nil, plannedFor: nil, happenedAt: at, status: .taken, amount: amount,
            reason: reason.isEmpty ? nil : .text(term: Term(reason)), effect: effect)
        let draft = Draft(.intake(value: intake), collection: collection)
        return existing == nil ? [Draft(.product(value: product), collection: collection), draft] : [draft]
    }

    /// Nil when the plan does not say which product it is: an intake needs one.
    static func intake(_ dose: PlannedDose, status: IntakeStatus, amount: Quantity?, at date: Date, reason: String? = nil, zone: TimeZone = .current) -> Intake? {
        guard let product = dose.product else { return nil }
        return Intake(
            product: product, course: dose.course, regimen: dose.regimen, plannedFor: dose.plannedFor, happenedAt: .minute(date, zone: zone),
            status: status, amount: status == .skipped ? nil : amount,
            reason: reason.flatMap { $0.isEmpty ? nil : .text(term: Term($0)) }, effect: nil)
    }

    /// The starting point for changing a course. Pause and stop carry no dose, product or times.
    static func change(_ change: RegimenChange, from current: Regimen, on date: Date) -> Regimen {
        var next = current
        next.change = change
        next.effectiveFrom = .day(date)
        next.reason = nil
        next.becauseOf = []
        next.decidedBy = .unknown
        next.decidedIn = nil
        next.instructions = nil
        if change == .pause || change == .stop {
            next.product = nil
            next.dose = nil
            next.schedule = nil
            next.route = nil
        }
        return next
    }

    /// The instructions a paused course goes back to.
    static func lastWithDose(_ history: [Record]) -> Regimen? {
        for record in history.reversed() {
            if case .regimen(let regimen) = record.body, regimen.change != .pause, regimen.change != .stop { return regimen }
        }
        return nil
    }

    /// A cycle, a taper, every few days and a single dose cannot be placed on days without knowing the first day.
    static func needsExactStart(_ schedule: Schedule?) -> Bool {
        switch schedule?.kind {
        case .cycle, .steps, .intervalDays, .once: return true
        case nil, .asNeeded: return false
        case .daily, .weekly, .intervalHours:
            switch schedule?.end {
            case .afterDays, .afterDoses: return true
            case .on, nil: return false
            }
        }
    }

    /// Why these instructions cannot be saved yet, or nil.
    static func problem(_ regimen: Regimen) -> LocalizedStringResource? {
        if needsExactStart(regimen.schedule), ![.day, .minute].contains(regimen.effectiveFrom.precision) {
            return "This schedule needs the exact day it starts."
        }
        if case .steps(let steps, _) = regimen.schedule?.kind, steps.isEmpty { return "Add at least one step." }
        if regimen.change == .switchProduct, regimen.product == nil { return "Choose the new product." }
        return nil
    }

    /// A taper has its doses in the steps, so a second dose beside them would contradict it.
    static func tidied(_ regimen: Regimen) -> Regimen {
        var regimen = regimen
        if case .steps = regimen.schedule?.kind { regimen.dose = nil }
        return regimen
    }

    static func allowedChanges(_ view: CourseView) -> [RegimenChange] {
        let isStopped = view.history.contains { if case .regimen(let regimen) = $0.body { regimen.change == .stop } else { false } }
        if isStopped { return [] }
        return switch view.status {
        case .paused: [.resume, .stop]
        // It ran out as scheduled, without a stop. The user can still say it went on.
        case .stopped: [.reschedule, .increase, .decrease, .stop]
        case .planned, .active, .unknown: [.increase, .decrease, .reschedule, .switchProduct, .pause, .stop]
        }
    }

    /// "Went down" with a higher number, or the reverse. Different units cannot be compared.
    static func contradicts(_ change: RegimenChange, from old: Quantity?, to new: Quantity?) -> Bool {
        guard let old, let new, old.unit == new.unit, let order = DecimalText.compare(new.value, old.value) else { return false }
        return (change == .increase && order != .orderedDescending) || (change == .decrease && order != .orderedAscending)
    }

    /// Two measurements of one reading share `context`.
    static func bloodPressure(upper: String, lower: String, at date: FuzzyDate) -> [RecordBody] {
        let context = UUID().uuidString.lowercased()
        func reading(_ text: String, _ code: String, _ value: String) -> RecordBody {
            .measurement(value: HealthMeasurement(
                kind: Term(text: text, language: "en", codes: [Code(system: "loinc", code: code, label: text)]),
                value: Quantity(value: value, unit: "mmHg", comparator: nil), happenedAt: date, device: nil, context: context))
        }
        return [reading("Systolic blood pressure", "8480-6", upper), reading("Diastolic blood pressure", "8462-4", lower)]
    }
}
