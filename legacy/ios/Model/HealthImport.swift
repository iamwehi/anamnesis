import AnamnesisCore
import Foundation
import Observation

/// Copies finished days from Apple Health into the records while the app is open: see docs/health-connect.md.
/// What may be written, and by which phone, is decided in the core. This only reads, and says what stands in the way.
@MainActor @Observable public final class HealthImport {
    public enum Obstacle: Equatable, Sendable {
        /// Apple's page was not shown on this phone yet.
        case notAsked
        case otherPhone
        /// This phone signed in again, so nobody imports now.
        case askAgain
        /// All was read, and no finished day has a value. It may also be that reading is not allowed: Apple does not say.
        case nothingYet
    }
    public struct Status: Equatable, Sendable {
        public var lastDone: Date?
        /// The newest day that has a value. Without permission this one stops, while `lastDone` goes on.
        public var newest: String?
        public var obstacle: Obstacle?
    }

    /// What this phone remembers between two openings.
    struct Saved: Codable, Equatable {
        /// The user chose this phone, and the other phones do not know yet.
        var pending = false
        /// Nothing before this day is read.
        var since: String
        var tried: Date?
        var done: Date?
        /// The last day with a value.
        var last: [String: String] = [:]
        /// The app that counts, where the store does not merge them.
        var apps: [String: String] = [:]
    }

    static let firstDays = 30
    /// A watch may hand over its days late.
    static let lateDays = 7
    /// The store itself merged the apps, or it does not matter which one it was.
    nonisolated static let merged = "Apple Health"
    nonisolated static let sleepEnds = "18:00"

    public private(set) var status = Status()
    let store: any HealthStoring
    @ObservationIgnored private let file: URL
    @ObservationIgnored private let now: () -> Date
    @ObservationIgnored private let here: () -> TimeZone
    @ObservationIgnored private var turn: Task<Void, Never>?

    /// `file` stays on this device, outside backups. It holds days and names of apps, no values.
    public init(store: any HealthStoring, file: URL, now: @escaping () -> Date = { .now }, zone: @escaping () -> TimeZone = { .current }) {
        self.store = store
        self.file = file
        self.now = now
        here = zone
    }

    /// When the app opens. At most once an hour, unless something was in the way.
    func update(_ core: any HealthCore) async { await inTurn { await self.run(core) } }

    /// The user wants the import on this phone, also when another one did it until now.
    func start(_ core: any HealthCore) async {
        await inTurn {
            self.status = Status()
            try? self.write(Saved(pending: true, since: self.firstDay))
            await self.run(core)
        }
    }

    /// What was saved stays in the records.
    func stop() async {
        await inTurn {
            try? FileManager.default.removeItem(at: self.file)
            self.status = Status()
        }
    }

    private func inTurn(_ work: @escaping @MainActor () async -> Void) async {
        let before = turn
        let task = Task { await before?.value; await work() }
        turn = task
        await task.value
    }

    private var today: String { Day.string(now(), zone: here()) }
    private var firstDay: String { Day.adding(1 - Self.firstDays, to: today) }

    private func run(_ core: any HealthCore) async {
        do {
            var saved = try read() ?? Saved(since: firstDay)
            status.lastDone = saved.done
            status.newest = saved.last.values.max()
            guard store.isAvailable, await core.state() == .ready else { return }
            guard try await !store.needsAsking() else { status.obstacle = .notAsked; return }
            if let tried = saved.tried, (0..<3600).contains(now().timeIntervalSince(tried)), !saved.pending, status.obstacle == nil { return }
            saved.tried = now()
            try write(saved)
            if !saved.pending {
                let importer = try await core.importer()
                if importer?.isThisDevice != true {
                    saved.tried = nil // Looks again at every opening.
                    try write(saved)
                    status.obstacle = importer == nil ? .askAgain : .otherPhone
                    return
                }
            }
            try await copy(&saved, to: core)
        } catch {
            // Such as a locked phone. The next opening tries again, and the page shows how old the values are.
        }
    }

    private func copy(_ saved: inout Saved, to core: any HealthCore) async throws {
        for daily in Daily.allCases {
            let from = max(saved.since, saved.last[daily.rawValue].map { Day.adding(-Self.lateDays, to: $0) } ?? saved.since)
            let days = try await days(daily, from: from, app: &saved.apps[daily.rawValue])
            guard let first = days.first else { continue }
            if saved.pending {
                // Not before there is something: the newest stream is what tells the other phones who imports.
                try await core.beginImport(sources: [ImportSource(metric: daily.metric, source: first.source)])
                saved.pending = false
            }
            _ = try await core.importDays(days)
            saved.last[daily.rawValue] = days.map(\.day).max()
            try write(saved)
        }
        saved.done = now()
        try write(saved)
        status = Status(lastDone: saved.done, newest: saved.last.values.max(), obstacle: saved.last.isEmpty ? .nothingYet : nil)
    }

    /// The finished days of one kind since `from`. `app` is the one that counts, and may change here.
    private func days(_ daily: Daily, from: String, app: inout String?) async throws -> [ImportedDay] {
        let zone = here(), today = today, yesterday = Day.adding(-1, to: today)
        guard let start = Day.date(from, zone: zone), let long = Day.date(min(from, firstDay), zone: zone), let end = Day.date(today, zone: zone) else { return [] }
        func day(_ day: String, _ value: ImportedValue, source: String = HealthImport.merged, zone: TimeZone = zone) -> ImportedDay {
            ImportedDay(day: day, timeZone: zone.identifier, source: source, value: value)
        }
        switch daily {
        case .steps:
            return try await store.steps(from: from, to: yesterday, zone: zone).filter { $0.value >= 1 }.sorted { $0.key < $1.key }.map { day($0.key, .steps(total: Self.whole($0.value))) }
        case .sleep:
            let last = Day.timeString(now(), zone: zone) >= Self.sleepEnds ? today : yesterday
            // Apps disagree about a night, so one app counts, for as long as it has values.
            let stretches = try await store.sleep(from: Day.adding(-1, to: long, zone: zone), to: now())
            let nights = Dictionary(grouping: stretches, by: \.app).mapValues { Self.nights($0, from: min(from, firstDay), to: last, zone: zone) }
            app = Self.app(app, nights)
            guard let app else { return [] }
            return nights[app, default: [:]].filter { $0.key >= from }.sorted { $0.key < $1.key }.map { day($0.key, .sleep(minutes: String($0.value)), source: app) }
        case .restingHeartRate:
            let beats = try await store.restingPulse(from: long, to: end).filter { $0.value > 0 }
            let days = Dictionary(grouping: beats, by: \.app).mapValues { Dictionary(grouping: $0) { Day.string($0.date, zone: zone) } }
            app = Self.app(app, days)
            guard let app else { return [] }
            return days[app, default: [:]].filter { $0.key >= from }.sorted { $0.key < $1.key }.map { name, own in
                let values = own.map(\.value)
                return day(name, .restingHeartRate(average: Self.whole(values.reduce(0, +) / Double(values.count)), minimum: Self.whole(values.min()!), maximum: Self.whole(values.max()!)), source: app)
            }
        case .weight:
            // One measured on a trip belongs to the day and the clock of that place, which may be a day ahead of here.
            func place(_ reading: HealthReading) -> TimeZone { reading.zone.flatMap { TimeZone.knownTimeZoneIdentifiers.contains($0.identifier) ? $0 : nil } ?? zone }
            let readings = try await store.weight(from: start, to: now()).filter { $0.value > 0 }
            return Dictionary(grouping: readings) { Day.string($0.date, zone: place($0)) }.sorted { $0.key < $1.key }.compactMap { name, own in
                let first = own.min { $0.date < $1.date }!, place = place(first)
                guard (from...yesterday).contains(name), let begins = Day.date(name, zone: place), Day.adding(1, to: begins, zone: place) <= now() else { return nil }
                return day(name, .weight(kilograms: Self.hundredths(first.value), time: Day.timeString(first.date, zone: place)), zone: place)
            }
        }
    }

    /// The one that was used so far while it still has values, otherwise the one with the most days.
    private static func app<Value>(_ used: String?, _ days: [String: [String: Value]]) -> String? {
        let some = days.filter { !$0.value.isEmpty }
        if let used, some[used] != nil { return used }
        return some.sorted { $0.key < $1.key }.max { $0.value.count < $1.value.count }?.key ?? used
    }

    /// Minutes asleep of each night from 18:00 to 18:00, by the day on which it ends. Time that two devices noted counts once.
    nonisolated static func nights(_ stretches: [SleepStretch], from: String, to: String, zone: TimeZone) -> [String: Int] {
        var result: [String: Int] = [:], day = from
        let sorted = stretches.sorted { $0.start < $1.start }
        while day <= to {
            defer { day = Day.adding(1, to: day) }
            guard let begins = Day.parse(Day.adding(-1, to: day) + "T" + sleepEnds, zone: zone), let ends = Day.parse(day + "T" + sleepEnds, zone: zone) else { continue }
            var seconds = 0.0, reached = begins
            for stretch in sorted {
                let start = max(stretch.start, reached), end = min(stretch.end, ends)
                if end > start { seconds += end.timeIntervalSince(start); reached = end }
            }
            if seconds >= 60 { result[day] = Int(seconds / 60) }
        }
        return result
    }

    private static func whole(_ value: Double) -> String { String(Int(value.rounded())) }
    private static func hundredths(_ value: Double) -> String {
        var exact = Foundation.Decimal(value), rounded = Foundation.Decimal()
        NSDecimalRound(&rounded, &exact, 2, .plain)
        return "\(rounded)"
    }

    // MARK: File

    /// Throws when the file is there but cannot be read, for example while the phone is locked.
    private func read() throws -> Saved? {
        do { return try JSONDecoder().decode(Saved.self, from: Data(contentsOf: file)) } catch CocoaError.fileReadNoSuchFile { return nil } catch is DecodingError { return nil }
    }

    private func write(_ saved: Saved) throws {
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try JSONEncoder().encode(saved).write(to: file, options: [.atomic, .completeFileProtection])
        var file = file, values = URLResourceValues()
        values.isExcludedFromBackup = true
        try file.setResourceValues(values)
    }
}
