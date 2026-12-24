#if DEMO || SWIFT_PACKAGE
import AnamnesisKit
import Foundation

/// A calendar in memory, for previews and tests. The test plays the user: it can refuse, edit, delete and withdraw.
public final class DemoCalendar: CalendarStoring, @unchecked Sendable {
    private let lock = NSRecursiveLock()
    private var accesses: [CalendarKind: CalendarAccess] = [:]
    private var calendars: [String: (kind: CalendarKind, items: [String: StoredItem])] = [:]
    private var medicines: [String: [String: Alarm]] = [:]
    private var next = 0
    private var writeCount = 0
    private let where_: CalendarPlace
    private let grants: Bool

    public init(place: CalendarPlace = .local, grants: Bool = true) {
        where_ = place
        self.grants = grants
    }

    public struct Broken: Error {}

    public func access(_ kind: CalendarKind) -> CalendarAccess { lock.withLock { accesses[kind] ?? .notAsked } }
    public func request(_ kind: CalendarKind) async -> Bool { lock.withLock { if accesses[kind] == nil { accesses[kind] = grants ? .allowed : .refused }; return accesses[kind] == .allowed } }
    public func place(_ kind: CalendarKind) -> CalendarPlace { where_ }
    public func hasCalendar(_ id: String) -> Bool { lock.withLock { calendars[id] != nil } }
    public func makeCalendar(_ kind: CalendarKind, copies: Bool) throws -> String {
        try lock.withLock {
            guard where_ == .local || copies else { throw Broken() }
            next += 1
            calendars["calendar\(next)"] = (kind, [:])
            return "calendar\(next)"
        }
    }
    public func removeCalendar(_ id: String) throws { lock.withLock { calendars[id] = nil; medicines[id] = nil } }
    public func item(_ id: String, _ kind: CalendarKind) -> StoredItem? { lock.withLock { calendars.values.lazy.compactMap { $0.items[id] }.first } }
    public func similar(to item: CalendarItem, in calendar: String) -> [StoredItem] { lock.withLock { Array((calendars[calendar]?.items ?? [:]).values) } }
    public func save(_ item: CalendarItem, id: String?, in calendar: String) throws -> String {
        try lock.withLock {
            guard calendars[calendar] != nil else { throw Broken() }
            next += 1
            writeCount += 1
            let id = id ?? "item\(next)"
            calendars[calendar]!.items[id] = StoredItem(id: id, item: item)
            return id
        }
    }
    public func remove(_ id: String, _ kind: CalendarKind) throws { lock.withLock { writeCount += 1; for key in calendars.keys { calendars[key]!.items[id] = nil }; for key in medicines.keys { medicines[key]![id] = nil } } }

    public func findList() -> String? { lock.withLock { calendars.first { $0.value.kind == .reminder }?.key } }
    public func reminders(in list: String) async -> [StoredReminder] { lock.withLock { (medicines[list] ?? [:]).values.sorted { $0.id < $1.id }.map { StoredReminder(id: $0.id, title: $0.title, notes: $0.notes, shared: $0.id, day: $0.day) } } }
    public func save(_ reminder: MedicineReminder, notes: String, day: String, id: String?, in list: String) throws {
        try lock.withLock {
            guard calendars[list] != nil else { throw Broken() }
            next += 1
            writeCount += 1
            let id = id ?? "item\(next)"
            medicines[list, default: [:]][id] = Alarm(id: id, title: reminder.title, notes: notes, time: reminder.time, day: day)
        }
    }

    public func move(_ id: String, to day: String) throws {
        lock.withLock { writeCount += 1 }
        editAlarm(id) { $0.day = day }
    }

    public struct Alarm: Equatable, Sendable { public var id, title, notes, time, day: String }
    /// What the Reminders app shows of the medicines.
    public var alarms: [Alarm] { lock.withLock { medicines.values.flatMap(\.values).sorted { ($0.title, $0.time, $0.id) < ($1.title, $1.time, $1.id) } } }
    public func editAlarm(_ id: String, _ change: (inout Alarm) -> Void) { lock.withLock { for key in medicines.keys { if var item = medicines[key]![id] { change(&item); medicines[key]![id] = item } } } }
    public func deleteAlarm(_ id: String) { lock.withLock { for key in medicines.keys { medicines[key]![id] = nil } } }
    /// As when iCloud brings back something from another phone.
    public func putBack(_ alarm: Alarm) { lock.withLock { if let list = findList() { medicines[list, default: [:]][alarm.id] = alarm } } }

    // What the user does

    public var items: [StoredItem] { lock.withLock { calendars.values.flatMap(\.items.values).sorted { ($0.item.when.start, $0.id) < ($1.item.when.start, $1.id) } } }
    public var calendarCount: Int { lock.withLock { calendars.count } }
    /// Every save and removal.
    public var writes: Int { lock.withLock { writeCount } }
    public func set(_ access: CalendarAccess, for kind: CalendarKind) { lock.withLock { accesses[kind] = access } }
    public func edit(_ id: String, _ change: (inout StoredItem) -> Void) {
        lock.withLock { for key in calendars.keys { if var item = calendars[key]!.items[id] { change(&item); calendars[key]!.items[id] = item } } }
    }
    public func deleteByHand(_ id: String) { lock.withLock { for key in calendars.keys { calendars[key]!.items[id] = nil } } }
    public func deleteCalendarByHand() { lock.withLock { calendars = [:]; medicines = [:] } }
}

private extension CalendarItem.When {
    var start: String {
        switch self {
        case .none: ""
        case .day(let day): day
        case .time(let date, _, _): Day.string(date) + "T"
        }
    }
}
#endif
