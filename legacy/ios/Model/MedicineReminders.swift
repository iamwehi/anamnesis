import AnamnesisCore
import CryptoKit
import Foundation

/// One repeating entry for the Reminders app: one medicine, one dose, one time of day.
public struct MedicineReminder: Equatable, Sendable {
    public enum Rule: Equatable, Sendable { case once, days(Int), weekly([Weekday]) }
    public var title: String
    /// The same facts as data, equal on phones with other languages. Never shown.
    var facts: String
    /// "08:00" on the phone's own clock, wherever it is.
    public var time: String
    /// The first day. Nil when it began long ago and only a vague date is known.
    var first: String?
    var rule: Rule
    /// The last day, itself included.
    var last: String?

    /// What makes this one different from every other. Changes with the dose, the time and the dates.
    fileprivate var content: String {
        let rule = switch rule {
        case .once: "once"
        case .days(let every): "d\(every)"
        case .weekly(let days): "w" + days.map { String(describing: $0) }.sorted().joined(separator: ",")
        }
        return [facts, time, first ?? "", rule, last ?? ""].joined(separator: "\u{1F}")
    }

    /// Names no symptom.
    static func feeling(at time: String) -> MedicineReminder { MedicineReminder(title: String(localized: "How do you feel?"), facts: "feeling", time: time, rule: .days(1)) }

    /// Only for texts that name the medicine.
    var lacksDose: Bool { facts.split(separator: "/", omittingEmptySubsequences: false).dropFirst().first?.isEmpty ?? false }

    func falls(on day: String) -> Bool {
        if let first, day < first { return false }
        if let last, day > last { return false }
        switch rule {
        case .once: return day == first
        case .days(let every): return every == 1 || first.map { Day.count(from: $0, to: day) % every == 0 } ?? false
        case .weekly(let days): return Day.weekday(day).map(days.contains) ?? false
        }
    }

    /// The next time it is due, at or after `now`.
    func next(after now: Date, zone: TimeZone = .current) -> String? {
        let today = Day.string(now, zone: zone), clock = String(Day.minuteString(now, zone: zone).suffix(5))
        var day = max(today, first ?? today)
        if day == today, time < clock { day = Day.adding(1, to: day) }
        for _ in 0..<800 {
            if let last, day > last { return nil }
            if falls(on: day) { return day }
            day = Day.adding(1, to: day)
        }
        return nil
    }
}

/// Which reminders a medicine needs now, in words the user sees before they are added.
enum MedicinePlan {
    /// Why no reminder can be made. The user is told, never given an approximation.
    enum Obstacle: Error, Equatable { case asNeeded, noTimes, tooIrregular, vagueDates, notTaken }

    static func make(_ view: CourseView, isPrivate: Bool, now: Date, zone: TimeZone = .current) throws(Obstacle) -> [MedicineReminder] {
        let today = Day.string(now, zone: zone)
        switch view.status {
        case .stopped: throw .notTaken
        case .unknown: throw .vagueDates
        case .active, .paused, .planned: break
        }
        // The instructions in force, and those that already have a date.
        var parts: [Regimen] = []
        if case .regimen(let regimen) = view.current?.body { parts.append(regimen) }
        for record in view.history where record.id != view.current?.id {
            guard case .regimen(let regimen) = record.body, let start = regimen.effectiveFrom.startDate, start > now else { continue }
            parts.append(regimen)
        }
        parts.sort { ($0.effectiveFrom.startDate ?? .distantPast) < ($1.effectiveFrom.startDate ?? .distantPast) }

        var result: [MedicineReminder] = []
        for (index, regimen) in parts.enumerated() {
            var end: String?
            if index + 1 < parts.count {
                guard let next = exactDay(parts[index + 1].effectiveFrom) else { throw .vagueDates }
                end = Day.adding(-1, to: next)
            }
            guard regimen.change != .pause, regimen.change != .stop else { continue }
            result += try series(regimen, view, until: end, isPrivate: isPrivate)
        }
        result = result.filter { $0.next(after: now, zone: zone) != nil || $0.last ?? today >= today }
        if result.isEmpty { throw .notTaken }
        return result
    }

    private static func exactDay(_ date: FuzzyDate) -> String? {
        [.day, .minute].contains(date.precision) ? date.start.map { String($0.prefix(10)) } : nil
    }

    private static func series(_ regimen: Regimen, _ view: CourseView, until: String?, isPrivate: Bool) throws(Obstacle) -> [MedicineReminder] {
        guard let schedule = regimen.schedule else { throw .noTimes }
        let start = exactDay(regimen.effectiveFrom)
        func title(_ dose: Quantity?, _ meal: String? = nil) -> String {
            if isPrivate { return String(localized: "Take your medicine") }
            // A dose that nobody knows is left out, not guessed. The user sees this before adding it.
            return [view.course.title, dose?.text, meal].compactMap { $0 }.joined(separator: ", ")
        }
        func facts(_ dose: Quantity?, _ meal: Meal? = nil) -> String {
            isPrivate ? "" : [view.course.title, dose.map { "\($0.value) \($0.unit)" }, meal.map { String(describing: $0) }].map { $0 ?? "" }.joined(separator: "/")
        }
        func ending(_ occurs: MedicineReminder.Rule, perDay: Int) throws(Obstacle) -> String? {
            var last: String?
            switch schedule.end {
            case nil: break
            case .on(let date): last = date
            case .afterDays(let days):
                guard let start else { throw .vagueDates }
                last = Day.adding(Int(days) - 1, to: start)
            case .afterDoses(let doses):
                guard let start else { throw .vagueDates }
                let probe = MedicineReminder(title: "", facts: "", time: "00:00", first: start, rule: occurs, last: nil)
                var count = 0, day = start
                for _ in 0..<40_000 {
                    if probe.falls(on: day) { count += perDay }
                    if count >= max(1, Int(doses)) { break }
                    day = Day.adding(1, to: day)
                }
                last = day
            }
            return [last, until].compactMap { $0 }.min()
        }
        func each(_ times: [String], _ rule: MedicineReminder.Rule) throws(Obstacle) -> [MedicineReminder] {
            guard !times.isEmpty else { throw .noTimes }
            let last = try ending(rule, perDay: times.count)
            return times.sorted().map { MedicineReminder(title: title(regimen.dose), facts: facts(regimen.dose), time: $0, first: start, rule: rule, last: last) }
        }

        switch schedule.kind {
        case .asNeeded: throw .asNeeded
        case .cycle: throw .tooIrregular
        case .once(let time):
            guard let start else { throw .vagueDates }
            let own = regimen.effectiveFrom.precision == .minute ? regimen.effectiveFrom.start.map { String($0.suffix(5)) } : nil
            guard let clock = time ?? own else { throw .noTimes }
            return [MedicineReminder(title: title(regimen.dose), facts: facts(regimen.dose), time: clock, first: start, rule: .once, last: start)]
        case .daily(let times, let meals):
            guard times.isEmpty, !meals.isEmpty else { return try each(times, .days(1)) }
            // The same stand-in times as everywhere else in Anamnesis. The words say what is meant.
            let last = try ending(.days(1), perDay: meals.count)
            return meals.map { meal in
                let (time, words): (String, String) = switch meal {
                case .breakfast: ("08:00", String(localized: "with breakfast"))
                case .lunch: ("12:00", String(localized: "with lunch"))
                case .dinner: ("18:00", String(localized: "with dinner"))
                case .bedtime: ("22:00", String(localized: "at bedtime"))
                }
                return MedicineReminder(title: title(regimen.dose, words), facts: facts(regimen.dose, meal), time: time, first: start, rule: .days(1), last: last)
            }.sorted { $0.time < $1.time }
        case .intervalHours(let every):
            guard every > 0, 24 % every == 0 else { throw .tooIrregular }
            guard regimen.effectiveFrom.precision == .minute, let text = regimen.effectiveFrom.start?.suffix(5), let hour = Int(text.prefix(2)) else { throw .noTimes }
            return try each((0..<Int(24 / every)).map { String(format: "%02d", (hour + $0 * Int(every)) % 24) + text.suffix(3) }, .days(1))
        case .intervalDays(let every, let times):
            guard every > 0 else { throw .tooIrregular }
            if every > 1, start == nil { throw .vagueDates }
            return try each(times, .days(Int(every)))
        case .weekly(let days, let times):
            guard !days.isEmpty else { throw .tooIrregular }
            return try each(times, .weekly(days))
        case .steps(let steps, let times):
            guard let start else { throw .vagueDates }
            guard !times.isEmpty else { throw .noTimes }
            let end = try ending(.days(1), perDay: times.count)
            var result: [MedicineReminder] = [], day = start
            for step in steps where step.days > 0 {
                let last = [Day.adding(Int(step.days) - 1, to: day), end].compactMap { $0 }.min()!
                if last >= day { result += times.sorted().map { MedicineReminder(title: title(step.dose), facts: facts(step.dose), time: $0, first: day, rule: .days(1), last: last) } }
                day = Day.adding(Int(step.days), to: day)
            }
            return result
        }
    }
}

/// The mark in the notes of a reminder. It lets every phone that shares the list recognise it, so nothing is added twice and
/// an old dose is found. It holds hashes and a time: nobody can read a medicine from it.
struct ReminderMark: Hashable, Sendable {
    var medicine: String
    var content: String
    var isPrivate: Bool
    /// When the records that it was made from last changed. A phone that has not heard of a change yet must not undo it.
    var stamp: Int64

    static func medicine(_ course: String) -> String { hash("medicine/" + course) }
    private static func hash(_ text: String) -> String { SHA256.hash(data: Data(text.utf8)).prefix(4).map { String(format: "%02x", $0) }.joined() }

    init(_ view: CourseView, _ reminder: MedicineReminder, isPrivate: Bool) {
        medicine = Self.medicine(view.course.id)
        content = Self.hash(view.course.id + "/" + reminder.content)
        self.isPrivate = isPrivate
        stamp = ([view.course] + view.history).map(\.envelope.recordedAt).max() ?? 0
    }

    /// The one reminder to note how one feels.
    static let feeling = ReminderMark(medicine: medicine("feeling"), content: hash("feeling"), isPrivate: true, stamp: 0)
    private init(medicine: String, content: String, isPrivate: Bool, stamp: Int64) { (self.medicine, self.content, self.isPrivate, self.stamp) = (medicine, content, isPrivate, stamp) }

    /// The same for the same reminder, whenever it was written.
    var key: String { "\(isPrivate ? "p" : "n")\(medicine)\(content)" }
    var text: String { "\(key)-\(String(stamp, radix: 36))" }

    /// Nil for anything that Anamnesis did not write.
    init?(notes: String) {
        guard let match = notes.firstMatch(of: /\[([pn])([0-9a-f]{8})([0-9a-f]{8})-([0-9a-z]{1,12})\]/), let stamp = Int64(match.4, radix: 36) else { return nil }
        isPrivate = match.1 == "p"
        medicine = String(match.2)
        content = String(match.3)
        self.stamp = stamp
    }
}
