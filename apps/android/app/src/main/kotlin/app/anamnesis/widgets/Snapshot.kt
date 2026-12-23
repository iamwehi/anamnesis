package app.anamnesis.widgets

import app.anamnesis.data.HealthRepository
import app.anamnesis.data.id
import app.anamnesis.data.latestDay
import app.anamnesis.data.names
import app.anamnesis.quick.DoseKey
import app.anamnesis.quick.key
import app.anamnesis.text.Format
import java.time.Instant
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.LocalTime
import java.time.ZoneId
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import uniffi.anamnesis_core.*
import uniffi.anamnesis_core.Collection

/** What the widgets show, and nothing more. Null names were hidden when it was made, so the file does not hold them either. */
data class Snapshot(
    val zone: String, val madeAt: Long,
    /** Planned doses by local day: today and tomorrow, so the widgets are right after midnight too. */
    val days: Map<String, List<DoseLine>>,
    val symptoms: List<SymptomLine>, val appointments: List<AppointmentLine>,
)

data class DoseLine(val key: DoseKey, val name: String?, val amount: String?, val state: DoseState) {
    val at: Long get() = key.plannedFor
    val logged: Boolean get() = state != DoseState.UPCOMING && state != DoseState.NOT_LOGGED
}

data class SymptomLine(val id: String, val name: String?, val lastSeverity: Int?, val lastAt: String?)

/** Shown until [until], when it is over. */
data class AppointmentLine(val id: String, val time: String, val title: String?, val place: String?, val prepare: List<String>, val until: Long)

/** `names` false leaves out everything but times and counts. Sensitive records never show their names. */
suspend fun makeSnapshot(repo: HealthRepository, now: Instant, zone: ZoneId, names: Boolean, format: Format): Snapshot {
    val today = now.atZone(zone).toLocalDate()
    val sensitive = mutableMapOf<String, Boolean>()
    suspend fun hidden(course: String) = !names || sensitive.getOrPut(course) { repo.get(course)?.envelope?.collection != Collection.GENERAL }
    val days = (0L..1L).associate { offset ->
        val day = today.plusDays(offset)
        day.toString() to repo.dosesForDay(day.toString(), zone.id, now.toEpochMilli()).sortedBy { it.plannedFor }.map {
            val hide = hidden(it.course)
            DoseLine(it.key(), if (hide) null else it.name, if (hide) null else it.dose?.let(format::quantity), it.state)
        }
    }
    val entries = repo.list(RecordKind.SYMPTOM_ENTRY).map { (it.body as Body.SymptomEntry).value }.filter { it.severity != null }.groupBy { it.symptom }
    val symptoms = repo.list(RecordKind.SYMPTOM).filter { (it.body as Body.Symptom).value.ended == null }.map { record ->
        val last = entries[record.id]?.maxByOrNull { it.happenedAt.start.orEmpty() }
        val show = names && record.envelope.collection == Collection.GENERAL
        SymptomLine(record.id, if (show) format.title(record) else null, last?.severity?.toInt(), last?.let { format.date(it.happenedAt) })
    }.sortedWith(compareByDescending<SymptomLine> { entries[it.id]?.size ?: 0 }.thenBy { it.name.orEmpty() })
    val planned = repo.list(RecordKind.APPOINTMENT).filter {
        val a = (it.body as Body.Appointment).value
        a.status == AppointmentStatus.BOOKED && a.plannedFor?.start != null
    }
    val linked = repo.names(planned.map { it.body })
    val appointments = planned.mapNotNull { record ->
        val a = (record.body as Body.Appointment).value
        val until = ends(a.plannedFor!!, zone) ?: return@mapNotNull null
        if (until <= now.toEpochMilli()) return@mapNotNull null
        val show = names && record.envelope.collection == Collection.GENERAL
        AppointmentLine(record.id, format.date(a.plannedFor), if (show) format.title(record, linked) else null, if (show) place(a, linked) else null, if (show) a.preparation else emptyList(), until) to a.plannedFor!!.start!!
    }.sortedBy { it.second }.take(3).map { it.first }
    return Snapshot(zone.id, now.toEpochMilli(), days, symptoms.take(20), appointments)
}

/** When an appointment is over: two hours after its time, or at the end of the last day it could be. */
private fun ends(date: FuzzyDate, zone: ZoneId): Long? =
    if (date.precision == Precision.MINUTE) LocalDateTime.parse(date.start!!).atZone(date.timeZone?.let(ZoneId::of) ?: zone).plusHours(2).toInstant().toEpochMilli()
    else date.latestDay()?.plusDays(1)?.atStartOfDay(zone)?.toInstant()?.toEpochMilli()

/** The clinic and its address, as far as they are known. */
fun place(appointment: Appointment, names: Map<String, Record>): String? {
    val provider = (names[appointment.provider]?.body as? Body.Provider)?.value ?: return null
    val part = (names[provider.partOf]?.body as? Body.Provider)?.value
    val clinic = part ?: provider.takeIf { it.kind != ProviderKind.CLINICIAN }
    return listOfNotNull(clinic?.name, provider.contact ?: part?.contact).joinToString(", ").ifEmpty { null }
}

/** What the Today widget may say at a moment. */
sealed interface TodayView {
    /** Signed out, or nothing was ever written for the widgets. */
    data object Closed : TodayView
    /** Made for another day or time zone. Its doses are not shown. */
    data object Old : TodayView
    data class Ready(val doses: List<DoseLine>, val left: Int, val next: DoseLine?) : TodayView
}

fun Snapshot?.todayView(now: Instant, zone: ZoneId): TodayView {
    if (this == null) return TodayView.Closed
    val doses = days[now.atZone(zone).toLocalDate().toString()]
    if (doses == null || this.zone != zone.id || madeAt > now.toEpochMilli() + 60_000) return TodayView.Old
    val open = doses.filterNot { it.logged }
    return TodayView.Ready(doses, open.size, open.firstOrNull { it.at >= now.toEpochMilli() - 60 * 60_000 } ?: open.lastOrNull())
}

/** A day old: the list of symptoms or appointments may have changed on another device. */
fun Snapshot.isOld(now: Instant, zone: ZoneId) = todayView(now, zone) == TodayView.Old

fun Snapshot.encode(): String {
    fun <T> array(list: List<T>, one: (T) -> Any) = JSONArray().also { a -> list.forEach { a.put(one(it)) } }
    val doses = JSONObject()
    days.forEach { (day, lines) -> doses.put(day, array(lines) { JSONObject().put("key", it.key.encode()).put("name", it.name).put("amount", it.amount).put("state", it.state.name) }) }
    return JSONObject().put("zone", zone).put("made", madeAt).put("days", doses)
        .put("symptoms", array(symptoms) { JSONObject().put("id", it.id).put("name", it.name).put("severity", it.lastSeverity).put("at", it.lastAt) })
        .put("appointments", array(appointments) { JSONObject().put("id", it.id).put("time", it.time).put("title", it.title).put("place", it.place).put("prepare", array(it.prepare) { p -> p }).put("until", it.until) })
        .toString()
}

fun decodeSnapshot(text: String): Snapshot? = try {
    fun JSONObject.text(name: String) = if (isNull(name)) null else getString(name)
    fun <T> JSONArray.each(one: (JSONObject) -> T) = List(length()) { one(getJSONObject(it)) }
    val o = JSONObject(text)
    val days = o.getJSONObject("days")
    Snapshot(
        o.getString("zone"), o.getLong("made"),
        days.keys().asSequence().associateWith { day -> days.getJSONArray(day).each { DoseLine(DoseKey.decode(it.getString("key"))!!, it.text("name"), it.text("amount"), DoseState.valueOf(it.getString("state"))) } },
        o.getJSONArray("symptoms").each { SymptomLine(it.getString("id"), it.text("name"), if (it.isNull("severity")) null else it.getInt("severity"), it.text("at")) },
        o.getJSONArray("appointments").each { a -> AppointmentLine(a.getString("id"), a.getString("time"), a.text("title"), a.text("place"), a.getJSONArray("prepare").let { p -> List(p.length(), p::getString) }, a.getLong("until")) },
    )
} catch (_: JSONException) {
    null
} catch (_: IllegalArgumentException) {
    null
} catch (_: NullPointerException) {
    null
}

/** Invented, for the widget picker. */
fun sampleSnapshot(now: Instant, zone: ZoneId, medicine: (Int) -> String, amount: String, symptom: String, appointment: AppointmentLine): Snapshot {
    val today: LocalDate = now.atZone(zone).toLocalDate()
    fun dose(i: Int, hour: Int, state: DoseState) =
        DoseLine(DoseKey("sample$i", today.atTime(LocalTime.of(hour, 0)).atZone(zone).toInstant().toEpochMilli(), "-"), medicine(i), amount, state)
    return Snapshot(
        zone.id, now.toEpochMilli(),
        mapOf(today.toString() to listOf(dose(1, 8, DoseState.TAKEN), dose(2, 13, DoseState.UPCOMING), dose(1, 20, DoseState.UPCOMING))),
        listOf(SymptomLine("sample", symptom, null, null)), listOf(appointment),
    )
}
