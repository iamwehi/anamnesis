import AnamnesisCore
import AnamnesisGlance
import Foundation

public struct Reminder: Equatable, Sendable, Identifiable {
    public var id: String
    public var date: Date
    public var title: String
    public var body: String
    /// The doses its buttons act on.
    public var doses: [DoseKey] = []
}

public struct ReminderChoices: Equatable, Sendable {
    public var doses = false
    public var checkIns = false
    public var appointments = false
    /// Off by default: a lock screen can be read by anyone nearby.
    public var showNames = false
    public init(doses: Bool = false, checkIns: Bool = false, appointments: Bool = false, showNames: Bool = false) {
        self.doses = doses
        self.checkIns = checkIns
        self.appointments = appointments
        self.showNames = showNames
    }
    var any: Bool { doses || checkIns || appointments }
}

public enum ReminderPlan {
    /// iOS keeps only the 64 soonest local notifications of an app and drops the rest without a warning.
    static let systemLimit = 64
    static let daysAhead = 14

    struct Input: Sendable {
        var doses: [PlannedDose] = []
        /// Version of each regimen, for the buttons.
        var versions: [String: String] = [:]
        var checkIns: [CheckIn] = []
        var appointments: [Record] = []
    }

    /// Reminders after `now`, soonest first. When they do not all fit, or the plan ends, the last one asks the
    /// user to open the app, because reminders are only planned while the app is open.
    static func make(_ input: Input, choices: ReminderChoices, now: Date, zone: TimeZone = .current, limit: Int = systemLimit) -> [Reminder] {
        var result: [Reminder] = []
        if choices.doses {
            let waiting = input.doses.filter { $0.state == .upcoming && Date(timestamp: $0.plannedFor) > now }
            for (time, doses) in Dictionary(grouping: waiting, by: \.plannedFor) {
                let names = doses.map { [$0.name, $0.dose?.text].compactMap { $0 }.joined(separator: " ") }.sorted()
                result.append(Reminder(
                    id: "dose-\(time)", date: Date(timestamp: time), title: String(localized: "Medicine reminder"),
                    body: choices.showNames ? names.formatted(.list(type: .and)) : String(localized: "Open Anamnesis to see what is planned."),
                    doses: doses.compactMap { dose in input.versions[dose.regimen].map { DoseKey(course: dose.course, regimen: dose.regimen, version: $0, planned: dose.plannedFor) } }.sorted { $0.text < $1.text }))
            }
        }
        if choices.checkIns {
            for checkIn in input.checkIns where !checkIn.logged && Date(timestamp: checkIn.plannedFor) > now {
                result.append(Reminder(
                    id: "checkin-\(checkIn.symptom)-\(checkIn.plannedFor)", date: Date(timestamp: checkIn.plannedFor), title: String(localized: "Check-in"),
                    body: choices.showNames ? String(localized: "How is this today: \(checkIn.name)?") : String(localized: "Open Anamnesis to log how you feel.")))
            }
        }
        if choices.appointments {
            for record in input.appointments {
                guard case .appointment(let appointment) = record.body, appointment.status == .booked,
                      let planned = appointment.plannedFor, let start = planned.startDate else { continue }
                let times: [Date]
                switch planned.precision {
                case .minute: times = [Day.adding(-1, to: start, zone: planned.zone), start.addingTimeInterval(-2 * 3600)]
                case .day: times = [Day.date(Day.adding(-1, to: start, zone: planned.zone), at: "18:00", zone: planned.zone)].compactMap { $0 }
                default: times = [] // "In March" has no moment to remind about.
                }
                for time in times where time > now {
                    result.append(Reminder(
                        id: "appointment-\(record.envelope.id)-\(time.timestamp)", date: time, title: String(localized: "Upcoming appointment"),
                        body: choices.showNames ? "\(appointment.kind.name), \(planned.text)" : String(localized: "Open Anamnesis for the details.")))
                }
            }
        }
        result.sort { ($0.date, $0.id) < ($1.date, $1.id) }
        guard choices.doses || choices.checkIns, let last = result.last else { return Array(result.prefix(limit)) }
        // The final slot is the prompt to come back.
        let fits = result.count < limit
        var kept = Array(result.prefix(limit - 1))
        let horizon = Day.date(Day.adding(daysAhead - 1, to: now, zone: zone), at: "20:00", zone: zone) ?? last.date
        let end = fits ? max(horizon, last.date) : kept.last?.date ?? last.date
        kept.append(Reminder(
            id: "renew", date: end.addingTimeInterval(60), title: String(localized: "Reminders are about to stop"),
            body: String(localized: "Open Anamnesis to keep them going.")))
        return kept
    }
}
