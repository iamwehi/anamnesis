import AnamnesisCore
import Foundation

// These core names also exist in Swift, Foundation or inside every SwiftUI view.
public typealias RecordCollection = AnamnesisCore.Collection
public typealias RecordBody = AnamnesisCore.Body
public typealias HealthMeasurement = AnamnesisCore.Measurement
public typealias WearableStream = AnamnesisCore.Stream
public typealias HealthDocument = AnamnesisCore.Document

/// What the screens need from the Rust core. Every call is async, so none of them can block the main actor.
public protocol HealthCore: Sendable {
    func state() async -> SessionState
    /// Fires after any change to the records or the session, including one that came from sync.
    func changes() -> AsyncStream<Void>

    func beginSignUp() async throws -> PasskeyRequest
    func finishSignUp(ceremony: String, credentialJson: String) async throws -> NewAccount
    func beginSignIn() async throws -> PasskeyRequest
    func finishSignIn(ceremony: String, credentialJson: String) async throws -> SessionState
    func beginAddPasskey() async throws -> PasskeyRequest
    /// True when the new passkey can also open the record on a new device.
    func finishAddPasskey(ceremony: String, credentialJson: String) async throws -> Bool
    func unlockWithRecovery(words: String) async throws
    func fingerprint() async -> String?
    /// The passkeys of this account, oldest first.
    func passkeys() async throws -> [PasskeyInfo]
    /// Signs out whoever used it. The last one can go too.
    func removePasskey(id: String) async throws
    func signOutAndErase() async throws
    /// Closes the account for everyone and returns the date on which the server erases it. The records here stay.
    /// While locked, only within 5 minutes after signing in with a passkey.
    func deleteAccount() async throws -> Int64
    /// Set while the state is `closing`.
    func closingDate() async -> Int64?
    func cancelDeletion(words: String) async throws
    /// Erases the account at once, and the copy on this device.
    func deleteAccountNow(words: String) async throws

    // A lost or stolen device. The order of the screens is in crates/ffi/README.md.
    /// Freezes the account and returns the new recovery words.
    func beginKeyReplacement(oldWords: String) async throws -> String
    func pendingKeyReplacement() async throws -> PendingReplacement?
    func finishKeyReplacement() async throws -> Reconnect
    /// Lifts the freeze. Only until the replacement was sent.
    func cancelKeyReplacement() async throws
    /// What still has to be connected again after a replacement or a move.
    func toReconnect() async throws -> Reconnect?
    func reconnectDone() async throws
    func removedDevices() async throws -> [Principal]
    func changesBy(principal: String, since: Int64) async throws -> [ReviewItem]
    func restoreVersion(record: String, versionId: String, baseVersionId: String) async throws -> Record

    // New recovery words by moving to a new account. This does not help after a theft.
    func beginMove() async throws -> PasskeyRequest
    func finishMoveSignUp(ceremony: String, credentialJson: String) async throws -> NewAccount
    func pendingMove() async throws -> PendingMove?
    /// Can be called again after any error. Load everything again after it returns.
    func runMove(progress: @escaping @Sendable (_ done: Int, _ total: Int) -> Void) async throws -> MoveResult
    func abandonMove() async throws
    func hasOldAccount() async -> Bool
    func deleteOldAccount() async throws -> Int64
    func forgetOldAccount() async throws

    func wordsCheckDue(now: Int64) async throws -> Bool
    /// Needs all the words.
    func checkWords(words: String) async throws -> Bool
    func snoozeWordsCheck(now: Int64) async throws

    func beginJoin() async throws -> String
    /// After an approval, the six words to compare. Nil when there is nothing to compare.
    func joinToConfirm() async -> String?
    /// The code of a request that still waits, also after the app was closed.
    func pendingJoin() async throws -> String?
    /// Forgets the request, and also an approval that is not confirmed yet.
    func cancelJoin() async throws
    /// Returns once the other device approved. The user must still compare the fingerprint, then `confirmJoin`.
    func waitForJoin() async throws
    func confirmJoin() async throws
    func previewPairing(code: String) async throws -> PairingPreview
    func approvePairing(pairing: String, grants: [AgentGrant], expiresAt: Int64?) async throws
    func declinePairing(pairing: String) async throws
    func principals() async throws -> [Principal]
    func revoke(principal: String) async throws

    func sync() async throws -> SyncStatus
    func syncStatus() async -> SyncStatus
    func list(kind: RecordKind) async throws -> [Record]
    func get(id: String) async throws -> Record?
    func history(id: String) async throws -> [Record]
    func search(text: String) async throws -> [Record]
    func create(draft: Draft) async throws -> Record
    func createAll(drafts: [Draft]) async throws -> [Record]
    func update(id: String, baseVersionId: String, draft: Draft) async throws -> Record
    /// `versionId` is what the user saw, here and below. `Conflict` when a newer one arrived since.
    func markError(id: String, versionId: String) async throws
    func deleteForever(id: String) async throws
    func proposals() async throws -> [Proposal]
    /// All or nothing. Corrected ones carry their new body.
    func acceptAll(reviewed: [Reviewed]) async throws -> [Record]
    /// Proposals that must be accepted before this one.
    func missingReferences(id: String) async throws -> [String]
    func reject(id: String, versionId: String) async throws
    func conflicts() async throws -> [RecordConflict]
    /// Both ids are what the user saw. `Conflict` when either has changed since.
    func resolveConflict(record: String, mineVersionId: String, theirsVersionId: String, keepMine: Bool) async throws
    /// Versions that are kept but not trusted.
    func problems() async throws -> [RecordProblem]

    func course(id: String, today: String) async throws -> CourseView?
    func courses(today: String) async throws -> [CourseView]
    func dosesForDay(day: String, timeZone: String, now: Int64) async throws -> [PlannedDose]
    func checkInsForDay(day: String, timeZone: String, now: Int64) async throws -> [CheckIn]
    func symptomStats(symptom: String, from: String, to: String) async throws -> SymptomStats
    func sectionKnown(section: RecordKind) async throws -> Known
    func clinicianSummary(today: String) async throws -> String
    func exportIpsFor(now: Int64, patient: IpsPatient) async throws -> String

    func documentFile(document: String, index: UInt32) async throws -> Data
    func attachDocument(title: String, kind: String, collection: RecordCollection, files: [ScanFile]) async throws -> String
    func scan(files: [ScanFile], collection: RecordCollection) async throws -> ScanOutcome
    func ask(question: String, includeSensitive: Bool) async throws -> Answer
    func visitSummary(appointment: String?, includeSensitive: Bool) async throws -> Answer
}

/// The real core. Blocking calls run on their own queue, away from the main actor and the Swift thread pool.
public final class LiveCore: HealthCore {
    private let core: AppCore
    private let queue: DispatchQueue

    private init(core: AppCore, queue: DispatchQueue) {
        self.core = core
        self.queue = queue
    }

    public static func open(directory: URL, server: URL, deviceName: String, store: any SecureStore) async throws -> LiveCore {
        let queue = DispatchQueue(label: "anamnesis.core", qos: .userInitiated, attributes: .concurrent)
        let core = try await run(on: queue) {
            try AppCore(dataDir: directory.path(percentEncoded: false), serverUrl: server.absoluteString, deviceName: deviceName, secure: store)
        }
        return LiveCore(core: core, queue: queue)
    }

    /// For when the core cannot open because its database key is gone. The account on the server stays.
    public static func erase(directory: URL, store: any SecureStore) async throws {
        try await run(on: .global(qos: .userInitiated)) { try eraseLocalData(dataDir: directory.path(percentEncoded: false), secure: store) }
    }

    private static func run<T: Sendable>(on queue: DispatchQueue, _ work: @escaping @Sendable () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { continuation in
            queue.async { continuation.resume(with: Result(catching: work)) }
        }
    }

    private func blocking<T: Sendable>(_ work: @escaping @Sendable (AppCore) throws -> T) async throws -> T {
        try await Self.run(on: queue) { [core] in try work(core) }
    }

    private func reading<T: Sendable>(_ work: @escaping @Sendable (AppCore) -> T) async -> T {
        await withCheckedContinuation { continuation in
            queue.async { [core] in continuation.resume(returning: work(core)) }
        }
    }

    public func changes() -> AsyncStream<Void> {
        let (stream, continuation) = AsyncStream.makeStream(of: Void.self, bufferingPolicy: .bufferingNewest(1))
        let listener = Listener(continuation)
        queue.async { [core] in core.setListener(listener: listener) }
        return stream
    }

    private final class Listener: ChangeListener {
        private let continuation: AsyncStream<Void>.Continuation
        init(_ continuation: AsyncStream<Void>.Continuation) { self.continuation = continuation }
        func onChange() { continuation.yield() }
    }

    public func state() async -> SessionState { await reading { $0.state() } }
    public func fingerprint() async -> String? { await reading { $0.fingerprint() } }
    public func syncStatus() async -> SyncStatus { await reading { $0.syncStatus() } }

    public func beginSignUp() async throws -> PasskeyRequest { try await core.beginSignUp() }
    public func finishSignUp(ceremony: String, credentialJson: String) async throws -> NewAccount {
        try await core.finishSignUp(ceremony: ceremony, credentialJson: credentialJson)
    }
    public func beginSignIn() async throws -> PasskeyRequest { try await core.beginSignIn() }
    public func finishSignIn(ceremony: String, credentialJson: String) async throws -> SessionState {
        try await core.finishSignIn(ceremony: ceremony, credentialJson: credentialJson)
    }
    public func beginAddPasskey() async throws -> PasskeyRequest { try await core.beginAddPasskey() }
    public func finishAddPasskey(ceremony: String, credentialJson: String) async throws -> Bool {
        try await core.finishAddPasskey(ceremony: ceremony, credentialJson: credentialJson)
    }
    public func unlockWithRecovery(words: String) async throws { try await core.unlockWithRecovery(words: words) }
    public func passkeys() async throws -> [PasskeyInfo] { try await core.passkeys() }
    public func removePasskey(id: String) async throws { try await core.removePasskey(id: id) }
    public func signOutAndErase() async throws { try await core.signOutAndErase() }
    public func deleteAccount() async throws -> Int64 { try await core.deleteAccount() }
    public func closingDate() async -> Int64? { await reading { $0.closingDate() } }
    public func cancelDeletion(words: String) async throws { try await core.cancelDeletion(words: words) }
    public func deleteAccountNow(words: String) async throws { try await core.deleteAccountNow(words: words) }

    public func beginKeyReplacement(oldWords: String) async throws -> String { try await core.beginKeyReplacement(oldWords: oldWords) }
    public func pendingKeyReplacement() async throws -> PendingReplacement? { try await blocking { try $0.pendingKeyReplacement() } }
    public func finishKeyReplacement() async throws -> Reconnect { try await core.finishKeyReplacement() }
    public func cancelKeyReplacement() async throws { try await core.cancelKeyReplacement() }
    public func toReconnect() async throws -> Reconnect? { try await blocking { try $0.toReconnect() } }
    public func reconnectDone() async throws { try await blocking { try $0.reconnectDone() } }
    public func removedDevices() async throws -> [Principal] { try await blocking { try $0.removedDevices() } }
    public func changesBy(principal: String, since: Int64) async throws -> [ReviewItem] { try await blocking { try $0.changesBy(principal: principal, since: since) } }
    public func restoreVersion(record: String, versionId: String, baseVersionId: String) async throws -> Record {
        try await blocking { try $0.restoreVersion(record: record, versionId: versionId, baseVersionId: baseVersionId) }
    }

    public func beginMove() async throws -> PasskeyRequest { try await core.beginMove() }
    public func finishMoveSignUp(ceremony: String, credentialJson: String) async throws -> NewAccount {
        try await core.finishMoveSignUp(ceremony: ceremony, credentialJson: credentialJson)
    }
    public func pendingMove() async throws -> PendingMove? { try await blocking { try $0.pendingMove() } }
    public func runMove(progress: @escaping @Sendable (_ done: Int, _ total: Int) -> Void) async throws -> MoveResult {
        try await core.runMove(listener: Progress(progress))
    }
    public func abandonMove() async throws { try await core.abandonMove() }
    public func hasOldAccount() async -> Bool { await reading { $0.hasOldAccount() } }
    public func deleteOldAccount() async throws -> Int64 { try await core.deleteOldAccount() }
    public func forgetOldAccount() async throws { try await blocking { try $0.forgetOldAccount() } }

    private final class Progress: MoveListener {
        private let report: @Sendable (Int, Int) -> Void
        init(_ report: @escaping @Sendable (Int, Int) -> Void) { self.report = report }
        func onProgress(done: UInt32, total: UInt32) { report(Int(done), Int(total)) }
    }

    public func wordsCheckDue(now: Int64) async throws -> Bool { try await blocking { try $0.wordsCheckDue(now: now) } }
    public func checkWords(words: String) async throws -> Bool { try await blocking { try $0.checkWords(words: words) } }
    public func snoozeWordsCheck(now: Int64) async throws { try await blocking { try $0.snoozeWordsCheck(now: now) } }

    public func beginJoin() async throws -> String { try await core.beginJoin() }
    public func joinToConfirm() async -> String? { await reading { $0.joinToConfirm() } }
    public func pendingJoin() async throws -> String? { try await blocking { try $0.pendingJoin() } }
    public func cancelJoin() async throws { try await blocking { try $0.cancelJoin() } }
    public func waitForJoin() async throws { try await core.waitForJoin() }
    public func confirmJoin() async throws { try await core.confirmJoin() }
    public func previewPairing(code: String) async throws -> PairingPreview { try await core.previewPairing(code: code) }
    public func approvePairing(pairing: String, grants: [AgentGrant], expiresAt: Int64?) async throws {
        try await core.approvePairing(pairing: pairing, grants: grants, expiresAt: expiresAt)
    }
    public func declinePairing(pairing: String) async throws { try await core.declinePairing(pairing: pairing) }
    public func principals() async throws -> [Principal] { try await core.principals() }
    public func revoke(principal: String) async throws { try await core.revoke(principal: principal) }

    public func sync() async throws -> SyncStatus { try await core.sync() }
    public func list(kind: RecordKind) async throws -> [Record] { try await blocking { try $0.list(kind: kind) } }
    public func get(id: String) async throws -> Record? { try await blocking { try $0.get(id: id) } }
    public func history(id: String) async throws -> [Record] { try await blocking { try $0.history(id: id) } }
    public func search(text: String) async throws -> [Record] { try await blocking { try $0.search(text: text) } }
    public func create(draft: Draft) async throws -> Record { try await blocking { try $0.create(draft: draft) } }
    public func createAll(drafts: [Draft]) async throws -> [Record] { try await blocking { try $0.createAll(drafts: drafts) } }
    public func update(id: String, baseVersionId: String, draft: Draft) async throws -> Record {
        try await blocking { try $0.update(id: id, baseVersionId: baseVersionId, draft: draft) }
    }
    public func markError(id: String, versionId: String) async throws { try await blocking { try $0.markError(id: id, versionId: versionId) } }
    public func deleteForever(id: String) async throws { try await core.deleteForever(id: id) }
    public func proposals() async throws -> [Proposal] { try await blocking { try $0.proposals() } }
    public func acceptAll(reviewed: [Reviewed]) async throws -> [Record] { try await blocking { try $0.acceptAll(reviewed: reviewed) } }
    public func missingReferences(id: String) async throws -> [String] { try await blocking { try $0.missingReferences(id: id) } }
    public func reject(id: String, versionId: String) async throws { try await blocking { try $0.reject(id: id, versionId: versionId) } }
    public func conflicts() async throws -> [RecordConflict] { try await blocking { try $0.conflicts() } }
    public func resolveConflict(record: String, mineVersionId: String, theirsVersionId: String, keepMine: Bool) async throws {
        try await blocking { try $0.resolveConflict(record: record, mineVersionId: mineVersionId, theirsVersionId: theirsVersionId, keepMine: keepMine) }
    }

    public func problems() async throws -> [RecordProblem] { try await blocking { try $0.problems() } }

    public func course(id: String, today: String) async throws -> CourseView? { try await blocking { try $0.course(id: id, today: today) } }
    public func courses(today: String) async throws -> [CourseView] { try await blocking { try $0.courses(today: today) } }
    public func dosesForDay(day: String, timeZone: String, now: Int64) async throws -> [PlannedDose] {
        try await blocking { try $0.dosesForDay(day: day, timeZone: timeZone, now: now) }
    }
    public func checkInsForDay(day: String, timeZone: String, now: Int64) async throws -> [CheckIn] {
        try await blocking { try $0.checkInsForDay(day: day, timeZone: timeZone, now: now) }
    }
    public func symptomStats(symptom: String, from: String, to: String) async throws -> SymptomStats {
        try await blocking { try $0.symptomStats(symptom: symptom, from: from, to: to) }
    }
    public func sectionKnown(section: RecordKind) async throws -> Known { try await blocking { try $0.sectionKnown(section: section) } }
    public func clinicianSummary(today: String) async throws -> String { try await blocking { try $0.clinicianSummary(today: today) } }
    public func exportIpsFor(now: Int64, patient: IpsPatient) async throws -> String {
        try await blocking { try $0.exportIpsFor(now: now, patient: patient) }
    }

    public func documentFile(document: String, index: UInt32) async throws -> Data {
        try await core.documentFile(document: document, index: index)
    }
    public func attachDocument(title: String, kind: String, collection: RecordCollection, files: [ScanFile]) async throws -> String {
        try await core.attachDocument(title: title, kind: kind, collection: collection, files: files)
    }
    public func scan(files: [ScanFile], collection: RecordCollection) async throws -> ScanOutcome {
        try await core.scan(files: files, collection: collection)
    }
    public func ask(question: String, includeSensitive: Bool) async throws -> Answer {
        try await core.ask(question: question, includeSensitive: includeSensitive)
    }
    public func visitSummary(appointment: String?, includeSensitive: Bool) async throws -> Answer {
        try await core.visitSummary(appointment: appointment, includeSensitive: includeSensitive)
    }
}
