import AnamnesisCore
import Foundation

/// Chart data for one symptom. A day without an entry leaves a gap: it is not zero and is never filled in.
struct SymptomSeries: Equatable, Sendable {
    struct Point: Equatable, Sendable, Identifiable {
        var id: String
        var date: Date
        var severity: Int
    }
    struct DayPoint: Equatable, Sendable, Identifiable {
        /// Start of the day.
        var date: Date
        var highest: Int
        /// Days that follow each other share a run and are joined by a line.
        var run: Int
        var id: Date { date }
    }
    struct Change: Equatable, Sendable, Identifiable {
        var id: String
        var date: Date
        var medicine: String
        var text: String
    }

    var points: [Point] = []
    var days: [DayPoint] = []
    var changes: [Change] = []
    /// Entries that count events but have no severity, or no exact day, cannot be drawn.
    var notDrawn = 0

    static func make(symptom: String, entries: [Record], courses: [CourseView], from: Date, to: Date, zone: TimeZone = .current) -> SymptomSeries {
        var series = SymptomSeries()
        let calendar = Day.calendar(zone)
        let first = calendar.startOfDay(for: from)
        let end = Day.adding(1, to: calendar.startOfDay(for: to), zone: zone)
        for record in entries {
            guard case .symptomEntry(let entry) = record.body, entry.symptom == symptom else { continue }
            guard let date = entry.happenedAt.startDate else { series.notDrawn += 1; continue }
            guard date >= first, date < end else { continue }
            guard let severity = entry.severity, [.minute, .day].contains(entry.happenedAt.precision) else { series.notDrawn += 1; continue }
            series.points.append(Point(id: record.envelope.id, date: date, severity: Int(severity)))
        }
        series.points.sort { $0.date < $1.date }

        let byDay = Dictionary(grouping: series.points) { calendar.startOfDay(for: $0.date) }
        var run = 0
        for day in byDay.keys.sorted() {
            if let previous = series.days.last, Day.between(previous.date, day, zone: zone) > 1 { run += 1 }
            series.days.append(DayPoint(date: day, highest: byDay[day]!.map(\.severity).max()!, run: run))
        }

        for course in courses {
            for record in course.history {
                guard case .regimen(let regimen) = record.body, let date = regimen.effectiveFrom.startDate, date >= first, date < end,
                      [.minute, .day].contains(regimen.effectiveFrom.precision) else { continue }
                series.changes.append(Change(id: record.envelope.id, date: date, medicine: course.course.title, text: record.title))
            }
        }
        series.changes.sort { $0.date < $1.date }
        return series
    }
}
