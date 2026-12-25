package app.anamnesis

import android.app.Application
import android.content.Intent
import androidx.activity.ComponentActivity
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.test.hasScrollToNodeAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onFirst
import androidx.compose.ui.test.onLast
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollToNode
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.click
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.anamnesis.data.AppSettings
import app.anamnesis.data.Box
import app.anamnesis.data.Daily
import app.anamnesis.data.daily
import app.anamnesis.health.HealthApp
import app.anamnesis.health.HealthImport
import app.anamnesis.health.HealthImport.Problem
import app.anamnesis.health.HealthStore
import app.anamnesis.health.Reading
import app.anamnesis.text.Format
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalHealth
import app.anamnesis.ui.LocalSettings
import app.anamnesis.ui.Main
import app.anamnesis.ui.kit.AnamnesisTheme
import app.anamnesis.ui.kit.marks
import app.anamnesis.ui.screens.Group
import app.anamnesis.ui.screens.GroupModel
import app.anamnesis.ui.screens.RecordsModel
import com.github.takahirom.roborazzi.captureRoboImage
import java.time.Duration
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.ZoneOffset
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import uniffi.anamnesis_core.Body
import uniffi.anamnesis_core.RecordKind
import uniffi.anamnesis_ffi.ImportMetric
import uniffi.anamnesis_ffi.Importer
import uniffi.anamnesis_ffi.SessionState

@RunWith(AndroidJUnit4::class)
class HealthImportTest {
    @get:Rule val main = MainThreadRule()
    private val app: Application = ApplicationProvider.getApplicationContext()
    private val settings = AppSettings(app)
    private val repo = FakeRepository(now = { noon })
    private val store = FakeHealthStore()
    private val secure = FakeSecureStore()
    private var now = noon
    private var here: ZoneId = zone
    /** Also stands for the app after a restart: it knows only what was stored. */
    private fun import() = HealthImport(settings, Box(secure), store, { repo }, { now }, { here })
    private val health = import()
    private fun ago(days: Long) = today.minusDays(days)
    private fun later(hours: Long) { now += Duration.ofHours(hours) }
    private suspend fun values(daily: Daily) = repo.daily()[daily].orEmpty().mapValues { it.value.value.value }
    private fun from(metric: ImportMetric) = store.reads.last { it.first == metric }.second.start

    @Before fun fresh() { settings.clearPersonal(); store.given += ImportMetric.entries }

    @Test fun `nothing is read before it is turned on`() = runTest {
        store.fill(today)
        health.update()
        assertTrue(store.reads.isEmpty())
        assertNull(repo.importer)
    }

    @Test fun `the first import saves finished days of the last thirty and says when`() = runTest {
        store.steps += mapOf(today to 10L, ago(1) to 5000L, ago(29) to 7000L, ago(30) to 9000L, ago(2) to 0L)
        health.start()
        assertEquals("today is not over, zero is not a value", mapOf(ago(1) to "5000", ago(29) to "7000"), values(Daily.STEPS))
        assertEquals(ago(29), from(ImportMetric.STEPS))
        assertEquals(HealthImport.Status(noon.toEpochMilli(), null), health.status.value)
        assertTrue(settings.health.value)
    }

    @Test fun `a night belongs to the day it ends, from six in the evening`() = runTest {
        store.sleep += mapOf(today to 400L, ago(1) to 420L)
        health.start()
        assertEquals(mapOf(ago(1) to "420"), values(Daily.SLEEP))
        now = today.atTime(18, 0).atZone(zone).toInstant()
        health.update()
        assertEquals(mapOf(ago(1) to "420", today to "400"), values(Daily.SLEEP))
    }

    @Test fun `later imports run once an hour and read a week back for late days`() = runTest {
        store.steps[ago(1)] = 5000
        health.start()
        store.steps[ago(6)] = 6000
        import().update()
        assertEquals("too early", 1, values(Daily.STEPS).size)
        later(1)
        import().update()
        assertEquals(ago(8), from(ImportMetric.STEPS))
        assertEquals(mapOf(ago(1) to "5000", ago(6) to "6000"), values(Daily.STEPS))
        assertEquals("the watch had nothing to say so far", ago(29), from(ImportMetric.SLEEP))
    }

    @Test fun `nothing before the thirty days is asked for`() = runTest {
        store.steps[ago(28)] = 5000
        health.start()
        later(2)
        health.update()
        assertEquals(ago(29), from(ImportMetric.STEPS))
    }

    @Test fun `the resting pulse comes from one app and stays with it`() = runTest {
        fun beat(app: String, day: Long, value: Double) { store.pulse += Reading(app, FakeHealthStore.at(ago(day), 6), null, value) }
        beat("watch", 1, 60.0); beat("watch", 1, 65.0); beat("watch", 2, 58.0); beat("ring", 1, 40.0)
        health.start()
        assertEquals(mapOf(ago(1) to "63", ago(2) to "58"), values(Daily.PULSE))
        val summary = (repo.daily().getValue(Daily.PULSE).getValue(ago(1)).record.body as Body.DailySummary).value
        assertEquals("60" to "65", summary.minimum!!.value to summary.maximum!!.value)
        (3L..9L).forEach { beat("ring", it, 41.0) }
        later(1)
        import().update()
        assertEquals("the ring now has more days, but the watch still has values", setOf(ago(1), ago(2)), values(Daily.PULSE).keys)
        store.pulse.removeAll { it.app == "watch" }
        later(1)
        import().update()
        assertEquals("41", values(Daily.PULSE)[ago(3)])
    }

    @Test fun `the first weight of the day counts, at the clock where it was measured`() = runTest {
        here = ZoneId.of("America/New_York")
        val day = LocalDate.of(2026, 6, 10)
        now = Instant.parse("2026-06-12T12:00:00Z")
        val berlin = ZoneOffset.ofHours(2)
        store.weight += Reading("scale", Instant.parse("2026-06-10T18:00:00Z"), berlin, 73.0)
        store.weight += Reading("scale", Instant.parse("2026-06-09T22:30:00Z"), berlin, 72.5747792)
        store.weight += Reading("scale", Instant.parse("2026-06-11T11:00:00Z"), ZoneOffset.ofHours(-4), 70.0)
        health.start()
        assertEquals(mapOf(day to "72.57", day.plusDays(1) to "70"), values(Daily.WEIGHT))
        fun at(d: LocalDate) = runCatching { repo.versions.values.map { it.last().body }.filterIsInstance<Body.Measurement>().map { it.value.happenedAt }.first { it.start!!.startsWith(d.toString()) } }.getOrThrow()
        assertEquals("2026-06-10T00:30" to "Etc/GMT-2", at(day).start to at(day).timeZone)
        assertEquals("2026-06-11T07:00" to "America/New_York", at(day.plusDays(1)).start to at(day.plusDays(1)).timeZone)
    }

    @Test fun `only what was allowed is read`() = runTest {
        store.fill(today); store.given.clear(); store.given += ImportMetric.WEIGHT
        health.start()
        assertEquals(setOf(ImportMetric.WEIGHT), store.reads.map { it.first }.toSet())
        assertEquals(setOf(Daily.WEIGHT), repo.daily().keys)
        assertNotNull(health.status.value.lastDone)
    }

    @Test fun `lost access is said, and given again it starts anew`() = runTest {
        store.fill(today)
        health.start()
        store.given.clear()
        import().run { update(); assertEquals(Problem.NO_ACCESS, status.value.problem) }
        assertEquals("nothing goes", true, repo.daily().isNotEmpty())
        store.given += ImportMetric.STEPS
        val again = import()
        again.update()
        assertNull("at once, not after an hour", again.status.value.problem)
        assertEquals(ImportMetric.STEPS, store.reads.last().first)
    }

    @Test fun `access lost halfway keeps the rest and does not claim to be up to date`() = runTest {
        store.fill(today)
        store.failures[ImportMetric.SLEEP] = SecurityException()
        health.start()
        assertEquals(setOf(Daily.STEPS, Daily.PULSE, Daily.WEIGHT), repo.daily().keys)
        assertNull(health.status.value.lastDone)
    }

    @Test fun `a busy store keeps what was saved and goes on at the next opening`() = runTest {
        store.fill(today)
        store.failures[ImportMetric.RESTING_HEART_RATE] = IllegalStateException("quota")
        health.start()
        assertEquals(setOf(Daily.STEPS, Daily.SLEEP), repo.daily().keys)
        assertNull(health.status.value.lastDone)
        store.failures.clear()
        later(1)
        import().run { update(); assertNotNull(status.value.lastDone) }
        assertEquals(Daily.entries.toSet(), repo.daily().keys)
    }

    @Test fun `when another phone imports this one stops until the person decides`() = runTest {
        store.fill(today)
        health.start()
        val done = repo.imports
        repo.importer = Importer("other", false)
        later(1)
        health.update()
        assertEquals(Problem.OTHER_PHONE, health.status.value.problem)
        // Also right after a restart, not only once an hour.
        import().run { update(); assertEquals(Problem.OTHER_PHONE, status.value.problem) }
        assertEquals(done, repo.imports)
        health.start()
        assertNull(health.status.value.problem)
        assertEquals(true, repo.importer?.isThisDevice)
    }

    @Test fun `after signing in again it asks`() = runTest {
        store.fill(today)
        health.start()
        repo.importer = null
        later(1)
        health.update()
        assertEquals(Problem.ASK_AGAIN, health.status.value.problem)
        assertNull("nobody took over by themselves", repo.importer)
    }

    @Test fun `with nothing to import yet, no other phone is pushed aside`() = runTest {
        repo.importer = Importer("other", false)
        health.start()
        assertEquals("other", repo.importer?.id)
        assertEquals("nothing came, and that is said", Problem.NOTHING_YET, health.status.value.problem)
        store.steps[ago(1)] = 4000
        import().run { update(); assertNull(status.value.problem) }
        assertEquals("the choice was kept", true, repo.importer?.isThisDevice)
        assertEquals(1, values(Daily.STEPS).size)
    }

    @Test fun `turned off or signed out, nothing is read and nothing stays behind`() = runTest {
        store.fill(today)
        health.start()
        val saved = repo.daily().keys
        health.stop()
        store.reads.clear()
        later(5)
        health.update()
        assertTrue(store.reads.isEmpty())
        assertEquals("the values stay", saved, repo.daily().keys)
        assertNull(Box(secure).read("health"))
        health.start()
        store.reads.clear()
        repo.session = SessionState.ACCESS_ENDED
        later(5)
        health.update()
        assertTrue(store.reads.isEmpty())
        settings.clearPersonal()
        assertFalse(settings.health.value)
    }

    @Test fun `a missing Health Connect is said`() = runTest {
        store.there = HealthStore.Presence.NEEDS_APP
        health.start()
        assertEquals(Problem.NEEDS_APP, health.status.value.problem)
    }

    @Test fun `imported weights do not bury the results`() = runTest {
        store.fill(today)
        health.start()
        assertTrue(repo.list(RecordKind.MEASUREMENT).isNotEmpty())
        val data = RecordsModel(repo).ready()
        assertEquals(listOf(Group.ALLERGIES), data.lines.map { it.group })
        assertEquals(Daily.entries, data.daily)
        assertTrue(GroupModel(repo, Group.RESULTS).ready().records.isEmpty())
    }

    @Test fun `values read like words`() {
        val format = Format(app, zone)
        fun of(metric: String, value: String, unit: String) = format.daily(metric, uniffi.anamnesis_core.Quantity(value, unit, null))
        assertEquals("7 h 11 min", of("sleep", "431", "min"))
        assertEquals("12,345", of("steps", "12345", "steps"))
        assertEquals("58 per minute", of("resting_heart_rate", "58", "/min"))
        assertEquals("72.4 kg", of("weight", "72.4", "kg"))
        assertEquals("3 cups", of("something_new", "3", "cups"))
    }

    @Test fun `the marks of a chart hold every value`() {
        assertEquals(listOf(0.0, 5000.0, 10000.0), marks(3100.0, 9900.0, fromZero = true))
        assertEquals(listOf(0.0, 240.0, 480.0), marks(300.0, 430.0, fromZero = true, inMinutes = true))
        assertEquals(listOf(72.0, 73.0, 74.0), marks(72.4, 73.8, fromZero = false))
        assertEquals(listOf(70.0, 71.0, 72.0), marks(70.0, 70.0, fromZero = false))
        for (low in 40..60 step 3) for (high in low..low + 50 step 7) marks(low.toDouble(), high.toDouble(), false).let { assertTrue("$low $high $it", it.first() <= low && it.last() >= high) }
    }
}

@RunWith(AndroidJUnit4::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "w412dp-h915dp-xxhdpi")
class HealthScreensTest {
    @get:Rule val ui = createAndroidComposeRule<ComponentActivity>()
    private val repo = filled()
    private val store = FakeHealthStore().fill(today)
    private val settings by lazy { AppSettings(ui.activity).apply { clearPersonal() } }
    private val health by lazy { HealthImport(settings, Box(FakeSecureStore()), store, { repo }, { noon }) }

    private fun open(route: String) = ui.setContent {
        CompositionLocalProvider(LocalBackend provides fakeBackend(repo), LocalSettings provides settings, LocalHealth provides health) { AnamnesisTheme { Main(repo, route) } }
    }
    private fun waitFor(text: String) = ui.waitUntil("shows \"$text\"", 5_000) { ui.onAllNodesWithText(text, substring = true).fetchSemanticsNodes().isNotEmpty() }
    private fun list(text: String) = ui.onAllNodes(hasScrollToNodeAction()).onLast().performScrollToNode(hasText(text, substring = true))
    private fun tap(text: String) { waitFor(text); ui.onAllNodesWithText(text, substring = true).onLast().performClick() }
    private fun picture(name: String) { ui.waitForIdle(); System.getProperty("anamnesis.screenshots")?.let { ui.onAllNodes(isRoot()).onLast().captureRoboImage("$it/$name.png") } }

    @Test fun `turning it on says what is read and who will see it, then imports`() {
        open("settings")
        waitFor("Settings")
        list("Health Connect")
        picture("health-off")
        tap("Health Connect")
        waitFor("keeps one value a day")
        waitFor("These AI agents will see them too: Desk assistant")
        ui.onNodeWithText("Trial assistant", substring = true).assertDoesNotExist()
        assertFalse("nothing before the choice", settings.health.value)
        picture("health-explained")
        list("Continue")
        tap("Continue")
        waitFor("Settings")
        list("Health Connect")
        waitFor("Last updated")
        assertTrue(settings.health.value)
        picture("health-on")
    }

    @Test fun `sharing nothing leaves it off and says how to go on`() {
        store.willGive = emptySet()
        open("health")
        waitFor("Continue")
        list("Continue")
        tap("Continue")
        waitFor("Nothing is shared yet")
        assertFalse(settings.health.value)
    }

    @Test fun `an empty import says so and shows how to share from the apps on this phone`() {
        store.steps.clear(); store.sleep.clear(); store.pulse.clear(); store.weight.clear()
        store.given += ImportMetric.entries
        store.installed = mapOf(HealthApp.SAMSUNG to Intent("samsung.example"))
        kotlinx.coroutines.runBlocking { health.start() }
        open("daily")
        waitFor("no finished day with values yet")
        tap("Show how")
        waitFor("open Settings, then Health Connect")
        picture("health-samsung")
        ui.onNodeWithText("Google Health", substring = true).assertDoesNotExist()
        tap("Open Samsung Health")
        assertEquals("samsung.example", shadowOf(ui.activity).nextStartedActivity.action)
    }

    @Test fun `another phone is named before it is replaced`() {
        repo.importer = Importer("other", false)
        open("health")
        waitFor("If you go on, this phone does it instead")
        list("Import on this phone")
        waitFor("Import on this phone")
        assertEquals("other", repo.importer?.id)
    }

    @Test fun `where Health Connect is not possible there is no entry`() {
        store.there = HealthStore.Presence.NONE
        open("settings")
        waitFor("Add a passkey")
        ui.onNodeWithText("Health Connect").assertDoesNotExist()
        runCatching { list("Health Connect") }.let { assertTrue("must not be in the list", it.isFailure) }
    }

    @Test fun `the charts show a day, and a gap as a gap`() {
        store.given += ImportMetric.entries
        kotlinx.coroutines.runBlocking { health.start() }
        open("records")
        waitFor("Search your records")
        list("Steps, Sleep, Resting pulse, Weight")
        tap("Steps, Sleep, Resting pulse, Weight")
        waitFor("26 of 30 days")
        picture("daily")
        val chart = ui.onNodeWithContentDescription("Chart of Steps by day", substring = true)
        chart.performTouchInput { click(centerRight.copy(x = width - 2f)) }
        waitFor("No value")
        chart.performTouchInput { click(centerRight.copy(x = width - (width * 0.045f))) }
        waitFor("Open this day")
        tap("Open this day")
        waitFor("In total")
        waitFor("%,d".format(java.util.Locale.US, store.steps.getValue(today.minusDays(1)))) // Yesterday: the chart ends with today, which is not over.
    }

    @Test @Config(fontScale = 2f) fun `picture daily large text`() = charts("daily-large")
    @Test @Config(qualifiers = "+night") fun `picture daily dark`() = charts("daily-dark")
    private fun charts(name: String) {
        store.given += ImportMetric.entries
        kotlinx.coroutines.runBlocking { health.start() }
        open("daily")
        waitFor("Tap a day")
        picture(name)
        list("Weight")
        waitFor("Latest")
        picture("$name-end")
    }

    @Test fun `a problem is said above the charts too`() {
        store.given += ImportMetric.entries
        kotlinx.coroutines.runBlocking { health.start(); repo.importer = null; store.given.clear(); health.update() }
        open("daily")
        waitFor("may no longer read Health Connect")
        tap("Allow again")
        waitFor("keeps one value a day")
    }
}
