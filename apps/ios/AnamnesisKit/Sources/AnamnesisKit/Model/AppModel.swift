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
    public var reminders: any ReminderScheduling
    /// Shared with the widgets. Also holds the taps from notifications.
    public var glances: GlanceStore
    public var calendar: CalendarSync
    public var reloadWidgets: @MainActor () -> Void

    public init(
        makeCore: @escaping @Sendable (URL) async throws -> any HealthCore, eraseLocal: @escaping @Sendable () async throws -> Void = {}, passkeys: any PasskeyPerforming,
        reminders: any ReminderScheduling, glances: GlanceStore, calendar: CalendarSync, reloadWidgets: @escaping @MainActor () -> Void = {}
    ) {
        self.makeCore = makeCore
        self.eraseLocal = eraseLocal
        self.passkeys = passkeys
        self.reminders = reminders
        self.glances = glances
        self.calendar = calendar
        self.reloadWidgets = reloadWidgets
    }

    /// Without an App Group the widgets stay empty, but taps on notifications still need a place.
    public static var sharedGlances: GlanceStore {
        GlanceStore.shared() ?? GlanceStore(folder: URL.applicationSupportDirectory.appending(path: "Glance", directoryHint: .isDirectory))
    }
    /// Kept apart from the records, so that our calendar can still be found and removed when those are gone.
    public static var systemCalendar: CalendarSync { CalendarSync(store: EventKitStore(), file: URL.applicationSupportDirectory.appending(path: "Calendar/links.json")) }

    public static func live() -> AppServices {
        let name = Platform.deviceName
        return AppServices(
            makeCore: { server in
                let keychain = KeychainStore()
                return try await LiveCore.open(directory: DataDirectory.prepare(keychain), server: server, deviceName: name, store: keychain)
            },
            eraseLocal: {
                let keychain = KeychainStore()
                try await LiveCore.erase(directory: DataDirectory.prepare(keychain), store: keychain)
            },
            passkeys: SystemPasskeys(), reminders: SystemReminders(), glances: sharedGlances, calendar: systemCalendar, reloadWidgets: { WidgetCenter.shared.reloadAllTimelines() })
    }
}

@MainActor @Observable public final class AppModel {
    public enum Phase: Equatable {
        case starting
        /// `canErase` only when the core says that the local data can never be opened again.
        case failed(Problem, canErase: Bool)
        case signedOut
        case locked
        /// Another device approved this one; the user compares the words before anything is trusted.
        case comparing(words: String)
        case saveWords(NewAccount)
        /// The server closed the account to this device, and there are no records here to show.
        case stopped(Standing)
        /// Replacing every key after a theft. Goes on after a restart.
        case replacing(PendingReplacement)
        case replaced(Reconnect)
        /// Copying everything to a new account, for new recovery words. Goes on after a restart.
        case moving(PendingMove)
        case moved(MoveResult)
        case ready
    }

    /// What the server says about the account. The records on this device stay readable in all of these.
    public enum Standing: Equatable { case normal, accessEnded, frozen, closing(Date?), logChanged }

    public enum Tab: Hashable, Sendable { case today, medicines, symptoms, care, records }

    public private(set) var phase: Phase = .starting
    /// Goes up with every change, so open screens load again.
    public private(set) var revision = 0
    public private(set) var sync = SyncStatus(lastSynced: nil, waiting: 0, conflicts: 0, problem: nil)
    public private(set) var isSyncing = false
    public private(set) var standing = Standing.normal
    /// Who still has to be connected again after a key replacement or a move.
    public private(set) var reconnect: Reconnect?
    public private(set) var hasOldAccount = false
    public private(set) var isWordsCheckDue = false
    /// The last run of the calendar, for the settings and for appointments that were changed there.
    public private(set) var calendarReport = CalendarReport()
    public var tab = Tab.today
    /// Shown by the main screen, for actions from menus and swipes.
    public var problem: Problem?
    public let settings: AppSettings

    private let services: AppServices
    private var opened: (any HealthCore)?
    private var opening: Task<any HealthCore, any Error>?
    private var applying: Task<Void, Never>?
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
            await applyActions()
            await syncNow()
            planOutside()
        } catch {
            let isLost = if case AppError.LocalDataLost = error { true } else { false }
            phase = .failed(Problem(error) ?? Problem(title: String(localized: "Something went wrong"), message: ""), canErase: isLost)
        }
    }

    /// Opens the core once, also when a notification starts the app in the background while the screen is starting too.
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
        // The words must stay on screen until they are saved or compared.
        switch phase {
        case .saveWords, .comparing, .replacing, .replaced, .moving, .moved: break
        default: await refreshPhase()
        }
        planOutside()
    }

    func refreshPhase() async {
        guard let core = opened else { return }
        let next = await currentPhase(core)
        if phase != next { phase = next }
        reconnect = try? await core.toReconnect()
        hasOldAccount = await core.hasOldAccount()
        isWordsCheckDue = next == .ready && standing == .normal ? (try? await core.wordsCheckDue(now: Date.now.timestamp)) ?? false : false
        if next == .signedOut || standing == .accessEnded { clearGlances() }
        revision += 1
    }

    private func currentPhase(_ core: any HealthCore) async -> Phase {
        let state = await core.state()
        standing = switch state {
        case .noAccount, .signedInLocked, .ready: .normal
        case .accessEnded: .accessEnded
        case .frozen: .frozen
        case .closing: .closing(await core.closingDate().map(Date.init(timestamp:)))
        case .logChanged: .logChanged
        }
        if let pending = try? await core.pendingKeyReplacement() { return .replacing(pending) }
        if let words = await core.joinToConfirm() { return .comparing(words: words) }
        if let pending = try? await core.pendingMove() { return .moving(pending) }
        switch state {
        case .noAccount: return .signedOut
        case .signedInLocked: return .locked
        case .ready: return .ready
        case .accessEnded, .frozen, .closing, .logChanged:
            // Nothing is erased. A device that never had the records has nothing to show.
            return (try? await core.list(kind: .course)) == nil ? .stopped(standing) : .ready
        }
    }

    func signUp() async throws {
        let core = try core
        let request = try await core.beginSignUp()
        let credential = try await services.passkeys.register(optionsJSON: request.optionsJson)
        let account = try await core.finishSignUp(ceremony: request.ceremony, credentialJson: credential)
        settings.recoveryNotSaved = true
        phase = .saveWords(account)
    }

    func eraseLocal() async throws {
        try await services.eraseLocal()
        await clearOutside()
        settings.forgetAccount()
        close()
        await start()
    }

    func recoveryWordsSaved() async {
        settings.recoveryNotSaved = false
        await refreshPhase()
        await syncNow()
    }

    func signIn() async throws {
        let core = try core
        let request = try await core.beginSignIn()
        let credential = try await services.passkeys.signIn(optionsJSON: request.optionsJson)
        _ = try await core.finishSignIn(ceremony: request.ceremony, credentialJson: credential)
        await refreshPhase()
        await syncNow()
    }

    func unlock(recoveryWords: String) async throws {
        try await core.unlockWithRecovery(words: RecoveryWords.normalise(recoveryWords))
        await refreshPhase()
        await syncNow()
    }

    /// Waits for the other device, then asks the user to compare the words.
    /// `onApproved` runs before the screen changes.
    func finishJoin(onApproved: () -> Void = {}) async throws {
        let core = try core
        try await core.waitForJoin()
        guard let words = await core.joinToConfirm(), !words.isEmpty else {
            throw Problem(title: String(localized: "This device could not join"), message: String(localized: "The words to compare are missing. Please start again."))
        }
        onApproved()
        phase = .comparing(words: words)
    }

    func hasPendingJoin() async -> Bool {
        guard let waiting = try? await opened?.pendingJoin() else { return false }
        return !waiting.isEmpty
    }
    func cancelJoin() { run { try await $0.cancelJoin() } }

    func wordsMatch() async throws {
        try await core.confirmJoin()
        await refreshPhase()
        await syncNow()
    }

    /// The words differ. Everything stays as it was before this device asked to join.
    func wordsDiffer() async throws {
        try await core.cancelJoin()
        await refreshPhase()
    }

    func signOutAndErase() async throws {
        try await core.signOutAndErase()
        await leave()
    }

    /// The account closes for everyone now, and the server erases it later. The records here stay.
    func deleteAccount() async throws {
        _ = try await core.deleteAccount()
        await refreshPhase()
    }

    func cancelDeletion(words: String) async throws {
        try await core.cancelDeletion(words: RecoveryWords.normalise(words))
        await refreshPhase()
        await syncNow()
    }

    func deleteAccountNow(words: String) async throws {
        try await core.deleteAccountNow(words: RecoveryWords.normalise(words))
        await leave()
    }

    // MARK: A stolen device

    func beginReplacement(oldWords: String) async throws {
        let words = try await core.beginKeyReplacement(oldWords: RecoveryWords.normalise(oldWords))
        phase = .replacing(PendingReplacement(newWords: words, sent: false))
    }

    /// After an error the screen offers the same again. When another device was faster, nothing is pending any more.
    func finishReplacement() async throws {
        do {
            let reconnect = try await core.finishKeyReplacement()
            settings.recoveryNotSaved = false
            self.reconnect = reconnect
            phase = .replaced(reconnect)
        } catch {
            if (try? await core.pendingKeyReplacement()) == nil {
                await refreshPhase()
                throw Problem(title: String(localized: "The keys were already replaced"), message: String(localized: "Another device was faster. The new words you just wrote down are not valid: destroy them. Then add this device again."))
            }
            if case .replacing = phase, let pending = try? await core.pendingKeyReplacement() { phase = .replacing(pending) }
            throw error
        }
    }

    func cancelReplacement() async throws {
        try await core.cancelKeyReplacement()
        await refreshPhase()
    }

    /// Leaves the last page of a replacement or a move. What is left to connect stays on the Today screen.
    func finishedReconnecting(all: Bool) async throws {
        if all { try await core.reconnectDone() }
        await refreshPhase()
        await syncNow()
        planOutside()
    }

    // MARK: New recovery words in a new account

    func beginMove() async throws {
        let core = try core
        let request = try await core.beginMove()
        let credential = try await services.passkeys.register(optionsJSON: request.optionsJson)
        let account = try await core.finishMoveSignUp(ceremony: request.ceremony, credentialJson: credential)
        phase = .moving(PendingMove(newWords: account.recoveryWords))
    }

    func runMove(progress: @escaping @Sendable (Int, Int) -> Void) async throws {
        let result = try await core.runMove(progress: progress)
        settings.recoveryNotSaved = false
        reconnect = result.reconnect
        phase = .moved(result)
        // The records keep their IDs but get new versions, so what widgets and reminders carry is outdated.
        planOutside()
    }

    func abandonMove() async throws {
        try await core.abandonMove()
        await refreshPhase()
    }

    func deleteOldAccount() async throws -> Date {
        let date = try await core.deleteOldAccount()
        await refreshPhase()
        return Date(timestamp: date)
    }

    func forgetOldAccount() async throws {
        try await core.forgetOldAccount()
        await refreshPhase()
    }

    func checkWords(_ words: String) async throws -> Bool {
        let isRight = try await core.checkWords(words: RecoveryWords.normalise(words))
        if isRight {
            settings.recoveryNotSaved = false
            await refreshPhase()
        }
        return isRight
    }

    func snoozeWordsCheck() {
        run { try await $0.snoozeWordsCheck(now: Date.now.timestamp) }
        isWordsCheckDue = false
    }

    /// For a user who has only a passkey left. The server asks for a fresh sign-in, so this always makes one.
    func deleteAccountWithPasskey() async throws {
        let core = try core
        let request = try await core.beginSignIn()
        let credential = try await services.passkeys.signIn(optionsJSON: request.optionsJson)
        _ = try await core.finishSignIn(ceremony: request.ceremony, credentialJson: credential)
        do { _ = try await core.deleteAccount() } catch {
            await refreshPhase()
            throw error
        }
        await refreshPhase()
    }

    /// True when the new passkey can also open the record on a new device.
    func addPasskey() async throws -> Bool {
        let core = try core
        let request = try await core.beginAddPasskey()
        let credential = try await services.passkeys.register(optionsJSON: request.optionsJson)
        return try await core.finishAddPasskey(ceremony: request.ceremony, credentialJson: credential)
    }

    private func leave() async {
        await clearOutside()
        settings.forgetAccount()
        await refreshPhase()
    }

    /// Everything that Anamnesis put outside its own database.
    private func clearOutside() async {
        planning?.cancel()
        clearGlances()
        await services.reminders.replaceAll([], open: [])
        do { try await services.calendar.removeAll() } catch {
            problem = Problem(title: String(localized: "The Anamnesis calendar is still there"), message: String(localized: "It could not be removed. Delete the calendar and the list named Anamnesis in the Calendar and Reminders apps yourself."))
            await services.calendar.forget()
        }
        calendarReport = CalendarReport()
    }

    private func clearGlances() {
        try? services.glances.clear()
        services.reloadWidgets()
    }

    func use(server: URL) async {
        settings.server = server
        close()
        await start()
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
        await applyActions()
        await syncNow()
        planOutside()
    }

    // MARK: Widgets and notifications

    /// A tap on a widget or a notification. It is kept in a file first, so nothing is lost when the phone is locked.
    public func handle(_ action: GlanceAction) async {
        do { try services.glances.add(action) } catch { problem = Problem(title: String(localized: "This was not logged"), message: String(localized: "Please log it here.")) }
        await applyActions()
    }

    /// One at a time: two quick taps must not both find the dose open.
    func applyActions() async {
        let before = applying
        let task = Task {
            await before?.value
            await applyWaiting()
        }
        applying = task
        await task.value
    }

    private func applyWaiting() async {
        // Fails while the phone is locked. The taps then wait for the next time.
        guard let waiting = try? services.glances.pending(), !waiting.isEmpty, let core = try? await open(), (try? await core.list(kind: .course)) != nil else { return }
        for action in waiting {
            do {
                let outcome = try await Glances.apply(action, to: core)
                try services.glances.remove(action)
                if outcome == .planChanged {
                    problem = Problem(title: String(localized: "A tap was not logged"), message: String(localized: "The plan had changed since the widget or reminder was shown. Please check it here and log it again if it is still right."))
                    tab = .today
                }
            } catch {
                if Glances.isTemporary(error) { return }
                problem = Problem(error)
                try? services.glances.remove(action)
            }
        }
        await writeGlances()
    }

    private func writeGlances() async {
        guard standing != .accessEnded, let core = opened, let snapshot = try? await Glances.snapshot(core, showsNames: settings.showsWidgetNames) else { return }
        // The user may have signed out while this was collected.
        guard await core.state() != .noAccount, standing != .accessEnded else { return }
        try? services.glances.save(snapshot)
        services.reloadWidgets()
    }

    /// From a tap beside the buttons of a widget. The link names only a tab.
    public func open(_ link: URL) {
        guard link.scheme == "anamnesis" else { return }
        switch link.host() {
        case "today": tab = .today
        case "symptoms": tab = .symptoms
        case "care": tab = .care
        default: break
        }
    }

    // MARK: Calendar

    func calendarAccess(_ kind: CalendarKind) async -> CalendarAccess { await services.calendar.access(kind) }
    func requestCalendar(_ kind: CalendarKind) async -> Bool { await services.calendar.request(kind) }
    func calendarPlace(_ kind: CalendarKind) async -> CalendarPlace { await services.calendar.place(kind) }

    func updateCalendar() async throws {
        guard hasRecordsOpen, settings.calendar.any else { return }
        let plan = try await Self.calendarPlan(core, choices: settings.calendar)
        // Turned off in the meantime.
        guard hasRecordsOpen, settings.calendar.any else { return }
        calendarReport = try await services.calendar.run(plan, choices: settings.calendar)
    }

    func turnOffCalendar(_ kinds: Set<CalendarKind>) async throws {
        if kinds.contains(.event) { settings.calendar.events = false; settings.calendar.doses = false; settings.calendar.checkIns = false }
        if kinds.contains(.reminder) { settings.calendar.reminders = false }
        if !settings.calendar.any { settings.calendar.allowsCopies = false; settings.calendar.details = false }
        do { try await services.calendar.removeAll(kinds) } catch {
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
        if choices.events, choices.doses || choices.checkIns {
            for offset in 0..<ReminderPlan.daysAhead {
                let day = Day.string(Day.adding(offset, to: now, zone: zone), zone: zone)
                if choices.doses { input.doses += try await core.dosesForDay(day: day, timeZone: zone.identifier, now: now.timestamp) }
                if choices.checkIns { input.checkIns += try await core.checkInsForDay(day: day, timeZone: zone.identifier, now: now.timestamp) }
            }
        }
        return CalendarPlan.make(input, choices: choices, now: now, zone: zone)
    }

    // MARK: Reminders

    func allowReminders() async -> Bool { await services.reminders.requestPermission() }
    func remindersAllowed() async -> Bool { await services.reminders.isAllowed() }

    /// Also on the last page of a move or a key replacement, which a user may leave open.
    private var hasRecordsOpen: Bool {
        switch phase {
        case .ready, .moved: true
        // A new device can do this too, before it has any record.
        case .replaced: standing != .accessEnded
        default: false
        }
    }

    /// Brings reminders, widgets and the calendar up to date with the record.
    func planOutside() {
        planning?.cancel()
        guard hasRecordsOpen, let core = opened else { return }
        let choices = settings.reminders
        let scheduler = services.reminders
        planning = Task {
            // Several changes often arrive together.
            try? await Task.sleep(for: .milliseconds(400))
            guard !Task.isCancelled else { return }
            await writeGlances()
            guard !Task.isCancelled else { return }
            if !choices.any { await scheduler.replaceAll([], open: []) } else if let plan = try? await Self.plan(core, choices: choices), !Task.isCancelled {
                await scheduler.replaceAll(plan.reminders, open: plan.open)
            }
            guard !Task.isCancelled else { return }
            try? await updateCalendar()
        }
    }

    nonisolated static func plan(_ core: any HealthCore, choices: ReminderChoices, now: Date = .now, zone: TimeZone = .current) async throws -> (reminders: [Reminder], open: Set<DoseKey>) {
        var input = ReminderPlan.Input(), open: Set<DoseKey> = []
        if choices.doses {
            // A reminder from late yesterday can still be waiting.
            let yesterday = Day.string(Day.adding(-1, to: now, zone: zone), zone: zone)
            var recent = try await core.dosesForDay(day: yesterday, timeZone: zone.identifier, now: now.timestamp)
            for offset in 0..<ReminderPlan.daysAhead {
                let day = Day.string(Day.adding(offset, to: now, zone: zone), zone: zone)
                input.doses += try await core.dosesForDay(day: day, timeZone: zone.identifier, now: now.timestamp)
            }
            recent += input.doses
            input.versions = try await Glances.regimenVersions(core, recent)
            open = Set(recent.filter { $0.intake == nil }.compactMap { dose in
                input.versions[dose.regimen].map { DoseKey(course: dose.course, regimen: dose.regimen, version: $0, planned: dose.plannedFor) }
            })
        }
        if choices.checkIns {
            for offset in 0..<ReminderPlan.daysAhead {
                let day = Day.string(Day.adding(offset, to: now, zone: zone), zone: zone)
                input.checkIns += try await core.checkInsForDay(day: day, timeZone: zone.identifier, now: now.timestamp)
            }
        }
        if choices.appointments { input.appointments = try await core.list(kind: .appointment) }
        return (ReminderPlan.make(input, choices: choices, now: now, zone: zone), open)
    }
}
