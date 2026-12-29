import AnamnesisCore
import SwiftUI

/// What a form starts with, and what happens with it.
struct FormTask: Hashable, Sendable {
    var person: String
    var type: String
    var data: Json = .object([:])
    /// Set when an entry is corrected.
    var correcting: String?
    /// Entries that this one belongs to, for example a visit.
    var refs: [String] = []
}
extension Json: Hashable {
    public func hash(into hasher: inout Hasher) { hasher.combine(encoded) }
}

struct FormScreen: View {
    let task: FormTask
    /// Gets what was saved.
    let done: (Shown) -> Void
    @Environment(AppModel.self) private var model
    @State private var data: Json
    @State private var hasTime = false
    @State private var time = Date.now
    @State private var reason = ""

    init(task: FormTask, done: @escaping (Shown) -> Void) {
        self.task = task
        self.done = done
        _data = State(initialValue: task.data)
    }

    var body: some View {
        if let person = model.person(task.person), let form = model.book.form(task.type) {
            Form {
                ForPersonSection(person: person)
                Section {
                    // What the caller has set already is not asked again.
                    ForEach(form.fields.filter { task.correcting != nil || !(isFixed($0)) }) { field in
                        FieldEditor(field: field, person: person, value: $data[field.id])
                    }
                } footer: { if form.private { Text("Only you and the people in this record can read it. It never appears in lists, on the emergency card or in the chat unless you ask for it.") } }
                if task.correcting != nil {
                    Section("Why it changes") { TextField("Reason (optional)", text: $reason, axis: .vertical) }
                } else {
                    Section {
                        Toggle("It was at another time", isOn: $hasTime)
                        if hasTime { DatePicker("Time", selection: $time) }
                    }
                }
                Section {
                    AsyncButton { try await save() } label: { Wide("Save for \(person.name)") }.buttonStyle(.main).listRowBackground(Color.clear).listRowInsets(EdgeInsets())
                        .accessibilityIdentifier("save")
                }
            }
            .formStyle(.grouped).scrollDismissesKeyboard(.interactively)
            .navigationTitle(form.title)
            .inlineTitle()
        } else {
            ContentUnavailableView("This cannot be changed here", systemImage: "square.and.pencil")
        }
    }

    private func isFixed(_ field: FormField) -> Bool { field.kind == "record" && task.data[field.id] != nil }

    private func save() async throws {
        let (task, seen, data, reason) = (task, task.data.encoded, data.pruned.encoded, reason)
        let instant = hasTime ? Clock.utc(time) : nil
        let saved = try await model.write { health in
            if let id = task.correcting { return try health.correct(person: task.person, record: id, seen: seen, data: data, reason: reason.isEmpty ? nil : reason) }
            return try health.add(person: task.person, kind: task.type, data: data, instant: instant, refs: task.refs)
        }
        if task.type == "RegimenStarted" { await model.askForReminders() }
        done(try Read.json(saved))
    }
}

extension Json {
    /// Without lines that were added and never filled in.
    var pruned: Json {
        switch self {
        case .object(let all): .object(all.mapValues(\.pruned).filter { $0.value != .null && $0.value != .object([:]) })
        case .list(let all): .list(all.map(\.pruned).filter { $0 != .text("") && $0 != .object([:]) })
        default: self
        }
    }
}
