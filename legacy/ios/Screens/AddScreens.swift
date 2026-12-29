import AnamnesisCore
import SwiftUI

/// What can be typed in. Each has one form.
enum AddKind: Hashable, Identifiable {
    case medicine, symptom, bloodPressure, record(RecordKind)

    var id: Self { self }
    static let common: [AddKind] = [.medicine, .symptom, .record(.condition), .record(.allergy), .record(.labResult), .record(.appointment)]
    static let more: [AddKind] = [.bloodPressure] + [RecordKind.measurement, .visit, .vaccination, .procedure, .imaging, .recommendation, .provider, .implant, .familyHistory, .habit].map(AddKind.record)

    var title: String {
        switch self {
        case .medicine: String(localized: "Medicine")
        case .symptom: RecordKind.symptom.name
        case .bloodPressure: String(localized: "Blood pressure")
        case .record(let kind): kind.name
        }
    }
    var symbol: String {
        switch self {
        case .medicine: "pills"
        case .symptom: RecordKind.symptom.symbol
        case .bloodPressure: "heart"
        case .record(let kind): kind.symbol
        }
    }
}

/// The form of a kind. A symptom is noted in the same way as under "How do I feel?", with its own "Saved".
private struct AddForm: View {
    let kind: AddKind
    let onSaved: @MainActor ([Record]) -> Void
    var onNoted: () -> Void = {}

    var body: some View {
        switch kind {
        case .medicine: NewMedicineSheet(onSaved: onSaved)
        case .symptom: FeelingSheet(onDone: onNoted)
        case .bloodPressure: BloodPressureSheet(onSaved: onSaved)
        case .record(let kind): RecordEditor(adding: kind) { onSaved([$0]) }
        }
    }
}

/// "What do you want to add?" All kinds, or only those of a group.
struct AddSheet: View {
    var only: [AddKind]?
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var adding: AddKind?
    @State private var saved: [Record] = []
    @State private var showsMore = false
    @State private var isNoted = false

    var body: some View {
        NavigationStack {
            if saved.isEmpty { list } else { SavedPage(records: saved, onUndone: { saved = [] }, onDone: { dismiss() }) }
        }
        .sheet(item: $adding, onDismiss: { if isNoted { dismiss() } }) { kind in
            AddForm(kind: kind) { saved = $0 } onNoted: { isNoted = true }
        }
    }

    private var list: some View {
        List {
            Section {
                rows(only ?? AddKind.common)
                if only == nil, !showsMore { row(String(localized: "More"), "ellipsis.circle") { withAnimation { showsMore = true } } }
            }
            if only == nil {
                if showsMore { Section("More") { rows(AddKind.more) } }
                Section {
                    Button {
                        model.scansNext = true
                        dismiss()
                    } label: { Label("Scan a document instead", systemImage: "doc.viewfinder").font(.title3).padding(.vertical, 8) }
                }
            }
        }
        .insetGroups()
        .navigationTitle("What do you want to add?")
        .inlineTitle()
        .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
    }

    private func rows(_ kinds: [AddKind]) -> some View { ForEach(kinds) { kind in row(kind.title, kind.symbol) { adding = kind } } }
    private func row(_ title: String, _ symbol: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Label { Text(verbatim: title).foregroundStyle(Color.primary) } icon: { Image(systemName: symbol) }
                .font(.title3).padding(.vertical, 8).frame(maxWidth: .infinity, alignment: .leading).contentShape(.rect)
        }
    }
}

extension View {
    /// "Add" inside a group: straight to the form, or first to a short list when the group has several kinds.
    func addButton(_ kinds: [AddKind]) -> some View { modifier(AddButton(kinds: kinds)) }
}

private struct AddButton: ViewModifier {
    let kinds: [AddKind]
    @State private var adding: AddKind?
    @State private var isChoosing = false
    @State private var saved: [Record] = []
    @State private var isShowingSaved = false

    func body(content: Content) -> some View {
        content
            .toolbar { ToolbarItem(placement: .primaryAction) { Button("Add") { if kinds.count == 1 { adding = kinds[0] } else { isChoosing = true } } } }
            .sheet(isPresented: $isChoosing) { AddSheet(only: kinds) }
            .sheet(item: $adding, onDismiss: { isShowingSaved = !saved.isEmpty }) { kind in AddForm(kind: kind) { saved = $0 } }
            .sheet(isPresented: $isShowingSaved, onDismiss: { saved = [] }) {
                NavigationStack { SavedPage(records: saved, onUndone: { isShowingSaved = false }, onDone: { isShowingSaved = false }) }
            }
    }
}

// MARK: Saved

/// One thing on the page "Saved", after a scan and after typing.
struct SavedItem: Identifiable, Equatable {
    var id: String
    var title: String
    var detail: String?
    var kind: RecordKind
    /// Set for a medicine: the one that reminders are for.
    var course: String?

    /// A medicine is three records and one thing for the user.
    static func make(_ records: [Record]) -> [SavedItem] {
        guard let course = records.first(where: { $0.kind == .course }) else {
            return records.map { SavedItem(id: $0.id, title: $0.title, detail: $0.kind.name, kind: $0.kind) }
        }
        let regimen = records.lazy.compactMap { if case .regimen(let regimen) = $0.body { regimen } else { nil } }.first
        let product = records.first { $0.kind == .product }
        return [SavedItem(id: course.id, title: (product ?? course).title, detail: regimen?.shortText, kind: .course, course: course.id)]
    }
}

/// What was saved, and the offers that fit: reminders for a medicine, the calendar for an appointment.
struct SavedItems: View {
    let items: [SavedItem]
    @Environment(AppModel.self) private var model
    @State private var reminding: Reminding?
    private struct Reminding: Identifiable { var id: String }

    var body: some View {
        ForEach(items) { item in
            Label {
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: item.title).font(.headline)
                    if let detail = item.detail { Text(verbatim: detail).font(.subheadline).foregroundStyle(.secondary) }
                }
            } icon: { Image(systemName: item.kind.symbol).foregroundStyle(.tint) }
                .labelStyle(RowLabels()).accessibilityElement(children: .combine)
        }
        ForEach(items) { item in
            if let course = item.course, model.medicines.states[course] == nil {
                Button { reminding = Reminding(id: course) } label: { Label("Add reminders for \(item.title)", systemImage: "bell.badge").labelStyle(RowLabels()).frame(maxWidth: .infinity) }.buttonStyle(.bordered).buttonBorderShape(.roundedRectangle(radius: 20)).controlSize(.large)
            }
        }
        .sheet(item: $reminding) { AddRemindersSheet(course: $0.id) }
        if items.contains(where: { $0.kind == .appointment }) { CalendarOffer() }
    }
}

/// After typing something in.
struct SavedPage: View {
    let records: [Record]
    let onUndone: () -> Void
    let onDone: () -> Void
    @Environment(AppModel.self) private var model

    var body: some View {
        StepPage(title: "Saved", symbol: "checkmark.circle", tint: .green) {
            SavedItems(items: SavedItem.make(records))
        } actions: {
            Button(action: onDone) { Wide("Done") }.buttonStyle(.main)
            AsyncButton { try await model.undo(records); onUndone() } label: { Wide("Undo") }.buttonStyle(.bordered)
        }
        .navigationBarBackButtonHidden()
    }
}
