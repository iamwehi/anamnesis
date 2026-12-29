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
    /// `AppError.PasskeyUnsuitable`: no account was made. After `confirm`: the sign-in sheet with its request, then this again.
    func finishSignUp(ceremony: String, credentialJson: String) async throws -> PasskeyStep
    /// For a new phone, for one whose access has ended, and to confirm a protected action for 5 minutes.
    func beginSignIn() async throws -> PasskeyRequest
    func finishSignIn(ceremony: String, credentialJson: String) async throws -> SessionState
    func beginAddPasskey() async throws -> PasskeyRequest
    func finishAddPasskey(ceremony: String, credentialJson: String) async throws -> PasskeyStep
    /// What nobody can read any more afterwards. Shown before `signOutEverywhereElse`, which is refused otherwise.
    func checkSignOutEverywhereElse() async throws -> [UnreadableRecord]
    func signOutEverywhereElse() async throws
    /// After the check the other phones cannot send anything. This lets them go on when the user goes back.
    func cancelSignOutEverywhereElse() async throws
    /// What this phone cannot read. For one offer to delete it, after signing out everywhere else.
    func unreadableRecords() async throws -> [UnreadableRecord]
    /// What others wrote after their access had ended. Only after the server went back to an older copy. They count only when kept.
    func lateEntries() async throws -> [LateEntry]
    /// The pages of exactly this entry. `documentFile` gives those of the version that counts, which may be other ones.
    func lateEntryFile(versionId: String, index: UInt32) async throws -> Data
    func keepLateEntry(versionId: String) async throws -> Record
    /// On all phones, for good.
    func discardLateEntry(versionId: String) async throws
    /// Files that only older versions of a document name. For one offer after signing out everywhere else.
    func olderFiles() async throws -> [OlderFiles]
    func deleteOlderFiles(document: String) async throws
    /// Erases nothing when it fails. With `loseUnsent` it always erases: only after the user agreed.
    func signOut(loseUnsent: Bool) async throws
    /// Closes the account for everyone and returns the date on which the server erases it. The records here stay.
    func deleteAccount() async throws -> Int64
    func keepAccount() async throws
    /// Set while the state is `closing`.
    func closingDate() async -> Int64?

    /// The six words that a new agent asks for.
    func fingerprint() async -> String?
    func previewPairing(code: String) async throws -> PairingPreview
    func approvePairing(pairing: String, grants: [AgentGrant], expiresAt: Int64?) async throws
    func declinePairing(pairing: String) async throws
    /// Also those whose access has ended.
    func agents() async throws -> [Agent]
    func endAgentAccess(agent: String) async throws

    func sync() async throws -> SyncStatus
    func syncStatus() async -> SyncStatus
    func list(kind: RecordKind) async throws -> [Record]
    func get(id: String) async throws -> Record?
    func history(id: String) async throws -> [Record]
    func search(text: String) async throws -> [Record]
    func create(draft: Draft) async throws -> Record
    func createAll(drafts: [Draft]) async throws -> [Record]
    func update(id: String, baseVersionId: String, draft: Draft) async throws -> Record
    /// The phone that imports from a health store. Nil when none does now.
    func importer() async throws -> Importer?
    /// Makes this phone the only importer, for Apple Health. When there is another one, the user decides first.
    func beginImport(sources: [ImportSource]) async throws
    /// Finished days, all or none. A day that is already saved and has not changed writes nothing.
    func importDays(_ days: [ImportedDay]) async throws -> ImportOutcome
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
    func symptomStats(symptom: String, from: String, to: String) async throws -> SymptomStats
    func sectionKnown(section: RecordKind) async throws -> Known
    func clinicianSummary(today: String) async throws -> String
    func exportIpsFor(now: Int64, patient: IpsPatient) async throws -> String

    func documentFile(document: String, index: UInt32) async throws -> Data
    func attachDocument(title: String, kind: String, collection: RecordCollection, files: [ScanFile]) async throws -> String
    func scan(files: [ScanFile], collection: RecordCollection) async throws -> ScanOutcome
    func visitSummary(appointment: String?, includeSensitive: Bool) async throws -> Answer
    var chat: (any ChatCore)? { get }
}

/// The real core. Blocking calls run on their own queue, away from the main actor and the Swift thread pool.
public final class LiveCore: HealthCore {
    private let core: AppCore
    private let queue: DispatchQueue

    private init(core: AppCore, queue: DispatchQueue) {
        self.core = core
        self.queue = queue
    }

    public static func open(directory: URL, server: URL, store: any SecureStore) async throws -> LiveCore {
        let queue = DispatchQueue(label: "anamnesis.core", qos: .userInitiated, attributes: .concurrent)
        let core = try await run(on: queue) {
            try AppCore(dataDir: directory.path(percentEncoded: false), serverUrl: server.absoluteString, secure: store)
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
    public func finishSignUp(ceremony: String, credentialJson: String) async throws -> PasskeyStep {
        try await core.finishSignUp(ceremony: ceremony, credentialJson: credentialJson)
    }
    public func beginSignIn() async throws -> PasskeyRequest { try await core.beginSignIn() }
    public func finishSignIn(ceremony: String, credentialJson: String) async throws -> SessionState {
        try await core.finishSignIn(ceremony: ceremony, credentialJson: credentialJson)
    }
    public func beginAddPasskey() async throws -> PasskeyRequest { try await core.beginAddPasskey() }
    public func finishAddPasskey(ceremony: String, credentialJson: String) async throws -> PasskeyStep {
        try await core.finishAddPasskey(ceremony: ceremony, credentialJson: credentialJson)
    }
    public func checkSignOutEverywhereElse() async throws -> [UnreadableRecord] { try await core.checkSignOutEverywhereElse() }
    public func cancelSignOutEverywhereElse() async throws { try await core.cancelSignOutEverywhereElse() }
    public func unreadableRecords() async throws -> [UnreadableRecord] { try await core.unreadableRecords() }
    public func lateEntries() async throws -> [LateEntry] { try await blocking { try $0.lateEntries() } }
    public func lateEntryFile(versionId: String, index: UInt32) async throws -> Data { try await core.lateEntryFile(versionId: versionId, index: index) }
    public func keepLateEntry(versionId: String) async throws -> Record { try await blocking { try $0.keepLateEntry(versionId: versionId) } }
    public func discardLateEntry(versionId: String) async throws { try await core.discardLateEntry(versionId: versionId) }
    public func olderFiles() async throws -> [OlderFiles] { try await core.olderFiles() }
    public func deleteOlderFiles(document: String) async throws { try await core.deleteOlderFiles(document: document) }
    public func signOutEverywhereElse() async throws { try await core.signOutEverywhereElse() }
    public func signOut(loseUnsent: Bool) async throws { try await core.signOut(loseUnsent: loseUnsent) }
    public func deleteAccount() async throws -> Int64 { try await core.deleteAccount() }
    public func keepAccount() async throws { try await core.keepAccount() }
    public func closingDate() async -> Int64? { await reading { $0.closingDate() } }

    public func previewPairing(code: String) async throws -> PairingPreview { try await core.previewPairing(code: code) }
    public func approvePairing(pairing: String, grants: [AgentGrant], expiresAt: Int64?) async throws {
        try await core.approvePairing(pairing: pairing, grants: grants, expiresAt: expiresAt)
    }
    public func declinePairing(pairing: String) async throws { try await core.declinePairing(pairing: pairing) }
    public func agents() async throws -> [Agent] { try await core.agents() }
    public func endAgentAccess(agent: String) async throws { try await core.endAgentAccess(agent: agent) }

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
    public func importer() async throws -> Importer? { try await blocking { try $0.importer() } }
    public func beginImport(sources: [ImportSource]) async throws { try await blocking { try $0.beginImport(via: .healthkit, sources: sources) } }
    public func importDays(_ days: [ImportedDay]) async throws -> ImportOutcome { try await blocking { try $0.importDays(via: .healthkit, days: days) } }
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
    public func visitSummary(appointment: String?, includeSensitive: Bool) async throws -> Answer {
        try await core.visitSummary(appointment: appointment, includeSensitive: includeSensitive)
    }
}

extension LiveCore: ChatCore {
    public var chat: (any ChatCore)? { self }
    public var notice: String? { nil }
    public var suggestions: [String] {
        [String(localized: "What am I taking now?"), String(localized: "When is my next appointment?"), String(localized: "What changed in the last three months?")]
    }
    public func chats() async throws -> [ChatInfo] { try await blocking { try $0.chats() } }
    public func startChat() async throws -> String { try await blocking { try $0.startChat() } }
    public func renameChat(chat: String, name: String) async throws { try await blocking { try $0.renameChat(chat: chat, name: name) } }
    public func chatMessages(chat: String) async throws -> [ChatMessage] { try await blocking { try $0.chatMessages(chat: chat) } }
    public func deleteChat(chat: String) async throws { try await blocking { try $0.deleteChat(chat: chat) } }
    public func deleteAllChats() async throws { try await blocking { try $0.deleteAllChats() } }
    public func sendMessage(chat: String, text: String, listener: any ChatListener) async throws -> ChatTurn { try await core.sendMessage(chat: chat, text: text, listener: listener) }
    public func retryMessage(chat: String, listener: any ChatListener) async throws -> ChatTurn { try await core.retryMessage(chat: chat, listener: listener) }
    public func answerApproval(request: String, allowed: [String], scope: ApprovalScope) async throws -> ChatTurn {
        try await core.answerApproval(request: request, allowed: allowed, scope: scope)
    }
    public func pendingApproval(chat: String) async throws -> ApprovalRequest? { try await blocking { try $0.pendingApproval(chat: chat) } }
    public func stopMessage(chat: String) async { await reading { $0.stopMessage(chat: chat) } }
    public func closeChat(chat: String) async { await reading { $0.closeChat(chat: chat) } }
}
