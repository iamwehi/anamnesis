import Foundation

/// What the widget may show, and nothing else. The app writes it; the widget never opens the record itself.
/// This module knows nothing of the Rust core or the Keychain, so a widget extension cannot reach them.
public struct GlanceSnapshot: Codable, Equatable, Sendable {
    public struct Appointment: Codable, Equatable, Sendable {
        /// Nil when names are hidden. The file does not contain them then either.
        public var title: String?
        public var when: String
        public var until: Date
        public var place: String?
        public init(title: String?, when: String, until: Date, place: String?) {
            self.title = title
            self.when = when
            self.until = until
            self.place = place
        }
    }

    public var made: Date
    public var zone: String
    /// By date.
    public var appointments: [Appointment]

    public init(made: Date, zone: String, appointments: [Appointment]) {
        self.made = made
        self.zone = zone
        self.appointments = appointments
    }

    /// Later the appointment may have changed on another phone, so the widget no longer shows it.
    public static let life: TimeInterval = 7 * 86400
    private var end: Date { made.addingTimeInterval(Self.life) }

    /// False when it is too old, when the clock was moved back, or after travel to another time zone.
    public func isCurrent(at now: Date, zone current: TimeZone = .current) -> Bool {
        // Another name for the same clock is fine.
        let same = zone == current.identifier || TimeZone(identifier: zone).map { a in [now, end].allSatisfy { a.secondsFromGMT(for: $0) == current.secondsFromGMT(for: $0) } } ?? false
        return same && now < end && now > made.addingTimeInterval(-3600)
    }

    public func appointment(at now: Date) -> Appointment? { appointments.first { $0.until > now } }

    /// Moments at which the widget looks different.
    public func changes(after now: Date) -> [Date] { [now] + Set((appointments.map(\.until) + [end]).filter { $0 > now && $0 <= end }).sorted() }

    /// Invented. For the widget gallery and placeholders, which must never show real data.
    public static func sample(now: Date = .now, zone: TimeZone = .current) -> GlanceSnapshot {
        GlanceSnapshot(made: now, zone: zone.identifier, appointments: [Appointment(title: "Follow-up", when: "3 May 2030 at 10:00", until: .distantFuture, place: "Example clinic")])
    }
}
