import AnamnesisCore
import SwiftUI

/// The plain list of everything. A new group needs one case here and one screen in `Route`.
enum RecordGroup: CaseIterable, Identifiable {
    case medicines, conditions, allergies, results, visits, vaccinations, symptoms, daily, documents, other

    var id: Self { self }
    var kinds: [RecordKind] {
        switch self {
        case .medicines: [.course]
        case .conditions: [.condition]
        case .allergies: [.allergy]
        case .results: [.labResult, .measurement, .imaging]
        case .visits: [.appointment, .visit, .recommendation, .procedure]
        case .vaccinations: [.vaccination]
        case .symptoms: [.symptom]
        case .daily: [.dailySummary]
        case .documents: [.document]
        case .other: [.implant, .familyHistory, .habit, .provider]
        }
    }
    var title: LocalizedStringResource {
        switch self {
        case .medicines: "Medicines"
        case .conditions: "Conditions"
        case .allergies: "Allergies"
        case .results: "Results"
        case .visits: "Visits and appointments"
        case .vaccinations: "Vaccinations"
        case .symptoms: "Symptoms"
        case .daily: "Steps, sleep and weight"
        case .documents: "Documents"
        case .other: "Other"
        }
    }
    /// What "Add" offers inside the group.
    var toAdd: [AddKind] {
        switch self {
        case .results: [.record(.labResult), .bloodPressure, .record(.measurement), .record(.imaging)]
        case .daily: [] // It comes from the health store.
        default: kinds.map(AddKind.record)
        }
    }
    /// The imported weights are one a day, and stand with the steps and the sleep.
    func records(_ core: any HealthCore, _ kind: RecordKind) async throws -> [Record] {
        let all = try await core.list(kind: kind)
        return kind == .measurement ? all.filter { !$0.isImportedWeight } : all
    }
    var symbol: String { self == .other ? "ellipsis.circle" : kinds[0].symbol }
    var route: Route {
        switch self {
        case .medicines: .medicines
        case .visits: .visits
        case .symptoms: .symptoms
        case .daily: .daily
        case .results, .other: .group(self)
        default: .section(kinds[0])
        }
    }
}

struct RecordsScreen: View {
    @Environment(AppModel.self) private var model
    @State private var search = ""
    private struct Row: Sendable, Identifiable { var group: RecordGroup; var count: Int; var id: RecordGroup { group } }

    var body: some View {
        NavigationStack {
            Group {
                if search.trimmingCharacters(in: .whitespaces).isEmpty { hub } else { results }
            }
            .navigationTitle("Records")
            .searchable(text: $search, prompt: "Search your records")
            .routes()
            .toolbar {
                ToolbarItem(placement: .primaryAction) {
                    Button("Add") { model.isAdding = true }
                }
            }
        }
    }

    private var hub: some View {
        Loaded { core in
            var rows: [Row] = []
            for group in RecordGroup.allCases {
                var count = 0
                for kind in group.kinds { count += try await group.records(core, kind).count }
                if group == .daily { count += try await core.list(kind: .measurement).filter(\.isImportedWeight).count }
                // An allergy that nobody asked about is dangerous, so this group shows also when it is empty.
                let known = try await core.sectionKnown(section: .allergy)
                if count > 0 || (group == .allergies && known == .notAsked) { rows.append(Row(group: group, count: count)) }
            }
            return rows
        } content: { rows in
            List {
                Section {
                    ForEach(rows) { row in
                        NavigationLink(value: row.group.route) {
                            LabeledContent {
                                if row.group == .daily { EmptyView() } else if row.count > 0 { Text(verbatim: row.count.formatted()) } else { Text("Not asked yet") }
                            } label: { Label { Text(row.group.title) } icon: { Image(systemName: row.group.symbol) }.labelStyle(RowLabels()) }
                                .padding(.vertical, 6)
                        }
                    }
                }
                if rows.contains(where: { $0.count > 0 }) {
                    Section { NavigationLink(value: Route.summary) { Label("Summary for a doctor", systemImage: "doc.richtext").padding(.vertical, 6) } }
                }
            }
            .insetGroups()
        }
        .refreshable { await model.syncNow() }
    }

    private var results: some View {
        let text = search
        return Loaded("search/" + text) { core in
            // Wait for a pause in the typing.
            try await Task.sleep(for: .milliseconds(250))
            return try await core.search(text: text)
        } content: { records in
            List(records, id: \.id) { RecordLink(record: $0, showsKind: true) }
                .overlay { if records.isEmpty { ContentUnavailableView.search(text: text) } }
        }
    }
}

/// Several kinds in one list, such as test results and measurements.
struct GroupScreen: View {
    let group: RecordGroup
    private struct Part: Sendable, Identifiable { var kind: RecordKind; var records: [Record]; var id: RecordKind { kind } }

    var body: some View {
        let group = group
        Loaded(String(describing: group)) { core in
            var parts: [Part] = []
            for kind in group.kinds { parts.append(Part(kind: kind, records: try await group.records(core, kind).newestFirst())) }
            return parts.filter { !$0.records.isEmpty }
        } content: { parts in
            List { ForEach(parts) { part in Section(part.kind.pluralName) { ForEach(part.records, id: \.id) { RecordLink(record: $0) } } } }.insetGroups()
        }
        .navigationTitle(Text(group.title))
        .inlineTitle()
        .addButton(group.toAdd)
    }
}

extension RecordKind { var pluralName: String { String(localized: plural) } }

struct SectionScreen: View {
    let kind: RecordKind
    private struct Content: Sendable { var records: [Record]; var known: Known }

    var body: some View {
        let kind = kind
        Loaded(String(describing: kind)) { core in
            Content(records: try await core.list(kind: kind).newestFirst(), known: try await core.sectionKnown(section: kind))
        } content: { data in
            List {
                if data.records.isEmpty { SectionAnswer(section: kind, known: data.known) }
                ForEach(data.records, id: \.id) { RecordLink(record: $0) }
            }
            .insetGroups()
        }
        .navigationTitle(Text(kind.plural))
        .inlineTitle()
        .modifier(SectionAdd(kind: kind))
    }
}

/// A document is scanned, not typed.
private struct SectionAdd: ViewModifier {
    let kind: RecordKind
    @Environment(AppModel.self) private var model

    func body(content: Content) -> some View {
        if kind == .document {
            content.toolbar { ToolbarItem(placement: .primaryAction) { Button("Scan") { model.isScanning = true } } }
        } else {
            content.addButton(kind == .measurement ? [.bloodPressure, .record(.measurement)] : [.record(kind)])
        }
    }
}

struct BloodPressureSheet: View {
    var onSaved: @MainActor ([Record]) -> Void = { _ in }
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var upper = ""
    @State private var lower = ""
    private enum Field { case upper, lower }
    @FocusState private var focus: Field?
    @State private var date = FuzzyDate.minute(.now)
    @State private var isSensitive = false

    private var values: (String, String)? {
        guard let upper = DecimalText.normalise(upper), let lower = DecimalText.normalise(lower) else { return nil }
        return (upper, lower)
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    LabelledField("Upper number (mmHg)") { TextField("Upper number (mmHg)", text: $upper).keyboard(.number).focused($focus, equals: .upper) }
                    LabelledField("Lower number (mmHg)") { TextField("Lower number (mmHg)", text: $lower).keyboard(.number).focused($focus, equals: .lower) }
                    DateField("When", $date)
                } footer: {
                    if let values, DecimalText.compare(values.0, values.1) != .orderedDescending { Text("The upper number is usually the higher one. Please check.").foregroundStyle(.red) }
                }
                SensitiveToggle(isOn: $isSensitive)
            }
            .formStyle(.grouped).scrollDismissesKeyboard(.interactively)
            .navigationTitle("Blood pressure")
            .inlineTitle()
            .toolbar {
                #if os(iOS)
                // The number keys have no key for the next field, and the keyboard may hide it.
                ToolbarItemGroup(placement: .keyboard) {
                    Spacer()
                    if focus == .upper { Button("Next") { focus = .lower } } else { Button("Done") { focus = nil } }
                }
                #endif
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    AsyncButton("Save") {
                        guard let values else { return }
                        let drafts = Writing.bloodPressure(upper: values.0, lower: values.1, at: date).map { Draft($0, collection: isSensitive ? .sensitive : .general) }
                        let saved = try await model.core.createAll(drafts: drafts)
                        onSaved(saved)
                        dismiss()
                    }
                    .disabled(values == nil)
                }
            }
        }
    }
}

struct RecordScreen: View {
    let id: String
    private struct Content: Sendable { var record: Record; var linked: [String: Record]; var documents: [Record] }

    var body: some View {
        let id = id
        Loaded(id) { core in
            let record = try await core.required(id)
            var documents: [Record] = []
            for document in record.envelope.documents { if let found = try await core.get(id: document) { documents.append(found) } }
            return Content(record: record, linked: try await core.linked([record.body]), documents: documents)
        } content: { data in
            List {
                Section { RecordFields(data.record.body, linked: data.linked) }
                if let note = data.record.envelope.note { Section("Note") { Text(note).textSelection(.enabled) } }
                if !data.documents.isEmpty { Section("Documents") { ForEach(data.documents, id: \.id) { RecordLink(record: $0) } } }
                Section {
                    LabeledContent("From", value: data.record.envelope.source.kind.name)
                    LabeledContent("Entered") { Text(Date(timestamp: data.record.envelope.recordedAt), format: .dateTime.day().month().year()) }
                    if data.record.isSensitive { Label("Kept as sensitive", systemImage: "lock") }
                }
            }
            .insetGroups()
            .navigationTitle(data.record.title)
            .toolbar { RecordMenu(record: data.record) }
        }
        .inlineTitle()
    }
}

/// Every version, newest first. Nothing is ever overwritten.
struct HistoryScreen: View {
    let id: String
    @Environment(\.dismiss) private var dismiss
    private struct Content: Sendable { var versions: [Record]; var names: [String: String]; var authors: [String: String] }

    var body: some View {
        let id = id
        NavigationStack {
            Loaded(id) { core in
                let versions = try await core.history(id: id)
                let authors = Dictionary((try? await core.agents())?.map { ($0.id, $0.name) } ?? [], uniquingKeysWith: { first, _ in first })
                return Content(versions: versions, names: try await core.linked(versions.map(\.body)).mapValues(\.title), authors: authors)
            } content: { data in
                List(Array(data.versions.enumerated().reversed()), id: \.element.envelope.versionId) { index, version in
                    Section {
                        ForEach(FieldChange.compare(old: index > 0 ? data.versions[index - 1].body : nil, new: version.body, names: data.names).filter { index == 0 || $0.isChanged }) { change in
                            ChangeLine(change: change, showsOld: index > 0)
                        }
                        LabeledContent("This version", value: version.envelope.state.name)
                    } header: {
                        Text("Version \(Int(version.envelope.version))")
                    } footer: {
                        let date = Date(timestamp: version.envelope.recordedAt).formatted(date: .abbreviated, time: .shortened)
                        Text(data.authors[version.envelope.recordedBy].map { String(localized: "\(date), by the AI agent \($0)") } ?? date)
                    }
                }
            }
            .navigationTitle("All versions")
            .inlineTitle()
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
    }
}

struct ChangeLine: View {
    let change: FieldChange
    var showsOld = true

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(change.label).font(.subheadline).foregroundStyle(.secondary)
            if showsOld, change.isChanged, let old = change.old { Text("Before: \(old)").foregroundStyle(.secondary) }
            if let new = change.new { Text(new).fontWeight(showsOld && change.isChanged ? .semibold : .regular) } else { Text("Removed").foregroundStyle(.red) }
        }
        .accessibilityElement(children: .combine)
    }
}

struct ConflictScreen: View {
    let id: String
    private struct Content: Sendable { var conflict: RecordConflict?; var names: [String: String] }

    var body: some View {
        let id = id
        Loaded(id) { core in
            let conflict = try await core.conflicts().first { $0.record == id }
            return Content(conflict: conflict, names: try await core.linked([conflict?.mine.body, conflict?.theirs.body].compactMap { $0 }).mapValues(\.title))
        } content: { data in
            List {
                if let conflict = data.conflict {
                    Section { Text("This was changed on two phones. Both are kept until you choose.") }
                    ConflictSection(conflict: conflict, names: data.names)
                }
            }
            .insetGroups()
            .overlay { if data.conflict == nil { ContentUnavailableView("Nothing to check", systemImage: "checkmark.circle") } }
        }
        .navigationTitle("Which one is right?")
        .inlineTitle()
    }
}

private struct ConflictSection: View {
    let conflict: RecordConflict
    let names: [String: String]
    @Environment(AppModel.self) private var model

    var body: some View {
        Section {
            ForEach(FieldChange.compare(old: conflict.mine.body, new: conflict.theirs.body, names: names).filter(\.isChanged)) { change in
                VStack(alignment: .leading, spacing: 6) {
                    Text(change.label).font(.subheadline).foregroundStyle(.secondary)
                    Beside(spacing: 16) { sides(change) }
                }
            }
            if conflict.mine.envelope.state != conflict.theirs.envelope.state {
                LabeledContent("On this phone", value: conflict.mine.envelope.state.name)
                LabeledContent("On the other phone", value: conflict.theirs.envelope.state.name)
            }
            keep("Keep the one on this phone", conflict.mine, isMine: true)
            keep("Keep the one on the other phone", conflict.theirs, isMine: false)
        } header: {
            Text(conflict.mine.title)
        }
    }

    @ViewBuilder private func sides(_ change: FieldChange) -> some View {
        side("On this phone", change.old)
        side("On the other phone", change.new)
    }

    private func side(_ title: LocalizedStringKey, _ value: String?) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title).font(.caption).foregroundStyle(.secondary)
            Text(value ?? String(localized: "Empty"))
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
    }

    private func keep(_ title: LocalizedStringKey, _ version: Record, isMine: Bool) -> some View {
        AsyncButton {
            // Exactly the pair on screen: a newer version from sync must be looked at first.
            do {
                try await model.core.resolveConflict(record: conflict.record, mineVersionId: conflict.mine.envelope.versionId, theirsVersionId: conflict.theirs.envelope.versionId, keepMine: isMine)
            } catch AppError.Conflict {
                model.reload()
                throw AppError.Conflict
            }
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                Text(Date(timestamp: version.envelope.recordedAt), format: .dateTime.day().month().hour().minute()).font(.subheadline).foregroundStyle(.gray)
            }
        }
    }
}
