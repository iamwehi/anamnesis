import Foundation
import HealthKit

/// One reading, and the app it comes from. `zone` is where it was measured, when the app that wrote it said so.
public struct HealthReading: Equatable, Sendable {
    public var app: String
    public var date: Date
    public var zone: TimeZone?
    public var value: Double
    public init(app: String, date: Date, zone: TimeZone? = nil, value: Double) {
        self.app = app
        self.date = date
        self.zone = zone
        self.value = value
    }
}

/// Some time asleep. Lying awake is left out.
public struct SleepStretch: Equatable, Sendable {
    public var app: String
    public var start: Date
    public var end: Date
    public init(app: String, start: Date, end: Date) {
        self.app = app
        self.start = start
        self.end = end
    }
}

/// The phone's own store of health data, as far as this app reads it. Invented values in the demo and in tests.
public protocol HealthStoring: Sendable {
    var isAvailable: Bool { get }
    /// True while the user has not been asked. What they answered is never known: without permission everything is just empty.
    func needsAsking() async throws -> Bool
    func ask() async throws
    /// For each day that has some, both ends included. The store counts steps once that two devices noticed.
    func steps(from: String, to: String, zone: TimeZone) async throws -> [String: Double]
    /// All that touch this time, from every app.
    func sleep(from: Date, to: Date) async throws -> [SleepStretch]
    /// Beats per minute, from every app.
    func restingPulse(from: Date, to: Date) async throws -> [HealthReading]
    /// Kilograms, from every app.
    func weight(from: Date, to: Date) async throws -> [HealthReading]
}

/// The only code that talks to HealthKit. It writes nothing there, and logs nothing that it reads.
public final class HealthKitStore: HealthStoring {
    private let store = HKHealthStore()
    private static let steps = HKQuantityType(.stepCount), sleep = HKCategoryType(.sleepAnalysis), pulse = HKQuantityType(.restingHeartRate), weight = HKQuantityType(.bodyMass)
    private static let types: Set<HKObjectType> = [steps, sleep, pulse, weight]

    public init() {}

    public var isAvailable: Bool { HKHealthStore.isHealthDataAvailable() }
    public func needsAsking() async throws -> Bool { try await store.statusForAuthorizationRequest(toShare: [], read: Self.types) == .shouldRequest }
    public func ask() async throws { try await store.requestAuthorization(toShare: [], read: Self.types) }

    public func steps(from: String, to: String, zone: TimeZone) async throws -> [String: Double] {
        guard let start = Day.date(from, zone: zone), let last = Day.date(to, zone: zone) else { return [:] }
        let query = HKStatisticsCollectionQueryDescriptor(
            predicate: .quantitySample(type: Self.steps, predicate: HKQuery.predicateForSamples(withStart: start, end: Day.adding(1, to: last, zone: zone))),
            options: .cumulativeSum, anchorDate: start, intervalComponents: DateComponents(calendar: Day.calendar(zone), day: 1))
        var days: [String: Double] = [:]
        for day in try await query.result(for: store).statistics() {
            let name = Day.string(day.startDate, zone: zone)
            // A walk over midnight reaches into the days beside these.
            if (from...to).contains(name), let sum = day.sumQuantity() { days[name] = sum.doubleValue(for: .count()) }
        }
        return days
    }

    public func sleep(from: Date, to: Date) async throws -> [SleepStretch] {
        let query = HKSampleQueryDescriptor(predicates: [.categorySample(type: Self.sleep, predicate: HKQuery.predicateForSamples(withStart: from, end: to))], sortDescriptors: [SortDescriptor(\.startDate)])
        let asleep = Set(HKCategoryValueSleepAnalysis.allAsleepValues.map(\.rawValue))
        return try await query.result(for: store).filter { asleep.contains($0.value) }.map { SleepStretch(app: Self.app($0), start: $0.startDate, end: $0.endDate) }
    }

    public func restingPulse(from: Date, to: Date) async throws -> [HealthReading] { try await readings(Self.pulse, HKUnit.count().unitDivided(by: .minute()), from, to) }
    public func weight(from: Date, to: Date) async throws -> [HealthReading] { try await readings(Self.weight, .gramUnit(with: .kilo), from, to) }

    private func readings(_ type: HKQuantityType, _ unit: HKUnit, _ from: Date, _ to: Date) async throws -> [HealthReading] {
        let predicate = HKQuery.predicateForSamples(withStart: from, end: to, options: .strictStartDate)
        let query = HKSampleQueryDescriptor(predicates: [.quantitySample(type: type, predicate: predicate)], sortDescriptors: [SortDescriptor(\.startDate)])
        return try await query.result(for: store).map { sample in
            let zone = (sample.metadata?[HKMetadataKeyTimeZone] as? String).flatMap(TimeZone.init(identifier:))
            return HealthReading(app: Self.app(sample), date: sample.startDate, zone: zone, value: sample.quantity.doubleValue(for: unit))
        }
    }

    private static func app(_ sample: HKSample) -> String { appName(sample.sourceRevision.source.bundleIdentifier) }

    /// Never the source's name: it can be "Anna’s Apple Watch". Apple's own devices have a different id each, and count as one app.
    static func appName(_ bundle: String) -> String { bundle.lowercased().hasPrefix("com.apple.health") ? HealthImport.merged : bundle }
}
