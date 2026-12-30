import AnamnesisCore
import AnamnesisDemo
import Foundation
import Testing
@testable import AnamnesisKit

@MainActor struct FeelingTests {
    private func note(_ core: DemoCore, _ name: String) async throws -> FeelingNote {
        FeelingNote(core: core, choice: FeelingChoice(name: name, record: FeelingChoice.find(name, in: try await core.list(kind: .symptom))))
    }
    private func entries(_ core: DemoCore, _ symptom: String) async throws -> [Record] {
        try await core.list(kind: .symptomEntry).filter { if case .symptomEntry(let entry) = $0.body { entry.symptom == symptom } else { false } }
    }

    @Test func theFirstHeadacheMakesTheSymptomAndTheSecondUsesIt() async throws {
        let core = DemoCore(content: .empty)
        #expect(try await FeelingChoice.load(core).recent.isEmpty)
        let first = try await note(core, "Headache")
        try await first.choose(4)
        #expect(first.strength == 4)
        let symptom = try #require(try await core.list(kind: .symptom).first)
        #expect(try await FeelingChoice.load(core).recent.map(\.name) == ["Headache"])
        #expect(try await !FeelingChoice.load(core).common.contains { $0.name == "Headache" })

        let second = try await note(core, " headache ")
        try await second.choose(6)
        #expect(try await core.list(kind: .symptom).count == 1)
        #expect(try await entries(core, symptom.id).count == 2)
    }

    @Test func anotherTapCorrectsAndDoesNotAdd() async throws {
        let core = DemoCore(), note = try await note(core, "Headache"), symptom = try #require(note.symptom), before = try await entries(core, symptom.id).count
        try await note.choose(4)
        try await note.choose(7)
        #expect(note.strength == 7)
        #expect(try await entries(core, symptom.id).count == before + 1)
    }

    @Test func undoLeavesNothingInTheLists() async throws {
        let core = DemoCore(content: .empty), note = try await note(core, "Itching")
        try await note.choose(3)
        try await note.setGone(true)
        try await note.undo()
        #expect(note.entry == nil && note.strength == nil && !note.isGone)
        #expect(try await core.list(kind: .symptom).isEmpty)
        #expect(try await core.list(kind: .symptomEntry).isEmpty)
        // And then it can be noted after all.
        try await note.choose(2)
        #expect(try await core.list(kind: .symptom).count == 1)
    }

    @Test func undoWorksOffline() async throws {
        let core = DemoCore(failures: .init(isOffline: true)), note = try await note(core, "Headache"), symptom = try #require(note.symptom), before = try await entries(core, symptom.id).count
        try await note.choose(5)
        try await note.undo()
        #expect(try await entries(core, symptom.id).count == before)
        #expect(try await core.list(kind: .symptom).contains { $0.id == symptom.id })
    }

    @Test func theNoteAndTheTimeAreKept() async throws {
        let core = DemoCore(), note = try await note(core, "Headache"), yesterday = Day.adding(-1, to: .now)
        try await note.choose(5)
        try await note.change(note: "  After lunch ", date: yesterday)
        let id = try #require(note.entry?.id), saved = try #require(try await core.get(id: id))
        #expect(saved.envelope.note == "After lunch")
        guard case .symptomEntry(let entry) = saved.body else { Issue.record("not an entry"); return }
        #expect(entry.happenedAt.start == Day.minuteString(yesterday) && entry.severity == 5)
        // Nothing new: no new version.
        try await note.change(note: "After lunch", date: note.date)
        #expect(note.entry?.envelope.versionId == saved.envelope.versionId)
    }

    @Test func whatIsGoneLeavesHomeAndComesBackWhenItIsNotedAgain() async throws {
        let core = DemoCore(), first = try await note(core, "Headache")
        try await first.choose(0)
        try await first.setGone(true)
        #expect(try await !SymptomGlance.load(core).contains { $0.symptom.title == "Headache" })
        #expect(try await !FeelingChoice.load(core).recent.contains { $0.name == "Headache" })
        let again = try await note(core, "Headache")
        try await again.choose(4)
        #expect(try await SymptomGlance.load(core).first?.symptom.title == "Headache")
        // Undone: it is gone again, as before.
        try await again.undo()
        #expect(try await !SymptomGlance.load(core).contains { $0.symptom.title == "Headache" })
    }

    @Test func homeShowsWhatIsThereAndEmptyDaysStayEmpty() async throws {
        let data = try await HomeData.load(DemoCore())
        #expect(data.feelings.count == 3 && !data.medicines.isEmpty && data.medicines.allSatisfy { $0.status == .active })
        for glance in data.feelings {
            #expect(glance.series.days.count < SymptomGlance.days)
            for (a, b) in zip(glance.series.days, glance.series.days.dropFirst()) where Day.between(a.date, b.date) > 1 { #expect(a.run != b.run) }
        }
        let empty = try await HomeData.load(DemoCore(content: .empty))
        #expect(empty.feelings.isEmpty && empty.medicines.isEmpty && empty.coming.isEmpty)
    }

    @Test func showAllIsThereOnlyWhenSomethingIsLeftOut() async throws {
        let core = DemoCore()
        #expect(try await !HomeData.load(core).hasMore)
        try await note(core, "Cough").choose(2)
        let data = try await HomeData.load(core)
        #expect(data.hasMore && data.feelings.count == 4)
        // The one just noted is among the three on Home.
        #expect(data.feelings.first?.symptom.title == "Cough")
    }

    @Test func withinOneMinuteTheOneWrittenLastComesFirst() async throws {
        let symptom = try await DemoCore().list(kind: .symptomEntry)[0]
        func entry(_ id: String, felt: String, written: Int64) -> Record {
            var record = symptom
            record.envelope.recordedAt = written
            if case .symptomEntry(var value) = record.body { value.symptom = id; value.happenedAt.start = felt; record.body = .symptomEntry(value: value) }
            return record
        }
        let lately = Lately([entry("a", felt: "2026-05-01T08:00", written: 5), entry("b", felt: "2026-05-01T08:00", written: 6), entry("c", felt: "2026-04-01T08:00", written: 9)])
        #expect(["c", "none", "a", "b"].sorted(by: lately.isBefore) == ["b", "a", "c", "none"])
    }

    @Test func everyStrengthHasOneWord() {
        #expect(Strength.groups.flatMap(Array.init) == Array(0...10))
        for group in Strength.groups { #expect(Set(group.map(Strength.word)).count == 1) }
    }

    @Test func aTypedEmergencyGetsTheFixedSentence() {
        #expect(emergencyNote(message: "chest pain") != nil)
        for name in FeelingChoice.common { #expect(emergencyNote(message: name) == nil, "\(name)") }
    }

    // MARK: The reminder

    @Test func theReminderNamesNoSymptomAndThereIsOnlyOne() async throws {
        let calendar = DemoCalendar(), model = makeModel(DemoCore(), calendar: calendar)
        await model.start()
        #expect(try await model.addFeelingReminder(at: "19:00"))
        #expect(try await model.addFeelingReminder(at: "20:30"))
        #expect(calendar.alarms.map { $0.title + " " + $0.time } == ["How do you feel? 20:30"])
        #expect(model.medicines.asksFeeling)
        // The medicines do not touch it.
        try await model.updateMedicines()
        #expect(calendar.alarms.count == 1 && model.notice == nil)
        try await model.removeFeelingReminder()
        #expect(calendar.alarms.isEmpty && !model.medicines.asksFeeling)
    }

    @Test func signingOutTakesTheReminderAway() async throws {
        let calendar = DemoCalendar(), model = makeModel(DemoCore(), calendar: calendar)
        await model.start()
        _ = try await model.addFeelingReminder(at: "19:00")
        try await model.signOut(loseUnsent: false)
        #expect(calendar.alarms.isEmpty && calendar.calendarCount == 0)
    }
}
