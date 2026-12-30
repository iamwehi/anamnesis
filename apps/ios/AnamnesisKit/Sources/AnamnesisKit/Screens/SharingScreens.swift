import AnamnesisCore
import SwiftUI

struct SharingScreen: View {
    let person: PersonInfo
    @Environment(AppModel.self) private var model
    @State private var adds = false
    @State private var connects = false
    @State private var role = "logger"
    @State private var asksLeave = false
    @State private var asksDelete = false
    @State private var removes: Member?
    @State private var naming: Member?

    var body: some View {
        List {
            ForPersonSection(person: person)
            if model.status?.server == nil { Section { ConnectRow() } }
            Section {
                ForEach(person.members) { member in
                    VStack(alignment: .leading, spacing: 6) {
                        Text(verbatim: member.me ? String(localized: "Me") : model.name(member.account)).font(.headline)
                        Text(verbatim: Names.role(member.role)).font(.subheadline).foregroundStyle(.secondary)
                        if !member.me {
                            HStack {
                                Button("Name") { naming = member }
                                if person.isOwner {
                                    Menu("Change the role") { ForEach(["owner", "editor", "logger", "viewer"].filter { $0 != member.role }, id: \.self) { new in Button(Names.role(new)) { change(member, to: new) } } }
                                    Button("Remove", role: .destructive) { removes = member }
                                }
                            }
                            .font(.subheadline).buttonStyle(.borderless)
                        }
                    }
                    .padding(.vertical, 2)
                }
            } header: { Text("Who can open this record") } footer: { Text("Everyone here can see all the others, their roles and who wrote what.") }
            if person.isOwner, model.status?.server != nil {
                Section {
                    Picker("New person may", selection: $role) { ForEach(["viewer", "logger", "editor", "owner"], id: \.self) { Text(verbatim: Names.role($0)).tag($0) } }
                    Button("Invite someone", systemImage: "person.badge.plus") { adds = true }.accessibilityIdentifier("invite")
                } footer: { Text("They find their code in Settings, Account.") }
            }
            if person.members.count > 1 { Section { Button("Leave this record", role: .destructive) { asksLeave = true } } footer: { Text("To hand it over, make someone else an owner first.") } }
            if person.role == "owner", person.members.filter({ $0.role == "owner" }).count == 1 {
                Section { Button("Delete this record", role: .destructive) { asksDelete = true }.accessibilityIdentifier("delete-record") }
            }
            Loaded { [id = person.id] in try Read.json(try $0.apps(person: id), as: AppList.self) } content: { list in
                if !list.apps.isEmpty { Section("Connected apps") { ForEach(list.apps) { app in AppRow(person: person, app: app) } } }
                if person.canEdit, model.status?.server != nil {
                    Section { Button("Connect an app", systemImage: "app.connected.to.app.below.fill") { connects = true }.accessibilityIdentifier("connect-app") } footer: { Text("Another app can read a part of this record.") }
                }
            }
        }
        .insetGroups()
        .navigationTitle("Sharing")
        .inlineTitle()
        .sheet(isPresented: $adds) {
            CodeEntry(title: "Invite someone", explanation: "Scan the account code of the person who gets access to the record of \(person.name).", action: "Give access") { code in
                let (id, role) = (person.id, role)
                try await model.write { try $0.share(person: id, with: code, asRole: role) }
            }
        }
        .sheet(isPresented: $connects) { ConnectAppSheet(person: person.id) }
        .sheet(item: $naming) { NameSheet(key: $0.account) }
        .confirmationDialog("Remove them from the record of \(person.name)?", isPresented: Binding(get: { removes != nil }, set: { if !$0 { removes = nil } }), titleVisibility: .visible, presenting: removes) { member in
            Button("Remove", role: .destructive) { run { [id = person.id] in try $0.removeMember(person: id, member: member.account) } }
        } message: { _ in Text("They cannot read anything new. What they have seen already, they may keep.") }
        .confirmationDialog("Leave the record of \(person.name)?", isPresented: $asksLeave, titleVisibility: .visible) {
            Button("Leave", role: .destructive) { run { [id = person.id] in try $0.leave(person: id) } }
        } message: { Text("You can no longer open it afterwards.") }
        .confirmationDialog("Delete the record of \(person.name)?", isPresented: $asksDelete, titleVisibility: .visible) {
            Button("Delete this record", role: .destructive) { run { [id = person.id] in try $0.deleteRecord(person: id) } }.accessibilityIdentifier("confirm-delete")
        } message: { Text("It is deleted for good, here and on the server, for everybody it is shared with. Nobody can bring it back.") }
    }
    private func change(_ member: Member, to role: String) { run { [id = person.id] in try $0.setRole(person: id, member: member.account, newRole: role) } }
    private func run(_ work: @escaping @Sendable (Health) throws -> Void) { Task { do { try await model.write(work) } catch { model.problem = Problem(error) } } }
}

struct AppList: Decodable, Sendable {
    struct App: Decodable, Sendable, Hashable, Identifiable { var id: String; var name: String; var write: Bool; var collections: [String]; var lastDay: String? }
    var apps: [App]
}
private struct AppRow: View {
    let person: PersonInfo
    let app: AppList.App
    @Environment(AppModel.self) private var model
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(verbatim: app.name).font(.headline)
            Text(verbatim: (app.write ? String(localized: "Reads and adds") : String(localized: "Reads")) + ": " + app.collections.joined(separator: ", ")).font(.subheadline).foregroundStyle(.secondary)
            if let day = app.lastDay { Text("Until \(Clock.shortDay(day))").font(.subheadline).foregroundStyle(.secondary) }
            if person.canEdit { AsyncButton("Disconnect", role: .destructive) { let (id, app) = (person.id, app.id); try await model.write { try $0.revokeApp(person: id, app: app) } }.buttonStyle(.borderless) }
        }
    }
}

/// `anamnesis://connect/…`, from another app on this phone or as a QR code.
struct AppLink: Identifiable {
    let text: String
    var id: String { text }
    init?(_ url: URL) {
        guard url.scheme == "anamnesis", url.host() == "connect" else { return nil }
        text = url.absoluteString
    }
}
private struct AppWish: Decodable, Sendable {
    struct Part: Decodable, Sendable, Identifiable { var id: String; var title: String; var `private`: Bool }
    var name: String
    var write: Bool
    var collections: [Part]
}

/// First the link, then whose record, then what the app gets. Whatever gives more is off until the user turns it on.
struct ConnectAppSheet: View {
    @State var link = ""
    @State var person = ""
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var typed = ""
    @State private var scans = false
    @State private var wish: AppWish?
    @State private var given: Set<String> = []
    @State private var history = false
    @State private var write = false
    @State private var days = 30

    var body: some View {
        NavigationStack {
            Form { if let wish { asks(wish) } else { entry } }
                .formStyle(.grouped)
                .navigationTitle("Connect an app")
                .inlineTitle()
                .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
                #if os(iOS)
                .fullScreen(isPresented: $scans) {
                    NavigationStack { QRScanner { typed = $0; scans = false }.ignoresSafeArea().toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { scans = false } } } }
                }
                #endif
        }
        .problemAlert($problem)
        .onAppear { if !link.isEmpty { look(link) } }
    }
    @State private var problem: Problem?

    @ViewBuilder private var entry: some View {
        Section { Text("Scan the code that the other app shows, or paste its link. Get it from the app itself.") }
        Section {
            #if os(iOS)
            Button("Scan the code", systemImage: "qrcode.viewfinder") { Task { scans = await CameraAccess.request() } }
            #endif
            TextField("Or paste the link", text: $typed, axis: .vertical).lineLimit(1...4).plainTyping().font(.footnote.monospaced()).accessibilityIdentifier("app-link")
        }
        Section { Button { look(typed.trimmingCharacters(in: .whitespacesAndNewlines)) } label: { Wide("Go on") }.buttonStyle(.main).disabled(typed.isEmpty) }
            .listRowBackground(Color.clear).listRowInsets(EdgeInsets())
    }
    private func look(_ text: String) {
        do {
            let found = try Read.json(try appRequest(link: text), as: AppWish.self)
            given = Set(found.collections.filter { !$0.private }.map(\.id))
            (link, wish) = (text, found)
        } catch { problem = Problem(error) }
    }

    @ViewBuilder private func asks(_ wish: AppWish) -> some View {
        Section {
            Label { Text("It calls itself “\(wish.name)”").font(.headline) } icon: { Image(systemName: "exclamationmark.triangle").foregroundStyle(.red) }
        } footer: { Text("Nobody has checked this name. Go on only if you just opened this app yourself.") }
        Section("Whose record") {
            // Nobody is chosen in advance.
            ForEach(model.people.filter(\.canEdit)) { one in
                Button { person = one.id } label: {
                    HStack { PersonLabel(person: one); Spacer(); if person == one.id { Image(systemName: "checkmark") } }
                }
                .foregroundStyle(.primary)
                .accessibilityAddTraits(person == one.id ? .isSelected : [])
            }
        }
        Section("What it may read") {
            ForEach(wish.collections) { part in
                Toggle(isOn: Binding(get: { given.contains(part.id) }, set: { if $0 { given.insert(part.id) } else { given.remove(part.id) } })) { Text(verbatim: part.title) }
            }
        }
        Section {
            Toggle("Also what was written before", isOn: $history)
            if wish.write { Toggle("It may add entries", isOn: $write) }
            Picker("How long", selection: $days) { Text("7 days").tag(7); Text("30 days").tag(30); Text("90 days").tag(90); Text("1 year").tag(365) }
        } footer: { Text("The makers of the app can see what it reads.") }
        Section {
            let name = model.person(person)?.name
            AsyncButton { try await connect() } label: { if let name { Wide("Connect to \(name)") } else { Wide("Choose whose record") } }
                .buttonStyle(.main).disabled(name == nil || given.isEmpty).accessibilityIdentifier("connect")
        }
        .listRowBackground(Color.clear).listRowInsets(EdgeInsets())
    }
    private func connect() async throws {
        let (person, link, parts, write, history) = (person, link, Array(given), write, history)
        let last = Clock.date(Calendar.current.date(byAdding: .day, value: days, to: .now) ?? .now)
        try await model.write { try $0.connectApp(person: person, link: link, collections: parts, write: write, history: history, lastDay: last) }
        dismiss()
    }
}

/// A name for an account or a device. It stays on this phone.
struct NameSheet: View {
    let key: String
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    var body: some View {
        NavigationStack {
            Form {
                Section { TextField("Name", text: $name) } footer: { Text("Only this phone knows this name.") }
                Section { AsyncButton { let (key, name) = (key, name); try await model.write { try $0.setName(key: key, name: name) }; dismiss() } label: { Wide("Save") }.buttonStyle(.main) }.listRowBackground(Color.clear).listRowInsets(EdgeInsets())
            }
            .formStyle(.grouped)
            .navigationTitle("Name")
            .inlineTitle()
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
            .onAppear { name = model.names[key] ?? "" }
        }
    }
}

struct ConnectRow: View {
    @Environment(AppModel.self) private var model
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("This record is only on this phone.").font(.headline)
            Text("Connect to the server to use other devices or to share. It gets only encrypted data.").font(.subheadline).foregroundStyle(.secondary)
            AsyncButton("Connect") { try await model.connect() }.buttonStyle(.main)
        }
        .padding(.vertical, 4)
    }
}
