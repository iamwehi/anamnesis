import AnamnesisCore
import Foundation

public enum DecimalText {
    /// Turns what was typed into the exact decimal the core stores, or nil when it could be misread.
    /// "1,000" is refused where the comma is not the decimal mark: a dose must never change by a factor of 1000.
    public static func normalise(_ input: String, decimalMark: String = Locale.current.decimalSeparator ?? ".", allowsNegative: Bool = false) -> String? {
        var text = input.trimmingCharacters(in: .whitespaces)[...]
        let isNegative = allowsNegative && (text.hasPrefix("-") || text.hasPrefix("−"))
        if isNegative { text.removeFirst() }
        var result = ""
        var hasMark = false
        for character in text {
            if let digit = character.wholeNumberValue, (0...9).contains(digit) {
                result.append(String(digit))
            } else if String(character) == decimalMark, !hasMark, !result.isEmpty {
                hasMark = true
                result.append(".")
            } else {
                return nil
            }
        }
        return result.isEmpty || result.hasSuffix(".") ? nil : (isNegative ? "-" : "") + result
    }

    /// The stored digits with the reader's decimal mark. Nothing is rounded or grouped.
    public static func display(_ value: String, decimalMark: String = Locale.current.decimalSeparator ?? ".") -> String {
        value.replacingOccurrences(of: ".", with: decimalMark)
    }

    public static func compare(_ left: String, _ right: String) -> ComparisonResult? {
        let posix = Locale(identifier: "en_US_POSIX")
        guard let a = Decimal(string: left, locale: posix), let b = Decimal(string: right, locale: posix) else { return nil }
        return a == b ? .orderedSame : a < b ? .orderedAscending : .orderedDescending
    }
}

public extension Quantity {
    /// The core's unit for a plain number, such as an INR. It is never shown.
    static var noUnit: String { "1" }

    var text: String {
        let sign = switch comparator {
        case .less: "< "
        case .lessOrEqual: "≤ "
        case .greater: "> "
        case .greaterOrEqual: "≥ "
        case nil: ""
        }
        return sign + DecimalText.display(value) + (unit.isEmpty || unit == Self.noUnit ? "" : "\u{00A0}" + unit)
    }
}

public extension Term {
    init(_ text: String) { self.init(text: text.trimmingCharacters(in: .whitespacesAndNewlines), language: nil, codes: []) }
}

public extension Schedule {
    var text: String {
        let main: String
        switch kind {
        case .once(let time):
            if let time { main = String(localized: "Once, at \(clock(time))") } else { main = String(localized: "Once") }
        case .daily(let times, let meals):
            if !times.isEmpty { main = String(localized: "Every day at \(clocks(times))") }
            else if !meals.isEmpty { main = String(localized: "Every day: \(meals.map { $0.name.lowercased() }.formatted(.list(type: .and)))") }
            else { main = String(localized: "Every day") }
        case .intervalHours(let every):
            main = String(localized: "Every \(Int(every)) hours")
        case .intervalDays(let every, let times):
            main = at(String(localized: "Every \(Int(every)) days"), times)
        case .weekly(let days, let times):
            main = at(days.map(\.name).formatted(.list(type: .and)), times)
        case .cycle(let on, let off, let times):
            main = at(String(localized: "\(Int(on)) days on") + ", " + String(localized: "\(Int(off)) days off"), times)
        case .steps(let steps, let times):
            main = at(steps.map { $0.dose.text + " " + String(localized: "for \(Int($0.days)) days") }.formatted(.list(type: .and)), times)
        case .asNeeded(let condition, let gap, let most):
            var parts = [condition.isEmpty ? String(localized: "When needed") : String(localized: "When needed: \(condition)")]
            if let gap { parts.append(String(localized: "at least \(Int(gap)) hours apart")) }
            if let most { parts.append(String(localized: "at most \(most.text) a day")) }
            main = parts.joined(separator: ", ")
        }
        switch end {
        case nil: return main
        case .on(let date):
            return main + ", " + String(localized: "until \(FuzzyDate(start: date, end: nil, precision: .day, timeZone: nil).text)")
        case .afterDays(let days): return main + ", " + String(localized: "for \(Int(days)) days")
        case .afterDoses(let doses): return main + ", " + String(localized: "for \(Int(doses)) doses")
        }
    }
}

private func at(_ text: String, _ times: [String]) -> String {
    times.isEmpty ? text : String(localized: "\(text) at \(clocks(times))")
}

private func clocks(_ times: [String]) -> String { times.map(clock).formatted(.list(type: .and)) }

func clock(_ time: String) -> String {
    let utc = TimeZone(identifier: "UTC")!
    guard let date = Day.parse("2026-01-01T" + time, zone: utc) else { return time }
    return date.formatted(Date.FormatStyle(calendar: Day.calendar(utc), timeZone: utc).hour().minute())
}
