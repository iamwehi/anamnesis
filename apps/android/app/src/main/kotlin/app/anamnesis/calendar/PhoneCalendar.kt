package app.anamnesis.calendar

import app.anamnesis.data.AppSettings
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.dayOrNull
import app.anamnesis.data.fuzzy
import app.anamnesis.data.id
import app.anamnesis.data.names
import app.anamnesis.data.save
import app.anamnesis.quick.Box
import app.anamnesis.widgets.place
import java.security.MessageDigest
import java.time.Instant
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.ZoneId
import java.time.ZoneOffset
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.json.JSONException
import org.json.JSONObject
import uniffi.anamnesis_core.*
import uniffi.anamnesis_core.Collection

/** One event as other apps can read it. */
data class Event(val title: String, val place: String?, val text: String?, val start: Long, val end: Long, val allDay: Boolean, val zone: String) {
    fun mark(): String = MessageDigest.getInstance("SHA-256").digest(toString().toByteArray()).take(12).joinToString("") { "%02x".format(it) }
}

/** An event for a record or a dose time. [alerts] are minutes before the start. */
data class Entry(val key: String, val event: Event, val alerts: List<Int>)

/** The words used in events. The plain ones say nothing about anyone's health. */
class CalendarWords(val appointment: String, val task: String, val dose: String, val checkIn: String, val at: (String) -> String, val prepare: String, val questions: String)

/** The phone's calendar storage, limited to this app's own calendar. */
interface EventStore {
    fun allowed(): Boolean
    /** Null when it is not there. */
    fun find(): Long?
    fun make(): Long
    fun events(calendar: Long): Map<Long, Event>
    fun add(calendar: Long, entry: Entry): Long
    fun change(calendar: Long, event: Long, entry: Entry)
    fun remove(event: Long)
    fun removeCalendar()
}

private const val DAY = 24 * 60
/** Nine in the morning, the day before an all-day event. */
private const val MORNING_BEFORE = 15 * 60

/** What belongs in the calendar. Never a diagnosis, a reason, a medicine or a note. */
suspend fun calendarEntries(repo: HealthRepository, now: Instant, zone: ZoneId, details: Boolean, doses: Boolean, words: CalendarWords): List<Entry> {
    val found = mutableListOf<Entry>()
    fun allDay(key: String, day: LocalDate, title: String, place: String? = null, text: String? = null) {
        val start = day.atStartOfDay(ZoneOffset.UTC).toInstant().toEpochMilli()
        found += Entry(key, Event(title, place, text, start, start + DAY * 60_000L, true, "UTC"), listOf(MORNING_BEFORE))
    }
    val appointments = repo.list(RecordKind.APPOINTMENT).filter { (it.body as Body.Appointment).value.status in setOf(AppointmentStatus.BOOKED, AppointmentStatus.DONE, AppointmentStatus.MISSED) }
    val linked = if (details) repo.names(appointments.map { it.body }) else emptyMap()
    for (record in appointments) {
        val a = (record.body as Body.Appointment).value
        val date = a.plannedFor ?: continue
        val show = details && record.envelope.collection == Collection.GENERAL
        val clinic = if (show) (linked[a.provider]?.body as? Body.Provider)?.value?.name else null
        val title = clinic?.let(words.at) ?: words.appointment
        val place = if (show) place(a, linked) else null
        val text = if (!show) null else listOfNotNull(
            a.preparation.takeIf { it.isNotEmpty() }?.joinToString("\n", words.prepare + "\n") { "• $it" },
            a.questions.takeIf { it.isNotEmpty() }?.joinToString("\n", words.questions + "\n") { "• ${it.question}" },
        ).joinToString("\n\n").ifEmpty { null }
        if (date.precision == Precision.MINUTE) {
            val where = date.timeZone?.let(ZoneId::of) ?: zone
            val start = LocalDateTime.parse(date.start!!).atZone(where).toInstant().toEpochMilli()
            found += Entry(record.id, Event(title, place, text, start, start + 60 * 60_000L, false, where.id), listOf(DAY, 60))
        } else date.dayOrNull()?.let { allDay(record.id, it, title, place, text) }
    }
    repo.list(RecordKind.RECOMMENDATION).forEach { record ->
        val r = (record.body as Body.Recommendation).value
        if (r.status == RecommendationStatus.OPEN || r.status == RecommendationStatus.PLANNED) r.due?.dayOrNull()?.let { allDay(record.id, it, words.task) }
    }
    if (doses) {
        val today = now.atZone(zone).toLocalDate()
        for (offset in 0L until 14L) {
            val day = today.plusDays(offset).toString()
            // The app itself reminds, so these have no alert. Several at one time become one event.
            fun add(kind: String, at: Long, title: String) { found += Entry("$kind:$at", Event(title, null, null, at, at + 15 * 60_000L, false, zone.id), emptyList()) }
            repo.dosesForDay(day, zone.id, now.toEpochMilli()).map { it.plannedFor }.distinct().forEach { add("dose", it, words.dose) }
            repo.checkInsForDay(day, zone.id, now.toEpochMilli()).map { it.plannedFor }.distinct().forEach { add("check", it, words.checkIn) }
        }
    }
    return found
}

/** Something the person did in the calendar app. The appointment changes only when they say so. */
sealed interface CalendarChange {
    val record: String

    data class Moved(override val record: String, val to: FuzzyDate) : CalendarChange
    data class Deleted(override val record: String) : CalendarChange
}

/** Keeps the app's own calendar in step with the records. One way: events never change a record by themselves. */
class PhoneCalendar(
    private val settings: AppSettings, private val box: Box, private val store: EventStore, private val words: () -> CalendarWords, private val repo: () -> HealthRepository,
    private val now: () -> Instant = Instant::now, private val zone: () -> ZoneId = ZoneId::systemDefault,
) {
    /** `written`: the event as it was after we last wrote it. `source`: what we wanted to write. `settled`: a change the person has already answered. */
    private data class Link(val event: Long, val written: String, val source: String, val settled: String? = null)

    private val one = Mutex()
    private val _changes = MutableStateFlow<List<CalendarChange>>(emptyList())
    val changes: StateFlow<List<CalendarChange>> = _changes

    fun allowed() = store.allowed()

    suspend fun refresh() = one.withLock {
        if (!store.allowed()) return@withLock
        if (!settings.calendar.value) {
            // Also after the permission was missing when it should have been removed.
            if (box.read(LINKS) != null || settings.calendarLeft) removeNow()
            return@withLock
        }
        val (known, saved) = read()
        val there = store.find()
        val calendar = if (there != null && there == known) there else {
            // Left over from an earlier install, or taken away: start with an empty one.
            if (there != null) store.removeCalendar()
            store.make()
        }
        val links = if (calendar == known) saved.toMutableMap() else mutableMapOf()
        save(calendar, links)
        settings.calendarLeft = true
        val wanted = calendarEntries(repo(), now(), zone(), settings.calendarDetails.value, settings.calendarDoses.value, words()).associateBy { it.key }
        val events = store.events(calendar)
        val changes = mutableListOf<CalendarChange>()
        for ((key, link) in links.toMap()) {
            if (key in wanted) continue
            // Cancelled, deleted, or no longer wanted here.
            store.remove(link.event)
            links -= key
        }
        for ((key, entry) in wanted) {
            val link = links[key]
            val source = entry.event.mark() + entry.alerts
            if (link == null) {
                // The past is not filled in.
                if (entry.event.end < now().toEpochMilli()) continue
                val id = store.add(calendar, entry)
                links[key] = Link(id, store.events(calendar)[id]?.mark() ?: entry.event.mark(), source)
                save(calendar, links)
                continue
            }
            val event = events[link.event]
            val mark = event?.mark() ?: GONE
            when {
                mark != link.written -> if (mark != link.settled) offer(key, entry, event)?.let(changes::add)
                source != link.source -> {
                    store.change(calendar, link.event, entry)
                    links[key] = Link(link.event, store.events(calendar)[link.event]?.mark() ?: entry.event.mark(), source)
                }
            }
        }
        save(calendar, links)
        _changes.value = changes
    }

    /** Only a new time or a deleted event says something about the appointment. Other edits are the person's own. */
    private fun offer(key: String, entry: Entry, event: Event?): CalendarChange? = when {
        ':' in key || entry.event.end < now().toEpochMilli() -> null
        event == null -> CalendarChange.Deleted(key)
        event.start == entry.event.start && event.allDay == entry.event.allDay -> null
        else -> CalendarChange.Moved(key, event.date())
    }

    private fun Event.date(): FuzzyDate =
        if (allDay) fuzzy(Instant.ofEpochMilli(start).atZone(ZoneOffset.UTC).toLocalDate())
        else (try { ZoneId.of(zone) } catch (_: java.time.DateTimeException) { this@PhoneCalendar.zone() }).let { fuzzy(Instant.ofEpochMilli(start), it) }

    /** Moves or cancels the appointment, as the calendar says. */
    suspend fun accept(change: CalendarChange) {
        val record = repo().get(change.record)
        val body = record?.body
        when {
            body is Body.Appointment && change is CalendarChange.Moved -> repo().save(record, Body.Appointment(body.value.copy(plannedFor = change.to)))
            body is Body.Appointment -> repo().save(record, Body.Appointment(body.value.copy(status = AppointmentStatus.CANCELLED)))
            body is Body.Recommendation && change is CalendarChange.Moved -> repo().save(record, Body.Recommendation(body.value.copy(due = change.to)))
            else -> return keep(change)
        }
        // From now on the event is ours again, starting from how it looks now.
        one.withLock { settle(change.record) { link, mark -> if (mark == GONE) null else link.copy(written = mark, source = "", settled = null) } }
        refresh()
    }

    /** Leaves both as they are, and does not ask again about this change. */
    suspend fun keep(change: CalendarChange) {
        one.withLock { settle(change.record) { link, mark -> link.copy(settled = mark) } }
        refresh()
    }

    /** Writes the event again as the appointment says. */
    suspend fun putBack(change: CalendarChange) {
        one.withLock { settle(change.record) { link, _ -> store.remove(link.event); null } }
        refresh()
    }

    private fun settle(key: String, how: (Link, String) -> Link?) {
        val (calendar, links) = read()
        val link = links[key]
        if (calendar == null || link == null || !store.allowed()) return
        val next = how(link, store.events(calendar)[link.event]?.mark() ?: GONE)
        save(calendar, if (next == null) links - key else links + (key to next))
    }

    /** Takes the calendar and all its events away. Without the permission it is remembered and done later. */
    suspend fun remove() = one.withLock { removeNow() }

    private fun removeNow() {
        _changes.value = emptyList()
        if (!store.allowed()) return
        store.removeCalendar()
        box.remove(LINKS)
        settings.calendarLeft = false
    }

    private fun read(): Pair<Long?, Map<String, Link>> = try {
        val o = JSONObject(box.read(LINKS) ?: return null to emptyMap())
        val links = o.getJSONObject("links")
        o.getLong("calendar") to links.keys().asSequence().associateWith { key ->
            links.getJSONObject(key).let { Link(it.getLong("event"), it.getString("written"), it.getString("source"), if (it.isNull("settled")) null else it.getString("settled")) }
        }
    } catch (_: JSONException) {
        null to emptyMap()
    }

    private fun save(calendar: Long, links: Map<String, Link>) {
        val all = JSONObject()
        links.forEach { (key, it) -> all.put(key, JSONObject().put("event", it.event).put("written", it.written).put("source", it.source).put("settled", it.settled)) }
        box.write(LINKS, JSONObject().put("calendar", calendar).put("links", all).toString())
    }

    private companion object {
        const val LINKS = "calendar"
        const val GONE = "gone"
    }
}
