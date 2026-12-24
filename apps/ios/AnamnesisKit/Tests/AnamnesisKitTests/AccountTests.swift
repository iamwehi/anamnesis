import AnamnesisCore
import AnamnesisDemo
import AnamnesisGlance
import Foundation
import Testing
@testable import AnamnesisKit

/// Counts the prompts, and lets one be cancelled.
@MainActor private final class CountingPasskeys: PasskeyPerforming {
    var made = 0, used = 0, cancelsNext = false
    var isFromAnotherDevice = false
    private func prompt() throws { if cancelsNext { cancelsNext = false; throw CancellationError() } }
    func register(optionsJSON: String) async throws -> String { try prompt(); made += 1; return "{}" }
    func signIn(optionsJSON: String) async throws -> String { try prompt(); used += 1; return isFromAnotherDevice ? #"{"authenticatorAttachment":"cross-platform"}"# : "{}" }
}

@MainActor struct AccountTests {
    private func open(_ core: DemoCore, _ passkeys: CountingPasskeys = CountingPasskeys()) async -> AppModel {
        let model = makeModel(core, passkeys: passkeys)
        await model.start()
        return model
    }

    @Test func signingUpIsOnePrompt() async throws {
        let core = DemoCore(session: .noAccount), passkeys = CountingPasskeys(), model = await open(core, passkeys)
        #expect(model.phase == .signedOut)
        try await model.signUp()
        #expect(model.phase == .firstScan && passkeys.made == 1 && passkeys.used == 0)
        #expect(try await core.list(kind: .course).isEmpty)
    }

    @Test func aPasskeyThatOpensLaterIsAskedOnceMore() async throws {
        let core = DemoCore(session: .noAccount, failures: .init(passkey: .opensAtSignIn)), passkeys = CountingPasskeys(), model = await open(core, passkeys)
        try await model.signUp()
        #expect(model.phase == .confirming)
        passkeys.cancelsNext = true
        await #expect(throws: CancellationError.self) { try await model.confirmPasskey() }
        #expect(model.phase == .confirming, "goes on from the same point")
        try await model.confirmPasskey()
        #expect(model.phase == .firstScan && passkeys.made == 1 && passkeys.used == 1)
    }

    @Test func aSecondPasskeyMayNeedItsConfirmationToo() async throws {
        let core = DemoCore(failures: .init(passkey: .opensAtSignIn)), passkeys = CountingPasskeys(), model = await open(core, passkeys)
        #expect(try await !model.addPasskey())
        passkeys.cancelsNext = true
        await #expect(throws: CancellationError.self) { try await model.confirmPasskey() }
        try await model.confirmPasskey()
        #expect(model.phase == .ready && passkeys.made == 1)
        await #expect(throws: AppError.self) { try await model.confirmPasskey() }
    }

    @Test func aPasskeyThatCannotOpenTheRecordsMakesNoAccount() async throws {
        let core = DemoCore(session: .noAccount, failures: .init(passkey: .never)), model = await open(core)
        await #expect { try await model.signUp() } throws: { if case AppError.PasskeyUnsuitable = $0 { true } else { false } }
        #expect(model.phase == .signedOut)
        #expect(await core.state() == .noAccount)
    }

    @Test func aNewPhoneNeedsOnlyThePasskey() async throws {
        let core = DemoCore(session: .noAccount), passkeys = CountingPasskeys(), model = await open(core, passkeys)
        try await model.signIn()
        #expect(model.phase == .ready && passkeys.used == 1)
        #expect(try await !core.list(kind: .course).isEmpty)
    }

    @Test func thePasskeyOfAnotherPhoneIsFollowedByOneOffer() async throws {
        let core = DemoCore(session: .noAccount), passkeys = CountingPasskeys(), model = await open(core, passkeys)
        passkeys.isFromAnotherDevice = true
        try await model.signIn()
        #expect(model.phase == .offeringPasskey)
        #expect(try await model.addPasskey())
        await model.enter()
        #expect(model.phase == .ready && passkeys.used == 1, "the sign-in was fresh enough")
        await model.start()
        #expect(model.phase == .ready)
    }

    @Test func aPhoneIsNeverLockedOut() async throws {
        let core = DemoCore(session: .noAccount, failures: .init(othersMustSignOut: true)), passkeys = CountingPasskeys(), model = await open(core, passkeys)
        try await model.signIn()
        #expect(model.phase == .othersMustSignOut)
        #expect(try await model.signOutElsewhere() == nil)
        await model.enter()
        #expect(model.phase == .ready && passkeys.used == 1)
    }

    @Test func protectedActionsAskForThePasskeyOnce() async throws {
        let core = DemoCore(), passkeys = CountingPasskeys(), model = await open(core, passkeys)
        #expect(try await model.signOutElsewhere() == nil)
        #expect(passkeys.used == 1)
        #expect(await core.agents().allSatisfy(\.ended))
        #expect(try await model.addPasskey())
        #expect(passkeys.used == 1 && passkeys.made == 1)
    }

    @Test func withoutThePasskeyNothingProtectedHappens() async throws {
        let core = DemoCore(), passkeys = CountingPasskeys(), model = await open(core, passkeys)
        for action in [{ _ = try await model.signOutElsewhere() }, { try await model.deleteAccount() }, { _ = try await model.addPasskey() }] as [@MainActor () async throws -> Void] {
            passkeys.cancelsNext = true
            await #expect(throws: CancellationError.self) { try await action() }
        }
        #expect(model.standing == .normal && passkeys.made == 0)
        #expect(await core.agents().contains { !$0.ended })
    }

    @Test func whatGetsLostIsShownBeforeTheLastStep() async throws {
        let core = DemoCore(failures: .init(losesRecords: true)), model = await open(core)
        #expect(try await model.signOutElsewhere() == DemoCore.lost)
        #expect(await core.agents().contains { !$0.ended }, "nothing happened yet")
        #expect(try await model.finishSignOutElsewhere(agreed: DemoCore.lost) == nil)
        #expect(await core.agents().allSatisfy(\.ended))
        // Offered once, and gone after that.
        let left = await model.unreadable()
        #expect(left == DemoCore.lost)
        try await model.deleteUnreadable(left)
        #expect(await model.unreadable().isEmpty)
    }

    @Test func aLostFileIsNotTheAgreementToLoseTheRecord() {
        func lost(_ record: String, _ versions: UInt32) -> UnreadableRecord { UnreadableRecord(record: record, collection: .general, at: nil, versions: versions) }
        #expect([lost("a", 0)].covers([lost("a", 0)]) && [lost("a", 2)].covers([lost("a", 0)]))
        #expect(![lost("a", 0)].covers([lost("a", 1)]) && ![lost("a", 2)].covers([lost("b", 0)]))
    }

    @Test func goingBackLetsTheOtherPhonesGoOn() async throws {
        let core = DemoCore(failures: .init(losesRecords: true)), model = await open(core)
        _ = try await model.signOutElsewhere()
        #expect(await core.holds)
        await model.letOthersGoOn()
        await model.letOthersGoOn()
        #expect(await !core.holds)
        #expect(await core.cancelled == 1)
        // Nothing is held after it is done.
        _ = try await model.signOutElsewhere()
        _ = try await model.finishSignOutElsewhere(agreed: DemoCore.lost)
        await model.letOthersGoOn()
        #expect(await core.cancelled == 1)
    }

    @Test func afterTooMuchTimeItStartsAgainWithTheCheck() async throws {
        let core = DemoCore(failures: .init(losesRecords: true)), passkeys = CountingPasskeys(), model = await open(core, passkeys)
        _ = try await model.signOutElsewhere()
        await core.forgetPasskey()
        // The user has agreed to nothing yet, so the list is shown again.
        #expect(try await model.finishSignOutElsewhere(agreed: []) == DemoCore.lost)
        #expect(await core.agents().contains { !$0.ended })
        await core.forgetPasskey()
        #expect(try await model.finishSignOutElsewhere(agreed: DemoCore.lost) == nil)
        #expect(passkeys.used == 3)
        #expect(await core.agents().allSatisfy(\.ended))
    }

    @Test func itGoesOnAfterTheAppWasInTheBackground() async throws {
        let core = DemoCore(), model = await open(core)
        await core.set(isOffline: true)
        // Without a trip to the background, being offline is told at once.
        await #expect(throws: AppError.self) { _ = try await model.signOutElsewhere() }
        await core.set(isOffline: false)
        _ = try await model.addPasskey()
        await core.set(isOffline: true)
        model.wentAway()
        let work = Task { try await model.signOutElsewhere() }
        try await Task.sleep(for: .milliseconds(100))
        await core.set(isOffline: false)
        await model.becameActive()
        #expect(try await work.value == nil)
        #expect(await core.agents().allSatisfy(\.ended))
    }

    @Test func aRestoredServerLeavesTheChoiceToTheUser() async throws {
        let core = DemoCore(session: .logChanged, failures: .init(serverRestored: true)), passkeys = CountingPasskeys(), model = await open(core, passkeys)
        try await model.signIn()
        #expect(model.phase == .serverRestored)
        #expect(await core.agents().contains { !$0.ended }, "nothing starts by itself")
        // Not now: the records stay readable.
        await model.enter()
        #expect(model.phase == .stopped(.logChanged) && model.hasRecords)
        try await model.signIn()
        #expect(try await model.signOutElsewhere() == nil)
        await model.enter()
        #expect(model.phase == .ready && passkeys.used == 2, "the sign-in counts")
    }

    @Test func aRestoredServerComesBeforeAnotherProtectedAction() async throws {
        let core = DemoCore(failures: .init(serverRestored: true)), model = await open(core)
        await #expect(throws: CancellationError.self) { try await model.deleteAccount() }
        #expect(model.phase == .serverRestored && model.standing == .normal)
    }

    @Test func aNewPasskeyCanAlsoFindTheRestoredServer() async throws {
        let core = DemoCore(), model = await open(core)
        _ = try await model.addPasskey()
        await core.goBack()
        await #expect(throws: CancellationError.self) { _ = try await model.addPasskey() }
        #expect(model.phase == .serverRestored)
    }

    @Test func whatWasAddedMeanwhileWaitsForTheUser() async throws {
        let core = DemoCore(failures: .init(serverRestored: true)), model = await open(core)
        let before = try await CheckData.load(core).count, conditions = try await core.list(kind: .condition).count
        #expect(try await core.lateEntries().isEmpty)
        #expect(try await model.signOutElsewhere() == nil)
        #expect(await model.hasLateEntries())
        let late = try await core.lateEntries()
        #expect(late.count == 3 && late[0].who == "Old assistant" && late[1].who.contains("stolen") && late[1].isRemoval)
        // One line on the Home screen, and nothing counts yet.
        #expect(try await CheckData.load(core).count == before + 1)
        #expect(try await !core.list(kind: .allergy).contains { $0.id == late[0].entry.id })
        _ = try await core.keepLateEntry(versionId: late[0].entry.envelope.versionId)
        try await core.discardLateEntry(versionId: late[1].entry.envelope.versionId)
        try await core.discardLateEntry(versionId: late[2].entry.envelope.versionId)
        #expect(try await core.list(kind: .allergy).contains { $0.id == late[0].entry.id })
        #expect(try await core.list(kind: .condition).count == conditions)
        #expect(await !model.hasLateEntries())
        #expect(try await CheckData.load(core).count == before)
    }

    @Test func aLateEntryWaitsForTheOneItBelongsTo() async throws {
        let core = DemoCore(), model = await open(core)
        func late(_ body: RecordBody) -> LateEntry { LateEntry(entry: DemoContent.record(body, at: .now), current: nil, agentName: nil, at: nil) }
        let symptom = late(.symptom(value: Symptom(name: Term("Symptom Q"), began: nil, ended: nil, bodySite: nil, pattern: nil, suspectedCauses: [], checkIn: nil)))
        let note = late(.symptomEntry(value: SymptomEntry(symptom: symptom.entry.id, happenedAt: .minute(.now), severity: 4, count: nil, triggers: [], related: [])))
        await core.add(late: symptom)
        await core.add(late: note)
        do { try await model.keepLate(note.entry.envelope.versionId); Issue.record("kept too early") } catch let problem as Problem {
            #expect(problem.message.contains("belongs to first"))
        }
        #expect(try await core.lateEntries().count == 2, "nothing changed")
        try await model.keepLate(symptom.entry.envelope.versionId)
        try await model.keepLate(note.entry.envelope.versionId)
        #expect(try await core.lateEntries().isEmpty)
    }

    @Test func whoWroteALateEntryIsNeverTakenFromTheEntry() async throws {
        let entry = DemoContent.record(.allergy(value: Allergy(substance: Term("Substance Q"), kind: .allergy, reaction: nil, severity: .moderate, certainty: .confirmed, firstSeen: nil, status: .active)), at: .now, source: .myself, state: .enteredInError)
        let late = LateEntry(entry: entry, current: nil, agentName: nil, at: Date.now.timestamp)
        #expect(late.who == "Another phone: one of yours, or a stolen one" && late.when != nil)
        #expect(late.title == "Substance Q, marked as wrong")
    }

    @Test func afterADecisionTheOlderVersionIsShown() async throws {
        let core = DemoCore(), model = await open(core)
        func late(_ name: String) -> LateEntry { LateEntry(entry: DemoContent.record(.condition(value: Condition(name: Term(name), status: .active, began: nil, ended: nil, bodySite: nil, diagnosedIn: nil)), id: "same", at: .now), current: nil, agentName: nil, at: nil) }
        let older = late("Older"), newer = late("Newer")
        await core.add(late: newer)
        await core.whenDecided(newer.entry.envelope.versionId, show: older)
        let before = model.revision
        try await model.discardLate(newer.entry.envelope.versionId)
        #expect(model.revision > before, "every list on the screen is read again")
        #expect(try await core.lateEntries().map(\.title) == ["Older"])
    }

    @Test func aLateDocumentShowsItsOwnPages() async throws {
        let core = DemoCore(failures: .init(serverRestored: true)), model = await open(core)
        _ = try await model.signOutElsewhere()
        let late = try #require(try await core.lateEntries().first { $0.entry.kind == .document }), version = late.entry.envelope.versionId
        #expect(late.current?.id == late.entry.id, "the user has a document with the same id")
        #expect(try await DocumentPage.load(core, .late(versionId: version), 0).data == DemoCore.latePage)
        #expect(try await DocumentPage.load(core, .document(late.entry.id), 0).data != DemoCore.latePage)
        try await core.discardLateEntry(versionId: version)
        await #expect(throws: Problem.self) { try await DocumentPage.load(core, .late(versionId: version), 0) }
    }

    @Test func oldFilesStayUntilTheUserDeletesThem() async throws {
        let core = DemoCore(failures: .init(serverRestored: true)), model = await open(core)
        _ = try await model.signOutElsewhere()
        let files = await model.olderFiles()
        #expect(files.first?.files == 20)
        #expect(await model.olderFiles() == files)
        try await model.deleteOlderFiles(files)
        #expect(await model.olderFiles().isEmpty)
    }

    @Test(arguments: [SessionState.accessEnded, .closing, .logChanged])
    func recordsStayReadableAndNothingIsErased(_ state: SessionState) async throws {
        let core = DemoCore(session: state), model = await open(core)
        #expect(model.phase == .stopped(model.standing) && model.standing != .normal && model.hasRecords)
        model.lookAtRecords()
        #expect(model.phase == .ready)
        let before = try await core.list(kind: .symptomEntry).count
        let symptom = try #require(try await core.list(kind: .symptom).first)
        _ = try await core.create(draft: Draft(.symptomEntry(value: SymptomEntry(symptom: symptom.id, happenedAt: .minute(.now), severity: 3, count: nil, triggers: [], related: []))))
        #expect(try await core.list(kind: .symptomEntry).count == before + 1)
        #expect(model.phase == .ready)
    }

    @Test func signingInAgainKeepsWhatWasNotSent() async throws {
        let core = DemoCore(), model = await open(core)
        await core.endAccess()
        await model.refreshPhase()
        #expect(model.phase == .ready && model.standing == .accessEnded, "nobody is interrupted while typing")
        let symptom = try #require(try await core.list(kind: .symptom).first)
        _ = try await core.create(draft: Draft(.symptomEntry(value: SymptomEntry(symptom: symptom.id, happenedAt: .minute(.now), severity: 3, count: nil, triggers: [], related: []))))
        let count = try await core.list(kind: .symptomEntry).count
        try await model.signIn()
        #expect(model.phase == .ready && model.standing == .normal)
        #expect(try await core.list(kind: .symptomEntry).count == count)
    }

    @Test func deletingCanBeTakenBack() async throws {
        let core = DemoCore(), model = await open(core)
        try await model.deleteAccount()
        guard case .stopped(.closing(let date?)) = model.phase else { Issue.record("the date must be shown"); return }
        #expect(date > .now)
        try await model.keepAccount()
        #expect(model.phase == .ready && model.standing == .normal)
    }

    @Test func signingOutOfflineAsksBeforeItLosesAnything() async throws {
        let core = DemoCore(), model = await open(core)
        await core.set(isOffline: true)
        await #expect(throws: AppError.self) { try await model.signOut(loseUnsent: false) }
        #expect(model.phase == .ready)
        #expect(try await !core.list(kind: .course).isEmpty)
        try await model.signOut(loseUnsent: true)
        #expect(model.phase == .signedOut)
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

    @Test func aSignInLoadsWhatIsNew() async throws {
        let core = DemoCore(session: .noAccount), passkeys = CountingPasskeys(), model = await open(core, passkeys)
        let before = await core.syncs
        try await model.signIn()
        #expect(await core.syncs > before)
        // Also when it only confirms a protected action.
        let other = DemoCore(), confirming = await open(other), first = await other.syncs
        #expect(try await confirming.addPasskey())
        #expect(await other.syncs > first)
    }
}
