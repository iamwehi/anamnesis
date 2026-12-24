import AnamnesisCore
import AnamnesisDemo
import Foundation
import Testing
@testable import AnamnesisKit

private func proposal(_ body: RecordBody, _ id: String, note: String? = nil, current: RecordBody? = nil) -> Proposal {
    Proposal(
        proposed: DemoContent.record(body, id: id, at: .now, source: .aiScan, state: .proposed, documents: ["paper"], note: note),
        current: current.map { DemoContent.record($0, id: id, at: .now) }, agentName: nil)
}
private func condition(_ id: String, note: String? = nil, current: RecordBody? = nil) -> Proposal {
    proposal(.condition(value: Condition(name: Term(id), status: .active, began: nil, ended: nil, bodySite: nil, diagnosedIn: nil)), id, note: note, current: current)
}
private func course(_ id: String) -> Proposal { proposal(.course(value: Course(ingredients: [Term(id)], reasons: [], startedBy: nil, goal: nil)), id) }
private func product(_ id: String) -> Proposal { proposal(.product(value: Product(brand: Term(id), ingredients: [], form: .tablet, country: nil, category: .unknown)), id) }
private func regimen(_ id: String, _ course: String, _ product: String?, dose: String? = "5", note: String? = nil) -> Proposal {
    proposal(.regimen(value: Regimen(
        course: course, change: .start, effectiveFrom: .day(.now), product: product, dose: dose.map { Quantity(value: $0, unit: "mg", comparator: nil) }, route: nil,
        schedule: Schedule(kind: .daily(times: ["08:00"], meals: []), end: nil), instructions: nil, reason: nil, becauseOf: [], decidedBy: .unknown, decidedIn: nil)), id, note: note)
}

struct FindingTests {
    @Test func aMedicineIsOneThingInTheOrderThatSaves() throws {
        let found = Finding.make([regimen("r", "c", "p"), condition("other"), course("c"), product("p")], needs: ["r": ["c", "p", "a fact"]])
        #expect(found.count == 2)
        let medicine = try #require(found.first { $0.kind == .course })
        #expect(medicine.records.count == 3 && medicine.records.last?.id == "r")
        #expect(medicine.title([:]) == "c" && medicine.isClear)
        #expect(medicine.detail()?.contains("5\u{a0}mg") == true)
    }

    @Test func whatIsUnsureOrChangesARecordIsAsked() {
        #expect(!Finding.make([condition("a", note: "Smudged")], needs: [:])[0].isClear)
        #expect(!Finding.make([condition("a", current: condition("a").proposed.body)], needs: [:])[0].isClear)
        let noDose = Finding.make([course("c"), regimen("r", "c", nil, dose: nil)], needs: ["r": ["c"]])[0]
        #expect(!noDose.isClear && noDose.lacksDose)
        #expect(noDose.detail()?.contains("Dose not known") == true)
        #expect(Finding.make([condition("a")], needs: [:])[0].isClear)
    }

    /// Otherwise one tap would try to save something whose basis is still open.
    @Test func whatNeedsSomethingUnsureIsAskedToo() {
        let found = Finding.make([condition("c"), condition("b"), condition("a", note: "Smudged")], needs: ["c": ["b"], "b": ["a"]])
        #expect(found.map(\.id) == ["a", "b", "c"] && found.allSatisfy { !$0.isClear })
        #expect(Finding.dependents(of: found[0], in: found).map(\.id) == ["b", "c"])
        #expect(Finding.dependents(of: found[2], in: found).isEmpty)
    }

    @Test func twoThatNeedEachOtherAreOne() {
        let found = Finding.make([condition("a"), condition("b"), condition("c")], needs: ["a": ["b"], "b": ["a"], "c": ["a"]])
        #expect(found.count == 2 && found[0].records.count == 2 && found[1].needs == [found[0].id])
    }

    @Test func twoMedicinesMayShareAProduct() {
        let found = Finding.make([course("c1"), course("c2"), product("p"), regimen("r1", "c1", "p"), regimen("r2", "c2", "p")], needs: ["r1": ["c1", "p"], "r2": ["c2", "p"]])
        #expect(found.count == 2 && found[1].needs == [found[0].id])
    }
}

@MainActor struct ScanSessionTests {
    private func model(_ core: DemoCore = DemoCore(session: .ready, content: .empty), ai: Bool?) async -> AppModel {
        let model = makeModel(core)
        await model.start()
        model.settings.aiChoice = ai
        return model
    }

    @Test func theFirstScanAsksBeforeAnythingIsSent() async throws {
        let core = DemoCore(content: .empty), model = await model(core, ai: nil), session = ScanSession(model: model)
        await session.take([DemoContent.paper])
        #expect(session.step == .permission)
        #expect(try await core.list(kind: .document).isEmpty)
        await session.allow()
        guard case .found = session.step else { Issue.record("not read"); return }
        #expect(model.settings.aiChoice == true)
        // Not asked again.
        let second = ScanSession(model: model)
        await second.take([DemoContent.paper])
        guard case .found = second.step else { Issue.record("not read"); return }
    }

    @Test func withoutTheAIThePictureIsKept() async throws {
        let core = DemoCore(content: .empty), session = ScanSession(model: await model(core, ai: false))
        await session.take([DemoContent.paper])
        #expect(session.step == .permission)
        await session.keep()
        #expect(session.step == .kept)
        #expect(try await core.list(kind: .document).count == 1)
        #expect(try await core.proposals().isEmpty)
    }

    @Test func offlineThePictureIsNotLost() async throws {
        let core = DemoCore(content: .empty, failures: .init(isOffline: true)), session = ScanSession(model: await model(core, ai: true))
        await session.take([DemoContent.paper])
        guard case .failed = session.step else { Issue.record("it cannot work offline"); return }
        #expect(session.files.count == 1)
        await session.keep()
        #expect(session.step == .kept)
    }

    @Test func theReasonForAFailedScanStays() async throws {
        let model = await model(DemoCore(content: .empty, failures: .init(isOffline: true)), ai: true), session = ScanSession(model: model)
        await session.take([DemoContent.paper])
        let failed = session.step
        guard case .failed(let problem) = failed else { Issue.record("it cannot work offline"); return }
        #expect(!problem.title.isEmpty && !problem.message.isEmpty)
        // Neither a sync, nor a change elsewhere, nor a late picture takes it away.
        await model.syncNow()
        model.reload()
        await session.take([DemoContent.paper])
        #expect(session.step == failed)
    }

    @Test func aFailureAfterClosingIsStillTold() async throws {
        let model = await model(DemoCore(content: .empty, failures: .init(isOffline: true)), ai: true), session = ScanSession(model: model)
        session.close()
        await session.take([DemoContent.paper])
        #expect(model.problem != nil)
    }

    @Test func aPrivateScanStaysPrivate() async throws {
        let core = DemoCore(content: .empty), session = ScanSession(model: await model(core, ai: true))
        session.isSensitive = true
        await session.take([DemoContent.paper])
        #expect(try await core.list(kind: .document).first?.isSensitive == true)
    }

    /// The whole way: two clear things at once, the smudged dose by itself.
    @Test func aScanEndsInTheRecords() async throws {
        let core = DemoCore(content: .empty), session = ScanSession(model: await model(core, ai: true))
        await session.take([DemoContent.paper])
        guard case .found(let outcome) = session.step else { Issue.record("not read"); return }
        let data = try await FindingsData.load(core, source: .document(outcome.document), ids: Set(outcome.proposals))
        #expect(data.findings.filter(\.isClear).map { $0.title(data.names) }.sorted() == ["Follow-up", "Medicine E"])
        func reviewed(_ findings: [Finding]) -> [Reviewed] { findings.flatMap(\.records).map { Reviewed(id: $0.id, versionId: $0.envelope.versionId, edited: nil) } }

        // One of them changed since: nothing at all is added.
        let old = reviewed(data.findings.filter(\.isClear))
        await core.reviseProposal(id: old.last!.id)
        await #expect(throws: AppError.self) { try await core.acceptAll(reviewed: old) }
        #expect(try await core.list(kind: .course).isEmpty)

        let fresh = try await FindingsData.load(core, source: .document(outcome.document))
        _ = try await core.acceptAll(reviewed: reviewed(fresh.findings.filter(\.isClear)))
        #expect(try await core.list(kind: .course).map(\.title) == ["Medicine E"])
        let left = try await CheckData.load(core)
        #expect(left.count == 1 && left.groups.first?.titles == ["Medicine F"])
    }
}

@MainActor struct HomeTests {
    @Test func signingUpEndsWithTheFirstScan() async throws {
        let model = makeModel(DemoCore(session: .noAccount))
        await model.start()
        try await model.signUp()
        #expect(model.phase == .firstScan)
        // A change from the core must not take the page away.
        await model.syncNow()
        #expect(model.phase == .firstScan)
        await model.enter()
        #expect(model.phase == .ready)
    }

    @Test func everythingThatWaitsIsInOneList() async throws {
        let data = try await CheckData.load(DemoCore())
        #expect(data.groups.count == 1 && data.conflicts.count == 1)
        #expect(try await HomeData.load(DemoCore()).toCheck == data.count)
    }
}
