import AnamnesisCore
import AnamnesisGlance
import Foundation
import Observation
import WidgetKit

/// What the app gets from outside. The demo and the tests pass their own.
@MainActor public struct AppServices {
    public var makeCore: @Sendable (URL) async throws -> any HealthCore
    /// Clears the local database after the user agreed. The account stays on the server.
    public var eraseLocal: @Sendable () async throws -> Void
    public var passkeys: any PasskeyPerforming
    /// Shared with the widget.
    public var glances: GlanceStore
    public var calendar: CalendarSync
    public var health: HealthImport
    public var reloadWidgets: @MainActor () -> Void

    public init(
        makeCore: @escaping @Sendable (URL) async throws -> any HealthCore, eraseLocal: @escaping @Sendable () async throws -> Void = {}, passkeys: any PasskeyPerforming,
        glances: GlanceStore, calendar: CalendarSync, health: HealthImport, reloadWidgets: @escaping @MainActor () -> Void = {}
    ) {
        self.makeCore = makeCore
        self.eraseLocal = eraseLocal
        self.passkeys = passkeys
        self.glances = glances
        self.calendar = calendar
        self.health = health
        self.reloadWidgets = reloadWidgets
    }

    /// Without an App Group the widget shows only its buttons.
    public static var sharedGlances: GlanceStore {
        GlanceStore.shared() ?? GlanceStore(folder: URL.applicationSupportDirectory.appending(path: "Glance", directoryHint: .isDirectory))
    }
    /// Kept apart from the records, so that our calendar can still be found and removed when those are gone.
    public static var systemCalendar: CalendarSync { CalendarSync(store: EventKitStore(), file: URL.applicationSupportDirectory.appending(path: "Calendar/links.json")) }

    public static func live(server: URL) -> AppServices {
        #if DEBUG
        let passkeys: any PasskeyPerforming = DebugPasskeys.fromArguments(server: server) ?? SystemPasskeys()
        #else
        let passkeys = SystemPasskeys()
        #endif
        return AppServices(
            makeCore: { server in
                let keychain = KeychainStore()
                return try await LiveCore.open(directory: DataDirectory.prepare(keychain), server: server, store: keychain)
            },
            eraseLocal: {
                let keychain = KeychainStore()
                try await LiveCore.erase(directory: DataDirectory.prepare(keychain), store: keychain)
            },
            passkeys: passkeys, glances: sharedGlances, calendar: systemCalendar,
            health: HealthImport(store: HealthKitStore(), file: URL.applicationSupportDirectory.appending(path: "Health/import.json")), reloadWidgets: { WidgetCenter.shared.reloadAllTimelines() })
    }
}

@MainActor @Observable public final class AppModel {
    public enum Phase: Equatable {
        case starting
        /// `canErase` only when the core says that the local data can never be opened again.
        case failed(Problem, canErase: Bool)
        case signedOut
        /// Right after signing up. Shown once.
        case firstScan
        /// The new passkey is needed once more before the account exists.
        case confirming
        /// Signed in with the passkey of another phone. Offers one for here.
        case offeringPasskey
        /// This phone gets in only by signing out everywhere else: too many phones, or damaged keys.
        case othersMustSignOut
        /// The server went back to a time before the last "Sign out everywhere else". Only the user starts that again.
        case serverRestored
        /// Access has ended, or the account is closing. Shown once; the records stay readable behind it.
        case stopped(Standing)
        case ready
    }

    /// What the server says about the account. The records here stay readable in all of these.
    public enum Standing: Equatable { case normal, accessEnded, closing(Date?), logChanged }

    public enum Tab: Hashable, Sendable { case home, records }

    public private(set) var phase: Phase = .starting
    /// Goes up with every change, so open screens load again.
    public private(set) var revision = 0
    public private(set) var sync = SyncStatus(lastSynced: nil, waiting: 0, conflicts: 0, problem: nil)
    public private(set) var isSyncing = false
    public private(set) var standing = Standing.normal
    /// False on a phone that never had the records.
    private(set) var hasRecords = false
    /// The last run of the calendar, for the settings and for appointments that were changed there.
    public private(set) var calendarReport = CalendarReport()
    /// Which medicines are in the Reminders app.
    private(set) var medicines = MedicineReport()
    /// Something the user must know, but not a failure.
    var notice: Problem?
    private var toldStuck: [String] = []
    public var tab = Tab.home
    /// The three things the app is for. Also opened by the widget.
    public var isScanning = false
    public var isAsking = false
    public var isFeeling = false
    /// "What do you want to add?"
    public var isAdding = false
    /// Scan as soon as that list has closed.
    var scansNext = false
    private var holdsOthers = false
    private var isAway = false
    /// On the screen. A start in the background is not one: the import runs only while the app is open.
    private var isActive = false
    private var timesAway = 0
    /// Shown by the main screen, for actions from menus and swipes.
    public var problem: Problem?
    public let settings: AppSettings

    private let services: AppServices
    private var opened: (any HealthCore)?
    private var unconfirmed: PasskeyRequest?
    private var wanted: GlanceDoor?
    private var opening: Task<any HealthCore, any Error>?
    private var listening: Task<Void, Never>?
    private var planning: Task<Void, Never>?
    private var uploading: Task<Void, Never>?

    public init(settings: AppSettings, services: AppServices) {
        self.settings = settings
        self.services = services
    }

    /// Only screens shown after `start` succeeded use this.
    var core: any HealthCore {
        get throws {
            guard let opened else { throw Problem(title: String(localized: "Not ready yet"), message: String(localized: "Please try again in a moment.")) }
            return opened
        }
    }

    // MARK: Session

    public func start() async {
        phase = .starting
        do {
            _ = try await open()
            await refreshPhase()
            await syncNow()
            planOutside()
            await importHealth()
        } catch {
            let isLost = if case AppError.LocalDataLost = error { true } else { false }
            phase = .failed(Problem(error) ?? Problem(title: String(localized: "Something went wrong"), message: ""), canErase: isLost)
        }
    }

    /// Opens the core once.
    private func open() async throws -> any HealthCore {
        if let opened { return opened }
        if let opening { return try await opening.value }
        let task = Task { [services, settings] in try await services.makeCore(settings.server) }
        opening = task
        defer { opening = nil }
        let core = try await task.value
        opened = core
        let changes = core.changes()
        listening?.cancel()
        listening = Task { [weak self] in
            for await _ in changes {
                guard let self else { return }
                await self.changed()
            }
        }
        return core
    }

    private func close() {
        listening?.cancel()
        opened = nil
    }

    /// Loads the open screens again.
    func reload() { revision += 1 }

    private func changed() async {
        revision += 1
        if let core = opened {
            let before = sync.waiting
            sync = await core.syncStatus()
            // Upload what was just written.
            if sync.waiting > before { uploadSoon() }
        }
        // These wait for the user.
        switch phase {
        case .firstScan, .confirming, .offeringPasskey, .othersMustSignOut, .serverRestored: break
        default: await refreshPhase()
        }
        planOutside()
    }

    func refreshPhase() async {
        guard let core = opened else { return }
        let next = await currentPhase(core)
        if phase != next { phase = next }
        goThrough()
        if next == .signedOut || standing == .accessEnded { clearGlances() }
        revision += 1
    }

    private func currentPhase(_ core: any HealthCore) async -> Phase {
        let state = await core.state()
        standing = switch state {
        case .noAccount, .ready: .normal
        case .accessEnded: .accessEnded
        case .closing: .closing(await core.closingDate().map(Date.init(timestamp:)))
        case .logChanged: .logChanged
        }
        hasRecords = (try? await core.list(kind: .course)) != nil
        switch state {
        case .noAccount: return .signedOut
        case .ready: return .ready
        case .accessEnded, .closing, .logChanged:
            // Nothing is erased. Someone who is just typing is not interrupted: the Home screen has a notice.
            return hasRecords && phase == .ready ? .ready : .stopped(standing)
        }
    }

    // MARK: Account

    func signUp() async throws {
        let core = try core
        let request = try await core.beginSignUp()
        let credential = try await services.passkeys.register(optionsJSON: request.optionsJson)
        switch try await core.finishSignUp(ceremony: request.ceremony, credentialJson: credential) {
        case .done: await welcome()
        case .confirm(let request):
            unconfirmed = request
            phase = .confirming
        }
    }

    private func welcome() async {
        await refreshPhase()
        if phase == .ready { phase = .firstScan }
    }

    /// The second prompt for a new passkey, with the request it was made for. When the user cancels it, the same can be
    /// called again. When it fails for good, a new attempt starts from the first page.
    func confirmPasskey() async throws {
        let core = try core, isSigningUp = phase == .confirming
        guard let request = unconfirmed else { throw AppError.PasskeyUnsuitable }
        let credential = try await services.passkeys.signIn(optionsJSON: request.optionsJson)
        do {
            let step = isSigningUp ? try await core.finishSignUp(ceremony: request.ceremony, credentialJson: credential)
                : try await core.finishAddPasskey(ceremony: request.ceremony, credentialJson: credential)
            guard case .done = step else { throw AppError.PasskeyUnsuitable }
            unconfirmed = nil
            if isSigningUp { await welcome() }
        } catch AppError.Offline {
            throw AppError.Offline
        } catch {
            unconfirmed = nil
            if isSigningUp {
                problem = Problem(error)
                await refreshPhase()
            } else { throw error }
        }
    }

    /// For a new phone, and for one whose access has ended. Changes that were not sent stay.
    func signIn() async throws {
        do {
            let usedOther = try await askPasskey()
            if usedOther { phase = .offeringPasskey; Task { _ = try? await core.sync() } } else { await enter() }
        } catch AppError.OthersMustSignOut {
            phase = .othersMustSignOut
        } catch AppError.ServerRestored {
            phase = .serverRestored
        }
    }

    /// True when the passkey came from another phone. `OthersMustSignOut` and `ServerRestored`: the sign-in counts, but only
    /// for signing out everywhere else.
    private func askPasskey() async throws -> Bool {
        let core = try core
        let request = try await core.beginSignIn()
        let credential = try await services.passkeys.signIn(optionsJSON: request.optionsJson)
        _ = try await core.finishSignIn(ceremony: request.ceremony, credentialJson: credential)
        return WebAuthn.isFromAnotherDevice(credential)
    }

    /// Asks for the passkey only when the last time is more than 5 minutes ago.
    private func protected<T: Sendable>(_ work: @MainActor (any HealthCore) async throws -> T) async throws -> T {
        do {
            do { return try await work(core) } catch AppError.PasskeyNeeded {
                _ = try await askPasskey()
                // Signing in does not load what is new.
                await syncNow()
                return try await work(core)
            }
        } catch AppError.ServerRestored {
            // This comes first, and it has a page of its own.
            phase = .serverRestored
            throw CancellationError()
        }
    }

    /// From a page that waited for the user into the app.
    func enter() async {
        await refreshPhase()
        await syncNow()
        planOutside()
        await importHealth()
    }

    /// False when the new passkey has to be used once more, with `confirmPasskey`.
    func addPasskey() async throws -> Bool {
        let step = try await protected { core in
            let request = try await core.beginAddPasskey()
            let credential = try await services.passkeys.register(optionsJSON: request.optionsJson)
            return try await core.finishAddPasskey(ceremony: request.ceremony, credentialJson: credential)
        }
        guard case .confirm(let request) = step else { return true }
        unconfirmed = request
        return false
    }

    /// Nil when nothing gets lost and it is done. Otherwise the user has to see the list first.
    func signOutElsewhere() async throws -> [UnreadableRecord]? {
        do { return try await checkAndSignOut(agreed: []) } catch AppError.PasskeyNeeded {
            try await askForSignOut()
            return try await checkAndSignOut(agreed: [])
        }
    }

    /// After the user has agreed to lose `agreed`. Not nil when the list has changed since: then it must be seen again.
    func finishSignOutElsewhere(agreed: [UnreadableRecord]) async throws -> [UnreadableRecord]? {
        do {
            try await untilDone { try await self.core.signOutEverywhereElse() }
            holdsOthers = false
            return nil
        } catch AppError.PasskeyNeeded {
            // Too much time has passed, so it starts again with the check.
            try await askForSignOut()
            return try await checkAndSignOut(agreed: agreed)
        }
    }

    private func checkAndSignOut(agreed: [UnreadableRecord]) async throws -> [UnreadableRecord]? {
        let lost = try await untilDone { try await self.core.checkSignOutEverywhereElse() }
        holdsOthers = true
        guard agreed.covers(lost) else { return lost }
        try await untilDone { try await self.core.signOutEverywhereElse() }
        holdsOthers = false
        return nil
    }

    private func askForSignOut() async throws {
        do { _ = try await askPasskey() } catch AppError.OthersMustSignOut {} catch AppError.ServerRestored {}
    }

    /// The user went back after the check. Until then the other phones cannot send anything.
    func letOthersGoOn() async {
        guard holdsOthers else { return }
        holdsOthers = false
        try? await opened?.cancelSignOutEverywhereElse()
    }

    /// iOS cuts the connection when the app goes to the background. The same call goes on where it was.
    private func untilDone<T: Sendable>(_ work: @MainActor () async throws -> T) async throws -> T {
        while true {
            let before = timesAway
            do { return try await work() } catch AppError.Offline where isAway || timesAway != before {
                while isAway { try await Task.sleep(for: .milliseconds(300)) }
            }
        }
    }

    public func wentAway() {
        isAway = true
        isActive = false
        timesAway += 1
    }

    /// For the one offer to delete them.
    func unreadable() async -> [UnreadableRecord] { (try? await opened?.unreadableRecords()) ?? [] }

    func deleteUnreadable(_ records: [UnreadableRecord]) async throws {
        for record in records { try await core.deleteForever(id: record.record) }
    }

    /// For the one offer to delete them. Without an answer they stay.
    func olderFiles() async -> [OlderFiles] { (try? await opened?.olderFiles()) ?? [] }

    func deleteOlderFiles(_ files: [OlderFiles]) async throws {
        for file in files { try await core.deleteOlderFiles(document: file.document) }
    }

    /// Whether others wrote something after their access had ended.
    func hasLateEntries() async -> Bool {
        _ = try? await opened?.sync()
        return ((try? await opened?.lateEntries()) ?? []).isEmpty == false
    }

    func keepLate(_ versionId: String) async throws {
        do { _ = try await core.keepLateEntry(versionId: versionId) } catch AppError.Refused {
            throw Problem(title: String(localized: "Not yet"), message: String(localized: "Keep the entry that this one belongs to first."))
        }
        // The list is read again: an older version may have taken the place of this one.
        reload()
    }

    func discardLate(_ versionId: String) async throws {
        defer { reload() }
        try await core.discardLateEntry(versionId: versionId)
    }

    func signOut(loseUnsent: Bool) async throws {
        try await core.signOut(loseUnsent: loseUnsent)
        await leave()
    }

    /// The account closes for everyone now, and the server erases it later. The records here stay.
    func deleteAccount() async throws {
        _ = try await protected { try await $0.deleteAccount() }
        await refreshPhase()
        if standing != .normal { phase = .stopped(standing) }
    }

    func keepAccount() async throws {
        try await protected { try await $0.keepAccount() }
        await enter()
    }

    /// Leaves the page about the account. The notice on the Home screen stays.
    func lookAtRecords() {
        if hasRecords { phase = .ready }
        planOutside()
    }

    func eraseLocal() async throws {
        try await services.eraseLocal()
        await clearOutside()
        settings.forgetAccount()
        close()
        await start()
    }

    private func leave() async {
        await clearOutside()
        settings.forgetAccount()
        await refreshPhase()
    }

    /// Everything that Anamnesis put outside its own database.
    private func clearOutside() async {
        await health.stop()
        planning?.cancel()
        clearGlances()
        do { try await services.calendar.removeAll() } catch {
            problem = Problem(title: String(localized: "The Anamnesis calendar is still there"), message: String(localized: "It could not be removed. Delete the calendar and the list named Anamnesis in the Calendar and Reminders apps yourself."))
            await services.calendar.forget()
        }
        calendarReport = CalendarReport()
        medicines = MedicineReport()
    }

    private func clearGlances() {
        try? services.glances.clear()
        services.reloadWidgets()
    }

    // MARK: Work

    /// For menus and swipe actions. Buttons on a sheet use `AsyncButton`, which shows its own message.
    func run(_ work: @escaping @MainActor (any HealthCore) async throws -> Void) {
        Task {
            do { try await work(core) } catch { problem = Problem(error) }
        }
    }

    func run(withoutCore work: @escaping @MainActor () async throws -> Void) {
        Task { do { try await work() } catch { problem = Problem(error) } }
    }

    func syncNow() async {
        guard [.ready, .stopped(standing)].contains(phase), !isSyncing, let core = opened else { return }
        isSyncing = true
        defer { isSyncing = false }
        do {
            sync = try await core.sync()
        } catch {
            // Being offline is normal. The status screen says what is waiting.
            sync = await core.syncStatus()
        }
        // The answer may be that this device was removed, or that the account is closing.
        await refreshPhase()
    }

    private func uploadSoon() {
        uploading?.cancel()
        uploading = Task {
            try? await Task.sleep(for: .seconds(2))
            if !Task.isCancelled { await syncNow() }
        }
    }

    public func becameActive() async {
        isAway = false
        isActive = true
        await syncNow()
        planOutside()
        await importHealth()
    }

    // MARK: Apple Health

    var health: HealthImport { services.health }

    /// After syncing, so that it knows when another phone took over. What it writes is sent like any other change.
    private func importHealth() async {
        guard settings.health, isActive, phase == .ready, standing == .normal, let core = opened else { return }
        await health.update(core)
    }

    /// Shows Apple's page when it was not shown yet. The answer is not known to the app.
    func turnOnHealth() async throws {
        let core = try core
        if try await health.store.needsAsking() { try await health.store.ask() }
        // Closed without an answer.
        guard try await !health.store.needsAsking() else { return }
        await syncNow()
        settings.health = true
        await health.start(core)
    }

    func turnOffHealth() async {
        settings.health = false
        await health.stop()
    }

    // MARK: Widget

    private func writeGlances() async {
        guard standing != .accessEnded, let core = opened, let snapshot = try? await Glances.snapshot(core, showsNames: settings.showsWidgetNames) else { return }
        // The user may have signed out while this was collected.
        guard await core.state() != .noAccount, standing != .accessEnded else { return }
        try? services.glances.save(snapshot)
        services.reloadWidgets()
    }

    /// A button on the widget. The app may still be starting.
    public func open(_ door: GlanceDoor) {
        wanted = door
        goThrough()
    }

    private func goThrough() {
        guard let door = wanted, phase == .ready else { return }
        wanted = nil
        // Something else that the user is doing stays.
        guard !isScanning, !isAsking, !isFeeling, !isAdding else { return }
        switch door {
        case .scan: isScanning = true
        case .ask: isAsking = true
        case .feel: isFeeling = true
        }
    }

    func closedAdding() {
        guard scansNext else { return }
        scansNext = false
        isScanning = true
    }

    /// Entered by mistake. The parts that name others go first.
    func undo(_ records: [Record]) async throws {
        for record in records.reversed() { try await core.markError(id: record.id, versionId: record.envelope.versionId) }
    }

    // MARK: Calendar

    func calendarAccess(_ kind: CalendarKind) async -> CalendarAccess { await services.calendar.access(kind) }
    func requestCalendar(_ kind: CalendarKind) async -> Bool { await services.calendar.request(kind) }
    enum CalendarOutcome: Equatable { case done, refused, copied(String) }

    /// Asks for the permission at this moment. `copied`: the entries would go to that online account, so the user decides first.
    func turnOnCalendar(_ kind: CalendarKind, allowingCopies: Bool = false) async throws -> CalendarOutcome {
        guard await requestCalendar(kind) else { return .refused }
        switch await calendarPlace(kind) {
        case .copied(let account) where !settings.calendar.allowsCopies:
            guard allowingCopies else { return .copied(account) }
            settings.calendar.allowsCopies = true
            settings.calendar.details = false
        case .none: throw Problem(title: String(localized: "There is no calendar on this device"), message: String(localized: "Open the Calendar or Reminders app once, then try again."))
        default: break
        }
        func set(_ isOn: Bool) { if kind == .event { settings.calendar.events = isOn } else { settings.calendar.reminders = isOn } }
        set(true)
        do { try await updateCalendar() } catch {
            set(false)
            // A device can have a calendar of its own and still refuse a new one in it.
            throw Problem(title: String(localized: "The calendar could not be made"), message: String(localized: "Nothing was added. You can try again."))
        }
        return .done
    }

    func calendarPlace(_ kind: CalendarKind) async -> CalendarPlace { await services.calendar.place(kind) }

    func updateCalendar() async throws {
        guard hasRecordsOpen, settings.calendar.any else { return }
        let plan = try await Self.calendarPlan(core, choices: settings.calendar)
        // Turned off in the meantime.
        guard hasRecordsOpen, settings.calendar.any else { return }
        calendarReport = try await services.calendar.run(plan, choices: settings.calendar)
    }

    func turnOffCalendar(_ kinds: Set<CalendarKind>) async throws {
        if kinds.contains(.event) { settings.calendar.events = false }
        if kinds.contains(.reminder) { settings.calendar.reminders = false }
        if !settings.calendar.any { settings.calendar.allowsCopies = false; settings.calendar.details = false }
        do { try await services.calendar.removeAll(kinds, keepingMedicines: true) } catch {
            throw Problem(title: String(localized: "The Anamnesis calendar is still there"), message: String(localized: "It could not be removed. Delete the calendar and the list named Anamnesis in the Calendar and Reminders apps yourself."))
        }
        calendarReport = CalendarReport()
        try await updateCalendar()
    }

    /// Puts the appointment back into the calendar as it is in the record.
    func restoreInCalendar(_ key: String) async throws {
        try await services.calendar.takeBack(key)
        try await updateCalendar()
    }

    nonisolated static func calendarPlan(_ core: any HealthCore, choices: CalendarChoices, now: Date = .now, zone: TimeZone = .current) async throws -> CalendarPlan {
        var input = CalendarPlan.Input()
        input.appointments = try await core.list(kind: .appointment)
        input.recommendations = try await core.list(kind: .recommendation)
        if choices.showsDetails {
            for case .appointment(let appointment) in input.appointments.map(\.body) {
                if let id = appointment.provider, input.providers[id] == nil { input.providers[id] = try await core.get(id: id)?.title }
            }
        }
        return CalendarPlan.make(input, choices: choices, now: now, zone: zone)
    }

    // MARK: Medicines in the Reminders app

    /// Makes what is in the Reminders app equal to the records, and says so when something there was out of date.
    func updateMedicines(adding wish: CalendarSync.Wish? = nil, isQuiet: Bool = false) async throws {
        guard hasRecordsOpen || phase == .firstScan else { return }
        let courses = try await core.courses(today: Day.string(.now))
        guard hasRecordsOpen || phase == .firstScan else { return }
        let report = try await services.calendar.run(courses, adding: wish, isQuiet: isQuiet)
        medicines = report
        guard !isQuiet else { return }
        if !report.changes.isEmpty {
            notice = Problem(title: String(localized: "Your reminders changed"), message: report.changes.map { change in
                let name = change.name ?? String(localized: "A medicine that is no longer in your records")
                return change.lines.isEmpty ? String(localized: "\(name): the reminders were removed.") : String(localized: "\(name): the reminders now say") + "\n" + change.lines.joined(separator: "\n")
            }.joined(separator: "\n\n"))
        }
        if !report.stuck.isEmpty, report.stuck != toldStuck {
            notice = Problem(title: String(localized: "Old reminders on this phone"), message: String(localized: "Anamnesis may no longer change your Reminders app. The reminders for these medicines are out of date: \(report.stuck.formatted(.list(type: .and))). Delete them there yourself."))
        }
        toldStuck = report.stuck
    }

    /// From time to time while the app is closed, when iOS allows it. It gets the changes of other phones and corrects the reminders.
    /// While the phone is locked, its records are closed too, and this does nothing.
    public func refreshInBackground(isUnlocked: Bool) async {
        guard isUnlocked else { return }
        if opened == nil { await start() } else { await syncNow() }
        // Here, not later: iOS stops the app when this returns.
        planning?.cancel()
        try? await updateMedicines(isQuiet: true)
        guard hasRecordsOpen else { return }
        try? await updateCalendar()
        await writeGlances()
    }

    /// False when the user does not allow access to the Reminders app.
    func addReminders(_ course: String, isPrivate: Bool) async throws -> Bool {
        guard await requestCalendar(.reminder) else { return false }
        try await updateMedicines(adding: .init(course: course, isPrivate: isPrivate))
        return true
    }

    func addFeelingReminder(at time: String) async throws -> Bool {
        guard await requestCalendar(.reminder) else { return false }
        try await services.calendar.askFeeling(at: time)
        try await updateMedicines()
        return true
    }

    func removeFeelingReminder() async throws {
        try await services.calendar.stopAskingFeeling()
        try await updateMedicines()
    }

    func removeReminders(_ course: String) async throws {
        try await services.calendar.removeMedicine(course)
        try await updateMedicines()
    }

    /// The account that gets a copy of every reminder, for example iCloud.
    func remindersAccount() async -> String? { if case .copied(let name) = await calendarPlace(.reminder) { name } else { nil } }

    private var hasRecordsOpen: Bool { phase == .ready }

    /// Brings the widget and the calendar up to date with the record.
    func planOutside() {
        planning?.cancel()
        guard hasRecordsOpen else { return }
        planning = Task {
            // Several changes often arrive together.
            try? await Task.sleep(for: .milliseconds(400))
            guard !Task.isCancelled else { return }
            await writeGlances()
            guard !Task.isCancelled else { return }
            // Medicines first: an old dose is worse than an old appointment.
            try? await updateMedicines()
            guard !Task.isCancelled else { return }
            try? await updateCalendar()
        }
    }
}

extension [UnreadableRecord] {
    /// True when the user has already seen all of `now`. A record of which only a file was lost may now be lost itself.
    func covers(_ now: [UnreadableRecord]) -> Bool {
        now.allSatisfy { new in contains { $0.record == new.record && ($0.versions > 0 || new.versions == 0) } }
    }
}
