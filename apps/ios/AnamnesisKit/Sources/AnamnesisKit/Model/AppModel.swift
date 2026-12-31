import AnamnesisCore
import AnamnesisGlance
import AnamnesisShared
import Foundation
import Observation

/// The open record and what the screens share. Every write names its person; there is no "current" one.
@MainActor @Observable public final class AppModel {
    enum Phase: Equatable { case starting, welcome, ready, failed(Problem) }
    enum Tab: Hashable { case today, people, chats, settings }

    private(set) var phase: Phase = .starting
    var tab: Tab = .today
    var isLogging = false
    /// Another app asks to be connected.
    var appLink: AppLink?
    var problem: Problem?
    /// Grows with every change. Screens load again.
    private(set) var revision = 0
    private(set) var people: [PersonInfo] = []
    private(set) var broken: [Broken] = []
    private(set) var account = ""
    /// Names for accounts and devices, which only this phone knows.
    private(set) var names: [String: String] = [:]
    func name(_ key: String) -> String { names[key] ?? Names.short(key) }
    private(set) var status: Status?
    private(set) var isSyncing = false
    /// Why the last sync did not work. Nil after one that did.
    private(set) var syncProblem: Problem?
    private(set) var book = FormBook(groups: [], actions: [])

    /// Only the demo has another one, whose answers are written down.
    /// The last value says whether the chat begins with a document. Only the demo's written answers need it.
    public var openChat: @Sendable (Health, String, Bool) throws -> Conversation = { health, person, _ in try health.openChat(person: person) }

    let settings: AppSettings
    let reminders: Reminders
    private let phone: Phone
    let passkeys: any PasskeyPerforming
    private let cards: CardStore?
    private var health: Health?
    private var again = false
    private var starting: Task<Void, Never>?
    private var syncing: Task<Void, Never>?
    private var updatingCard: Task<Void, Never>?
    /// Whether this phone may remind at all.
    private(set) var mayRemind = Reminders.Permission.unknown

    public init(phone: Phone, settings: AppSettings, passkeys: any PasskeyPerforming, reminders: Reminders = Reminders(), cards: CardStore? = .shared()) {
        self.phone = phone
        self.settings = settings
        self.passkeys = passkeys
        self.reminders = reminders
        self.cards = cards
    }

    // MARK: Start

    public func start() async {
        // The screen and a wake-up in the background can both ask. The record is opened once.
        if let starting { return await starting.value }
        let task = Task { await open() }
        starting = task
        await task.value
        starting = nil
    }
    private func open() async {
        guard health == nil else { return }
        phase = .starting
        do {
            book = try Read.json(forms())
            let phone = phone
            let health = try await Work.run { () -> Health? in
                let place = try phone.place()
                return place.hasRecord() ? try place.open() : nil
            }
            if let health { await use(health) } else { phase = .welcome }
        } catch { phase = .failed(Problem(error) ?? Problem(title: "", message: "")) }
    }

    /// For the welcome screens: a call that ends with an open record.
    func begin(_ work: @escaping @Sendable (Place) throws -> Health?) async throws -> Bool {
        let phone = phone
        guard let health = try await Work.run({ try work(try phone.place()) }) else { return false }
        await use(health)
        return true
    }
    func atPlace<T: Sendable>(_ work: @escaping @Sendable (Place) throws -> T) async throws -> T {
        let phone = phone
        return try await Work.run { try work(try phone.place()) }
    }

    /// Restores from a backup and what opens it. What went wrong on the way is said, and the records are here all the same.
    func restore(backup: Data, recovery: Data?, connected: Bool) async throws {
        let done: Restored
        if let recovery {
            done = try await atPlace { try $0.restore(backup: backup, recovery: recovery, connected: connected) }
        } else {
            let request = try await atPlace { try $0.backupPasskeyOptions(connected: connected) }
            let credential = try await passkeys.signIn(optionsJSON: request.options)
            done = try await atPlace { try $0.restoreWithPasskey(backup: backup, request: request, credential: credential, connected: connected) }
        }
        await use(done.health)
        let words = [
            done.damaged ? String(localized: "Part of the backup is damaged. Everything before the damage was restored. Keep the backup file.") : nil,
            done.problem.map { String(localized: "This phone could not connect to the server: \($0). The records are here. To try again, clear this phone and restore once more.") },
        ].compactMap { $0 }
        if !words.isEmpty { problem = Problem(title: String(localized: "Restored, but not completely"), message: words.joined(separator: "\n\n")) }
    }

    private func use(_ health: Health) async {
        self.health = health
        await changed(sync: false)
        phase = .ready
        sync()
    }

    public func becameActive() async {
        guard health != nil else {
            // It may have been tried in the background, before the phone was unlocked for the first time.
            if case .failed = phase { await start() }
            return
        }
        await takeZone()
        await changed()
    }
    /// A plan can follow the local time, so the reminders depend on where the phone is.
    private func takeZone() async {
        guard let health else { return }
        let zone = TimeZone.current.identifier
        _ = try? await Work.run { try health.setZone(zone: zone) }
    }

    /// The extension or another call may have changed something.
    public func refreshInBackground() async {
        // iOS may have started the app only for this, without any screen.
        if health == nil { await start() }
        guard health != nil else { return }
        await takeZone()
        await changed(sync: false)
        await syncNow()
    }

    // MARK: Calls into the core

    func read<T: Sendable>(_ work: @escaping @Sendable (Health) throws -> T) async throws -> T {
        guard let health else { throw CancellationError() }
        return try await Work.run { try work(health) }
    }
    func load<T: Sendable>(_ work: @escaping @Sendable (Health) throws -> T) async throws -> T { try await read(work) }
    func get<T: Decodable & Sendable>(_ work: @escaping @Sendable (Health) throws -> String) async throws -> T {
        try await read { try Read.json(try work($0)) }
    }
    /// Anything that changes the record. The reminders, the card and the server follow.
    @discardableResult func write<T: Sendable>(_ work: @escaping @Sendable (Health) throws -> T) async throws -> T {
        let finished = Platform.finishing()
        do {
            let result = try await read(work)
            await changed(sync: false)
            Task { await syncNow(); finished() }
            return result
        } catch { finished(); throw error }
    }

    func changed(sync wantsSync: Bool = true) async {
        do {
            let all: People = try await get { try $0.people() }
            (people, broken, account, names) = (all.people, all.broken, all.account, all.names)
            status = try await get { try $0.status() }
        } catch { problem = Problem(error) }
        revision += 1
        let names = settings.namesMedicines
        if phone.namesMedicines != names { phone.namesMedicines = names }
        // Not after the phone was cleared in the meantime.
        if let plan = try? await read({ try ReminderPlan.read($0) }), health != nil { await reminders.schedule(plan, naming: names) }
        mayRemind = await reminders.permission()
        await updateCard()
        if wantsSync { sync() }
    }

    /// Asked when there is something to remind of, not before.
    func askForReminders() async {
        guard await reminders.permission() == .unknown else { return }
        await reminders.ask()
        await changed(sync: false)
    }

    func person(_ id: String) -> PersonInfo? { people.first { $0.id == id } }
    var readable: [PersonInfo] { people.filter { !$0.pending } }
    var writable: [PersonInfo] { people.filter(\.canWrite) }

    // MARK: Server

    func sync() {
        Task { await syncNow() }
    }
    func syncNow() async {
        guard health != nil, status?.server != nil else { return }
        // One at a time. Whoever comes later waits for one that has seen their change.
        if let syncing { again = true; return await syncing.value }
        let task = Task { await runSync() }
        syncing = task
        await task.value
    }
    private func runSync() async {
        isSyncing = true
        repeat {
            again = false
            do {
                _ = try await read { try $0.sync() }
                syncProblem = nil
                await tellPush()
            } catch { syncProblem = Problem(error) }
            await changed(sync: false)
        } while again
        isSyncing = false
        syncing = nil
    }
    func connect() async throws {
        let address = phone.address
        try await write { try $0.connect(server: address) }
        await syncNow()
    }

    /// Where our server sends alerts for this phone. Told once for each start, and when it changes.
    public var push: (platform: String, token: String)? { didSet { told = false; Task { await tellPush() } } }
    private var told = false
    private func tellPush() async {
        guard let push, !told, status?.server != nil else { return }
        do { try await read { try $0.setPush(platform: push.platform, token: push.token) }; told = true } catch {}
    }

    /// For the Demo configuration: a new record with invented content.
    public func demo(_ fill: @escaping @Sendable (Health) throws -> Void) async throws {
        while phase == .starting { try await Task.sleep(for: .milliseconds(50)) }
        guard phase == .welcome else { return }
        _ = try await begin { let health = try $0.create(); try fill(health); return health }
    }

    // MARK: Emergency card

    var card: CardChoice? {
        get { cards?.choice }
        set {
            cards?.choice = newValue
            Task { await updateCard() }
        }
    }
    /// Texts change with the record. A line that is gone from it leaves the card too.
    private func updateCard() async {
        // One after the other: an older answer must never bring back a line that was removed.
        let before = updatingCard
        let next = Task { await before?.value; await writeCard() }
        updatingCard = next
        await next.value
    }
    private func writeCard() async {
        guard let cards else { return }
        guard let choice = cards.choice, !choice.lines.isEmpty else { cards.clear(); return }
        guard let now: CardLines = try? await get({ try $0.card(person: choice.person) }) else {
            // The record is gone from this phone, for example because it is no longer shared.
            if health != nil, person(choice.person) == nil { cards.choice = nil; cards.clear() }
            return
        }
        guard health != nil, cards.choice == choice else { return }
        let lines = now.lines.filter { choice.lines.contains($0.id) }
        cards.save(EmergencyCard(name: choice.showsName ? now.name : nil, lines: lines.map { .init(section: $0.section, text: $0.text) }))
    }

    /// First on the server. If that fails, everything stays here too.
    func deleteAccount() async throws {
        guard let health else { return }
        try await Work.run { try health.deleteAccount() }
        try await erase()
    }

    /// Takes everything off this phone.
    func erase() async throws {
        let phone = phone
        health = nil
        cards?.choice = nil
        await updateCard()
        told = false
        do { try await Work.run { try phone.erase() } } catch {
            // No page can show a record that is closed. This one says so and can try again.
            phase = .failed(Problem(error) ?? Problem(title: "", message: ""))
            throw error
        }
        await reminders.clear()
        cards?.choice = nil
        cards?.clear()
        settings.forget()
        (people, broken, account, names, status, syncProblem) = ([], [], "", [:], nil, nil)
        tab = .today
        phase = .welcome
    }
}
