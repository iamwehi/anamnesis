import Foundation

/// What the widgets may show, and nothing else. The app writes it; the widgets never open the record itself.
/// This module knows nothing of the Rust core or the Keychain, so a widget extension cannot reach them.
public struct GlanceSnapshot: Codable, Equatable, Sendable {
    public enum DoseState: String, Codable, Sendable {
        case open, taken, partlyTaken, skipped
        /// Tapped in the widget, and not in the record yet.
        case waiting
    }

    public struct Dose: Codable, Equatable, Sendable, Identifiable {
        public var key: DoseKey
        /// Nil when names are hidden. The file does not contain them then either.
        public var name: String?
        /// Nil also when nobody noted the dose.
        public var amount: String?
        public var time: Date
        public var approximate: Bool
        public var state: DoseState
        public var id: String { key.text }
        public init(key: DoseKey, name: String?, amount: String?, time: Date, approximate: Bool = false, state: DoseState = .open) {
            self.key = key
            self.name = name
            self.amount = amount
            self.time = time
            self.approximate = approximate
            self.state = state
        }
    }

    public struct Symptom: Codable, Equatable, Sendable, Identifiable {
        public var id: String
        public var name: String?
        /// Tells symptoms apart while names are hidden.
        public var number: Int
        public var loggedAt: Date?
        public var severity: Int?
        public var isWaiting: Bool
        public init(id: String, name: String?, number: Int, loggedAt: Date? = nil, severity: Int? = nil, isWaiting: Bool = false) {
            self.id = id
            self.name = name
            self.number = number
            self.loggedAt = loggedAt
            self.severity = severity
            self.isWaiting = isWaiting
        }

        /// Hides the buttons for a while after an entry, so a second tap cannot log it twice.
        public static let pause: TimeInterval = 600
        public func justLogged(at now: Date) -> Bool { loggedAt.map { (0..<Self.pause).contains(now.timeIntervalSince($0)) } ?? false }
    }

    public struct Appointment: Codable, Equatable, Sendable, Identifiable {
        public var id: String
        public var title: String?
        /// Says no more than is known, for example "March 2026".
        public var when: String
        /// It is no longer the next one after this.
        public var until: Date
        public var place: String?
        public var prepare: [String]
        public init(id: String, title: String?, when: String, until: Date, place: String?, prepare: [String]) {
            self.id = id
            self.title = title
            self.when = when
            self.until = until
            self.place = place
            self.prepare = prepare
        }
    }

    public var made: Date
    public var zone: String
    /// Start of the first day that is not covered.
    public var until: Date
    public var showsNames: Bool
    public var doses: [Dose]
    public var symptoms: [Symptom]
    public var appointments: [Appointment]

    public init(made: Date, zone: String, until: Date, showsNames: Bool, doses: [Dose], symptoms: [Symptom], appointments: [Appointment]) {
        self.made = made
        self.zone = zone
        self.until = until
        self.showsNames = showsNames
        self.doses = doses
        self.symptoms = symptoms
        self.appointments = appointments
    }

    /// Today and tomorrow. Later the plan may have changed on another device, so the widget asks to open the app.
    public static let days = 2

    /// False when it is too old, when the clock was moved back, or after travel to another time zone.
    public func isCurrent(at now: Date, zone: TimeZone = .current) -> Bool {
        isGlanceCurrent(made: made, until: until, zone: self.zone, at: now, in: zone)
    }

    /// Only this day's doses, so yesterday's can never look like today's.
    public func doses(on now: Date, zone: TimeZone = .current) -> [Dose] {
        doses.filter { isSameDay($0.time, now, zone) }.sorted { ($0.time, $0.id) < ($1.time, $1.id) }
    }

    /// The dose to act on now: one that is due or coming, and only then one from earlier today.
    public func next(at now: Date, zone: TimeZone = .current) -> Dose? {
        let open = doses(on: now, zone: zone).filter { $0.state == .open }
        return open.first { $0.time > now.addingTimeInterval(-2 * 3600) } ?? open.first
    }

    public func appointment(at now: Date) -> Appointment? { appointments.first { $0.until > now } }

    /// Shows taps that the app could not write yet.
    public func adding(_ actions: [GlanceAction]) -> GlanceSnapshot {
        var result = self
        for action in actions {
            switch action.kind {
            case .take(let keys), .skip(let keys):
                for index in result.doses.indices where keys.contains(result.doses[index].key) && result.doses[index].state == .open { result.doses[index].state = .waiting }
            case .symptom(let id, let severity):
                guard let index = result.symptoms.firstIndex(where: { $0.id == id }) else { continue }
                result.symptoms[index].loggedAt = action.at
                result.symptoms[index].severity = severity
                result.symptoms[index].isWaiting = true
            }
        }
        return result
    }

    /// Moments at which the widget looks different: each dose, midnight, the end, and when a symptom can be logged again.
    public func changes(after now: Date, zone: TimeZone = .current) -> [Date] {
        var moments = [until] + doses.map(\.time) + doses.map { $0.time.addingTimeInterval(2 * 3600) } + appointments.map(\.until)
        moments += symptoms.compactMap { $0.loggedAt?.addingTimeInterval(Symptom.pause) }
        moments += midnights(from: now, to: until, zone)
        return [now] + Set(moments.filter { $0 > now && $0 <= until }).sorted()
    }

    /// Invented. For the widget gallery and placeholders, which must never show real data.
    public static func sample(now: Date = .now, zone: TimeZone = .current) -> GlanceSnapshot {
        let calendar = gregorian(zone), day = calendar.startOfDay(for: now)
        func at(_ hour: Int) -> Date { calendar.date(bySettingHour: hour, minute: 0, second: 0, of: day) ?? day }
        func key(_ number: Int) -> DoseKey { DoseKey(course: "sample", regimen: "sample\(number)", version: "sample", planned: Int64(number)) }
        return GlanceSnapshot(
            made: now, zone: zone.identifier, until: calendar.date(byAdding: .day, value: days, to: day) ?? now, showsNames: true,
            doses: [
                Dose(key: key(1), name: "Medicine A", amount: "10 mg", time: at(8), state: .taken),
                Dose(key: key(2), name: "Medicine C", amount: nil, time: at(12), approximate: true),
                Dose(key: key(3), name: "Medicine A", amount: "10 mg", time: at(20)),
            ],
            symptoms: [Symptom(id: "sample", name: "Dizziness", number: 1)],
            appointments: [Appointment(id: "sample", title: "Follow-up", when: "3 May 2030 at 10:00", until: .distantFuture, place: "Example clinic", prepare: ["Bring the list of medicines"])])
    }
}

/// For the Lock Screen, which the system draws while the phone is locked: open doses by time, and no names.
public struct LockSnapshot: Codable, Equatable, Sendable {
    public var made: Date
    public var zone: String
    public var until: Date
    public var open: [Date]
    /// False when nothing at all is planned, so "all done" is not said for an empty list.
    public var planned: [Date]

    public init(made: Date, zone: String, until: Date, open: [Date], planned: [Date]) {
        self.made = made
        self.zone = zone
        self.until = until
        self.open = open
        self.planned = planned
    }

    public init(_ snapshot: GlanceSnapshot) {
        self.init(made: snapshot.made, zone: snapshot.zone, until: snapshot.until, open: snapshot.doses.filter { $0.state == .open }.map(\.time).sorted(), planned: snapshot.doses.map(\.time).sorted())
    }

    public func isCurrent(at now: Date, zone: TimeZone = .current) -> Bool { isGlanceCurrent(made: made, until: until, zone: self.zone, at: now, in: zone) }
    public func left(on now: Date, zone: TimeZone = .current) -> [Date] { open.filter { isSameDay($0, now, zone) } }
    public func hasPlan(on now: Date, zone: TimeZone = .current) -> Bool { planned.contains { isSameDay($0, now, zone) } }
    /// Nil when the rest of today's doses are already due.
    public func next(at now: Date, zone: TimeZone = .current) -> Date? { left(on: now, zone: zone).first { $0 >= now } }
    public func changes(after now: Date, zone: TimeZone = .current) -> [Date] {
        [now] + Set((open.map { $0.addingTimeInterval(60) } + midnights(from: now, to: until, zone) + [until]).filter { $0 > now && $0 <= until }).sorted()
    }

    public static func sample(now: Date = .now) -> LockSnapshot { LockSnapshot(.sample(now: now)) }
}

/// One planned dose, exactly as the user saw it. `version` is the version of its instructions.
public struct DoseKey: Codable, Hashable, Sendable {
    public var course: String
    public var regimen: String
    public var version: String
    public var planned: Int64

    public init(course: String, regimen: String, version: String, planned: Int64) {
        self.course = course
        self.regimen = regimen
        self.version = version
        self.planned = planned
    }

    /// For notification and intent parameters, which hold only simple values.
    public var text: String { [course, regimen, version, String(planned)].joined(separator: "|") }
    public init?(_ text: String) {
        let parts = text.split(separator: "|", omittingEmptySubsequences: false).map(String.init)
        guard parts.count == 4, let planned = Int64(parts[3]) else { return nil }
        self.init(course: parts[0], regimen: parts[1], version: parts[2], planned: planned)
    }
}

/// A tap in a widget or on a notification. `at` is the time of the tap, whenever it reaches the record.
public struct GlanceAction: Codable, Equatable, Sendable, Identifiable {
    public enum Kind: Codable, Equatable, Sendable {
        case take([DoseKey])
        case skip([DoseKey])
        case symptom(String, Int)
    }
    public var id: UUID
    public var at: Date
    public var kind: Kind
    public init(_ kind: Kind, at: Date = .now, id: UUID = UUID()) {
        self.id = id
        self.at = at
        self.kind = kind
    }
}

private func gregorian(_ zone: TimeZone) -> Calendar {
    var calendar = Calendar(identifier: .gregorian)
    calendar.timeZone = zone
    return calendar
}
private func isSameDay(_ a: Date, _ b: Date, _ zone: TimeZone) -> Bool { gregorian(zone).isDate(a, inSameDayAs: b) }
private func isGlanceCurrent(made: Date, until: Date, zone: String, at now: Date, in current: TimeZone) -> Bool {
    // Another name for the same clock is fine.
    let same = zone == current.identifier || TimeZone(identifier: zone).map { a in [now, until].allSatisfy { a.secondsFromGMT(for: $0) == current.secondsFromGMT(for: $0) } } ?? false
    return same && now < until && now > made.addingTimeInterval(-3600)
}
private func midnights(from now: Date, to end: Date, _ zone: TimeZone) -> [Date] {
    let calendar = gregorian(zone)
    var result: [Date] = [], day = calendar.startOfDay(for: now)
    while let next = calendar.date(byAdding: .day, value: 1, to: day), next <= end, result.count < 10 { result.append(next); day = next }
    return result
}
