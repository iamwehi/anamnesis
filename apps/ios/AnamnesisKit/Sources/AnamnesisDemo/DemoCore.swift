#if DEMO || SWIFT_PACKAGE
import AnamnesisCore
import AnamnesisKit
import Foundation

/// Stands in for the Rust core in previews, tests and the Demo build. Everything is invented and kept in memory.
/// It copies only as much of the core's logic as the screens need and enforces few of its rules.
public actor DemoCore: HealthCore {
    public struct Failures: Sendable {
        public var isOffline = false
        public init(isOffline: Bool = false) { self.isOffline = isOffline }
    }

    private var session: SessionState
    private var isComparing = false
    private var joining: String?
    private var sessionBeforeJoin = SessionState.noAccount
    private var closing: Int64?
    private var currentWords = DemoCore.words
    private var replacement: PendingReplacement?
    private var move: PendingMove?
    private var oldAccount = false
    private var reconnect: Reconnect?
    private var removed: [Principal] = []
    private var isWordsCheckDue = false
    private var passkeyList: [PasskeyInfo] = []
    private var versions: [String: [Record]] = [:]
    private var order: [String] = []
    private var suggestions: [Proposal] = []
    private var clashes: [RecordConflict] = []
    private var people: [Principal]
    private var files: [String: [Data]] = [:]
    private var waiting: UInt32 = 0
    private let failures: Failures
    private let now: @Sendable () -> Date
    private let changed: AsyncStream<Void>
    private let signal: AsyncStream<Void>.Continuation

    public static let words = "amber river canoe lantern meadow violin copper basil orbit thunder velvet pillow"
    public static let newWords = "harbor saffron willow pepper glacier tulip anvil comet marble fable cedar lantern"
    public static let fingerprintWords = "copper willow anchor violet marble otter"

    public init(session: SessionState = .ready, content: DemoContent = .sample(), failures: Failures = Failures(), now: @escaping @Sendable () -> Date = { .now }) {
        self.session = session
        self.failures = failures
        self.now = now
        (changed, signal) = AsyncStream.makeStream(of: Void.self, bufferingPolicy: .bufferingNewest(1))
        for record in content.records {
            versions[record.envelope.id, default: []].append(record)
            if !order.contains(record.envelope.id) { order.append(record.envelope.id) }
        }
        suggestions = content.proposals
        clashes = content.conflicts
        people = content.principals
        files = content.files
        if session == .closing { closing = Day.adding(5, to: now()).timestamp }
        passkeyList = [
            PasskeyInfo(id: "demo1", name: "Example password manager", createdAt: Day.adding(-90, to: now()).timestamp, lastUsedAt: Day.adding(-2, to: now()).timestamp, unlocks: true),
            PasskeyInfo(id: "demo2", name: "Example security key", createdAt: Day.adding(-10, to: now()).timestamp, lastUsedAt: nil, unlocks: false),
        ]
    }

    /// Sets up what a flow starts from.
    public func prepare(isWordsCheckDue: Bool = false, replacement: PendingReplacement? = nil, move: PendingMove? = nil, reconnects: Bool = false, removed: Bool = false, oldAccount: Bool = false) {
        self.isWordsCheckDue = isWordsCheckDue
        self.replacement = replacement
        self.move = move
        self.oldAccount = oldAccount
        if reconnects { reconnect = others() }
        if removed { self.removed = others().devices }
    }

    nonisolated public func changes() -> AsyncStream<Void> { changed }

    private func online() throws { if failures.isOffline { throw AppError.Offline } }
    private func open() throws { guard ![.noAccount, .signedInLocked].contains(session), !isEmpty else { throw AppError.SignedOut } }

    // MARK: Session

    public func state() -> SessionState { session }
    public func beginSignUp() throws -> PasskeyRequest { try online(); return PasskeyRequest(ceremony: "demo", optionsJson: "{}") }
    public func finishSignUp(ceremony: String, credentialJson: String) -> NewAccount {
        session = .ready
        return NewAccount(recoveryWords: Self.words, fingerprint: Self.fingerprintWords)
    }
    public func beginSignIn() throws -> PasskeyRequest { try online(); return PasskeyRequest(ceremony: "demo", optionsJson: "{}") }
    public func finishSignIn(ceremony: String, credentialJson: String) -> SessionState { session = .signedInLocked; return session }
    public func beginAddPasskey() throws -> PasskeyRequest { try online(); return PasskeyRequest(ceremony: "demo", optionsJson: "{}") }
    public func finishAddPasskey(ceremony: String, credentialJson: String) -> Bool { true }
    public func unlockWithRecovery(words: String) throws {
        try check(words)
        session = .ready
    }
    public func fingerprint() -> String? { session == .ready || isComparing ? Self.fingerprintWords : nil }
    public func passkeys() throws -> [PasskeyInfo] { try online(); return passkeyList }
    public func removePasskey(id: String) throws { try online(); passkeyList.removeAll { $0.id == id }; signal.yield() }

    private func check(_ words: String) throws {
        guard words == currentWords else { throw AppError.Refused(message: "These words do not open this account.") }
    }
    private func others() -> Reconnect {
        Reconnect(devices: people.filter { !$0.isAgent && !$0.isThisDevice }, agents: people.filter { $0.isAgent && !$0.ended })
    }

    // MARK: A stolen device, a deletion, new words

    public func closingDate() -> Int64? { session == .closing ? closing : nil }
    public func cancelDeletion(words: String) throws { try online(); try check(words); session = .ready; closing = nil; isEmpty = false; signal.yield() }
    public func deleteAccountNow(words: String) throws { try online(); try check(words); erase(); signal.yield() }

    public func beginKeyReplacement(oldWords: String) throws -> String {
        try online()
        try check(oldWords)
        session = .frozen
        replacement = PendingReplacement(newWords: Self.newWords, sent: false)
        signal.yield()
        return Self.newWords
    }
    public func pendingKeyReplacement() -> PendingReplacement? { replacement }
    public func finishKeyReplacement() throws -> Reconnect {
        guard let pending = replacement else { throw AppError.Refused(message: "Another device replaced the keys first.") }
        replacement?.sent = true
        try online()
        let gone = others()
        removed = gone.devices
        people.removeAll { !$0.isThisDevice }
        passkeyList = []
        currentWords = pending.newWords
        replacement = nil
        reconnect = gone
        session = .ready
        signal.yield()
        return gone
    }
    public func cancelKeyReplacement() throws {
        guard replacement?.sent != true else { throw AppError.Refused(message: "The keys may be replaced already.") }
        try online()
        replacement = nil
        session = .ready
        signal.yield()
    }
    public func toReconnect() -> Reconnect? { reconnect }
    public func reconnectDone() { reconnect = nil; signal.yield() }
    public func removedDevices() -> [Principal] { removed }
    public func changesBy(principal: String, since: Int64) throws -> [ReviewItem] {
        try open()
        guard removed.contains(where: { $0.id == principal }) else { return [] }
        var items = order.compactMap { versions[$0] }.filter { $0.count > 1 }.map { all in
            ReviewItem(record: all[0].id, at: all.last?.envelope.recordedAt, change: .wrote(version: all[all.count - 1], before: all[all.count - 2], current: true))
        }
        if let first = order.compactMap(fact).first {
            items.append(ReviewItem(record: first.id, at: first.envelope.recordedAt, change: .wrote(version: first, before: nil, current: true)))
        }
        items.append(ReviewItem(record: DemoContent.id(), at: now().timestamp, change: .deleted))
        return items
    }
    public func restoreVersion(record: String, versionId: String, baseVersionId: String) throws -> Record {
        try open()
        guard let all = versions[record], let last = all.last, last.envelope.versionId == baseVersionId else { throw AppError.Conflict }
        guard let old = all.first(where: { $0.envelope.versionId == versionId }) else { throw AppError.Refused(message: "This version is not known.") }
        let restored = next(last, old.body, note: old.envelope.note)
        append(restored)
        signal.yield()
        return restored
    }

    public func beginMove() throws -> PasskeyRequest { try online(); return PasskeyRequest(ceremony: "demo", optionsJson: "{}") }
    public func finishMoveSignUp(ceremony: String, credentialJson: String) -> NewAccount {
        move = PendingMove(newWords: Self.newWords)
        return NewAccount(recoveryWords: Self.newWords, fingerprint: Self.fingerprintWords)
    }
    public func pendingMove() -> PendingMove? { move }
    public func runMove(progress: @escaping @Sendable (Int, Int) -> Void) async throws -> MoveResult {
        guard move != nil else { throw AppError.Refused(message: "No move was started.") }
        move = PendingMove(newWords: nil)
        try online()
        for done in 0...20 { progress(done, 20); try await Task.sleep(for: .milliseconds(100)) }
        let gone = others()
        people.removeAll { !$0.isThisDevice }
        currentWords = Self.newWords
        move = nil
        oldAccount = true
        reconnect = gone
        signal.yield()
        return MoveResult(reconnect: gone, missingFiles: [])
    }
    public func abandonMove() { move = nil; signal.yield() }
    public func hasOldAccount() -> Bool { oldAccount }
    public func deleteOldAccount() throws -> Int64 { try online(); oldAccount = false; signal.yield(); return Day.adding(7, to: now()).timestamp }
    public func forgetOldAccount() { oldAccount = false; signal.yield() }

    public func wordsCheckDue(now: Int64) -> Bool { isWordsCheckDue }
    public func checkWords(words: String) -> Bool {
        guard words == currentWords else { return false }
        isWordsCheckDue = false
        return true
    }
    public func snoozeWordsCheck(now: Int64) { isWordsCheckDue = false }
    public func signOutAndErase() { erase() }
    public func deleteAccount() throws -> Int64 {
        try online()
        // A locked device never had the records.
        isEmpty = session == .signedInLocked
        session = .closing
        closing = Day.adding(7, to: now()).timestamp
        signal.yield()
        return closing!
    }
    private var isEmpty = false
    private func erase() {
        isEmpty = false
        session = .noAccount
        isComparing = false
        versions = [:]
        order = []
        suggestions = []
        clashes = []
    }

    public func beginJoin() throws -> String { try online(); sessionBeforeJoin = session; joining = "DEMO-0000-DEMO-0000"; return joining! }
    public func joinToConfirm() -> String? { isComparing ? Self.fingerprintWords : nil }
    public func pendingJoin() -> String? { joining }
    public func cancelJoin() {
        joining = nil
        if isComparing { isComparing = false; session = sessionBeforeJoin; signal.yield() }
    }
    public func waitForJoin() async throws {
        try await Task.sleep(for: .seconds(3))
        guard joining != nil else { throw AppError.Refused(message: "The request was cancelled.") }
        joining = nil
        if session == .noAccount { session = .signedInLocked }
        isComparing = true
    }
    public func confirmJoin() { isComparing = false; session = .ready }
    public func previewPairing(code: String) throws -> PairingPreview {
        try online()
        guard code.count >= 4 else { throw AppError.Refused(message: "This code is not known.") }
        return PairingPreview(pairing: "demo", isAgent: !code.uppercased().hasPrefix("D"), name: code.uppercased().hasPrefix("D") ? "Example tablet" : "Example assistant", code: code)
    }
    public func approvePairing(pairing: String, grants: [AgentGrant], expiresAt: Int64?) {
        people.append(Principal(id: DemoContent.id(), name: grants.isEmpty ? "Example tablet" : "Example assistant", isAgent: !grants.isEmpty, isThisDevice: false, grants: grants, issuedAt: now().timestamp, expiresAt: expiresAt, ended: false))
        signal.yield()
    }
    public func declinePairing(pairing: String) {}
    public func principals() -> [Principal] { people }
    public func revoke(principal: String) throws {
        try online()
        guard let index = people.firstIndex(where: { $0.id == principal }) else { return }
        // Agents stay listed, devices go.
        if people[index].isAgent { people[index].ended = true } else { people.remove(at: index) }
        signal.yield()
    }

    public func sync() throws -> SyncStatus { try online(); waiting = 0; return syncStatus() }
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
    public func markError(id: String, versionId: String) throws {
        try open()
        guard let old = versions[id]?.last, old.envelope.versionId == versionId else { throw AppError.Conflict }
        append(next(old, old.body, note: old.envelope.note, state: .enteredInError))
        signal.yield()
    }
    public func deleteForever(id: String) throws {
        try online()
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

    public func dosesForDay(day: String, timeZone: String, now: Int64) throws -> [PlannedDose] {
        let zone = TimeZone(identifier: timeZone) ?? .current
        guard let start = Day.date(day, zone: zone) else { return [] }
        let intakes = try list(kind: .intake)
        var doses: [PlannedDose] = []
        for view in try courses(today: day) where view.status == .active {
            guard let current = view.current, case .regimen(let regimen) = current.body, case .daily(let times, let meals)? = regimen.schedule?.kind else { continue }
            let hours = times + meals.map { [.breakfast: "08:00", .lunch: "12:00", .dinner: "18:00", .bedtime: "22:00"][$0]! }
            for time in hours {
                guard let hour = Double(time.prefix(2)), let minute = Double(time.suffix(2)) else { continue }
                let planned = start.addingTimeInterval(hour * 3600 + minute * 60).timestamp
                let found = intakes.first { if case .intake(let r) = $0.body { r.plannedFor == planned && r.regimen == current.id } else { false } }
                var state = planned > now ? DoseState.upcoming : .notLogged
                if case .intake(let intake)? = found?.body {
                    state = switch intake.status { case .taken: .taken; case .partlyTaken: .partlyTaken; case .skipped: .skipped }
                }
                doses.append(PlannedDose(course: view.course.id, regimen: current.id, product: regimen.product, name: view.course.title, plannedFor: planned, approximate: times.isEmpty, dose: regimen.dose, state: state, intake: found?.id))
            }
        }
        return doses.sorted { ($0.plannedFor, $0.name) < ($1.plannedFor, $1.name) }
    }

    /// Daily check-ins at set times only. The real core knows every schedule.
    public func checkInsForDay(day: String, timeZone: String, now: Int64) throws -> [CheckIn] {
        guard let start = Day.date(day, zone: TimeZone(identifier: timeZone) ?? .current) else { return [] }
        let entries = try list(kind: .symptomEntry)
        return try list(kind: .symptom).flatMap { record -> [CheckIn] in
            guard case .symptom(let symptom) = record.body, symptom.ended == nil, case .daily(let times, _)? = symptom.checkIn?.kind else { return [] }
            let logged = entries.contains { if case .symptomEntry(let e) = $0.body { e.symptom == record.id && e.happenedAt.start?.prefix(10) == day[...] } else { false } }
            return times.compactMap { time in
                guard let hour = Double(time.prefix(2)), let minute = Double(time.suffix(2)) else { return nil }
                return CheckIn(symptom: record.id, name: symptom.name.text, plannedFor: start.addingTimeInterval(hour * 3600 + minute * 60).timestamp, approximate: false, logged: logged)
            }
        }
    }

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
        return try "# Health summary\n\nInvented data, \(today)\n\n## Allergies\n\n\(lines(.allergy))\n\n## Medicines\n\n\(lines(.course))\n\n## Conditions\n\n\(lines(.condition))\n\n## Vaccinations\n\n\(lines(.vaccination))"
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
        let document = try attachDocument(title: "Example scan", kind: "prescription", collection: collection, files: files)
        let found = DemoContent.scanned(document: document, at: now())
        suggestions += found
        signal.yield()
        return ScanOutcome(document: document, proposals: found.map(\.proposed.id), unreadable: ["The dose of the second medicine is smudged."])
    }
    public func ask(question: String, includeSensitive: Bool) async throws -> Answer {
        try online()
        try await Task.sleep(for: .seconds(1))
        guard question.localizedCaseInsensitiveContains("dose") else {
            return Answer(text: "The records do not say.", cites: [], complete: true, supported: false)
        }
        let cites = try list(kind: .regimen).suffix(1) + list(kind: .symptom).prefix(1)
        return Answer(text: "Your dose of **Medicine A** was lowered from 20 mg to 10 mg after you reported dizziness.\n\nThe change was decided by Dr Example on the phone.", cites: cites.map(\.id), complete: true, supported: true)
    }
    public func visitSummary(appointment: String?, includeSensitive: Bool) async throws -> Answer {
        try online()
        return Answer(text: "## Since the last visit\n\n- Medicine A was lowered to 10 mg\n- Dizziness was logged on most days", cites: try list(kind: .course).map(\.id), complete: true, supported: true)
    }
}
#endif
