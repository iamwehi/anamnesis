package app.anamnesis

import uniffi.anamnesis_ffi.ReviewItem
import uniffi.anamnesis_ffi.Reconnect
import uniffi.anamnesis_ffi.PendingReplacement
import uniffi.anamnesis_ffi.PendingMove
import uniffi.anamnesis_ffi.MoveResult
import uniffi.anamnesis_ffi.PasskeyInfo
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
    val devices = mutableListOf<Principal>()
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
    override suspend fun finishSignUp(ceremony: String, credentialJson: String): NewAccount {
        slow()
        session = SessionState.READY
        changed()
        return NewAccount(WORDS, FINGERPRINT)
    }
    override suspend fun beginSignIn() = slow().let { PasskeyRequest("demo", "{}") }
    var signInResult = SessionState.SIGNED_IN_LOCKED
    override suspend fun finishSignIn(ceremony: String, credentialJson: String): SessionState { slow(); session = signInResult; changed(); return session }
    override suspend fun unlockWithRecovery(words: String) {
        slow()
        if (words != WORDS) throw AppException.Refused("those are not the recovery words")
        session = SessionState.READY
        changed()
    }
    override suspend fun fingerprint(): String? = FINGERPRINT.takeIf { session != SessionState.NO_ACCOUNT && session != SessionState.SIGNED_IN_LOCKED }
    override suspend fun signOutAndErase() { joining = false; session = SessionState.NO_ACCOUNT; changed() }
    var eraseAt: Long? = null
    override suspend fun deleteAccount(): Long {
        slow()
        session = SessionState.CLOSING
        return now().plusSeconds(7 * 86_400L).toEpochMilli().also { eraseAt = it; changed() }
    }
    override suspend fun closingDate() = eraseAt.takeIf { session == SessionState.CLOSING }
    private fun needWords(words: String) { if (words != WORDS) throw AppException.Refused("those are not the recovery words") }
    override suspend fun cancelDeletion(words: String) { slow(); needWords(words); session = SessionState.READY; changed() }
    override suspend fun deleteAccountNow(words: String) { slow(); needWords(words); versions.clear(); waiting.clear(); clashes.clear(); session = SessionState.NO_ACCOUNT; changed() }

    var replacing: PendingReplacement? = null
    /** Lets a test step in before the keys are replaced. */
    var beforeReplace: () -> Unit = {}
    var reconnect: Reconnect? = null
    override suspend fun beginKeyReplacement(oldWords: String): String {
        slow(); needWords(oldWords)
        session = SessionState.FROZEN; replacing = PendingReplacement(NEW_WORDS, false); changed()
        return NEW_WORDS
    }
    override suspend fun pendingKeyReplacement() = replacing
    override suspend fun finishKeyReplacement(): Reconnect {
        beforeReplace()
        replacing = replacing?.copy(sent = true)
        slow()
        val (agents, others) = devices.filter { !it.isThisDevice && !it.ended }.partition { it.isAgent }
        devices.removeAll { !it.isThisDevice }; keys.clear()
        removed += others
        session = SessionState.READY; replacing = null
        return Reconnect(others, agents).also { reconnect = it; changed() }
    }
    override suspend fun cancelKeyReplacement() { slow(); if (replacing?.sent == true) throw AppException.Refused("it was already sent"); replacing = null; session = SessionState.READY; changed() }
    override suspend fun toReconnect() = reconnect
    override suspend fun reconnectDone() { slow(); reconnect = null; changed() }
    val removed = mutableListOf<Principal>()
    val changes = mutableMapOf<String, List<ReviewItem>>()
    override suspend fun removedDevices() = removed.toList()
    override suspend fun changesBy(principal: String, since: Long) = changes[principal].orEmpty().filter { (it.at ?: Long.MAX_VALUE) >= since }
    override suspend fun restoreVersion(record: String, versionId: String, baseVersionId: String): Record {
        slow()
        val all = versions.getValue(record)
        if (all.last().envelope.versionId != baseVersionId) throw AppException.Conflict()
        val old = all.first { it.envelope.versionId == versionId }
        return put(record, old.body, old.envelope.collection, old.envelope.source, old.envelope.documents, old.envelope.note).also { changed() }
    }

    var moving: PendingMove? = null
    var oldAccount = false
    var missingFiles = emptyList<String>()
    override suspend fun beginMove() = slow().let { PasskeyRequest("demo", "{}") }
    override suspend fun finishMoveSignUp(ceremony: String, credentialJson: String) = slow().let { moving = PendingMove(NEW_WORDS); NewAccount(NEW_WORDS, FINGERPRINT) }
    override suspend fun pendingMove() = moving
    override suspend fun runMove(progress: (Int, Int) -> Unit): MoveResult {
        moving = PendingMove(null)
        for (i in 1..4) { slow(); progress(i * 10, 40) }
        val (agents, others) = devices.filter { !it.isThisDevice && !it.ended }.partition { it.isAgent }
        moving = null; oldAccount = true
        return MoveResult(Reconnect(others, agents).also { reconnect = it }, missingFiles).also { changed() }
    }
    override suspend fun abandonMove() { slow(); moving = null; changed() }
    override suspend fun hasOldAccount() = oldAccount
    override suspend fun deleteOldAccount(): Long { slow(); oldAccount = false; changed(); return now().plusSeconds(7 * 86_400L).toEpochMilli() }
    override suspend fun forgetOldAccount() { slow(); oldAccount = false; changed() }

    var wordsDue = false
    override suspend fun wordsCheckDue(now: Long) = wordsDue
    override suspend fun checkWords(words: String): Boolean { slow(); return (words == WORDS).also { if (it) { wordsDue = false; changed() } } }
    override suspend fun snoozeWordsCheck(now: Long) { wordsDue = false; changed() }

    var passkeyUnlocks = true
    val keys = mutableListOf(PasskeyInfo("key-1", "My phone", now().minusSeconds(30 * 86_400L).toEpochMilli(), now().toEpochMilli(), true))
    override suspend fun passkeys() = slow().let { keys.toList() }
    override suspend fun removePasskey(id: String) { slow(); keys.removeAll { it.id == id } }
    override suspend fun beginAddPasskey() = slow().let { PasskeyRequest("demo", "{}") }
    override suspend fun finishAddPasskey(ceremony: String, credentialJson: String) = slow().let { keys += PasskeyInfo(newId(), "New passkey", now().toEpochMilli(), null, passkeyUnlocks); passkeyUnlocks }
    override suspend fun eraseUnreadableData() { failure = null; session = SessionState.NO_ACCOUNT; changed() }

    var joining = false
    override suspend fun joinToConfirm() = FINGERPRINT.takeIf { joining }
    override suspend fun beginJoin() = slow().let { "7Q4K-2MXD-9TRA-HW3P" }
    /** Set for a request that was waiting when the app was closed. */
    var pending: String? = null
    /** Set to keep the other device from answering. */
    var answer = kotlinx.coroutines.CompletableDeferred(true)
    override suspend fun pendingJoin(): String? { failure?.let { throw it }; return pending }
    override suspend fun cancelJoin() { pending = null; if (joining && session == SessionState.SIGNED_IN_LOCKED) session = SessionState.NO_ACCOUNT; joining = false; answer.complete(false); changed() }
    override suspend fun waitForJoin() {
        if (!answer.await()) throw AppException.Refused("cancelled")
        pending = null
        slow()
        delay(if (pause > 0) 6_000 else 0)
        if (session == SessionState.NO_ACCOUNT) session = SessionState.SIGNED_IN_LOCKED
        joining = true
        changed()
    }
    override suspend fun confirmJoin() { slow(); joining = false; session = SessionState.READY; changed() }
    override suspend fun previewPairing(code: String): PairingPreview {
        slow()
        return if (code.startsWith("D", ignoreCase = true)) PairingPreview("pair-2", false, "Kitchen tablet", "D7Q4-2MXD") else PairingPreview("pair-1", true, "Desk assistant", "7Q4K-2MXD")
    }
    override suspend fun approvePairing(pairing: String, grants: List<AgentGrant>, expiresAt: Long?) {
        slow()
        approved = Triple(pairing, grants, expiresAt)
        devices += Principal(newId(), if (pairing == "pair-1") "Desk assistant" else "Kitchen tablet", pairing == "pair-1", false, grants, now().toEpochMilli(), expiresAt, false)
        changed()
    }
    override suspend fun declinePairing(pairing: String) = slow()
    override suspend fun principals() = devices.toList()
    override suspend fun agentName(principal: String) = devices.firstOrNull { it.id == principal && it.isAgent }?.name
    override suspend fun revoke(principal: String) { slow(); devices.replaceAll { if (it.id == principal && it.isAgent) it.copy(ended = true) else it }; devices.removeAll { it.id == principal && !it.isAgent }; changed() }

    override suspend fun sync(): SyncStatus { slow(); status = SyncStatus(now().toEpochMilli(), 0u, clashes.size.toUInt(), null); return status }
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
    override suspend fun deleteForever(id: String) { slow(); versions.remove(id); changed() }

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

    override suspend fun checkInsForDay(day: String, timeZone: String, now: Long): List<CheckIn> {
        val date = LocalDate.parse(day)
        val entries = facts().mapNotNull { (it.body as? Body.SymptomEntry)?.value }.filter { it.happenedAt.dayOrNull() == date }
        return facts().flatMap { record ->
            val symptom = (record.body as? Body.Symptom)?.value?.takeIf { it.ended == null } ?: return@flatMap emptyList()
            val times = (symptom.checkIn?.kind as? ScheduleKind.Daily)?.times.orEmpty()
            times.map { CheckIn(record.id, symptom.name.text, date.atTime(LocalTime.parse(it)).atZone(ZoneId.of(timeZone)).toInstant().toEpochMilli(), false, entries.any { e -> e.symptom == record.id }) }
        }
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
    override suspend fun ask(question: String, includeSensitive: Boolean): Answer {
        slow()
        if (question.contains("weather", ignoreCase = true)) return Answer("Your records do not say.", emptyList(), true, false)
        val change = facts().firstOrNull { (it.body as? Body.Regimen)?.value?.change == RegimenChange.DECREASE }
        val symptom = facts().firstOrNull { it.body is Body.Symptom }
        return Answer("Your **Examplol** dose went from 20 mg to 10 mg because of dizziness, which began a few days after you started. Dr Example decided this at a phone visit.", listOfNotNull(change?.id, symptom?.id), true, true)
    }
    override suspend fun visitSummary(appointment: String?, includeSensitive: Boolean) =
        slow().let { Answer("# Since the last visit\n- Examplol was lowered to 10 mg.\n- Dizziness was logged on most days and has eased.\n\n# Questions you wrote down\n- Do I still need this medicine?", facts().filter { it.body is Body.Symptom || it.body is Body.Course }.take(3).map { it.id }, true, true) }

    companion object {
        fun newId() = UUID.randomUUID().toString()
        const val WORDS = "amber basket candle dolphin eagle feather garden harbor island jacket kettle lantern"
        const val NEW_WORDS = "meadow needle orchard pepper quartz ribbon saddle timber umbrella velvet walnut zipper"
        const val FINGERPRINT = "maple orbit cactus velvet river tango"
        private val MEALS = mapOf(Meal.BREAKFAST to LocalTime.of(8, 0), Meal.LUNCH to LocalTime.of(12, 0), Meal.DINNER to LocalTime.of(18, 0), Meal.BEDTIME to LocalTime.of(22, 0))
        private const val SUMMARY = "# Health summary\n\n## Allergies and bad reactions\n- **Samplicillin**: allergy, hives, moderate\n- **Latex**: intolerance, itchy skin, mild, suspected\n\n## Medicines now\n- **Examplol** 10 mg, every day at 08:00, for high blood pressure\n- **Demozine**, dose unknown, with dinner\n\n## Conditions\n- High blood pressure, active\n\n## Vaccinations\n- Unknown: never asked\n\n## Procedures\n- None known"
    }
}
