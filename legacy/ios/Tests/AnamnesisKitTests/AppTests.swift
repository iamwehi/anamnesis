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

@MainActor func makeModel(_ core: DemoCore, glances: GlanceStore? = nil, calendar: DemoCalendar = DemoCalendar(), links: URL? = nil, passkeys: any PasskeyPerforming = DemoPasskeys(), health: any HealthStoring = DemoHealthStore()) -> AppModel {
    let folder = FileManager.default.temporaryDirectory.appending(path: "tests-" + UUID().uuidString, directoryHint: .isDirectory)
    let defaults = UserDefaults(suiteName: "tests-" + UUID().uuidString)!
    return AppModel(settings: AppSettings(defaults: defaults, server: URL(string: "https://demo.invalid")!), services: AppServices(
        makeCore: { _ in core }, passkeys: passkeys, glances: glances ?? GlanceStore(folder: folder.appending(path: "glance", directoryHint: .isDirectory)),
        calendar: CalendarSync(store: calendar, file: links ?? folder.appending(path: "links.json")), health: HealthImport(store: health, file: folder.appending(path: "import.json"))))
}

/// The real Rust core through the real bindings, without a server.
struct LiveCoreTests {
    @Test func opensWithoutAnAccountAndRefusesRecords() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "anamnesis-" + UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let core = try await LiveCore.open(directory: folder, server: URL(string: "https://demo.invalid")!, store: MemoryStore())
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
        await #expect { _ = try await LiveCore.open(directory: folder, server: server, store: BrokenStore()) } throws: {
            if case AppError.StorageUnavailable = $0 { true } else { false }
        }
        await #expect { _ = try await LiveCore.open(directory: folder, server: server, store: MemoryStore()) } throws: {
            if case AppError.LocalDataLost = $0 { true } else { false }
        }
        try await LiveCore.erase(directory: folder, store: MemoryStore())
        let core = try await LiveCore.open(directory: folder, server: server, store: MemoryStore())
        #expect(await core.state() == .noAccount)
    }
}

@MainActor struct AppModelTests {
    @Test(arguments: [(AppError.StorageUnavailable(message: "x"), false), (.LocalDataLost(message: "x"), true), (.Other(message: "x"), false)])
    func erasingIsOfferedOnlyWhenTheDataIsLost(_ error: AppError, _ canErase: Bool) async {
        let settings = AppSettings(defaults: UserDefaults(suiteName: "tests-" + UUID().uuidString)!, server: URL(string: "https://demo.invalid")!)
        var services = AppServices.demo()
        services.makeCore = { _ in throw error }
        let model = AppModel(settings: settings, services: services)
        await model.start()
        guard case .failed(_, let offered) = model.phase else { Issue.record("it must not open"); return }
        #expect(offered == canErase)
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
    @Test func undoNeedsTheVersionOnScreen() async throws {
        let core = DemoCore()
        let intake = try #require(try await core.list(kind: .intake).first)
        await #expect(throws: AppError.self) { try await core.markError(id: intake.envelope.id, versionId: "older") }
        try await core.markError(id: intake.envelope.id, versionId: intake.envelope.versionId)
        #expect(try await core.list(kind: .intake).contains { $0.envelope.id == intake.envelope.id } == false)
    }

    private func appointment(_ start: String?, _ precision: Precision = .day, _ status: AppointmentStatus = .booked) -> Record {
        DemoContent.record(.appointment(value: Appointment(provider: nil, kind: .test, plannedFor: start.map { FuzzyDate(start: $0, end: nil, precision: precision, timeZone: nil) }, status: status, reasons: [], preparation: [], questions: [], visit: nil, replaces: nil)), id: start ?? "none", at: .now)
    }
    private func advice(_ kind: RecommendationKind, due: String?) -> Record {
        DemoContent.record(.recommendation(value: Recommendation(givenBy: nil, givenIn: nil, kind: kind, text: Term("x"), reasons: [], due: due.map { FuzzyDate(start: $0, end: nil, precision: .day, timeZone: nil) }, repeats: nil, status: .open, statusReason: nil, actedOnBy: [], conflictsWith: [])), id: due ?? "none", at: .now)
    }

    @Test func aVagueAppointmentIsOverOnlyAfterItsWholePeriod() {
        let now = Day.date("2026-03-31")!.addingTimeInterval(3600)
        #expect(!HomeData.isOver(appointment("2026-03", .month), now: now))
        #expect(HomeData.isOver(appointment("2026-02", .month), now: now))
        #expect(!HomeData.isOver(appointment("2026-03-31"), now: now))
        #expect(HomeData.isOver(appointment("2026-03-30"), now: now))
    }

    @Test func comingUpHasTheNextAppointmentFirstAndAtMostThree() {
        let now = Day.date("2026-03-31")!
        let coming = HomeData.coming(
            appointments: [appointment("2026-06-01"), appointment("2026-05-01"), appointment("2026-01-01"), appointment(nil, .day, .toBook)],
            advice: [advice(.test, due: "2026-04-01"), advice(.returnIf, due: "2026-04-02"), advice(.lifestyle, due: "2026-04-03")], now: now)
        #expect(coming.map(\.id) == ["2026-05-01", "2026-04-01", "2026-04-03"])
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
