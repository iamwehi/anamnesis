import AnamnesisCore
import AnamnesisGlance
import SwiftUI

/// The whole app, for the app target and the demo.
public struct RootView: View {
    private let model: AppModel
    private let lock: AppLock
    @Environment(\.scenePhase) private var scenePhase

    public init(model: AppModel, lock: AppLock) {
        self.model = model
        self.lock = lock
    }

    public var body: some View {
        PhaseView()
            .environment(model)
            .environment(lock)
            .modifier(PrivacyShielding(lock: lock))
            .task { if model.phase == .starting { await model.start() } }
            .onReceive(NotificationCenter.default.publisher(for: .NSSystemTimeZoneDidChange)) { _ in Task { await model.becameActive() } }
            .onReceive(NotificationCenter.default.publisher(for: .NSSystemClockDidChange)) { _ in Task { await model.becameActive() } }
            .onReceive(NotificationCenter.default.publisher(for: .NSCalendarDayChanged).receive(on: DispatchQueue.main)) { _ in Task { await model.becameActive() } }
            .onOpenURL { if let link = AppLink($0) { model.appLink = link } }
            .onChange(of: scenePhase) { _, phase in if phase == .active { Task { await model.becameActive() } } }
    }
}

struct PhaseView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        Group {
            switch model.phase {
            case .starting: ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            case .failed(let problem):
                ContentUnavailableView {
                    Label(problem.title, systemImage: "exclamationmark.triangle")
                } description: { Text(problem.message) } actions: {
                    AsyncButton("Try again") { await model.start() }.buttonStyle(.main)
                    EraseButton()
                }
            case .welcome: WelcomeScreen()
            case .ready: MainTabs()
            }
        }
        .problemAlert($model.problem)
    }
}

struct MainTabs: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        TabView(selection: $model.tab) {
            Tab("Today", systemImage: "checklist", value: AppModel.Tab.today) { TodayScreen() }
            Tab("People", systemImage: "person.2", value: AppModel.Tab.people) { PeopleScreen() }
            Tab("Chats", systemImage: "bubble.left.and.text.bubble.right", value: AppModel.Tab.chats) { ChatsScreen() }
            Tab("Settings", systemImage: "gearshape", value: AppModel.Tab.settings) { SettingsScreen() }
        }
        .sheet(isPresented: $model.isLogging) { QuickLogSheet() }
        .sheet(item: $model.appLink) { ConnectAppSheet(link: $0.text) }
    }
}

enum Route: Hashable {
    case person(String), record(person: String, record: String), timeline(String), medicines(String), plan(person: String, plan: String)
    /// With the entry of a document, the chat begins with its text.
    case chat(String, document: String? = nil), oldChats(String)
    case allergies(String), appointments(String), conflicts(String), sharing(String), export(String), search(person: String, types: [String], title: String)
    case account, devices, backup, reminders, card, lock, about
}

extension View {
    func routes() -> some View {
        navigationDestination(for: Route.self) { route in
            switch route {
            case .person(let id): WithPerson(id: id) { PersonScreen(person: $0) }
            case .record(let id, let record): WithPerson(id: id) { RecordScreen(person: $0, record: record) }
            case .timeline(let id): WithPerson(id: id) { TimelineScreen(person: $0, types: [], title: String(localized: "Timeline")) }
            case .search(let id, let types, let title): WithPerson(id: id) { TimelineScreen(person: $0, types: types, title: title) }
            case .medicines(let id): WithPerson(id: id) { MedicinesScreen(person: $0) }
            case .plan(let id, let plan): WithPerson(id: id) { PlanScreen(person: $0, plan: plan) }
            case .allergies(let id): WithPerson(id: id) { AllergiesScreen(person: $0) }
            case .appointments(let id): WithPerson(id: id) { AppointmentsScreen(person: $0) }
            case .chat(let id, let document): WithPerson(id: id) { ChatScreen(person: $0, document: document) }
            case .oldChats(let id): WithPerson(id: id) { OldChatsScreen(person: $0) }
            case .conflicts(let id): WithPerson(id: id) { ConflictsScreen(person: $0) }
            case .sharing(let id): WithPerson(id: id) { SharingScreen(person: $0) }
            case .export(let id): WithPerson(id: id) { ExportScreen(person: $0) }
            case .account: AccountScreen()
            case .devices: DevicesScreen()
            case .backup: BackupScreen()
            case .reminders: RemindersScreen()
            case .card: CardScreen()
            case .lock: AppLockScreen()
            case .about: AboutScreen()
            }
        }
    }
}

/// The person as they are now: a role can change while a screen is open.
private struct WithPerson<Content: View>: View {
    let id: String
    @ViewBuilder let content: (PersonInfo) -> Content
    @Environment(AppModel.self) private var model
    var body: some View {
        if let person = model.person(id) { content(person) } else { ContentUnavailableView("This record is no longer on this phone", systemImage: "person.slash") }
    }
}

struct DeleteAccountButton: View {
    @Environment(AppModel.self) private var model
    @State private var asks = false
    var body: some View {
        Button("Delete my account", role: .destructive) { asks = true }
            .accessibilityIdentifier("delete-account")
            .confirmationDialog("Delete your account?", isPresented: $asks, titleVisibility: .visible) {
                Button("Delete everything", role: .destructive) { Task { do { try await model.deleteAccount() } catch { model.problem = Problem(error) } } }
                    .accessibilityIdentifier("confirm-delete")
            } message: { Text("Your account and all your records are deleted for good, on the server and on this phone. Nobody can bring them back.") }
    }
}

struct EraseButton: View {
    @Environment(AppModel.self) private var model
    @State private var asks = false
    var body: some View {
        Button("Clear this phone", role: .destructive) { asks = true }
            .confirmationDialog("Clear the records on this phone?", isPresented: $asks, titleVisibility: .visible) {
                Button("Clear this phone", role: .destructive) { Task { do { try await model.erase() } catch { model.problem = Problem(error) } } }
                    .accessibilityIdentifier("confirm-clear")
            } message: {
                Text(model.status?.backedUp == true ? "Changes that were not sent are lost. You can open the rest again with your passkey, another device, or a backup and your recovery file."
                     : "This phone has the only key. Without it nobody can ever open these records again, and neither can we.")
            }
    }
}
