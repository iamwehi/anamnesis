package app.anamnesis

import app.anamnesis.calendar.Ringer
import app.anamnesis.widgets.next
import app.anamnesis.calendar.planningDay
import app.anamnesis.calendar.medicinePlan
import app.anamnesis.calendar.checkedPlan
import app.anamnesis.calendar.Why
import app.anamnesis.calendar.Series
import app.anamnesis.calendar.ReminderNews
import app.anamnesis.calendar.MedicinePlan
import app.anamnesis.widgets.Widgets
import android.app.Application
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.anamnesis.calendar.CalendarChange
import app.anamnesis.calendar.CalendarWords
import app.anamnesis.calendar.Entry
import app.anamnesis.calendar.Event
import app.anamnesis.calendar.EventStore
import app.anamnesis.calendar.PhoneCalendar
import app.anamnesis.calendar.calendarEntries
import app.anamnesis.data.AppSettings
import app.anamnesis.data.fuzzy
import app.anamnesis.data.id
import app.anamnesis.data.Box
import app.anamnesis.text.Format
import app.anamnesis.widgets.decodeSnapshot
import app.anamnesis.widgets.encode
import app.anamnesis.widgets.makeSnapshot
import java.time.Instant
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.YearMonth
import java.time.ZoneId
import java.time.ZoneOffset
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.anamnesis_core.*
import uniffi.anamnesis_core.Collection

/** The phone's calendar, as far as this app sees it. */
class FakeCalendar : EventStore {
    var permitted = true
    var calendar: Long? = null
    val events = linkedMapOf<Long, Event>()
    val alerts = mutableMapOf<Long, List<Int>>()
    var writes = 0
    private var next = 1L

    private fun check() { if (!permitted) throw SecurityException("no permission") }
    override fun allowed() = permitted
    override fun find(): Long? { check(); return calendar }
    override fun make(): Long { check(); writes++; return (next++).also { calendar = it } }
    override fun events(calendar: Long): Map<Long, Event> { check(); return events.toMap() }
    override fun add(calendar: Long, entry: Entry): Long { check(); writes++; return (next++).also { events[it] = entry.event; alerts[it] = entry.alerts } }
    override fun change(calendar: Long, event: Long, entry: Entry) { check(); writes++; events[event] = entry.event }
    override fun remove(event: Long) { check(); writes++; events -= event }
    override fun removeCalendar() { check(); writes++; events.clear(); calendar = null }
}

@RunWith(AndroidJUnit4::class)
class OutsideTest {
    private val app: Application = ApplicationProvider.getApplicationContext()
    private val settings = AppSettings(app)
    private val repo = filled()
    private val secure = FakeSecureStore()
    private val box = Box(secure)
    private var now = noon
    private val format = Format(app, zone)

    @Before fun demoStart() { settings.clearPersonal(); settings.setWidgetNames(true) }
    /** Leaves one dated appointment, so events are easy to count. Vague ones have a test of their own. */
    @Before fun oneAppointment() { repo.versions.remove("a2") }

    @Test fun `a calendar app that was never opened cannot ring`() {
        val pm = org.robolectric.Shadows.shadowOf(app.packageManager)
        fun install(name: String, stopped: Boolean) {
            val info = android.content.pm.ApplicationInfo().apply { packageName = name; flags = if (stopped) android.content.pm.ApplicationInfo.FLAG_STOPPED else 0 }
            pm.installPackage(android.content.pm.PackageInfo().apply { packageName = name; applicationInfo = info })
            val main = android.content.ComponentName(name, "$name.Main")
            pm.addOrUpdateActivity(android.content.pm.ActivityInfo().apply { packageName = name; this.name = "$name.Main"; applicationInfo = info })
            pm.addIntentFilterForActivity(main, android.content.IntentFilter(android.content.Intent.ACTION_MAIN).apply { addCategory(android.content.Intent.CATEGORY_APP_CALENDAR) })
        }
        assertEquals(Ringer.NONE, Ringer.of(app))
        install("one.calendar", stopped = true)
        assertEquals(Ringer.NEVER_OPENED, Ringer.of(app))
        install("two.calendar", stopped = false)
        assertEquals(Ringer.READY, Ringer.of(app))
    }

    // The widgets' snapshot

    @Test fun `the snapshot survives writing and holds no names when they are hidden`() = runTest {
        val open = makeSnapshot(repo, now, zone, names = true, format)
        assertEquals(open, decodeSnapshot(open.encode()))
        assertTrue(open.encode().contains("Dr Example"))
        val hidden = makeSnapshot(repo, now, zone, names = false, format).encode()
        listOf("Dr Example", "Riverside", "home readings", "Follow-up").forEach { assertFalse("$it leaked", hidden.contains(it)) }
        assertNull(decodeSnapshot("{broken"))
    }

    @Test fun `a sensitive appointment keeps its name to itself`() = runTest {
        repo.put("a1", repo.get("a1")!!.body, Collection.SENSITIVE)
        assertFalse(makeSnapshot(repo, now, zone, names = true, format).encode().contains("Dr Example"))
    }

    @Test fun `the widget drops what is over, and times written for another time zone`() = runTest {
        val shot = makeSnapshot(repo, now, zone, names = true, format)
        assertEquals("a1", shot.next(now, zone)?.id)
        assertNull(shot.next(Instant.ofEpochMilli(shot.appointments.first().until), zone)?.takeIf { it.id == "a1" })
        assertNull(shot.next(now, ZoneId.of(if (zone.id == "Asia/Tokyo") "Asia/Dubai" else "Asia/Tokyo")))
    }

    @Test fun `names on widgets follow the app lock until chosen`() {
        settings.setAppLock(false)
        assertTrue(settings.widgetNames())
        settings.setAppLock(true)
        assertFalse(settings.widgetNames())
        settings.setWidgetNames(true)
        assertTrue(settings.widgetNames())
        settings.setAppLock(false)
        settings.setAppLock(true)
        assertFalse("turning the lock on hides them again", settings.widgetNames())
    }

    // The calendar

    private val store = FakeCalendar()
    private val words = CalendarWords("Health appointment", "Health reminder", { "Appointment: $it" }, "To prepare:", "Questions to ask:", "Take your medicine", { course, dose -> "${format.title(course)}, ${format.quantity(dose)}" }, "How do you feel?")
    private fun calendar() = PhoneCalendar(settings, Box(secure), store, { words }, { repo }, { now }, { here })
    private var here = zone
    private suspend fun entries(details: Boolean = false, where: ZoneId = zone) = calendarEntries(repo, where, details, words)
    private fun appointment() = (repo.versions.getValue("a1").last().body as Body.Appointment).value
    private fun change(edit: (Appointment) -> Appointment) = repo.put("a1", Body.Appointment(edit(appointment())))
    private fun eventOf(title: String = "Health appointment") = store.events.entries.single { it.value.title == title }

    @Test fun `events say nothing about health unless details are on, and never a reason or a note`() = runTest {
        repo.put("vague", Body.Appointment(appointment().copy(plannedFor = fuzzy(YearMonth.of(2027, 3)))))
        val plain = entries()
        assertEquals(setOf("Health appointment", "Health reminder"), plain.map { it.event.title }.toSet())
        assertTrue(plain.all { it.event.place == null && it.event.text == null })
        val shown = entries(details = true).single { it.key == "a1" }
        assertEquals("Appointment: Dr Example", shown.event.title)
        assertEquals("Riverside Clinic, 12 Example Street", shown.event.place)
        assertTrue(shown.event.text!!.contains("Bring the home readings") && shown.event.text!!.contains("Do I still need this medicine?"))
        assertFalse(entries(details = true).toString().let { it.contains("blood pressure", true) || it.contains("Examplol") || it.contains("blood test") })
        repo.put("a1", Body.Appointment(appointment()), Collection.SENSITIVE)
        assertNull("sensitive ones stay plain", entries(details = true).single { it.key == "a1" }.event.text)
    }

    @Test fun `alerts come a day and an hour before, day-only ones last all day, vague ones become a day to think of them`() = runTest {
        assertEquals(listOf(24 * 60, 60), entries().single { it.key == "a1" }.alerts)
        val day = LocalDate.of(2027, 3, 28)
        change { it.copy(plannedFor = fuzzy(day)) }
        entries().single { it.key == "a1" }.event.let {
            assertTrue(it.allDay)
            assertEquals("UTC", it.zone)
            assertEquals(day, Instant.ofEpochMilli(it.start).atZone(ZoneOffset.UTC).toLocalDate())
            assertEquals(24 * 3_600_000L, it.end - it.start)
        }
        change { it.copy(plannedFor = fuzzy(YearMonth.of(2027, 3))) }
        entries().single { it.key == "a1" }.event.let { assertEquals("Health reminder", it.title); assertTrue(it.allDay) }
        assertEquals(LocalDate.of(2027, 3, 1), planningDay(appointment()))
        assertEquals("a week before a day still to book", day.minusDays(7), planningDay(appointment().copy(plannedFor = fuzzy(day), status = AppointmentStatus.TO_BOOK)))
        assertNull(planningDay(appointment().copy(plannedFor = fuzzy(day))))
    }

    @Test fun `clock changes and time zones keep the local time of an appointment`() = runTest {
        val berlin = ZoneId.of("Europe/Berlin")
        // The clocks go forward on 28 March 2027.
        listOf(27 to 9, 28 to 8).forEach { (day, utc) ->
            change { it.copy(plannedFor = fuzzy(LocalDateTime.of(2027, 3, day, 10, 0), berlin)) }
            val here = entries(where = ZoneId.of("America/New_York")).single { it.key == "a1" }.event
            assertEquals(utc, Instant.ofEpochMilli(here.start).atZone(ZoneOffset.UTC).hour)
            assertEquals("Europe/Berlin", here.zone)
        }
    }

    @Test fun `running again changes nothing, and changes in the app reach the event`() = runTest {
        settings.setCalendar(true)
        calendar().refresh()
        val made = store.writes
        assertEquals(1, store.events.size)
        repeat(3) { calendar().refresh() }
        assertEquals(made, store.writes)
        change { it.copy(plannedFor = fuzzy(today.plusDays(12).atTime(15, 0), zone)) }
        calendar().refresh()
        assertEquals(today.plusDays(12).atTime(15, 0).atZone(zone).toInstant().toEpochMilli(), eventOf().value.start)
        change { it.copy(status = AppointmentStatus.CANCELLED) }
        calendar().refresh()
        assertTrue(store.events.isEmpty())
    }

    @Test fun `an event moved in the calendar app is left alone until the person decides`() = runTest {
        settings.setCalendar(true)
        val calendar = calendar()
        calendar.refresh()
        val before = appointment()
        val (id, event) = eventOf()
        val moved = event.copy(start = event.start + 3_600_000, end = event.end + 3_600_000)
        store.events[id] = moved
        calendar.refresh()
        assertEquals(moved, store.events[id])
        assertEquals("the record is untouched", before, appointment())
        val change = calendar.changes.value.single() as CalendarChange.Moved
        calendar.accept(change)
        assertEquals(fuzzy(Instant.ofEpochMilli(moved.start), zone), appointment().plannedFor)
        assertTrue(calendar.changes.value.isEmpty())
        assertEquals(moved.start, store.events[id]!!.start)
        // The event follows the app again.
        change { it.copy(plannedFor = before.plannedFor) }
        calendar.refresh()
        assertEquals(event.start, store.events[id]!!.start)
    }

    @Test fun `an event with only a new title is the person's own business`() = runTest {
        settings.setCalendar(true)
        val calendar = calendar().also { it.refresh() }
        val (id, event) = eventOf()
        store.events[id] = event.copy(title = "Doctor!")
        change { it.copy(preparation = listOf("Something new")) }
        calendar.refresh()
        assertEquals("Doctor!", store.events[id]!!.title)
        assertTrue(calendar.changes.value.isEmpty())
    }

    @Test fun `a deleted event does not come back by itself`() = runTest {
        settings.setCalendar(true)
        val calendar = calendar().also { it.refresh() }
        store.events.clear()
        calendar.refresh()
        assertTrue(store.events.isEmpty())
        assertEquals(AppointmentStatus.BOOKED, appointment().status)
        val change = calendar.changes.value.single()
        assertEquals(CalendarChange.Deleted("a1"), change)
        calendar.keep(change)
        calendar().run { refresh(); assertTrue("not asked again", changes.value.isEmpty()) }
        calendar.putBack(change)
        assertEquals(1, store.events.size)
        store.events.clear()
        calendar.refresh()
        calendar.accept(calendar.changes.value.single())
        assertEquals(AppointmentStatus.CANCELLED, appointment().status)
        assertTrue(store.events.isEmpty())
    }

    @Test fun `without the permission nothing happens, and clean-up waits for it`() = runTest {
        settings.setCalendar(true)
        calendar().refresh()
        store.permitted = false
        calendar().refresh()
        settings.setCalendar(false)
        calendar().remove()
        assertEquals("still there", 1, store.events.size)
        assertTrue(settings.calendarLeft)
        store.permitted = true
        calendar().refresh()
        assertNull(store.calendar)
        assertFalse(settings.calendarLeft)
        assertNull(box.read("calendar"))
    }

    @Test fun `a calendar left by an earlier install is replaced, not doubled`() = runTest {
        settings.setCalendar(true)
        calendar().refresh()
        box.clear(); box.remove("calendar")
        calendar().refresh()
        assertEquals(1, store.events.size)
    }

    @Test fun `after a move to a new account with other ids there are no doubles`() = runTest {
        settings.setCalendar(true)
        calendar().refresh()
        val before = store.events.values.toList().sortedBy { it.start }
        repo.versions["moved"] = repo.versions.remove("a1")!!.map { it.copy(envelope = it.envelope.copy(id = "moved")) }.toMutableList()
        calendar().refresh()
        assertEquals(before, store.events.values.toList().sortedBy { it.start })
        val shot = makeSnapshot(repo, now, zone, names = true, format)
        assertEquals(listOf("moved"), shot.appointments.map { it.id })
    }

    @Test fun `the widget picker gets a preview`() = runTest {
        settings.previewsFor = 0
        Widgets(app, settings, box) { repo }.offerPreview()
        assertEquals("it did not fail", 3, settings.previewsFor)
    }

    // Medicine reminders

    private val tablet = Quantity("1", "tablet", null)
    private fun regimen(change: RegimenChange, from: FuzzyDate, dose: Quantity? = tablet, kind: ScheduleKind? = ScheduleKind.Daily(listOf("08:00"), emptyList()), end: ScheduleEnd? = null) =
        Body.Regimen(Regimen("m", change, from, null, dose, null, kind?.let { Schedule(it, end) }, null, null, emptyList(), Decider.Unknown, null))
    private fun medicine(vararg steps: Body.Regimen) {
        repo.put("m", Body.Course(Course(listOf(Term("Medicine A", null, emptyList())), emptyList(), null, null)))
        steps.forEachIndexed { i, step -> repo.put("m$i", step) }
    }
    private suspend fun plan(vararg steps: Body.Regimen): MedicinePlan { medicine(*steps); return medicinePlan(repo.course("m", today.toString())!!, today) }
    private suspend fun days(kind: ScheduleKind, from: LocalDate = today, end: ScheduleEnd? = null, dose: Quantity? = tablet) = (plan(regimen(RegimenChange.START, fuzzy(from), dose, kind, end)) as MedicinePlan.Ready).series
    private fun titles() = store.events.values.map { it.title }.sorted()

    @Test fun `every plan a calendar can repeat becomes the right days`() = runTest {
        fun List<Series>.on() = (0L until 30L).filter { any { s -> s.on(today.plusDays(it)) } }
        assertEquals((0L until 30L).toList(), days(ScheduleKind.Daily(listOf("08:00"), emptyList())).on())
        assertEquals("counted from the start, which was yesterday", listOf(1L, 3L, 5L), days(ScheduleKind.IntervalDays(2u, listOf("08:00")), today.minusDays(1)).on().take(3))
        val weekly = days(ScheduleKind.Weekly(listOf(Weekday.MONDAY), listOf("08:00")))
        assertTrue(weekly.on().all { today.plusDays(it).dayOfWeek == java.time.DayOfWeek.MONDAY } && weekly.on().size in 4..5)
        assertEquals("the first event is on a day that counts", java.time.DayOfWeek.MONDAY, weekly.single().from.dayOfWeek)
        assertEquals(listOf(0L), days(ScheduleKind.Once("08:00")).on())
        assertNull(days(ScheduleKind.Once("08:00")).single().rule(zone))
        assertEquals((0L until 7L).toList(), days(ScheduleKind.Daily(listOf("08:00"), emptyList()), end = ScheduleEnd.AfterDays(7u)).on())
        assertEquals((0L..3L).toList(), days(ScheduleKind.Daily(listOf("08:00"), emptyList()), end = ScheduleEnd.On(today.plusDays(3).toString())).on())
        val five = days(ScheduleKind.Daily(listOf("08:00", "20:00"), emptyList()), end = ScheduleEnd.AfterDoses(5u))
        assertEquals("five doses are three mornings and two evenings", listOf(today.plusDays(2), today.plusDays(1)), five.map { it.until })
    }

    @Test fun `a taper has one series for each step, each with its own dose`() = runTest {
        val two = Quantity("2", "tablets", null)
        val steps = days(ScheduleKind.Steps(listOf(DoseStep(two, 3u), DoseStep(tablet, 4u)), listOf("08:00")), dose = null)
        assertEquals(listOf(Triple(today, today.plusDays(2), two), Triple(today.plusDays(3), today.plusDays(6), tablet)), steps.map { Triple(it.from, it.until, it.dose) })
    }

    @Test fun `a change of dose that is planned ends one series and begins the next`() = runTest {
        val two = Quantity("2", "tablets", null)
        val series = (plan(regimen(RegimenChange.START, fuzzy(today.minusDays(5))), regimen(RegimenChange.INCREASE, fuzzy(today.plusDays(4)), two)) as MedicinePlan.Ready).series
        assertEquals(listOf(today.plusDays(3) to tablet, null to two), series.map { it.until to it.dose })
        val stopping = (plan(regimen(RegimenChange.START, fuzzy(today.minusDays(5))), regimen(RegimenChange.STOP, fuzzy(today.plusDays(4)), null, null)) as MedicinePlan.Ready).series
        assertEquals(listOf(today.plusDays(3)), stopping.map { it.until })
    }

    @Test fun `whatever is unknown gives no reminder, and says why`() = runTest {
        val start = RegimenChange.START
        val day = fuzzy(today)
        assertEquals(MedicinePlan.Not(Why.DOSE_UNKNOWN), plan(regimen(start, day, null)))
        assertEquals(MedicinePlan.Not(Why.NO_TIMES), plan(regimen(start, day, kind = null)))
        assertEquals(MedicinePlan.Not(Why.NO_TIMES), plan(regimen(start, day, kind = ScheduleKind.Daily(emptyList(), listOf(Meal.DINNER)))))
        assertEquals(MedicinePlan.Not(Why.AS_NEEDED), plan(regimen(start, day, kind = ScheduleKind.AsNeeded("pain", null, null))))
        assertEquals(MedicinePlan.Not(Why.NOT_POSSIBLE), plan(regimen(start, day, kind = ScheduleKind.Cycle(21u, 7u, listOf("08:00")))))
        assertEquals(MedicinePlan.Not(Why.NOT_POSSIBLE), plan(regimen(start, day, kind = ScheduleKind.IntervalHours(8u))))
        assertEquals("every second day from some day in May", MedicinePlan.Not(Why.UNSURE), plan(regimen(start, fuzzy(YearMonth.from(today.minusMonths(2))), kind = ScheduleKind.IntervalDays(2u, listOf("08:00")))))
        assertEquals(MedicinePlan.Not(Why.NOT_TAKING), plan(regimen(start, fuzzy(today.minusDays(9))), regimen(RegimenChange.STOP, fuzzy(today.minusDays(1)), null, null)))
    }

    @Test fun `when the core plans something else there is no reminder`() = runTest {
        medicine(regimen(RegimenChange.START, fuzzy(today)))
        val view = repo.course("m", today.toString())!!
        assertTrue(checkedPlan(repo, view, today, now, zone) is MedicinePlan.Ready)
        val other = view.copy(current = null, history = view.history.map { it.copy(body = regimen(RegimenChange.START, fuzzy(today), Quantity("9", "tablets", null))) })
        assertEquals(MedicinePlan.Not(Why.UNSURE), checkedPlan(repo, other, today, now, zone))
    }

    private suspend fun reminded(plain: Boolean = false): PhoneCalendar {
        medicine(regimen(RegimenChange.START, fuzzy(today.minusDays(3)), kind = ScheduleKind.Daily(listOf("08:00", "20:00"), emptyList())))
        return calendar().also { it.remind("m", plain) }
    }

    @Test fun `reminders repeat with an alert at the time, and say what was shown`() = runTest {
        val calendar = reminded()
        assertEquals(listOf("Medicine A, 1 tablet", "Medicine A, 1 tablet"), titles())
        assertTrue(store.events.values.all { it.rule == "FREQ=DAILY" && it.zone == zone.id && it.text == null && it.place == null })
        assertTrue(store.alerts.values.all { it == listOf(0) })
        assertTrue("nothing to report about what was just asked for", calendar.news.value.isEmpty())
        val writes = store.writes
        repeat(3) { calendar().refresh() }
        assertEquals("running again changes nothing", writes, store.writes)
        calendar.remind("m", true)
        assertEquals(listOf("Take your medicine", "Take your medicine"), titles())
        assertFalse("the medicine is not named anywhere", store.events.toString().contains("Medicine A"))
        calendar.stopReminding("m")
        assertNull("the calendar goes with the last one", store.calendar)
    }

    @Test fun `a changed dose, also from another phone, replaces the reminder and is reported`() = runTest {
        reminded()
        // This is what a sync leaves behind: new records, and nobody tapped anything here.
        repo.put("m1", regimen(RegimenChange.INCREASE, fuzzy(today), Quantity("2", "tablets", null)))
        val later = calendar().also { it.refresh() }
        assertEquals(listOf("Medicine A, 2 tablets"), titles())
        assertEquals(listOf(ReminderNews("m", false)), later.news.value)
        assertEquals("still there after a restart", listOf(ReminderNews("m", false)), calendar().news.value)
        later.newsSeen()
        assertTrue(calendar().news.value.isEmpty())
        // The same record corrected, with the same id.
        repo.put("m1", regimen(RegimenChange.INCREASE, fuzzy(today), Quantity("3", "tablets", null)))
        calendar().refresh()
        assertEquals(listOf("Medicine A, 3 tablets"), titles())
    }

    @Test fun `stopping, pausing, deleting or an unclear dose removes the reminder and is reported`() = runTest {
        val ends = listOf<() -> Unit>(
            { repo.put("m1", regimen(RegimenChange.STOP, fuzzy(today), null, null)) },
            { repo.put("m1", regimen(RegimenChange.PAUSE, fuzzy(today), null, null)) },
            { repo.put("m1", regimen(RegimenChange.INCREASE, fuzzy(today), null)) },
            { repo.versions.remove("m") },
        )
        for (end in ends) {
            repo.versions.remove("m1")
            val calendar = reminded()
            end()
            calendar.refresh()
            assertTrue(store.events.isEmpty())
            assertEquals(listOf(ReminderNews("m", true)), calendar.news.value)
            assertTrue(calendar.medicines.value.isEmpty())
            calendar.newsSeen()
        }
    }

    @Test fun `in another time zone the reminder keeps its time on the clock`() = runTest {
        val calendar = reminded()
        val before = store.events.values.map { Instant.ofEpochMilli(it.start).atZone(ZoneId.of(it.zone)).toLocalTime() }.toSet()
        here = ZoneId.of(if (zone.id == "Asia/Tokyo") "Asia/Dubai" else "Asia/Tokyo")
        calendar.refresh()
        assertEquals(2, store.events.size)
        assertEquals(setOf(here.id), store.events.values.map { it.zone }.toSet())
        assertEquals(before, store.events.values.map { Instant.ofEpochMilli(it.start).atZone(here).toLocalTime() }.toSet())
        assertTrue("nothing changed for the person", calendar.news.value.isEmpty())
    }

    @Test fun `a reminder the person edited stays as it is, until its dose is old`() = runTest {
        val calendar = reminded()
        val (id, event) = store.events.entries.first()
        val edited = event.copy(start = event.start + 1_800_000, end = event.end + 1_800_000)
        store.events[id] = edited
        store.alerts[id] = listOf(10)
        calendar.refresh()
        assertEquals(edited, store.events[id])
        assertEquals(listOf(10), store.alerts[id])
        repo.put("m1", regimen(RegimenChange.DECREASE, fuzzy(today), Quantity("0.5", "tablet", null)))
        calendar.refresh()
        assertEquals("no old dose is left anywhere", listOf("Medicine A, 0.5 tablet"), titles())
    }

    @Test fun `an event that the calendar app split off goes away with the old dose too`() = runTest {
        val calendar = reminded()
        val (id, event) = store.events.entries.first()
        // "Change this and all later events": the first ends, and a new one that is not ours begins.
        store.events[id] = event.copy(rule = "FREQ=DAILY;COUNT=3")
        store.events[900] = event.copy(start = event.start + 4 * 86_400_000L + 1_800_000)
        store.events[901] = Event("Something of my own", null, null, event.start, event.end, false, zone.id)
        calendar.refresh()
        assertEquals("left alone for now", 4, store.events.size)
        repo.put("m1", regimen(RegimenChange.STOP, fuzzy(today), null, null))
        calendar().refresh()
        assertFalse(titles().any { it.startsWith("Medicine A") })
    }

    @Test fun `reminders deleted in the calendar app stay deleted`() = runTest {
        val calendar = reminded()
        store.events.remove(store.events.keys.first())
        calendar.refresh()
        assertEquals("the other one stays", 1, store.events.size)
        here = ZoneId.of(if (zone.id == "Asia/Tokyo") "Asia/Dubai" else "Asia/Tokyo")
        calendar.refresh()
        assertEquals("a journey does not bring it back", 1, store.events.size)
        store.events.clear()
        calendar.refresh()
        assertTrue(store.events.isEmpty() && calendar.medicines.value.isEmpty() && calendar.news.value.isEmpty())
        calendar.remind("m", false)
        assertEquals("until the person asks again", 2, store.events.size)
    }

    @Test fun `without the permission the person is told that reminders may be old`() = runTest {
        val calendar = reminded()
        store.permitted = false
        repo.put("m1", regimen(RegimenChange.STOP, fuzzy(today), null, null))
        calendar.refresh()
        assertTrue(calendar.stuck.value)
        store.permitted = true
        calendar.refresh()
        assertFalse(calendar.stuck.value)
        assertTrue(store.events.isEmpty())
    }

    @Test fun `appointments and medicines share the calendar, and signing out empties it`() = runTest {
        settings.setCalendar(true)
        val calendar = reminded()
        assertEquals(3, store.events.size)
        settings.setCalendar(false)
        calendar.refresh()
        assertEquals("the reminders stay", listOf("Medicine A, 1 tablet", "Medicine A, 1 tablet"), titles())
        calendar.remove()
        assertNull(store.calendar)
        assertTrue(calendar().medicines.value.isEmpty())
    }

    @Test fun `the reminder to note how one feels says nothing else, and can be taken away in the calendar app`() = runTest {
        val calendar = calendar()
        calendar.remindFeel("20:00")
        val event = store.events.values.single()
        assertEquals(listOf("How do you feel?", null, null, "FREQ=DAILY"), listOf(event.title, event.place, event.text, event.rule))
        assertTrue("never in the past", event.start > now.toEpochMilli())
        calendar.refresh()
        assertEquals(1, store.events.size)
        assertEquals("20:00", calendar().feel.value!!.time)
        store.events.clear()
        calendar.refresh()
        assertNull(calendar.feel.value)
        assertTrue(store.events.isEmpty() && calendar.news.value.isEmpty() && calendar.changes.value.isEmpty())
        calendar.remindFeel("09:00")
        assertEquals("09:00", event.let { store.events.values.single() }.start.let { Instant.ofEpochMilli(it).atZone(zone).toLocalTime().toString() })
        calendar.remindFeel(null)
        assertNull("nothing left, so no calendar", store.calendar)
    }
}
