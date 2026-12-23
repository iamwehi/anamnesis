package app.anamnesis

import uniffi.anamnesis_ffi.ReviewItem
import uniffi.anamnesis_ffi.Reconnect
import uniffi.anamnesis_ffi.PendingReplacement
import uniffi.anamnesis_ffi.PendingMove
import uniffi.anamnesis_ffi.MoveResult
import uniffi.anamnesis_ffi.MoveListener
import uniffi.anamnesis_ffi.AppException
import java.util.concurrent.ConcurrentHashMap
import uniffi.anamnesis_ffi.PasskeyInfo
import app.anamnesis.data.HealthRepository
import java.io.File
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import uniffi.anamnesis_ffi.AppCore
import uniffi.anamnesis_ffi.ChangeListener
import uniffi.anamnesis_ffi.SecureStore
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
import uniffi.anamnesis_ffi.eraseLocalData

/** The real data source. All of it comes from the Rust core; nothing is cached or computed here. */
class CoreRepository(
    private val dataDir: File,
    private val deviceName: String,
    private val secure: SecureStore,
    server: String,
    private val rememberServer: (String) -> Unit,
) : HealthRepository {
    private val changes = MutableStateFlow(0L)
    override val revision: StateFlow<Long> = changes

    @Volatile override var serverUrl: String = server
        private set

    private val opening = Mutex()
    private var open: AppCore? = null
    private val listener = object : ChangeListener {
        override fun onChange() = changed()
    }

    private fun changed() = changes.update { it + 1 }

    private suspend fun core(): AppCore = opening.withLock {
        open ?: openCore(serverUrl).also { open = it }
    }

    private fun openCore(url: String): AppCore {
        dataDir.mkdirs()
        return AppCore(dataDir.path, url, deviceName, secure).also { it.setListener(listener) }
    }

    private suspend fun <T> reading(call: suspend AppCore.() -> T): T = withContext(Dispatchers.IO) { core().call() }

    private suspend fun <T> writing(call: suspend AppCore.() -> T): T = reading(call).also { changed() }

    override suspend fun useServer(url: String) {
        withContext(Dispatchers.IO) {
            opening.withLock {
                check(open?.state().let { it == null || it == SessionState.NO_ACCOUNT }) { "Sign out before changing the server" }
                val previous = open
                open = null
                previous?.close()
                try {
                    open = openCore(url)
                } catch (e: CancellationException) {
                    throw e
                } catch (e: Exception) {
                    open = openCore(serverUrl)
                    throw e
                }
                serverUrl = url
                rememberServer(url)
            }
        }
        changed()
    }

    override suspend fun state(): SessionState = reading { state() }
    override suspend fun beginSignUp(): PasskeyRequest = reading { beginSignUp() }
    override suspend fun finishSignUp(ceremony: String, credentialJson: String): NewAccount = writing { finishSignUp(ceremony, credentialJson) }
    override suspend fun beginSignIn(): PasskeyRequest = reading { beginSignIn() }
    override suspend fun finishSignIn(ceremony: String, credentialJson: String): SessionState = writing { finishSignIn(ceremony, credentialJson) }
    override suspend fun unlockWithRecovery(words: String) = writing { unlockWithRecovery(words) }
    override suspend fun fingerprint(): String? = reading { fingerprint() }
    override suspend fun signOutAndErase() = writing { signOutAndErase() }
    override suspend fun deleteAccount(): Long = writing { deleteAccount() }
    override suspend fun closingDate(): Long? = reading { closingDate() }
    override suspend fun cancelDeletion(words: String) = writing { cancelDeletion(words) }
    override suspend fun deleteAccountNow(words: String) = writing { deleteAccountNow(words) }
    override suspend fun beginKeyReplacement(oldWords: String): String = writing { beginKeyReplacement(oldWords) }
    override suspend fun pendingKeyReplacement(): PendingReplacement? = reading { pendingKeyReplacement() }
    override suspend fun finishKeyReplacement(): Reconnect = writing { finishKeyReplacement() }
    override suspend fun cancelKeyReplacement() = writing { cancelKeyReplacement() }
    override suspend fun toReconnect(): Reconnect? = reading { toReconnect() }
    override suspend fun reconnectDone() = writing { reconnectDone() }
    override suspend fun removedDevices(): List<Principal> = reading { removedDevices() }
    override suspend fun changesBy(principal: String, since: Long): List<ReviewItem> = reading { changesBy(principal, since) }
    override suspend fun restoreVersion(record: String, versionId: String, baseVersionId: String): Record = writing { restoreVersion(record, versionId, baseVersionId) }
    override suspend fun beginMove(): PasskeyRequest = reading { beginMove() }
    override suspend fun finishMoveSignUp(ceremony: String, credentialJson: String): NewAccount = writing { finishMoveSignUp(ceremony, credentialJson) }
    override suspend fun pendingMove(): PendingMove? = reading { pendingMove() }
    override suspend fun runMove(progress: (Int, Int) -> Unit): MoveResult = writing {
        runMove(object : MoveListener {
            override fun onProgress(done: UInt, total: UInt) = progress(done.toInt(), total.toInt())
        })
    }
    override suspend fun abandonMove() = writing { abandonMove() }
    override suspend fun hasOldAccount(): Boolean = reading { hasOldAccount() }
    override suspend fun deleteOldAccount(): Long = writing { deleteOldAccount() }
    override suspend fun forgetOldAccount() = writing { forgetOldAccount() }
    override suspend fun wordsCheckDue(now: Long): Boolean = reading { wordsCheckDue(now) }
    override suspend fun checkWords(words: String): Boolean = writing { checkWords(words) }
    override suspend fun snoozeWordsCheck(now: Long) = writing { snoozeWordsCheck(now) }
    override suspend fun passkeys(): List<PasskeyInfo> = reading { passkeys() }
    override suspend fun removePasskey(id: String) = writing { removePasskey(id) }
    override suspend fun beginAddPasskey(): PasskeyRequest = reading { beginAddPasskey() }
    override suspend fun finishAddPasskey(ceremony: String, credentialJson: String): Boolean = writing { finishAddPasskey(ceremony, credentialJson) }
    override suspend fun eraseUnreadableData() {
        withContext(Dispatchers.IO) {
            opening.withLock {
                open?.close()
                open = null
                eraseLocalData(dataDir.path, secure)
            }
        }
        changed()
    }

    override suspend fun beginJoin(): String = reading { beginJoin() }
    override suspend fun waitForJoin() = writing { waitForJoin() }
    override suspend fun pendingJoin(): String? = reading { pendingJoin() }
    override suspend fun cancelJoin() = reading { cancelJoin() }
    override suspend fun joinToConfirm(): String? = reading { joinToConfirm() }
    override suspend fun confirmJoin() = writing { confirmJoin() }
    override suspend fun previewPairing(code: String): PairingPreview = reading { previewPairing(code) }
    override suspend fun approvePairing(pairing: String, grants: List<AgentGrant>, expiresAt: Long?) = writing { approvePairing(pairing, grants, expiresAt) }
    override suspend fun declinePairing(pairing: String) = reading { declinePairing(pairing) }
    override suspend fun principals(): List<Principal> = reading { principals() }.also { all -> names.putAll(all.associate { it.id to if (it.isAgent) it.name else "" }) }

    /** Agent names by id, "" for devices. Asking the core for them also syncs, which is too slow to do for every note. */
    private val names = ConcurrentHashMap<String, String>()
    private val asking = Mutex()
    private var nextTry = 0L

    override suspend fun agentName(principal: String): String? = asking.withLock {
        if (principal !in names && System.currentTimeMillis() >= nextTry) {
            nextTry = System.currentTimeMillis() + 60_000
            try { principals() } catch (_: AppException) {}
        }
        names[principal]?.ifEmpty { null }
    }
    override suspend fun revoke(principal: String) = writing { revoke(principal) }

    override suspend fun sync(): SyncStatus = writing { sync() }
    override suspend fun syncStatus(): SyncStatus = reading { syncStatus() }
    override suspend fun list(kind: RecordKind): List<Record> = reading { list(kind) }
    override suspend fun get(id: String): Record? = reading { get(id) }
    override suspend fun history(id: String): List<Record> = reading { history(id) }
    override suspend fun search(text: String): List<Record> = reading { search(text) }
    override suspend fun create(draft: Draft): Record = writing { create(draft) }
    override suspend fun createAll(drafts: List<Draft>): List<Record> = writing { createAll(drafts) }
    override suspend fun update(id: String, baseVersionId: String, draft: Draft): Record = writing { update(id, baseVersionId, draft) }
    override suspend fun markError(id: String, versionId: String) = writing { markError(id, versionId) }
    override suspend fun deleteForever(id: String) = writing { deleteForever(id) }
    override suspend fun proposals(): List<Proposal> = reading { proposals() }
    override suspend fun accept(reviewed: Reviewed): Record = writing { accept(reviewed) }
    override suspend fun reject(id: String, versionId: String) = writing { reject(id, versionId) }
    override suspend fun acceptAll(reviewed: List<Reviewed>): List<Record> = writing { acceptAll(reviewed) }
    override suspend fun missingReferences(id: String): List<String> = reading { missingReferences(id) }
    override suspend fun conflicts(): List<RecordConflict> = reading { conflicts() }
    override suspend fun problems(): List<RecordProblem> = reading { problems() }
    override suspend fun resolveConflict(record: String, mineVersionId: String, theirsVersionId: String, keepMine: Boolean) = writing { resolveConflict(record, mineVersionId, theirsVersionId, keepMine) }

    override suspend fun course(id: String, today: String): CourseView? = reading { course(id, today) }
    override suspend fun courses(today: String): List<CourseView> = reading { courses(today) }
    override suspend fun dosesForDay(day: String, timeZone: String, now: Long): List<PlannedDose> = reading { dosesForDay(day, timeZone, now) }
    override suspend fun checkInsForDay(day: String, timeZone: String, now: Long): List<CheckIn> = reading { checkInsForDay(day, timeZone, now) }
    override suspend fun symptomStats(symptom: String, from: String, to: String): SymptomStats = reading { symptomStats(symptom, from, to) }
    override suspend fun sectionKnown(section: RecordKind): Known = reading { sectionKnown(section) }
    override suspend fun clinicianSummary(today: String): String = reading { clinicianSummary(today) }
    override suspend fun exportIpsFor(now: Long, patient: IpsPatient): String = reading { exportIpsFor(now, patient) }

    override suspend fun documentFile(document: String, index: Int): ByteArray = reading { documentFile(document, index.toUInt()) }
    override suspend fun attachDocument(title: String, kind: String, collection: Collection, files: List<ScanFile>): String = writing { attachDocument(title, kind, collection, files) }
    override suspend fun scan(files: List<ScanFile>, collection: Collection): ScanOutcome = writing { scan(files, collection) }
    override suspend fun ask(question: String, includeSensitive: Boolean): Answer = reading { ask(question, includeSensitive) }
    override suspend fun visitSummary(appointment: String?, includeSensitive: Boolean): Answer = reading { visitSummary(appointment, includeSensitive) }
}
