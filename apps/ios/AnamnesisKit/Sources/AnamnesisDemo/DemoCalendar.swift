#if DEMO || SWIFT_PACKAGE
import AnamnesisKit
import Foundation

/// A calendar in memory, for previews and tests. The test plays the user: it can refuse, edit, delete and withdraw.
public final class DemoCalendar: CalendarStoring, @unchecked Sendable {
    private let lock = NSRecursiveLock()
    private var accesses: [CalendarKind: CalendarAccess] = [:]
    private var calendars: [String: (kind: CalendarKind, items: [String: StoredItem])] = [:]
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
    public func removeCalendar(_ id: String) throws { lock.withLock { calendars[id] = nil } }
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
    public func remove(_ id: String, _ kind: CalendarKind) throws { lock.withLock { writeCount += 1; for key in calendars.keys { calendars[key]!.items[id] = nil } } }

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
    public func deleteCalendarByHand() { lock.withLock { calendars = [:] } }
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
