#if DEMO || SWIFT_PACKAGE
import AnamnesisCore
import AnamnesisGlance
import AnamnesisKit
import CoreGraphics
import CoreText
import Foundation
import WidgetKit
import ImageIO
import UniformTypeIdentifiers

/// The invented person from the schema's worked example. "Medicine A" and "Medicine B" do not exist.
public struct DemoContent: Sendable {
    public var records: [Record] = []
    public var proposals: [Proposal] = []
    public var conflicts: [RecordConflict] = []
    public var principals: [Principal] = []
    public var files: [String: [Data]] = [:]

    public static let empty = DemoContent(principals: [thisDevice(.now)])

    public static func id() -> String { UUID().uuidString.lowercased() }

    public static func record(
        _ body: RecordBody, id: String = id(), collection: RecordCollection = .general, at: Date, source: SourceKind = .myself,
        state: RecordState = .confirmed, documents: [String] = [], note: String? = nil
    ) -> Record {
        Record(envelope: Envelope(
            id: id, collection: collection, version: 1, previous: nil, versionId: Self.id(), recordedAt: at.timestamp, firstRecordedAt: at.timestamp, recordedBy: "this-device",
            source: Source(kind: source, person: nil, confidence: nil), state: state, documents: documents, note: note), body: body)
    }

    private static func thisDevice(_ now: Date) -> Principal {
        Principal(id: "this-device", name: "Example iPhone", isAgent: false, isThisDevice: true, grants: [], issuedAt: now.addingTimeInterval(-90 * 86400).timestamp, expiresAt: nil, ended: false)
    }

    public static func sample(now: Date = .now) -> DemoContent {
        var content = DemoContent()
        func day(_ offset: Int) -> Date { Day.adding(offset, to: now) }
        @discardableResult func add(_ body: RecordBody, _ offset: Int = -60, collection: RecordCollection = .general, documents: [String] = []) -> String {
            let record = record(body, collection: collection, at: day(offset), documents: documents)
            content.records.append(record)
            return record.envelope.id
        }
        func mg(_ value: String) -> Quantity { Quantity(value: value, unit: "mg", comparator: nil) }

        let clinic = add(.provider(value: Provider(name: "Example Clinic", kind: .clinic, specialty: nil, partOf: nil, contact: nil, languages: ["en"])))
        let doctor = add(.provider(value: Provider(name: "Dr Example", kind: .clinician, specialty: Term("General practice"), partOf: clinic, contact: nil, languages: ["en"])))
        add(.allergy(value: Allergy(substance: Term("Substance Z"), kind: .allergy, reaction: Term("Rash on both arms"), severity: .moderate, certainty: .confirmed, firstSeen: FuzzyDate(start: "2019-03", end: nil, precision: .season, timeZone: nil), status: .active)))
        let condition = add(.condition(value: Condition(name: Term("Condition X"), status: .active, began: FuzzyDate(start: "2024", end: nil, precision: .year, timeZone: nil), ended: nil, bodySite: nil, diagnosedIn: nil)))
        add(.condition(value: Condition(name: Term("Condition Y"), status: .ruledOut, began: nil, ended: nil, bodySite: nil, diagnosedIn: nil)), collection: .sensitive)

        // A visit starts a course; a side effect leads to a lower dose.
        let first = add(.visit(value: Visit(happenedAt: .day(day(-26)), provider: doctor, mode: .inPerson, endedAt: nil, reasons: [condition], summary: Term("Start Medicine A and check again in three weeks."), diagnoses: [condition])))
        let tablet = add(.product(value: Product(brand: Term("Brand A"), ingredients: [Ingredient(name: Term("Medicine A"), strength: mg("10"))], form: .tablet, country: nil, category: .prescription)))
        let course = add(.course(value: Course(ingredients: [Term("Medicine A")], reasons: [condition], startedBy: doctor, goal: "Three months, then review")))
        func regimen(_ course: String, _ change: RegimenChange, _ from: Date, product: String?, dose: Quantity?, schedule: Schedule?, reason: String? = nil, because: [String] = [], by: Decider = .unknown, at visit: String? = nil) -> RecordBody {
            .regimen(value: Regimen(course: course, change: change, effectiveFrom: .day(from), product: product, dose: dose, route: change == .stop ? nil : Term("By mouth"), schedule: schedule, instructions: nil, reason: reason, becauseOf: because, decidedBy: by, decidedIn: visit))
        }
        let twice = Schedule(kind: .daily(times: ["08:00", "20:00"], meals: []), end: nil)
        add(regimen(course, .start, day(-25), product: tablet, dose: mg("20"), schedule: twice, by: .provider(id: doctor), at: first))
        let dizziness = add(.symptom(value: Symptom(name: Term("Dizziness"), began: .day(day(-22)), ended: nil, bodySite: nil, pattern: "Worse when standing up", suspectedCauses: [course], checkIn: Schedule(kind: .daily(times: ["19:00"], meals: []), end: nil))), -22)
        let call = add(.visit(value: Visit(happenedAt: .day(day(-12)), provider: doctor, mode: .phone, endedAt: nil, reasons: [dizziness], summary: Term("Lower the dose."), diagnoses: [])))
        let lowered = add(regimen(course, .decrease, day(-11), product: tablet, dose: mg("10"), schedule: twice, reason: "Dizzy since the start", because: [dizziness], by: .provider(id: doctor), at: call))

        let capsule = add(.product(value: Product(brand: nil, ingredients: [Ingredient(name: Term("Medicine C"), strength: nil)], form: .capsule, country: nil, category: .supplement)))
        let second = add(.course(value: Course(ingredients: [Term("Medicine C")], reasons: [], startedBy: nil, goal: nil)))
        add(regimen(second, .start, day(-40), product: capsule, dose: nil, schedule: Schedule(kind: .daily(times: [], meals: [.lunch]), end: nil), by: .myself))
        let old = add(.course(value: Course(ingredients: [Term("Medicine D")], reasons: [], startedBy: nil, goal: nil)))
        add(regimen(old, .start, day(-300), product: nil, dose: mg("5"), schedule: twice))
        add(regimen(old, .stop, day(-200), product: nil, dose: nil, schedule: nil, reason: "No longer needed", by: .provider(id: doctor)))

        let relief = add(.product(value: Product(brand: Term("Medicine B"), ingredients: [], form: .tablet, country: nil, category: .overTheCounter)))
        add(.intake(value: Intake(product: relief, course: nil, regimen: nil, plannedFor: nil, happenedAt: .minute(day(-4)), status: .taken, amount: Quantity(value: "1", unit: "tablet", comparator: nil), reason: .text(term: Term("Headache")), effect: .helped)))
        if let morning = Day.date(Day.string(now))?.addingTimeInterval(8 * 3600), morning < now {
            add(.intake(value: Intake(product: tablet, course: course, regimen: lowered, plannedFor: morning.timestamp, happenedAt: .minute(morning.addingTimeInterval(300)), status: .taken, amount: mg("10"), reason: nil, effect: nil)))
        }

        // Some days are left out on purpose: the chart must show them as gaps.
        for (offset, severity) in [(-22, 4), (-21, 6), (-20, 7), (-19, 6), (-16, 7), (-15, 8), (-14, 7), (-12, 7), (-10, 5), (-9, 4), (-8, 4), (-5, 2), (-4, 3), (-3, 1), (-1, 0)] {
            add(.symptomEntry(value: SymptomEntry(symptom: dizziness, happenedAt: .minute(day(offset)), severity: UInt8(severity), count: nil, triggers: severity > 6 ? [Term("Standing up quickly")] : [], related: [])), offset)
        }

        let advice = add(.recommendation(value: Recommendation(givenBy: doctor, givenIn: call, kind: .test, text: Term("Repeat the blood test in three months"), reasons: [condition], due: FuzzyDate(start: String(Day.string(day(80)).prefix(7)), end: nil, precision: .month, timeZone: nil), repeats: nil, status: .open, statusReason: nil, actedOnBy: [], conflictsWith: [])))
        add(.recommendation(value: Recommendation(givenBy: doctor, givenIn: first, kind: .returnIf, text: Term("Come back if you faint."), reasons: [], due: nil, repeats: nil, status: .open, statusReason: nil, actedOnBy: [], conflictsWith: [])))
        add(.appointment(value: Appointment(provider: doctor, kind: .followUp, plannedFor: .minute(day(6)), status: .booked, reasons: [condition], preparation: ["Bring the list of medicines"], questions: [Question(question: "Is the lower dose enough?", answer: nil), Question(question: "When can I stop?", answer: "After the review in three months.")], visit: nil, replaces: nil)))
        add(.appointment(value: Appointment(provider: nil, kind: .test, plannedFor: nil, status: .toBook, reasons: [advice], preparation: ["Fasting"], questions: [], visit: nil, replaces: nil)))
        add(.labResult(value: LabResult(test: Term("Example marker"), value: .number(quantity: Quantity(value: "0.50", unit: "mg/L", comparator: .less)), referenceRange: "0.0 – 5.0", flag: .normal, takenAt: .day(day(-27)), reportedAt: nil, lab: nil, method: nil, panel: nil, visit: first)))
        add(.vaccination(value: Vaccination(vaccine: Term("Example vaccine"), targets: [Term("Example illness")], doseNumber: 2, lot: "EX-123", givenAt: FuzzyDate(start: "2025-10", end: nil, precision: .month, timeZone: nil), givenBy: nil, country: nil)))
        add(.sectionStatus(value: SectionStatus(section: .implant, known: .noneKnown, askedAt: day(-50).timestamp)))

        let letter = add(.document(value: Document(kind: "Letter", title: "Letter from Example Clinic", issuedAt: .day(day(-26)), issuer: clinic, language: "en", files: [FileRef(blobId: id(), sha256: "", mediaType: "image/png", size: 1)], pages: 1, expiresAt: nil, text: "Invented text.")))
        content.files[letter] = [page("Example Clinic\n\nMedicine E  5 mg\nOnce a day in the morning\n\nInvented document")]
        content.proposals = scanned(document: letter, at: now)

        if let mine = content.records.last(where: { $0.kind == .condition && $0.envelope.collection == .general }) {
            var theirs = mine
            theirs.envelope.versionId = id()
            theirs.envelope.recordedAt = day(-1).timestamp
            if case .condition(var value) = theirs.body { value.status = .inRemission; theirs.body = .condition(value: value) }
            content.conflicts = [RecordConflict(record: mine.envelope.id, mine: mine, theirs: theirs)]
        }
        content.principals = [
            thisDevice(now),
            Principal(id: id(), name: "Example iPad", isAgent: false, isThisDevice: false, grants: [], issuedAt: day(-30).timestamp, expiresAt: nil, ended: false),
            Principal(id: id(), name: "Example assistant", isAgent: true, isThisDevice: false, grants: [AgentGrant(collection: .general, canPropose: true)], issuedAt: day(-3).timestamp, expiresAt: day(27).timestamp, ended: false),
            Principal(id: id(), name: "Old assistant", isAgent: true, isThisDevice: false, grants: [], issuedAt: day(-60).timestamp, expiresAt: day(-30).timestamp, ended: true),
        ]
        return content
    }

    /// A product, its course and its first instructions, linked to each other as a real scan would be.
    static func scanned(document: String, at now: Date) -> [Proposal] {
        func propose(_ body: RecordBody, note: String? = nil) -> Proposal {
            Proposal(proposed: record(body, at: now, source: .aiScan, state: .proposed, documents: [document], note: note), current: nil, authorName: "your scan", authorIsAgent: false)
        }
        let product = propose(.product(value: Product(brand: nil, ingredients: [Ingredient(name: Term("Medicine E"), strength: nil)], form: .tablet, country: nil, category: .prescription)))
        let course = propose(.course(value: Course(ingredients: [Term("Medicine E")], reasons: [], startedBy: nil, goal: nil)))
        let regimen = propose(.regimen(value: Regimen(
            course: course.proposed.envelope.id, change: .start, effectiveFrom: .day(now), product: product.proposed.envelope.id, dose: Quantity(value: "5", unit: "mg", comparator: nil), route: nil,
            schedule: Schedule(kind: .daily(times: ["08:00"], meals: []), end: nil), instructions: Term("Once a day in the morning"), reason: nil, becauseOf: [], decidedBy: .unknown, decidedIn: nil)), note: "The document gives no exact time. 08:00 was filled in.")
        return [product, course, regimen]
    }

    /// A drawn page, so no real document is ever bundled.
    public static func page(_ text: String) -> Data {
        let size = CGSize(width: 800, height: 1000)
        let output = NSMutableData()
        guard let context = CGContext(data: nil, width: 800, height: 1000, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return Data() }
        context.setFillColor(CGColor(gray: 1, alpha: 1))
        context.fill(CGRect(origin: .zero, size: size))
        let string = NSAttributedString(string: text, attributes: [NSAttributedString.Key(kCTFontAttributeName as String): CTFontCreateWithName("Helvetica" as CFString, 36, nil)])
        let frame = CTFramesetterCreateFrame(CTFramesetterCreateWithAttributedString(string), CFRange(), CGPath(rect: CGRect(x: 80, y: 80, width: 640, height: 840), transform: nil), nil)
        CTFrameDraw(frame, context)
        guard let image = context.makeImage(), let target = CGImageDestinationCreateWithData(output, UTType.png.identifier as CFString, 1, nil) else { return Data() }
        CGImageDestinationAddImage(target, image, nil)
        return CGImageDestinationFinalize(target) ? output as Data : Data()
    }
}

/// Always succeeds, without the system passkey sheet.
@MainActor public struct DemoPasskeys: PasskeyPerforming {
    public init() {}
    public func register(optionsJSON: String) async throws -> String { "{}" }
    public func signIn(optionsJSON: String) async throws -> String { "{}" }
}

/// Plans nothing on the device, so demo reminders never appear.
public struct DemoReminders: ReminderScheduling {
    public init() {}
    public func requestPermission() async -> Bool { true }
    public func isAllowed() async -> Bool { true }
    public func replaceAll(_ reminders: [Reminder], open: Set<DoseKey>) async {}
}

extension AppServices {
    /// In memory. `usesSystem` is for the Demo app, whose widgets, notifications and calendar are the real ones with invented data.
    @MainActor public static func demo(_ core: DemoCore = DemoCore(), usesSystem: Bool = false) -> AppServices {
        guard usesSystem else {
            let folder = FileManager.default.temporaryDirectory.appending(path: "demo-" + UUID().uuidString, directoryHint: .isDirectory)
            return AppServices(
                makeCore: { _ in core }, passkeys: DemoPasskeys(), reminders: DemoReminders(), glances: GlanceStore(folder: folder.appending(path: "glance", directoryHint: .isDirectory)),
                calendar: CalendarSync(store: DemoCalendar(), file: folder.appending(path: "links.json")))
        }
        return AppServices(
            makeCore: { _ in core }, passkeys: DemoPasskeys(), reminders: SystemReminders(), glances: sharedGlances, calendar: systemCalendar,
            reloadWidgets: { WidgetCenter.shared.reloadAllTimelines() })
    }
}
#endif
