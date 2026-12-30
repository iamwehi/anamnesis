package app.anamnesis

import android.app.AlarmManager
import android.app.NotificationManager
import android.content.Intent
import androidx.core.content.getSystemService
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.work.testing.WorkManagerTestInitHelper
import app.anamnesis.data.AllergyList
import app.anamnesis.data.CardChoice
import app.anamnesis.data.CardLines
import app.anamnesis.data.Conflicts
import app.anamnesis.data.DayPlan
import app.anamnesis.data.DeviceList
import app.anamnesis.data.DoseAlert
import app.anamnesis.data.Field
import app.anamnesis.data.History
import app.anamnesis.data.Medicines
import app.anamnesis.data.RecordList
import app.anamnesis.data.ReminderPlan
import app.anamnesis.data.SlotNow
import app.anamnesis.system.KeepUpReceiver
import app.anamnesis.system.Outside
import app.anamnesis.system.ReminderReceiver
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Shadows.shadowOf
import org.robolectric.shadows.ShadowAlarmManager
import uniffi.hl_mobile.Failure

/** The real core with invented people: every answer that a page reads has the shape the page expects. */
@RunWith(AndroidJUnit4::class)
class ModelTest {
    private lateinit var test: TestApp
    private val model get() = test.model
    private val ann get() = model.people[0].id
    private val tom get() = model.people[1].id

    @Before fun start() {
        val app = androidx.test.core.app.ApplicationProvider.getApplicationContext<android.app.Application>()
        WorkManagerTestInitHelper.initializeTestWorkManager(app)
        shadowOf(app).grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
        test = TestApp(app).start()
        // In the hour after a dose of the sample, its late reminder is there already. It comes only once.
        app.getSystemService<NotificationManager>()!!.cancelAll()
    }

    @Test fun `every page can read what it shows`() = runBlocking {
        assertNull(model.problem)
        assertEquals(listOf("Ann Example", "Tom Example"), model.people.map { it.name })
        val day = model.get<DayPlan> { it.day(null) }
        assertEquals(2, day.people[0].slots.size)
        assertEquals("3", day.people[0].asNeeded[0].plan.maxPerDay)
        assertFalse(day.people.flatMap { it.slots }.any { "missed" in it.state.lowercase() })
        assertEquals("1000 IU", day.people[1].slots[0].dose)
        assertEquals(2, model.get<Medicines> { it.medicines(ann) }.plans.count { it.current })
        assertEquals("active", model.get<AllergyList> { it.allergies(ann) }.state)
        assertEquals("not_recorded" to "Not recorded", model.get<AllergyList> { it.allergies(tom) }.let { it.state to it.headline })
        assertTrue(model.get<DeviceList> { it.devices() }.devices.single().`this`)
        assertTrue(model.get<Conflicts> { it.conflicts(ann) }.conflicts.isEmpty())
        assertNull(model.get<DoseAlert?> { it.alert(ann, day.people[0].slots[0].slot.regimen) })
        val all = model.get<RecordList> { it.records(ann, emptyList(), true, 100u) }.records
        assertTrue(all.any { it.isPrivate })
        assertFalse(model.get<RecordList> { it.records(ann, emptyList(), false, 100u) }.records.any { it.isPrivate })
        for (one in all) assertTrue(model.get<History> { it.history(ann, one.id) }.history.isNotEmpty())
    }

    @Test fun `a dose is not added to one the user has not seen`(): Unit = runBlocking {
        val slot = model.get<DayPlan> { it.day(null) }.people[0].slots[0].slot
        suspend fun take() = model.write { it.take(ann, slot.medicine!!, slot.id, null, null, null, null, emptyList()) }
        take()
        assertThrows(Failure::class.java) { runBlocking { take() } }
        val now = model.get<SlotNow> { it.slot(ann, slot.id) }
        assertEquals(listOf("you") to listOf("50 mg"), now.authors to now.amounts)
        assertEquals("taken", now.slot?.state)
    }

    @Test fun `every form has only fields this app can edit`() {
        val known = setOf("text", "unit", "choice", "open", "bool", "whole", "decimal", "date", "partial_date", "time", "moment", "record", "list", "group", "schedule", "hidden")
        fun check(field: Field) { assertTrue(field.kind, field.kind in known); (field.fields + listOfNotNull(field.item)).forEach(::check) }
        assertTrue(model.book.groups.size > 4)
        (model.book.groups.flatMap { it.forms } + model.book.actions).flatMap { it.fields }.forEach(::check)
    }

    @Test fun `alarms name no medicine unless asked, and old ones go away`() = runBlocking {
        val alarms = shadowOf(test.app.getSystemService<AlarmManager>()!!)
        fun texts() = alarms.scheduledAlarms.map { shadowOf(it.operation).savedIntent }.filter { it.component?.className == ReminderReceiver::class.java.name }.mapNotNull { it.getStringExtra(Outside.TEXT) }
        val quiet = texts()
        assertTrue("${quiet.size}", quiet.isNotEmpty() && quiet.size <= 64)
        assertFalse(quiet.any { "Losartan" in it })
        test.settings.namesMedicines = true
        model.refresh()
        assertTrue(texts().any { "Losartan" in it })
        assertEquals("nothing twice", quiet.size, texts().size)
        for (one in listOf(ann, tom)) model.write { it.setReminders(one, false) }
        assertTrue("${texts()}", texts().isEmpty())
        test.settings.namesMedicines = false
    }

    @Test fun `without the permission alarms are inexact, and the app can say so`() = runBlocking {
        ShadowAlarmManager.setCanScheduleExactAlarms(false)
        assertFalse(test.outside.mayBeExact())
        model.refresh()
        val alarms = shadowOf(test.app.getSystemService<AlarmManager>()!!).scheduledAlarms
        assertTrue(alarms.isNotEmpty())
        ShadowAlarmManager.setCanScheduleExactAlarms(true)
    }

    @Test fun `plans are cut at 64 and the past is left out`() {
        val at = java.time.Instant.parse("2027-01-01T08:00:00Z")
        val plan = ReminderPlan((0 until 100).map { ReminderPlan.Item("$it", "p", "teal", at.plusSeconds(60L * it).toString(), "short", "long") }, ReminderPlan.End(at.plusSeconds(9999).toString(), "open"))
        val planned = Outside.planned(plan, false, at.toEpochMilli())
        assertEquals(64, planned.size)
        assertEquals("1", planned[0].id)
    }

    @Test fun `an alarm becomes a notification without opening anything`() {
        val notes = shadowOf(test.app.getSystemService<NotificationManager>()!!)
        ReminderReceiver().onReceive(test.app, Intent().putExtra(Outside.ID, "x").putExtra(Outside.TEXT, "Ann Example: 08:00"))
        assertEquals("Ann Example: 08:00", shadowOf(notes.allNotifications.single()).contentTitle)
    }

    @Test fun `the card holds only what was picked`() = runBlocking {
        assertNull(test.cards.shown)
        val lines = model.get<CardLines> { it.card(ann) }.lines
        val penicillin = lines.first { it.section == "allergies" }
        model.chooseCard(CardChoice(ann, lines = setOf(penicillin.id), onLockScreen = true))
        assertEquals(listOf(penicillin.text), test.cards.shown?.lines?.map { it.text })
        assertNull(test.cards.shown?.name)
        assertEquals(1, shadowOf(test.app.getSystemService<NotificationManager>()!!).allNotifications.size)
        model.erase()
        assertNull(test.cards.shown)
        assertNull(test.cards.choice)
        assertEquals(AppModel.Phase.Welcome, model.phase)
        assertTrue(shadowOf(test.app.getSystemService<NotificationManager>()!!).allNotifications.isEmpty())
    }

    @Test fun `a page that is closed does not cut off a write or a sign-in`() = runBlocking {
        val slot = model.get<DayPlan> { it.day(null) }.people[0].slots[0].slot
        val closed = launch(start = CoroutineStart.UNDISPATCHED) { model.write { coroutineContext.cancel(); it.take(ann, slot.medicine!!, slot.id, null, null, null, null, emptyList()) } }
        closed.join()
        assertEquals("taken", model.get<SlotNow> { it.slot(ann, slot.id) }.slot?.state)

        val other = TestApp(test.app).start(filled = false)
        assertEquals(AppModel.Phase.Welcome, other.model.phase)
        // Coming back to the app leaves the welcome pages alone.
        assertTrue(other.model.keepUp())
        assertEquals(AppModel.Phase.Welcome, other.model.phase)
        launch(start = CoroutineStart.UNDISPATCHED) { other.model.begin { coroutineContext.cancel(); it.create() } }.join()
        assertEquals(AppModel.Phase.Ready, other.model.phase)
    }

    @Test fun `a key from a creation that did not finish is not in the way`() = runBlocking {
        val other = TestApp(test.app)
        other.phone.place()
        other.keeper.save(ByteArray(64))
        other.model.start()
        assertTrue(other.model.begin { it.create() })
    }

    @Test fun `a late reminder comes once, and goes when the dose is logged`() = runBlocking {
        val notes = shadowOf(test.app.getSystemService<NotificationManager>()!!)
        val now = System.currentTimeMillis()
        fun at(minutes: Long) = java.time.Instant.ofEpochMilli(now - minutes * 60_000).toString()
        val late = ReminderPlan.Item("late", "p", "teal", at(20), "Ann: 08:00", "x")
        val old = ReminderPlan.Item("old", "p", "teal", at(300), "Ann: 03:00", "x")
        fun texts() = notes.allNotifications.map { shadowOf(it).contentTitle.toString() }
        test.outside.remind(ReminderPlan(emptyList(), due = listOf(late, old)), false, now)
        assertEquals(listOf("Ann: 08:00"), texts())
        test.app.getSystemService<NotificationManager>()!!.cancelAll()
        test.outside.remind(ReminderPlan(emptyList(), due = listOf(late, old)), false, now)
        assertEquals("the user put it away", emptyList<String>(), texts())
        test.outside.remindNow("next", "Ann: 09:00", "teal")
        test.outside.remind(ReminderPlan(emptyList()), false, now)
        assertEquals("logged elsewhere", emptyList<String>(), texts())
    }

    @Test fun `after the exact alarms are forbidden, one inexact alarm plans again`() = runBlocking {
        val again = shadowOf(test.app.getSystemService<AlarmManager>()!!).scheduledAlarms.filter { shadowOf(it.operation).savedIntent.action == KeepUpReceiver.AGAIN }
        assertEquals(1, again.size)
        assertFalse(again[0].isAllowWhileIdle && again[0].windowLengthMs == 0L)
    }

    @Test fun `a phone that cannot be cleared shows nothing outside all the same`() = runBlocking {
        val card = model.get<CardLines> { it.card(ann) }.lines[0]
        model.chooseCard(CardChoice(ann, lines = setOf(card.id), onLockScreen = true))
        test.keeper.fails = true
        model.erase()
        assertTrue("${model.phase}", model.phase is AppModel.Phase.Failed)
        assertNull(test.cards.shown)
        assertTrue(shadowOf(test.app.getSystemService<NotificationManager>()!!).allNotifications.isEmpty())
        test.keeper.fails = false
        model.erase()
        assertEquals(AppModel.Phase.Welcome, model.phase)
    }

    @Test fun `a recovery file counts only when it was read back`() = runBlocking {
        val file = model.load { it.newRecovery() }
        assertEquals(false, model.status?.backedUp)
        model.write { it.addRecovery(file) }
        assertEquals(true, model.status?.backedUp)
    }

    @Test fun `someone who may only log is offered only what they can save`() {
        val logger = model.people[0].copy(role = "logger")
        val offered = model.book.groups.flatMap { it.forms }.filter(logger::canAdd).map { it.type }
        assertTrue("${offered}", "SymptomObserved" in offered && "NoteAdded" in offered)
        assertFalse("DiagnosisRecorded" in offered || "RegimenStarted" in offered)
    }
}
