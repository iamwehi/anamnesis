import AnamnesisCore
import AnamnesisDemo
import AnamnesisGlance
import AppKit
import Foundation
import SwiftUI
import Testing
@testable import AnamnesisKit

private final class MemoryStore: SecureStore, @unchecked Sendable {
    private let lock = NSLock()
    private var values: [String: Data] = [:]
    func get(name: String) -> Data? { lock.withLock { values[name] } }
    func set(name: String, value: Data) { lock.withLock { values[name] = value } }
    func remove(name: String) { lock.withLock { values[name] = nil } }
}

/// A device whose keychain does not answer, for example because it is locked.
private final class BrokenStore: SecureStore {
    func get(name: String) throws -> Data? { throw SecureStoreError.Failed }
    func set(name: String, value: Data) throws { throw SecureStoreError.Failed }
    func remove(name: String) throws { throw SecureStoreError.Failed }
}

actor RecordingReminders: ReminderScheduling {
    var last: [Reminder]?
    var open: Set<DoseKey> = []
    func requestPermission() async -> Bool { true }
    func isAllowed() async -> Bool { true }
    func replaceAll(_ reminders: [Reminder], open: Set<DoseKey>) async { last = reminders; self.open = open }
}

@MainActor func makeModel(_ core: DemoCore, reminders: any ReminderScheduling = DemoReminders(), glances: GlanceStore? = nil, calendar: DemoCalendar = DemoCalendar(), links: URL? = nil) -> AppModel {
    let folder = FileManager.default.temporaryDirectory.appending(path: "tests-" + UUID().uuidString, directoryHint: .isDirectory)
    let defaults = UserDefaults(suiteName: "tests-" + UUID().uuidString)!
    return AppModel(settings: AppSettings(defaults: defaults, defaultServer: URL(string: "https://demo.invalid")!), services: AppServices(
        makeCore: { _ in core }, passkeys: DemoPasskeys(), reminders: reminders, glances: glances ?? GlanceStore(folder: folder.appending(path: "glance", directoryHint: .isDirectory)),
        calendar: CalendarSync(store: calendar, file: links ?? folder.appending(path: "links.json"))))
}

/// The real Rust core through the real bindings, without a server.
struct LiveCoreTests {
    @Test func opensWithoutAnAccountAndRefusesRecords() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "anamnesis-" + UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let core = try await LiveCore.open(directory: folder, server: URL(string: "https://demo.invalid")!, deviceName: "Test", store: MemoryStore())
        #expect(await core.state() == .noAccount)
        #expect(await core.fingerprint() == nil)
        await #expect(throws: AppError.self) { _ = try await core.list(kind: .allergy) }
    }

    @Test func aLockedKeychainIsNotTakenForLostData() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "anamnesis-" + UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let server = URL(string: "https://demo.invalid")!
        // Stands in for a database that was restored from a backup without its key.
        try Data(repeating: 7, count: 8192).write(to: folder.appending(path: "anamnesis.db"))
        await #expect { _ = try await LiveCore.open(directory: folder, server: server, deviceName: "Test", store: BrokenStore()) } throws: {
            if case AppError.StorageUnavailable = $0 { true } else { false }
        }
        await #expect { _ = try await LiveCore.open(directory: folder, server: server, deviceName: "Test", store: MemoryStore()) } throws: {
            if case AppError.LocalDataLost = $0 { true } else { false }
        }
        try await LiveCore.erase(directory: folder, store: MemoryStore())
        let core = try await LiveCore.open(directory: folder, server: server, deviceName: "Test", store: MemoryStore())
        #expect(await core.state() == .noAccount)
    }
}

@MainActor struct AppModelTests {
    @Test func signUpShowsTheWordsUntilTheyAreChecked() async throws {
        let model = makeModel(DemoCore(session: .noAccount, content: .empty))
        await model.start()
        #expect(model.phase == .signedOut)
        try await model.signUp()
        guard case .saveWords = model.phase else { Issue.record("no words shown"); return }
        #expect(model.settings.recoveryNotSaved)
        await model.recoveryWordsSaved()
        #expect(model.phase == .ready)
        #expect(!model.settings.recoveryNotSaved)
    }

    @Test func joiningNeedsTheWordsToBeCompared() async throws {
        let core = DemoCore(session: .noAccount, content: .empty)
        let model = makeModel(core)
        await model.start()
        _ = try await core.beginJoin()
        try await model.finishJoin()
        #expect(model.phase == .comparing(words: DemoCore.fingerprintWords))
        // Closing the app must not skip the comparison.
        await model.start()
        #expect(model.phase == .comparing(words: DemoCore.fingerprintWords))
        try await model.wordsMatch()
        #expect(model.phase == .ready)
    }

    @Test func aMismatchLeavesThisDeviceOut() async throws {
        let core = DemoCore(session: .noAccount, content: .empty)
        let model = makeModel(core)
        await model.start()
        _ = try await core.beginJoin()
        try await model.finishJoin()
        try await model.wordsDiffer()
        #expect(model.phase == .signedOut)
        #expect(await core.joinToConfirm() == nil)
    }

    @Test func wrongRecoveryWordsKeepItLocked() async {
        let model = makeModel(DemoCore(session: .signedInLocked))
        await model.start()
        #expect(model.phase == .locked)
        await #expect(throws: AppError.self) { try await model.unlock(recoveryWords: "not the words") }
        #expect(model.phase == .locked)
    }

    @Test func leavingClearsReminders() async throws {
        let reminders = RecordingReminders()
        let model = makeModel(DemoCore(), reminders: reminders)
        await model.start()
        model.settings.reminders.doses = true
        try await model.signOutAndErase()
        #expect(await reminders.last == [])
        #expect(!model.settings.reminders.any)
    }

    @Test func aCancelledJoinLeavesNothing() async throws {
        let core = DemoCore(session: .noAccount, content: .empty)
        let model = makeModel(core)
        await model.start()
        _ = try await core.beginJoin()
        #expect(await model.hasPendingJoin())
        await core.cancelJoin()
        #expect(await !model.hasPendingJoin())
        await #expect(throws: AppError.self) { try await model.finishJoin() }
        #expect(model.phase == .signedOut)
    }

    @Test(arguments: [(AppError.StorageUnavailable(message: "x"), false), (.LocalDataLost(message: "x"), true), (.Other(message: "x"), false)])
    func erasingIsOfferedOnlyWhenTheDataIsLost(_ error: AppError, _ canErase: Bool) async {
        let settings = AppSettings(defaults: UserDefaults(suiteName: "tests-" + UUID().uuidString)!, defaultServer: URL(string: "https://demo.invalid")!)
        var services = AppServices.demo()
        services.makeCore = { _ in throw error }
        let model = AppModel(settings: settings, services: services)
        await model.start()
        guard case .failed(_, let offered) = model.phase else { Issue.record("it must not open"); return }
        #expect(offered == canErase)
    }

    @Test func aPasskeyAloneCanDeleteTheAccount() async throws {
        let model = makeModel(DemoCore(session: .signedInLocked))
        await model.start()
        try await model.deleteAccountWithPasskey()
        guard case .stopped(.closing(let date?)) = model.phase else { Issue.record("the date must be shown"); return }
        #expect(date > .now)
    }

    @Test func offlineStillOpens() async {
        let model = makeModel(DemoCore(failures: .init(isOffline: true)))
        await model.start()
        #expect(model.phase == .ready)
        #expect(model.problem == nil)
    }
}

@MainActor struct AppLockTests {
    @Test func locksAfterTheGraceTimeAndAsksOnce() async {
        var asked = 0
        let lock = AppLock(isOn: { true }, authenticate: { asked += 1; return false })
        #expect(lock.isLocked)
        await lock.askOnArrival()
        await lock.askOnArrival()
        #expect(asked == 1)
        #expect(lock.isLocked)
    }

    @Test func aShortAbsenceStaysOpen() async {
        let lock = AppLock(isOn: { true }, authenticate: { true })
        await lock.unlock()
        let start = Date.now
        lock.wentToBackground(at: start)
        lock.returned(at: start.addingTimeInterval(5))
        #expect(!lock.isLocked)
        lock.wentToBackground(at: start)
        lock.returned(at: start.addingTimeInterval(31))
        #expect(lock.isLocked)
        await lock.unlock()
        // A clock turned back must not keep it open.
        lock.wentToBackground(at: start)
        lock.returned(at: start.addingTimeInterval(-60))
        #expect(lock.isLocked)
    }
}

struct FlowTests {
    @Test func aNewMedicineAppearsTodayAndCanBeLogged() async throws {
        let core = DemoCore(content: .empty)
        let product = Product(brand: Term("Brand"), ingredients: [Ingredient(name: Term("Medicine F"), strength: nil)], form: .tablet, country: nil, category: .unknown)
        let regimen = Regimen(course: "", change: .start, effectiveFrom: .day(Day.adding(-1, to: .now)), product: nil, dose: nil, route: nil, schedule: Schedule(kind: .daily(times: ["00:00"], meals: []), end: nil), instructions: nil, reason: nil, becauseOf: [], decidedBy: .unknown, decidedIn: nil)
        _ = try await core.createAll(drafts: Writing.newMedicine(product: product, course: Course(ingredients: [], reasons: [], startedBy: nil, goal: nil), regimen: regimen, collection: .sensitive))
        let dose = try #require(try await TodayData.load(core).doses.first)
        #expect(dose.name == "Medicine F" && dose.state == .notLogged && dose.dose == nil)
        try await core.log(dose, status: .taken, amount: nil, at: .now)
        #expect(try await TodayData.load(core).doses.first?.state == .taken)
        #expect(try await core.list(kind: .intake).first?.envelope.collection == .sensitive)
    }

    @Test func linkedProposalsAreAcceptedTogether() async throws {
        let core = DemoCore()
        let ids = try await core.proposals().map(\.proposed.envelope.id)
        var needs: [String: [String]] = [:]
        for id in ids { needs[id] = await core.missingReferences(id: id) }
        let plan = ProposalPlan(ids: ids, needs: needs)
        #expect(plan.groups.count == 1)
        let order = try #require(plan.order(Set(ids)))
        let proposals = Dictionary(uniqueKeysWithValues: try await core.proposals().map { ($0.proposed.envelope.id, $0.proposed) })
        var reviewed = order.map { Reviewed(id: $0, versionId: proposals[$0]!.envelope.versionId, edited: nil) }
        guard case .regimen(var regimen) = proposals[order.last!]?.body else { Issue.record("the instructions come last"); return }
        regimen.dose = Quantity(value: "2.5", unit: "mg", comparator: nil)
        reviewed[order.count - 1].edited = .regimen(value: regimen)

        // One of them changed since: nothing at all is added.
        let before = try await core.list(kind: .product).count
        await core.reviseProposal(id: order.last!)
        await #expect(throws: AppError.self) { try await core.acceptAll(reviewed: reviewed) }
        #expect(try await core.list(kind: .product).count == before)
        #expect(try await core.proposals().count == ids.count)

        reviewed[order.count - 1].versionId = try #require(try await core.proposals().last?.proposed.envelope.versionId)
        let saved = try await core.acceptAll(reviewed: reviewed)
        #expect(saved.last?.body == .regimen(value: regimen))
        #expect(try await core.proposals().isEmpty)
    }

    @Test func undoNeedsTheVersionOnScreen() async throws {
        let core = DemoCore()
        let intake = try #require(try await core.list(kind: .intake).first)
        await #expect(throws: AppError.self) { try await core.markError(id: intake.envelope.id, versionId: "older") }
        try await core.markError(id: intake.envelope.id, versionId: intake.envelope.versionId)
        #expect(try await core.list(kind: .intake).contains { $0.envelope.id == intake.envelope.id } == false)
    }

    @Test func vagueAppointmentsStayUpcomingForTheirWholePeriod() {
        func appointment(_ start: String, _ precision: Precision) -> Record {
            DemoContent.record(.appointment(value: Appointment(provider: nil, kind: .test, plannedFor: FuzzyDate(start: start, end: nil, precision: precision, timeZone: nil), status: .toBook, reasons: [], preparation: [], questions: [], visit: nil, replaces: nil)), at: .now)
        }
        let now = Day.date("2026-03-31")!.addingTimeInterval(3600)
        #expect(TodayData.isUpcoming(appointment("2026-03", .month), now: now))
        #expect(!TodayData.isUpcoming(appointment("2026-02", .month), now: now))
        #expect(TodayData.isUpcoming(appointment("2026-03-31", .day), now: now))
        #expect(!TodayData.isUpcoming(appointment("2026-03-30", .day), now: now))
    }
}

/// Lays out and draws every screen with demo data. Catches crashes and missing environment values, not looks.
@MainActor struct ScreenTests {
    @Test(arguments: ScreenCatalog.allCases) func draws(_ screen: ScreenCatalog) async throws {
        let model = makeModel(DemoCore())
        await model.start()
        let host = NSHostingView(rootView: screen.view(model: model).frame(width: 420, height: 860))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 420, height: 860), styleMask: .borderless, backing: .buffered, defer: true)
        window.contentView = host
        host.layoutSubtreeIfNeeded()
        try await Task.sleep(for: .milliseconds(120))
        host.layoutSubtreeIfNeeded()
        let image = try #require(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.cacheDisplay(in: host.bounds, to: image)
        #expect(image.pixelsWide > 0)
    }
}
