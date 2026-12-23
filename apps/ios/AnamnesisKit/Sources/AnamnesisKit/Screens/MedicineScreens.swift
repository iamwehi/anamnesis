import AnamnesisCore
import SwiftUI

struct MedicinesScreen: View {
    @State private var isAdding = false
    @State private var isAddingOneTime = false

    private struct Content: Sendable {
        var courses: [CourseView]
        var known: Known
        var oneTime: [Record]
        var products: [String: Record]
    }

    var body: some View {
        NavigationStack {
            Loaded { core in
                let oneTime = try await core.list(kind: .intake).filter { if case .intake(let intake) = $0.body { intake.course == nil } else { false } }
                return Content(
                    courses: try await core.courses(today: Day.string(.now)), known: try await core.sectionKnown(section: .course),
                    oneTime: Array(oneTime.newestFirst().prefix(20)),
                    products: Dictionary(try await core.list(kind: .product).map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first }))
            } content: { data in
                List {
                    if data.courses.isEmpty { SectionAnswer(section: .course, known: data.known) }
                    group("Taking now", data.courses, .active)
                    group("Not sure if still taken", data.courses, .unknown)
                    group("Planned", data.courses, .planned)
                    group("Paused", data.courses, .paused)
                    group("Stopped or finished", data.courses, .stopped)
                    if !data.oneTime.isEmpty {
                        Section("Taken once") {
                            ForEach(data.oneTime, id: \.id) { record in
                                NavigationLink(value: Route.record(record.id)) {
                                    VStack(alignment: .leading, spacing: 2) {
                                        if case .intake(let intake) = record.body { Text(data.products[intake.product]?.title ?? record.title) }
                                        if let subtitle = record.subtitle { Text(subtitle).font(.subheadline).foregroundStyle(.secondary) }
                                    }
                                }
                            }
                        }
                    }
                }
                .insetGroups()
            }
            .navigationTitle("Medicines")
            .routes()
            .toolbar {
                ToolbarItem(placement: .primaryAction) {
                    Menu("Add", systemImage: "plus") {
                        Button("A medicine you take", systemImage: "pills") { isAdding = true }
                        Button("Something taken once", systemImage: "1.circle") { isAddingOneTime = true }
                    }
                }
            }
            .sheet(isPresented: $isAdding) { NewMedicineSheet() }
            .sheet(isPresented: $isAddingOneTime) { OneTimeSheet() }
        }
    }

    @ViewBuilder private func group(_ title: LocalizedStringKey, _ courses: [CourseView], _ status: CourseStatus) -> some View {
        let shown = courses.filter { $0.status == status }
        if !shown.isEmpty {
            Section(title) {
                ForEach(shown) { view in NavigationLink(value: Route.course(view.id)) { CourseRow(view: view) } }
            }
        }
    }
}

extension CourseView {
    /// The instructions in force, or the latest ones when none are: a planned or finished course has no current ones.
    var shownRegimen: Regimen? {
        for record in [current, history.last].compactMap({ $0 }) { if case .regimen(let regimen) = record.body { return regimen } }
        return nil
    }
}

struct CourseRow: View {
    let view: CourseView

    private var instructions: String? {
        guard let regimen = view.shownRegimen else { return nil }
        if regimen.change == .pause || regimen.change == .stop { return regimen.effectiveFrom.text }
        let dose: String? = if let dose = regimen.dose { dose.text } else if case .steps = regimen.schedule?.kind { nil } else { String(localized: "Dose not known") }
        return [dose, regimen.schedule?.text].compactMap { $0 }.joined(separator: ", ")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack {
                Text(view.course.title).font(.headline)
                if view.course.isSensitive { Image(systemName: "lock").font(.caption).foregroundStyle(.secondary).accessibilityLabel("Sensitive") }
            }
            if case .product(let product) = view.product?.body, let brand = product.brand?.text, brand != view.course.title { Text(brand).font(.subheadline) }
            if let instructions { Text(instructions).font(.subheadline).foregroundStyle(.secondary) }
        }
        .accessibilityElement(children: .combine)
    }
}

struct CourseScreen: View {
    let id: String
    @State private var change: RegimenChange?
    @State private var editing: Record?

    private struct Content: Sendable {
        var view: CourseView
        var linked: [String: Record]
        var intakes: [Record]
    }

    var body: some View {
        let id = id
        Loaded(id) { core in
            guard let view = try await core.course(id: id, today: Day.string(.now)) else {
                throw Problem(title: String(localized: "This record is not here"), message: String(localized: "It may have been marked as a mistake or deleted."))
            }
            let intakes = try await core.list(kind: .intake).filter { if case .intake(let intake) = $0.body { intake.course == id } else { false } }
            return Content(view: view, linked: try await core.linked([view.course.body] + view.history.map(\.body)), intakes: Array(intakes.newestFirst().prefix(30)))
        } content: { data in
            List {
                current(data.view)
                changes(data.view)
                Section("What changed, and why") {
                    ForEach(data.view.history.reversed(), id: \.id) { record in
                        ChangeRow(record: record, linked: data.linked)
                            .swipeActions { Button("Correct", systemImage: "pencil") { editing = record } }
                            .contextMenu { Button("Correct this entry", systemImage: "pencil") { editing = record } }
                    }
                }
                Section("About this medicine") { RecordFields(data.view.course.body, linked: data.linked) }
                if !data.intakes.isEmpty {
                    Section("Logged doses") { ForEach(data.intakes, id: \.id) { RecordLink(record: $0) } }
                }
            }
            .insetGroups()
            .navigationTitle(data.view.course.title)
            .toolbar { RecordMenu(record: data.view.course) }
            .sheet(item: $change) { ChangeSheet(view: data.view, change: $0) }
            .sheet(item: $editing) { RecordEditor(editing: $0) }
        }
        .inlineTitle()
    }

    private func current(_ view: CourseView) -> some View {
        Section {
            LabeledContent("Now", value: view.status.name)
            if case .regimen(let regimen) = view.current?.body, regimen.change != .pause, regimen.change != .stop {
                if case .steps = regimen.schedule?.kind {} else { LabeledContent("Dose", value: regimen.dose?.text ?? String(localized: "Dose not known")) }
                if let schedule = regimen.schedule { FieldRow(label: String(localized: "When"), value: schedule.text) }
                if let words = regimen.instructions?.text { FieldRow(label: String(localized: "Instructions as written"), value: words) }
            }
            if let product = view.product { NavigationLink(value: Route.record(product.id)) { LabeledContent("Product", value: product.title) } }
        } footer: {
            if view.status == .unknown { Text("The dates are too vague to say whether you take this now. Correct a date below, or add what changed.") }
        }
    }

    @ViewBuilder private func changes(_ view: CourseView) -> some View {
        let changes = Writing.allowedChanges(view)
        if changes.isEmpty {
            Section { FootnoteRow("This medicine was stopped. If you take it again, add it as a new medicine so both periods stay clear.") }
        } else {
            Section {
                ForEach(changes, id: \.self) { change in Button { self.change = change } label: { Label(change.action, systemImage: change.symbol) } }
            } header: {
                Text("Something changed?")
            } footer: {
                Text(view.status == .stopped ? "This course finished as planned." : "A change is added to the history. The earlier instructions stay as they were.")
            }
        }
    }
}

extension RegimenChange: Identifiable {
    public var id: Self { self }
    var action: LocalizedStringKey {
        switch self {
        case .start: "Start"
        case .increase: "The dose went up"
        case .decrease: "The dose went down"
        case .switchProduct: "A different product, same ingredient"
        case .reschedule: "Different times"
        case .pause: "Pause"
        case .resume: "Take it again"
        case .stop: "Stop"
        }
    }
    var symbol: String {
        switch self {
        case .start, .resume: "play"
        case .increase: "arrow.up"
        case .decrease: "arrow.down"
        case .switchProduct: "arrow.left.arrow.right"
        case .reschedule: "clock"
        case .pause: "pause"
        case .stop: "stop"
        }
    }
}
extension Record: Identifiable {}

/// One step in the course: what changed, when, and the reason with its links.
struct ChangeRow: View {
    let record: Record
    let linked: [String: Record]

    var body: some View {
        if case .regimen(let regimen) = record.body {
            VStack(alignment: .leading, spacing: 6) {
                Label(record.title, systemImage: regimen.change.symbol).font(.headline)
                Text(regimen.effectiveFrom.text).font(.subheadline)
                if let schedule = regimen.schedule { Text(schedule.text).font(.subheadline) }
                Text(why(regimen)).font(.subheadline).foregroundStyle(.secondary)
            }
            .padding(.vertical, 2)
            .accessibilityElement(children: .combine)
            ForEach(regimen.becauseOf + [regimen.decidedIn].compactMap { $0 }, id: \.self) { id in
                if let cause = linked[id] {
                    NavigationLink(value: Route(cause)) { Label(cause.title, systemImage: cause.kind.symbol).font(.subheadline) }.padding(.leading, 24)
                }
            }
        }
    }

    private func why(_ regimen: Regimen) -> String {
        let who: String? = switch regimen.decidedBy {
        case .provider(let id): linked[id].map { String(localized: "Decided by \($0.title)") }
        case .myself: String(localized: "Decided by you")
        case .unknown: nil
        }
        let reason = regimen.reason.map { String(localized: "Why: \($0)") } ?? (regimen.becauseOf.isEmpty ? String(localized: "No reason noted") : nil)
        return [reason, who].compactMap { $0 }.joined(separator: "\n")
    }
}

struct ChangeSheet: View {
    let view: CourseView
    let change: RegimenChange
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var regimen: Regimen
    @State private var checks = FormChecks()
    private let previousDose: Quantity?

    init(view: CourseView, change: RegimenChange) {
        self.view = view
        self.change = change
        // The last instructions with a dose: also what a paused course goes back to.
        let base = Writing.lastWithDose(view.history)
        previousDose = base?.dose
        let empty = Regimen(
            course: view.course.envelope.id, change: change, effectiveFrom: .day(.now), product: view.product?.envelope.id, dose: nil, route: nil,
            schedule: nil, instructions: nil, reason: nil, becauseOf: [], decidedBy: .unknown, decidedIn: nil)
        _regimen = State(initialValue: Writing.change(change, from: base ?? empty, on: .now))
    }

    /// The chosen word and the numbers disagree, for example "went down" with a higher number.
    private var contradicts: Bool { Writing.contradicts(change, from: previousDose, to: regimen.dose) }

    var body: some View {
        NavigationStack {
            Form {
                if let previousDose, change == .increase || change == .decrease {
                    Section {
                        LabeledContent("Dose before", value: previousDose.text)
                    } footer: {
                        // Nothing is wrong before the user has typed.
                        if contradicts, regimen.dose == previousDose { Text("Enter the new dose below.") } else if contradicts {
                            Text(change == .increase ? "The new dose is not higher than before. Please check the number." : "The new dose is not lower than before. Please check the number.").foregroundStyle(.red)
                        }
                    }
                }
                if change == .resume || change == .reschedule || change == .switchProduct {
                    Section { FootnoteRow("The dose and times below are copied from your last instructions. Check that they still apply.") }
                }
                RegimenFields(record: $regimen, fixesChange: true)
            }
            .formStyle(.grouped)
            .environment(checks)
            .navigationTitle(change.action)
            .inlineTitle()
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    AsyncButton("Save") {
                        _ = try await model.core.create(draft: Draft(.regimen(value: Writing.tidied(regimen)), collection: view.course.envelope.collection))
                        dismiss()
                    }
                    .disabled(!checks.isReady || contradicts || Writing.problem(regimen) != nil)
                }
            }
        }
        .interactiveDismissDisabled()
    }
}

struct NewMedicineSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var product = Product(brand: nil, ingredients: [Ingredient(name: Term(""), strength: nil)], form: .tablet, country: nil, category: .unknown)
    @State private var course = Course(ingredients: [], reasons: [], startedBy: nil, goal: nil)
    @State private var regimen = Regimen(
        course: "", change: .start, effectiveFrom: .day(.now), product: nil, dose: nil, route: nil, schedule: nil, instructions: nil,
        reason: nil, becauseOf: [], decidedBy: .unknown, decidedIn: nil)
    @State private var isSensitive = false
    @State private var checks = FormChecks()

    private var isTaper: Bool { if case .steps = regimen.schedule?.kind { true } else { false } }

    var body: some View {
        NavigationStack {
            Form {
                ProductFields(record: $product)
                Section {
                    DateField("From", $regimen.effectiveFrom)
                    if !isTaper { QuantityField("Dose each time", $regimen.dose, units: QuantityField.doseUnits) }
                } footer: {
                    if let problem = Writing.problem(regimen) { Text(problem).foregroundStyle(.red) }
                    else if !isTaper { Text("Leave the dose empty if you are not sure. It is then shown as not known.") }
                }
                Section("Times") { ScheduleFields(schedule: $regimen.schedule) }
                Section {
                    OptionalField("Instructions as written", $regimen.instructions)
                    ReferencesField("Taken for", [.condition, .symptom], $course.reasons)
                    OptionalField("Goal", $course.goal)
                    DeciderField(decider: $regimen.decidedBy)
                    ReferenceField("Decided at", [.visit], $regimen.decidedIn)
                }
                SensitiveToggle(isOn: $isSensitive)
            }
            .formStyle(.grouped)
            .environment(checks)
            .navigationTitle("Add a medicine")
            .inlineTitle()
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    AsyncButton("Save") {
                        guard case .product(let tidied) = RecordBody.product(value: product).tidied else { return }
                        var course = course
                        if case .provider(let id) = regimen.decidedBy { course.startedBy = id }
                        _ = try await model.core.createAll(drafts: Writing.newMedicine(product: tidied, course: course, regimen: regimen, collection: isSensitive ? .sensitive : .general))
                        dismiss()
                    }
                    .disabled(!RecordBody.product(value: product).isNamed || !checks.isReady || Writing.problem(regimen) != nil)
                }
            }
        }
        .interactiveDismissDisabled()
    }
}

struct OneTimeSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var existing: String?
    @State private var product = Product(brand: nil, ingredients: [], form: .tablet, country: nil, category: .unknown)
    @State private var amount: Quantity?
    @State private var date = FuzzyDate.minute(.now)
    @State private var reason = ""
    @State private var effect: IntakeEffect?
    @State private var isSensitive = false
    @State private var checks = FormChecks()

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    ReferenceField("Product", [.product], $existing)
                } footer: {
                    if existing == nil { Text("Choose one you used before, or describe it below.") }
                }
                if existing == nil { ProductFields(record: $product) }
                Section {
                    QuantityField("Amount", $amount, units: ["tablet", "capsule", "mg", "mL", "drop", "puff"])
                    DateField("When", $date)
                    LabelledField("Why") { TextField("For example: headache", text: $reason, axis: .vertical) }
                    OptionalChoicePicker("Effect", $effect)
                }
                SensitiveToggle(isOn: $isSensitive)
            }
            .formStyle(.grouped)
            .environment(checks)
            .navigationTitle("Taken once")
            .inlineTitle()
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    AsyncButton("Save") {
                        guard case .product(let tidied) = RecordBody.product(value: product).tidied else { return }
                        _ = try await model.core.createAll(drafts: Writing.oneTime(
                            product: tidied, existing: existing, amount: amount, at: date, reason: reason, effect: effect, collection: isSensitive ? .sensitive : .general))
                        dismiss()
                    }
                    .disabled((existing == nil && !RecordBody.product(value: product).isNamed) || !checks.isReady)
                }
            }
        }
    }
}

/// What an empty section means: never asked, none known, or not answered on purpose.
struct SectionAnswer: View {
    let section: RecordKind
    let known: Known
    @Environment(AppModel.self) private var model

    var body: some View {
        Section {
            switch known {
            case .present: Text("Nothing to show here.").foregroundStyle(.secondary)
            case .noneKnown:
                Label("None known", systemImage: "checkmark.circle")
                Button("Clear this answer") { answer(.notAsked) }
            case .declined:
                Label("You chose not to say", systemImage: "hand.raised")
                Button("Clear this answer") { answer(.notAsked) }
            case .notAsked:
                Label("Never asked", systemImage: "questionmark.circle")
                Button("I have none that I know of") { answer(.noneKnown) }
                Button("I prefer not to say") { answer(.declined) }
            }
        } footer: {
            switch known {
            case .notAsked: Text("A summary for a doctor says “unknown” here, not “none”.")
            case .noneKnown: Text("A summary for a doctor says that none are known.")
            default: EmptyView()
            }
        }
    }

    private func answer(_ known: Known) {
        let status = SectionStatus(section: section, known: known, askedAt: Date.now.timestamp)
        model.run { _ = try await $0.create(draft: Draft(.sectionStatus(value: status))) }
    }
}
