import AnamnesisCore
import Foundation

/// Local days and times as the core writes them: Gregorian, whatever calendar the phone shows.
public enum Day {
    static func calendar(_ zone: TimeZone) -> Calendar {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = zone
        return calendar
    }

    public static func string(_ date: Date, zone: TimeZone = .current) -> String {
        let parts = calendar(zone).dateComponents([.year, .month, .day], from: date)
        return pad(parts.year!, 4) + "-" + pad(parts.month!, 2) + "-" + pad(parts.day!, 2)
    }

    static func minuteString(_ date: Date, zone: TimeZone = .current) -> String {
        let parts = calendar(zone).dateComponents([.hour, .minute], from: date)
        return string(date, zone: zone) + "T" + pad(parts.hour!, 2) + ":" + pad(parts.minute!, 2)
    }

    static func timeString(_ date: Date, zone: TimeZone = .current) -> String {
        String(minuteString(date, zone: zone).suffix(5))
    }

    /// Start of the day, or nil when the text is not a real date.
    public static func date(_ day: String, zone: TimeZone = .current) -> Date? { parse(day, zone: zone) }

    public static func adding(_ days: Int, to date: Date, zone: TimeZone = .current) -> Date {
        calendar(zone).date(byAdding: .day, value: days, to: date) ?? date
    }

    static func between(_ from: Date, _ to: Date, zone: TimeZone = .current) -> Int {
        let calendar = calendar(zone)
        return calendar.dateComponents([.day], from: calendar.startOfDay(for: from), to: calendar.startOfDay(for: to)).day ?? 0
    }

    // Whole days as text: no clock and no zone can shift them.
    private static let utc = TimeZone(identifier: "UTC")!
    static func adding(_ days: Int, to day: String) -> String { date(day, zone: utc).map { string(adding(days, to: $0, zone: utc), zone: utc) } ?? day }
    static func count(from: String, to: String) -> Int { if let a = date(from, zone: utc), let b = date(to, zone: utc) { between(a, b, zone: utc) } else { 0 } }
    static func weekday(_ day: String) -> Weekday? {
        guard let date = date(day, zone: utc) else { return nil }
        let days: [Weekday] = [.sunday, .monday, .tuesday, .wednesday, .thursday, .friday, .saturday]
        return days[calendar(utc).component(.weekday, from: date) - 1]
    }

    /// Date on `day` at local "HH:MM".
    static func date(_ day: Date, at time: String, zone: TimeZone = .current) -> Date? {
        parse(string(day, zone: zone) + "T" + time, zone: zone)
    }

    /// Accepts "2019", "2026-06", "2026-03-02" and "2026-03-02T21:00", with optional seconds.
    static func parse(_ text: String, zone: TimeZone) -> Date? {
        let halves = text.split(separator: "T", omittingEmptySubsequences: false)
        guard let first = halves.first, halves.count <= 2 else { return nil }
        let date = first.split(separator: "-", omittingEmptySubsequences: false).map { Int($0) }
        guard (1...3).contains(date.count), !date.contains(nil), let year = date[0] else { return nil }
        var parts = DateComponents(year: year, month: 1, day: 1, hour: 0, minute: 0)
        if date.count > 1 { parts.month = date[1] }
        if date.count > 2 { parts.day = date[2] }
        if halves.count == 2 {
            let time = halves[1].split(separator: ":").map { Int($0) }
            guard time.count >= 2, let hour = time[0], let minute = time[1], (0..<24).contains(hour), (0..<60).contains(minute) else { return nil }
            parts.hour = hour
            parts.minute = minute
        }
        let calendar = calendar(zone)
        guard let result = calendar.date(from: parts) else { return nil }
        let check = calendar.dateComponents([.month, .day], from: result)
        return check.month == parts.month && check.day == parts.day ? result : nil
    }

    private static func pad(_ value: Int, _ width: Int) -> String {
        let text = String(value)
        return String(repeating: "0", count: max(0, width - text.count)) + text
    }
}

public extension Date {
    init(timestamp: Int64) { self.init(timeIntervalSince1970: Double(timestamp) / 1000) }
    var timestamp: Int64 { Int64((timeIntervalSince1970 * 1000).rounded()) }
}

public extension FuzzyDate {
    static func minute(_ date: Date, zone: TimeZone = .current) -> FuzzyDate {
        FuzzyDate(start: Day.minuteString(date, zone: zone), end: nil, precision: .minute, timeZone: zone.identifier)
    }

    static func day(_ date: Date, zone: TimeZone = .current) -> FuzzyDate {
        FuzzyDate(start: Day.string(date, zone: zone), end: nil, precision: .day, timeZone: nil)
    }

    static let unknown = FuzzyDate(start: nil, end: nil, precision: .unknown, timeZone: nil)

    internal static func make(_ date: Date, precision: Precision, zone: TimeZone = .current) -> FuzzyDate {
        let day = Day.string(date, zone: zone)
        switch precision {
        case .minute: return minute(date, zone: zone)
        case .day: return self.day(date, zone: zone)
        case .month: return FuzzyDate(start: String(day.prefix(7)), end: nil, precision: .month, timeZone: nil)
        case .season:
            // A season is written as its first month: March, June, September or December.
            let month = Int(day.dropFirst(5).prefix(2))!, year = Int(day.prefix(4))!
            let first = month < 3 ? 12 : month / 3 * 3
            let text = String(format: "%04d-%02d", month < 3 ? year - 1 : year, first)
            return FuzzyDate(start: text, end: nil, precision: .season, timeZone: nil)
        case .year: return FuzzyDate(start: String(day.prefix(4)), end: nil, precision: .year, timeZone: nil)
        case .unknown: return .unknown
        }
    }

    var zone: TimeZone { timeZone.flatMap(TimeZone.init(identifier:)) ?? .current }
    /// The start of the period, for sorting and charts. Nil when unknown.
    var startDate: Date? { start.flatMap { Day.parse($0, zone: zone) } }
    var endDate: Date? { end.flatMap { Day.parse($0, zone: zone) } }

    /// Text that says no more than is known: "March 2026", not a made-up day.
    var text: String {
        guard let date = startDate else { return String(localized: "Date unknown") }
        let first = Self.format(date, precision: precision, zone: zone)
        guard let last = endDate else { return first }
        let second = Self.format(last, precision: precision, zone: zone)
        return first == second ? first : String(localized: "\(first) to \(second)")
    }

    private static func format(_ date: Date, precision: Precision, zone: TimeZone) -> String {
        let style = Date.FormatStyle(calendar: Day.calendar(zone), timeZone: zone)
        switch precision {
        case .minute:
            let text = date.formatted(style.day().month().year().hour().minute())
            // Say which clock was meant when it is not the phone's own.
            let local = zone.secondsFromGMT(for: date) == TimeZone.current.secondsFromGMT(for: date)
            return local ? text : text + " (" + (zone.abbreviation(for: date) ?? zone.identifier) + ")"
        case .day: return date.formatted(style.day().month().year())
        case .month: return date.formatted(style.month(.wide).year())
        case .season:
            let end = Day.calendar(zone).date(byAdding: .month, value: 2, to: date) ?? date
            let first = date.formatted(style.month(.abbreviated)), last = end.formatted(style.month(.abbreviated).year())
            return String(localized: "\(first) to \(last)")
        case .year: return date.formatted(style.year())
        case .unknown: return String(localized: "Date unknown")
        }
    }
}
