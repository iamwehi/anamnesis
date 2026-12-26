import AnamnesisCore
import AnamnesisDemo
import Foundation
import SwiftUI
import Testing
@testable import AnamnesisKit

private let berlin = TimeZone(identifier: "Europe/Berlin")!
/// Noon in Berlin, in winter.
private let noon = ISO8601DateFormatter().date(from: "2026-03-10T11:00:00Z")!
private func ago(_ days: Int) -> String { Day.adding(-days, to: "2026-03-10") }
private func at(_ text: String, _ zone: TimeZone = berlin) -> Date { Day.parse(text, zone: zone)! }

@MainActor struct HealthImportTests {
    final class Clock { var now = noon; var zone = berlin }
    let clock = Clock()
    let store = DemoHealthStore(wasAsked: true)
    let core = DemoCore(content: .empty, now: { noon })
    let file = FileManager.default.temporaryDirectory.appending(path: "tests-" + UUID().uuidString + "/import.json")
    let health: HealthImport

    init() { health = HealthImport(store: store, file: file, now: { [clock] in clock.now }, zone: { [clock] in clock.zone }) }
    /// The app after a restart: it knows only what was stored.
    private func again() -> HealthImport { HealthImport(store: store, file: file, now: { [clock] in clock.now }, zone: { [clock] in clock.zone }) }
    private func values(_ daily: Daily) async throws -> [String: Double] { try await Daily.load(core)[daily, default: [:]].mapValues(\.number) }
    private func later(_ hours: Double) { clock.now += hours * 3600 }

    @Test func theFirstImportSavesFinishedDaysOfTheLastThirty() async throws {
        await store.change { $0.dailySteps = [ago(0): 10, ago(1): 5000, ago(29): 7000, ago(30): 9000, ago(2): 0] }
        await health.start(core)
        #expect(try await values(.steps) == [ago(1): 5000, ago(29): 7000])
        #expect(await store.asked == [ago(29)])
        #expect(health.status == .init(lastDone: noon, newest: ago(1), obstacle: nil))
        #expect(try await core.importer()?.isThisDevice == true)
    }

    @Test func laterImportsRunOnceAnHourAndReadAWeekBack() async throws {
        await store.change { $0.dailySteps = [ago(1): 5000] }
        await health.start(core)
        await store.change { $0.dailySteps[ago(6)] = 6000 }
        await again().update(core)
        #expect(try await values(.steps).count == 1)
        later(1)
        await again().update(core)
        #expect(await store.asked.last == ago(8))
        #expect(try await values(.steps) == [ago(1): 5000, ago(6): 6000])
    }

    @Test func timeAsleepCountsOnceFromOneApp() async throws {
        let night = ago(1), before = ago(2)
        await store.change { $0.stretches = [
            // The watch and the phone noticed the same hours. Awake from 3:00 to 3:30.
            SleepStretch(app: "Apple Health", start: at(before + "T23:00"), end: at(night + "T03:00")),
            SleepStretch(app: "Apple Health", start: at(before + "T23:30"), end: at(night + "T02:00")),
            SleepStretch(app: "Apple Health", start: at(night + "T03:30"), end: at(night + "T07:00")),
            // A nap at 17:30 is cut at 18:00.
            SleepStretch(app: "Apple Health", start: at(night + "T17:30"), end: at(night + "T18:30")),
            SleepStretch(app: "Apple Health", start: at(ago(3) + "T01:00"), end: at(ago(3) + "T02:00")),
            SleepStretch(app: "ring.example", start: at(before + "T20:00"), end: at(night + "T09:00")),
        ] }
        await health.start(core)
        #expect(try await values(.sleep) == [night: 480, ago(3): 60])
        clock.now = at(ago(0) + "T18:00")
        await again().update(core)
        #expect(try await values(.sleep)[ago(0)] == 30)
    }

    @Test func aNightWithAClockChangeHasItsRealLength() {
        // Clocks go from 2:00 to 3:00 on this night.
        let nights = HealthImport.nights([SleepStretch(app: "a", start: at("2026-03-28T23:00"), end: at("2026-03-29T07:00"))], from: "2026-03-28", to: "2026-03-30", zone: berlin)
        #expect(nights == ["2026-03-29": 420])
    }

    @Test func thePulseStaysWithOneApp() async throws {
        await store.change { $0.pulse = [HealthReading(app: "watch", date: at(ago(1) + "T06:00"), value: 60), HealthReading(app: "watch", date: at(ago(1) + "T20:00"), value: 65), HealthReading(app: "watch", date: at(ago(2) + "T06:00"), value: 58), HealthReading(app: "ring", date: at(ago(1) + "T06:00"), value: 40)] }
        await health.start(core)
        #expect(try await values(.restingHeartRate) == [ago(1): 63, ago(2): 58])
        await store.change { for day in 3...9 { $0.pulse.append(HealthReading(app: "ring", date: at(ago(day) + "T06:00"), value: 41)) } }
        later(1)
        await again().update(core)
        #expect(try await values(.restingHeartRate).count == 2)
        await store.change { $0.pulse.removeAll { $0.app == "watch" } }
        later(1)
        await again().update(core)
        #expect(try await values(.restingHeartRate)[ago(3)] == 41)
    }

    @Test func theFirstWeightOfTheDayCountsAtTheClockWhereItWasMeasured() async throws {
        let tokyo = TimeZone(identifier: "Asia/Tokyo")!
        await store.change { $0.weights = [
            HealthReading(app: "scale", date: at(ago(2) + "T20:00"), value: 90),
            HealthReading(app: "scale", date: at(ago(2) + "T07:30"), value: 72.5747792),
            HealthReading(app: "scale", date: at(ago(3) + "T00:30", tokyo), zone: tokyo, value: 70),
            HealthReading(app: "scale", date: at(ago(4) + "T08:00"), zone: TimeZone(secondsFromGMT: 5400), value: 71),
            HealthReading(app: "scale", date: at(ago(0) + "T08:00"), value: 73),
        ] }
        await health.start(core)
        let found = try await core.list(kind: .measurement).filter(\.isImportedWeight).compactMap { record in if case .measurement(let r) = record.body { "\(r.value.value) \(r.happenedAt.start!) \(r.happenedAt.timeZone!)" } else { nil } }
        #expect(Set(found) == ["72.57 \(ago(2))T07:30 Europe/Berlin", "70 \(ago(3))T00:30 Asia/Tokyo", "71 \(ago(4))T08:00 Europe/Berlin"])
    }

    @Test func nothingYetIsSaidAndPushesNoOtherPhoneAside() async throws {
        await core.set(importsHere: false)
        await health.start(core)
        #expect(health.status.obstacle == .nothingYet)
        #expect(try await core.importer()?.isThisDevice == false)
        await store.change { $0.dailySteps = [ago(1): 4000] }
        let next = again()
        await next.update(core)
        #expect(next.status.obstacle == nil)
        #expect(try await core.importer()?.isThisDevice == true)
    }

    @Test func anotherPhoneOrANewSignInStopsIt() async throws {
        await store.change { $0.dailySteps = [ago(1): 4000] }
        await health.start(core)
        let done = await core.imports
        for (importer, obstacle) in [(false, HealthImport.Obstacle.otherPhone), (nil, .askAgain)] as [(Bool?, HealthImport.Obstacle)] {
            await core.set(importsHere: importer)
            later(1)
            await health.update(core)
            #expect(health.status.obstacle == obstacle)
            // Also right after a restart, not only once an hour.
            let next = again()
            await next.update(core)
            #expect(next.status.obstacle == obstacle)
        }
        #expect(await core.imports == done)
        await health.start(core)
        #expect(health.status.obstacle == nil)
        #expect(try await core.importer()?.isThisDevice == true)
    }

    @Test func aLockedPhoneChangesNothingAndTheNextOpeningGoesOn() async throws {
        await store.change { $0.dailySteps = [ago(1): 4000]; $0.fails = true }
        await health.start(core)
        #expect(health.status.lastDone == nil)
        #expect(try await values(.steps).isEmpty)
        await store.change { $0.fails = false }
        await again().update(core)
        #expect(try await values(.steps) == [ago(1): 4000])
    }

    @Test func stoppedItForgetsButTheValuesStay() async throws {
        await store.change { $0.dailySteps = [ago(1): 4000] }
        await health.start(core)
        await health.stop()
        #expect(!FileManager.default.fileExists(atPath: file.path))
        #expect(health.status == .init())
        #expect(try await values(.steps).count == 1)
    }

    @Test func noNameOfADeviceIsKept() {
        #expect(HealthKitStore.appName("com.apple.health.1A2B-3C") == "Apple Health")
        #expect(HealthKitStore.appName("com.apple.Health") == "Apple Health")
        #expect(HealthKitStore.appName("com.example.scale") == "com.example.scale")
    }

    @Test func aGapEndsTheLineAndIsNotCounted() {
        let series = DailySeries.make(.weight, [ago(1): .init(number: 70, record: "a"), ago(2): .init(number: 71, record: "b"), ago(4): .init(number: 72, record: "c"), ago(40): .init(number: 80, record: "d")], from: ago(29), days: 30)
        #expect(series.points.map(\.day) == [ago(4), ago(2), ago(1)])
        #expect(series.points.map(\.run) == [0, 1, 1])
        #expect(series.summary == "Latest 70\u{00A0}kg · 3 of 30 days")
        #expect(Daily.sleep.text(431) == "7 h 11 min")
    }
}

@MainActor struct HealthModelTests {
    private func open(_ store: DemoHealthStore, _ core: DemoCore = DemoCore()) async -> AppModel {
        let model = makeModel(core, health: store)
        await model.start()
        await model.becameActive()
        return model
    }

    @Test func nothingIsReadBeforeTheUserTurnsItOn() async throws {
        let store = DemoHealthStore.filled(), core = DemoCore(), model = await open(store, core)
        #expect(await store.asked.isEmpty)
        try await model.turnOnHealth()
        #expect(await store.wasAsked)
        #expect(model.settings.health)
        #expect(Set(try await Daily.load(core).keys) == Set(Daily.allCases))
        await model.turnOffHealth()
        let reads = await store.asked.count
        await model.becameActive()
        #expect(await store.asked.count == reads)
    }

    @Test func aStartInTheBackgroundImportsNothing() async throws {
        let store = DemoHealthStore.filled(wasAsked: true), model = makeModel(DemoCore(), health: store)
        model.settings.health = true
        await model.refreshInBackground(isUnlocked: true)
        #expect(await store.asked.isEmpty)
    }

    @Test func signingOutTurnsItOff() async throws {
        let model = await open(.filled())
        try await model.turnOnHealth()
        try await model.signOut(loseUnsent: true)
        #expect(!model.settings.health)
        #expect(model.health.status == .init())
    }

    @Test func importedWeightsDoNotBuryTheResults() async throws {
        let core = DemoCore(), model = await open(.filled(), core)
        let before = try await RecordGroup.results.records(core, .measurement).count
        try await model.turnOnHealth()
        #expect(try await core.list(kind: .measurement).count > before)
        #expect(try await RecordGroup.results.records(core, .measurement).count == before)
    }

    /// Set HEALTH_PICTURES to a folder to look at them.
    @Test(arguments: [DynamicTypeSize.large, .accessibility3]) func drawsWithValues(_ size: DynamicTypeSize) async throws {
        let model = await open(.filled())
        try await model.turnOnHealth()
        let values = try await Daily.load(model.core), from = Day.adding(-29, to: Day.string(.now))
        for daily in Daily.allCases {
            let series = DailySeries.make(daily, values[daily] ?? [:], from: from, days: 30)
            let view = VStack(alignment: .leading) { Text(series.summary ?? ""); DailyChart(series: series, from: Day.date(from)!, to: Day.adding(30, to: Day.date(from)!), picked: .constant(nil)) }
                .padding().frame(width: 390).background(.white).environment(\.dynamicTypeSize, size).environment(\.colorScheme, .light)
            let image = try #require(ImageRenderer(content: view).cgImage)
            #expect(image.height > 160)
            if let folder = ProcessInfo.processInfo.environment["HEALTH_PICTURES"] {
                try #require(NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])).write(to: URL(filePath: folder).appending(path: "\(daily)-\(size).png"))
            }
        }
    }
}
