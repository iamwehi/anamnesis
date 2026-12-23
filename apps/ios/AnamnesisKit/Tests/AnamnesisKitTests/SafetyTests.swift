import AnamnesisCore
import AnamnesisDemo
import AnamnesisGlance
import Foundation
import Testing
@testable import AnamnesisKit

/// What happens to the account: ended access, a theft, a deletion, new words.
@MainActor struct SafetyTests {
    @Test(arguments: [SessionState.accessEnded, .frozen, .closing, .logChanged])
    func recordsStayReadableAndNothingIsErased(_ state: SessionState) async throws {
        let core = DemoCore(session: state), model = makeModel(core)
        await model.start()
        #expect(model.phase == .ready)
        #expect(model.standing != .normal)
        #expect(try await !core.list(kind: .course).isEmpty)
        // Still writable.
        let before = try await core.list(kind: .symptomEntry).count
        let symptom = try #require(try await core.list(kind: .symptom).first)
        await model.handle(.init(.symptom(symptom.id, 3)))
        #expect(try await core.list(kind: .symptomEntry).count == before + 1)
    }

    @Test func joiningAgainAndSayingNoKeepsEverything() async throws {
        let core = DemoCore(session: .accessEnded), model = makeModel(core)
        await model.start()
        let count = try await core.list(kind: .course).count
        _ = try await core.beginJoin()
        try await model.finishJoin()
        #expect(model.phase == .comparing(words: DemoCore.fingerprintWords))
        try await model.wordsDiffer()
        #expect(model.phase == .ready && model.standing == .accessEnded)
        #expect(try await core.list(kind: .course).count == count)
    }

    @Test func joiningAgainAndSayingYesGoesBackToNormal() async throws {
        let core = DemoCore(session: .logChanged), model = makeModel(core)
        await model.start()
        _ = try await core.beginJoin()
        try await model.finishJoin()
        try await model.wordsMatch()
        #expect(model.phase == .ready && model.standing == .normal)
    }

    @Test func aTheftIsHandledStepByStep() async throws {
        let core = DemoCore(), model = makeModel(core)
        await model.start()
        await #expect(throws: AppError.self) { try await model.beginReplacement(oldWords: "wrong words") }
        #expect(model.phase == .ready)
        try await model.beginReplacement(oldWords: "  " + DemoCore.words.uppercased() + "\n")
        #expect(model.phase == .replacing(PendingReplacement(newWords: DemoCore.newWords, sent: false)))
        // The app is closed here. The same words come back.
        await model.start()
        #expect(model.phase == .replacing(PendingReplacement(newWords: DemoCore.newWords, sent: false)))
        try await model.finishReplacement()
        guard case .replaced(let reconnect) = model.phase else { Issue.record("the last pages are missing"); return }
        #expect(reconnect.devices.map(\.name) == ["Example iPad"] && reconnect.agents.map(\.name) == ["Example assistant"])
        try await model.finishedReconnecting(all: false)
        #expect(model.phase == .ready && model.reconnect == reconnect)
        try await model.finishedReconnecting(all: true)
        #expect(model.reconnect == nil)
    }

    @Test func aLostAnswerCanOnlyBeFinished() async throws {
        let core = DemoCore(failures: .init(isOffline: true))
        await core.prepare(replacement: PendingReplacement(newWords: DemoCore.newWords, sent: false))
        let model = makeModel(core)
        await model.start()
        await #expect(throws: AppError.self) { try await model.finishReplacement() }
        #expect(model.phase == .replacing(PendingReplacement(newWords: DemoCore.newWords, sent: true)))
        await #expect(throws: AppError.self) { try await model.cancelReplacement() }
    }

    @Test func theNewWordsAreCalledVoidWhenAnotherDeviceWasFaster() async throws {
        let core = DemoCore(), model = makeModel(core)
        await model.start()
        try await model.beginReplacement(oldWords: DemoCore.words)
        await core.prepare(replacement: nil)
        await #expect { try await model.finishReplacement() } throws: { ($0 as? Problem)?.message.contains("not valid") == true }
        guard case .replacing = model.phase else { return }
        Issue.record("the void words are still shown")
    }

    @Test func deletingKeepsTheRecordsAndCanBeCancelledWithTheWords() async throws {
        let core = DemoCore(), model = makeModel(core)
        await model.start()
        try await model.deleteAccount()
        guard case .closing(let date?) = model.standing else { Issue.record("no date"); return }
        #expect(model.phase == .ready && date > .now)
        await #expect(throws: AppError.self) { try await model.cancelDeletion(words: "wrong") }
        try await model.cancelDeletion(words: DemoCore.words)
        #expect(model.standing == .normal)
        try await model.deleteAccount()
        try await model.deleteAccountNow(words: DemoCore.words)
        #expect(model.phase == .signedOut)
    }

    @Test func aMoveSurvivesARestartAndKeepsTheOldAccount() async throws {
        let core = DemoCore(), model = makeModel(core)
        await model.start()
        try await model.beginMove()
        #expect(model.phase == .moving(PendingMove(newWords: DemoCore.newWords)))
        await model.start()
        #expect(model.phase == .moving(PendingMove(newWords: DemoCore.newWords)))
        try await model.runMove { _, _ in }
        guard case .moved = model.phase else { Issue.record("not finished"); return }
        try await model.finishedReconnecting(all: true)
        #expect(model.phase == .ready && model.hasOldAccount)
        try await model.forgetOldAccount()
        #expect(!model.hasOldAccount)
    }

    @Test func calendarAndWidgetsFollowAMoveWithoutDuplicates() async throws {
        let calendar = DemoCalendar(), glances = GlanceStore(folder: FileManager.default.temporaryDirectory.appending(path: "move-" + UUID().uuidString, directoryHint: .isDirectory))
        let model = makeModel(DemoCore(), glances: glances, calendar: calendar)
        await model.start()
        _ = await model.requestCalendar(.event)
        model.settings.calendar.events = true
        try await model.updateCalendar()
        let items = calendar.items, writes = calendar.writes
        #expect(!items.isEmpty)
        try await model.beginMove()
        try glances.clear()
        try await model.runMove { _, _ in }
        try await model.updateCalendar()
        #expect(calendar.items == items && calendar.writes == writes && calendar.calendarCount == 1)
        try await Task.sleep(for: .milliseconds(900))
        guard case .ready = glances.read() else { Issue.record("the widgets were not rebuilt"); return }
    }

    @Test func stoppingAMoveChangesNothing() async throws {
        let model = makeModel(DemoCore())
        await model.start()
        try await model.beginMove()
        try await model.abandonMove()
        #expect(model.phase == .ready && !model.hasOldAccount)
    }

    @Test func theWordsCheckNeedsAllWords() async throws {
        let core = DemoCore()
        await core.prepare(isWordsCheckDue: true)
        let model = makeModel(core)
        await model.start()
        #expect(model.isWordsCheckDue)
        #expect(try await !model.checkWords("amber river"))
        #expect(model.isWordsCheckDue)
        #expect(try await model.checkWords(DemoCore.words))
        #expect(!model.isWordsCheckDue)
    }

    @Test func aConflictIsSettledOnlyForTheVersionsOnScreen() async throws {
        let core = DemoCore()
        let clash = try #require(await core.conflicts().first)
        await #expect(throws: AppError.self) {
            try await core.resolveConflict(record: clash.record, mineVersionId: clash.mine.envelope.versionId, theirsVersionId: "newer", keepMine: true)
        }
        #expect(await core.conflicts().count == 1)
        try await core.resolveConflict(record: clash.record, mineVersionId: clash.mine.envelope.versionId, theirsVersionId: clash.theirs.envelope.versionId, keepMine: false)
        #expect(try await core.get(id: clash.record)?.body == clash.theirs.body)
    }
}
