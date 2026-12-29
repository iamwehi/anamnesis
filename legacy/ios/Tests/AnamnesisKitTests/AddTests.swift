import AnamnesisCore
import AnamnesisDemo
import Foundation
import Testing
@testable import AnamnesisKit

/// Typing something in, without a scan.
@MainActor struct AddTests {
    @Test func theListHasEveryKindThatCanBeTypedIn() {
        let offered = AddKind.common + AddKind.more
        #expect(Set(offered).count == offered.count)
        for kind in RecordKind.choices where RecordBody.blank(kind) != nil && ![.product, .symptom].contains(kind) { #expect(offered.contains(.record(kind)), "\(kind)") }
        // And each has a form: without a blank record the app would stop.
        for case .record(let kind) in offered { #expect(RecordBody.blank(kind) != nil, "\(kind)") }
    }

    @Test func everyGroupOffersOnlyWhatHasAForm() {
        for group in RecordGroup.allCases where ![.medicines, .symptoms, .documents].contains(group) {
            for case .record(let kind) in group.toAdd { #expect(RecordBody.blank(kind) != nil, "\(group) \(kind)") }
        }
    }

    @Test func aNameIsEnough() {
        guard case .allergy(var allergy) = RecordBody.blank(.allergy), case .condition(var condition) = RecordBody.blank(.condition) else { Issue.record("no blank"); return }
        #expect(!RecordBody.allergy(value: allergy).isNamed && !RecordBody.condition(value: condition).isNamed)
        allergy.substance = Term("Substance X")
        condition.name = Term("Condition X")
        #expect(RecordBody.allergy(value: allergy).isNamed && RecordBody.condition(value: condition).isNamed)
        #expect(RecordBody.blank(.appointment)?.isNamed == true)
    }

    @Test func undoTakesAwayTheWholeMedicineAndItsReminder() async throws {
        let core = DemoCore(content: .empty), model = makeModel(core)
        await model.start()
        var regimen = Regimen(course: "", change: .start, effectiveFrom: .day(.now), product: nil, dose: nil, route: nil, schedule: Schedule(kind: .daily(times: ["08:00"], meals: []), end: nil), instructions: nil, reason: nil, becauseOf: [], decidedBy: .unknown, decidedIn: nil)
        regimen.dose = Quantity(value: "5", unit: "mg", comparator: nil)
        let product = Product(brand: Term("Brand X"), ingredients: [], form: .tablet, country: nil, category: .unknown)
        let saved = try await core.createAll(drafts: Writing.newMedicine(product: product, course: Course(ingredients: [], reasons: [], startedBy: nil, goal: nil), regimen: regimen, collection: .general))
        let item = try #require(SavedItem.make(saved).first)
        #expect(SavedItem.make(saved).count == 1 && item.title == "Brand X" && item.detail?.hasPrefix("5\u{a0}mg") == true)
        let course = try #require(item.course)
        #expect(try await model.addReminders(course, isPrivate: false))
        #expect(model.medicines.states[course] == .on)

        try await model.undo(saved)
        for kind in [RecordKind.product, .course, .regimen] { #expect(try await core.list(kind: kind).isEmpty, "\(kind)") }
        for _ in 0..<50 where model.medicines.states[course] != nil { try await Task.sleep(for: .milliseconds(20)) }
        #expect(model.medicines.states[course] == nil)
    }

    @Test func scanInsteadOpensTheCameraAfterTheListHasClosed() async {
        let model = makeModel(DemoCore())
        await model.start()
        model.isAdding = true
        model.isAdding = false
        model.closedAdding()
        #expect(!model.isScanning)
        model.scansNext = true
        model.closedAdding()
        model.isScanning = false
        model.closedAdding()
        #expect(!model.isScanning, "only once")
    }
}
