package app.anamnesis

import android.app.Activity
import android.content.pm.PackageManager
import androidx.activity.ComponentActivity
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.isToggleable
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.SemanticsNodeInteraction
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.hasClickAction
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onFirst
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.work.testing.WorkManagerTestInitHelper
import app.anamnesis.data.RecordList
import app.anamnesis.data.Shown
import app.anamnesis.data.read
import app.anamnesis.system.DocumentText
import app.anamnesis.system.Passkeys
import app.anamnesis.system.TextReader
import app.anamnesis.ui.AnamnesisTheme
import app.anamnesis.ui.LocalModel
import app.anamnesis.ui.LocalOutside
import app.anamnesis.ui.LocalPasskeys
import app.anamnesis.ui.LocalTextReader
import app.anamnesis.ui.Root
import com.github.takahirom.roborazzi.captureRoboImage
import kotlinx.coroutines.runBlocking
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** Walks through the app the way a person would, with the real core. `-Pscreenshots=FOLDER` keeps a picture of every page. */
@RunWith(AndroidJUnit4::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "w412dp-h915dp-xxhdpi")
open class ScreensTest {
    @get:Rule val ui = createAndroidComposeRule<ComponentActivity>()
    protected open val look = "light"

    @Before fun prepare() = WorkManagerTestInitHelper.initializeTestWorkManager(ui.activity)

    private fun show(filled: Boolean = true): TestApp {
        val test = TestApp(ui.activity.application).start(filled)
        ui.setContent {
            CompositionLocalProvider(LocalModel provides test.model, LocalOutside provides test.outside, LocalPasskeys provides NoPasskeys, LocalTextReader provides TextReader { DocumentText(it.decodeToString(), 2) }) { AnamnesisTheme { Root() } }
        }
        return test
    }
    private object NoPasskeys : Passkeys {
        override suspend fun create(activity: Activity, options: String) = error("not here")
        override suspend fun get(activity: Activity, options: String) = error("not here")
    }

    private fun SemanticsNodeInteraction.press() {
        if (runCatching { fetchSemanticsNode().config.contains(SemanticsActions.ScrollBy) }.getOrDefault(false)) return
        runCatching { performScrollTo() }
        performClick()
        ui.waitForIdle()
    }
    private fun tap(text: String) = ui.onAllNodes(hasText(text, substring = true) and hasClickAction()).onFirst().press()
    private fun press(tag: String) = ui.onNode(hasTestTag(tag)).press()
    private fun sees(text: String) = ui.onAllNodesWithText(text, substring = true).onFirst().run { runCatching { performScrollTo() }; assertIsDisplayed() }
    private fun back() { ui.onNodeWithContentDescription("Back").press() }
    private fun type(field: String, text: String) { ui.onNode(hasTestTag("field:$field") and hasSetTextAction()).run { runCatching { performScrollTo() }; performTextInput(text) }; ui.waitForIdle() }
    /** A picture, and no page may say that a dose was missed. */
    private fun snap(name: String) {
        assertTrue(ui.onAllNodes(hasText("missed", substring = true, ignoreCase = true)).fetchSemanticsNodes().isEmpty())
        val folder = System.getProperty("anamnesis.screenshots") ?: return
        ui.onAllNodes(isRoot()).onFirst().captureRoboImage("$folder/$look/$name.png")
    }

    @Test fun day() {
        show()
        sees("Ann Example"); sees("Losartan"); snap("today")
        tap("Vitamin D"); sees("For Tom Example"); snap("dose")
        press("take"); sees("Taken")
        tap("Vitamin D"); sees("Logged already"); sees("1000 IU"); sees("you"); sees("Log one more dose"); snap("dose-again")
    }

    @Test fun `the quick log asks for the person every time`() {
        show()
        press("log"); sees("For whom?"); snap("log-person")
        tap("Tom Example"); sees("For Tom Example"); snap("log-kind")
        press("SymptomObserved"); sees("For Tom Example"); type("Name", "Cough"); snap("log-form")
        press("save"); sees("Saved"); sees("Cough"); snap("log-saved")
        press("done"); press("log"); sees("For whom?")
    }

    @Test fun `another app gets only what the user turns on`() {
        val test = show()
        test.model.appLink = File("../../../tests-data/app-link.txt").readText().trim()
        ui.waitForIdle()
        sees("It calls itself “Pain diary”"); sees("Nobody has checked this name"); snap("connect-app")
        // Nobody is chosen in advance, and nothing private.
        ui.onNode(hasTestTag("connect")).assertIsNotEnabled()
        ui.onNode(isToggleable() and hasText("Symptoms", substring = true)).assertIsOn()
        for (off in listOf("Private entries", "written before", "may add")) ui.onNode(isToggleable() and hasText(off, substring = true)).assertIsOff()
        tap("Ann Example"); sees("Connect to Ann Example"); snap("connect-app-chosen")
        back(); assertTrue(test.model.appLink == null)
        test.model.appLink = "anamnesis://connect/AAAA"; ui.waitForIdle()
        sees("This is not the link of an app")
    }

    @Test fun `the chat saves only what gets a yes`() {
        val test = show()
        tap("People"); tap("Ann Example"); press("chat")
        sees("a verified enclave run by Tinfoil"); snap("chat-consent")
        press("chat-on"); sees("local emergency number"); snap("chat-empty")
        type("Message", "She has a headache since this morning, 6 of 10"); ui.onNodeWithContentDescription("Send").press()
        sees("Please check the card"); sees("Since this morning"); snap("chat-card")
        val before = runBlocking { test.model.get<RecordList> { it.records(test.model.people[0].id, listOf("SymptomObserved"), false, 9u) } }.records.size
        tap("Change"); type("Where on the body (optional)", "Left side"); snap("chat-change"); press("card-done"); sees("Left side")
        press("card-save"); sees("Saved")
        val after = runBlocking { test.model.get<RecordList> { it.records(test.model.people[0].id, listOf("SymptomObserved"), false, 9u) } }.records
        assertEquals(before + 1, after.size)
        assertEquals(null, test.model.problem)
        // The history is off, so leaving forgets the chat.
        back(); press("chat"); assertTrue(ui.onAllNodes(hasText("Left side", substring = true)).fetchSemanticsNodes().isEmpty())
        press("old-chats"); sees("Everyone who can read this record"); snap("chat-history")
        tap("Keep new chats"); back()
        type("Message", "Hello"); ui.onNodeWithContentDescription("Send").press(); sees("Please check the card")
        press("card-away"); sees("Not saved")
        press("old-chats"); sees("Hello"); snap("chat-kept")
        // Another tab ends the chat, and does not only hide it.
        back(); sees("Hello"); tap("Today"); tap("People"); press("chat")
        assertTrue(ui.onAllNodes(hasText("Hello", substring = true)).fetchSemanticsNodes().isEmpty())
    }

    @Test fun `today leads to a chat and a document`() {
        val test = show()
        press("ask"); sees("For whom?"); snap("ask-person")
        tap("Tom Example"); sees("a verified enclave run by Tinfoil"); press("chat-on"); sees("For Tom Example")
        // The question is not in the way back.
        back(); sees("Losartan")
        press("scan"); sees("For whom?")
        tap("Tom Example"); sees("For Tom Example"); sees("Take a picture"); snap("document")
        back(); sees("Losartan")
        val ann = test.model.people[0].id
        runBlocking { test.model.write { it.keepChats(ann, true); test.model.phone.openChat(it, ann).say(1u, "What does she take?") } }; ui.waitForIdle()
        tap("Chats"); sees("Tom Example"); sees("What does she take?"); sees("No chats are kept."); snap("chats")
        tap("What does she take?"); sees("Everyone who can read this record"); back()
        press("new-chat:Tom Example"); sees("For Tom Example")
        assertEquals(null, test.model.problem)
    }

    @Test fun `a document gives cards only after its text was seen`() {
        val test = show()
        val tom = test.model.people[1].id
        // The recognition itself needs a phone. Here the file is its own text.
        fun add(name: String, text: String) = runBlocking { read<Shown>(test.model.write { it.attach(tom, name, "image/jpeg", text.encodeToByteArray(), null) }) }
        add("empty.jpg", ""); add("lab.jpg", "Potassium   4.4 mmol/L"); ui.waitForIdle()
        fun results() = runBlocking { test.model.get<RecordList> { it.records(tom, listOf("TestResultRecorded"), false, 9u) } }.records.size
        tap("People"); tap("Tom Example"); tap("Timeline"); tap("lab.jpg"); snap("document-entry")
        press("read-document"); sees("a verified enclave run by Tinfoil"); press("chat-on")
        sees("For Tom Example"); sees("Only the text below is sent"); sees("Potassium   4.4 mmol/L"); sees("last 2 pages were not read"); snap("document-text")
        press("suggest"); sees("Suggest entries from “lab.jpg”."); sees("Read from “lab.jpg”"); snap("document-card")
        assertEquals(0, results())
        press("card-save"); sees("Saved"); assertEquals(1, results())
        back(); back(); tap("empty.jpg"); press("read-document"); sees("No text was found in “empty.jpg”")
        assertEquals(null, test.model.problem)
    }

    /** The recognition of text must not tell anyone that it was used. */
    @Test fun `nothing reports to Google`() {
        val info = ui.activity.packageManager.getPackageInfo(ui.activity.packageName, PackageManager.GET_SERVICES or PackageManager.GET_PROVIDERS)
        val names = info.services.orEmpty().map { it.name } + info.providers.orEmpty().map { it.name }
        assertTrue(names.any { "mlkit" in it })
        assertTrue(names.none { "TransportBackendDiscovery" in it || "MlKitInitProvider" in it })
    }

    @Test fun `with one person nobody is asked for`() {
        val test = show(filled = false)
        press("create"); press("create-local")
        runBlocking { test.model.write { it.addPerson("Me") } }; ui.waitForIdle()
        press("ask"); press("chat-on"); sees("For Me"); back()
        press("scan"); sees("For Me"); sees("Take a picture")
    }

    @Test fun record() {
        show()
        tap("People"); snap("people")
        tap("Ann Example"); sees("For Ann Example"); snap("person")
        tap("Allergies"); sees("Penicillin"); snap("allergies"); back()
        tap("Medicines"); sees("Losartan"); snap("medicines")
        tap("Losartan"); sees("Change the dose"); snap("plan"); back(); back()
        tap("Appointments"); sees("Follow-up"); snap("appointments"); back()
        tap("Timeline"); sees("Blood count"); snap("timeline")
        tap("Blood count"); sees("13.9"); snap("entry"); back(); back(); back()
        tap("Tom Example"); sees("Not recorded"); tap("Allergies"); sees("does not mean that there are none"); snap("allergies-unknown")
    }

    @Test fun `a visit leads to a test and back`() {
        show()
        tap("People"); tap("Ann Example"); press("add")
        press("VisitResultRecorded"); type("Summary", "Ear looked at"); press("save")
        sees("What else came out of the visit?"); snap("visit-saved")
        tap("Test result"); sees("For Ann Example"); snap("test-form")
    }

    @Test fun `a new medicine leads to its plan`() {
        val test = show()
        tap("People"); tap("Tom Example"); tap("Medicines"); press("add-medicine")
        type("Name", "Paracetamol"); press("save"); sees("When is it taken?")
        tap("Medicine plan"); type("Amount", "500"); type("Unit", "mg"); snap("plan-form")
        tap("How often"); tap("Every day"); press("save"); sees("Saved"); press("done")
        sees("500 mg, daily at 08:00")
        assertEquals(null, test.model.problem)
    }

    @Test fun `a correction keeps the rest`() {
        show()
        tap("People"); tap("Ann Example"); tap("Headache"); press("correct")
        type("Note (optional)", "Since lunch"); press("save"); sees("Since lunch"); sees("History")
    }

    @Test fun settings() {
        show()
        tap("Settings"); snap("settings")
        tap("Backup and recovery"); sees("Not backed up"); snap("backup"); back()
        tap("Devices"); sees("This phone"); snap("devices"); back()
        tap("Emergency card"); sees("Anyone who holds this phone"); tap("Ann Example"); sees("Penicillin"); snap("card"); back()
        tap("Reminders"); sees("Tom Example"); snap("reminders"); back()
        tap("Account and server"); snap("account"); back()
        tap("App lock"); snap("lock")
    }

    @Test fun `the first start`() {
        val test = show(filled = false)
        sees("Health records for you"); snap("welcome")
        press("create"); sees("Nobody can reset this"); snap("welcome-create")
        press("create-local"); sees("Who is this record for?"); snap("welcome-first-person")
        // Robolectric never comes to rest with a text field in a dialog; `e2e/run.py` uses it on an emulator.
        kotlinx.coroutines.runBlocking { test.model.write { it.addPerson("Me") } }; ui.waitForIdle()
        sees("No doses are planned."); sees("Not backed up")
    }
}

@Config(qualifiers = "w412dp-h915dp-night-xxhdpi")
class DarkScreensTest : ScreensTest() { override val look = "dark" }
@Config(qualifiers = "w360dp-h740dp-xxhdpi", fontScale = 2f)
class LargestScreensTest : ScreensTest() { override val look = "largest" }
