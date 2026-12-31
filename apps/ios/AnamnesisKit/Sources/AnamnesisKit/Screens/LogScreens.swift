import AnamnesisCore
import SwiftUI

/// First whose record, then what. Nothing is chosen in advance, not even the person of last time.
struct QuickLogSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var path: [LogStep] = []

    var body: some View {
        NavigationStack(path: $path) {
            Group {
                // With one person there is nobody to confuse them with.
                if model.writable.count == 1, let only = model.writable.first { KindList(person: only) { path.append($0) } }
                else {
                    PersonPicker(people: model.writable) { path.append(.kinds($0.id)) }
                }
            }
            .inlineTitle()
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } } }
            .navigationDestination(for: LogStep.self) { step in
                switch step {
                case .kinds(let id): if let person = model.person(id) { KindList(person: person) { path.append($0) } }
                case .form(let task): FormScreen(task: task) { path.append(.saved(task, $0)) }
                case .saved(let task, let shown): SavedPage(task: task, shown: shown, next: { path.append($0) }, close: { dismiss() }).navigationBarBackButtonHidden()
                case .doses(let id): if let person = model.person(id) { DosePicker(person: person) { dismiss() } }
                }
            }
        }
    }
}

/// Whose record, before a page that belongs to one person. Nobody is chosen in advance.
struct PickPersonSheet: View {
    let people: [PersonInfo]
    let pick: (PersonInfo) -> Void
    @Environment(\.dismiss) private var dismiss
    var body: some View {
        NavigationStack {
            PersonPicker(people: people) { pick($0); dismiss() }
                .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
    }
}
struct PersonPicker: View {
    let people: [PersonInfo]
    let pick: (PersonInfo) -> Void
    var body: some View {
        List(people) { person in
            Button { pick(person) } label: { PersonLabel(person: person).padding(.vertical, 6) }.foregroundStyle(.primary)
        }
        .insetGroups()
        .navigationTitle("For whom?")
        .inlineTitle()
    }
}

enum LogStep: Hashable {
    case kinds(String), form(FormTask), saved(FormTask, Shown), doses(String)
}

struct KindList: View {
    let person: PersonInfo
    let next: (LogStep) -> Void
    @Environment(AppModel.self) private var model
    private static let first = ["SymptomObserved", "MeasurementRecorded", "VisitResultRecorded", "NoteAdded"]

    static func symbol(_ type: String) -> String {
        switch type {
        case "SymptomObserved": "heart.text.square"
        case "MeasurementRecorded": "gauge.with.dots.needle.33percent"
        case "VisitResultRecorded": "stethoscope"
        case "AppointmentPlanned": "calendar"
        case "TestResultRecorded", "TestOrdered": "testtube.2"
        case "DiagnosisRecorded": "list.clipboard"
        case "MedicineDefined", "RegimenStarted", "SupplyUpdated": "pills"
        case "AllergyRecorded": "allergens"
        case "VaccinationRecorded": "syringe"
        case "PrivateRecordAdded": "lock.doc"
        case "NoteAdded": "note.text"
        case "ContactRecorded": "phone"
        default: "square.and.pencil"
        }
    }

    var body: some View {
        List {
            ForPersonSection(person: person)
            Section {
                button("Dose", "pills") { next(.doses(person.id)) }
                ForEach(Self.first.compactMap(model.book.form).filter(person.canAdd)) { row($0) }
            }
            ForEach(model.book.groups) { group in
                let rest = group.forms.filter { !Self.first.contains($0.type) && person.canAdd($0) }
                if !rest.isEmpty { Section(group.title) { ForEach(rest) { row($0) } } }
            }
        }
        .insetGroups()
        .navigationTitle("What happened?")
        .inlineTitle()
    }
    private func row(_ form: EntryForm) -> some View {
        button(form.title, Self.symbol(form.type)) { next(.form(FormTask(person: person.id, type: form.type))) }.accessibilityIdentifier(form.type)
    }
    private func button(_ title: String, _ symbol: String, action: @escaping () -> Void) -> some View {
        Button(action: action) { Label { Text(verbatim: title) } icon: { Image(systemName: symbol) }.padding(.vertical, 6) }.foregroundStyle(.primary)
    }
}

/// The medicines of one person. A dose that is planned for now is logged for its slot.
struct DosePicker: View {
    let person: PersonInfo
    let done: () -> Void
    @State private var slot: SlotRow?
    @State private var medicine: Shown?

    var body: some View {
        Loaded { [id = person.id] health in
            (try Read.json(try health.day(date: nil), as: DayPlan.self).people.first { $0.id == id }?.slots.filter(\.slot.isOpen) ?? [], try Read.json(try health.medicines(person: id), as: Medicines.self))
        } content: { open, all in
            List {
                ForPersonSection(person: person)
                if !open.isEmpty { Section("Planned today") { ForEach(open) { row in Button { slot = row } label: { LabeledContent("\(Clock.time(row.slot.local)) \(row.slot.medicineName ?? "")", value: row.dose) }.foregroundStyle(.primary) } } }
                Section("One time") {
                    ForEach(all.medicines) { one in Button { medicine = one } label: { Text(verbatim: one.line) }.foregroundStyle(.primary) }
                    if all.medicines.isEmpty { Text("Add the medicine first.").foregroundStyle(.secondary) }
                }
            }
            .insetGroups()
        }
        .navigationTitle("Dose")
        .inlineTitle()
        .sheet(item: $slot) { SlotSheet(person: person, slot: $0.slot.id, first: $0) }
        .sheet(item: $medicine) { TakeSheet(person: person, medicine: $0.id, name: $0.line, saved: done) }
    }
}

/// What was saved and for whom, and what usually comes next.
struct SavedPage: View {
    let task: FormTask
    let shown: Shown
    let next: (LogStep) -> Void
    let close: () -> Void
    @Environment(AppModel.self) private var model

    /// A visit leads to separate entries: what was tested, found, advised.
    private var more: [EntryForm] {
        let types = switch task.type {
        case "VisitResultRecorded": ["TestResultRecorded", "DiagnosisRecorded", "RecommendationRecorded", "TestOrdered", "MedicineDefined", "AppointmentPlanned"]
        case "MedicineDefined": ["RegimenStarted"]
        // An entry that came out of a visit leads back to the rest of the visit.
        default: task.refs.isEmpty ? [] : ["TestResultRecorded", "DiagnosisRecorded", "RecommendationRecorded", "MedicineDefined"]
        }
        return types.compactMap(model.book.form)
    }
    private func start(_ type: String) -> FormTask {
        let refs = task.type == "VisitResultRecorded" ? [shown.id] : task.refs
        let data: Json = type == "RegimenStarted" ? .object(["medicine": .text(shown.id), "start": .text(Clock.date(.now))]) : .object([:])
        return FormTask(person: task.person, type: type, data: data, refs: refs)
    }

    var body: some View {
        List {
            if let person = model.person(task.person) { ForPersonSection(person: person) }
            Section {
                Label("Saved", systemImage: "checkmark.circle.fill").font(.headline).foregroundStyle(.green)
                ShownRow(shown: shown)
            }
            if !more.isEmpty {
                Section(task.type == "MedicineDefined" ? "When is it taken?" : "What else came out of the visit?") {
                    ForEach(more) { form in Button { next(.form(start(form.type))) } label: { Label(form.title, systemImage: KindList.symbol(form.type)).padding(.vertical, 4) }.foregroundStyle(.primary) }
                }
            }
            Section { Button(action: close) { Wide("Done") }.buttonStyle(.main).accessibilityIdentifier("done") }.listRowBackground(Color.clear).listRowInsets(EdgeInsets())
        }
        .insetGroups()
        .navigationTitle("Saved")
        .inlineTitle()
        .onAppear { Platform.announce(String(localized: "Saved")) }
    }
}

/// One form in a sheet of its own, from a screen that knows the person.
struct FormSheet: View {
    let task: FormTask
    @Environment(\.dismiss) private var dismiss
    @State private var path: [LogStep] = []
    var body: some View {
        NavigationStack(path: $path) {
            FormScreen(task: task) { shown in
                if task.type == "MedicineDefined" || task.type == "VisitResultRecorded", task.correcting == nil { path.append(.saved(task, shown)) } else { dismiss() }
            }
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
            .navigationDestination(for: LogStep.self) { step in
                switch step {
                case .form(let task): FormScreen(task: task) { path.append(.saved(task, $0)) }
                case .saved(let task, let shown): SavedPage(task: task, shown: shown, next: { path.append($0) }, close: { dismiss() }).navigationBarBackButtonHidden()
                default: EmptyView()
                }
            }
        }
    }
}
extension FormTask: Identifiable { var id: Int { hashValue } }
