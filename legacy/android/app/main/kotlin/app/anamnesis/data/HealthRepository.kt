package app.anamnesis.data

import uniffi.anamnesis_ffi.Importer
import uniffi.anamnesis_ffi.ImportSource
import uniffi.anamnesis_ffi.ImportedDay
import uniffi.anamnesis_ffi.ImportOutcome
import uniffi.anamnesis_ffi.LateEntry
import uniffi.anamnesis_ffi.OlderFiles
import uniffi.anamnesis_ffi.PasskeyStep
import uniffi.anamnesis_ffi.Agent
import uniffi.anamnesis_ffi.ChatTurn
import uniffi.anamnesis_ffi.ChatProgress
import uniffi.anamnesis_ffi.ChatMessage
import uniffi.anamnesis_ffi.ChatInfo
import uniffi.anamnesis_ffi.ApprovalScope
import uniffi.anamnesis_ffi.ApprovalRequest
import kotlinx.coroutines.flow.StateFlow
import uniffi.anamnesis_core.Collection
import uniffi.anamnesis_core.CourseView
import uniffi.anamnesis_core.IpsPatient
import uniffi.anamnesis_core.Known
import uniffi.anamnesis_core.PlannedDose
import uniffi.anamnesis_core.Record
import uniffi.anamnesis_core.RecordKind
import uniffi.anamnesis_core.SymptomStats
import uniffi.anamnesis_ffi.AgentGrant
import uniffi.anamnesis_ffi.Answer
import uniffi.anamnesis_ffi.Draft
import uniffi.anamnesis_ffi.PairingPreview
import uniffi.anamnesis_ffi.PasskeyRequest
import uniffi.anamnesis_ffi.Proposal
import uniffi.anamnesis_ffi.RecordConflict
import uniffi.anamnesis_ffi.RecordProblem
import uniffi.anamnesis_ffi.Reviewed
import uniffi.anamnesis_ffi.ScanFile
import uniffi.anamnesis_ffi.ScanOutcome
import uniffi.anamnesis_ffi.SessionState
import uniffi.anamnesis_ffi.SyncStatus

/**
 * Everything the screens can ask for. A thin cover over the Rust core, so screens can also run on invented data.
 * Every call is safe from the main thread. Failures are thrown and turned into text by [describeError].
 */
interface HealthRepository {
    /** Goes up whenever stored records, the session or sync state may have changed. */
    val revision: StateFlow<Long>
    val serverUrl: String

    /** Points at another server. Only possible while there is no account on this device. */
    suspend fun useServer(url: String)

    suspend fun state(): SessionState
    suspend fun beginSignUp(): PasskeyRequest
    /**
     * `Confirm`: show the sign-in sheet with its request, and call this again with the answer. Throws `PasskeyUnsuitable`
     * when the passkey cannot protect the records. Then nothing was made.
     */
    suspend fun finishSignUp(ceremony: String, credentialJson: String): PasskeyStep
    /** Signs in on a new phone, again on one whose access has ended, or proves who is there before a protected action. */
    suspend fun beginSignIn(): PasskeyRequest
    suspend fun finishSignIn(ceremony: String, credentialJson: String): SessionState
    /** Six words that an agent needs to know that it reads the right account. */
    suspend fun fingerprint(): String?
    /** Ends the access of this phone and erases it. Use [trySignOut]. */
    suspend fun signOut(loseUnsent: Boolean)
    /** Clears data on this phone that can no longer be opened. The account on the server stays. */
    suspend fun eraseUnreadableData()

    // These throw `PasskeyNeeded` when the last use of the passkey was more than five minutes ago. Use [protected].
    suspend fun beginAddPasskey(): PasskeyRequest
    /** The same answers as [finishSignUp]. */
    suspend fun finishAddPasskey(ceremony: String, credentialJson: String): PasskeyStep
    /** What nobody could read after [signOutElsewhere]. Comes before it. */
    suspend fun unreadableRecords(): Losses
    /** After [unreadableRecords] the other phones wait. Lets them go on when the person changes their mind. */
    suspend fun cancelSignOutElsewhere()
    /** Records that no key on this phone opens. */
    suspend fun lostRecords(): List<String>
    /** What others wrote after their access had ended. Only after the server was restored from a backup. None of it counts. */
    suspend fun lateEntries(): List<LateEntry>
    /** The pages of exactly that entry, also when another version of the document counts. */
    suspend fun lateEntryFile(versionId: String, index: Int): ByteArray
    suspend fun keepLateEntry(versionId: String)
    /** For good, on all phones. */
    suspend fun discardLateEntry(versionId: String)
    /** Files that only older versions of a document name. Needs the network. */
    suspend fun olderFiles(): List<OlderFiles>
    suspend fun deleteOlderFiles(document: String)
    /** Ends the access of every other phone, every agent and every passkey but the one just used. */
    suspend fun signOutElsewhere()
    /** Closes the account everywhere. Returns when the server erases it. This phone keeps its records. */
    suspend fun deleteAccount(): Long
    suspend fun keepAccount()
    suspend fun closingDate(): Long?

    suspend fun previewPairing(code: String): PairingPreview
    suspend fun approvePairing(pairing: String, grants: List<AgentGrant>, expiresAt: Long?)
    suspend fun declinePairing(pairing: String)
    /** Also those whose access has ended. */
    suspend fun agents(): List<Agent>
    /** The name of the agent with this id. Null for a phone, and when it cannot be found out now. */
    suspend fun agentName(principal: String): String?
    suspend fun endAccess(agent: String)

    suspend fun sync(): SyncStatus
    suspend fun syncStatus(): SyncStatus
    suspend fun list(kind: RecordKind): List<Record>
    suspend fun get(id: String): Record?
    suspend fun history(id: String): List<Record>
    suspend fun search(text: String): List<Record>
    suspend fun create(draft: Draft): Record
    suspend fun createAll(drafts: List<Draft>): List<Record>
    suspend fun update(id: String, baseVersionId: String, draft: Draft): Record
    /** `versionId` is the version that was on the screen. */
    suspend fun markError(id: String, versionId: String)
    suspend fun deleteForever(id: String)
    suspend fun proposals(): List<Proposal>
    suspend fun accept(reviewed: Reviewed): Record
    suspend fun reject(id: String, versionId: String)
    /** Accepts linked suggestions in the right order: all of them, or none. */
    suspend fun acceptAll(reviewed: List<Reviewed>): List<Record>
    /** Suggestions that must be accepted before this one. */
    suspend fun missingReferences(id: String): List<String>
    suspend fun conflicts(): List<RecordConflict>
    /** Versions that are kept but not trusted. */
    suspend fun problems(): List<RecordProblem>
    /** The phone that imports from a health store. Null also when the one that did has lost its access. */
    suspend fun importer(): Importer?
    /** Makes this phone the importer, in place of any other. */
    suspend fun beginImport(sources: List<ImportSource>)
    /** Finished days, all or none. Safe to repeat. What the person changed or removed stays as it is. */
    suspend fun importDays(days: List<ImportedDay>): ImportOutcome
    suspend fun resolveConflict(record: String, mineVersionId: String, theirsVersionId: String, keepMine: Boolean)

    suspend fun course(id: String, today: String): CourseView?
    suspend fun courses(today: String): List<CourseView>
    suspend fun dosesForDay(day: String, timeZone: String, now: Long): List<PlannedDose>
    suspend fun symptomStats(symptom: String, from: String, to: String): SymptomStats
    suspend fun sectionKnown(section: RecordKind): Known
    suspend fun clinicianSummary(today: String): String
    /** The name and birth date go into the file and are not stored. */
    suspend fun exportIpsFor(now: Long, patient: IpsPatient): String

    suspend fun documentFile(document: String, index: Int): ByteArray
    suspend fun attachDocument(title: String, kind: String, collection: Collection, files: List<ScanFile>): String
    suspend fun scan(files: List<ScanFile>, collection: Collection): ScanOutcome

    // The chat with the AI. What may be sent is decided in the core.
    suspend fun chats(): List<ChatInfo>
    suspend fun startChat(): String
    suspend fun renameChat(chat: String, name: String)
    suspend fun deleteChat(chat: String)
    suspend fun deleteAllChats()
    /** Oldest first. When the last one is from the person it has no answer: see [pendingApproval] and [retryMessage]. */
    suspend fun chatMessages(chat: String): List<ChatMessage>
    suspend fun sendMessage(chat: String, text: String, progress: (ChatProgress) -> Unit): ChatTurn
    suspend fun retryMessage(chat: String, progress: (ChatProgress) -> Unit): ChatTurn
    /** `allowed` holds version ids. None of them means "Don't share". */
    suspend fun answerApproval(request: String, allowed: List<String>, scope: ApprovalScope): ChatTurn
    suspend fun pendingApproval(chat: String): ApprovalRequest?
    fun stopMessage(chat: String)
    /** The person left the chat. Ends what they approved in it. */
    fun closeChat(chat: String)
    /** A fixed sentence when the words sound like an emergency. Needs no network and no account. */
    fun emergencyNote(message: String): String?

    suspend fun visitSummary(appointment: String?, includeSensitive: Boolean): Answer
}

/** Records that no key opens, and records that can be read but have lost a file. */
data class Losses(val records: Int, val files: Int) {
    fun within(agreed: Losses) = records <= agreed.records && files <= agreed.files

    companion object { val NONE = Losses(0, 0) }
}
