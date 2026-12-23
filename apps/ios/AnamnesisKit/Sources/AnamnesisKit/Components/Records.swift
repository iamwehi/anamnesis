import AnamnesisCore
import SwiftUI

enum Route: Hashable {
    case record(String)
    case course(String)
    case symptom(String)
    case appointment(String)
    case visit(String)
    case document(String)
    case section(RecordKind)
    case proposals
    case conflicts
    case summary
    case ask
    case advice
    case devices
    case syncStatus
    case standing
    case reconnect
    case theftReview
    case passkeys
    case calendar

    /// The best screen for a record.
    init(_ record: Record) {
        let id = record.envelope.id
        switch record.body {
        case .course: self = .course(id)
        case .regimen(let regimen): self = .course(regimen.course)
        case .symptom: self = .symptom(id)
        case .symptomEntry(let entry): self = .symptom(entry.symptom)
        case .appointment: self = .appointment(id)
        case .visit: self = .visit(id)
        case .document: self = .document(id)
        default: self = .record(id)
        }
    }
}

extension View {
    func routes() -> some View {
        navigationDestination(for: Route.self) { route in
            switch route {
            case .record(let id): RecordScreen(id: id)
            case .course(let id): CourseScreen(id: id)
            case .symptom(let id): SymptomScreen(id: id)
            case .appointment(let id): AppointmentScreen(id: id)
            case .visit(let id): VisitScreen(id: id)
            case .document(let id): DocumentScreen(id: id)
            case .section(let kind): SectionScreen(kind: kind)
            case .proposals: ProposalsScreen()
            case .conflicts: ConflictsScreen()
            case .summary: SummaryScreen()
            case .ask: AskScreen()
            case .advice: AdviceScreen()
            case .devices: DevicesScreen()
            case .syncStatus: SyncScreen()
            case .standing: StandingScreen()
            case .reconnect: ReconnectScreen()
            case .theftReview: TheftReviewScreen()
            case .passkeys: PasskeysScreen()
            case .calendar: CalendarScreen()
            }
        }
    }
}

struct RecordRow: View {
    let record: Record
    var showsKind = false

    var body: some View {
        Label {
            VStack(alignment: .leading, spacing: 2) {
                Text(record.title)
                if showsKind { Text(record.kind.label).font(.caption).foregroundStyle(.secondary) }
                if let subtitle = record.subtitle { Text(subtitle).font(.subheadline).foregroundStyle(.secondary) }
            }
        } icon: {
            Image(systemName: record.isSensitive ? "lock" : record.kind.symbol)
                .accessibilityLabel(record.isSensitive ? Text("Sensitive") : Text(record.kind.label))
        }
        .accessibilityElement(children: .combine)
    }
}

struct RecordLink: View {
    let record: Record
    var showsKind = false
    var body: some View { NavigationLink(value: Route(record)) { RecordRow(record: record, showsKind: showsKind) } }
}

/// The fields of a record, then the records it points to.
struct RecordFields: View {
    let content: RecordText
    var linked: [String: Record] = [:]

    init(_ body: RecordBody, linked: [String: Record] = [:]) {
        content = RecordText(body)
        self.linked = linked
    }

    var body: some View {
        ForEach(content.fields) { FieldRow(label: $0.label, value: $0.value) }
        ForEach(content.links, id: \.self) { link in
            if let record = linked[link.target] {
                NavigationLink(value: Route(record)) { FieldRow(label: link.label, value: record.title) }
            } else {
                FieldRow(label: link.label, value: String(localized: "A record that is no longer here"))
            }
        }
    }
}

struct FieldRow: View {
    let label: String
    let value: String

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(label).font(.subheadline).foregroundStyle(.secondary)
            Text(value).textSelection(.enabled)
        }
        .accessibilityElement(children: .combine)
    }
}

extension HealthCore {
    /// The records that `bodies` point to, by ID. Records that are gone are left out.
    func linked(_ bodies: [RecordBody]) async throws -> [String: Record] {
        var result: [String: Record] = [:]
        for target in Set(bodies.flatMap { RecordText($0).links.map(\.target) }) { result[target] = try await get(id: target) }
        return result
    }

    func required(_ id: String) async throws -> Record {
        guard let record = try await get(id: id) else {
            throw Problem(title: String(localized: "This record is not here"), message: String(localized: "It may have been marked as a mistake or deleted."))
        }
        return record
    }
}

extension [Record] {
    /// Newest first; records without a date go last.
    func newestFirst() -> [Record] {
        sorted { ($0.body.date ?? .distantPast, $0.envelope.recordedAt) > ($1.body.date ?? .distantPast, $1.envelope.recordedAt) }
    }
}

/// Edit, mark as a mistake, delete and history, in one menu for every record.
struct RecordMenu: View {
    let record: Record
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var isEditing = false
    @State private var showsHistory = false
    @State private var asksMistake = false
    @State private var asksDelete = false

    var body: some View {
        Menu {
            if record.body.isEditable {
                Button("Edit", systemImage: "pencil") { isEditing = true }
            }
            Button("All versions", systemImage: "clock.arrow.circlepath") { showsHistory = true }
            Section {
                Button("Mark as a mistake", systemImage: "xmark.circle") { asksMistake = true }
                Button("Delete forever", systemImage: "trash", role: .destructive) { asksDelete = true }
            }
        } label: {
            Label("More", systemImage: "ellipsis.circle")
        }
        .sheet(isPresented: $isEditing) { RecordEditor(editing: record) }
        .sheet(isPresented: $showsHistory) { HistoryScreen(id: record.id) }
        .confirmationDialog("Mark this as a mistake?", isPresented: $asksMistake, titleVisibility: .visible) {
            Button("Mark as a mistake", role: .destructive) { finish { try await $0.markError(id: record.id, versionId: record.envelope.versionId) } }
        } message: {
            Text("It leaves your lists, but stays in the history.")
        }
        .confirmationDialog("Delete this forever?", isPresented: $asksDelete, titleVisibility: .visible) {
            Button("Delete forever", role: .destructive) { finish { try await $0.deleteForever(id: record.id) } }
        } message: {
            Text("Every version is deleted from all your devices and the server. This cannot be undone.")
        }
    }

    private func finish(_ work: @escaping @MainActor (any HealthCore) async throws -> Void) {
        model.run { core in
            try await work(core)
            dismiss()
        }
    }
}

struct FootnoteRow: View {
    let text: LocalizedStringKey
    init(_ text: LocalizedStringKey) { self.text = text }
    var body: some View { Text(text).font(.footnote).foregroundStyle(.secondary) }
}
