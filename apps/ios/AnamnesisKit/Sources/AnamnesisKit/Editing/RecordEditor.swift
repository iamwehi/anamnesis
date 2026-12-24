import AnamnesisCore
import SwiftUI

/// The sheet that adds or corrects one record, or corrects a proposal before it is accepted.
struct RecordEditor: View {
    private enum Purpose { case add, change(Record), proposal }

    private let purpose: Purpose
    private let kind: RecordKind
    private let onSaved: @MainActor (Record) -> Void
    private var onCorrected: @MainActor (RecordBody) -> Void = { _ in }
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var record: RecordBody
    @State private var note: String
    @State private var isSensitive: Bool
    @State private var checks = FormChecks()
    @State private var asksDiscard = false
    @State private var original: RecordBody

    init(adding kind: RecordKind, starting body: RecordBody? = nil, isSensitive: Bool = false, onSaved: @escaping @MainActor (Record) -> Void = { _ in }) {
        self.init(purpose: .add, body: body ?? RecordBody.blank(kind)!, note: nil, isSensitive: isSensitive, onSaved: onSaved)
    }
    init(editing record: Record, onSaved: @escaping @MainActor (Record) -> Void = { _ in }) {
        self.init(purpose: .change(record), body: record.body, note: record.envelope.note, isSensitive: record.isSensitive, onSaved: onSaved)
    }
    /// Hands the correction back. It is saved together with the rest when the user accepts.
    init(correcting body: RecordBody, onCorrected: @escaping @MainActor (RecordBody) -> Void) {
        self.init(purpose: .proposal, body: body, note: nil, isSensitive: false, onSaved: { _ in })
        self.onCorrected = onCorrected
    }

    private init(purpose: Purpose, body: RecordBody, note: String?, isSensitive: Bool, onSaved: @escaping @MainActor (Record) -> Void) {
        self.purpose = purpose
        kind = body.kind
        self.onSaved = onSaved
        _record = State(initialValue: body)
        _original = State(initialValue: body)
        _note = State(initialValue: note ?? "")
        _isSensitive = State(initialValue: isSensitive)
    }

    private var isProposal: Bool { if case .proposal = purpose { true } else { false } }
    private var isNew: Bool { if case .add = purpose { true } else { false } }

    var body: some View {
        NavigationStack {
            Form {
                BodyForm(record: $record)
                if !isProposal {
                    Section { LabelledField("Note") { TextField("Optional", text: $note, axis: .vertical).lineLimit(1...8) } }
                }
                if isNew { SensitiveToggle(isOn: $isSensitive) }
            }
            .formStyle(.grouped).scrollDismissesKeyboard(.interactively)
            .environment(checks)
            .environment(\.isNewRecord, isNew)
            .navigationTitle(isNew ? Text(kind.shortName) : Text(kind.label))
            .inlineTitle()
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { if record == original { dismiss() } else { asksDiscard = true } }
                        .confirmationDialog("Discard your changes?", isPresented: $asksDiscard, titleVisibility: .visible) {
                            Button("Discard", role: .destructive) { dismiss() }
                        }
                }
                ToolbarItem(placement: .confirmationAction) {
                    AsyncButton(isProposal ? "Done" : "Save") { try await save() }
                        .disabled(!record.isNamed || !checks.isReady)
                }
            }
        }
        .interactiveDismissDisabled(record != original)
    }

    private func save() async throws {
        let core = try model.core
        let body = record.tidied
        let saved: Record
        switch purpose {
        case .add:
            saved = try await core.create(draft: Draft(body, collection: isSensitive ? .sensitive : .general, note: note.isEmpty ? nil : note))
        case .change(let old):
            var draft = Draft(changing: old, to: body)
            draft.note = note.isEmpty ? nil : note
            saved = try await core.update(id: old.id, baseVersionId: old.envelope.versionId, draft: draft)
        case .proposal:
            onCorrected(body)
            dismiss()
            return
        }
        onSaved(saved)
        dismiss()
    }
}

struct SensitiveToggle: View {
    @Binding var isOn: Bool
    var body: some View {
        Section {
            Toggle("Private: ask me before the AI uses it", isOn: $isOn)
        } footer: {
            Text("For something you share only when you want to.")
        }
    }
}
