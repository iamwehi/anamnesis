import AnamnesisCore
import AnamnesisGlance
import Foundation

/// Fills the widget.
enum Glances {
    static func snapshot(_ core: any HealthCore, showsNames: Bool, now: Date = .now, zone: TimeZone = .current) async throws -> GlanceSnapshot {
        var appointments: [(Date, GlanceSnapshot.Appointment)] = []
        for record in try await core.list(kind: .appointment) {
            guard case .appointment(let appointment) = record.body, appointment.status == .booked, let planned = appointment.plannedFor, let start = planned.startDate else { continue }
            let calendar = Day.calendar(planned.zone)
            let until = switch planned.precision {
            case .minute: start.addingTimeInterval(3600)
            case .month: calendar.date(byAdding: .month, value: 1, to: start) ?? start
            case .season: calendar.date(byAdding: .month, value: 3, to: start) ?? start
            case .year: calendar.date(byAdding: .year, value: 1, to: start) ?? start
            case .day, .unknown: calendar.date(byAdding: .day, value: 1, to: start) ?? start
            }
            guard until > now else { continue }
            var place: String?
            if showsNames, let provider = appointment.provider { place = try await core.get(id: provider)?.title }
            appointments.append((start, .init(title: showsNames ? appointment.kind.name : nil, when: planned.text, until: until, place: place)))
        }
        return GlanceSnapshot(made: now, zone: zone.identifier, appointments: appointments.sorted { $0.0 < $1.0 }.prefix(5).map(\.1))
    }
}
