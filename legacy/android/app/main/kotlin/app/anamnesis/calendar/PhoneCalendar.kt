package app.anamnesis.calendar

import app.anamnesis.data.Box
import app.anamnesis.data.earliestDay
import uniffi.anamnesis_core.Appointment
import uniffi.anamnesis_core.Record
import uniffi.anamnesis_core.Quantity
import org.json.JSONArray
import app.anamnesis.data.AppSettings
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.dayOrNull
import app.anamnesis.data.fuzzy
import app.anamnesis.data.id
import app.anamnesis.data.names
import app.anamnesis.data.save
import app.anamnesis.widgets.place
import java.security.MessageDigest
import java.time.Instant
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.LocalTime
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
data class Event(val title: String, val place: String?, val text: String?, val start: Long, val end: Long, val allDay: Boolean, val zone: String, /** How it repeats. */ val rule: String? = null) {
    fun mark(): String = MessageDigest.getInstance("SHA-256").digest(toString().toByteArray()).take(12).joinToString("") { "%02x".format(it) }
}

/** An event for a record or a series of doses. [alerts] are minutes before the start, [over] is when the last one ends. */
data class Entry(val key: String, val event: Event, val alerts: List<Int>, val over: Long = event.end) {
    /** A repeating reminder of our own, and not a record. */
    val isReminder get() = ':' in key
    /** What a person would call a change. A new time zone is not one. */
    val says get() = "${event.title} ${event.rule} ${Instant.ofEpochMilli(event.start).atZone(ZoneId.of(event.zone)).toLocalDateTime()}"
}

/** The words used in events. The plain ones say nothing about anyone's health. */
class CalendarWords(
    val appointment: String, val task: String, val at: (String) -> String, val prepare: String, val questions: String,
    /** "Take your medicine". */ val medicine: String, /** "Medicine A, 1 tablet". */ val dose: (Record, Quantity) -> String,
    /** "How do you feel?" */ val feel: String,
)

/** A medicine with reminders. [plain]: the event does not name it. [since]: the day they were added. */
data class Reminded(val since: LocalDate, val plain: Boolean)

/** What happened to reminders without the person asking for it just now. */
data class ReminderNews(val course: String, val gone: Boolean)

fun doseEntries(course: Record, series: List<Series>, plain: Boolean, zone: ZoneId, words: CalendarWords) = series.map {
    val start = it.at(it.from, zone).toEpochMilli()
    val title = if (plain) words.medicine else words.dose(course, it.dose)
    Entry(it.key, Event(title, null, null, start, start + DOSE_LENGTH, false, zone.id, it.rule(zone)), listOf(0), it.until?.let { day -> it.at(day, zone).toEpochMilli() + DOSE_LENGTH } ?: Long.MAX_VALUE)
}

/** The daily reminder to note how one feels. */
data class FeelReminder(val since: LocalDate, val time: String)

private const val FEEL = "feel:daily"

fun feelEntry(reminder: FeelReminder, zone: ZoneId, words: CalendarWords): Entry {
    val start = reminder.since.atTime(LocalTime.parse(reminder.time)).atZone(zone).toInstant().toEpochMilli()
    return Entry(FEEL, Event(words.feel, null, null, start, start + DOSE_LENGTH, false, zone.id, "FREQ=DAILY"), listOf(0), Long.MAX_VALUE)
}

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
private const val DOSE_LENGTH = 15 * 60_000L
/** Nine in the morning, the day before an all-day event. */
private const val MORNING_BEFORE = 15 * 60

/** Appointments and things to do. Never a diagnosis, a reason, a medicine or a note. */
suspend fun calendarEntries(repo: HealthRepository, zone: ZoneId, details: Boolean, words: CalendarWords): List<Entry> {
    val found = mutableListOf<Entry>()
    fun allDay(key: String, day: LocalDate, title: String, place: String? = null, text: String? = null) {
        val start = day.atStartOfDay(ZoneOffset.UTC).toInstant().toEpochMilli()
        found += Entry(key, Event(title, place, text, start, start + DAY * 60_000L, true, "UTC"), listOf(MORNING_BEFORE))
    }
    val all = repo.list(RecordKind.APPOINTMENT)
    all.forEach { record -> planningDay((record.body as Body.Appointment).value)?.let { allDay(record.id, it, words.task) } }
    val appointments = all.filter { (it.body as Body.Appointment).value.status in setOf(AppointmentStatus.BOOKED, AppointmentStatus.DONE, AppointmentStatus.MISSED) }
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
    return found
}

/**
 * The day to think of an appointment that has no day of its own yet: a week before a day that is still to book, or the
 * first day of a vague time such as "March". Null for the others.
 */
fun planningDay(appointment: Appointment): LocalDate? {
    val date = appointment.plannedFor ?: return null
    val exact = date.dayOrNull()
    return when {
        appointment.status == AppointmentStatus.TO_BOOK && exact != null -> exact.minusDays(7)
        appointment.status == AppointmentStatus.TO_BOOK || appointment.status == AppointmentStatus.BOOKED && exact == null -> date.earliestDay()
        else -> null
    }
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
    private data class Link(
        val event: Long, val written: String, val source: String, val settled: String? = null,
        /** For doses: the text, what it says in all, and events that a calendar app split off from this one. */
        val title: String? = null, val says: String? = null, val more: List<Long> = emptyList(),
    )

    private val one = Mutex()
    private val _changes = MutableStateFlow<List<CalendarChange>>(emptyList())
    val changes: StateFlow<List<CalendarChange>> = _changes

    private val _medicines = MutableStateFlow(readMedicines())
    /** Medicines with reminders, by course. */
    val medicines: StateFlow<Map<String, Reminded>> = _medicines
    private val _news = MutableStateFlow(readNews())
    val news: StateFlow<List<ReminderNews>> = _news
    /** Reminders are there, but they cannot be changed any more. */
    private val _stuck = MutableStateFlow(false)
    val stuck: StateFlow<Boolean> = _stuck

    private val _feel = MutableStateFlow(readFeel())
    val feel: StateFlow<FeelReminder?> = _feel

    /** Nothing is left that needs the calendar. */
    private fun unused() = !settings.calendar.value && _medicines.value.isEmpty() && _feel.value == null

    fun allowed() = store.allowed()

    /** Null ends it. */
    suspend fun remindFeel(time: String?) {
        one.withLock {
            val today = now().atZone(zone())
            // Not in the past: the first one would ring at once.
            saveFeel(time?.let { FeelReminder(if (LocalTime.parse(it) > today.toLocalTime()) today.toLocalDate() else today.toLocalDate().plusDays(1), it) })
        }
        refresh()
    }

    suspend fun remind(course: String, plain: Boolean) {
        one.withLock {
            saveMedicines(_medicines.value + (course to Reminded(_medicines.value[course]?.since ?: now().atZone(zone()).toLocalDate(), plain)))
            saveNews(_news.value.filter { it.course != course })
            // Written again from the start, also when the person had deleted some.
            forget(course)
        }
        refresh()
    }

    suspend fun stopReminding(course: String) = one.withLock {
        if (!store.allowed()) return@withLock
        saveMedicines(_medicines.value - course)
        forget(course)
        if (unused()) removeNow()
    }

    fun newsSeen() = saveNews(emptyList())

    private fun forget(course: String) {
        val (calendar, links) = read()
        if (calendar == null || !store.allowed()) return
        val mine = links.filterKeys { it.startsWith("dose:$course:") }
        mine.values.forEach(::take)
        save(calendar, links - mine.keys)
    }

    private fun take(link: Link) = (link.more + link.event).forEach(store::remove)

    suspend fun refresh() = one.withLock {
        _stuck.value = _medicines.value.isNotEmpty() && !store.allowed()
        if (!store.allowed()) return@withLock
        if (unused()) {
            // Also after the permission was missing when it should have been removed.
            if (box.read(LINKS) != null || settings.calendarLeft) removeNow()
            return@withLock
        }
        // Everything is worked out before anything is written.
        val appointments = if (settings.calendar.value) calendarEntries(repo(), zone(), settings.calendarDetails.value, words()) else emptyList()
        val doses = _medicines.value.mapValues { (course, chosen) -> doses(course, chosen) }
        val wanted = (appointments + doses.values.flatten() + listOfNotNull(_feel.value?.let { feelEntry(it, zone(), words()) })).associateBy { it.key }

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
        val before = links.said()
        val events = store.events(calendar)
        adopt(links, events)
        val changes = mutableListOf<CalendarChange>()
        for ((key, link) in links.toMap()) {
            if (key in wanted) continue
            // Cancelled, stopped, or no longer wanted here. Whatever the person did to the event, it is out of date.
            take(link)
            links -= key
            save(calendar, links)
        }
        for ((key, entry) in wanted) {
            val link = links[key]
            val source = entry.event.mark() + entry.alerts
            fun add() {
                val id = store.add(calendar, entry)
                links[key] = Link(id, store.events(calendar)[id]?.mark() ?: entry.event.mark(), source, null, entry.event.title.takeIf { entry.isReminder }, entry.says.takeIf { entry.isReminder })
                save(calendar, links)
            }
            if (link == null) {
                // The past is not filled in.
                if (entry.over >= now().toEpochMilli()) add()
                continue
            }
            val event = events[link.event]
            val mark = event?.mark() ?: GONE
            when {
                entry.isReminder -> if (source != link.source) {
                    // Edited or not: an old dose must not stay. Only a deleted reminder whose dose is the same stays away.
                    if (event == null && entry.says == link.says) links[key] = link.copy(source = source)
                    else { take(link); add() }
                }
                mark != link.written -> if (mark != link.settled) offer(entry, event)?.let(changes::add)
                source != link.source -> {
                    store.change(calendar, link.event, entry)
                    links[key] = Link(link.event, store.events(calendar)[link.event]?.mark() ?: entry.event.mark(), source)
                }
            }
        }
        // Every reminder of a medicine was deleted in the calendar app: then it has none.
        val left = store.events(calendar)
        val deleted = _medicines.value.keys.filter { course -> doses.getValue(course).isNotEmpty() && links.filterKeys { it.startsWith("dose:$course:") }.values.run { isNotEmpty() && none { it.event in left || it.more.any(left::containsKey) } } }
        links[FEEL]?.let { link ->
            // Deleted there means that it is not wanted here either.
            if (link.event !in left && link.more.none(left::containsKey)) { links -= FEEL; saveFeel(null) }
        }
        links -= links.keys.filter { key -> deleted.any { key.startsWith("dose:$it:") } }.toSet()
        save(calendar, links)
        _changes.value = changes

        val after = links.said()
        val news = before.keys.filter { it !in deleted && before[it] != after[it] }.map { ReminderNews(it, it !in after) }
        if (news.isNotEmpty()) saveNews(_news.value.filter { old -> news.none { it.course == old.course } } + news)
        saveMedicines(_medicines.value.filter { (course, _) -> course !in deleted && doses.getValue(course).isNotEmpty() })
        if (unused()) removeNow()
    }

    /** Nothing when the medicine was stopped or deleted, or when its dose or times are not surely known. */
    private suspend fun doses(course: String, chosen: Reminded): List<Entry> {
        val view = repo().course(course, now().atZone(zone()).toLocalDate().toString()) ?: return emptyList()
        // Two versions of the instructions: nobody knows yet which one is right.
        val unsettled = repo().conflicts().any { clash -> listOf(clash.mine, clash.theirs).any { it.id == course || (it.body as? Body.Regimen)?.value?.course == course } }
        val plan = if (unsettled) null else checkedPlan(repo(), view, chosen.since, now(), zone()) as? MedicinePlan.Ready
        return plan?.let { doseEntries(view.course, it.series, chosen.plain, zone(), words()) }.orEmpty()
    }

    /** By medicine, what its reminders say. */
    private fun Map<String, Link>.said() = entries.filter { it.key.startsWith("dose:") }.groupBy({ it.key.split(':')[1] }, { it.value.says }).mapValues { it.value.toSet() }

    /** Changing "this and all later ones" in a calendar app makes a second event, which knows nothing of the first. */
    private fun adopt(links: MutableMap<String, Link>, events: Map<Long, Event>) {
        val known = links.values.flatMap { it.more + it.event }.toSet()
        for ((id, event) in events) {
            if (id in known) continue
            val (key, link) = links.entries.firstOrNull { (_, link) -> link.title == event.title && events[link.event]?.mark() != link.written } ?: continue
            links[key] = link.copy(more = link.more + id)
        }
    }

    /** Only a new time or a deleted event says something about the appointment. Other edits are the person's own. */
    private fun offer(entry: Entry, event: Event?): CalendarChange? = when {
        entry.event.end < now().toEpochMilli() -> null
        event == null -> CalendarChange.Deleted(entry.key)
        event.start == entry.event.start && event.allDay == entry.event.allDay -> null
        else -> CalendarChange.Moved(entry.key, event.date())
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
    suspend fun remove() = one.withLock {
        saveMedicines(emptyMap())
        saveNews(emptyList())
        saveFeel(null)
        removeNow()
    }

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
            links.getJSONObject(key).let {
                fun text(name: String) = if (it.isNull(name)) null else it.getString(name)
                Link(it.getLong("event"), it.getString("written"), it.getString("source"), text("settled"), text("title"), text("says"), it.optJSONArray("more")?.let { more -> List(more.length(), more::getLong) }.orEmpty())
            }
        }
    } catch (_: JSONException) {
        null to emptyMap()
    }

    private fun save(calendar: Long, links: Map<String, Link>) {
        val all = JSONObject()
        links.forEach { (key, it) -> all.put(key, JSONObject().put("event", it.event).put("written", it.written).put("source", it.source).put("settled", it.settled).put("title", it.title).put("says", it.says).put("more", JSONArray(it.more))) }
        box.write(LINKS, JSONObject().put("calendar", calendar).put("links", all).toString())
    }

    private fun readMedicines(): Map<String, Reminded> = try {
        JSONObject(box.read(MEDICINES) ?: "{}").let { o -> o.keys().asSequence().associateWith { key -> o.getJSONObject(key).let { Reminded(LocalDate.parse(it.getString("since")), it.getBoolean("plain")) } } }
    } catch (_: JSONException) {
        emptyMap()
    }

    private fun saveMedicines(all: Map<String, Reminded>) {
        if (all == _medicines.value) return
        val o = JSONObject()
        all.forEach { (course, it) -> o.put(course, JSONObject().put("since", it.since.toString()).put("plain", it.plain)) }
        if (all.isEmpty()) box.remove(MEDICINES) else box.write(MEDICINES, o.toString())
        _medicines.value = all
    }

    private fun readFeel(): FeelReminder? = try {
        box.read(FEEL_AT)?.let(::JSONObject)?.let { FeelReminder(LocalDate.parse(it.getString("since")), it.getString("time")) }
    } catch (_: JSONException) {
        null
    }

    private fun saveFeel(reminder: FeelReminder?) {
        if (reminder == null) box.remove(FEEL_AT) else box.write(FEEL_AT, JSONObject().put("since", reminder.since.toString()).put("time", reminder.time).toString())
        _feel.value = reminder
    }

    private fun readNews(): List<ReminderNews> = try {
        JSONObject(box.read(NEWS) ?: "{}").let { o -> o.keys().asSequence().map { ReminderNews(it, o.getBoolean(it)) }.toList() }
    } catch (_: JSONException) {
        emptyList()
    }

    private fun saveNews(all: List<ReminderNews>) {
        if (all == _news.value) return
        if (all.isEmpty()) box.remove(NEWS) else box.write(NEWS, JSONObject(all.associate { it.course to it.gone }).toString())
        _news.value = all
    }

    private companion object {
        const val FEEL_AT = "feel"
        const val MEDICINES = "medicines"
        const val NEWS = "medicine-news"
        const val LINKS = "calendar"
        const val GONE = "gone"
    }
}
