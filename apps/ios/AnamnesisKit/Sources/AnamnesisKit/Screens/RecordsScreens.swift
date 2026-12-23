import AnamnesisCore
import SwiftUI

/// Everything that is not a daily task: health facts, documents, questions, sharing and search.
struct RecordsScreen: View {
    /// Allergies come first: they are what a new doctor must read first.
    nonisolated static let sections: [RecordKind] = [.allergy, .condition, .labResult, .measurement, .vaccination, .procedure, .imaging, .implant, .familyHistory, .habit]
    @Environment(AppModel.self) private var model
    @State private var search = ""
    @State private var isAddingDocument = false

    private struct Row: Sendable, Identifiable { var kind: RecordKind; var count: Int; var known: Known; var id: RecordKind { kind } }
    private struct Content: Sendable { var rows: [Row]; var documents: [Record]; var proposals: Int }

    var body: some View {
        NavigationStack {
            Group {
                if search.trimmingCharacters(in: .whitespaces).isEmpty { hub } else { results }
            }
            .navigationTitle("Records")
            .searchable(text: $search, prompt: "Search your records")
            .routes()
            .toolbar {
                ToolbarItem(placement: .primaryAction) { Button("Add a document", systemImage: "doc.badge.plus") { isAddingDocument = true } }
            }
            .sheet(isPresented: $isAddingDocument) { AddDocumentSheet() }
        }
    }

    private var hub: some View {
        Loaded { core in
            var rows: [Row] = []
            for kind in Self.sections { rows.append(Row(kind: kind, count: try await core.list(kind: kind).count, known: try await core.sectionKnown(section: kind))) }
            return Content(rows: rows, documents: try await core.list(kind: .document).newestFirst(), proposals: try await core.proposals().count)
        } content: { data in
            List {
                Section {
                    NavigationLink(value: Route.ask) { Label("Ask about your record", systemImage: "sparkles") }
                    NavigationLink(value: Route.summary) { Label("Summary for a doctor", systemImage: "doc.richtext") }
                    if data.proposals > 0 {
                        NavigationLink(value: Route.proposals) { LabeledContent { Text(verbatim: data.proposals.formatted()) } label: { Label("Suggestions to check", systemImage: "tray.full") } }
                    }
                }
                Section("Health facts") {
                    ForEach(data.rows) { row in
                        NavigationLink(value: Route.section(row.kind)) {
                            LabeledContent {
                                if row.count > 0 { Text(verbatim: row.count.formatted()) } else { Text(row.known == .present ? "None shown" : row.known.name) }
                            } label: {
                                Label { Text(row.kind.plural) } icon: { Image(systemName: row.kind.symbol) }
                            }
                        }
                    }
                }
                Section("Documents") {
                    if data.documents.isEmpty { Text("Scan a prescription, letter or result, or import a file.").foregroundStyle(.secondary) }
                    ForEach(data.documents, id: \.id) { RecordLink(record: $0) }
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

struct SectionScreen: View {
    let kind: RecordKind
    @State private var isAdding = false
    @State private var isAddingPressure = false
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
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                if kind == .measurement {
                    Menu("Add", systemImage: "plus") {
                        Button("Blood pressure", systemImage: "heart") { isAddingPressure = true }
                        Button("Another measurement", systemImage: "ruler") { isAdding = true }
                    }
                } else {
                    Button("Add", systemImage: "plus") { isAdding = true }
                }
            }
        }
        .sheet(isPresented: $isAdding) { RecordEditor(adding: kind) }
        .sheet(isPresented: $isAddingPressure) { BloodPressureSheet() }
    }
}

private struct BloodPressureSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var upper = ""
    @State private var lower = ""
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
                    LabelledField("Upper number (mmHg)") { TextField("Upper number (mmHg)", text: $upper).keyboard(.number) }
                    LabelledField("Lower number (mmHg)") { TextField("Lower number (mmHg)", text: $lower).keyboard(.number) }
                    DateField("When", $date)
                } footer: {
                    if let values, DecimalText.compare(values.0, values.1) != .orderedDescending { Text("The upper number is usually the higher one. Please check.").foregroundStyle(.red) }
                }
                SensitiveToggle(isOn: $isSensitive)
            }
            .formStyle(.grouped)
            .navigationTitle("Blood pressure")
            .inlineTitle()
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    AsyncButton("Save") {
                        guard let values else { return }
                        let drafts = Writing.bloodPressure(upper: values.0, lower: values.1, at: date).map { Draft($0, collection: isSensitive ? .sensitive : .general) }
                        _ = try await model.core.createAll(drafts: drafts)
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
                // Names of devices need the network the first time. History still works without them.
                let authors = Dictionary((try? await core.principals())?.map { ($0.id, $0.name) } ?? [], uniquingKeysWith: { first, _ in first })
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
                        Text(data.authors[version.envelope.recordedBy].map { String(localized: "\(date), from \($0)") } ?? date)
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

struct ConflictsScreen: View {
    private struct Content: Sendable { var conflicts: [RecordConflict]; var names: [String: String] }

    var body: some View {
        Loaded { core in
            let conflicts = try await core.conflicts()
            return Content(conflicts: conflicts, names: try await core.linked(conflicts.flatMap { [$0.mine.body, $0.theirs.body] }).mapValues(\.title))
        } content: { data in
            List {
                if !data.conflicts.isEmpty { Section { FootnoteRow("Two devices changed the same record. Both versions are kept until you choose one.") } }
                ForEach(data.conflicts, id: \.record) { ConflictSection(conflict: $0, names: data.names) }
            }
            .insetGroups()
            .overlay { if data.conflicts.isEmpty { ContentUnavailableView("Nothing to resolve", systemImage: "checkmark.circle") } }
        }
        .navigationTitle("Changed in two places")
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
                LabeledContent("This device", value: conflict.mine.envelope.state.name)
                LabeledContent("The other device", value: conflict.theirs.envelope.state.name)
            }
            keep("Keep this device’s version", conflict.mine, isMine: true)
            keep("Keep the other version", conflict.theirs, isMine: false)
        } header: {
            Text(conflict.mine.title)
        }
    }

    @ViewBuilder private func sides(_ change: FieldChange) -> some View {
        side("This device", change.old)
        side("The other device", change.new)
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
                Text(Date(timestamp: version.envelope.recordedAt), format: .dateTime.day().month().hour().minute()).font(.caption).foregroundStyle(.secondary)
            }
        }
    }
}
