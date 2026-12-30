import AnamnesisCore
import AnamnesisGlance
import AnamnesisShared
import SwiftUI
import UniformTypeIdentifiers

struct SettingsScreen: View {
    @Environment(AppModel.self) private var model
    var body: some View {
        NavigationStack {
            List {
                Section {
                    row(.account, "Account and server", "person.crop.circle")
                    NavigationLink(value: Route.backup) { LabeledContent { if model.status?.backedUp == false { Text("Not backed up") } } label: { Label("Backup and recovery", systemImage: "externaldrive") } }
                    row(.devices, "Devices", "iphone.gen3")
                }
                Section {
                    row(.reminders, "Reminders", "bell")
                    row(.card, "Emergency card", "cross.case")
                    row(.lock, "App lock", "lock")
                }
                Section { row(.about, "About", "info.circle") }
                Section { FootnoteRow("This app keeps records. It does not give medical advice. It has no advertising and does not track you.") }
            }
            .insetGroups()
            .navigationTitle("Settings")
            .inlineTitle()
            .routes()
        }
    }
    private func row(_ route: Route, _ title: LocalizedStringKey, _ symbol: String) -> some View {
        NavigationLink(value: route) { Label(title, systemImage: symbol).padding(.vertical, 4) }
    }
}

struct AccountScreen: View {
    @Environment(AppModel.self) private var model
    var body: some View {
        List {
            Section { CodeView(code: model.account).frame(maxWidth: .infinity) } header: { Text("My account code") } footer: { Text("Someone who wants to share a record with you scans this. It opens nothing by itself.") }
            Section("Server") {
                if let status = model.status, let server = status.server {
                    LabeledContent("Address", value: server)
                    LabeledContent("Waiting to be sent", value: "\(status.unsent)")
                    if let problem = model.syncProblem { Text(verbatim: problem.message).foregroundStyle(.secondary) }
                    AsyncButton("Sync now") { await model.syncNow() }
                } else { ConnectRow() }
            }
            Section { EraseButton() }
            if model.status?.server != nil { Section { DeleteAccountButton() } }
        }
        .insetGroups()
        .navigationTitle("Account and server")
        .inlineTitle()
    }
}

struct DevicesScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(AppLock.self) private var lock
    @State private var adds = false
    @State private var naming: DeviceList.Device?
    @State private var removes: DeviceList.Device?
    var body: some View {
        Loaded { try Read.json(try $0.devices(), as: DeviceList.self) } content: { list in
            List {
                Section {
                    ForEach(list.devices) { device in
                        VStack(alignment: .leading, spacing: 4) {
                            Label { Text(verbatim: model.names[device.id] ?? device.label).font(.headline) } icon: { Image(systemName: device.kind == "passkey" ? "person.badge.key" : device.kind == "recovery" ? "doc.badge.gearshape" : "iphone.gen3") }
                            if device.this { Text("This phone").font(.subheadline).foregroundStyle(.secondary) }
                            HStack {
                                Button("Name") { naming = device }
                                if !device.this { Button("Remove", role: .destructive) { removes = device } }
                            }
                            .font(.subheadline).buttonStyle(.borderless)
                        }
                        .padding(.vertical, 2)
                    }
                } footer: { Text("Each of them can open all your records.") }
                Section { if model.status?.server == nil { ConnectRow() } else { Button("Add a device", systemImage: "plus") { adds = true }.accessibilityIdentifier("add-device") } }
            }
            .insetGroups()
        }
        .navigationTitle("Devices")
        .inlineTitle()
        .sheet(item: $naming) { NameSheet(key: $0.id) }
        .sheet(isPresented: $adds) {
            CodeEntry(title: "Add a device", explanation: "On the new device choose “Connect with another device” and scan the code that it shows. Only do this with a device that you are holding yourself: it can open all your records.", action: "Let it in") { code in
                // Whoever borrows an unlocked phone must not be able to add their own.
                try await lock.require()
                try await model.write { try $0.approveDevice(code: code) }
            }
        }
        .confirmationDialog("Remove this device?", isPresented: Binding(get: { removes != nil }, set: { if !$0 { removes = nil } }), titleVisibility: .visible, presenting: removes) { device in
            Button("Remove", role: .destructive) { Task { do { try await lock.require(); try await model.write { try $0.removeDevice(name: device.id) } } catch { model.problem = Problem(error) } } }
        } message: { _ in Text("It cannot open anything new. What it has stored stays on it.") }
    }
}

struct BackupScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(AppLock.self) private var lock
    @State private var asksRecovery = false
    @State private var saving: SavedFile?
    /// Not the same as `saving`: the system may close the dialog before it says where the file went.
    @State private var showsPlaces = false
    var body: some View {
        List {
            Section {
                let safe = model.status?.backedUp == true
                Label(safe ? "Backed up" : "Not backed up", systemImage: safe ? "checkmark.shield" : "externaldrive.badge.exclamationmark").font(.headline)
                Text("You are safe with two keys that you cannot lose together: a passkey and a second device, passkeys from two providers, or one of them and a recovery file.").font(.subheadline)
            }
            Section {
                if model.status?.server == nil { ConnectRow() }
                else { AsyncButton("Add a passkey") { try await addPasskey() } }
            }
            Section { Button("Save a recovery file") { asksRecovery = true } } footer: { Text("Whoever has this file and a copy of your data can open everything. Keep it away from the backup, for example on a stick in a drawer.") }
            Section { AsyncButton("Save a backup") { try await save("backup.hlbackup") { try $0.saveBackup(path: $1) } } } footer: { Text("It is encrypted and useless without one of your keys.") }
            Section { FootnoteRow("If every key is lost, the records are gone. Nobody can bring them back, and neither can we.") }
        }
        .insetGroups()
        .navigationTitle("Backup and recovery")
        .inlineTitle()
        .confirmationDialog("Save a file that can open everything?", isPresented: $asksRecovery, titleVisibility: .visible) {
            Button("Save the recovery file") { Task { do { try await lock.require(); offer(SavedFile(name: "recovery.json", data: try await model.read { try $0.newRecovery() }, isRecovery: true)) } catch { model.problem = Problem(error) } } }
        } message: { Text("Do not store it next to a backup.") }
        .fileExporter(isPresented: $showsPlaces, document: saving, contentType: .data, defaultFilename: saving?.name) { result in
            let recovers = saving?.isRecovery == true
            saving = nil
            do { try finish(result.get(), recovers: recovers) } catch { model.problem = Problem.unsaved(error) }
        }
    }
    private func offer(_ file: SavedFile) { (saving, showsPlaces) = (file, true) }
    /// The recovery file counts only when it can be read back from where the user put it.
    private func finish(_ place: URL, recovers: Bool) throws {
        guard recovers else { return }
        Task {
            do {
                let stored = try await Work.run { try FileImport.bytes(place) }
                try await model.write { try $0.addRecovery(stored: stored) }
            } catch { model.problem = Problem(error) }
        }
    }

    /// The core writes a file; the system asks where it goes, and nothing stays here.
    private func save(_ name: String, _ make: @escaping @Sendable (Health, String) throws -> Void) async throws {
        let folder = URL.temporaryDirectory.appending(path: UUID().uuidString)
        let file = folder.appending(path: name)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        try await model.write { try make($0, file.path(percentEncoded: false)) }
        offer(SavedFile(name: name, data: try Data(contentsOf: file)))
    }
    private func addPasskey() async throws {
        let request = try await model.read { try $0.passkeyOptions() }
        let credential = try await model.passkeys.register(optionsJSON: request.options)
        if try await model.write({ try $0.addPasskey(request: request, credential: credential, again: nil) }) { return }
        let options = try await model.atPlace { try $0.askAgain(request: request, credential: credential) }
        let again = try await model.passkeys.signIn(optionsJSON: options)
        guard try await model.write({ try $0.addPasskey(request: request, credential: credential, again: again) }) else { throw Problem.unsuitablePasskey }
    }
}
struct SavedFile: FileDocument {
    static let readableContentTypes = [UTType.data]
    var name = ""
    var data = Data()
    var isRecovery = false
    init(name: String, data: Data, isRecovery: Bool = false) { (self.name, self.data, self.isRecovery) = (name, data, isRecovery) }
    init(configuration: ReadConfiguration) throws {}
    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper { FileWrapper(regularFileWithContents: data) }
}

struct RemindersScreen: View {
    @Environment(AppModel.self) private var model
    @State private var permission = Reminders.Permission.unknown
    @State private var on: [String: Bool] = [:]
    var body: some View {
        Form {
            switch permission {
            case .unknown: Section { AsyncButton("Allow notifications") { await model.askForReminders(); await load() } } footer: { Text("Without them this phone cannot remind you.") }
            case .denied: Section { Button("Open the settings of iOS") { Platform.openSettings() } } footer: { Text("Notifications are turned off for this app, so it cannot remind you.") }
            case .allowed: EmptyView()
            }
            Section {
                ForEach(model.people.filter { !$0.pending }) { person in
                    Toggle(isOn: Binding(get: { on[person.id] ?? true }, set: { set(person.id, $0) })) { PersonLabel(person: person) }
                }
            } header: { Text("Remind me of the doses of") } footer: { Text("Reminders come from this phone and work offline. Open the app now and then: iOS keeps only the next 64.") }
            Section { Toggle("Name the medicines", isOn: Binding(get: { model.settings.namesMedicines }, set: { model.settings.namesMedicines = $0; Task { await model.changed(sync: false) } })) } footer: { Text("Off: the lock screen shows only the person and the time.") }
        }
        .formStyle(.grouped)
        .navigationTitle("Reminders")
        .inlineTitle()
        .task { await load() }
    }
    private func load() async {
        permission = await model.reminders.permission()
        for person in model.people where !person.pending { let id = person.id; on[id] = try? await model.read { try $0.remindsOf(person: id) } }
    }
    private func set(_ id: String, _ value: Bool) {
        on[id] = value
        Task { do { try await model.write { try $0.setReminders(person: id, on: value) } } catch { model.problem = Problem(error); await load() } }
    }
}

/// Off until the user has picked every single line.
struct CardScreen: View {
    @Environment(AppModel.self) private var model
    @State private var choice: CardChoice?
    @State private var asks = false
    var body: some View {
        Form {
            Section {
                Label("Anyone who holds this phone can read the lines you pick, even when it is locked.", systemImage: "eye").font(.headline)
                Text("Pick the lines here. Then add the widget “Emergency card” to your lock screen or home screen.")
            }
            Section("Whose card") {
                ForEach(model.people.filter { !$0.pending }) { person in
                    Button { choose(person.id) } label: { HStack { PersonLabel(person: person); Spacer(); if choice?.person == person.id { Image(systemName: "checkmark").accessibilityLabel("Chosen") } } }.foregroundStyle(.primary)
                }
            }
            if let choice, let person = model.person(choice.person) {
                Loaded(choice.person) { [id = choice.person] in try Read.json(try $0.card(person: id), as: CardLines.self) } content: { all in
                    Section {
                        Toggle("Name: \(person.name)", isOn: Binding(get: { choice.showsName }, set: { var new = choice; new.showsName = $0; save(new) }))
                        ForEach(all.lines) { line in
                            Toggle(isOn: Binding(get: { choice.lines.contains(line.id) }, set: { on in var new = choice; if on { new.lines.insert(line.id) } else { new.lines.remove(line.id) }; save(new) })) {
                                Text(verbatim: line.text)
                                CardView.name(line.section)
                            }
                        }
                    } header: { Text("On the lock screen") } footer: { Text("What you do not pick is not on the card, and the card does not say that something is left out. Private entries are never offered.") }
                }
                Section { Button("Turn the card off", role: .destructive) { self.choice = nil; model.card = nil } }
            }
        }
        .formStyle(.grouped)
        .navigationTitle("Emergency card")
        .inlineTitle()
        .onAppear { choice = model.card }
    }
    private func choose(_ person: String) {
        guard choice?.person != person else { return }
        save(CardChoice(person: person, showsName: false, lines: []))
    }
    private func save(_ new: CardChoice) { choice = new; model.card = new }
}

struct AppLockScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(AppLock.self) private var lock
    var body: some View {
        Form {
            Section { Toggle("Lock with Face ID or passcode", isOn: isOn).disabled(!AppLock.isAvailable) } footer: {
                Text(AppLock.isAvailable ? "Asks when you come back after 30 seconds." : "Set a passcode for your phone first. It also protects your records.")
            }
        }
        .formStyle(.grouped)
        .navigationTitle("App lock")
        .inlineTitle()
    }
    /// Turning the lock off needs the same check as opening it.
    private var isOn: Binding<Bool> {
        Binding(get: { model.settings.appLock }, set: { new in Task { do { try await lock.require(); model.settings.appLock = new } catch { model.problem = Problem(error) } } })
    }
}

struct AboutScreen: View {
    var body: some View {
        List {
            Section { Text("This app keeps health records. It shows what people wrote down. It does not check doses, warn about interactions or say what a result means. Ask a doctor or pharmacist about that.") }
            Section { Text("Everything is encrypted on this phone before it leaves it. The server stores what it cannot read.") }
            Section { Text("We cannot read your health records. When you use the built-in chat, the records it needs are decrypted inside a verified enclave run by Tinfoil. When you connect another AI, that AI's provider sees what it reads.") }
        }
        .insetGroups()
        .navigationTitle("About")
        .inlineTitle()
    }
}
