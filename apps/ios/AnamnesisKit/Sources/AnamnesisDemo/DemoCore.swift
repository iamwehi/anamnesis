#if DEMO || SWIFT_PACKAGE
import AnamnesisCore
import AnamnesisKit
import Foundation

/// Stands in for the Rust core in previews, tests and the Demo build. Everything is invented and kept in memory.
/// It copies only as much of the core's logic as the screens need and enforces few of its rules.
public actor DemoCore: HealthCore {
    public struct Failures: Sendable {
        public var isOffline = false
        /// Signing out everywhere else finds records that no key opens.
        public var losesRecords = false
        public var othersMustSignOut = false
        public var passkey = NewPasskey.opensAtOnce
        /// To a time before the last "Sign out everywhere else".
        public var serverRestored = false
        public init(isOffline: Bool = false, losesRecords: Bool = false, othersMustSignOut: Bool = false, serverRestored: Bool = false, passkey: NewPasskey = .opensAtOnce) {
            self.isOffline = isOffline
            self.losesRecords = losesRecords
            self.othersMustSignOut = othersMustSignOut
            self.serverRestored = serverRestored
            self.passkey = passkey
        }
    }
    /// When a password manager gives the key of a new passkey.
    public enum NewPasskey: Sendable { case opensAtOnce, opensAtSignIn, never }

    private var session: SessionState
    private var closing: Int64?
    /// A new passkey was made, but did not show yet that it can protect the records.
    private var isUnconfirmed = false
    private var hasRoom: Bool
    private var lastPasskey: Date?
    private var sawUnreadable = false
    /// The other phones wait.
    public private(set) var holds = false
    public private(set) var cancelled = 0
    private var wasRestored = false
    private var late: [LateEntry] = []
    private var older: [OlderFiles] = []
    private var erased: Set<String> = []
    /// As if the server was restored from a backup now.
    public func goBack() { wasRestored = true }
    /// As if the passkey had been used too long ago.
    public func forgetPasskey() { lastPasskey = nil }
    public static let lost = [UnreadableRecord(record: "lost", collection: .sensitive, at: nil, versions: 2)]
    private let content: DemoContent
    private var versions: [String: [Record]] = [:]
    private var order: [String] = []
    private var suggestions: [Proposal] = []
    private var clashes: [RecordConflict] = []
    private var people: [Agent] = []
    private var files: [String: [Data]] = [:]
    private var waiting: UInt32 = 0
    private var failures: Failures
    private let now: @Sendable () -> Date
    private let changed: AsyncStream<Void>
    private let signal: AsyncStream<Void>.Continuation

    public static let fingerprintWords = "copper willow anchor violet marble otter"

    public init(session: SessionState = .ready, content: DemoContent = .sample(), failures: Failures = Failures(), now: @escaping @Sendable () -> Date = { .now }) {
        self.session = session
        self.failures = failures
        self.now = now
        (changed, signal) = AsyncStream.makeStream(of: Void.self, bufferingPolicy: .bufferingNewest(1))
        self.content = content
        hasRoom = !failures.othersMustSignOut
        // Then the sign-in always finds that the server went back.
        wasRestored = failures.serverRestored || session == .logChanged
        if failures.serverRestored { (late, older) = Self.lateContent(content, now()) }
        if session == .closing { closing = Day.adding(5, to: now()).timestamp }
        if session != .noAccount { (versions, order, suggestions, clashes, people, files) = Self.load(content) }
    }

    private static func load(_ content: DemoContent) -> ([String: [Record]], [String], [Proposal], [RecordConflict], [Agent], [String: [Data]]) {
        var versions: [String: [Record]] = [:], order: [String] = []
        for record in content.records {
            versions[record.envelope.id, default: []].append(record)
            if !order.contains(record.envelope.id) { order.append(record.envelope.id) }
        }
        return (versions, order, content.proposals, content.conflicts, content.agents, content.files)
    }

    public func set(isOffline: Bool) { failures.isOffline = isOffline }
    /// As if this happened on another phone.
    public func endAccess() { session = .accessEnded; signal.yield() }

    nonisolated public func changes() -> AsyncStream<Void> { changed }

    private func online() throws { if failures.isOffline { throw AppError.Offline } }
    private func open() throws { guard session != .noAccount else { throw AppError.SignedOut } }

    // MARK: Session

    public func state() -> SessionState { session }
    private static let request = PasskeyRequest(ceremony: "demo", optionsJson: "{}")
    private func fresh() throws {
        guard let lastPasskey, now().timeIntervalSince(lastPasskey) < 300 else { throw AppError.PasskeyNeeded }
    }
    private func made() throws -> PasskeyStep {
        switch failures.passkey {
        case .opensAtOnce: return .done
        case .opensAtSignIn:
            isUnconfirmed.toggle()
            return isUnconfirmed ? .confirm(request: Self.request) : .done
        case .never: throw AppError.PasskeyUnsuitable
        }
    }

    public func beginSignUp() throws -> PasskeyRequest { try online(); return Self.request }
    /// A new account is empty.
    public func finishSignUp(ceremony: String, credentialJson: String) throws -> PasskeyStep {
        let step = try made()
        if case .done = step { lastPasskey = now(); session = .ready }
        return step
    }
    public func beginSignIn() throws -> PasskeyRequest { try online(); return Self.request }
    public func finishSignIn(ceremony: String, credentialJson: String) throws -> SessionState {
        lastPasskey = now()
        guard !wasRestored else { throw AppError.ServerRestored }
        if session == .noAccount {
            guard hasRoom else { throw AppError.OthersMustSignOut(message: "Too many phones use this account.") }
            (versions, order, suggestions, clashes, people, files) = Self.load(content)
        }
        if session != .closing { session = .ready }
        signal.yield()
        return session
    }
    public func beginAddPasskey() throws -> PasskeyRequest { try online(); try fresh(); return Self.request }
    public func finishAddPasskey(ceremony: String, credentialJson: String) throws -> PasskeyStep {
        guard !wasRestored else { throw AppError.ServerRestored }
        return try made()
    }
    public func checkSignOutEverywhereElse() throws -> [UnreadableRecord] {
        try online()
        try fresh()
        sawUnreadable = true
        holds = true
        return failures.losesRecords ? Self.lost : []
    }
    public func cancelSignOutEverywhereElse() throws { holds = false; cancelled += 1 }
    public func unreadableRecords() -> [UnreadableRecord] { failures.losesRecords ? Self.lost.filter { !erased.contains($0.record) } : [] }
    /// Something new from an agent, and a record that was marked as a mistake.
    private static func lateContent(_ content: DemoContent, _ now: Date) -> ([LateEntry], [OlderFiles]) {
        let new = DemoContent.record(.allergy(value: Allergy(substance: Term("Substance Y"), kind: .allergy, reaction: nil, severity: .moderate, certainty: .confirmed, firstSeen: nil, status: .active)), at: now)
        var late = [LateEntry(entry: new, current: nil, agentName: "Old assistant", at: now.timestamp)]
        if let current = content.records.first(where: { $0.kind == .condition }) {
            var entry = current
            entry.envelope.versionId = DemoContent.id()
            entry.envelope.version += 1
            entry.envelope.state = .enteredInError
            late.append(LateEntry(entry: entry, current: current, agentName: nil, at: now.timestamp))
        }
        // Another text and another page under a document that the user has.
        if let current = content.records.first(where: { $0.kind == .document && content.files[$0.id] != nil }), case .document(var document) = current.body {
            var entry = current
            document.title = "Changed letter"
            document.files = [FileRef(blobId: DemoContent.id(), sha256: "", mediaType: "image/png", size: 4)]
            entry.body = .document(value: document)
            entry.envelope.versionId = DemoContent.id()
            entry.envelope.version += 1
            late.append(LateEntry(entry: entry, current: current, agentName: nil, at: now.timestamp))
        }
        return (late, [OlderFiles(document: "scan", title: "Scan", files: 20, bytes: 3_000_000)])
    }
    /// Known only after the old access has ended.
    public func lateEntries() -> [LateEntry] { wasRestored ? [] : late }
    private func lateIndex(_ versionId: String) throws -> Int {
        guard let index = lateEntries().firstIndex(where: { $0.entry.envelope.versionId == versionId }) else { throw AppError.Conflict }
        return index
    }
    public func add(late entry: LateEntry) { late.append(entry) }
    private var behind: [String: LateEntry] = [:]
    /// An older entry of the same record that comes up when this one is gone.
    public func whenDecided(_ versionId: String, show older: LateEntry) { behind[versionId] = older }
    public static let latePage = Data("late".utf8)
    public func lateEntryFile(versionId: String, index: UInt32) throws -> Data {
        _ = try lateIndex(versionId)
        return Self.latePage
    }
    public func keepLateEntry(versionId: String) throws -> Record {
        let index = try lateIndex(versionId), others = Set(late.filter { $0.current == nil }.map(\.entry.id))
        guard !RecordText(late[index].entry.body).links.contains(where: { others.contains($0.target) }) else { throw AppError.Refused(message: "Another record comes first.") }
        let entry = late.remove(at: index).entry
        let record = next(entry, entry.body, note: entry.envelope.note, state: entry.envelope.state)
        append(record)
        signal.yield()
        return record
    }
    public func discardLateEntry(versionId: String) throws {
        try online()
        late.remove(at: try lateIndex(versionId))
        if let older = behind.removeValue(forKey: versionId) { late.append(older) }
        signal.yield()
    }
    public func olderFiles() throws -> [OlderFiles] { try online(); return older }
    public func deleteOlderFiles(document: String) throws { try online(); older.removeAll { $0.document == document } }
    public func signOutEverywhereElse() throws {
        try online()
        try fresh()
        holds = false
        wasRestored = false
        guard !failures.losesRecords || sawUnreadable else { throw AppError.Refused(message: "Some records would become unreadable. Look at them first.") }
        for index in people.indices { people[index].ended = true }
        if session == .noAccount { (versions, order, suggestions, clashes, people, files) = Self.load(content) }
        hasRoom = true
        session = .ready
        signal.yield()
    }
    public func signOut(loseUnsent: Bool) throws {
        if !loseUnsent { try online() }
        session = .noAccount
        lastPasskey = nil
        versions = [:]
        order = []
        suggestions = []
        clashes = []
        people = []
        waiting = 0
    }
    public func deleteAccount() throws -> Int64 {
        try online()
        try fresh()
        session = .closing
        let date = Day.adding(7, to: now()).timestamp
        closing = date
        signal.yield()
        return date
    }
    public func keepAccount() throws {
        try online()
        try fresh()
        session = .ready
        closing = nil
        signal.yield()
    }
    public func closingDate() -> Int64? { session == .closing ? closing : nil }

    public func fingerprint() -> String? { session == .noAccount ? nil : Self.fingerprintWords }
    public func previewPairing(code: String) throws -> PairingPreview {
        try online()
        guard code.count >= 4 else { throw AppError.Refused(message: "This code is not known.") }
        return PairingPreview(pairing: "demo", name: "Example assistant", code: code)
    }
    public func approvePairing(pairing: String, grants: [AgentGrant], expiresAt: Int64?) {
        people.append(Agent(id: DemoContent.id(), name: "Example assistant", grants: grants, issuedAt: now().timestamp, expiresAt: expiresAt, ended: false))
        signal.yield()
    }
    public func declinePairing(pairing: String) {}
    public func agents() -> [Agent] { people }
    public func endAgentAccess(agent: String) throws {
        try online()
        guard let index = people.firstIndex(where: { $0.id == agent }) else { return }
        people[index].ended = true
        signal.yield()
    }

    public private(set) var syncs = 0
    public func sync() throws -> SyncStatus { try online(); syncs += 1; waiting = 0; return syncStatus() }
    public func syncStatus() -> SyncStatus {
        SyncStatus(lastSynced: failures.isOffline ? nil : now().timestamp, waiting: waiting, conflicts: UInt32(clashes.count), problem: nil)
    }

    // MARK: Records

    private func fact(_ id: String) -> Record? {
        guard let last = versions[id]?.last, last.envelope.state == .confirmed else { return nil }
        return last
    }

    public func list(kind: RecordKind) throws -> [Record] { try open(); return order.compactMap(fact).filter { $0.kind == kind } }
    public func get(id: String) throws -> Record? { try open(); return fact(id) ?? suggestions.first { $0.proposed.id == id }?.proposed }
    public func history(id: String) throws -> [Record] { try open(); return versions[id] ?? [] }
    public func search(text: String) throws -> [Record] {
        try open()
        return order.compactMap(fact).filter { record in
            RecordText(record.body).fields.contains { $0.value.localizedCaseInsensitiveContains(text) }
        }
    }

    public func create(draft: Draft) throws -> Record { try createAll(drafts: [draft])[0] }

    public func createAll(drafts: [Draft]) throws -> [Record] {
        try open()
        let ids = drafts.map { _ in DemoContent.id() }
        let records = drafts.enumerated().map { index, draft in
            DemoContent.record(Self.resolve(draft.body, ids), id: ids[index], collection: draft.collection, at: now(), source: draft.source.kind, documents: draft.documents, note: draft.note)
        }
        for record in records { append(record) }
        signal.yield()
        return records
    }

    /// Replaces "@0" in the fields the app fills that way.
    private static func resolve(_ body: RecordBody, _ ids: [String]) -> RecordBody {
        func real(_ id: String) -> String { id.hasPrefix("@") ? Int(id.dropFirst()).map { ids[$0] } ?? id : id }
        switch body {
        case .regimen(var r): r.course = real(r.course); r.product = r.product.map(real); return .regimen(value: r)
        case .intake(var r): r.product = real(r.product); r.course = r.course.map(real); return .intake(value: r)
        case .symptomEntry(var r): r.symptom = real(r.symptom); return .symptomEntry(value: r)
        default: return body
        }
    }

    private func append(_ record: Record) {
        if versions[record.id] == nil { order.append(record.id) }
        versions[record.id, default: []].append(record)
        waiting += 1
    }

    private func next(_ old: Record, _ body: RecordBody, note: String?, state: RecordState = .confirmed) -> Record {
        var record = old
        record.body = body
        record.envelope.version += 1
        record.envelope.previous = old.envelope.versionId
        record.envelope.versionId = DemoContent.id()
        record.envelope.recordedAt = now().timestamp
        record.envelope.state = state
        record.envelope.note = note
        return record
    }

    public func update(id: String, baseVersionId: String, draft: Draft) throws -> Record {
        try open()
        guard let old = versions[id]?.last, old.envelope.versionId == baseVersionId else { throw AppError.Conflict }
        guard old.envelope.collection == draft.collection else { throw AppError.Refused(message: "A record stays in its collection.") }
        let record = next(old, draft.body, note: draft.note)
        append(record)
        signal.yield()
        return record
    }
    /// Nil when nobody imports, true for this phone.
    private var importsHere: Bool?
    public private(set) var imports = 0
    public func set(importsHere: Bool?) { self.importsHere = importsHere }
    public func importer() throws -> Importer? { try open(); return importsHere.map { Importer(id: $0 ? "here" : "other", isThisDevice: $0) } }
    public func beginImport(sources: [ImportSource]) throws { try open(); importsHere = true }
    public func importDays(_ days: [ImportedDay]) throws -> ImportOutcome {
        try open()
        guard importsHere == true else { throw AppError.Refused(message: "this device does not import health data") }
        imports += 1
        var outcome = ImportOutcome(added: 0, changed: 0, unchanged: 0, kept: 0)
        for day in days {
            let body = Self.body(day), id = "import/\(body.kind)/\(body.title)/\(day.day)"
            if let old = versions[id]?.last {
                if old.envelope.state != .confirmed { outcome.kept += 1 } else if old.body == body { outcome.unchanged += 1 } else { append(next(old, body, note: nil)); outcome.changed += 1 }
            } else { append(DemoContent.record(body, id: id, collection: .general, at: now(), source: .device, documents: [], note: nil)); outcome.added += 1 }
        }
        if outcome.added + outcome.changed > 0 { signal.yield() }
        return outcome
    }
    private static func body(_ day: ImportedDay) -> RecordBody {
        func amount(_ value: String, _ unit: String) -> Quantity { Quantity(value: value, unit: unit, comparator: nil) }
        var summary = DailySummary(metric: "steps", day: day.day, timeZone: day.timeZone, minimum: nil, maximum: nil, average: nil, total: nil, coverage: nil, streams: [], method: "demo")
        switch day.value {
        case .steps(let total): summary.total = amount(total, "steps")
        case .sleep(let minutes): summary.metric = "sleep"; summary.total = amount(minutes, "min")
        case .restingHeartRate(let average, let minimum, let maximum):
            summary.metric = "resting_heart_rate"
            (summary.average, summary.minimum, summary.maximum) = (amount(average, "/min"), amount(minimum, "/min"), amount(maximum, "/min"))
        case .weight(let kilograms, let time):
            let kind = Term(text: "Weight", language: "en", codes: [Code(system: "loinc", code: "29463-7", label: "Body weight")])
            return .measurement(value: HealthMeasurement(kind: kind, value: amount(kilograms, "kg"), happenedAt: FuzzyDate(start: day.day + "T" + time, end: nil, precision: .minute, timeZone: day.timeZone), device: nil, context: nil))
        }
        return .dailySummary(value: summary)
    }
    public func markError(id: String, versionId: String) throws {
        try open()
        guard let old = versions[id]?.last, old.envelope.versionId == versionId else { throw AppError.Conflict }
        append(next(old, old.body, note: old.envelope.note, state: .enteredInError))
        signal.yield()
    }
    public func deleteForever(id: String) throws {
        try online()
        erased.insert(id)
        versions[id] = nil
        order.removeAll { $0 == id }
        signal.yield()
    }

    public func proposals() throws -> [Proposal] { try open(); return suggestions }
    public func missingReferences(id: String) -> [String] {
        guard let proposal = suggestions.first(where: { $0.proposed.id == id }) else { return [] }
        return RecordText(proposal.proposed.body).links.map(\.target).filter { fact($0) == nil }
    }
    /// As when an agent changes its suggestion while the user looks at the old one.
    public func reviseProposal(id: String) {
        guard let index = suggestions.firstIndex(where: { $0.proposed.id == id }) else { return }
        suggestions[index].proposed.envelope.versionId = DemoContent.id()
        suggestions[index].proposed.envelope.version += 1
        signal.yield()
    }
    private func accept(_ reviewed: Reviewed) throws -> Record {
        let id = reviewed.id, edited = reviewed.edited
        guard let index = suggestions.firstIndex(where: { $0.proposed.id == id && $0.proposed.envelope.versionId == reviewed.versionId }) else { throw AppError.Conflict }
        guard missingReferences(id: id).isEmpty else { throw AppError.Refused(message: "Accept the records it uses first.") }
        let proposed = suggestions.remove(at: index).proposed
        let record = next(proposed, edited ?? proposed.body, note: proposed.envelope.note)
        append(record)
        return record
    }
    public func acceptAll(reviewed: [Reviewed]) throws -> [Record] {
        let before = (versions, order, suggestions)
        do {
            let records = try reviewed.map(accept)
            signal.yield()
            return records
        } catch {
            (versions, order, suggestions) = before
            throw error
        }
    }
    public func reject(id: String, versionId: String) throws {
        guard let index = suggestions.firstIndex(where: { $0.proposed.id == id && $0.proposed.envelope.versionId == versionId }) else { throw AppError.Conflict }
        suggestions.remove(at: index)
        signal.yield()
    }
    public func conflicts() -> [RecordConflict] { clashes }
    public func resolveConflict(record: String, mineVersionId: String, theirsVersionId: String, keepMine: Bool) throws {
        guard let clash = clashes.first(where: { $0.record == record }), clash.mine.envelope.versionId == mineVersionId, clash.theirs.envelope.versionId == theirsVersionId else { throw AppError.Conflict }
        append(keepMine ? clash.mine : clash.theirs)
        clashes.removeAll { $0.record == record }
        signal.yield()
    }
    public func problems() -> [RecordProblem] { [] }

    // MARK: Views

    public func course(id: String, today: String) throws -> CourseView? {
        guard let course = fact(id), course.kind == .course else { return nil }
        let history = try list(kind: .regimen).filter { if case .regimen(let r) = $0.body { r.course == id } else { false } }
            .sorted { ($0.body.date ?? .distantPast) < ($1.body.date ?? .distantPast) }
        func regimen(_ record: Record?) -> Regimen? { if case .regimen(let r)? = record?.body { r } else { nil } }
        let current = history.last { (regimen($0)?.effectiveFrom.start ?? "") <= today + "T99" }
        let status: CourseStatus = switch regimen(current)?.change {
        case nil: history.isEmpty ? .unknown : .planned
        case .stop: .stopped
        case .pause: .paused
        default: .active
        }
        let product = history.reversed().lazy.compactMap { regimen($0)?.product }.first.flatMap(fact)
        return CourseView(course: course, status: status, current: status == .stopped ? nil : current, history: history, product: product)
    }

    public func courses(today: String) throws -> [CourseView] { try list(kind: .course).compactMap { try course(id: $0.id, today: today) } }

    public func symptomStats(symptom: String, from: String, to: String) throws -> SymptomStats {
        let entries = try list(kind: .symptomEntry).compactMap { record -> (String, UInt8)? in
            guard case .symptomEntry(let entry) = record.body, entry.symptom == symptom, let severity = entry.severity, let start = entry.happenedAt.start,
                  String(start.prefix(10)) >= from, String(start.prefix(10)) <= to else { return nil }
            return (start, severity)
        }.sorted { $0.0 < $1.0 }
        let days = (Day.date(from).flatMap { a in Day.date(to).map { b in Int((b.timeIntervalSince(a) / 86400).rounded()) + 1 } }) ?? 0
        return SymptomStats(
            current: entries.last?.1, average: entries.isEmpty ? nil : Double(entries.map { Int($0.1) }.reduce(0, +)) / Double(entries.count),
            worst: entries.map(\.1).max(), daysLogged: UInt32(Set(entries.map { $0.0.prefix(10) }).count), daysInRange: UInt32(max(0, days)))
    }

    public func sectionKnown(section: RecordKind) throws -> Known {
        if try !list(kind: section).isEmpty { return .present }
        for record in try list(kind: .sectionStatus).reversed() { if case .sectionStatus(let status) = record.body, status.section == section { return status.known } }
        return .notAsked
    }

    public func clinicianSummary(today: String) throws -> String {
        func lines(_ kind: RecordKind) throws -> String {
            let records = try list(kind: kind)
            if records.isEmpty { return try sectionKnown(section: kind) == .noneKnown ? "None known" : "Unknown: never asked" }
            return records.map { "- **\($0.title)**" + ($0.subtitle.map { ", " + $0 } ?? "") }.joined(separator: "\n")
        }
        return try "# Health summary\n\nInvented data, \(today)\n\n## Allergies\n\n\(lines(.allergy))\n\n## Medicines\n\n\(lines(.course))\n\n## Conditions\n\n\(lines(.condition))\n\n## Symptoms\n\n\(lines(.symptom))\n\n## Vaccinations\n\n\(lines(.vaccination))"
    }
    public func exportIpsFor(now: Int64, patient: IpsPatient) -> String { "{\"resourceType\":\"Bundle\",\"type\":\"document\"}" }

    // MARK: Documents and AI

    public func documentFile(document: String, index: UInt32) throws -> Data {
        guard let pages = files[document], pages.indices.contains(Int(index)) else { throw AppError.Offline }
        return pages[Int(index)]
    }
    public func attachDocument(title: String, kind: String, collection: RecordCollection, files: [ScanFile]) throws -> String {
        let references = files.map { FileRef(blobId: DemoContent.id(), sha256: "", mediaType: $0.mediaType, size: UInt64($0.data.count)) }
        let record = try create(draft: Draft(.document(value: Document(kind: kind, title: title, issuedAt: nil, issuer: nil, language: nil, files: references, pages: UInt32(files.count), expiresAt: nil, text: nil)), collection: collection))
        self.files[record.id] = files.map(\.data)
        return record.id
    }
    public func scan(files: [ScanFile], collection: RecordCollection) async throws -> ScanOutcome {
        try online()
        try await Task.sleep(for: .seconds(1))
        let document = try attachDocument(title: "Prescription from Example Clinic", kind: "Prescription", collection: collection, files: files)
        let found = DemoContent.scanned(document: document, at: now())
        suggestions += found
        signal.yield()
        return ScanOutcome(document: document, proposals: found.map(\.proposed.id), unreadable: [])
    }
    /// Lives as long as this core, like the encrypted chats of the real one.
    public nonisolated var chat: (any ChatCore)? { chatStore.value(self) }
    private nonisolated let chatStore = ChatStore()
    private final class ChatStore: @unchecked Sendable {
        private let lock = NSLock()
        private var made: DemoChat?
        func value(_ core: DemoCore) -> DemoChat { lock.withLock { let chat = made ?? DemoChat(core, delay: .milliseconds(700)); made = chat; return chat } }
    }
    var isOffline: Bool { failures.isOffline }
    public func visitSummary(appointment: String?, includeSensitive: Bool) async throws -> Answer {
        try online()
        return Answer(text: "## Since the last visit\n\n- Medicine A was lowered to 10 mg\n- Dizziness was logged on most days", cites: try list(kind: .course).map(\.id), complete: true, supported: true)
    }
}
#endif
