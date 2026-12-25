package app.anamnesis

import uniffi.anamnesis_ffi.Importer
import uniffi.anamnesis_ffi.ImportSource
import uniffi.anamnesis_ffi.ImportedDay
import uniffi.anamnesis_ffi.ImportOutcome
import uniffi.anamnesis_core.StreamVia
import app.anamnesis.data.Losses
import uniffi.anamnesis_ffi.LateEntry
import uniffi.anamnesis_ffi.OlderFiles
import uniffi.anamnesis_ffi.PasskeyStep
import uniffi.anamnesis_ffi.Agent
import kotlinx.coroutines.launch
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.CoroutineScope
import uniffi.anamnesis_ffi.ChatListener
import uniffi.anamnesis_ffi.ChatTurn
import uniffi.anamnesis_ffi.ChatProgress
import uniffi.anamnesis_ffi.ChatMessage
import uniffi.anamnesis_ffi.ChatInfo
import uniffi.anamnesis_ffi.ApprovalScope
import uniffi.anamnesis_ffi.ApprovalRequest
import uniffi.anamnesis_ffi.AppException
import java.util.concurrent.ConcurrentHashMap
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
import uniffi.anamnesis_ffi.eraseLocalData

/** The real data source. All of it comes from the Rust core; nothing is cached or computed here. */
class CoreRepository(
    private val dataDir: File,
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
        return AppCore(dataDir.path, url, secure).also { it.setListener(listener) }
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
    override suspend fun finishSignUp(ceremony: String, credentialJson: String): PasskeyStep = writing { finishSignUp(ceremony, credentialJson) }
    override suspend fun beginSignIn(): PasskeyRequest = reading { beginSignIn() }
    override suspend fun finishSignIn(ceremony: String, credentialJson: String): SessionState = writing { finishSignIn(ceremony, credentialJson) }
    override suspend fun fingerprint(): String? = reading { fingerprint() }
    override suspend fun signOut(loseUnsent: Boolean) = writing { signOut(loseUnsent) }
    override suspend fun unreadableRecords(): Losses = reading { checkSignOutEverywhereElse() }.partition { it.versions > 0u }.let { (records, files) -> Losses(records.size, files.size) }
    override suspend fun cancelSignOutElsewhere() = reading { cancelSignOutEverywhereElse() }
    override suspend fun lostRecords(): List<String> = reading { unreadableRecords() }.map { it.record }
    override suspend fun lateEntries(): List<LateEntry> = reading { lateEntries() }
    override suspend fun lateEntryFile(versionId: String, index: Int): ByteArray = reading { lateEntryFile(versionId, index.toUInt()) }
    override suspend fun keepLateEntry(versionId: String) { writing { keepLateEntry(versionId) } }
    override suspend fun discardLateEntry(versionId: String) = writing { discardLateEntry(versionId) }
    override suspend fun olderFiles(): List<OlderFiles> = reading { olderFiles() }
    override suspend fun deleteOlderFiles(document: String) = writing { deleteOlderFiles(document) }
    override suspend fun signOutElsewhere() = writing { signOutEverywhereElse() }
    override suspend fun keepAccount() = writing { keepAccount() }
    override suspend fun deleteAccount(): Long = writing { deleteAccount() }
    override suspend fun closingDate(): Long? = reading { closingDate() }
    override suspend fun beginAddPasskey(): PasskeyRequest = reading { beginAddPasskey() }
    override suspend fun finishAddPasskey(ceremony: String, credentialJson: String): PasskeyStep = writing { finishAddPasskey(ceremony, credentialJson) }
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

    override suspend fun previewPairing(code: String): PairingPreview = reading { previewPairing(code) }
    override suspend fun approvePairing(pairing: String, grants: List<AgentGrant>, expiresAt: Long?) = writing { approvePairing(pairing, grants, expiresAt) }
    override suspend fun declinePairing(pairing: String) = reading { declinePairing(pairing) }
    override suspend fun agents(): List<Agent> = reading { agents() }.also { all -> names.putAll(all.associate { it.id to it.name }) }
    override suspend fun endAccess(agent: String) = writing { endAgentAccess(agent) }

    /** Agent names by id, "" for anyone else. Asking the core for them also syncs, which is too slow to do for every note. */
    private val names = ConcurrentHashMap<String, String>()
    private val asking = Mutex()
    private var nextTry = 0L

    override suspend fun agentName(principal: String): String? = asking.withLock {
        if (!names.containsKey(principal) && System.currentTimeMillis() >= nextTry) {
            nextTry = System.currentTimeMillis() + 60_000
            try {
                agents()
                names.putIfAbsent(principal, "")
            } catch (_: AppException) {}
        }
        names[principal]?.ifEmpty { null }
    }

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
    override suspend fun importer(): Importer? = reading { importer() }
    override suspend fun beginImport(sources: List<ImportSource>) = writing { beginImport(StreamVia.HEALTH_CONNECT, sources) }
    override suspend fun importDays(days: List<ImportedDay>): ImportOutcome = reading { importDays(StreamVia.HEALTH_CONNECT, days) }.also { if (it.added + it.changed > 0u) changed() }
    override suspend fun resolveConflict(record: String, mineVersionId: String, theirsVersionId: String, keepMine: Boolean) = writing { resolveConflict(record, mineVersionId, theirsVersionId, keepMine) }

    override suspend fun course(id: String, today: String): CourseView? = reading { course(id, today) }
    override suspend fun courses(today: String): List<CourseView> = reading { courses(today) }
    override suspend fun dosesForDay(day: String, timeZone: String, now: Long): List<PlannedDose> = reading { dosesForDay(day, timeZone, now) }
    override suspend fun symptomStats(symptom: String, from: String, to: String): SymptomStats = reading { symptomStats(symptom, from, to) }
    override suspend fun sectionKnown(section: RecordKind): Known = reading { sectionKnown(section) }
    override suspend fun clinicianSummary(today: String): String = reading { clinicianSummary(today) }
    override suspend fun exportIpsFor(now: Long, patient: IpsPatient): String = reading { exportIpsFor(now, patient) }

    override suspend fun documentFile(document: String, index: Int): ByteArray = reading { documentFile(document, index.toUInt()) }
    override suspend fun attachDocument(title: String, kind: String, collection: Collection, files: List<ScanFile>): String = writing { attachDocument(title, kind, collection, files) }
    override suspend fun scan(files: List<ScanFile>, collection: Collection): ScanOutcome = writing { scan(files, collection) }

    override suspend fun chats(): List<ChatInfo> = reading { chats() }
    override suspend fun startChat(): String = writing { startChat() }
    override suspend fun renameChat(chat: String, name: String) = writing { renameChat(chat, name) }
    override suspend fun deleteChat(chat: String) = writing { deleteChat(chat) }
    override suspend fun deleteAllChats() = writing { deleteAllChats() }
    override suspend fun chatMessages(chat: String): List<ChatMessage> = reading { chatMessages(chat) }
    override suspend fun sendMessage(chat: String, text: String, progress: (ChatProgress) -> Unit): ChatTurn = reading { sendMessage(chat, text, listening(progress)) }
    override suspend fun retryMessage(chat: String, progress: (ChatProgress) -> Unit): ChatTurn = reading { retryMessage(chat, listening(progress)) }
    override suspend fun answerApproval(request: String, allowed: List<String>, scope: ApprovalScope): ChatTurn = reading { answerApproval(request, allowed, scope) }
    override suspend fun pendingApproval(chat: String): ApprovalRequest? = reading { pendingApproval(chat) }
    override fun stopMessage(chat: String) = later { stopMessage(chat) }
    override fun closeChat(chat: String) = later { closeChat(chat) }
    override fun emergencyNote(message: String): String? = uniffi.anamnesis_ffi.emergencyNote(message)

    private fun listening(tell: (ChatProgress) -> Unit) = object : ChatListener {
        override fun onProgress(progress: ChatProgress) = tell(progress)
    }

    /** For calls that must also happen when the screen that asked is already gone. */
    private val background = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private fun later(call: AppCore.() -> Unit) {
        background.launch { try { core().call() } catch (_: AppException) {} }
    }

    override suspend fun visitSummary(appointment: String?, includeSensitive: Boolean): Answer = reading { visitSummary(appointment, includeSensitive) }
}
