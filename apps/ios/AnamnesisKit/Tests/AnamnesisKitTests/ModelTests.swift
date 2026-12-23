import AnamnesisCore
import AnamnesisDemo
import Foundation
import ImageIO
import Testing
import UniformTypeIdentifiers
@testable import AnamnesisKit

private let zone = TimeZone(identifier: "Asia/Singapore")!
private func date(_ text: String) -> Date { Day.parse(text, zone: zone)! }
private func quantity(_ value: String, _ unit: String = "mg") -> Quantity { Quantity(value: value, unit: unit, comparator: nil) }

struct DecimalTests {
    @Test func keepsDigitsExactly() {
        #expect(DecimalText.normalise("0.50", decimalMark: ".") == "0.50")
        #expect(DecimalText.normalise("0,5", decimalMark: ",") == "0.5")
        #expect(DecimalText.normalise("٢٫٥", decimalMark: "٫") == "2.5")
        #expect(DecimalText.display("0.50", decimalMark: ",") == "0,50")
    }

    @Test(arguments: ["1,000", "1.2.3", ".5", "5.", "", "2 mg", "1e3", "-2", "½"])
    func refusesWhatCouldBeMisread(_ text: String) { #expect(DecimalText.normalise(text, decimalMark: ".") == nil) }

    @Test func refusesAPointWhereTheCommaIsTheMark() { #expect(DecimalText.normalise("1.000", decimalMark: ",") == nil) }

    @Test func allowsNegativeResultsOnlyWhenAsked() {
        #expect(DecimalText.normalise("-2.5", decimalMark: ".", allowsNegative: true) == "-2.5")
        #expect(DecimalText.normalise("-", decimalMark: ".", allowsNegative: true) == nil)
    }

    @Test func comparesByValueNotText() {
        #expect(DecimalText.compare("10", "9") == .orderedDescending)
        #expect(DecimalText.compare("0.50", "0.5") == .orderedSame)
        #expect(DecimalText.compare("x", "1") == nil)
    }
}

struct DateTests {
    @Test func readsEveryPrecision() {
        #expect(Day.string(date("2019"), zone: zone) == "2019-01-01")
        #expect(Day.string(date("2026-06"), zone: zone) == "2026-06-01")
        #expect(Day.minuteString(date("2026-03-02T21:05"), zone: zone) == "2026-03-02T21:05")
    }

    @Test(arguments: ["2026-02-30", "2026-13", "2026-03-02T25:00", "hello", "", "2026-03-02T"])
    func refusesDatesThatDoNotExist(_ text: String) { #expect(Day.parse(text, zone: zone) == nil) }

    @Test func writesOnlyWhatIsKnown() {
        let day = date("2026-03-15T10:00")
        #expect(FuzzyDate.make(day, precision: .month, zone: zone).start == "2026-03")
        #expect(FuzzyDate.make(day, precision: .year, zone: zone).start == "2026")
        #expect(FuzzyDate.make(day, precision: .unknown, zone: zone).start == nil)
        #expect(FuzzyDate.make(day, precision: .minute, zone: zone) == FuzzyDate(start: "2026-03-15T10:00", end: nil, precision: .minute, timeZone: "Asia/Singapore"))
    }

    @Test(arguments: [("2026-01-20", "2025-12"), ("2026-02-20", "2025-12"), ("2026-03-01", "2026-03"), ("2026-08-31", "2026-06"), ("2026-12-01", "2026-12")])
    func aSeasonUsesItsFirstMonth(_ day: String, _ month: String) { #expect(FuzzyDate.make(date(day), precision: .season, zone: zone).start == month) }

    @Test func aVagueDateShowsNoDay() {
        let text = FuzzyDate(start: "2026-03", end: nil, precision: .month, timeZone: nil).text
        #expect(text.contains("2026"))
        #expect(!text.contains("1"))
    }
}

struct WebAuthnTests {
    @Test func readsRegistrationOptionsWithPRF() throws {
        let salt = WebAuthn.base64URL(Data("anamnesis/prf/v1".utf8))
        let json = """
        {"publicKey":{"rp":{"id":"example.org","name":"X"},"user":{"id":"AQID","name":"me","displayName":"Me"},"challenge":"-_-_","excludeCredentials":[{"type":"public-key","id":"BAUG"}],
        "authenticatorSelection":{"userVerification":"required"},"extensions":{"prf":{"eval":{"first":"\(salt)"}}}}}
        """
        let options = try WebAuthn.options(json)
        #expect(options.relyingParty == "example.org")
        #expect(options.userID == Data([1, 2, 3]))
        #expect(options.challenge == Data([0xfb, 0xff, 0xbf]))
        #expect(options.credentials == [Data([4, 5, 6])])
        #expect(options.userVerification == "required")
        #expect(options.prfFirst == Data("anamnesis/prf/v1".utf8))
    }

    @Test func readsSignInOptionsWithoutWrapper() throws {
        let options = try WebAuthn.options(#"{"challenge":"AQ","rpId":"example.org","allowCredentials":[]}"#)
        #expect(options.credentials.isEmpty)
        #expect(options.prfFirst == nil)
        #expect(throws: (any Error).self) { try WebAuthn.options("{}") }
    }

    @Test func writesStandardCredentials() throws {
        let made = try object(WebAuthn.registration(id: Data([0xfb, 0xff]), clientData: Data("c".utf8), attestation: Data("a".utf8), attachment: "platform", prf: .init(enabled: true, first: Data([1, 2]), second: nil)))
        #expect(made["id"] as? String == "-_8")
        #expect(made["rawId"] as? String == "-_8")
        #expect(made["type"] as? String == "public-key")
        let prf = (made["clientExtensionResults"] as? [String: Any])?["prf"] as? [String: Any]
        #expect(prf?["enabled"] as? Bool == true)
        #expect((prf?["results"] as? [String: String]) == ["first": "AQI"])

        let signed = try object(WebAuthn.assertion(id: Data([1]), clientData: Data(), authenticatorData: Data([2]), signature: Data([3]), user: Data([4]), attachment: "platform", prf: nil))
        #expect((signed["response"] as? [String: String])?["userHandle"] == "BA")
        #expect((signed["clientExtensionResults"] as? [String: Any])?.isEmpty == true)
    }

    private func object(_ json: String) throws -> [String: Any] { try #require(try JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any]) }
}

struct RecoveryWordTests {
    @Test func checksTheRightPlaces() {
        let recovery = RecoveryWords("alpha bravo  charlie\ndelta echo", asking: 3)
        #expect(recovery.words.count == 5)
        #expect(Set(recovery.asked).count == 3)
        var answers = Dictionary(uniqueKeysWithValues: recovery.asked.map { ($0, " " + recovery.words[$0].uppercased() + " ") })
        #expect(recovery.matches(answers))
        answers[recovery.asked[0]] = "wrong"
        #expect(!recovery.matches(answers))
        #expect(!recovery.matches([:]))
        #expect(!RecoveryWords("", asking: 3).matches([:]))
    }
}

struct WritingTests {
    private let regimen = Regimen(course: "c", change: .start, effectiveFrom: .unknown, product: "p", dose: quantity("20"), route: Term("By mouth"), schedule: Schedule(kind: .daily(times: ["08:00"], meals: []), end: nil), instructions: Term("Old words"), reason: "Old reason", becauseOf: ["s"], decidedBy: .myself, decidedIn: "v")

    @Test(arguments: [RegimenChange.pause, .stop]) func pauseAndStopCarryNoDose(_ change: RegimenChange) {
        let next = Writing.change(change, from: regimen, on: .now)
        #expect(next.dose == nil && next.schedule == nil && next.product == nil)
    }

    @Test(arguments: [RegimenChange.resume, .reschedule]) func aChangeRepeatsTheDoseButNotTheReason(_ change: RegimenChange) {
        let next = Writing.change(change, from: regimen, on: .now)
        #expect(next.dose == quantity("20") && next.schedule == regimen.schedule)
        #expect(next.reason == nil && next.becauseOf.isEmpty && next.decidedBy == .unknown && next.decidedIn == nil && next.instructions == nil)
    }

    @Test func catchesADoseInTheWrongDirection() {
        #expect(Writing.contradicts(.decrease, from: quantity("9"), to: quantity("10")))
        #expect(Writing.contradicts(.increase, from: quantity("10"), to: quantity("10.0")))
        #expect(!Writing.contradicts(.decrease, from: quantity("20"), to: quantity("10")))
        #expect(!Writing.contradicts(.decrease, from: quantity("1", "g"), to: quantity("500")))
        #expect(!Writing.contradicts(.stop, from: quantity("1"), to: nil))
    }

    @Test func asksForTheExactStart() {
        var next = regimen
        next.effectiveFrom = FuzzyDate(start: "2026-03", end: nil, precision: .month, timeZone: nil)
        #expect(Writing.problem(next) == nil)
        next.schedule = Schedule(kind: .cycle(daysOn: 21, daysOff: 7, times: []), end: nil)
        #expect(Writing.problem(next) != nil)
        // The core decides; this copy only words the message.
        #expect(needsExactStart(regimen: next))
        next.effectiveFrom = .day(.now)
        #expect(Writing.problem(next) == nil)
        #expect(!needsExactStart(regimen: next))
    }

    @Test func aTaperHasNoSecondDose() {
        var next = regimen
        next.schedule = Schedule(kind: .steps(steps: [DoseStep(dose: quantity("30"), days: 7)], times: []), end: nil)
        #expect(Writing.tidied(next).dose == nil)
        #expect(Writing.tidied(regimen).dose != nil)
    }

    @Test func aDoseWithoutAProductCannotBeLogged() {
        var dose = PlannedDose(course: "c", regimen: "r", product: nil, name: "M", plannedFor: 0, approximate: false, dose: quantity("5"), state: .upcoming, intake: nil)
        #expect(Writing.intake(dose, status: .taken, amount: dose.dose, at: .now) == nil)
        dose.product = "p"
        #expect(Writing.intake(dose, status: .skipped, amount: dose.dose, at: .now)?.amount == nil)
        #expect(Writing.intake(dose, status: .taken, amount: nil, at: .now)?.amount == nil)
    }

    @Test func bloodPressureSharesOneContext() {
        let contexts = Writing.bloodPressure(upper: "120", lower: "80", at: .day(.now)).map { body -> String? in if case .measurement(let m) = body { m.context } else { nil } }
        #expect(contexts.count == 2 && contexts[0] != nil && contexts[0] == contexts[1])
    }
}

struct SymptomTests {
    private func entry(_ day: String, _ severity: UInt8?, precision: Precision = .day) -> Record {
        DemoContent.record(.symptomEntry(value: SymptomEntry(symptom: "s", happenedAt: FuzzyDate(start: day, end: nil, precision: precision, timeZone: nil), severity: severity, count: nil, triggers: [], related: [])), at: .now)
    }
    private func series(_ entries: [Record]) -> SymptomSeries {
        SymptomSeries.make(symptom: "s", entries: entries, courses: [], from: Day.date("2026-03-01")!, to: Day.date("2026-03-31")!)
    }

    @Test func aMissingDayBreaksTheLineAndIsNotZero() {
        let result = series([entry("2026-03-05", 4), entry("2026-03-01", 5), entry("2026-03-02", 0), entry("2026-03-02", 3)])
        #expect(result.days.map(\.highest) == [5, 3, 4])
        #expect(result.days.map(\.run) == [0, 0, 1])
        #expect(result.points.count == 4)
    }

    @Test func vagueOrUnratedEntriesAreCountedNotDrawn() {
        let result = series([entry("2026-03", 5, precision: .month), entry("2026-03-04", nil), entry("2026-04-02", 9)])
        #expect(result.points.isEmpty)
        #expect(result.notDrawn == 2)
    }
}

struct ReminderTests {
    private let now = date("2026-03-02T10:00")
    private func dose(_ hours: Double, _ name: String = "Medicine A", state: DoseState = .upcoming) -> PlannedDose {
        PlannedDose(course: "c", regimen: name, product: nil, name: name, plannedFor: now.addingTimeInterval(hours * 3600).timestamp, approximate: false, dose: quantity("5"), state: state, intake: nil)
    }

    @Test func namesAreHiddenUnlessAllowed() {
        let input = ReminderPlan.Input(doses: [dose(1)])
        let hidden = ReminderPlan.make(input, choices: ReminderChoices(doses: true), now: now, zone: zone)
        #expect(!hidden.contains { ($0.title + $0.body).contains("Medicine A") })
        let shown = ReminderPlan.make(input, choices: ReminderChoices(doses: true, showNames: true), now: now, zone: zone)
        #expect(shown[0].body.contains("Medicine A"))
    }

    @Test func aLoggedCheckInIsNotAskedAgain() {
        func checkIn(_ hours: Double, logged: Bool) -> CheckIn { CheckIn(symptom: "s", name: "Dizziness", plannedFor: now.addingTimeInterval(hours * 3600).timestamp, approximate: false, logged: logged) }
        let plan = ReminderPlan.make(.init(checkIns: [checkIn(1, logged: true), checkIn(2, logged: false), checkIn(-1, logged: false)]), choices: ReminderChoices(checkIns: true), now: now, zone: zone)
        #expect(plan.filter { $0.id.hasPrefix("checkin") }.map(\.date) == [now.addingTimeInterval(7200)])
        #expect(!plan.contains { $0.body.contains("Dizziness") })
    }

    @Test func oneReminderForDosesAtTheSameTime() {
        let plan = ReminderPlan.make(.init(doses: [dose(1, "A"), dose(1, "B"), dose(2, "A"), dose(-1), dose(3, state: .taken)]), choices: ReminderChoices(doses: true), now: now, zone: zone)
        #expect(plan.filter { $0.id.hasPrefix("dose") }.count == 2)
    }

    @Test func staysWithinTheSystemLimitAndEndsWithAPrompt() {
        let plan = ReminderPlan.make(.init(doses: (1...200).map { dose(Double($0)) }), choices: ReminderChoices(doses: true), now: now, zone: zone)
        #expect(plan.count == 64)
        #expect(plan.last?.id == "renew")
        #expect(plan.map(\.date) == plan.map(\.date).sorted())
        #expect(Set(plan.map(\.id)).count == 64)
    }

    @Test func nothingIsPlannedWhenTurnedOff() {
        #expect(ReminderPlan.make(.init(doses: [dose(1)]), choices: ReminderChoices(appointments: true), now: now, zone: zone).isEmpty)
    }

    @Test func aVagueAppointmentGetsNoReminder() {
        func appointment(_ planned: FuzzyDate) -> Record {
            DemoContent.record(.appointment(value: Appointment(provider: nil, kind: .test, plannedFor: planned, status: .booked, reasons: [], preparation: [], questions: [], visit: nil, replaces: nil)), at: now)
        }
        let vague = appointment(FuzzyDate(start: "2026-03", end: nil, precision: .month, timeZone: nil))
        let exact = appointment(FuzzyDate(start: "2026-03-05T09:00", end: nil, precision: .minute, timeZone: zone.identifier))
        let choices = ReminderChoices(appointments: true)
        #expect(ReminderPlan.make(.init(appointments: [vague]), choices: choices, now: now, zone: zone).isEmpty)
        #expect(ReminderPlan.make(.init(appointments: [exact]), choices: choices, now: now, zone: zone).map(\.date) == [date("2026-03-04T09:00"), date("2026-03-05T07:00")])
    }
}

struct ProposalPlanTests {
    @Test func groupsLinkedProposalsInASafeOrder() {
        let plan = ProposalPlan(ids: ["regimen", "other", "course", "product"], needs: ["regimen": ["course", "product", "a fact"]])
        #expect(plan.groups.count == 2)
        #expect(plan.groups[0].last == "regimen")
        #expect(plan.groups[1] == ["other"])
        #expect(plan.order(["regimen"]) == nil)
        #expect(plan.order(["regimen", "course"]) == nil)
        #expect(plan.order(["course"]) == ["course"])
        #expect(plan.order(["regimen", "course", "product"])?.last == "regimen")
    }

    @Test func aLoopDoesNotHang() { #expect(ProposalPlan(ids: ["a", "b"], needs: ["a": ["b"], "b": ["a"]]).order(["a", "b"])?.count == 2) }
}

struct OtherModelTests {
    @Test func comparesFieldsBothWays() {
        let old = RecordBody.condition(value: Condition(name: Term("X"), status: .active, began: .day(.now), ended: nil, bodySite: nil, diagnosedIn: nil))
        let new = RecordBody.condition(value: Condition(name: Term("X"), status: .resolved, began: nil, ended: nil, bodySite: nil, diagnosedIn: nil))
        let changes = FieldChange.compare(old: old, new: new)
        #expect(changes.filter(\.isChanged).count == 2)
        #expect(changes.contains { $0.old != nil && $0.new == nil })
    }

    @Test func anUnknownDoseIsSaidNotHidden() {
        let body = RecordBody.regimen(value: Regimen(course: "c", change: .start, effectiveFrom: .unknown, product: nil, dose: nil, route: nil, schedule: nil, instructions: nil, reason: nil, becauseOf: [], decidedBy: .unknown, decidedIn: nil))
        #expect(RecordText(body).fields.first { $0.label == "Dose" }?.value == "Not known")
    }

    @Test(arguments: [("health.example.org", "https://health.example.org"), ("https://a.example/x/", "https://a.example/x"), ("http://localhost:8080", "http://localhost:8080")])
    func acceptsServerAddresses(_ text: String, _ url: String) { #expect(ServerAddress.parse(text)?.absoluteString == url) }

    @Test(arguments: ["http://example.org", "https://me:pw@example.org", "ftp://example.org", "", "https://", "https://example.org?x=1"])
    func refusesUnsafeServerAddresses(_ text: String) { #expect(ServerAddress.parse(text) == nil) }

    @Test func anAgentStartsWithTheLeastAccess() {
        var consent = AgentConsent()
        #expect(consent.grants == [AgentGrant(collection: .general, canPropose: false)])
        consent.wearableRaw = true
        consent.canPropose = true
        #expect(consent.grants.contains(AgentGrant(collection: .wearableRaw, canPropose: false)))
        #expect(consent.expiry(from: now) > now.timestamp)
    }
    private let now = Date.now

    @Test func onlyAMissingKeychainItemCountsAsAbsent() throws {
        #expect(try KeychainStore.value(errSecItemNotFound, nil) == nil)
        #expect(try KeychainStore.value(errSecSuccess, Data([1]) as CFData) == Data([1]))
        for status in [errSecInteractionNotAllowed, errSecNotAvailable, errSecAuthFailed, errSecMissingEntitlement, errSecDecode] {
            #expect(throws: SecureStoreError.self) { try KeychainStore.value(status, nil) }
        }
        #expect(throws: SecureStoreError.self) { try KeychainStore.value(errSecSuccess, nil) }
    }

    @Test func aFolderThatCannotBeLookedAtIsNotMissing() throws {
        let files = FileManager.default, outer = files.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        let inner = outer.appending(path: "Records", directoryHint: .isDirectory)
        try files.createDirectory(at: inner, withIntermediateDirectories: true)
        defer { try? files.setAttributes([.posixPermissions: 0o700], ofItemAtPath: outer.path()); try? files.removeItem(at: outer) }
        #expect(try DataDirectory.exists(inner))
        #expect(try !DataDirectory.exists(outer.appending(path: "Other")))
        try files.setAttributes([.posixPermissions: 0], ofItemAtPath: outer.path())
        #expect(throws: (any Error).self) { try DataDirectory.exists(inner) }
    }

    @Test func aPlainNumberShowsNoUnit() {
        #expect(quantity("2.5", "1").text.hasSuffix("5"))
        #expect(quantity("2.5", "mg").text.hasSuffix("mg"))
    }

    @Test func aCertaintyNobodyGaveIsSaid() {
        let body = RecordBody.allergy(value: Allergy(substance: Term("Z"), kind: .allergy, reaction: nil, severity: .unknown, certainty: .unknown, firstSeen: nil, status: .active))
        #expect(body.subtitle == "Certainty not stated")
        #expect(RecordText(body).fields.contains { $0.label == "Certainty" && $0.value == "Not stated" })
    }

    @Test func keychainItemsStayOnThisDevice() {
        let query = KeychainStore.query(service: "s", name: "n"), attributes = KeychainStore.attributes(Data())
        #expect(query[kSecAttrSynchronizable] as? Bool == false)
        #expect(attributes[kSecAttrAccessible] as! CFString == kSecAttrAccessibleWhenUnlockedThisDeviceOnly)
    }

    @Test func photosLoseTheirMetadata() throws {
        let file = try FileImport.prepare(name: "photo.png", data: DemoContent.page("Example"), type: .png)
        #expect(file.mediaType == "image/jpeg" && file.name == "photo.jpg")
        #expect(throws: Problem.self) { try FileImport.prepare(name: "x", data: Data("text".utf8), type: .plainText) }
    }

    /// An iPhone photo: HEIC, stored sideways, with a place in it.
    @Test func iPhonePhotosBecomeUprightJPEGWithoutAPlace() throws {
        let page = try #require(CGImageSourceCreateWithData(DemoContent.page("Example") as CFData, nil).flatMap { CGImageSourceCreateImageAtIndex($0, 0, nil) })
        let heic = NSMutableData()
        let target = try #require(CGImageDestinationCreateWithData(heic, UTType.heic.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(target, page, [kCGImagePropertyOrientation: 6, kCGImagePropertyGPSDictionary: [kCGImagePropertyGPSLatitude: 1.5, kCGImagePropertyGPSLatitudeRef: "N"]] as CFDictionary)
        #expect(CGImageDestinationFinalize(target))
        func properties(_ data: Data) throws -> [CFString: Any] {
            try #require(CGImageSourceCreateWithData(data as CFData, nil).flatMap { CGImageSourceCopyPropertiesAtIndex($0, 0, nil) } as? [CFString: Any])
        }
        #expect(try properties(heic as Data)[kCGImagePropertyGPSDictionary] != nil)

        let file = try FileImport.prepare(name: "IMG.HEIC", data: heic as Data, type: .heic)
        let result = try properties(file.data)
        #expect(file.mediaType == "image/jpeg" && file.data.starts(with: [0xff, 0xd8]))
        #expect(result[kCGImagePropertyGPSDictionary] == nil)
        #expect(result[kCGImagePropertyOrientation] as? Int ?? 1 == 1)
        // The page is 800 by 1000, so upright means wider than tall.
        #expect(result[kCGImagePropertyPixelWidth] as? Int == 1000)
    }

    @Test func saysWhenTheAICannotReadSoMuch() {
        let page = ScanFile(name: "p", mediaType: "image/jpeg", data: Data([1]))
        #expect(ScanLimits.problem(Array(repeating: page, count: 10)) == nil)
        #expect(ScanLimits.problem(Array(repeating: page, count: 11)) != nil)
        #expect(ScanLimits.problem([ScanFile(name: "p", mediaType: "image/jpeg", data: Data(count: 20 * 1024 * 1024 + 1))]) != nil)
    }

    @MainActor @Test func readsTheMarkdownOfSummaries() {
        #expect(MarkdownText.lines("# A\n\n- b\n  - c\n#no") == [.heading(1, "A"), .bullet(0, "b"), .bullet(1, "c"), .plain("#no")])
    }
}
