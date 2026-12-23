import AnamnesisCore
import SwiftUI

struct SettingsScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(AppLock.self) private var lock
    @Environment(\.dismiss) private var dismiss
    @State private var asksSignOut = false
    @State private var isDeleting = false
    @State private var sheet: Safety?
    private enum Safety: String, Identifiable { case stolen, move, check; var id: String { rawValue } }
    @State private var needsPermission = false

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    NavigationLink(value: Route.devices) { Label("Devices and agents", systemImage: "laptopcomputer.and.iphone") }
                    NavigationLink(value: Route.syncStatus) { Label("Sync", systemImage: "arrow.triangle.2.circlepath.icloud") }
                }
                Section {
                    Toggle("Lock with Face ID or passcode", isOn: faceLock).disabled(!AppLock.isAvailable)
                } footer: {
                    Text(AppLock.isAvailable ? "Asks when you come back after 30 seconds." : "Set a device passcode first. It also protects your record.")
                }
                Section {
                    Toggle("Medicines", isOn: reminder(\.doses))
                    Toggle("Symptom check-ins", isOn: reminder(\.checkIns))
                    Toggle("Appointments", isOn: reminder(\.appointments))
                    Toggle("Show names in reminders", isOn: reminder(\.showNames)).disabled(!model.settings.reminders.any)
                    if needsPermission { Button("Allow notifications in Settings") { Platform.openSettings() } }
                } header: {
                    Text("Reminders")
                } footer: {
                    Text("Without names, a reminder only says that something is due. With names, anyone who sees your lock screen can read them. Reminders are planned up to two weeks ahead, so open the app now and then.")
                }
                Section {
                    NavigationLink(value: Route.calendar) { Label("Calendar and reminders", systemImage: "calendar") }
                    Toggle("Show names in widgets", isOn: widgetNames)
                } footer: {
                    Text(model.settings.faceLock ? "Off while the app lock is on, unless you turn it on. Widgets then show only times and counts. The Lock Screen never shows names." : "Off: widgets show only times and counts. The Lock Screen never shows names.")
                }
                Section {
                    NavigationLink(value: Route.passkeys) { Label("Passkeys", systemImage: "person.badge.key") }
                    Button("Check my recovery words", systemImage: "checklist") { sheet = .check }
                    Button("I lost my recovery words", systemImage: "list.number") { sheet = .move }
                    Button("A device was lost or stolen", systemImage: "exclamationmark.shield") { sheet = .stolen }
                } header: { Text("Access") }
                Section {
                    LabeledContent("Server", value: model.settings.server.host() ?? model.settings.server.absoluteString)
                } footer: {
                    Text("To use another server, sign out first.")
                }
                Section {
                    Button("Sign out and erase this device", role: .destructive) { asksSignOut = true }
                        .confirmationDialog("Sign out and erase this device?", isPresented: $asksSignOut, titleVisibility: .visible) {
                            Button("Sign out and erase", role: .destructive) { leave { try await $0.signOutAndErase() } }
                        } message: {
                            if model.sync.waiting > 0 { Text("Some changes on this device have not been uploaded yet. They will be lost.") }
                            else if model.settings.calendar.any { Text("Your record stays on the server, encrypted. The Anamnesis calendar and list on this device are removed. To open your record again you need another device, a passkey that can open it, or your recovery words.") }
                            else { Text("Your record stays on the server, encrypted. To open it again you need another device, a passkey that can open it, or your recovery words.") }
                        }
                    Button("Delete my account", role: .destructive) { isDeleting = true }
                }
                Section {
                    FootnoteRow("Anamnesis keeps your record. It does not give medical advice. It has no advertising and no usage tracking.")
                }
            }
            .formStyle(.grouped)
            .navigationTitle("Settings")
            .inlineTitle()
            .routes()
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
            .sheet(isPresented: $isDeleting) { DeleteAccountSheet() }
            .sheet(item: $sheet) { sheet in
                switch sheet {
                case .stolen: StolenDeviceFlow()
                case .move: MoveFlow()
                case .check: WordsCheckSheet()
                }
            }
            .task { needsPermission = model.settings.reminders.any ? !(await model.remindersAllowed()) : false }
        }
    }

    private func leave(_ work: @escaping @MainActor (AppModel) async throws -> Void) {
        dismiss()
        model.run(withoutCore: { try await work(model) })
    }

    /// Turning the lock on or off needs the same check as opening it.
    private var faceLock: Binding<Bool> {
        Binding(get: { model.settings.faceLock }, set: { new in
            Task {
                guard await lock.confirm() else { return }
                model.settings.faceLock = new
                // The lock hides names in widgets again, whatever was chosen before.
                if new { model.settings.widgetNamesChoice = nil }
                model.planOutside()
            }
        })
    }

    private var widgetNames: Binding<Bool> {
        Binding(get: { model.settings.showsWidgetNames }, set: { model.settings.widgetNamesChoice = $0; model.planOutside() })
    }

    private func reminder(_ key: WritableKeyPath<ReminderChoices, Bool>) -> Binding<Bool> {
        Binding(get: { model.settings.reminders[keyPath: key] }, set: { new in
            Task {
                if new, !(await model.allowReminders()) { needsPermission = true; return }
                needsPermission = false
                model.settings.reminders[keyPath: key] = new
                model.planOutside()
            }
        })
    }
}

struct DeleteAccountSheet: View {
    /// For someone who is signed in but cannot open the record.
    var usesPasskey = false
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var typed = ""
    /// The word is translated together with the sentence that asks for it.
    private var word: String { String(localized: "DELETE") }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Label("Your account closes at once on all your devices. After 7 days the server erases every record, document and key.", systemImage: "exclamationmark.triangle")
                    Label("Only your recovery words can stop it in those 7 days. Without them it cannot be undone.", systemImage: "list.number")
                    Label("Records already on your devices stay there until you sign out.", systemImage: "iphone")
                }
                Section {
                    TextField(word, text: $typed).autocorrectionDisabled()
                } header: {
                    Text("Type \(word) to confirm")
                }
                Section {
                    AsyncButton("Delete my account", role: .destructive) {
                        if usesPasskey { try await model.deleteAccountWithPasskey() } else { try await model.deleteAccount() }
                        dismiss()
                    }
                    .disabled(typed.trimmingCharacters(in: .whitespaces) != word)
                } footer: {
                    if usesPasskey { Text("You sign in with your passkey once more. The account of the passkey you choose is deleted.") }
                }
            }
            .formStyle(.grouped)
            .navigationTitle("Delete account")
            .inlineTitle()
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
    }
}

struct SyncScreen: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        List {
            UntrustedVersions()
            Section {
                LabeledContent("Last synced") {
                    if let last = model.sync.lastSynced { Text(Date(timestamp: last), format: .relative(presentation: .named)) } else { Text("Not yet") }
                }
                LabeledContent("Waiting to upload") { Text(verbatim: Int(model.sync.waiting).formatted()) }
                if model.sync.conflicts > 0 {
                    NavigationLink(value: Route.conflicts) { LabeledContent("Changed in two places") { Text(verbatim: Int(model.sync.conflicts).formatted()) } }
                } else {
                    LabeledContent("Changed in two places") { Text(verbatim: Int(model.sync.conflicts).formatted()) }
                }
                if let problem = model.sync.problem { Label(problem, systemImage: "exclamationmark.icloud").foregroundStyle(.red) }
            } footer: {
                Text("Everything works offline. Changes are uploaded when you are connected again.")
            }
            Section {
                Button { Task { await model.syncNow() } } label: {
                    HStack { Text("Sync now"); if model.isSyncing { Spacer(); ProgressView() } }
                }
                .disabled(model.isSyncing)
            }
        }
        .insetGroups()
        .navigationTitle("Sync")
        .inlineTitle()
    }
}

/// Versions that are kept but not trusted, for example one with a wrong signature. Saving the record again settles it.
private struct UntrustedVersions: View {
    @Environment(AppModel.self) private var model
    @State private var items: [(problem: RecordProblem, record: Record?)] = []

    var body: some View {
        Group {
            if !items.isEmpty {
                Section {
                    ForEach(items, id: \.problem.versionId) { item in
                        if let record = item.record {
                            NavigationLink(value: Route(record)) { row(record.title, item.problem.message) }
                        } else { row(String(localized: "A record"), item.problem.message) }
                    }
                } header: {
                    Text("Needs attention")
                } footer: {
                    Text("These versions are kept but not used. Open the record, check it and save it again.")
                }
            }
        }
        .task(id: model.revision) {
            guard let core = try? model.core, let problems = try? await core.problems() else { return }
            var found: [(problem: RecordProblem, record: Record?)] = []
            for problem in problems { found.append((problem, try? await core.get(id: problem.record))) }
            items = found
        }
    }

    private func row(_ title: String, _ message: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title)
            Text(message).font(.subheadline).foregroundStyle(.secondary)
        }
    }
}
