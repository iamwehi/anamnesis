import AnamnesisCore
import AnamnesisGlance
import Foundation
import PDFKit
import Testing
@testable import AnamnesisDemo
@testable import AnamnesisKit
@testable import AnamnesisShared

private final class NoPasskeys: PasskeyPerforming {
    func register(optionsJSON: String) async throws -> String { throw CancellationError() }
    func signIn(optionsJSON: String) async throws -> String { throw CancellationError() }
}
@MainActor private func makeModel(cards: CardStore? = nil, demo: Bool = true) async throws -> AppModel {
    let settings = AppSettings(defaults: UserDefaults(suiteName: "tests-\(UUID().uuidString)")!)
    let model = AppModel(phone: Demo.phone(), settings: settings, passkeys: NoPasskeys(), reminders: Reminders(center: nil), cards: cards)
    await model.start()
    if demo { try await model.demo { try Demo.write($0) } }
    return model
}

/// The real core with invented people: every answer that a screen reads has the shape the screen expects.
@MainActor struct RecordTests {
    @Test func everyScreenCanReadWhatItShows() async throws {
        let model = try await makeModel()
        #expect(model.phase == .ready && model.people.map(\.name) == ["Ann Example", "Tom Example"] && model.status?.backedUp == false)
        let ann = model.people[0].id
        let day: DayPlan = try await model.get { try $0.day(date: nil) }
        #expect(day.people.count == 2 && day.people[0].slots.count == 2 && day.people[0].asNeeded[0].plan.maxPerDay == "3")
        #expect(day.people.flatMap(\.slots).allSatisfy { !$0.state.lowercased().contains("missed") })
        let medicines: Medicines = try await model.get { try $0.medicines(person: ann) }
        #expect(medicines.plans.filter(\.current).count == 2 && medicines.plans[0].words[0].dose.contains("mg"))
        let allergies: AllergyList = try await model.get { try $0.allergies(person: ann) }
        #expect(allergies.state == "active" && allergies.records.count == 1)
        let open: OpenItems = try await model.get { try $0.openItems(person: ann) }
        #expect(open.symptoms.count == 1 && open.diagnoses.count == 1)
        let appointments: Appointments = try await model.get { try $0.appointments(person: ann) }
        #expect(appointments.appointments[0].starts[0].local.hasPrefix("2027-05-03T10:00") && appointments.appointments[0].appointment.data.purpose == "Follow-up")
        let devices: DeviceList = try await model.get { try $0.devices() }
        #expect(devices.devices.count == 1 && devices.devices[0].this)
        let plan = medicines.plans[0].id
        let alert: Alert? = try await model.get { try $0.alert(person: ann, plan: plan) }
        let conflicts: Conflicts = try await model.get { try $0.conflicts(person: ann) }
        let apps: AppList = try await model.get { try $0.apps(person: ann) }
        #expect(alert == nil && conflicts.conflicts.isEmpty && apps.apps.isEmpty)
        for record in (try await model.get { try $0.records(person: ann, types: [], private: true, limit: 100) } as RecordList).records {
            let id = record.id
            let history: History = try await model.get { try $0.history(person: ann, record: id) }
            #expect(!history.history.isEmpty && !record.title.isEmpty)
        }
    }

    @Test func aDocumentCanBeAnEntryOfItsOwn() async throws {
        let model = try await makeModel()
        let ann = model.people[0].id
        let text = try await model.write { try $0.attach(person: ann, name: "scan.pdf", mediaType: "application/pdf", data: Data("%PDF-1".utf8), about: nil) }
        let saved = try Read.json(text, as: Shown.self)
        #expect(saved.record.type == "AttachmentAdded" && saved.line.contains("scan.pdf"))
        let id = saved.id
        #expect(try await model.read { try $0.file(person: ann, record: id) } == Data("%PDF-1".utf8))
    }

    /// With the system's own text recognition. The cells of a table come in any order, and a value must stay in its row.
    @Test func theTextOfAScanIsReadHere() async throws {
        let root = URL(filePath: #filePath).appending(path: "../../../../../../").standardizedFileURL
        let pdf = try Data(contentsOf: root.appending(path: "tests-data/lab-report.pdf"))
        let model = try await makeModel()
        let ann = model.people[0].id
        let saved = try Read.json(try await model.write { try $0.attach(person: ann, name: "lab.pdf", mediaType: "application/pdf", data: pdf, about: nil) }, as: Shown.self)
        model.openChat = { try Demo.written($0, person: $1, document: $2) }
        let talk = Talk(model: model, person: ann)
        await talk.read(saved.id)
        let text = try #require(talk.paper?.content.text), lines = text.split(separator: "\n").map(String.init)
        #expect(talk.paper?.name == "lab.pdf" && talk.problem == nil && talk.lines.isEmpty)
        for row in [["Haemoglobin", "13.9", "g/dL", "12.0 - 16.0"], ["Potassium", "4.4", "mmol/L", "3.5 - 5.1"], ["Kreatinin (Müller)", "0.82", "mg/dL", "0.50 - 0.90"]] {
            #expect(lines.contains { line in row.allSatisfy(line.contains) }, "\(row) in \(text)")
        }
        // Stopped: the text is still there, to be sent again.
        talk.suggest()
        #expect(talk.sending != nil && talk.paper == nil)
        talk.stop()
        #expect(talk.sending == nil && talk.paper != nil)
        talk.suggest()
        for _ in 0..<200 where talk.sending != nil { try await Task.sleep(for: .milliseconds(20)) }
        let card = try #require(talk.lines.last?.cards.first.flatMap { talk.cards[$0] })
        #expect(card.personName == "Ann Example" && card.state == "open" && card.notes.contains { $0.contains("lab.pdf") })
        #expect(throws: (any Error).self) { try DocumentText.read(Data("%PDF-1".utf8)) }
    }

    /// Stopped and sent again while the chat is still being opened, and the first opening ends last.
    @Test func aMessageSentAgainKeepsItsCards() async throws {
        let model = try await makeModel()
        let (count, lock) = (Counter(), NSLock())
        model.openChat = { health, person, document in
            if lock.withLock({ count.next() }) == 1 { Thread.sleep(forTimeInterval: 0.5) }
            return try Demo.written(health, person: person, document: document)
        }
        let talk = Talk(model: model, person: model.people[0].id)
        talk.draft = "Headache"
        talk.say()
        for _ in 0..<100 where lock.withLock({ count.value }) == 0 { try await Task.sleep(for: .milliseconds(5)) }
        talk.stop()
        #expect(talk.draft == "Headache" && talk.sending == nil)
        talk.say()
        for _ in 0..<200 where talk.sending != nil { try await Task.sleep(for: .milliseconds(20)) }
        try await Task.sleep(for: .milliseconds(700))
        let card = try #require(talk.lines.last?.cards.first)
        // Asks the chat that the page holds now.
        try await talk.putAway(card)
        #expect(talk.cards[card] != nil && talk.cards[card]?.state != "open")
    }
    private final class Counter: @unchecked Sendable {
        private(set) var value = 0
        func next() -> Int { value += 1; return value }
    }

    @Test func nobodyKnowsYetIsNotNone() async throws {
        let model = try await makeModel()
        let tom = model.people[1].id
        let allergies: AllergyList = try await model.get { try $0.allergies(person: tom) }
        #expect(allergies.state == "not_recorded" && allergies.headline == "Not recorded")
    }

    @Test func privateEntriesShowOnlyWhenAsked() async throws {
        let model = try await makeModel()
        let ann = model.people[0].id
        let list: RecordList = try await model.get { try $0.records(person: ann, types: [], private: false, limit: 100) }
        let all: RecordList = try await model.get { try $0.records(person: ann, types: [], private: true, limit: 100) }
        let card: CardLines = try await model.get { try $0.card(person: ann) }
        #expect(!list.records.contains(where: \.isPrivate) && all.records.contains(where: \.isPrivate) && !card.lines.contains { $0.text.contains("Only for me") })
    }

    /// Someone else logged the dose while the sheet was open.
    @Test func aDoseIsNotAddedToOneTheUserHasNotSeen() async throws {
        let model = try await makeModel()
        let ann = model.people[0].id
        let day: DayPlan = try await model.get { try $0.day(date: nil) }
        let slot = day.people[0].slots[0].slot
        _ = try await model.write { try $0.take(person: ann, medicine: slot.medicine!, slot: slot.id, dose: nil, shown: "50 mg", instant: nil, note: nil, known: []) }
        await #expect(throws: Failure.self) { try await model.write { try $0.take(person: ann, medicine: slot.medicine!, slot: slot.id, dose: nil, shown: "50 mg", instant: nil, note: nil, known: []) } }
        let now: SlotNow = try await model.get { try $0.slot(person: ann, slot: slot.id) }
        #expect(now.slot?.state == "taken" && now.slot?.entries.count == 1 && now.authors == ["you"] && now.amounts == ["50 mg"])
    }

    @Test func aCorrectionKeepsWhatTheFormDoesNotKnow() async throws {
        let model = try await makeModel()
        let ann = model.people[0].id
        let list: RecordList = try await model.get { try $0.records(person: ann, types: ["AppointmentPlanned"], private: false, limit: 1) }
        let id = list.records[0].id
        let raw: RawRecord = try await model.read { try Read.exact(try $0.record(person: ann, record: id)) }
        var data = raw.record.data
        let seen = data.encoded
        #expect(data["starts"]?["zone"]?.string == TimeZone.current.identifier)
        data["purpose"] = .text("Check")
        let text = data.pruned.encoded
        _ = try await model.write { try $0.correct(person: ann, record: id, seen: seen, data: text, reason: "typo") }
        // The same page a second time: what it began with is no longer there.
        await #expect(throws: Failure.self) { try await model.write { try $0.correct(person: ann, record: id, seen: seen, data: text, reason: nil) } }
        let saved: Shown = try await model.get { try $0.record(person: ann, record: id) }
        #expect(saved.record.corrected && saved.line.contains("Check"))
    }

    @Test func theCardHoldsOnlyWhatWasPicked() async throws {
        let store = CardStore(folder: .temporaryDirectory.appending(path: UUID().uuidString))
        let model = try await makeModel(cards: store)
        #expect(store.load() == nil && model.card == nil)
        let ann = model.people[0].id
        let all: CardLines = try await model.get { try $0.card(person: ann) }
        let penicillin = all.lines.first { $0.section == "allergies" }!
        model.card = CardChoice(person: ann, showsName: false, lines: [penicillin.id])
        await model.changed(sync: false)
        #expect(store.load() == EmergencyCard(name: nil, lines: [.init(section: "allergies", text: penicillin.text)]))
        try await model.erase()
        #expect(store.load() == nil && store.choice == nil && model.phase == .welcome)
    }

    /// Taken away while an older answer is still on its way.
    @Test func aCardThatWasTurnedOffStaysOff() async throws {
        let store = CardStore(folder: .temporaryDirectory.appending(path: UUID().uuidString))
        let model = try await makeModel(cards: store)
        let ann = model.people[0].id
        let all: CardLines = try await model.get { try $0.card(person: ann) }
        for _ in 0..<10 {
            model.card = CardChoice(person: ann, showsName: true, lines: Set(all.lines.map(\.id)))
            let update = Task { await model.changed(sync: false) }
            await Task.yield()
            model.card = nil
            await update.value
            await model.changed(sync: false)
            #expect(store.load() == nil)
        }
    }

    /// iOS starts the app for a refresh without any screen.
    @Test func aRefreshInTheBackgroundOpensTheRecord() async throws {
        let phone = Demo.phone()
        let settings = AppSettings(defaults: UserDefaults(suiteName: "tests-\(UUID().uuidString)")!)
        func make() -> AppModel { AppModel(phone: phone, settings: settings, passkeys: NoPasskeys(), reminders: Reminders(center: nil), cards: nil) }
        let first = make()
        await first.start()
        try await first.demo { try Demo.write($0) }
        let second = make()
        async let screen: Void = second.start()
        await second.refreshInBackground()
        await screen
        #expect(second.phase == .ready && second.people.count == 2)
    }

    @Test func aBackupAndARecoveryFileOpenTheRecordElsewhere() async throws {
        let model = try await makeModel()
        let recovery = try await model.read { try $0.newRecovery() }
        try await model.write { try $0.addRecovery(stored: recovery) }
        let file = URL.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: file) }
        try await model.write { try $0.saveBackup(path: file.path(percentEncoded: false)) }
        let other = try await makeModel(demo: false)
        let backup = try Data(contentsOf: file)
        await #expect(throws: Failure.self) { try await other.restore(backup: backup, recovery: Data("no".utf8), connected: false) }
        #expect(other.phase == .welcome)
        try await other.restore(backup: backup, recovery: recovery, connected: false)
        #expect(other.phase == .ready && other.people.map(\.name) == model.people.map(\.name) && other.problem == nil)
    }

    @Test func remindersNameNoMedicineUnlessAsked() async throws {
        let model = try await makeModel()
        let plan = try await model.read { try ReminderPlan.read($0) }
        let quiet = Reminders.requests(plan, naming: false), named = Reminders.requests(plan, naming: true)
        #expect(!quiet.isEmpty && quiet.count <= 61 && quiet.count <= 64)
        #expect(!quiet.contains { $0.content.body.contains("Losartan") } && named.contains { $0.content.body.contains("Losartan") })
        #expect(quiet[0].content.body.contains("Example"))
        #expect(Set(quiet.map(\.identifier)).count == quiet.count)
    }

    @Test func everyFormOfTheCoreHasOnlyFieldsThisAppCanEdit() async throws {
        let model = try await makeModel(demo: false)
        let known: Set = ["text", "unit", "choice", "open", "bool", "whole", "decimal", "date", "partial_date", "time", "moment", "record", "list", "group", "schedule", "hidden"]
        func check(_ field: FormField) {
            #expect(known.contains(field.kind))
            for part in (field.fields ?? []) + (field.item ?? []) { check(part) }
        }
        #expect(model.book.groups.count > 4 && model.phase == .welcome)
        for form in model.book.groups.flatMap(\.forms) + model.book.actions { form.fields.forEach(check) }
    }
}

struct SmallTests {
    @Test func jsonKeepsItsContent() throws {
        let text = #"{"a":[1,"2",true,null],"b":{"c":"3.50"}}"#
        #expect(try Read.exact(text, as: Json.self).encoded == text)
        #expect(Json.object(["a": .object([:]), "b": .list([.text(""), .object(["x": .null])]), "c": .text("1")]).pruned.encoded == #"{"b":[],"c":"1"}"#)
    }
    @Test func theKeyIsOnlyForThisPhone() {
        let keeper = KeychainKeeper(group: "TEAM.group.x")
        #expect(keeper.attributes(Data())[kSecAttrAccessible] as! CFString == kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly)
        #expect(keeper.query()[kSecAttrSynchronizable] as? Bool == false && keeper.query()[kSecAttrAccessGroup] as? String == "TEAM.group.x")
        #expect(throws: KeeperError.self) { try KeychainKeeper.value(errSecInteractionNotAllowed, nil) }
        #expect((try? KeychainKeeper.value(errSecItemNotFound, nil)) == .some(nil))
    }
    @Test @MainActor func theAppLockIsOnByDefault() {
        #expect(AppSettings(defaults: UserDefaults(suiteName: "tests-\(UUID().uuidString)")!).appLock)
    }
    @Test @MainActor func locksAfterTheGraceTimeAndAsksOnce() async {
        var asked = 0
        let lock = AppLock(isOn: { true }, authenticate: { asked += 1; return false })
        #expect(lock.isLocked)
        await lock.askOnArrival()
        await lock.askOnArrival()
        #expect(asked == 1 && lock.isLocked)
    }
    @Test @MainActor func aShortAbsenceStaysOpen() async {
        let lock = AppLock(isOn: { true }, authenticate: { true })
        await lock.unlock()
        let start = Date.now
        lock.wentToBackground(at: start)
        lock.returned(at: start.addingTimeInterval(5))
        #expect(!lock.isLocked)
        lock.wentToBackground(at: start)
        lock.returned(at: start.addingTimeInterval(31))
        #expect(lock.isLocked)
        await lock.unlock()
        // A clock turned back must not keep it open.
        lock.wentToBackground(at: start)
        lock.returned(at: start.addingTimeInterval(-60))
        #expect(lock.isLocked)
    }
    @Test func aCommaThatCanMeanTwoThingsStays() {
        #expect(plainNumber("2,5") == "2.5" && plainNumber("1,000") == "1,000" && plainNumber("1.000") == "1,000" && plainNumber(" 0,125") == "0.125")
    }
    @Test func everyPageOfAScanIsKept() throws {
        let context = CGContext(data: nil, width: 20, height: 30, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
        let page = FileImport.jpeg(context.makeImage()!)!
        let three = try #require(try FileImport.scan([page, page, page]))
        #expect(three.mediaType == "application/pdf" && PDFDocument(data: three.data)?.pageCount == 3)
        #expect(try FileImport.scan([page])?.mediaType == "image/jpeg" && FileImport.scan([]) == nil)
        #expect(throws: Problem.self) { try FileImport.scan(nil) }
    }
    @Test func filesAreLimitedLikeInTheCore() throws {
        #expect(throws: Problem.self) { try FileImport.prepare(name: "a.pdf", data: Data("%PDF-".utf8) + Data(count: 25_000_000), type: nil) }
        #expect(throws: Problem.self) { try FileImport.prepare(name: "a.txt", data: Data("hello".utf8), type: nil) }
        #expect(try FileImport.prepare(name: "a.pdf", data: Data("%PDF-1".utf8), type: nil).mediaType == "application/pdf")
    }
}
