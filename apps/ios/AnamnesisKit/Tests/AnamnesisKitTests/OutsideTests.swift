import AnamnesisCore
import AnamnesisDemo
import AnamnesisGlance
import Foundation
import Testing
@testable import AnamnesisKit

private let berlin = TimeZone(identifier: "Europe/Berlin")!, newYork = TimeZone(identifier: "America/New_York")!
private func at(_ text: String, _ zone: TimeZone = berlin) -> Date { Day.parse(text, zone: zone)! }
private func folder() -> URL { FileManager.default.temporaryDirectory.appending(path: "outside-" + UUID().uuidString, directoryHint: .isDirectory) }

private func appointment(_ start: String?, _ precision: Precision = .minute, status: AppointmentStatus = .booked, zone: TimeZone = berlin, id: String = "a") -> Record {
    DemoContent.record(.appointment(value: Appointment(
        provider: "clinic", kind: .followUp, plannedFor: start.map { FuzzyDate(start: $0, end: nil, precision: precision, timeZone: precision == .minute ? zone.identifier : nil) }, status: status,
        reasons: ["secret condition"], preparation: ["Bring the list"], questions: [Question(question: "How long?", answer: "secret answer")], visit: nil, replaces: nil)), id: id, at: at("2026-01-01"), note: "secret note")
}

struct CalendarPlanTests {
    private let now = at("2026-03-20T10:00")
    private func plan(_ records: [Record], _ choices: CalendarChoices = .init(events: true, reminders: true), advice: [Record] = []) -> CalendarPlan {
        CalendarPlan.make(.init(appointments: records, recommendations: advice, providers: ["clinic": "Example Clinic"]), choices: choices, now: now, zone: berlin)
    }

    @Test func detailsAreHiddenUnlessChosen() throws {
        let item = try #require(plan([appointment("2026-04-02T09:00")]).items["event/a"])
        #expect(item.title == "Health appointment" && item.notes.isEmpty && item.place.isEmpty)
        #expect(item.when == .time(at("2026-04-02T09:00"), minutes: 60, zone: berlin))
        #expect(item.alerts == [-86400, -3600])

        let open = try #require(plan([appointment("2026-04-02T09:00")], .init(events: true, details: true)).items["event/a"])
        #expect(open.title.contains("Example Clinic") && open.notes.contains("Bring the list") && open.notes.contains("How long?"))
        #expect(!(open.title + open.notes + open.place).contains("secret"))

        // An online account never gets them.
        let copied = try #require(plan([appointment("2026-04-02T09:00")], .init(events: true, details: true, allowsCopies: true)).items["event/a"])
        #expect(copied == item)
    }

    @Test func eachKindOfDateGoesToTheRightPlace() {
        #expect(plan([appointment("2026-04-02", .day)]).items["event/a"]?.when == .day("2026-04-02"))
        #expect(plan([appointment("2026-05", .month)]).items["reminder/a"]?.when == .day("2026-05-01"))
        #expect(plan([appointment("2026-05", .month)]).items["event/a"] == nil)
        #expect(plan([appointment(nil, status: .toBook)]).items["reminder/a"]?.when == CalendarItem.When.none)
        #expect(plan([appointment("2026-04-02T09:00", status: .cancelled)]) == CalendarPlan())
        #expect(plan([appointment("2026-04-02T09:00")], .init(reminders: true)).items.isEmpty)
        // Over, but not to be removed from the calendar.
        #expect(plan([appointment("2026-03-01T09:00")]) == CalendarPlan(keep: ["event/a"]))
        #expect(plan([appointment("2026-03-01T09:00", status: .done)]) == CalendarPlan(keep: ["event/a"]))
    }

    @Test func adviceGoesInWithoutItsText() throws {
        let advice = DemoContent.record(.recommendation(value: Recommendation(
            givenBy: nil, givenIn: nil, kind: .test, text: Term("secret test"), reasons: [], due: FuzzyDate(start: "2026-06-03", end: nil, precision: .day, timeZone: nil), repeats: nil, status: .open,
            statusReason: nil, actedOnBy: [], conflictsWith: [])), id: "r", at: now)
        let item = try #require(plan([], .init(events: true, reminders: true, details: true), advice: [advice]).items["advice/r"])
        #expect(item.when == .day("2026-06-03") && item.kind == .reminder)
        #expect(!(item.title + item.notes).contains("secret"))
    }

    /// The clocks change on 29 March in Berlin and on 8 March in New York.
    @Test func daylightSavingAndTravelKeepTheClockOfTheAppointment() {
        func start(_ text: String, _ zone: TimeZone, phone: TimeZone) -> Date? {
            let plan = CalendarPlan.make(.init(appointments: [appointment(text, zone: zone)]), choices: .init(events: true), now: now, zone: phone)
            if case .time(let date, _, _)? = plan.items["event/a"]?.when { return date } else { return nil }
        }
        let utc = TimeZone(identifier: "UTC")!
        #expect(start("2026-03-28T09:00", berlin, phone: berlin) == at("2026-03-28T08:00", utc))
        #expect(start("2026-03-30T09:00", berlin, phone: berlin) == at("2026-03-30T07:00", utc))
        // The phone is in New York; the appointment is still at nine in Berlin.
        #expect(start("2026-03-30T09:00", berlin, phone: newYork) == at("2026-03-30T07:00", utc))
        // An hour that does not exist still gives one definite time.
        #expect(start("2026-03-29T02:30", berlin, phone: berlin) != nil)
    }

}

struct CalendarSyncTests {
    private let choices = CalendarChoices(events: true, reminders: true)
    private func plan(_ records: [Record]) -> CalendarPlan { CalendarPlan.make(.init(appointments: records), choices: choices, now: at("2026-03-20T10:00"), zone: berlin) }
    private func allowed(_ calendar: DemoCalendar = DemoCalendar()) -> DemoCalendar {
        calendar.set(.allowed, for: .event)
        calendar.set(.allowed, for: .reminder)
        return calendar
    }

    @Test func repeatedRunsChangeNothing() async throws {
        let calendar = allowed(), file = folder().appending(path: "links.json"), sync = CalendarSync(store: calendar, file: file)
        let plan = plan([appointment("2026-04-02T09:00"), appointment(nil, status: .toBook, id: "b")])
        for _ in 0..<3 { #expect(try await sync.run(plan, choices: choices) == CalendarReport()) }
        // Also after a restart of the app.
        #expect(try await CalendarSync(store: calendar, file: file).run(plan, choices: choices) == CalendarReport())
        #expect(calendar.items.count == 2 && calendar.writes == 2 && calendar.calendarCount == 2)
    }

    @Test func aChangeUpdatesTheSameEventAndACancellationRemovesIt() async throws {
        let calendar = allowed(), sync = CalendarSync(store: calendar, file: folder().appending(path: "links.json"))
        _ = try await sync.run(plan([appointment("2026-04-02T09:00")]), choices: choices)
        let id = calendar.items[0].id
        _ = try await sync.run(plan([appointment("2026-04-03T11:00")]), choices: choices)
        #expect(calendar.items.map(\.id) == [id])
        #expect(calendar.items[0].item.when == .time(at("2026-04-03T11:00"), minutes: 60, zone: berlin))
        _ = try await sync.run(plan([appointment("2026-04-03T11:00", status: .cancelled)]), choices: choices)
        #expect(calendar.items.isEmpty)
    }

    @Test func anAppointmentThatIsOverStaysInTheCalendar() async throws {
        let calendar = allowed(), sync = CalendarSync(store: calendar, file: folder().appending(path: "links.json"))
        _ = try await sync.run(plan([appointment("2026-04-02T09:00")]), choices: choices)
        _ = try await sync.run(plan([appointment("2026-04-02T09:00", status: .done)]), choices: choices)
        #expect(calendar.items.count == 1)
    }

    @Test func whatTheUserDeletedOrEditedIsLeftAlone() async throws {
        let calendar = allowed(), sync = CalendarSync(store: calendar, file: folder().appending(path: "links.json"))
        let records = [appointment("2026-04-02T09:00", id: "a"), appointment("2026-04-05T09:00", id: "b")]
        _ = try await sync.run(plan(records), choices: choices)
        let (first, second) = (calendar.items[0].id, calendar.items[1].id)
        calendar.deleteByHand(first)
        calendar.edit(second) { $0.item.when = .time(at("2026-04-06T15:00"), minutes: 60, zone: berlin) }
        for _ in 0..<2 {
            let report = try await sync.run(plan(records), choices: choices)
            #expect(report.touched["event/a"] == .deleted)
            guard case .edited(let stored)? = report.touched["event/b"] else { Issue.record("the edit was not seen"); return }
            #expect(stored.item.when == .time(at("2026-04-06T15:00"), minutes: 60, zone: berlin))
        }
        #expect(calendar.items.count == 1 && calendar.writes == 2)

        // Only when the user asks for it.
        try await sync.takeBack("event/a")
        try await sync.takeBack("event/b")
        #expect(try await sync.run(plan(records), choices: choices).touched.isEmpty)
        #expect(calendar.items.count == 2 && calendar.items.contains { $0.id == second && $0.item.when == .time(at("2026-04-05T09:00"), minutes: 60, zone: berlin) })
    }

    @Test func aWithdrawnPermissionStopsWithoutLosingTheLinks() async throws {
        let calendar = allowed(), sync = CalendarSync(store: calendar, file: folder().appending(path: "links.json")), plan = plan([appointment("2026-04-02T09:00"), appointment(nil, status: .toBook, id: "b")])
        _ = try await sync.run(plan, choices: choices)
        calendar.set(.refused, for: .event)
        #expect(try await sync.run(plan, choices: choices).refused == [.event])
        await #expect(throws: (any Error).self) { try await sync.removeAll() }
        calendar.set(.allowed, for: .event)
        #expect(try await sync.run(plan, choices: choices) == CalendarReport())
        #expect(calendar.items.count == 2 && calendar.writes == 2)
    }

    @Test func aDeletedCalendarIsNotMadeAgain() async throws {
        let calendar = allowed(), sync = CalendarSync(store: calendar, file: folder().appending(path: "links.json")), plan = plan([appointment("2026-04-02T09:00")])
        _ = try await sync.run(plan, choices: choices)
        calendar.deleteCalendarByHand()
        #expect(try await sync.run(plan, choices: choices).calendarDeleted.contains(.event))
        #expect(calendar.calendarCount == 0)
    }

    @Test func anInterruptionLeavesNoSecondEvent() async throws {
        let calendar = allowed(), file = folder().appending(path: "links.json"), plan = plan([appointment("2026-04-02T09:00")])
        let id = try calendar.makeCalendar(.event, copies: false)
        // Saved, but the app was killed before it noted the link.
        _ = try calendar.save(plan.items["event/a"]!, id: nil, in: id)
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try JSONEncoder().encode(CalendarSync.State(calendars: ["event": id])).write(to: file)
        _ = try await CalendarSync(store: calendar, file: file).run(plan, choices: choices)
        #expect(calendar.items.count == 1)
    }

    @Test func anUnreadableLinkFileStopsInsteadOfMakingDuplicates() async throws {
        let calendar = allowed(), file = folder().appending(path: "links.json")
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("not json".utf8).write(to: file)
        await #expect(throws: (any Error).self) { try await CalendarSync(store: calendar, file: file).run(plan([appointment("2026-04-02T09:00")]), choices: choices) }
        #expect(calendar.calendarCount == 0)
    }

    @Test func theLinkFileHoldsNoText() async throws {
        let calendar = allowed(), file = folder().appending(path: "links.json")
        _ = try await CalendarSync(store: calendar, file: file).run(plan([appointment("2026-04-02T09:00")]), choices: choices)
        let text = try String(contentsOf: file, encoding: .utf8)
        #expect(!text.contains("appointment") && !text.contains("2026"))
    }
}

@MainActor struct OutsideModelTests {
    @Test func signingOutRemovesTheCalendarAndTheWidget() async throws {
        let calendar = DemoCalendar(), glances = GlanceStore(folder: folder()), model = makeModel(DemoCore(), glances: glances, calendar: calendar)
        await model.start()
        #expect(await model.requestCalendar(.event))
        model.settings.calendar.events = true
        try await model.updateCalendar()
        try await Task.sleep(for: .milliseconds(700))
        #expect(calendar.items.count == 1)
        guard case .ready = glances.read() else { Issue.record("no snapshot"); return }
        try await model.signOut(loseUnsent: false)
        #expect(calendar.calendarCount == 0)
        guard case .empty = glances.read() else { Issue.record("the widgets still show data"); return }
        #expect(model.settings.calendar == CalendarChoices())
    }

    @Test func aRefusedPermissionChangesNothing() async throws {
        let calendar = DemoCalendar(grants: false), model = makeModel(DemoCore(), calendar: calendar)
        await model.start()
        #expect(await !model.requestCalendar(.event))
        model.settings.calendar.events = true
        try await model.updateCalendar()
        #expect(model.calendarReport.refused == [.event] && calendar.calendarCount == 0)
    }

    @Test func whenTheCalendarCannotBeRemovedTheUserIsTold() async throws {
        let calendar = DemoCalendar(), model = makeModel(DemoCore(), calendar: calendar)
        await model.start()
        _ = await model.requestCalendar(.event)
        model.settings.calendar.events = true
        try await model.updateCalendar()
        calendar.set(.refused, for: .event)
        try await model.signOut(loseUnsent: false)
        #expect(model.phase == .signedOut && model.problem != nil)
    }

    @Test func accessEndedClearsTheWidget() async throws {
        let glances = GlanceStore(folder: folder())
        try glances.save(.sample())
        let model = makeModel(DemoCore(session: .accessEnded), glances: glances)
        await model.start()
        try await Task.sleep(for: .milliseconds(700))
        guard case .empty = glances.read() else { Issue.record("still there"); return }
    }

    @Test func theAppLockHidesNamesUntilTheUserAllowsThem() {
        let settings = makeModel(DemoCore()).settings
        #expect(settings.showsWidgetNames)
        settings.faceLock = true
        #expect(!settings.showsWidgetNames)
        settings.widgetNamesChoice = true
        #expect(settings.showsWidgetNames)
    }
}

struct GlanceTests {
    @Test func theFileHoldsNamesOnlyWhenTheyMayBeShown() async throws {
        let core = DemoCore(), folder = folder(), store = GlanceStore(folder: folder)
        func file() throws -> String { try String(contentsOf: folder.appending(path: "glance.json"), encoding: .utf8) }
        try store.save(try await Glances.snapshot(core, showsNames: false))
        for name in ["Medicine", "Dizziness", "Example", "Follow", "Bring", "Condition"] { #expect(try !file().contains(name)) }
        try store.save(try await Glances.snapshot(core, showsNames: true))
        #expect(try file().contains("Follow-up") && file().contains("Example"))
        // Never what it is for, also with names.
        for name in ["Medicine", "Condition"] { #expect(try !file().contains(name)) }
    }

    @Test func anAppointmentThatIsOverIsNotShown() async throws {
        let snapshot = try await Glances.snapshot(DemoCore(), showsNames: true)
        let next = try #require(snapshot.appointment(at: .now))
        #expect(snapshot.appointment(at: next.until) != next)
        #expect(snapshot.changes(after: .now).contains(next.until))
    }

    @Test func anotherTimeZoneOrAClockSetBackMakesItOld() {
        let now = Date.now, snapshot = GlanceSnapshot(made: now, zone: "Europe/Berlin", appointments: [])
        #expect(snapshot.isCurrent(at: now, zone: berlin))
        #expect(snapshot.isCurrent(at: now, zone: TimeZone(identifier: "Europe/Paris")!))
        #expect(!snapshot.isCurrent(at: now, zone: newYork))
        #expect(!snapshot.isCurrent(at: now.addingTimeInterval(-7200), zone: berlin))
        #expect(!snapshot.isCurrent(at: now.addingTimeInterval(8 * 86400), zone: berlin))
    }

    @Test @MainActor func aButtonWaitsUntilTheRecordsAreOpen() async throws {
        let model = makeModel(DemoCore())
        model.open(GlanceDoor.scan)
        #expect(!model.isScanning)
        await model.start()
        #expect(model.isScanning)
        // What the user is doing is not replaced.
        model.open(GlanceDoor.ask)
        #expect(!model.isAsking)
    }

    @Test @MainActor func aButtonDoesNothingWithoutAnAccount() async throws {
        let model = makeModel(DemoCore(session: .noAccount))
        await model.start()
        model.open(GlanceDoor.ask)
        #expect(!model.isAsking)
    }
}

@MainActor struct WidgetPictureTests {
    /// The Mac ignores the text size, so `scripts/screens.sh` draws them on the simulator as well.
    @Test(arguments: WidgetPictures.Look.allCases) func draws(_ look: WidgetPictures.Look) throws {
        #expect(try WidgetPictures.draw(look, to: nil) == 8)
    }
}
