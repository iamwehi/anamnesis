package app.anamnesis.data

import uniffi.anamnesis_core.*
import uniffi.anamnesis_core.Collection
import uniffi.anamnesis_ffi.Draft

val Record.id: String get() = envelope.id

fun Body.kind(): RecordKind = when (this) {
    is Body.Product -> RecordKind.PRODUCT
    is Body.Course -> RecordKind.COURSE
    is Body.Regimen -> RecordKind.REGIMEN
    is Body.Intake -> RecordKind.INTAKE
    is Body.Provider -> RecordKind.PROVIDER
    is Body.Appointment -> RecordKind.APPOINTMENT
    is Body.Visit -> RecordKind.VISIT
    is Body.Recommendation -> RecordKind.RECOMMENDATION
    is Body.Allergy -> RecordKind.ALLERGY
    is Body.Condition -> RecordKind.CONDITION
    is Body.Symptom -> RecordKind.SYMPTOM
    is Body.SymptomEntry -> RecordKind.SYMPTOM_ENTRY
    is Body.LabResult -> RecordKind.LAB_RESULT
    is Body.Measurement -> RecordKind.MEASUREMENT
    is Body.Vaccination -> RecordKind.VACCINATION
    is Body.Procedure -> RecordKind.PROCEDURE
    is Body.Imaging -> RecordKind.IMAGING
    is Body.Implant -> RecordKind.IMPLANT
    is Body.FamilyHistory -> RecordKind.FAMILY_HISTORY
    is Body.Habit -> RecordKind.HABIT
    is Body.SectionStatus -> RecordKind.SECTION_STATUS
    is Body.Document -> RecordKind.DOCUMENT
    is Body.Stream -> RecordKind.STREAM
    is Body.DailySummary -> RecordKind.DAILY_SUMMARY
    is Body.Session -> RecordKind.SESSION
    is Body.DeviceAlert -> RecordKind.DEVICE_ALERT
}

/** When it happened, for sorting newest first. */
fun Body.happened(): FuzzyDate? = when (this) {
    is Body.Regimen -> value.effectiveFrom
    is Body.Intake -> value.happenedAt
    is Body.Appointment -> value.plannedFor
    is Body.Visit -> value.happenedAt
    is Body.Recommendation -> value.due
    is Body.Allergy -> value.firstSeen
    is Body.Condition -> value.began
    is Body.Symptom -> value.began
    is Body.SymptomEntry -> value.happenedAt
    is Body.LabResult -> value.takenAt ?: value.reportedAt
    is Body.Measurement -> value.happenedAt
    is Body.Vaccination -> value.givenAt
    is Body.Procedure -> value.happenedAt
    is Body.Imaging -> value.happenedAt
    is Body.Implant -> value.placedAt
    is Body.Habit -> value.from
    is Body.Document -> value.issuedAt
    is Body.DeviceAlert -> value.happenedAt
    else -> null
}

val newestFirst: kotlin.Comparator<Record> =
    compareByDescending<Record> { it.body.happened()?.start.orEmpty() }.thenByDescending { it.envelope.recordedAt }

/** Other records this one mentions. */
fun Body.links(): List<String> = when (this) {
    is Body.Course -> value.reasons + listOfNotNull(value.startedBy)
    is Body.Regimen -> value.becauseOf + listOfNotNull(value.course, value.product, value.decidedIn, (value.decidedBy as? Decider.Provider)?.id)
    is Body.Intake -> listOfNotNull(value.product, value.course, value.regimen, (value.reason as? IntakeReason.Symptom)?.id)
    is Body.Provider -> listOfNotNull(value.partOf)
    is Body.Appointment -> value.reasons + listOfNotNull(value.provider, value.visit, value.replaces)
    is Body.Visit -> value.reasons + value.diagnoses + listOfNotNull(value.provider)
    is Body.Recommendation -> value.reasons + value.actedOnBy + value.conflictsWith + listOfNotNull(value.givenBy, value.givenIn)
    is Body.Condition -> listOfNotNull(value.diagnosedIn)
    is Body.Symptom -> value.suspectedCauses
    is Body.SymptomEntry -> value.related + value.symptom
    is Body.LabResult -> listOfNotNull(value.lab, value.visit)
    is Body.Vaccination -> listOfNotNull(value.givenBy)
    is Body.Procedure -> listOfNotNull(value.provider)
    is Body.Document -> listOfNotNull(value.issuer)
    else -> emptyList()
}

/**
 * Finds the records mentioned by [bodies], and those needed to name them. Links to a waiting suggestion are
 * looked up among the suggestions, because the core returns only facts.
 */
suspend fun HealthRepository.names(bodies: Iterable<Body>): Map<String, Record> {
    val found = mutableMapOf<String, Record>()
    var proposed: Map<String, Record>? = null
    var wanted = bodies.flatMap(Body::links).distinct()
    repeat(2) {
        for (id in wanted) {
            if (id in found) continue
            val record = get(id)
                ?: (proposed ?: proposals().associate { it.proposed.id to it.proposed }.also { proposed = it })[id]
            if (record != null) found[id] = record
        }
        wanted = wanted.mapNotNull(found::get).flatMap { it.body.links() }.distinct()
    }
    return found
}

/** Something the person typed in themselves. */
fun ownDraft(body: Body, collection: Collection = Collection.GENERAL, note: String? = null, documents: List<String> = emptyList()) =
    Draft(collection, Source(SourceKind.MYSELF, null, null), documents, note?.trim()?.ifEmpty { null }, body)

/** The next version of a record. Keeps where it came from and its documents. */
fun Record.edited(body: Body, note: String? = envelope.note) =
    Draft(envelope.collection, envelope.source, envelope.documents, note?.trim()?.ifEmpty { null }, body)

suspend fun HealthRepository.save(record: Record, body: Body, note: String? = record.envelope.note) =
    update(record.id, record.envelope.versionId, record.edited(body, note))

/** Keeps codes and language when the words did not change. */
fun term(text: String?, old: Term? = null): Term? {
    val words = text?.trim().orEmpty()
    return when {
        words.isEmpty() -> null
        words == old?.text -> old
        else -> Term(words, null, emptyList())
    }
}

/**
 * The agent that wrote this record's note, or null when a person or the app's own scan did. A note stays the
 * agent's after its suggestion was accepted, so this looks for the version in which the note first appeared.
 */
suspend fun HealthRepository.noteAgent(record: Record): String? {
    val note = record.envelope.note?.takeIf { it.isNotBlank() } ?: return null
    val earlier = history(record.id).filter { it.envelope.version < record.envelope.version }.sortedByDescending { it.envelope.version }
    val first = earlier.takeWhile { it.envelope.note == note }.lastOrNull() ?: record
    return agentName(first.envelope.recordedBy)
}
