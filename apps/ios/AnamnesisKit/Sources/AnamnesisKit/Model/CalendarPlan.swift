import AnamnesisCore
import CryptoKit
import Foundation

public struct CalendarChoices: Equatable, Sendable {
    public var events = false
    public var reminders = false
    public var doses = false
    public var checkIns = false
    /// Off by default: other apps can read calendars.
    public var details = false
    /// The user agreed that entries are copied to an account such as iCloud, because this device has no local calendar.
    public var allowsCopies = false
    public init(events: Bool = false, reminders: Bool = false, doses: Bool = false, checkIns: Bool = false, details: Bool = false, allowsCopies: Bool = false) {
        self.events = events
        self.reminders = reminders
        self.doses = doses
        self.checkIns = checkIns
        self.details = details
        self.allowsCopies = allowsCopies
    }
    var any: Bool { events || reminders }
    func isOn(_ kind: CalendarKind) -> Bool { kind == .event ? events : reminders }
    /// An account that copies entries elsewhere never gets the details.
    var showsDetails: Bool { details && !allowsCopies }
}

public enum CalendarKind: String, Codable, CaseIterable, Sendable { case event, reminder }

/// One thing Anamnesis wants in the phone's calendar or Reminders app.
public struct CalendarItem: Equatable, Sendable {
    public enum When: Equatable, Sendable {
        case none
        /// Local "YYYY-MM-DD": stays on that day in every time zone.
        case day(String)
        case time(Date, minutes: Int, zone: TimeZone)

        /// The zone is left out, because the calendar may name the same clock differently.
        var signature: String {
            switch self {
            case .none: "none"
            case .day(let day): day
            case .time(let start, let minutes, _): "\(start.timestamp)+\(minutes)"
            }
        }
    }

    public var kind: CalendarKind
    public var title: String
    public var notes = ""
    public var place = ""
    public var when: When
    /// Seconds from the start; negative means before.
    public var alerts: [TimeInterval] = []

    /// What a person can see or change. A hash, so that no text is kept beside the calendar.
    var signature: String {
        let text = [kind.rawValue, title, notes, place, when.signature].joined(separator: "\u{1F}")
        return SHA256.hash(data: Data(text.utf8)).map { String(format: "%02x", $0) }.joined()
    }
}

struct CalendarPlan: Equatable, Sendable {
    var items: [String: CalendarItem] = [:]
    /// Entries that stay as they are if they exist: appointments that are over.
    var keep: Set<String> = []

    struct Input: Sendable {
        var appointments: [Record] = []
        var recommendations: [Record] = []
        /// Names of providers by record.
        var providers: [String: String] = [:]
        var doses: [PlannedDose] = []
        var checkIns: [CheckIn] = []
    }

    static func appointmentKey(_ record: String, _ kind: CalendarKind) -> String { "\(kind.rawValue)/\(record)" }

    static func make(_ input: Input, choices: CalendarChoices, now: Date, zone: TimeZone = .current) -> CalendarPlan {
        var plan = CalendarPlan()
        let today = Day.calendar(zone).startOfDay(for: now), details = choices.showsDetails
        for record in input.appointments {
            guard case .appointment(let appointment) = record.body else { continue }
            let provider = details ? appointment.provider.flatMap { input.providers[$0] } : nil
            let key = appointmentKey(record.id, .event), task = appointmentKey(record.id, .reminder)
            switch appointment.status {
            case .cancelled, .missed: continue
            case .done: plan.keep.formUnion([key]); continue
            case .toBook, .booked: break
            }
            let exact = appointment.plannedFor.flatMap { planned in [.minute, .day].contains(planned.precision) ? planned.startDate.map { (planned, $0) } : nil }
            if appointment.status == .booked, let (planned, start) = exact {
                guard choices.events else { continue }
                let isTimed = planned.precision == .minute
                if start < (isTimed ? now : today) { plan.keep.insert(key); continue }
                plan.items[key] = CalendarItem(
                    kind: .event, title: details ? [appointment.kind.name, provider].compactMap { $0 }.joined(separator: ", ") : String(localized: "Health appointment"),
                    notes: details ? notes(appointment) : "", place: provider ?? "",
                    when: isTimed ? .time(start, minutes: 60, zone: planned.zone) : .day(String(planned.start!.prefix(10))),
                    // The day before; for a whole day that is 18:00.
                    alerts: isTimed ? [-86400, -3600] : [-6 * 3600])
            } else if choices.reminders {
                let base = appointment.status == .toBook ? String(localized: "Book a health appointment") : String(localized: "Ask for the exact date of a health appointment")
                plan.items[task] = CalendarItem(
                    kind: .reminder, title: base, notes: [details ? appointment.kind.name : nil, provider, appointment.plannedFor.map { String(localized: "Planned for: \($0.text)") }].compactMap { $0 }.joined(separator: "\n"),
                    when: appointment.plannedFor?.startDate.map { .day(Day.string($0, zone: appointment.plannedFor!.zone)) } ?? .none)
            }
        }
        if choices.reminders {
            for record in input.recommendations {
                guard case .recommendation(let advice) = record.body, [.open, .planned].contains(advice.status), let due = advice.due, let date = due.startDate else { continue }
                // The advice itself may name a condition, so it never goes in.
                plan.items["advice/\(record.id)"] = CalendarItem(
                    kind: .reminder, title: String(localized: "Health reminder"), notes: String(localized: "Open Anamnesis to see it."), when: .day(Day.string(date, zone: due.zone)))
            }
        }
        if choices.events, choices.doses {
            for time in Set(input.doses.map(\.plannedFor)) where Date(timestamp: time) >= today {
                plan.items["dose/\(time)"] = CalendarItem(kind: .event, title: String(localized: "Medicine time"), when: .time(Date(timestamp: time), minutes: 10, zone: zone))
            }
        }
        if choices.events, choices.checkIns {
            for time in Set(input.checkIns.map(\.plannedFor)) where Date(timestamp: time) >= today {
                plan.items["checkin/\(time)"] = CalendarItem(kind: .event, title: String(localized: "Health check-in"), when: .time(Date(timestamp: time), minutes: 10, zone: zone))
            }
        }
        return plan
    }

    /// Only what the user agreed to: preparation and questions. Never reasons, diagnoses or notes.
    private static func notes(_ appointment: Appointment) -> String {
        func part(_ title: String, _ lines: [String]) -> String? { lines.isEmpty ? nil : ([title] + lines.map { "• " + $0 }).joined(separator: "\n") }
        return [part(String(localized: "To prepare"), appointment.preparation), part(String(localized: "Questions to ask"), appointment.questions.map(\.question))].compactMap { $0 }.joined(separator: "\n\n")
    }
}
