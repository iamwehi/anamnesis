import AnamnesisCore
import Foundation

/// What the import from the phone's health store saves for each day. The raw value is the core's name for it.
enum Daily: String, CaseIterable, Identifiable, Sendable {
    case steps, sleep, restingHeartRate = "resting_heart_rate", weight

    var id: Self { self }
    var metric: ImportMetric {
        switch self {
        case .steps: .steps
        case .sleep: .sleep
        case .restingHeartRate: .restingHeartRate
        case .weight: .weight
        }
    }
    var title: LocalizedStringResource {
        switch self {
        case .steps: "Steps"
        case .sleep: "Sleep"
        case .restingHeartRate: "Resting pulse"
        case .weight: "Weight"
        }
    }
    /// An amount for the whole day, drawn as a bar. The others are readings.
    var isAmount: Bool { self == .steps || self == .sleep }

    /// Whole numbers are grouped, and minutes of sleep are shown as hours.
    func text(_ value: Double) -> String {
        switch self {
        case .steps: return Int(value.rounded()).formatted()
        case .sleep:
            let minutes = Int(value.rounded())
            return String(localized: "\(minutes / 60) h \(minutes % 60) min")
        case .restingHeartRate: return String(localized: "\(Int(value.rounded())) per minute")
        case .weight: return value.formatted(.number.precision(.fractionLength(0...2))) + "\u{00A0}kg"
        }
    }

    struct Value: Equatable, Sendable { var number: Double; var record: String }

    /// The saved values by day. A day that is missing has no value: that is not a zero.
    static func load(_ core: any HealthCore) async throws -> [Daily: [String: Value]] {
        var found: [Daily: [String: Value]] = [:]
        func add(_ daily: Daily, _ day: String?, _ value: Quantity?, _ record: Record) {
            guard let day, let number = value.flatMap({ Double($0.value) }), found[daily]?[day] == nil else { return }
            found[daily, default: [:]][day] = Value(number: number, record: record.id)
        }
        for record in try await core.list(kind: .dailySummary) {
            if case .dailySummary(let r) = record.body, let daily = Daily(rawValue: r.metric) { add(daily, r.day, r.total ?? r.average, record) }
        }
        for record in try await core.list(kind: .measurement) where record.isImportedWeight {
            if case .measurement(let r) = record.body { add(.weight, r.happenedAt.start.map { String($0.prefix(10)) }, r.value, record) }
        }
        return found
    }
}

extension Record {
    /// A weight is a measurement like one typed by hand. These came from a health store, one a day, and would bury the results.
    var isImportedWeight: Bool {
        guard case .measurement(let r) = body, envelope.source.kind == .device else { return false }
        return r.kind.codes.contains { $0.system == "loinc" && $0.code == "29463-7" }
    }
}

extension DailySummary {
    var name: String { Daily(rawValue: metric).map { String(localized: $0.title) } ?? metric }
    func text(_ value: Quantity?) -> String? {
        guard let value else { return nil }
        guard let daily = Daily(rawValue: metric), let number = Double(value.value) else { return value.text }
        return daily.text(number)
    }
    var dayText: String { FuzzyDate(start: day, end: nil, precision: .day, timeZone: nil).text }
}

/// The values of one kind in a period, ready to draw.
struct DailySeries: Equatable, Sendable {
    struct Point: Equatable, Sendable, Identifiable {
        var day: String
        var date: Date
        var value: Double
        /// Days that follow each other share a run and are joined by a line.
        var run: Int
        var id: String { day }
    }
    var daily: Daily
    var points: [Point] = []
    var days: Int

    static func make(_ daily: Daily, _ values: [String: Daily.Value], from: String, days: Int, zone: TimeZone = .current) -> DailySeries {
        var series = DailySeries(daily: daily, days: days), run = 0
        let to = Day.adding(days - 1, to: from)
        for day in values.keys.sorted() where (from...to).contains(day) {
            guard let date = Day.date(day, zone: zone) else { continue }
            if let previous = series.points.last, Day.adding(1, to: previous.day) != day { run += 1 }
            series.points.append(Point(day: day, date: date, value: values[day]!.number, run: run))
        }
        return series
    }

    /// The mean of the days that have a value. For the weight, the last one says more.
    var summary: String? {
        guard let last = points.last else { return nil }
        let main = daily == .weight ? String(localized: "Latest \(daily.text(last.value))") : String(localized: "Average \(daily.text(points.map(\.value).reduce(0, +) / Double(points.count)))")
        return main + " · " + String(localized: "\(points.count) of \(days) days")
    }
}
