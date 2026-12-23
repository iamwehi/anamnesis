import AnamnesisCore
import Foundation

extension RecordBody {
    /// An empty record for the form, or nil when the app has no form for that kind.
    /// Anything the user must decide starts as unknown rather than as a likely answer.
    static func blank(_ kind: RecordKind, now: Date = .now) -> RecordBody? {
        let term = Term("")
        switch kind {
        case .product: return .product(value: Product(brand: nil, ingredients: [], form: .tablet, country: nil, category: .unknown))
        case .provider: return .provider(value: Provider(name: "", kind: .clinician, specialty: nil, partOf: nil, contact: nil, languages: []))
        case .appointment:
            return .appointment(value: Appointment(provider: nil, kind: .consultation, plannedFor: nil, status: .toBook, reasons: [], preparation: [], questions: [], visit: nil, replaces: nil))
        case .visit:
            return .visit(value: Visit(happenedAt: .day(now), provider: nil, mode: .inPerson, endedAt: nil, reasons: [], summary: nil, diagnoses: []))
        case .recommendation:
            return .recommendation(value: Recommendation(givenBy: nil, givenIn: nil, kind: .lifestyle, text: term, reasons: [], due: nil, repeats: nil, status: .open, statusReason: nil, actedOnBy: [], conflictsWith: []))
        case .allergy: return .allergy(value: Allergy(substance: term, kind: .allergy, reaction: nil, severity: .unknown, certainty: .unknown, firstSeen: nil, status: .active))
        case .condition: return .condition(value: Condition(name: term, status: .active, began: nil, ended: nil, bodySite: nil, diagnosedIn: nil))
        case .symptom: return .symptom(value: Symptom(name: term, began: nil, ended: nil, bodySite: nil, pattern: nil, suspectedCauses: [], checkIn: nil))
        case .labResult:
            return .labResult(value: LabResult(test: term, value: .text(text: ""), referenceRange: nil, flag: nil, takenAt: nil, reportedAt: nil, lab: nil, method: nil, panel: nil, visit: nil))
        case .measurement: return .measurement(value: HealthMeasurement(kind: term, value: Quantity(value: "", unit: "", comparator: nil), happenedAt: .minute(now), device: nil, context: nil))
        case .vaccination: return .vaccination(value: Vaccination(vaccine: term, targets: [], doseNumber: nil, lot: nil, givenAt: .day(now), givenBy: nil, country: nil))
        case .procedure: return .procedure(value: Procedure(name: term, happenedAt: .day(now), provider: nil, bodySite: nil, outcome: nil, complications: nil))
        case .imaging: return .imaging(value: Imaging(kind: term, bodySite: nil, happenedAt: .day(now), report: nil, conclusion: nil))
        case .implant: return .implant(value: Implant(name: term, model: nil, serial: nil, placedAt: nil, removedAt: nil, bodySite: nil))
        case .familyHistory: return .familyHistory(value: FamilyHistory(relation: "", condition: term, ageAtOnset: nil, status: .present))
        case .habit: return .habit(value: Habit(kind: term, amount: nil, from: nil, until: nil))
        case .course, .regimen, .intake, .symptomEntry, .sectionStatus, .document, .stream, .dailySummary, .session, .deviceAlert: return nil
        }
    }

    /// Whether `BodyForm` can change it. Instructions are editable only as a correction; a real change adds new ones.
    var isEditable: Bool {
        switch kind {
        case .sectionStatus, .stream, .dailySummary, .session, .deviceAlert: false
        default: true
        }
    }

    /// False while the one field that names the record is empty.
    var isNamed: Bool {
        func has(_ text: String) -> Bool { !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        return switch self {
        case .product(let r): has(r.brand?.text ?? "") || r.ingredients.contains { has($0.name.text) }
        case .provider(let r): has(r.name)
        case .recommendation(let r): has(r.text.text)
        case .allergy(let r): has(r.substance.text)
        case .condition(let r): has(r.name.text)
        case .symptom(let r): has(r.name.text)
        case .symptomEntry(let r): r.severity != nil || r.count != nil
        case .labResult(let r):
            if case .text(let text) = r.value { has(r.test.text) && has(text) } else { has(r.test.text) }
        case .measurement(let r): has(r.kind.text) && has(r.value.value)
        case .vaccination(let r): has(r.vaccine.text)
        case .procedure(let r): has(r.name.text)
        case .imaging(let r): has(r.kind.text)
        case .implant(let r): has(r.name.text)
        case .familyHistory(let r): has(r.relation) && has(r.condition.text)
        case .habit(let r): has(r.kind.text)
        case .course(let r): r.ingredients.contains { has($0.text) }
        case .regimen(let r): Writing.problem(r) == nil
        default: true
        }
    }

    /// Drops the empty lines a form leaves behind.
    var tidied: RecordBody {
        func filled(_ terms: [Term]) -> [Term] { terms.filter { !$0.text.trimmingCharacters(in: .whitespaces).isEmpty } }
        switch self {
        case .regimen(let r): return .regimen(value: Writing.tidied(r))
        case .product(var r): r.ingredients.removeAll { $0.name.text.trimmingCharacters(in: .whitespaces).isEmpty }; return .product(value: r)
        case .course(var r): r.ingredients = filled(r.ingredients); return .course(value: r)
        case .symptomEntry(var r): r.triggers = filled(r.triggers); return .symptomEntry(value: r)
        case .vaccination(var r): r.targets = filled(r.targets); return .vaccination(value: r)
        case .appointment(var r):
            r.preparation.removeAll { $0.trimmingCharacters(in: .whitespaces).isEmpty }
            r.questions.removeAll { $0.question.trimmingCharacters(in: .whitespaces).isEmpty }
            return .appointment(value: r)
        default: return self
        }
    }

    var payload: Any {
        switch self {
        case .product(let r): r
        case .course(let r): r
        case .regimen(let r): r
        case .intake(let r): r
        case .provider(let r): r
        case .appointment(let r): r
        case .visit(let r): r
        case .recommendation(let r): r
        case .allergy(let r): r
        case .condition(let r): r
        case .symptom(let r): r
        case .symptomEntry(let r): r
        case .labResult(let r): r
        case .measurement(let r): r
        case .vaccination(let r): r
        case .procedure(let r): r
        case .imaging(let r): r
        case .implant(let r): r
        case .familyHistory(let r): r
        case .habit(let r): r
        case .sectionStatus(let r): r
        case .document(let r): r
        case .stream(let r): r
        case .dailySummary(let r): r
        case .session(let r): r
        case .deviceAlert(let r): r
        }
    }
}
