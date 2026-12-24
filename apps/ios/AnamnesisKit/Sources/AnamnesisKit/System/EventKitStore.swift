import AnamnesisCore
@preconcurrency import EventKit
import Foundation

/// The phone's own calendar and Reminders app. No account or web service of ours is involved.
///
/// Making, reading and removing our own calendar needs full access: with "add only" access EventKit hides all calendars,
/// also the ones an app made. This type touches only the calendars it made.
/// `CalendarSync` is the only user and calls from one place at a time.
public final class EventKitStore: CalendarStoring, @unchecked Sendable {
    private let store = EKEventStore()
    public init() {}

    private func type(_ kind: CalendarKind) -> EKEntityType { kind == .event ? .event : .reminder }

    public func access(_ kind: CalendarKind) -> CalendarAccess {
        switch EKEventStore.authorizationStatus(for: type(kind)) {
        case .fullAccess: .allowed
        case .notDetermined: .notAsked
        default: .refused
        }
    }

    public func request(_ kind: CalendarKind) async -> Bool {
        let granted = await withCheckedContinuation { continuation in
            let done: @Sendable (Bool, (any Error)?) -> Void = { granted, _ in continuation.resume(returning: granted) }
            if kind == .event { store.requestFullAccessToEvents(completion: done) } else { store.requestFullAccessToReminders(completion: done) }
        }
        // What was read before the permission stays empty without this.
        store.reset()
        return granted
    }

    private var local: EKSource? { store.sources.first { $0.sourceType == .local } }
    private func account(_ kind: CalendarKind) -> EKSource? {
        let usual = kind == .event ? store.defaultCalendarForNewEvents : store.defaultCalendarForNewReminders()
        return usual?.source ?? store.sources.first { [.calDAV, .exchange, .mobileMe].contains($0.sourceType) }
    }

    public func place(_ kind: CalendarKind) -> CalendarPlace {
        if local != nil { return .local }
        return account(kind).map { .copied($0.title) } ?? .none
    }

    public func hasCalendar(_ id: String) -> Bool { store.calendar(withIdentifier: id) != nil }

    public func makeCalendar(_ kind: CalendarKind, copies: Bool) throws -> String {
        guard let source = local ?? (copies ? account(kind) : nil) else { throw Failure.noPlace }
        let calendar = EKCalendar(for: type(kind), eventStore: store)
        calendar.title = "Anamnesis"
        calendar.source = source
        try store.saveCalendar(calendar, commit: true)
        // iOS can accept a local calendar and hide it at once when every calendar is in iCloud.
        guard hasCalendar(calendar.calendarIdentifier) else { throw Failure.noPlace }
        return calendar.calendarIdentifier
    }

    public func removeCalendar(_ id: String) throws {
        guard let calendar = store.calendar(withIdentifier: id) else { return }
        try store.removeCalendar(calendar, commit: true)
    }

    public func item(_ id: String, _ kind: CalendarKind) -> StoredItem? {
        guard let found = store.calendarItem(withIdentifier: id) else { return nil }
        // Shows what another app or a sync changed since this object was read. False means it is gone.
        guard found.refresh() else { return nil }
        return stored(found)
    }

    public func similar(to item: CalendarItem, in calendar: String) -> [StoredItem] {
        // Reminders can only be listed asynchronously. One extra reminder after a crash is the lesser evil.
        guard item.kind == .event, let calendar = store.calendar(withIdentifier: calendar) else { return [] }
        let start: Date
        switch item.when {
        case .none: return []
        case .day(let day): guard let date = Day.date(day) else { return [] }; start = date
        case .time(let date, _, _): start = date
        }
        return store.events(matching: store.predicateForEvents(withStart: start.addingTimeInterval(-60), end: start.addingTimeInterval(86400), calendars: [calendar])).map(stored)
    }

    public func save(_ item: CalendarItem, id: String?, in calendar: String) throws -> String {
        guard let calendar = store.calendar(withIdentifier: calendar) else { throw Failure.noPlace }
        let old = id.flatMap { store.calendarItem(withIdentifier: $0) }
        switch item.kind {
        case .event:
            let event = old as? EKEvent ?? EKEvent(eventStore: store)
            event.calendar = calendar
            event.title = item.title
            event.notes = item.notes.isEmpty ? nil : item.notes
            event.location = item.place.isEmpty ? nil : item.place
            switch item.when {
            case .day(let day):
                guard let date = Day.date(day) else { throw Failure.noDate }
                event.isAllDay = true
                event.timeZone = nil
                event.startDate = date
                event.endDate = date
            case .time(let start, let minutes, let zone):
                event.isAllDay = false
                event.timeZone = zone
                event.startDate = start
                event.endDate = start.addingTimeInterval(Double(minutes) * 60)
            case .none: throw Failure.noDate
            }
            event.alarms = item.alerts.map(EKAlarm.init(relativeOffset:))
            try store.save(event, span: .thisEvent, commit: true)
            return event.calendarItemIdentifier
        case .reminder:
            let reminder = old as? EKReminder ?? EKReminder(eventStore: store)
            reminder.calendar = calendar
            reminder.title = item.title
            reminder.notes = item.notes.isEmpty ? nil : item.notes
            if case .day(let day) = item.when {
                let parts = day.split(separator: "-").compactMap { Int($0) }
                guard parts.count == 3 else { throw Failure.noDate }
                reminder.dueDateComponents = DateComponents(calendar: Calendar(identifier: .gregorian), year: parts[0], month: parts[1], day: parts[2])
            } else { reminder.dueDateComponents = nil }
            try store.save(reminder, commit: true)
            return reminder.calendarItemIdentifier
        }
    }

    public func findList() -> String? {
        store.calendars(for: .reminder).first { $0.title == "Anamnesis" && $0.allowsContentModifications }?.calendarIdentifier
    }

    public func reminders(in list: String) async -> [StoredReminder] {
        guard let calendar = store.calendar(withIdentifier: list) else { return [] }
        let predicate = store.predicateForIncompleteReminders(withDueDateStarting: nil, ending: nil, calendars: [calendar])
        return await withCheckedContinuation { continuation in
            store.fetchReminders(matching: predicate) { found in
                continuation.resume(returning: (found ?? []).map { StoredReminder(id: $0.calendarItemIdentifier, title: $0.title ?? "", notes: $0.notes ?? "", shared: $0.calendarItemExternalIdentifier ?? $0.calendarItemIdentifier, day: $0.dueDateComponents.flatMap { Calendar(identifier: .gregorian).date(from: $0) }.map { Day.string($0) }) })
            }
        }
    }

    public func move(_ id: String, to day: String) throws {
        let date = day.split(separator: "-").compactMap { Int($0) }
        guard let reminder = store.calendarItem(withIdentifier: id) as? EKReminder, var due = reminder.dueDateComponents, date.count == 3 else { return }
        due.calendar = Calendar(identifier: .gregorian)
        (due.year, due.month, due.day) = (date[0], date[1], date[2])
        reminder.dueDateComponents = due
        try store.save(reminder, commit: true)
    }

    public func save(_ item: MedicineReminder, notes: String, day: String, id: String?, in list: String) throws {
        guard let calendar = store.calendar(withIdentifier: list) else { throw Failure.noPlace }
        let date = day.split(separator: "-").compactMap { Int($0) }, time = item.time.split(separator: ":").compactMap { Int($0) }
        guard date.count == 3, time.count == 2 else { throw Failure.noDate }
        let reminder = id.flatMap { store.calendarItem(withIdentifier: $0) as? EKReminder } ?? EKReminder(eventStore: store)
        reminder.calendar = calendar
        reminder.title = item.title
        reminder.notes = notes
        // No time zone: eight o'clock stays eight o'clock on a journey.
        reminder.timeZone = nil
        reminder.dueDateComponents = DateComponents(calendar: Calendar(identifier: .gregorian), year: date[0], month: date[1], day: date[2], hour: time[0], minute: time[1])
        reminder.alarms = [EKAlarm(relativeOffset: 0)]
        let end = item.last.flatMap { Day.date($0) }.map { EKRecurrenceEnd(end: $0.addingTimeInterval(86399)) }
        reminder.recurrenceRules = switch item.rule {
        case .once: nil
        case .days(let every): [EKRecurrenceRule(recurrenceWith: .daily, interval: every, end: end)]
        case .weekly(let days): [EKRecurrenceRule(recurrenceWith: .weekly, interval: 1, daysOfTheWeek: days.map { EKRecurrenceDayOfWeek($0.eventKit) }, daysOfTheMonth: nil, monthsOfTheYear: nil, weeksOfTheYear: nil, daysOfTheYear: nil, setPositions: nil, end: end)]
        }
        try store.save(reminder, commit: true)
    }

    public func remove(_ id: String, _ kind: CalendarKind) throws {
        switch store.calendarItem(withIdentifier: id) {
        case let event as EKEvent: try store.remove(event, span: .futureEvents, commit: true)
        case let reminder as EKReminder: try store.remove(reminder, commit: true)
        default: break
        }
    }

    private func stored(_ found: EKCalendarItem) -> StoredItem {
        var when = CalendarItem.When.none, isCompleted = false
        if let event = found as? EKEvent {
            if event.isAllDay { when = .day(Day.string(event.startDate)) } else {
                when = .time(event.startDate, minutes: Int(event.endDate.timeIntervalSince(event.startDate) / 60), zone: event.timeZone ?? .current)
            }
        } else if let reminder = found as? EKReminder {
            isCompleted = reminder.isCompleted
            if let due = reminder.dueDateComponents, let date = Day.calendar(.current).date(from: DateComponents(year: due.year, month: due.month, day: due.day)) { when = .day(Day.string(date)) }
        }
        return StoredItem(
            id: found.calendarItemIdentifier,
            item: CalendarItem(kind: found is EKReminder ? .reminder : .event, title: found.title ?? "", notes: found.notes ?? "", place: found.location ?? "", when: when),
            isCompleted: isCompleted)
    }

    enum Failure: Error { case noPlace, noDate }
}

private extension Weekday {
    var eventKit: EKWeekday {
        switch self {
        case .monday: .monday
        case .tuesday: .tuesday
        case .wednesday: .wednesday
        case .thursday: .thursday
        case .friday: .friday
        case .saturday: .saturday
        case .sunday: .sunday
        }
    }
}
