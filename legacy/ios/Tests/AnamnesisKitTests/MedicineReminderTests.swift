import AnamnesisCore
import AnamnesisDemo
import Foundation
import Testing
@testable import AnamnesisKit

private let berlin = TimeZone(identifier: "Europe/Berlin")!
private func at(_ text: String, _ zone: TimeZone = berlin) -> Date { Day.parse(text, zone: zone)! }
private func mg(_ value: String) -> Quantity { Quantity(value: value, unit: "mg", comparator: nil) }
private func daily(_ times: String..., end: ScheduleEnd? = nil) -> Schedule { Schedule(kind: .daily(times: times, meals: []), end: end) }

private func regimen(_ change: RegimenChange = .start, from: String = "2026-03-01", _ dose: Quantity? = mg("5"), _ schedule: Schedule? = daily("08:00"), precision: Precision = .day, written: String? = nil) -> Record {
    DemoContent.record(.regimen(value: Regimen(
        course: "a", change: change, effectiveFrom: FuzzyDate(start: from, end: nil, precision: precision, timeZone: nil), product: nil, dose: dose, route: nil, schedule: schedule,
        instructions: nil, reason: nil, becauseOf: [], decidedBy: .unknown, decidedIn: nil)), at: at(written ?? (change == .start ? "2026-03-01" : "2026-03-20")))
}
/// The last one is in force. `later`: with a date to come.
private func medicine(_ regimens: [Record], later: [Record] = [], status: CourseStatus = .active, id: String = "a", name: String = "Medicine A") -> CourseView {
    CourseView(
        course: DemoContent.record(.course(value: Course(ingredients: [Term(name)], reasons: [], startedBy: nil, goal: nil)), id: id, at: at("2026-03-01")),
        status: status, current: status == .stopped ? nil : regimens.last, history: regimens + later, product: nil)
}

struct MedicinePlanTests {
    private let now = at("2026-03-20T10:00")
    private func plan(_ view: CourseView, isPrivate: Bool = false) throws -> [MedicineReminder] { try MedicinePlan.make(view, isPrivate: isPrivate, now: now, zone: berlin) }
    private func schedule(_ kind: ScheduleKind, end: ScheduleEnd? = nil, dose: Quantity? = mg("5")) throws -> [MedicineReminder] { try plan(medicine([regimen(dose, Schedule(kind: kind, end: end))])) }
    private func regimen(_ dose: Quantity?, _ schedule: Schedule?) -> Record { AnamnesisKitTests.regimen(.start, dose, schedule) }

    @Test func saysExactlyWhatIsKnown() throws {
        #expect(try plan(medicine([regimen(mg("5"), daily("08:00", "20:00"))])).map(\.title) == ["Medicine A, 5\u{a0}mg", "Medicine A, 5\u{a0}mg"])
        let unknown = try plan(medicine([regimen(nil, daily("08:00"))]))
        #expect(unknown.map(\.title) == ["Medicine A"] && unknown[0].lacksDose)
        #expect(try plan(medicine([regimen(mg("5"), daily("08:00"))]), isPrivate: true).map(\.title) == ["Take your medicine"])
        #expect(try schedule(.daily(times: [], meals: [.lunch])).map { $0.title + " " + $0.time } == ["Medicine A, 5\u{a0}mg, with lunch 12:00"])
    }

    @Test func refusesWhatItCannotRepeatExactly() {
        #expect(throws: MedicinePlan.Obstacle.asNeeded) { try schedule(.asNeeded(condition: "pain", minimumGapHours: nil, dailyMaximum: nil)) }
        #expect(throws: MedicinePlan.Obstacle.tooIrregular) { try schedule(.cycle(daysOn: 21, daysOff: 7, times: ["08:00"])) }
        #expect(throws: MedicinePlan.Obstacle.tooIrregular) { try schedule(.intervalHours(every: 5)) }
        #expect(throws: MedicinePlan.Obstacle.noTimes) { try schedule(.intervalHours(every: 8)) }
        #expect(throws: MedicinePlan.Obstacle.noTimes) { try schedule(.daily(times: [], meals: [])) }
        #expect(throws: MedicinePlan.Obstacle.noTimes) { try plan(medicine([regimen(mg("5"), nil)])) }
        #expect(throws: MedicinePlan.Obstacle.vagueDates) { try plan(medicine([AnamnesisKitTests.regimen(from: "2026-03", mg("5"), Schedule(kind: .intervalDays(every: 3, times: ["08:00"]), end: nil), precision: .month)])) }
        #expect(throws: MedicinePlan.Obstacle.notTaken) { try plan(medicine([regimen(mg("5"), daily("08:00"))], status: .stopped)) }
        #expect(throws: MedicinePlan.Obstacle.vagueDates) { try plan(medicine([regimen(mg("5"), daily("08:00"))], status: .unknown)) }
    }

    @Test func everyOtherDayStaysInStep() throws {
        let one = try #require(try schedule(.intervalDays(every: 3, times: ["08:00"])).first)
        // From the first of March: 19, 22, 25.
        #expect(one.next(after: now, zone: berlin) == "2026-03-22")
        #expect(one.falls(on: "2026-03-25") && !one.falls(on: "2026-03-24"))
    }

    @Test func aWeekHasItsOwnDays() throws {
        let one = try #require(try schedule(.weekly(days: [.monday, .thursday], times: ["09:00"])).first)
        #expect(one.next(after: now, zone: berlin) == "2026-03-23")
        #expect(one.next(after: at("2026-03-23T08:59"), zone: berlin) == "2026-03-23")
        #expect(one.next(after: at("2026-03-23T09:01"), zone: berlin) == "2026-03-26")
    }

    @Test func aCourseEndsWhereItEnds() throws {
        #expect(try schedule(.daily(times: ["08:00"], meals: []), end: .afterDays(days: 30)).first?.last == "2026-03-30")
        #expect(try schedule(.daily(times: ["08:00", "20:00"], meals: []), end: .afterDoses(doses: 60)).first?.last == "2026-03-30")
        #expect(try schedule(.daily(times: ["08:00"], meals: []), end: .on(date: "2026-04-02")).first?.last == "2026-04-02")
        #expect(throws: MedicinePlan.Obstacle.notTaken) { try schedule(.daily(times: ["08:00"], meals: []), end: .afterDays(days: 5)) }
    }

    @Test func aTaperIsOneSeriesForEachStep() throws {
        let steps = [DoseStep(dose: mg("20"), days: 14), DoseStep(dose: mg("10"), days: 14), DoseStep(dose: mg("5"), days: 14)]
        let series = try schedule(.steps(steps: steps, times: ["08:00"]), dose: nil)
        // The first step is over.
        #expect(series.map(\.title) == ["Medicine A, 10\u{a0}mg", "Medicine A, 5\u{a0}mg"])
        #expect(series.map(\.first) == ["2026-03-15", "2026-03-29"] && series.map(\.last) == ["2026-03-28", "2026-04-11"])
        for offset in 0..<22 { #expect(series.filter { $0.falls(on: Day.adding(offset, to: "2026-03-20")) }.count == 1) }
    }

    @Test func aChangeWithADateEndsTheOldDoseOnTheDayBefore() throws {
        let later = AnamnesisKitTests.regimen(.decrease, from: "2026-04-01", mg("2.5"), daily("08:00"))
        let series = try plan(medicine([regimen(mg("5"), daily("08:00"))], later: [later]))
        #expect(series.map(\.last) == ["2026-03-31", nil] && series.map(\.first) == ["2026-03-01", "2026-04-01"])
        #expect(series[1].next(after: now, zone: berlin) == "2026-04-01")
        let stop = AnamnesisKitTests.regimen(.stop, from: "2026-04-01", nil, nil)
        #expect(try plan(medicine([regimen(mg("5"), daily("08:00"))], later: [stop])).map(\.last) == ["2026-03-31"])
    }
}

struct MedicineSyncTests {
    private let now = at("2026-03-20T10:00")
    private func calendar(_ place: CalendarPlace = .local) -> DemoCalendar {
        let calendar = DemoCalendar(place: place)
        calendar.set(.allowed, for: .reminder)
        return calendar
    }
    private func phone(_ calendar: DemoCalendar, file: URL = FileManager.default.temporaryDirectory.appending(path: "medicine-\(UUID().uuidString)/links.json")) -> CalendarSync { CalendarSync(store: calendar, file: file) }
    private func add(_ sync: CalendarSync, _ view: CourseView, isPrivate: Bool = false) async throws { _ = try await sync.run([view], adding: .init(course: view.course.id, isPrivate: isPrivate), now: now, zone: berlin) }
    private func run(_ sync: CalendarSync, _ views: CourseView..., now: Date? = nil, zone: TimeZone = berlin) async throws -> MedicineReport { try await sync.run(views, now: now ?? self.now, zone: zone) }

    private var before: CourseView { medicine([regimen()]) }
    private var after: CourseView { medicine([regimen(), regimen(.decrease, from: "2026-03-20", mg("2.5"))]) }

    @Test func nothingIsAddedWithoutATap() async throws {
        let calendar = calendar(), sync = phone(calendar)
        #expect(try await run(sync, before) == MedicineReport())
        #expect(calendar.alarms.isEmpty && calendar.calendarCount == 0)
        try await add(sync, before)
        #expect(calendar.alarms.map { "\($0.title) \($0.time) \($0.day)" } == ["Medicine A, 5\u{a0}mg 08:00 2026-03-21"])
        #expect(!calendar.alarms[0].notes.contains("Medicine"))
    }

    @Test func aRepeatedCheckWritesNothing() async throws {
        let calendar = calendar(), sync = phone(calendar)
        try await add(sync, before)
        let writes = calendar.writes
        for _ in 0..<5 { #expect(try await run(sync, before, now: now.addingTimeInterval(600)).changes.isEmpty) }
        #expect(calendar.writes == writes)
    }

    @Test func aNewDoseReplacesTheOldOneAndIsTold() async throws {
        let calendar = calendar(), sync = phone(calendar)
        try await add(sync, before)
        let report = try await run(sync, after)
        #expect(calendar.alarms.map(\.title) == ["Medicine A, 2.5\u{a0}mg"])
        #expect(report.changes.count == 1 && report.changes[0].lines.first?.contains("2.5\u{a0}mg") == true)
        #expect(try await run(sync, after).changes.isEmpty, "told once")
    }

    @Test func aMovedOrAddedTimeLeavesNoOldOne() async throws {
        let calendar = calendar(), sync = phone(calendar)
        try await add(sync, medicine([regimen(.start, mg("5"), daily("08:00", "20:00"))]))
        _ = try await run(sync, medicine([regimen(.reschedule, mg("5"), daily("09:00"))]))
        #expect(calendar.alarms.map(\.time) == ["09:00"])
        let more = try await run(sync, medicine([regimen(.reschedule, mg("5"), daily("09:00", "21:00"))]))
        #expect(calendar.alarms.map(\.time) == ["09:00", "21:00"] && more.changes.count == 1)
    }

    @Test(arguments: [CourseStatus.stopped, .paused]) func aStoppedMedicineLosesItsReminders(_ status: CourseStatus) async throws {
        let calendar = calendar(), sync = phone(calendar)
        try await add(sync, before)
        let end = regimen(status == .stopped ? .stop : .pause, from: "2026-03-20", nil, nil)
        let report = try await run(sync, medicine([regimen(), end], status: status))
        #expect(calendar.alarms.isEmpty)
        #expect(report.changes == [MedicineReport.Change(name: "Medicine A", lines: [])] && report.states.isEmpty)
        // Taken again later: only after a new tap.
        #expect(try await run(sync, before).states.isEmpty && calendar.alarms.isEmpty)
    }

    @Test func aMedicineDeletedForeverLosesThemToo() async throws {
        let calendar = calendar(), sync = phone(calendar)
        try await add(sync, before)
        #expect(try await run(sync).changes == [.init(name: nil, lines: [])])
        #expect(calendar.alarms.isEmpty)
    }

    @Test func whatTheUserDeletedStaysDeletedAndIsShown() async throws {
        let calendar = calendar(), sync = phone(calendar), twice = medicine([regimen(.start, mg("5"), daily("08:00", "20:00"))])
        try await add(sync, twice)
        calendar.deleteAlarm(calendar.alarms[0].id)
        #expect(try await run(sync, twice).states == ["a": .missing])
        #expect(calendar.alarms.count == 1)
        try await add(sync, twice)
        #expect(calendar.alarms.count == 2)
        #expect(try await run(sync, twice).states == ["a": .on])
        // All of them gone, and then a new dose: still not put back, but shown.
        for alarm in calendar.alarms { calendar.deleteAlarm(alarm.id) }
        #expect(try await run(sync, after).states == ["a": .missing])
        #expect(calendar.alarms.isEmpty)
    }

    /// The Reminders app moves the day on, or the user another hour. That is theirs, until the medicine changes.
    @Test func anEditedReminderIsLeftAloneUntilTheDoseChanges() async throws {
        let calendar = calendar(), sync = phone(calendar)
        try await add(sync, before)
        calendar.editAlarm(calendar.alarms[0].id) { $0.title = "My pill, 5\u{a0}mg"; $0.time = "09:15"; $0.day = "2026-03-22" }
        #expect(try await run(sync, before).changes.isEmpty)
        #expect(calendar.alarms.map(\.title) == ["My pill, 5\u{a0}mg"])
        _ = try await run(sync, after)
        #expect(calendar.alarms.map(\.title) == ["Medicine A, 2.5\u{a0}mg"] && calendar.alarms[0].time == "08:00")
    }

    @Test func oneThatNobodyTickedRingsAgain() async throws {
        let calendar = calendar(), sync = phone(calendar)
        try await add(sync, before)
        calendar.editAlarm(calendar.alarms[0].id) { $0.time = "09:15" }
        #expect(try await run(sync, before, now: at("2026-03-25T10:00")).changes.isEmpty)
        #expect(calendar.alarms.map { $0.day + " " + $0.time } == ["2026-03-26 09:15"])
        // Not ticked yet today: it stays.
        let writes = calendar.writes
        _ = try await run(sync, before, now: at("2026-03-26T12:00"))
        #expect(calendar.writes == writes)
    }

    @Test func anotherTimeZoneWritesNothing() async throws {
        let calendar = calendar(), sync = phone(calendar)
        try await add(sync, before)
        let writes = calendar.writes
        let report = try await run(sync, before, zone: TimeZone(identifier: "Asia/Tokyo")!)
        #expect(report.changes.isEmpty && report.states == ["a": .on] && calendar.writes == writes)
    }

    // MARK: Two iPhones, one iCloud list

    @Test func twoPhonesWithOneListMakeNoDoubles() async throws {
        let calendar = calendar(.copied("iCloud")), one = phone(calendar), two = phone(calendar)
        try await add(one, before)
        // The second one sees it without a tap, and adding it there changes nothing.
        #expect(try await run(two, before).states == ["a": .on])
        try await add(two, before)
        #expect(calendar.alarms.count == 1 && calendar.calendarCount == 1)
        // Whoever comes first corrects it. The other finds it done.
        _ = try await run(two, after)
        _ = try await run(one, after)
        #expect(calendar.alarms.map(\.title) == ["Medicine A, 2.5\u{a0}mg"])
        #expect(try await run(one, after).states == ["a": .on])
    }

    @Test func bothAddedAtTheSameMoment() async throws {
        let calendar = calendar(.copied("iCloud")), one = phone(calendar)
        try await add(one, before)
        var copy = calendar.alarms[0]
        copy.id = "from the other phone"
        calendar.putBack(copy)
        #expect(try await run(one, before).changes.isEmpty)
        #expect(calendar.alarms.count == 1)
    }

    @Test func anOldDoseThatICloudBringsBackIsRemoved() async throws {
        let calendar = calendar(.copied("iCloud")), one = phone(calendar)
        try await add(one, before)
        var old = calendar.alarms[0]
        old.id = "late"
        _ = try await run(one, after)
        calendar.putBack(old)
        _ = try await run(one, after)
        #expect(calendar.alarms.map(\.title) == ["Medicine A, 2.5\u{a0}mg"])
    }

    @Test func aPhoneThatDidNotAddItNeverAddsACopy() async throws {
        let calendar = calendar(.copied("iCloud")), one = phone(calendar), two = phone(calendar)
        let more = medicine([regimen(), regimen(.reschedule, mg("5"), daily("08:00", "20:00"))])
        try await add(one, before)
        // A second time of day: only the phone that added the first adds this one too.
        #expect(try await run(two, more).states == ["a": .missing])
        #expect(calendar.alarms.count == 1)
        _ = try await run(one, more)
        #expect(calendar.alarms.map(\.time) == ["08:00", "20:00"])
        #expect(try await run(two, more).states == ["a": .on] && calendar.alarms.count == 2)
        // The user deleted all of them: neither phone brings them back.
        for alarm in calendar.alarms { calendar.deleteAlarm(alarm.id) }
        _ = try await run(two, more)
        _ = try await run(one, more)
        #expect(calendar.alarms.isEmpty)
    }

    /// iCloud can be faster than the records.
    @Test func aPhoneThatKnowsLessDoesNotBringTheOldDoseBack() async throws {
        let calendar = calendar(.copied("iCloud")), one = phone(calendar), two = phone(calendar)
        try await add(one, before)
        _ = try await run(two, after)
        #expect(try await run(one, before).states == ["a": .newer])
        #expect(calendar.alarms.map(\.title) == ["Medicine A, 2.5\u{a0}mg"])
        #expect(try await run(one, after).states == ["a": .on])
        // Back to the first dose, and the other phone still knows only the second.
        let back = medicine([regimen(), regimen(.decrease, from: "2026-03-20", mg("2.5")), regimen(.increase, from: "2026-03-20", written: "2026-03-20T09:00")])
        _ = try await run(one, back)
        #expect(try await run(two, after).states == ["a": .newer])
        #expect(calendar.alarms.map(\.title) == ["Medicine A, 5\u{a0}mg"])
    }

    @Test func aWrongChangeThatIsDeletedIsUndoneToo() async throws {
        let calendar = calendar(), sync = phone(calendar)
        try await add(sync, before)
        _ = try await run(sync, after)
        _ = try await run(sync, before)
        #expect(calendar.alarms.map(\.title) == ["Medicine A, 5\u{a0}mg"])
    }

    @Test func aChangeInTheBackgroundIsToldLater() async throws {
        let calendar = calendar(), file = FileManager.default.temporaryDirectory.appending(path: "medicine-\(UUID().uuidString)/links.json")
        try await add(phone(calendar, file: file), before)
        #expect(try await phone(calendar, file: file).run([after], isQuiet: true, now: now, zone: berlin).changes.isEmpty)
        #expect(calendar.alarms.map(\.title) == ["Medicine A, 2.5\u{a0}mg"])
        // iOS closed the app in between.
        let later = try await run(phone(calendar, file: file), after)
        #expect(later.changes.map(\.name) == ["Medicine A"] && later.changes[0].lines.first?.contains("2.5\u{a0}mg") == true)
        #expect(try await run(phone(calendar, file: file), after).changes.isEmpty)
    }

    @Test func theChoiceNotToNameItHoldsOnBothPhones() async throws {
        let calendar = calendar(.copied("iCloud")), one = phone(calendar), two = phone(calendar)
        try await add(one, medicine([regimen()]), isPrivate: true)
        _ = try await run(two, medicine([regimen(.reschedule, mg("5"), daily("09:00"))]))
        #expect(calendar.alarms.map { $0.title + " " + $0.time } == ["Take your medicine 09:00"])
    }

    @Test func theRemindersOfSomeoneElseAreNotTouched() async throws {
        let calendar = calendar(.copied("iCloud")), mine = phone(calendar), theirs = phone(calendar), other = medicine([regimen()], id: "b", name: "Medicine B")
        try await add(theirs, other)
        try await add(mine, before)
        _ = try await run(mine, before)
        #expect(calendar.alarms.count == 2)
        try await mine.removeAll()
        #expect(calendar.alarms.map(\.title) == ["Medicine B, 5\u{a0}mg"] && calendar.calendarCount == 1)
    }

    // MARK: When something is in the way

    @Test func withoutPermissionTheUserHearsOfTheOldDose() async throws {
        let calendar = calendar(), sync = phone(calendar)
        try await add(sync, before)
        calendar.set(.refused, for: .reminder)
        #expect(try await run(sync, before).stuck.isEmpty)
        #expect(try await run(sync, after).stuck == ["Medicine A"])
        calendar.set(.allowed, for: .reminder)
        _ = try await run(sync, after)
        #expect(calendar.alarms.map(\.title) == ["Medicine A, 2.5\u{a0}mg"])
    }

    @Test func aDeletedListIsMadeAgainOnlyForATap() async throws {
        let calendar = calendar(), sync = phone(calendar)
        try await add(sync, before)
        calendar.deleteCalendarByHand()
        #expect(try await run(sync, before).states == ["a": .missing] && calendar.calendarCount == 0)
        try await add(sync, before)
        #expect(calendar.alarms.count == 1)
    }

    @Test func manyChecksAtOnceAddItOnce() async throws {
        let calendar = calendar(), sync = phone(calendar), view = before, now = now
        try await withThrowingTaskGroup(of: Void.self) { group in
            for _ in 0..<8 { group.addTask { _ = try await sync.run([view], adding: .init(course: "a", isPrivate: false), now: now, zone: berlin) } }
            try await group.waitForAll()
        }
        #expect(calendar.alarms.count == 1)
    }

    @Test func turningOffThingsToDoKeepsTheMedicines() async throws {
        let calendar = calendar(), sync = phone(calendar)
        try await add(sync, before)
        try await sync.removeAll([.reminder], keepingMedicines: true)
        #expect(calendar.alarms.count == 1)
        try await sync.removeAll()
        #expect(calendar.alarms.isEmpty && calendar.calendarCount == 0)
    }

    @Test func theFileOnThePhoneNamesNoMedicine() async throws {
        let file = FileManager.default.temporaryDirectory.appending(path: "medicine-\(UUID().uuidString)/links.json"), sync = phone(calendar(), file: file)
        try await add(sync, before)
        let text = try String(contentsOf: file, encoding: .utf8)
        #expect(!text.contains("Medicine") && !text.contains("mg"))
    }
}

@MainActor struct ReminderFlowTests {
    /// Through the whole app: added after a tap, corrected after a change, removed when stopped and at signing out.
    @Test func theRemindersFollowTheRecord() async throws {
        let core = DemoCore(), calendar = DemoCalendar(), model = makeModel(core, calendar: calendar)
        await model.start()
        let view = try #require(try await core.courses(today: Day.string(.now)).first { $0.course.title == "Medicine A" })
        #expect(try await model.addReminders(view.course.id, isPrivate: false))
        #expect(calendar.alarms.count == 2 && calendar.alarms.allSatisfy { $0.title.contains("10\u{a0}mg") })
        guard case .regimen(let now) = view.current?.body else { Issue.record("no dose"); return }
        var next = Writing.change(.stop, from: now, on: .now)
        next.course = view.course.id
        _ = try await core.create(draft: Draft(.regimen(value: next)))
        try await Task.sleep(for: .seconds(1.5))
        #expect(calendar.alarms.isEmpty)
        #expect(model.notice?.message.contains("Medicine A") == true)
    }

    @Test func theBackgroundRefreshDoesNothingWhileLocked() async throws {
        let model = makeModel(DemoCore())
        await model.refreshInBackground(isUnlocked: false)
        #expect(model.phase == .starting)
        await model.refreshInBackground(isUnlocked: true)
        #expect(model.phase == .ready && model.notice == nil)
    }

    @Test func signingOutLeavesNoReminder() async throws {
        let core = DemoCore(), calendar = DemoCalendar(), model = makeModel(core, calendar: calendar)
        await model.start()
        let view = try #require(try await core.courses(today: Day.string(.now)).first { $0.course.title == "Medicine A" })
        _ = try await model.addReminders(view.course.id, isPrivate: true)
        try await model.signOut(loseUnsent: false)
        #expect(calendar.alarms.isEmpty && calendar.calendarCount == 0)
    }
}
