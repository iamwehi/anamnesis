import AnamnesisCore
import AnamnesisGlance
import Foundation

/// Fills the widgets and writes their taps into the record.
enum Glances {
    static func snapshot(_ core: any HealthCore, showsNames: Bool, now: Date = .now, zone: TimeZone = .current) async throws -> GlanceSnapshot {
        let today = Day.calendar(zone).startOfDay(for: now)
        var doses: [GlanceSnapshot.Dose] = [], versions: [String: String] = [:]
        for offset in 0..<GlanceSnapshot.days {
            let day = Day.string(Day.adding(offset, to: today, zone: zone), zone: zone)
            let planned = try await core.dosesForDay(day: day, timeZone: zone.identifier, now: now.timestamp)
            versions.merge(try await regimenVersions(core, planned, known: versions)) { _, new in new }
            for dose in planned {
                guard let version = versions[dose.regimen] else { continue }
                let state: GlanceSnapshot.DoseState = switch dose.state {
                case .upcoming, .notLogged: .open
                case .taken: .taken
                case .partlyTaken: .partlyTaken
                case .skipped: .skipped
                }
                doses.append(.init(
                    key: DoseKey(course: dose.course, regimen: dose.regimen, version: version, planned: dose.plannedFor), name: showsNames ? dose.name : nil,
                    amount: showsNames ? dose.dose?.text : nil, time: Date(timestamp: dose.plannedFor), approximate: dose.approximate, state: state))
            }
        }

        let entries = try await core.list(kind: .symptomEntry)
        var symptoms: [GlanceSnapshot.Symptom] = []
        for record in try await core.list(kind: .symptom) {
            guard case .symptom(let symptom) = record.body, symptom.ended == nil else { continue }
            let last = entries.compactMap { entry -> (Date, UInt8?)? in
                guard case .symptomEntry(let body) = entry.body, body.symptom == record.id, body.happenedAt.precision == .minute, let date = body.happenedAt.startDate, date <= now else { return nil }
                return (date, body.severity)
            }.max { $0.0 < $1.0 }
            symptoms.append(.init(id: record.id, name: showsNames ? symptom.name.text : nil, number: symptoms.count + 1, loggedAt: last?.0, severity: last?.1.map(Int.init)))
        }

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
            appointments.append((start, .init(
                id: record.id, title: showsNames ? appointment.kind.name : nil, when: planned.text, until: until, place: place, prepare: showsNames ? appointment.preparation : [])))
        }
        return GlanceSnapshot(
            made: now, zone: zone.identifier, until: Day.adding(GlanceSnapshot.days, to: today, zone: zone), showsNames: showsNames, doses: doses, symptoms: symptoms,
            appointments: appointments.sorted { $0.0 < $1.0 }.prefix(5).map(\.1))
    }

    static func regimenVersions(_ core: any HealthCore, _ doses: [PlannedDose], known: [String: String] = [:]) async throws -> [String: String] {
        var versions = known
        for id in Set(doses.map(\.regimen)) where versions[id] == nil { versions[id] = try await core.get(id: id)?.envelope.versionId }
        return versions
    }

    enum Outcome: Equatable { case done, planChanged }

    /// The shared path for widgets and notifications. It reads the record again before each write, so a second tap,
    /// a second device or a repeat after a crash finds the dose already logged and adds nothing.
    static func apply(_ action: GlanceAction, to core: any HealthCore, zone: TimeZone = .current) async throws -> Outcome {
        switch action.kind {
        case .take(let keys): return try await log(keys, .taken, action, core, zone)
        case .skip(let keys): return try await log(keys, .skipped, action, core, zone)
        case .symptom(let id, let severity):
            guard let record = try await core.get(id: id), case .symptom(let symptom) = record.body, symptom.ended == nil, (0...10).contains(severity) else { return .planChanged }
            let isLogged = try await core.list(kind: .symptomEntry).contains {
                guard case .symptomEntry(let entry) = $0.body, entry.symptom == id, entry.happenedAt.precision == .minute, let date = entry.happenedAt.startDate else { return false }
                // Entries keep minutes, not seconds.
                return abs(date.timeIntervalSince(action.at)) < 120
            }
            guard !isLogged else { return .done }
            let entry = SymptomEntry(symptom: id, happenedAt: .minute(action.at, zone: zone), severity: UInt8(severity), count: nil, triggers: [], related: [])
            _ = try await core.create(draft: Draft(.symptomEntry(value: entry), collection: record.envelope.collection))
            return .done
        }
    }

    private static func log(_ keys: [DoseKey], _ status: IntakeStatus, _ action: GlanceAction, _ core: any HealthCore, _ zone: TimeZone) async throws -> Outcome {
        var outcome = Outcome.done
        for key in keys {
            let day = Day.string(Date(timestamp: key.planned), zone: zone)
            let dose = try await core.dosesForDay(day: day, timeZone: zone.identifier, now: action.at.timestamp).first { $0.regimen == key.regimen && $0.plannedFor == key.planned }
            // The user agreed to what was on the screen. Other instructions need another look.
            guard let dose, try await core.get(id: key.regimen)?.envelope.versionId == key.version else { outcome = .planChanged; continue }
            if dose.intake == nil { try await core.log(dose, status: status, amount: dose.dose, at: action.at) }
        }
        return outcome
    }

    /// Worth another try later, unlike a record the core will never accept.
    static func isTemporary(_ error: any Error) -> Bool {
        switch error {
        case AppError.StorageUnavailable, AppError.Offline, AppError.SignedOut, is CancellationError, is SecureStoreError: true
        default: false
        }
    }
}
