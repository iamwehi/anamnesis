package app.anamnesis.data

import uniffi.anamnesis_ffi.ReviewItem
import uniffi.anamnesis_ffi.Reconnect
import uniffi.anamnesis_ffi.PendingReplacement
import uniffi.anamnesis_ffi.PendingMove
import uniffi.anamnesis_ffi.MoveResult
import uniffi.anamnesis_ffi.PasskeyInfo
import kotlinx.coroutines.flow.StateFlow
import uniffi.anamnesis_core.CheckIn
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
import uniffi.anamnesis_ffi.NewAccount
import uniffi.anamnesis_ffi.PairingPreview
import uniffi.anamnesis_ffi.PasskeyRequest
import uniffi.anamnesis_ffi.Principal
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
    suspend fun finishSignUp(ceremony: String, credentialJson: String): NewAccount
    suspend fun beginSignIn(): PasskeyRequest
    suspend fun finishSignIn(ceremony: String, credentialJson: String): SessionState
    suspend fun unlockWithRecovery(words: String)
    suspend fun fingerprint(): String?
    suspend fun signOutAndErase()
    /** Clears data on this device that can no longer be opened. The account on the server stays. */
    suspend fun eraseUnreadableData()
    /** Asks the server, so it fails while offline. */
    suspend fun passkeys(): List<PasskeyInfo>
    suspend fun removePasskey(id: String)
    suspend fun beginAddPasskey(): PasskeyRequest
    /** True when the new passkey can also open the records on a new device. */
    suspend fun finishAddPasskey(ceremony: String, credentialJson: String): Boolean
    /** Closes the account everywhere at once. Returns when the server erases it. This device keeps its records. */
    suspend fun deleteAccount(): Long
    suspend fun closingDate(): Long?
    /** Never offered after a theft: the thief would still have the keys. */
    suspend fun cancelDeletion(words: String)
    suspend fun deleteAccountNow(words: String)

    /** Freezes the account for everyone and returns the new recovery words. */
    suspend fun beginKeyReplacement(oldWords: String): String
    suspend fun pendingKeyReplacement(): PendingReplacement?
    suspend fun finishKeyReplacement(): Reconnect
    suspend fun cancelKeyReplacement()
    /** Who has to connect again after a key replacement or a move, until [reconnectDone]. */
    suspend fun toReconnect(): Reconnect?
    suspend fun reconnectDone()
    suspend fun removedDevices(): List<Principal>
    suspend fun changesBy(principal: String, since: Long): List<ReviewItem>
    suspend fun restoreVersion(record: String, versionId: String, baseVersionId: String): Record

    suspend fun beginMove(): PasskeyRequest
    suspend fun finishMoveSignUp(ceremony: String, credentialJson: String): NewAccount
    suspend fun pendingMove(): PendingMove?
    /** Copies everything to the new account, then uses that one. After an error, call it again. */
    suspend fun runMove(progress: (done: Int, total: Int) -> Unit): MoveResult
    suspend fun abandonMove()
    suspend fun hasOldAccount(): Boolean
    suspend fun deleteOldAccount(): Long
    suspend fun forgetOldAccount()

    suspend fun wordsCheckDue(now: Long): Boolean
    suspend fun checkWords(words: String): Boolean
    suspend fun snoozeWordsCheck(now: Long)

    suspend fun beginJoin(): String
    suspend fun waitForJoin()
    /** The code of a request that still waits, also after the app was closed. */
    suspend fun pendingJoin(): String?
    suspend fun cancelJoin()
    /** The six words to compare before [confirmJoin]. They may differ from the ones this device had. */
    suspend fun joinToConfirm(): String?
    /** The person saw the same words on the approving device. Until then the session stays locked. */
    suspend fun confirmJoin()
    suspend fun previewPairing(code: String): PairingPreview
    suspend fun approvePairing(pairing: String, grants: List<AgentGrant>, expiresAt: Long?)
    suspend fun declinePairing(pairing: String)
    suspend fun principals(): List<Principal>
    /** The name of the agent with this id. Null for a device, and when it cannot be found out now. */
    suspend fun agentName(principal: String): String?
    suspend fun revoke(principal: String)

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
    suspend fun resolveConflict(record: String, mineVersionId: String, theirsVersionId: String, keepMine: Boolean)

    suspend fun course(id: String, today: String): CourseView?
    suspend fun courses(today: String): List<CourseView>
    suspend fun dosesForDay(day: String, timeZone: String, now: Long): List<PlannedDose>
    suspend fun checkInsForDay(day: String, timeZone: String, now: Long): List<CheckIn>
    suspend fun symptomStats(symptom: String, from: String, to: String): SymptomStats
    suspend fun sectionKnown(section: RecordKind): Known
    suspend fun clinicianSummary(today: String): String
    /** The name and birth date go into the file and are not stored. */
    suspend fun exportIpsFor(now: Long, patient: IpsPatient): String

    suspend fun documentFile(document: String, index: Int): ByteArray
    suspend fun attachDocument(title: String, kind: String, collection: Collection, files: List<ScanFile>): String
    suspend fun scan(files: List<ScanFile>, collection: Collection): ScanOutcome
    suspend fun ask(question: String, includeSensitive: Boolean): Answer
    suspend fun visitSummary(appointment: String?, includeSensitive: Boolean): Answer
}
