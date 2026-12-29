import AnamnesisCore
import AnamnesisGlance
import SwiftUI

/// The fields of any record the user can write. The same form adds, corrects and checks a proposal.
struct BodyForm: View {
    @Binding var record: RecordBody

    private func bind<T>(_ value: T, _ wrap: @escaping (T) -> RecordBody) -> Binding<T> {
        Binding(get: { record.payload as? T ?? value }, set: { record = wrap($0) })
    }

    var body: some View {
        switch record {
        case .product(let r): ProductFields(record: bind(r) { .product(value: $0) })
        case .course(let r): course(bind(r) { .course(value: $0) })
        case .regimen(let r): RegimenFields(record: bind(r) { .regimen(value: $0) })
        case .intake(let r): intake(bind(r) { .intake(value: $0) })
        case .provider(let r): provider(bind(r) { .provider(value: $0) })
        case .appointment(let r): AppointmentFields(record: bind(r) { .appointment(value: $0) })
        case .visit(let r): visit(bind(r) { .visit(value: $0) })
        case .recommendation(let r): recommendation(bind(r) { .recommendation(value: $0) })
        case .allergy(let r): allergy(bind(r) { .allergy(value: $0) })
        case .condition(let r): condition(bind(r) { .condition(value: $0) })
        case .symptom(let r): symptom(bind(r) { .symptom(value: $0) })
        case .symptomEntry(let r): SymptomEntryFields(entry: bind(r) { .symptomEntry(value: $0) })
        case .labResult(let r): LabResultFields(record: bind(r) { .labResult(value: $0) })
        case .measurement(let r): measurement(bind(r) { .measurement(value: $0) })
        case .vaccination(let r): vaccination(bind(r) { .vaccination(value: $0) })
        case .procedure(let r): procedure(bind(r) { .procedure(value: $0) })
        case .imaging(let r): imaging(bind(r) { .imaging(value: $0) })
        case .implant(let r): implant(bind(r) { .implant(value: $0) })
        case .familyHistory(let r): familyHistory(bind(r) { .familyHistory(value: $0) })
        case .habit(let r): habit(bind(r) { .habit(value: $0) })
        case .document(let r): document(bind(r) { .document(value: $0) })
        case .sectionStatus, .stream, .dailySummary, .session, .deviceAlert: RecordFields(record)
        }
    }

    @ViewBuilder private func course(_ r: Binding<Course>) -> some View {
        Section("Active ingredients") { LinesField("Ingredient", add: "Add an ingredient", r.ingredients.lines) }
        Section {
            OptionalField("Goal", r.goal)
            ReferencesField("Taken for", [.condition, .symptom], r.reasons)
            ReferenceField("Started by", [.provider], r.startedBy)
        }
    }

    @ViewBuilder private func intake(_ r: Binding<Intake>) -> some View {
        Section {
            ChoicePicker("What happened", r.status)
            DateField("When", r.happenedAt)
            if r.wrappedValue.status != .skipped { QuantityField("Amount", r.amount, units: QuantityField.doseUnits) }
            OptionalChoicePicker("Effect", r.effect)
        }
        Section {
            LabelledField("Why") {
                TextField("Optional", text: Binding(
                    get: { if case .text(let term) = r.wrappedValue.reason { term.text } else { "" } },
                    set: { r.wrappedValue.reason = $0.isEmpty ? nil : .text(term: Term(text: $0, language: nil, codes: [])) }), axis: .vertical)
            }
            ReferenceField("Because of a symptom", [.symptom], Binding(
                get: { if case .symptom(let id) = r.wrappedValue.reason { id } else { nil } },
                set: { r.wrappedValue.reason = $0.map { .symptom(id: $0) } }))
        }
    }

    @ViewBuilder private func provider(_ r: Binding<Provider>) -> some View {
        Section {
            NeededField("Name") { TextField("Name", text: r.name) }
            ChoicePicker("Kind", r.kind)
            OptionalField("Specialty", r.specialty)
            ReferenceField("Works at", [.provider], r.partOf)
            OptionalField("Phone, address or link", r.contact)
        }
    }

    @ViewBuilder private func visit(_ r: Binding<Visit>) -> some View {
        Section {
            DateField("When", r.happenedAt)
            ReferenceField("With", [.provider], r.provider)
            ChoicePicker("How", r.mode)
            if r.wrappedValue.mode == .hospitalStay { DateField("Ended", r.endedAt) }
        }
        Section { OptionalField("What was said", r.summary) }
        Section {
            ReferencesField("Reason", [.condition, .symptom], r.reasons)
            ReferencesField("Diagnosis", [.condition], r.diagnoses)
        }
    }

    @ViewBuilder private func recommendation(_ r: Binding<Recommendation>) -> some View {
        Section {
            NeededField("In their words", r.text)
            ChoicePicker("Kind", r.kind)
        } footer: {
            if r.wrappedValue.kind == .returnIf { Text("Write the warning signs exactly as the clinician gave them.") }
        }
        Section {
            ReferenceField("Given by", [.provider], r.givenBy)
            ReferenceField("Given at", [.visit], r.givenIn)
            ReferencesField("For", [.condition], r.reasons)
            DateField("Due", r.due)
        }
        Section("Repeats") { ScheduleFields(schedule: r.repeats, choices: [.none, .everyDays, .weekly, .once]) }
        Section {
            ChoicePicker("Status", r.status)
            OptionalField("Why this status", r.statusReason)
            ReferencesField("Done through", [.appointment, .course, .labResult, .procedure], r.actedOnBy)
            ReferencesField("Disagrees with", [.recommendation], r.conflictsWith)
        }
    }

    @ViewBuilder private func allergy(_ r: Binding<Allergy>) -> some View {
        Section {
            NeededField("Substance", r.substance)
            ChoicePicker("Kind", r.kind)
            OptionalField("Reaction", r.reaction)
        } footer: {
            Text("For a medicine, name the active ingredient as well as the brand.")
        }
        Section {
            ChoicePicker("Severity", r.severity)
            ChoicePicker("Certainty", r.certainty)
            ChoicePicker("Status", r.status)
            DateField("First seen", r.firstSeen)
        }
    }

    @ViewBuilder private func condition(_ r: Binding<Condition>) -> some View {
        Section {
            NeededField("Name", r.name)
            ChoicePicker("Status", r.status)
            OptionalField("Part of the body", r.bodySite)
        }
        Section {
            DateField("Began", r.began)
            DateField("Ended", r.ended)
            ReferenceField("Diagnosed at", [.visit], r.diagnosedIn)
        }
    }

    @ViewBuilder private func symptom(_ r: Binding<Symptom>) -> some View {
        Section {
            TermField("Name", r.name)
            OptionalField("Part of the body", r.bodySite)
            OptionalField("Pattern", r.pattern)
        }
        Section {
            DateField("Began", r.began)
            DateField("Ended", r.ended)
            ReferencesField("Suspected cause", [.course, .intake], r.suspectedCauses)
        }
    }

    @ViewBuilder private func measurement(_ r: Binding<HealthMeasurement>) -> some View {
        Section {
            NeededField("What was measured", hint: "This and the value are enough. The rest is optional.", r.kind)
            QuantityField("Value", Binding(
                get: { r.wrappedValue.value.value.isEmpty ? nil : r.wrappedValue.value },
                set: { r.wrappedValue.value = $0 ?? Quantity(value: "", unit: r.wrappedValue.value.unit, comparator: nil) }), units: ["kg", "lb", "cm", "°C", "°F", "mmHg", "bpm", "%"], allowsNoUnit: true)
            DateField("When", r.happenedAt)
        }
    }

    @ViewBuilder private func vaccination(_ r: Binding<Vaccination>) -> some View {
        Section {
            NeededField("Vaccine", r.vaccine)
            DateField("When", r.givenAt)
            CountField("Dose number", r.doseNumber)
            OptionalField("Lot", r.lot)
            ReferenceField("Given by", [.provider], r.givenBy)
            CountryField("Country", r.country)
        }
        Section("Protects against") { LinesField("Illness", add: "Add an illness", r.targets.lines) }
    }

    @ViewBuilder private func procedure(_ r: Binding<Procedure>) -> some View {
        Section {
            NeededField("Name", r.name)
            DateField("When", r.happenedAt)
            ReferenceField("Done by", [.provider], r.provider)
            OptionalField("Part of the body", r.bodySite)
            OptionalField("Outcome", r.outcome)
            OptionalField("Complications", r.complications)
        }
    }

    @ViewBuilder private func imaging(_ r: Binding<Imaging>) -> some View {
        Section {
            NeededField("Kind, such as X-ray or MRI", r.kind)
            OptionalField("Part of the body", r.bodySite)
            DateField("When", r.happenedAt)
            OptionalField("Report", r.report)
            OptionalField("Conclusion", r.conclusion)
        }
    }

    @ViewBuilder private func implant(_ r: Binding<Implant>) -> some View {
        Section {
            NeededField("Name", r.name)
            OptionalField("Model", r.model)
            OptionalField("Serial number", r.serial)
            OptionalField("Part of the body", r.bodySite)
            DateField("Placed", r.placedAt)
            DateField("Removed", r.removedAt)
        }
    }

    @ViewBuilder private func familyHistory(_ r: Binding<FamilyHistory>) -> some View {
        Section {
            NeededField("Relation", hint: "This and the condition are enough. The rest is optional.") { TextField("For example: mother", text: r.relation) }
            TermField("Condition", r.condition)
            CountField("Age when it began", r.ageAtOnset)
        } footer: {
            Text("No name is needed.")
        }
    }

    @ViewBuilder private func habit(_ r: Binding<Habit>) -> some View {
        Section {
            NeededField("Kind, such as smoking or exercise", r.kind)
            OptionalField("Amount", r.amount)
            DateField("From", r.from)
            DateField("Until", r.until)
        }
    }

    @ViewBuilder private func document(_ r: Binding<HealthDocument>) -> some View {
        Section {
            OptionalField("Title", r.title)
            LabelledField("Kind") { TextField("For example: prescription", text: r.kind) }
            DateField("Issued", r.issuedAt)
            ReferenceField("Issued by", [.provider], r.issuer)
            DateField("Expires", r.expiresAt)
        }
    }
}

struct ProductFields: View {
    @Binding var record: Product

    var body: some View {
        Section {
            NeededField("Name on the box") { TextField("Name on the box", text: .optionalText($record.brand), axis: .vertical) }
            ChoicePicker("Form", $record.form)
            ChoicePicker("How you get it", $record.category)
            CountryField("Bought in", $record.country)
        }
        Section {
            ForEach(record.ingredients.indices, id: \.self) { index in
                let ingredient = Binding(
                    get: { record.ingredients.indices.contains(index) ? record.ingredients[index] : Ingredient(name: Term(""), strength: nil) },
                    set: { if record.ingredients.indices.contains(index) { record.ingredients[index] = $0 } })
                VStack(alignment: .leading, spacing: 12) {
                    TermField("Active ingredient", ingredient.name)
                    QuantityField("Strength", ingredient.strength, units: ["mg", "µg", "g", "mg/mL", "%", "IU"])
                }
            }
            .onDelete { record.ingredients.remove(atOffsets: $0) }
            Button("Add an ingredient", systemImage: "plus") { record.ingredients.append(Ingredient(name: Term(""), strength: nil)) }
        } header: {
            Text("Active ingredients")
        } footer: {
            Text("Brand names differ between countries. The active ingredient does not.")
        }
    }
}

struct RegimenFields: View {
    @Binding var record: Regimen
    /// Set when the screen already asked what kind of change this is.
    var fixesChange = false

    private var hasDose: Bool { record.change != .pause && record.change != .stop }
    private var isTaper: Bool { if case .steps = record.schedule?.kind { true } else { false } }

    var body: some View {
        Section {
            if !fixesChange { ChoicePicker("Change", $record.change) }
            DateField("From", $record.effectiveFrom)
        } footer: {
            if let problem = Writing.problem(record) { Text(problem).foregroundStyle(.red) }
        }
        if hasDose {
            if !isTaper {
                Section {
                    QuantityField("Dose each time", $record.dose, units: QuantityField.doseUnits)
                } footer: {
                    Text("Leave the dose empty if you are not sure. It is then shown as not known.")
                }
            }
            Section { OptionalField("How, for example by mouth", $record.route) }
            Section("Times") { ScheduleFields(schedule: $record.schedule) }
            Section {
                ReferenceField("Product", [.product], $record.product)
                OptionalField("Instructions as written", $record.instructions)
            }
        }
        Section {
            OptionalField("Why", $record.reason)
            ReferencesField("Because of", [.symptom, .labResult, .allergy, .condition, .measurement], $record.becauseOf)
            DeciderField(decider: $record.decidedBy)
            ReferenceField("Decided at", [.visit], $record.decidedIn)
        } header: {
            Text("The reason")
        } footer: {
            Text("Later you will be able to see why this changed.")
        }
    }
}

struct AppointmentFields: View {
    @Binding var record: Appointment
    @Environment(\.isNewRecord) private var isNew

    var body: some View {
        Section {
            DateField("When", $record.plannedFor)
                // Somebody who types a date in has booked it. "To book" can still be chosen.
                .onChange(of: record.plannedFor?.start) { before, now in if isNew, before == nil, now != nil, record.status == .toBook { record.status = .booked } }
            ReferenceField("With", [.provider], $record.provider)
            ChoicePicker("Kind", $record.kind)
            ChoicePicker("Status", $record.status)
            ReferencesField("Reason", [.condition, .symptom, .recommendation], $record.reasons)
        } footer: { if isNew { Text("Fill in what you know. All of it is optional.") } }
        Section("Questions to ask") {
            ForEach(record.questions.indices, id: \.self) { index in
                TextField("Question", text: Binding(
                    get: { record.questions.indices.contains(index) ? record.questions[index].question : "" },
                    set: { if record.questions.indices.contains(index) { record.questions[index].question = $0 } }), axis: .vertical)
            }
            .onDelete { record.questions.remove(atOffsets: $0) }
            Button("Add a question", systemImage: "plus") { record.questions.append(Question(question: "", answer: nil)) }
        }
        Section("To prepare") { LinesField("Something to do or bring", add: "Add a line", $record.preparation) }
    }
}

struct SymptomEntryFields: View {
    @Binding var entry: SymptomEntry

    var body: some View {
        Section {
            SeverityField(severity: $entry.severity)
        } footer: {
            Text("0 means you checked and it was not there. 10 is the worst you can imagine.")
        }
        Section {
            DateField("When", $entry.happenedAt, choices: [.minute, .day])
            CountField("How many times", $entry.count)
            ReferencesField("Related", [.intake, .measurement], $entry.related)
        }
        Section("Possible triggers") { LinesField("Trigger", add: "Add a trigger", $entry.triggers.lines) }
    }
}

/// 0 to 10. Nothing is chosen at first, so an untouched control is never saved as an answer.
struct SeverityField: View {
    @Binding var severity: UInt8?
    @ScaledMetric private var width = 44

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Severity")
                Spacer()
                Text(severity.map { String(localized: "\(Int($0)) of 10") } ?? String(localized: "Not set"))
                    .monospacedDigit().foregroundStyle(.secondary)
            }
            LazyVGrid(columns: [GridItem(.adaptive(minimum: width), spacing: 8)], spacing: 8) {
                ForEach(0...10, id: \.self) { level in
                    let isChosen = severity == UInt8(level)
                    Button { severity = isChosen ? nil : UInt8(level) } label: {
                        Text(verbatim: level.formatted()).monospacedDigit().lineLimit(1).minimumScaleFactor(0.7).frame(maxWidth: .infinity, minHeight: 44)
                            .background(isChosen ? AnyShapeStyle(Brand.fill) : AnyShapeStyle(.quaternary), in: .rect(cornerRadius: 10))
                            .foregroundStyle(isChosen ? AnyShapeStyle(.white) : AnyShapeStyle(.primary))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Severity \(level)")
                    .accessibilityAddTraits(isChosen ? .isSelected : [])
                }
            }
        }
    }
}

struct LabResultFields: View {
    @Binding var record: LabResult
    /// "A number" was chosen but no number is typed yet.
    @State private var asksNumber = false
    private enum Kind: Hashable { case number, text, positive, negative, coded }

    private var quantity: Quantity? { if case .number(let quantity) = record.value { quantity } else { nil } }
    private var kind: Kind {
        switch record.value {
        case .number: .number
        case .coded: .coded
        case .text: asksNumber ? .number : .text
        case .positive: .positive
        case .negative: .negative
        }
    }

    var body: some View {
        Section {
            NeededField("Test", hint: "This and the result are enough. The rest is optional.", $record.test)
            Picker("Result is", selection: Binding(get: { kind }, set: { new in
                asksNumber = new == .number
                switch new {
                case .number, .text: record.value = .text(text: "")
                case .positive: record.value = .positive
                case .negative: record.value = .negative
                case .coded: break
                }
            })) {
                Text("A number").tag(Kind.number)
                Text("Words").tag(Kind.text)
                Text("Positive").tag(Kind.positive)
                Text("Negative").tag(Kind.negative)
                if kind == .coded { Text("A code").tag(Kind.coded) }
            }
            switch kind {
            case .number:
                QuantityField("Result", Binding(get: { quantity }, set: { new in
                    asksNumber = true
                    record.value = new.map { .number(quantity: $0) } ?? .text(text: "")
                }), units: ["mmol/L", "mg/dL", "g/L", "g/dL", "µmol/L", "U/L", "%"], allowsNegative: true, allowsNoUnit: true)
                if let quantity {
                    OptionalChoicePicker("Written with", Binding(get: { quantity.comparator }, set: { new in
                        record.value = .number(quantity: Quantity(value: quantity.value, unit: quantity.unit, comparator: new))
                    }))
                }
            case .text:
                LabelledField("Result") {
                    TextField("Result", text: Binding(
                        get: { if case .text(let text) = record.value { text } else { "" } }, set: { record.value = .text(text: $0) }), axis: .vertical)
                }
            case .coded: LabeledContent("Result", value: record.value.text)
            case .positive, .negative: EmptyView()
            }
        }
        Section {
            OptionalField("Lab’s own range", $record.referenceRange)
            OptionalChoicePicker("Lab’s flag", $record.flag)
        } footer: {
            Text("Copy these from the report. The app does not judge results.")
        }
        Section {
            DateField("Sample taken", $record.takenAt)
            DateField("Reported", $record.reportedAt)
            ReferenceField("Lab", [.provider], $record.lab)
            ReferenceField("Visit", [.visit], $record.visit)
            OptionalField("Method", $record.method)
        }
    }
}

struct CountryField: View {
    let label: LocalizedStringKey
    @Binding var code: String?
    init(_ label: LocalizedStringKey, _ code: Binding<String?>) { self.label = label; _code = code }

    private static let countries: [(code: String, name: String)] = Locale.Region.isoRegions
        .filter { $0.identifier.count == 2 && $0.subRegions.isEmpty }
        .map { ($0.identifier, Locale.current.localizedString(forRegionCode: $0.identifier) ?? $0.identifier) }
        .sorted { $0.name.localizedCompare($1.name) == .orderedAscending }

    var body: some View {
        Picker(label, selection: $code) {
            Text("Not set").tag(String?.none)
            ForEach(Self.countries, id: \.code) { Text(verbatim: $0.name).tag(String?.some($0.code)) }
        }
        #if os(iOS)
        .pickerStyle(.navigationLink)
        #endif
    }
}
