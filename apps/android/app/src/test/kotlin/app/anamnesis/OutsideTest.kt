package app.anamnesis

import android.Manifest
import android.app.AlarmManager
import android.app.Application
import android.app.NotificationManager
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
import app.anamnesis.quick.Box
import app.anamnesis.quick.DoseKey
import app.anamnesis.quick.Logged
import app.anamnesis.quick.QuickActions
import app.anamnesis.quick.Tap
import app.anamnesis.quick.key
import app.anamnesis.reminders.Reminder
import app.anamnesis.reminders.Reminders
import app.anamnesis.reminders.planningDay
import app.anamnesis.text.Format
import app.anamnesis.widgets.TodayView
import app.anamnesis.widgets.decodeSnapshot
import app.anamnesis.widgets.encode
import app.anamnesis.widgets.makeSnapshot
import app.anamnesis.widgets.todayView
import java.time.Instant
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.YearMonth
import java.time.ZoneId
import java.time.ZoneOffset
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Shadows.shadowOf
import uniffi.anamnesis_core.*
import uniffi.anamnesis_core.Collection
import uniffi.anamnesis_ffi.AppException
import uniffi.anamnesis_ffi.SessionState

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
    private val quick = QuickActions(box, { repo }, { now }, { zone })
    private val format = Format(app, zone)

    @Before fun demoStart() { settings.clearPersonal(); settings.setWidgetNames(true) }

    private suspend fun dose(name: String, day: LocalDate = today) = repo.dosesForDay(day.toString(), zone.id, now.toEpochMilli()).first { it.name == name }
    private fun intakes(planned: Long) = repo.versions.values.map { it.last().body }.filterIsInstance<Body.Intake>().filter { it.value.plannedFor == planned }
    private fun taken(key: DoseKey, at: Instant = now) = Tap.Dose(key, true, at.toEpochMilli())

    // One path for every tap

    @Test fun `a double tap on a widget logs one dose, at the time of the first tap`() = runTest {
        val dose = dose("Demozine")
        val taps = listOf(now, now.plusMillis(300)).map { async { quick.tap(listOf(taken(dose.key(), it))).single() } }.awaitAll()
        assertEquals(setOf(Logged.NOW, Logged.ALREADY), taps.toSet())
        val entry = intakes(dose.plannedFor).single().value
        assertEquals(fuzzy(now, zone), entry.happenedAt)
        assertEquals(IntakeStatus.TAKEN, entry.status)
        assertNull("the amount is unknown, not guessed", entry.amount)
    }

    @Test fun `the app, a widget and a notification share one entry`() = runTest {
        val dose = dose("Examplol")
        assertEquals(Logged.NOW, quick.tap(listOf(Tap.Dose(dose.key(), false, now.toEpochMilli()))).single())
        assertEquals(Logged.ALREADY, quick.tap(listOf(taken(dose.key()))).single())
        assertEquals("the first answer stays", IntakeStatus.SKIPPED, intakes(dose.plannedFor).single().value.status)
    }

    @Test fun `a dose whose plan changed since it was shown is not logged`() = runTest {
        val shown = dose("Examplol").key()
        val old = (repo.get("r2")!!.body as Body.Regimen).value
        repo.put("r2", Body.Regimen(old.copy(dose = Quantity("5", "mg", null))))
        assertEquals(Logged.CHANGED, quick.tap(listOf(taken(shown))).single())
        assertTrue(intakes(shown.plannedFor).isEmpty())
        // Nor one whose time moved, as after a change of time zone.
        assertEquals(Logged.CHANGED, quick.tap(listOf(taken(dose("Examplol").key().copy(plannedFor = shown.plannedFor + 3_600_000)))).single())
    }

    @Test fun `a tap while the records cannot be opened is kept and logged later with its own time`() = runTest {
        val dose = dose("Demozine")
        val tappedAt = now
        repo.failure = AppException.StorageUnavailable("busy")
        assertEquals(Logged.WAITING, quick.tap(listOf(taken(dose.key()))).single())
        assertTrue(intakes(dose.plannedFor).isEmpty())
        repo.failure = null
        now = now.plusSeconds(3_600)
        val afterRestart = QuickActions(Box(secure), { repo }, { now }, { zone })
        assertFalse(afterRestart.catchUp())
        assertEquals(fuzzy(tappedAt, zone), intakes(dose.plannedFor).single().value.happenedAt)
        afterRestart.catchUp()
        assertEquals(1, intakes(dose.plannedFor).size)
    }

    @Test fun `a tap after signing out is dropped, not kept for the next person`() = runTest {
        val dose = dose("Demozine")
        repo.session = SessionState.NO_ACCOUNT
        assertEquals(Logged.CHANGED, quick.tap(listOf(taken(dose.key()))).single())
        repo.session = SessionState.READY
        quick.catchUp()
        assertTrue(intakes(dose.plannedFor).isEmpty())
    }

    @Test fun `a symptom is logged once for a double tap, and again later`() = runTest {
        fun tap(severity: Int) = Tap.Symptom("headache", severity, now.toEpochMilli())
        fun entries() = repo.versions.values.map { it.last().body }.filterIsInstance<Body.SymptomEntry>().filter { it.value.symptom == "headache" }
        assertEquals(Logged.NOW, quick.tap(listOf(tap(4))).single())
        assertEquals(Logged.ALREADY, quick.tap(listOf(tap(4))).single())
        now = now.plusSeconds(1_200)
        assertEquals(Logged.NOW, quick.tap(listOf(tap(4))).single())
        assertEquals(listOf(4, 4), entries().map { it.value.severity!!.toInt() })
    }

    // The widgets' snapshot

    @Test fun `the snapshot survives writing and holds no names when they are hidden`() = runTest {
        val open = makeSnapshot(repo, now, zone, names = true, format)
        assertEquals(open, decodeSnapshot(open.encode()))
        assertTrue(open.encode().contains("Examplol"))
        val hidden = makeSnapshot(repo, now, zone, names = false, format).encode()
        listOf("Examplol", "Demozine", "Dizziness", "Headache", "Dr Example", "Riverside", "home readings", "10 mg").forEach { assertFalse("$it leaked", hidden.contains(it)) }
        assertNull(decodeSnapshot("{broken"))
    }

    @Test fun `a sensitive medicine keeps its name to itself`() = runTest {
        val course = repo.get("c1")!!
        repo.put("c1", course.body, Collection.SENSITIVE)
        assertFalse(makeSnapshot(repo, now, zone, names = true, format).encode().contains("Examplol"))
    }

    @Test fun `after midnight the widget shows the new day or says that it is old, never yesterday`() = runTest {
        val shot = makeSnapshot(repo, now, zone, names = true, format)
        fun at(day: Long) = shot.todayView(today.plusDays(day).atTime(0, 5).atZone(zone).toInstant(), zone)
        val tomorrow = at(1) as TodayView.Ready
        assertTrue(tomorrow.doses.isNotEmpty())
        assertTrue(tomorrow.doses.all { Instant.ofEpochMilli(it.at).atZone(zone).toLocalDate() == today.plusDays(1) })
        assertEquals(TodayView.Old, at(2))
        assertEquals("another time zone", TodayView.Old, shot.todayView(now, ZoneId.of(if (zone.id == "Asia/Tokyo") "Asia/Dubai" else "Asia/Tokyo")))
        assertEquals("the clock was set back", TodayView.Old, shot.todayView(now.minusSeconds(3_600), zone))
        assertEquals(TodayView.Closed, null.todayView(now, zone))
    }

    @Test fun `a dose nobody logged is not called skipped, and an unknown amount stays unknown`() = runTest {
        val view = makeSnapshot(repo, now, zone, names = true, format).todayView(now, zone) as TodayView.Ready
        assertEquals(DoseState.NOT_LOGGED, view.doses.first { it.name == "Examplol" }.state)
        assertNull(view.doses.first { it.name == "Demozine" }.amount)
        assertEquals(2, view.left)
        assertEquals("the next one is ahead", "Demozine", view.next!!.name)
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
    private val words = CalendarWords("Health appointment", "Health reminder", "Health reminder", "Health check-in", { "Appointment: $it" }, "To prepare:", "Questions to ask:")
    private fun calendar() = PhoneCalendar(settings, Box(secure), store, { words }, { repo }, { now }, { zone })
    private suspend fun entries(details: Boolean = false, doses: Boolean = false, where: ZoneId = zone) = calendarEntries(repo, now, where, details, doses, words)
    private fun appointment() = (repo.versions.getValue("a1").last().body as Body.Appointment).value
    private fun change(edit: (Appointment) -> Appointment) = repo.put("a1", Body.Appointment(edit(appointment())))
    private fun eventOf(title: String = "Health appointment") = store.events.entries.single { it.value.title == title }

    @Test fun `events say nothing about health unless details are on, and never a reason or a note`() = runTest {
        val plain = entries(doses = true)
        assertEquals(setOf("Health appointment", "Health reminder", "Health check-in"), plain.map { it.event.title }.toSet())
        assertTrue(plain.all { it.event.place == null && it.event.text == null })
        val shown = entries(details = true).single { it.key == "a1" }
        assertEquals("Appointment: Dr Example", shown.event.title)
        assertEquals("Riverside Clinic, 12 Example Street", shown.event.place)
        assertTrue(shown.event.text!!.contains("Bring the home readings") && shown.event.text!!.contains("Do I still need this medicine?"))
        assertFalse(entries(details = true, doses = true).toString().let { it.contains("blood pressure", true) || it.contains("Examplol") || it.contains("blood test") })
        repo.put("a1", Body.Appointment(appointment()), Collection.SENSITIVE)
        assertNull("sensitive ones stay plain", entries(details = true).single { it.key == "a1" }.event.text)
    }

    @Test fun `alerts come a day and an hour before, day-only ones last all day, vague ones stay in the app`() = runTest {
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
        assertTrue(entries().none { it.key == "a1" })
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
        settings.setCalendarDoses(true)
        calendar().refresh()
        val before = store.events.values.toList().sortedBy { it.start }
        repo.versions["moved"] = repo.versions.remove("a1")!!.map { it.copy(envelope = it.envelope.copy(id = "moved")) }.toMutableList()
        calendar().refresh()
        assertEquals(before, store.events.values.toList().sortedBy { it.start })
        val shot = makeSnapshot(repo, now, zone, names = true, format)
        assertEquals(listOf("moved"), shot.appointments.map { it.id })
    }

    // Notifications

    private val notifications = shadowOf(app.getSystemService(NotificationManager::class.java))

    @Test fun `actions are on the lock screen too, without names`() = runTest {
        shadowOf(app).grantPermissions(Manifest.permission.POST_NOTIFICATIONS)
        settings.setDoseReminders(true)
        val reminders = Reminders(app, settings) { repo }
        val due = today.atTime(18, 0).atZone(zone).toInstant().toEpochMilli()
        reminders.save(listOf(Reminder(due, Reminder.Kind.DOSE)))
        reminders.fire(due)
        val shown = notifications.allNotifications.single()
        assertEquals(listOf("Take", "Skip", "Remind me later"), shown.publicVersion.actions.map { it.title.toString() })
        assertFalse(shown.publicVersion.toString().contains("Demozine"))
        val keys = shadowOf(shown.actions[0].actionIntent).savedIntent.getStringArrayExtra(Reminders.DOSE_KEYS)!!.map { DoseKey.decode(it)!! }
        assertEquals(listOf(dose("Demozine").key()), keys)
    }

    @Test fun `a reminder put off comes back once, and not for a dose logged meanwhile`() = runTest {
        shadowOf(app).grantPermissions(Manifest.permission.POST_NOTIFICATIONS)
        settings.setDoseReminders(true)
        val reminders = Reminders(app, settings) { repo }
        val due = today.atTime(18, 0).atZone(zone).toInstant().toEpochMilli()
        reminders.save(emptyList())
        reminders.put(Reminder.Kind.DOSE, due, due)
        reminders.put(Reminder.Kind.DOSE, due, due)
        val again = reminders.plan().single()
        assertEquals(due + Reminders.LATER_MS, again.at)
        assertEquals(again, Reminder.decode(again.encode()))
        reminders.fire(again.at)
        assertEquals(1, notifications.allNotifications.size)
        notifications.allNotifications.size.let { reminders.dismiss(Reminder.Kind.DOSE, due) }
        reminders.put(Reminder.Kind.DOSE, due, due)
        quick.tap(listOf(taken(dose("Demozine").key())))
        reminders.fire(again.at)
        assertTrue(notifications.allNotifications.isEmpty())
    }
}
