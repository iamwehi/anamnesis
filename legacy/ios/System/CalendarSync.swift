import Foundation

public enum CalendarAccess: Sendable { case notAsked, allowed, refused }

/// Where a new calendar would live. `copied` names the account that would receive a copy of every entry.
public enum CalendarPlace: Equatable, Sendable { case local, copied(String), none }

public struct StoredItem: Equatable, Sendable {
    public var id: String
    public var item: CalendarItem
    /// Ticked off in the Reminders app.
    public var isCompleted: Bool
    public init(id: String, item: CalendarItem, isCompleted: Bool = false) {
        self.id = id
        self.item = item
        self.isCompleted = isCompleted
    }
    var signature: String { item.signature + (isCompleted ? "+done" : "") }
}

/// The little that is needed from EventKit. Tests use a fake. All calls except `request` are quick and do not suspend,
/// so one run of `CalendarSync` cannot overlap another.
public protocol CalendarStoring: Sendable {
    func access(_ kind: CalendarKind) -> CalendarAccess
    func request(_ kind: CalendarKind) async -> Bool
    func place(_ kind: CalendarKind) -> CalendarPlace
    func hasCalendar(_ id: String) -> Bool
    func makeCalendar(_ kind: CalendarKind, copies: Bool) throws -> String
    func removeCalendar(_ id: String) throws
    func item(_ id: String, _ kind: CalendarKind) -> StoredItem?
    /// Entries already in our calendar around this one's time, for picking up after an interruption.
    func similar(to item: CalendarItem, in calendar: String) -> [StoredItem]
    /// Creates it, or changes the one with this id. Returns the id.
    func save(_ item: CalendarItem, id: String?, in calendar: String) throws -> String
    func remove(_ id: String, _ kind: CalendarKind) throws

    /// The list "Anamnesis" that is there already, for example from another iPhone with the same iCloud account.
    func findList() -> String?
    /// Everything in a list that is not ticked off.
    func reminders(in list: String) async -> [StoredReminder]
    /// Creates it, or rewrites the one with this id. The next one is due on `day`.
    func save(_ reminder: MedicineReminder, notes: String, day: String, id: String?, in list: String) throws
    /// Only the day. The time and the text may be the user's own.
    func move(_ id: String, to day: String) throws
}

public struct StoredReminder: Equatable, Sendable {
    public var id: String
    public var title: String
    public var notes: String
    /// The same on every phone that shares the list, unlike `id`. All of them must pick the same one of two copies.
    public var shared: String
    /// "2026-03-02"
    public var day: String?
    public init(id: String, title: String, notes: String, shared: String, day: String?) {
        self.day = day
        self.id = id
        self.shared = shared
        self.title = title
        self.notes = notes
    }
}

public enum CalendarTouch: Equatable, Sendable {
    case edited(StoredItem)
    case deleted
}

public struct CalendarReport: Equatable, Sendable {
    /// The permission was refused or withdrawn. Nothing was changed.
    public var refused: Set<CalendarKind> = []
    /// The user deleted the whole calendar in the Calendar or Reminders app.
    public var calendarDeleted: Set<CalendarKind> = []
    /// Entries the user changed or deleted themselves, by plan key.
    public var touched: [String: CalendarTouch] = [:]
    public var failed = 0
}

/// Keeps our own calendar equal to the plan, one way. Entries that the user touched are left alone.
public actor CalendarSync {
    struct Link: Codable, Equatable {
        var kind: CalendarKind
        var id: String
        /// What the record asked for when it was last written.
        var wanted: String
        /// How the calendar stored it. A difference means that a person changed it.
        var seen: String
        var isDeleted = false
    }
    struct State: Codable, Equatable {
        var calendars: [String: String] = [:]
        var links: [String: Link] = [:]
        /// Medicines with reminders on this phone, by `ReminderMark.medicine`.
        var medicines: [String: Medicine]? = nil
        /// The user asked this phone to remind them to note how they feel.
        var asksFeeling: Bool? = nil
        /// Changed in the background, and the user has not been told yet.
        var untold: Set<String>? = nil
    }
    struct Medicine: Codable, Equatable {
        /// The keys that were last wanted.
        var written: Set<String>
        /// Marks that this phone wrote or agreed with. Any other mark with a later time comes from a phone that knows more.
        var seen: Set<String>
        var isPrivate: Bool
        /// Added here with a tap. Another phone corrects and removes, but never adds.
        var isMaker: Bool
    }

    let store: any CalendarStoring
    private let file: URL
    private var loaded: State?
    /// Runs that have to wait for the Reminders app go one after the other.
    var turn: Task<Void, Never>?

    /// `file` stays on this device, outside backups. It holds ids and hashes only.
    public init(store: any CalendarStoring, file: URL) {
        self.store = store
        self.file = file
    }

    /// Throws when the file is there but cannot be read, for example while locked. Starting anew would make duplicates.
    func state() throws -> State {
        if let loaded { return loaded }
        let state: State
        do { state = try JSONDecoder().decode(State.self, from: Data(contentsOf: file)) } catch CocoaError.fileReadNoSuchFile { state = State() }
        loaded = state
        return state
    }

    func write(_ state: State) throws {
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try JSONEncoder().encode(state).write(to: file, options: [.atomic, .completeFileProtection])
        var file = file, values = URLResourceValues()
        values.isExcludedFromBackup = true
        try file.setResourceValues(values)
        loaded = state
    }

    public func access(_ kind: CalendarKind) -> CalendarAccess { store.access(kind) }
    public func request(_ kind: CalendarKind) async -> Bool { await store.request(kind) }
    public func place(_ kind: CalendarKind) -> CalendarPlace { store.place(kind) }

    func run(_ plan: CalendarPlan, choices: CalendarChoices) async throws -> CalendarReport {
        try await inTurn { try await self.runNow(plan, choices: choices) }
    }

    /// The Reminders app answers later. Without this, a second run could start in between and add everything twice.
    func inTurn<T: Sendable>(_ work: @escaping @Sendable () async throws -> T) async throws -> T {
        let before = turn
        let task = Task { () async throws -> T in
            await before?.value
            return try await work()
        }
        turn = Task { _ = try? await task.value }
        return try await task.value
    }

    private func runNow(_ plan: CalendarPlan, choices: CalendarChoices) async throws -> CalendarReport {
        var report = CalendarReport()
        for kind in CalendarKind.allCases where choices.isOn(kind) {
            guard store.access(kind) == .allowed else { report.refused.insert(kind); continue }
            try run(kind, plan, choices, others: kind == .reminder ? await openReminders() : [], &report)
        }
        return report
    }

    private func run(_ kind: CalendarKind, _ plan: CalendarPlan, _ choices: CalendarChoices, others: [StoredReminder], _ report: inout CalendarReport) throws {
        var state = try state()
        let calendar: String
        if let known = state.calendars[kind.rawValue] {
            guard store.hasCalendar(known) else { report.calendarDeleted.insert(kind); return }
            calendar = known
        } else {
            calendar = try (kind == .reminder ? store.findList() : nil) ?? store.makeCalendar(kind, copies: choices.allowsCopies)
            state.calendars[kind.rawValue] = calendar
            try write(state)
        }

        // First what must go, so that a cancelled appointment disappears even if something else fails.
        for (key, link) in state.links where link.kind == kind && plan.items[key] == nil && !plan.keep.contains(key) {
            do {
                if store.item(link.id, kind) != nil { try store.remove(link.id, kind) }
                state.links[key] = nil
                try write(state)
            } catch { report.failed += 1 }
        }

        for (key, item) in plan.items.sorted(by: { $0.key < $1.key }) where item.kind == kind {
            do {
                guard var link = state.links[key] else {
                    // Written just before an interruption, and not noted here: take that one instead of adding a second.
                    let known = Set(state.links.values.map(\.id))
                    // Another iPhone may have put the same into a shared list.
                    let found = (store.similar(to: item, in: calendar) + others.compactMap { store.item($0.id, kind) }).first { $0.item.signature == item.signature && !known.contains($0.id) }
                    let id = try found?.id ?? store.save(item, id: nil, in: calendar)
                    state.links[key] = Link(kind: kind, id: id, wanted: item.signature, seen: store.item(id, kind)?.signature ?? item.signature)
                    try write(state)
                    continue
                }
                if link.isDeleted { report.touched[key] = .deleted; continue }
                guard let stored = store.item(link.id, kind) else {
                    link.isDeleted = true
                    state.links[key] = link
                    try write(state)
                    report.touched[key] = .deleted
                    continue
                }
                if stored.signature != link.seen { report.touched[key] = .edited(stored); continue }
                guard link.wanted != item.signature else { continue }
                link.id = try store.save(item, id: link.id, in: calendar)
                link.wanted = item.signature
                link.seen = store.item(link.id, kind)?.signature ?? item.signature
                state.links[key] = link
                try write(state)
            } catch { report.failed += 1 }
        }
    }

    /// The user chose the appointment over their own change in the calendar. The next run writes it again.
    public func takeBack(_ key: String) throws {
        var state = try state()
        guard var link = state.links[key] else { return }
        if !link.isDeleted, let stored = store.item(link.id, link.kind) {
            link.seen = stored.signature
            link.wanted = ""
            state.links[key] = link
        } else { state.links[key] = nil }
        try write(state)
    }

    /// Removes what we put into the calendar and the Reminders app. Throws when something is left. `keepingMedicines`: only the
    /// things to do are turned off.
    public func removeAll(_ kinds: Set<CalendarKind> = Set(CalendarKind.allCases), keepingMedicines: Bool = false) async throws {
        try await inTurn { try await self.removeNow(kinds, keepingMedicines: keepingMedicines) }
    }

    private func removeNow(_ kinds: Set<CalendarKind>, keepingMedicines: Bool) async throws {
        for kind in CalendarKind.allCases where kinds.contains(kind) {
            guard let calendar = try state().calendars[kind.rawValue] else { continue }
            guard store.access(kind) == .allowed else { throw CalendarLeft() }
            let open = kind == .reminder ? await openReminders() : []
            var state = try state()
            if kind == .reminder {
                // The list may be shared with another iPhone, so only what is ours goes, and the list itself when it is empty.
                let ours = state.medicines ?? [:]
                for link in state.links.values where link.kind == kind { if store.item(link.id, kind) != nil { try store.remove(link.id, kind) } }
                if !keepingMedicines {
                    for reminder in open { if let mark = ReminderMark(notes: reminder.notes), ours[mark.medicine] != nil || (mark.medicine == ReminderMark.feeling.medicine && state.asksFeeling == true) { try store.remove(reminder.id, kind) } }
                    state.medicines = nil
                    state.asksFeeling = nil
                }
                state.links = state.links.filter { $0.value.kind != kind }
                try write(state)
                guard await openReminders().isEmpty else {
                    if !keepingMedicines { state.calendars[kind.rawValue] = nil; try write(state) }
                    continue
                }
            }
            if store.hasCalendar(calendar) { try store.removeCalendar(calendar) }
            state.calendars[kind.rawValue] = nil
            state.links = state.links.filter { $0.value.kind != kind }
            try write(state)
        }
        if try state() == State() { try? FileManager.default.removeItem(at: file) }
    }

    /// Forgets the calendars, also those that could not be removed.
    public func forget() {
        loaded = State()
        try? FileManager.default.removeItem(at: file)
    }

    struct CalendarLeft: Error {}
}
