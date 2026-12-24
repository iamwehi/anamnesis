import AnamnesisCore
import Foundation

/// What happened to the reminders of the medicines, for the screens.
public struct MedicineReport: Equatable, Sendable {
    public enum State: Equatable, Sendable {
        case on
        /// Fewer than there should be: the user deleted one, or another phone has to add it. Nothing is added without a tap.
        case missing
        /// Another phone wrote a later plan than the records here know of.
        case newer
    }
    public struct Change: Equatable, Sendable {
        /// Nil when the medicine itself is gone from the records.
        public var name: String?
        /// The new lines, or none when the reminders were removed.
        public var lines: [String]
    }
    /// The reminder to note how one feels is in the list.
    public var asksFeeling = false
    /// By course.
    public var states: [String: State] = [:]
    public var changes: [Change] = []
    /// Reminders that are out of date and cannot be reached, because the permission was taken away. By name.
    public var stuck: [String] = []
}

/// Medicines in the Reminders app. An old reminder is dangerous, so a change here wins over a change that the user made there.
/// The marks in the list say what is in it, not only the file on this phone: another iPhone may use the same list.
extension CalendarSync {
    struct Wish: Sendable { var course: String; var isPrivate: Bool }

    /// `adding`: the user has just tapped "Add to reminders" and has seen the text. `isQuiet`: nobody is looking, so changes are
    /// told the next time.
    func run(_ courses: [CourseView], adding wish: Wish? = nil, isQuiet: Bool = false, now: Date = .now, zone: TimeZone = .current) async throws -> MedicineReport {
        try await inTurn { try await self.runNow(courses, adding: wish, isQuiet: isQuiet, now: now, zone: zone) }
    }

    /// Not ticked off, in our list. Nothing when there is no list or no permission.
    func openReminders() async -> [StoredReminder] {
        guard store.access(.reminder) == .allowed, let list = (try? state().calendars[CalendarKind.reminder.rawValue]) ?? store.findList(), store.hasCalendar(list) else { return [] }
        return await store.reminders(in: list)
    }

    private func runNow(_ courses: [CourseView], adding wish: Wish?, isQuiet: Bool, now: Date, zone: TimeZone) async throws -> MedicineReport {
        var report = MedicineReport()
        func plan(_ view: CourseView, _ isPrivate: Bool) -> [(mark: ReminderMark, reminder: MedicineReminder)] {
            ((try? MedicinePlan.make(view, isPrivate: isPrivate, now: now, zone: zone)) ?? []).map { (ReminderMark(view, $0, isPrivate: isPrivate), $0) }
        }

        guard store.access(.reminder) == .allowed else {
            let known = try state().medicines ?? [:]
            report.stuck = courses.filter { view in known[ReminderMark.medicine(view.course.id)].map { $0.written != Set(plan(view, $0.isPrivate).map(\.mark.key)) } ?? false }.map(\.course.title)
            return report
        }
        var list = try state().calendars[CalendarKind.reminder.rawValue] ?? store.findList()
        if let id = list, !store.hasCalendar(id) { list = nil }
        let open = await openReminders()
        var state = try state()
        if wish != nil, list == nil {
            // The user has read that Apple may copy it to the account.
            list = try store.makeCalendar(.reminder, copies: true)
            state.calendars[CalendarKind.reminder.rawValue] = list
            try write(state)
        }
        // In the same order on every phone.
        let found = Dictionary(grouping: open.sorted { $0.shared < $1.shared }.compactMap { item in ReminderMark(notes: item.notes).map { (mark: $0, id: item.id, day: item.day) } }, by: \.mark.medicine)
        var untold = state.untold ?? []
        let today = Day.string(now, zone: zone)

        /// Written before the next medicine is touched, so an interruption never forgets what is in the list.
        func note(_ tag: String, _ entry: Medicine?) throws {
            var medicines = state.medicines ?? [:]
            medicines[tag] = entry
            state.medicines = medicines.isEmpty ? nil : medicines
            state.untold = untold.isEmpty ? nil : untold
            if let list, !medicines.isEmpty { state.calendars[CalendarKind.reminder.rawValue] = list }
            try write(state)
        }

        if let asking = found[ReminderMark.feeling.medicine]?.first {
            report.asksFeeling = true
            if let day = asking.day, day < today { try store.move(asking.id, to: MedicineReminder.feeling(at: "00:00").next(after: now, zone: zone) ?? today) }
        }

        for view in courses {
            let id = view.course.id, tag = ReminderMark.medicine(id), entry = state.medicines?[tag], here = found[tag] ?? [], isAdding = wish?.course == id
            guard entry != nil || !here.isEmpty || isAdding else { continue }
            let isPrivate = isAdding ? wish!.isPrivate : entry?.isPrivate ?? here.contains { $0.mark.isPrivate }
            let wanted = plan(view, isPrivate), keys = Set(wanted.map(\.mark.key))
            let stamp = ReminderMark(view, MedicineReminder(title: "", facts: "", time: "", rule: .once), isPrivate: isPrivate).stamp

            // Records that have not arrived yet: writing now would bring the old dose back.
            if !isAdding, here.contains(where: { !keys.contains($0.mark.key) && $0.mark.stamp > stamp && entry?.seen.contains($0.mark.text) != true }) {
                report.states[id] = .newer
                continue
            }

            var kept: Set<String> = [], spare: [String] = []
            // A second copy goes too: two phones may have added it at the same moment.
            for item in here { if !keys.contains(item.mark.key) || !kept.insert(item.mark.key).inserted { spare.append(item.id) } }
            // One that nobody ticked can stay at its old day and never ring again.
            for item in here where !spare.contains(item.id) {
                guard let day = item.day, day < today, let next = wanted.first(where: { $0.mark.key == item.mark.key })?.reminder.next(after: now, zone: zone) else { continue }
                try store.move(item.id, to: next)
            }
            let hadOld = here.contains { !keys.contains($0.mark.key) }
            guard !wanted.isEmpty else {
                for item in spare { try store.remove(item, .reminder) }
                if !here.isEmpty { untold.insert(tag) }
                try note(tag, nil)
                continue
            }

            let missing = wanted.filter { !kept.contains($0.mark.key) && $0.reminder.next(after: now, zone: zone) != nil }
            // Only for a tap, or here where it was added, for a plan that is new. What the user deleted stays deleted.
            let mayAdd = isAdding || (entry?.isMaker == true && !here.isEmpty && !keys.isSubset(of: entry!.written))
            var isMissing = false, hasWritten = false, seen = (entry?.seen ?? []).union(here.filter { keys.contains($0.mark.key) }.map(\.mark.text))
            for (mark, reminder) in missing {
                guard let list, let day = reminder.next(after: now, zone: zone), !spare.isEmpty || mayAdd else { isMissing = true; continue }
                try store.save(reminder, notes: String(localized: "From Anamnesis") + " [\(mark.text)]", day: day, id: spare.isEmpty ? nil : spare.removeFirst(), in: list)
                seen.insert(mark.text)
                hasWritten = true
            }
            for item in spare { try store.remove(item, .reminder) }
            if !isAdding, hadOld || hasWritten { untold.insert(tag) }
            try note(tag, Medicine(written: keys, seen: seen, isPrivate: isPrivate, isMaker: isAdding || entry?.isMaker == true))
            report.states[id] = isMissing ? .missing : .on
        }

        // Only those that this phone knows of: others in a shared list may belong to someone else.
        let tags = Set(courses.map { ReminderMark.medicine($0.course.id) })
        for tag in Array((state.medicines ?? [:]).keys) where !tags.contains(tag) {
            for item in found[tag] ?? [] { try store.remove(item.id, .reminder) }
            if found[tag] != nil { untold.insert(tag) }
            try note(tag, nil)
        }

        guard !isQuiet, !untold.isEmpty else { return report }
        for view in courses {
            let tag = ReminderMark.medicine(view.course.id)
            guard untold.remove(tag) != nil else { continue }
            let lines = state.medicines?[tag].map { plan(view, $0.isPrivate).map(\.reminder.line) }
            report.changes.append(.init(name: view.course.title, lines: lines ?? []))
        }
        for _ in untold { report.changes.append(.init(name: nil, lines: [])) }
        state.untold = nil
        try write(state)
        return report
    }

    /// One a day for all symptoms. A second tap only changes the time.
    func askFeeling(at time: String, now: Date = .now, zone: TimeZone = .current) async throws {
        try await inTurn { try await self.askFeelingNow(at: time, now: now, zone: zone) }
    }

    private func askFeelingNow(at time: String, now: Date, zone: TimeZone) async throws {
        var state = try state()
        let known = state.calendars[CalendarKind.reminder.rawValue].flatMap { store.hasCalendar($0) ? $0 : nil }
        let list = try known ?? store.findList() ?? store.makeCalendar(.reminder, copies: true)
        state.calendars[CalendarKind.reminder.rawValue] = list
        state.asksFeeling = true
        try write(state)
        let old = await store.reminders(in: list).first { ReminderMark(notes: $0.notes)?.medicine == ReminderMark.feeling.medicine }
        let reminder = MedicineReminder.feeling(at: time)
        guard let day = reminder.next(after: now, zone: zone) else { return }
        try store.save(reminder, notes: String(localized: "From Anamnesis") + " [\(ReminderMark.feeling.text)]", day: day, id: old?.id, in: list)
    }

    func stopAskingFeeling() async throws {
        try await inTurn {
            for item in await self.openReminders() where ReminderMark(notes: item.notes)?.medicine == ReminderMark.feeling.medicine { try await self.drop(item.id) }
            try await self.forgetFeeling()
        }
    }
    private func drop(_ id: String) throws { try store.remove(id, .reminder) }
    private func forgetFeeling() throws {
        var state = try state()
        state.asksFeeling = nil
        try write(state)
    }

    /// Takes the reminders of one medicine away, because the user asked for it.
    func removeMedicine(_ course: String) async throws {
        try await inTurn { try await self.removeMedicineNow(course) }
    }

    private func removeMedicineNow(_ course: String) async throws {
        guard store.access(.reminder) == .allowed else { throw CalendarLeft() }
        let tag = ReminderMark.medicine(course)
        for item in await openReminders() where ReminderMark(notes: item.notes)?.medicine == tag { try store.remove(item.id, .reminder) }
        var state = try state()
        state.medicines?[tag] = nil
        if state.medicines?.isEmpty == true { state.medicines = nil }
        try write(state)
    }
}

extension MedicineReminder {
    /// Exactly what the user agrees to: "Medicine A, 1 tablet, 8:00", and until when.
    var line: String { title.hasSuffix("?") ? title + " " + clock : [title, clock].joined(separator: ", ") }
    var clock: String { Day.date("2001-01-01T" + time, zone: .current)?.formatted(date: .omitted, time: .shortened) ?? time }
}
