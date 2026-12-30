package app.anamnesis.widgets

import app.anamnesis.data.HealthRepository
import app.anamnesis.data.id
import app.anamnesis.data.latestDay
import app.anamnesis.data.names
import app.anamnesis.text.Format
import java.time.Instant
import java.time.LocalDateTime
import java.time.ZoneId
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import uniffi.anamnesis_core.*
import uniffi.anamnesis_core.Collection

/** What the widget shows, and nothing more. Null names were hidden when it was made, so the file does not hold them either. */
data class Snapshot(/** The times are written for this one. */ val zone: String, val appointments: List<AppointmentLine>)

/** Shown until [until], when it is over. */
data class AppointmentLine(val id: String, val time: String, val title: String?, val place: String?, val until: Long)

/** `names` false leaves out everything but the time. Sensitive records never show their names. */
suspend fun makeSnapshot(repo: HealthRepository, now: Instant, zone: ZoneId, names: Boolean, format: Format): Snapshot {
    val planned = repo.list(RecordKind.APPOINTMENT).filter {
        val a = (it.body as Body.Appointment).value
        a.status == AppointmentStatus.BOOKED && a.plannedFor?.start != null
    }
    val linked = repo.names(planned.map { it.body })
    return Snapshot(zone.id, planned.mapNotNull { record ->
        val a = (record.body as Body.Appointment).value
        val until = ends(a.plannedFor!!, zone)?.takeIf { it > now.toEpochMilli() } ?: return@mapNotNull null
        val show = names && record.envelope.collection == Collection.GENERAL
        AppointmentLine(record.id, format.date(a.plannedFor), if (show) format.title(record, linked) else null, if (show) place(a, linked) else null, until) to a.plannedFor!!.start!!
    }.sortedBy { it.second }.take(3).map { it.first })
}

fun Snapshot.next(now: Instant, here: ZoneId): AppointmentLine? = if (here.id == zone) appointments.firstOrNull { it.until > now.toEpochMilli() } else null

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

fun Snapshot.encode(): String {
    val lines = JSONArray()
    appointments.forEach { lines.put(JSONObject().put("id", it.id).put("time", it.time).put("title", it.title).put("place", it.place).put("until", it.until)) }
    return JSONObject().put("zone", zone).put("appointments", lines).toString()
}

fun decodeSnapshot(text: String): Snapshot? = try {
    fun JSONObject.text(name: String) = if (isNull(name)) null else getString(name)
    val o = JSONObject(text)
    val lines = o.getJSONArray("appointments")
    Snapshot(o.getString("zone"), List(lines.length()) { i -> lines.getJSONObject(i).run { AppointmentLine(getString("id"), getString("time"), text("title"), text("place"), getLong("until")) } })
} catch (_: JSONException) {
    null
}
