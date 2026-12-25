package app.anamnesis

import uniffi.anamnesis_ffi.Importer
import uniffi.anamnesis_ffi.ImportSource
import uniffi.anamnesis_ffi.ImportedDay
import uniffi.anamnesis_ffi.ImportedValue
import uniffi.anamnesis_ffi.ImportOutcome
import app.anamnesis.data.Losses
import uniffi.anamnesis_ffi.LateEntry
import uniffi.anamnesis_ffi.OlderFiles
import uniffi.anamnesis_ffi.PasskeyStep
import uniffi.anamnesis_ffi.ApprovalItem
import uniffi.anamnesis_ffi.ChatTurn
import uniffi.anamnesis_ffi.ChatProgress
import uniffi.anamnesis_ffi.ChatMessage
import uniffi.anamnesis_ffi.ChatInfo
import uniffi.anamnesis_ffi.ApprovalScope
import uniffi.anamnesis_ffi.ApprovalRequest
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.dayOrNull
import app.anamnesis.data.id
import app.anamnesis.data.kind
import app.anamnesis.data.links
import java.time.Instant
import java.time.LocalDate
import java.time.LocalTime
import java.time.ZoneId
import java.time.temporal.ChronoUnit
import java.util.UUID
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import uniffi.anamnesis_core.*
import uniffi.anamnesis_core.Collection
import uniffi.anamnesis_ffi.AgentGrant
import uniffi.anamnesis_ffi.Answer
import uniffi.anamnesis_ffi.AppException
import uniffi.anamnesis_ffi.Draft
import uniffi.anamnesis_ffi.PairingPreview
import uniffi.anamnesis_ffi.PasskeyRequest
import uniffi.anamnesis_ffi.Agent
import uniffi.anamnesis_ffi.Proposal
import uniffi.anamnesis_ffi.RecordConflict
import uniffi.anamnesis_ffi.RecordProblem
import uniffi.anamnesis_ffi.Reviewed
import uniffi.anamnesis_ffi.ScanFile
import uniffi.anamnesis_ffi.ScanOutcome
import uniffi.anamnesis_ffi.SessionState
import uniffi.anamnesis_ffi.SyncStatus

/**
 * Keeps invented records in memory. For previews, tests and the demo app only: it has no encryption, no network and
 * only a rough copy of the core's rules. The real app does not contain this class.
 */
class FakeRepository(var session: SessionState = SessionState.READY, private val pause: Long = 0, val now: () -> Instant = Instant::now) : HealthRepository {
    override val revision: MutableStateFlow<Long> = MutableStateFlow(0L)
    override var serverUrl = "https://demo.invalid"
        private set

    /** Facts, by id: every version, oldest first. */
    val versions = linkedMapOf<String, MutableList<Record>>()
    val waiting = mutableListOf<Proposal>()
    val clashes = mutableListOf<RecordConflict>()
    val agents = mutableListOf<Agent>()
    val files = mutableMapOf<String, List<ScanFile>>()
    var status = SyncStatus(now().minusSeconds(240).toEpochMilli(), 0u, 0u, null)
    /** Set to make the next calls fail, for tests. */
    var failure: Exception? = null
    var lastDrafts: List<Draft> = emptyList()
    var approved: Triple<String, List<AgentGrant>, Long?>? = null

    private suspend fun slow() { failure?.let { throw it }; if (pause > 0) delay(pause) }
    fun changed() = revision.update { it + 1 }

    override suspend fun useServer(url: String) { serverUrl = url; changed() }
    override suspend fun state() : SessionState { failure?.let { throw it }; return session }
    override suspend fun beginSignUp() = slow().let { PasskeyRequest("demo", "{}") }
    /** When the passkey gives the secret that opens the records. Password managers differ. */
    enum class Secret { AT_CREATION, AT_USE, NEVER }
    var secret = Secret.AT_CREATION
    private fun made(ceremony: String, finish: () -> Unit): PasskeyStep = when {
        secret == Secret.NEVER -> throw AppException.PasskeyUnsuitable()
        secret == Secret.AT_USE && ceremony != CONFIRM -> PasskeyStep.Confirm(PasskeyRequest(CONFIRM, "{}"))
        else -> { finish(); PasskeyStep.Done }
    }
    var passkeys = 1
    /** Whether the passkey was used just before. The real server checks this. */
    var proved = false
    private fun needPasskey() { if (!proved) throw AppException.PasskeyNeeded() }

    override suspend fun finishSignUp(ceremony: String, credentialJson: String): PasskeyStep {
        slow()
        return made(ceremony) { session = SessionState.READY; proved = true; changed() }
    }
    override suspend fun beginSignIn() = slow().let { PasskeyRequest("demo", "{}") }
    override suspend fun finishSignIn(ceremony: String, credentialJson: String): SessionState {
        slow()
        proved = true
        if (full) throw AppException.OthersMustSignOut("too many phones")
        if (restored) throw AppException.ServerRestored()
        if (session != SessionState.CLOSING) session = SessionState.READY
        changed()
        return session
    }
    override suspend fun fingerprint(): String? = FINGERPRINT.takeIf { session != SessionState.NO_ACCOUNT }
    /** Changes that never reached the server. */
    var unsent = false
    override suspend fun signOut(loseUnsent: Boolean) { if (unsent && !loseUnsent) throw AppException.Refused("some changes are only on this phone"); unsent = false; session = SessionState.NO_ACCOUNT; proved = false; changed() }
    override suspend fun eraseUnreadableData() { failure = null; session = SessionState.NO_ACCOUNT; changed() }

    override suspend fun beginAddPasskey() = slow().let { needPasskey(); PasskeyRequest("demo", "{}") }
    override suspend fun finishAddPasskey(ceremony: String, credentialJson: String): PasskeyStep { slow(); needPasskey(); if (restored) throw AppException.ServerRestored(); return made(ceremony) { passkeys++ } }
    var unreadable = 0
    var unreadableFiles = 0
    /** Too many phones use the account, so a sign-in first asks to sign out the others. */
    var full = false
    /** The server was set back to before the last "Sign out everywhere else". */
    var restored = false
    /** The other phones cannot send anything. */
    var held = false
    var lost = emptyList<String>()
    val late = mutableListOf<LateEntry>()
    val older = mutableListOf<OlderFiles>()
    override suspend fun unreadableRecords() = slow().let { held = true; Losses(unreadable, unreadableFiles) }
    override suspend fun cancelSignOutElsewhere() { held = false }
    override suspend fun lostRecords() = lost
    override suspend fun lateEntries() = late.toList()
    override suspend fun lateEntryFile(versionId: String, index: Int) = documentFile(late.first { it.entry.envelope.versionId == versionId }.entry.id, index)
    override suspend fun keepLateEntry(versionId: String) {
        slow()
        val entry = late.first { it.entry.envelope.versionId == versionId }.entry
        put(entry.id, entry.body, entry.envelope.collection)
        late.removeAll { it.entry.id == entry.id }
        changed()
    }
    override suspend fun discardLateEntry(versionId: String) { slow(); late.removeAll { it.entry.envelope.versionId == versionId }; changed() }
    override suspend fun olderFiles() = slow().let { older.toList() }
    override suspend fun deleteOlderFiles(document: String) { slow(); older.removeAll { it.document == document } }
    override suspend fun signOutElsewhere() {
        slow(); needPasskey()
        agents.replaceAll { it.copy(ended = true) }
        passkeys = 1
        full = false
        restored = false
        held = false
        if (session != SessionState.CLOSING) session = SessionState.READY
        changed()
    }
    private var eraseAt: Long? = null
    override suspend fun deleteAccount(): Long {
        slow(); needPasskey()
        session = SessionState.CLOSING
        return now().plusSeconds(7 * 86_400L).toEpochMilli().also { eraseAt = it; changed() }
    }
    override suspend fun keepAccount() { slow(); needPasskey(); session = SessionState.READY; changed() }
    override suspend fun closingDate() = eraseAt.takeIf { session == SessionState.CLOSING }

    override suspend fun previewPairing(code: String): PairingPreview {
        slow()
        return PairingPreview("pair-1", "Desk assistant", "7Q4K-2MXD")
    }
    override suspend fun approvePairing(pairing: String, grants: List<AgentGrant>, expiresAt: Long?) {
        slow()
        if (full) throw AppException.OthersMustSignOut("too many phones")
        approved = Triple(pairing, grants, expiresAt)
        agents += Agent(newId(), "Desk assistant", grants, now().toEpochMilli(), expiresAt, false)
        changed()
    }
    override suspend fun declinePairing(pairing: String) = slow()
    override suspend fun agents() = agents.toList()
    override suspend fun agentName(principal: String) = agents.firstOrNull { it.id == principal }?.name
    override suspend fun endAccess(agent: String) { slow(); agents.replaceAll { if (it.id == agent) it.copy(ended = true) else it }; changed() }

    var syncs = 0
    override suspend fun sync(): SyncStatus { slow(); syncs++; status = SyncStatus(now().toEpochMilli(), 0u, clashes.size.toUInt(), status.problem); return status }
    override suspend fun syncStatus() = SyncStatus(status.lastSynced, status.waiting, clashes.size.toUInt(), status.problem)

    private fun fact(id: String): Record? = versions[id]?.lastOrNull()?.takeIf { it.envelope.state == RecordState.CONFIRMED }
    private fun facts() = versions.keys.mapNotNull(::fact)
    override suspend fun list(kind: RecordKind): List<Record> { failure?.let { throw it }; return facts().filter { it.body.kind() == kind } }
    override suspend fun get(id: String) = fact(id)
    override suspend fun history(id: String) = versions[id].orEmpty().toList()
    override suspend fun search(text: String) = facts().filter { it.body.toString().contains(text, ignoreCase = true) }

    override suspend fun create(draft: Draft) = createAll(listOf(draft)).single()
    override suspend fun createAll(drafts: List<Draft>): List<Record> {
        slow()
        lastDrafts = drafts
        val ids = drafts.map { newId() }
        fun String.real() = if (startsWith("@")) ids[drop(1).toInt()] else this
        return drafts.mapIndexed { i, draft ->
            val body = when (val b = draft.body) {
                is Body.Regimen -> Body.Regimen(b.value.copy(course = b.value.course.real(), product = b.value.product?.real()))
                else -> b
            }
            put(ids[i], body, draft.collection, draft.source, draft.documents, draft.note)
        }.also { status = SyncStatus(status.lastSynced, status.waiting + drafts.size.toUInt(), 0u, null); changed() }
    }

    fun put(
        id: String, body: Body, collection: Collection = Collection.GENERAL, source: Source = Source(SourceKind.MYSELF, null, null), documents: List<String> = emptyList(),
        note: String? = null, at: Instant = now(), state: RecordState = RecordState.CONFIRMED,
    ): Record {
        val before = versions[id]?.lastOrNull()?.envelope
        val record = Record(Envelope(id, collection, (before?.version ?: 0u) + 1u, before?.versionId, newId(), at.toEpochMilli(), before?.firstRecordedAt ?: at.toEpochMilli(), "this-device", source, state, documents, note), body)
        versions.getOrPut(id) { mutableListOf() } += record
        return record
    }

    override suspend fun update(id: String, baseVersionId: String, draft: Draft): Record {
        slow()
        lastDrafts = listOf(draft)
        if (versions[id]?.last()?.envelope?.versionId != baseVersionId) throw AppException.Conflict()
        return put(id, draft.body, draft.collection, draft.source, draft.documents, draft.note).also { changed() }
    }
    override suspend fun markError(id: String, versionId: String) { slow(); if (versions[id]?.last()?.envelope?.versionId != versionId) throw AppException.Conflict(); fact(id)?.let { put(id, it.body, state = RecordState.ENTERED_IN_ERROR) }; changed() }
    override suspend fun deleteForever(id: String) { slow(); versions.remove(id); talks.values.forEach { talk -> talk.messages.removeAll { id in it.cites } }; changed() }

    override suspend fun proposals() = waiting.toList()
    override suspend fun accept(reviewed: Reviewed): Record {
        if (missingReferences(reviewed.id).isNotEmpty()) throw AppException.Refused("accept the records it uses first")
        return acceptAll(listOf(reviewed)).single()
    }
    private fun newest(id: String, versionId: String) = waiting.firstOrNull { it.proposed.id == id && it.proposed.envelope.versionId == versionId } ?: throw AppException.Conflict()
    override suspend fun reject(id: String, versionId: String) { slow(); waiting -= newest(id, versionId); changed() }
    override suspend fun acceptAll(reviewed: List<Reviewed>): List<Record> {
        slow()
        val chosen = reviewed.map { newest(it.id, it.versionId) to it.edited }
        val ids = reviewed.map { it.id }
        if (ids.any { id -> missingReferences(id).any { it !in ids } }) throw AppException.Refused("accept the records they use first")
        waiting -= chosen.map { it.first }.toSet()
        return chosen.map { (p, edited) -> p.proposed.let {
            versions.getOrPut(it.id) { mutableListOf() } += it // The suggestion itself stays in the history.
             put(it.id, edited ?: it.body, it.envelope.collection, it.envelope.source, it.envelope.documents, it.envelope.note) } }.also { changed() }
    }
    /** Another device or agent replaces a suggestion while it waits. */
    fun replaceProposal(id: String, body: Body) {
        waiting.replaceAll { p -> if (p.proposed.id != id) p else p.copy(proposed = p.proposed.copy(envelope = p.proposed.envelope.copy(versionId = newId(), version = p.proposed.envelope.version + 1u), body = body)) }
        changed()
    }
    override suspend fun missingReferences(id: String): List<String> {
        val pending = waiting.map { it.proposed.id }.toSet()
        return waiting.first { it.proposed.id == id }.proposed.body.links().filter { it in pending && fact(it) == null }.distinct()
    }
    val untrusted = mutableListOf<RecordProblem>()
    override suspend fun problems() = untrusted.toList()

    /** The phone that imports: null for none. */
    var importer: Importer? = null
    var imports = 0
    override suspend fun importer() = importer
    override suspend fun beginImport(sources: List<ImportSource>) { slow(); if (sources.isNotEmpty()) importer = Importer("this-device", true) }
    override suspend fun importDays(days: List<ImportedDay>): ImportOutcome {
        slow()
        if (importer?.isThisDevice != true) throw AppException.Refused("this device does not import health data")
        imports++
        var (added, replaced, unchanged) = Triple(0u, 0u, 0u)
        for (d in days) {
            fun q(value: String, unit: String) = Quantity(value, unit, null)
            fun summary(metric: String, total: Quantity? = null, average: Quantity? = null, minimum: Quantity? = null, maximum: Quantity? = null) =
                Body.DailySummary(DailySummary(metric, d.day, d.timeZone, minimum, maximum, average, total, null, listOf("stream-$metric"), "health_connect_$metric v1"))
            val body = when (val v = d.value) {
                is ImportedValue.Steps -> summary("steps", q(v.total, "steps"))
                is ImportedValue.Sleep -> summary("sleep", q(v.minutes, "min"))
                is ImportedValue.RestingHeartRate -> summary("resting_heart_rate", null, q(v.average, "/min"), q(v.minimum, "/min"), q(v.maximum, "/min"))
                is ImportedValue.Weight -> Body.Measurement(Measurement(Term("Weight", "en", listOf(Code("loinc", "29463-7", "Body weight"))), q(v.kilograms, "kg"), FuzzyDate("${d.day}T${v.time}", null, Precision.MINUTE, d.timeZone), DeviceInfo(d.source, "", null), null))
            }
            val id = "${d.value::class.simpleName}-${d.day}"
            when (fact(id)?.body) {
                null -> { put(id, body, source = Source(SourceKind.DEVICE, null, null)); added++ }
                body -> unchanged++
                else -> { put(id, body, source = Source(SourceKind.DEVICE, null, null)); replaced++ }
            }
        }
        if (added + replaced > 0u) changed()
        return ImportOutcome(added, replaced, unchanged, 0u)
    }
    override suspend fun conflicts() = clashes.toList()
    override suspend fun resolveConflict(record: String, mineVersionId: String, theirsVersionId: String, keepMine: Boolean) {
        slow()
        val clash = clashes.firstOrNull { it.record == record && it.mine.envelope.versionId == mineVersionId && it.theirs.envelope.versionId == theirsVersionId } ?: throw AppException.Conflict()
        clashes -= clash
        val kept = if (keepMine) clash.mine else clash.theirs
        put(record, kept.body, kept.envelope.collection, kept.envelope.source, kept.envelope.documents, kept.envelope.note)
        changed()
    }

    override suspend fun course(id: String, today: String): CourseView? {
        val course = fact(id) ?: return null
        val history = facts().filter { (it.body as? Body.Regimen)?.value?.course == id }.sortedBy { (it.body as Body.Regimen).value.effectiveFrom.start.orEmpty() }
        val current = history.lastOrNull { (it.body as Body.Regimen).value.effectiveFrom.start.orEmpty().take(10) <= today }
        val regimen = (current?.body as? Body.Regimen)?.value
        val status = when {
            history.isEmpty() -> CourseStatus.UNKNOWN
            regimen == null -> CourseStatus.PLANNED
            regimen.effectiveFrom.precision != Precision.DAY && regimen.effectiveFrom.precision != Precision.MINUTE -> CourseStatus.UNKNOWN
            regimen.change == RegimenChange.PAUSE -> CourseStatus.PAUSED
            regimen.change == RegimenChange.STOP -> CourseStatus.STOPPED
            else -> CourseStatus.ACTIVE
        }
        val product = history.mapNotNull { (it.body as Body.Regimen).value.product }.lastOrNull()?.let(::fact)
        return CourseView(course, status, current.takeIf { status != CourseStatus.PLANNED && status != CourseStatus.STOPPED }, history, product)
    }
    override suspend fun courses(today: String) = facts().filter { it.body is Body.Course }.mapNotNull { course(it.id, today) }

    override suspend fun dosesForDay(day: String, timeZone: String, now: Long): List<PlannedDose> {
        val date = LocalDate.parse(day)
        val zone = ZoneId.of(timeZone)
        val intakes = facts().filter { it.body is Body.Intake }
        return courses(day).filter { it.status == CourseStatus.ACTIVE }.flatMap { view ->
            val record = view.current ?: return@flatMap emptyList()
            val regimen = (record.body as Body.Regimen).value
            val last = when (val end = regimen.schedule?.end) {
                is ScheduleEnd.On -> LocalDate.parse(end.date)
                is ScheduleEnd.AfterDays -> regimen.effectiveFrom.dayOrNull()?.plusDays(end.days.toLong() - 1)
                else -> null
            }
            if (last != null && date > last) return@flatMap emptyList()
            val kind = regimen.schedule?.kind
            val times: List<Pair<LocalTime, Boolean>> = when (kind) {
                is ScheduleKind.Daily -> kind.times.map { LocalTime.parse(it) to false } + kind.meals.map { MEALS.getValue(it) to true }
                is ScheduleKind.Weekly -> if (kind.days.any { it.ordinal + 1 == date.dayOfWeek.value }) kind.times.map { LocalTime.parse(it) to false } else emptyList()
                else -> emptyList()
            }
            times.map { (time, about) ->
                val at = date.atTime(time).atZone(zone).toInstant().toEpochMilli()
                val intake = intakes.firstOrNull { (it.body as Body.Intake).value.run { this.regimen == record.id && plannedFor == at } }
                val state = when ((intake?.body as? Body.Intake)?.value?.status) {
                    IntakeStatus.TAKEN -> DoseState.TAKEN
                    IntakeStatus.PARTLY_TAKEN -> DoseState.PARTLY_TAKEN
                    IntakeStatus.SKIPPED -> DoseState.SKIPPED
                    null -> if (at > now) DoseState.UPCOMING else DoseState.NOT_LOGGED
                }
                val name = (view.course.body as Body.Course).value.ingredients.joinToString(" + ") { it.text }
                PlannedDose(view.course.id, record.id, regimen.product, name, at, about, regimen.dose, state, intake?.id)
            }
        }.sortedBy { it.plannedFor }
    }

    override suspend fun symptomStats(symptom: String, from: String, to: String): SymptomStats {
        val range = LocalDate.parse(from)..LocalDate.parse(to)
        val entries = facts().mapNotNull { (it.body as? Body.SymptomEntry)?.value }.filter { it.symptom == symptom && it.severity != null && it.happenedAt.dayOrNull()?.let(range::contains) == true }.sortedBy { it.happenedAt.start }
        val values = entries.map { it.severity!!.toInt() }
        return SymptomStats(
            entries.lastOrNull()?.severity, if (values.isEmpty()) null else values.average(), values.maxOrNull()?.toUByte(),
            entries.map { it.happenedAt.dayOrNull() }.distinct().size.toUInt(), (ChronoUnit.DAYS.between(range.start, range.endInclusive) + 1).toUInt(),
        )
    }
    override suspend fun sectionKnown(section: RecordKind): Known {
        if (list(section).isNotEmpty()) return Known.PRESENT
        return facts().mapNotNull { (it.body as? Body.SectionStatus)?.value }.lastOrNull { it.section == section }?.known ?: Known.NOT_ASKED
    }
    override suspend fun clinicianSummary(today: String) = slow().let { SUMMARY }
    override suspend fun exportIpsFor(now: Long, patient: IpsPatient) = slow().let { "{\"resourceType\":\"Bundle\",\"type\":\"document\"}" }

    override suspend fun documentFile(document: String, index: Int): ByteArray {
        slow()
        return files[document]?.getOrNull(index)?.data ?: throw AppException.Offline()
    }
    override suspend fun attachDocument(title: String, kind: String, collection: Collection, files: List<ScanFile>): String {
        slow()
        val id = newId()
        val refs = files.map { FileRef(newId(), "0".repeat(64), it.mediaType, it.data.size.toULong()) }
        put(id, Body.Document(Document(kind, title, null, null, null, refs, files.size.toUInt(), null, null)), collection, Source(SourceKind.DOCUMENT, null, null))
        this.files[id] = files
        changed()
        return id
    }
    override suspend fun scan(files: List<ScanFile>, collection: Collection): ScanOutcome {
        slow()
        val document = attachDocument("Scanned prescription", "Prescription", collection, files)
        val ids = proposePrescription(document)
        changed()
        return ScanOutcome(document, ids, listOf("The number of tablets in the pack"))
    }
    // The chat, with written answers. It asks before it uses the sensitive records.

    private class Talk(var info: ChatInfo, val messages: MutableList<ChatMessage> = mutableListOf(), val allowed: MutableSet<String> = mutableSetOf(), var stopped: Boolean = false)
    private val talks = linkedMapOf<String, Talk>()
    private val questions = mutableMapOf<String, ApprovalRequest>()
    /** Thrown by the next answers, as the network or the service would. */
    var chatFailure: AppException? = null
    var lastAllowed: List<String>? = null
    var closed = mutableListOf<String>()

    override suspend fun chats() = talks.values.map { it.info }.sortedByDescending { it.usedAt }
    override suspend fun startChat(): String = newId().also { id -> now().toEpochMilli().let { talks[id] = Talk(ChatInfo(id, null, it, it)) }; changed() }
    override suspend fun renameChat(chat: String, name: String) { talks.getValue(chat).run { info = info.copy(name = name.trim().ifEmpty { null }) }; changed() }
    override suspend fun deleteChat(chat: String) { talks -= chat; questions -= chat; changed() }
    override suspend fun deleteAllChats() { talks.clear(); questions.clear(); changed() }
    override suspend fun chatMessages(chat: String) = talks[chat]?.messages.orEmpty().toList()
    override suspend fun pendingApproval(chat: String) = questions[chat]
    override fun stopMessage(chat: String) { talks[chat]?.stopped = true }
    override fun closeChat(chat: String) { closed += chat; questions -= chat; talks[chat]?.run { stopped = true; allowed.clear() } }
    override fun emergencyNote(message: String) = "If this may be an emergency, call your local emergency number now.".takeIf { "chest pain" in message.lowercase() }

    override suspend fun sendMessage(chat: String, text: String, progress: (ChatProgress) -> Unit): ChatTurn {
        val at = now().toEpochMilli()
        talks.getValue(chat).run {
            messages += ChatMessage(newId(), true, text, emptyList(), true, false, false, at)
            info = info.copy(usedAt = at)
        }
        return answer(chat, null, progress)
    }
    override suspend fun retryMessage(chat: String, progress: (ChatProgress) -> Unit) = answer(chat, null, progress)
    override suspend fun answerApproval(request: String, allowed: List<String>, scope: ApprovalScope): ChatTurn {
        val chat = questions.entries.firstOrNull { it.value.id == request }?.key ?: throw AppException.Conflict()
        lastAllowed = allowed
        questions -= chat
        if (scope == ApprovalScope.THIS_CHAT) talks.getValue(chat).allowed += allowed
        return answer(chat, allowed) {}
    }

    private suspend fun answer(chat: String, allowed: List<String>?, progress: (ChatProgress) -> Unit): ChatTurn {
        val talk = talks.getValue(chat)
        val asked = talk.messages.last { it.fromUser }.text.lowercase()
        talk.stopped = false
        val private = facts().filter { it.envelope.collection == Collection.SENSITIVE }.takeIf { listOf("mood", "sensitive", "private").any(asked::contains) }.orEmpty()
        progress(ChatProgress.Thinking); slow()
        progress(ChatProgress.Searching(if (private.isEmpty()) listOf(RecordKind.REGIMEN, RecordKind.SYMPTOM) else listOf(RecordKind.CONDITION))); slow()
        chatFailure?.let { throw it }
        val open = private.filter { it.envelope.versionId !in talk.allowed && allowed == null }
        if (open.isNotEmpty()) {
            val items = open.map { ApprovalItem(it.id, it.envelope.versionId, (it.body as? Body.Condition)?.value?.name?.text.orEmpty(), it.body.kind(), (it.body as? Body.Condition)?.value?.began?.start, false) }
            return ChatTurn.NeedsApproval(ApprovalRequest(newId(), items).also { questions[chat] = it })
        }
        progress(ChatProgress.CheckingAnswer); slow()
        if (talk.stopped) return ChatTurn.Stopped
        val shared = private.filter { it.envelope.versionId in talk.allowed || it.envelope.versionId in allowed.orEmpty() }
        val change = facts().firstOrNull { (it.body as? Body.Regimen)?.value?.change == RegimenChange.DECREASE }
        val symptom = facts().firstOrNull { it.body is Body.Symptom }
        fun said(text: String, cites: List<String> = emptyList(), complete: Boolean = true, withheld: Boolean = false, sensitive: Boolean = false) =
            ChatMessage(newId(), false, text, cites, complete, withheld, sensitive, now().toEpochMilli())
        val message = when {
            shared.isNotEmpty() -> said("You recorded **low mood** from spring 2021. It was over in 2022.", shared.map { it.id }, sensitive = true)
            private.isNotEmpty() -> said("The records I can see do not mention this.", withheld = true)
            "weather" in asked -> said("Your records do not say.")
            "allerg" in asked -> facts().filter { it.body is Body.Allergy }.let { all -> said("Your records list these allergies and bad reactions:\n- **Samplicillin**: hives\n- **Latex**: itchy skin, suspected", all.map { it.id }, complete = false) }
            else -> said("Your **Examplol** dose went from 20 mg to 10 mg because of dizziness, which began a few days after you started. Dr Example decided this at a phone visit.", listOfNotNull(change?.id, symptom?.id))
        }
        talk.messages += message
        return ChatTurn.Answer(message)
    }

    override suspend fun visitSummary(appointment: String?, includeSensitive: Boolean) =
        slow().let { Answer("# Since the last visit\n- Examplol was lowered to 10 mg.\n- Dizziness was logged on most days and has eased.\n\n# Questions you wrote down\n- Do I still need this medicine?", facts().filter { it.body is Body.Symptom || it.body is Body.Course }.take(3).map { it.id }, true, true) }

    companion object {
        const val CONFIRM = "confirm"
        fun newId() = UUID.randomUUID().toString()
        const val FINGERPRINT = "maple orbit cactus velvet river tango"
        private val MEALS = mapOf(Meal.BREAKFAST to LocalTime.of(8, 0), Meal.LUNCH to LocalTime.of(12, 0), Meal.DINNER to LocalTime.of(18, 0), Meal.BEDTIME to LocalTime.of(22, 0))
        private const val SUMMARY = "# Health summary\n\n## Allergies and bad reactions\n- **Samplicillin**: allergy, hives, moderate\n- **Latex**: intolerance, itchy skin, mild, suspected\n\n## Medicines now\n- **Examplol** 10 mg, every day at 08:00, for high blood pressure\n- **Demozine**, dose unknown, with dinner\n\n## Conditions\n- High blood pressure, active\n\n## Symptoms in the last 30 days\n- **Dizziness**: noted on 17 days, strongest 7 of 10, last 0 of 10\n- **Headache**: noted on 9 days, strongest 6 of 10, last 4 of 10\n\n## Vaccinations\n- Unknown: never asked\n\n## Procedures\n- None known"
    }
}
