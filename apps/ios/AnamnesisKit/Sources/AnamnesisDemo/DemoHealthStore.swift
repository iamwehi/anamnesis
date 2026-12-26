#if DEMO || SWIFT_PACKAGE
import AnamnesisKit
import Foundation

/// Invented values instead of Apple Health. Like the real one it gives nothing, and says nothing, when reading is not allowed.
public actor DemoHealthStore: HealthStoring {
    public nonisolated let isAvailable: Bool
    public private(set) var wasAsked: Bool
    public var isAllowed = true
    public var fails = false
    public var dailySteps: [String: Double] = [:]
    public var stretches: [SleepStretch] = []
    public var pulse: [HealthReading] = []
    public var weights: [HealthReading] = []
    /// The first day of every request for steps.
    public private(set) var asked: [String] = []

    public init(isAvailable: Bool = true, wasAsked: Bool = false, steps: [String: Double] = [:], stretches: [SleepStretch] = [], pulse: [HealthReading] = [], weights: [HealthReading] = []) {
        self.isAvailable = isAvailable
        self.wasAsked = wasAsked
        dailySteps = steps
        self.stretches = stretches
        self.pulse = pulse
        self.weights = weights
    }

    public func change(_ work: @Sendable (isolated DemoHealthStore) -> Void) { work(self) }

    private func open() throws { if fails { throw CocoaError(.fileReadNoPermission) } }
    public func needsAsking() -> Bool { !wasAsked }
    public func ask() { wasAsked = true }
    public func steps(from: String, to: String, zone: TimeZone) throws -> [String: Double] {
        try open()
        asked.append(from)
        return isAllowed ? dailySteps.filter { (from...to).contains($0.key) } : [:]
    }
    public func sleep(from: Date, to: Date) throws -> [SleepStretch] { try open(); return isAllowed ? stretches.filter { $0.end > from && $0.start < to } : [] }
    public func restingPulse(from: Date, to: Date) throws -> [HealthReading] { try open(); return isAllowed ? pulse.filter { $0.date >= from && $0.date < to } : [] }
    public func weight(from: Date, to: Date) throws -> [HealthReading] { try open(); return isAllowed ? weights.filter { $0.date >= from && $0.date < to } : [] }

    /// A month, with some days on which the watch was not worn.
    public static func filled(now: Date = .now, wasAsked: Bool = false) -> DemoHealthStore {
        let midnight = Calendar.current.startOfDay(for: now)
        var steps: [String: Double] = [:], stretches: [SleepStretch] = [], pulse: [HealthReading] = [], weights: [HealthReading] = []
        for ago in 0..<30 where !(11...13).contains(ago) {
            let day = Day.adding(-ago, to: midnight), turn = Double(ago * 37 % 23)
            steps[Day.string(day)] = 3100 + turn * 390
            if ago != 5 {
                stretches.append(SleepStretch(app: "Apple Health", start: day.addingTimeInterval(-3600), end: day.addingTimeInterval((4.9 * 60 + turn * 6) * 60)))
                pulse.append(HealthReading(app: "Apple Health", date: day.addingTimeInterval(6 * 3600), value: 56 + turn.truncatingRemainder(dividingBy: 7)))
            }
            if ago % 3 == 0 { weights.append(HealthReading(app: "scale.example", date: day.addingTimeInterval(7 * 3600), value: 72.4 + Double(ago) * 0.05)) }
        }
        return DemoHealthStore(wasAsked: wasAsked, steps: steps, stretches: stretches, pulse: pulse, weights: weights)
    }
}
#endif
