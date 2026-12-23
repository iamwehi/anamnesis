package app.anamnesis

import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.hasScrollToNodeAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onFirst
import androidx.compose.ui.test.onLast
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performScrollToNode
import androidx.compose.ui.test.performTextInput
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.anamnesis.data.AppSettings
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalSettings
import app.anamnesis.ui.Main
import app.anamnesis.ui.Root
import app.anamnesis.ui.kit.AnamnesisTheme
import com.github.takahirom.roborazzi.captureRoboImage
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import app.anamnesis.data.id
import kotlinx.coroutines.runBlocking
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import uniffi.anamnesis_ffi.Reviewed
import uniffi.anamnesis_ffi.SessionState

@RunWith(AndroidJUnit4::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "w412dp-h915dp-xxhdpi")
class ScreensTest {
    @get:Rule val ui = createAndroidComposeRule<ComponentActivity>()
    private val repo = filled()

    private fun open(route: String = "today") = ui.setContent {
        CompositionLocalProvider(LocalBackend provides fakeBackend(repo), LocalSettings provides AppSettings(ui.activity)) { AnamnesisTheme { Main(repo, route) } }
    }
    private fun openRoot(with: FakeRepository) {
        val backend = fakeBackend(with)
        ui.setContent { CompositionLocalProvider(LocalBackend provides backend, LocalSettings provides AppSettings(ui.activity)) { AnamnesisTheme { Root() } } }
    }
    private fun waitFor(text: String) = ui.waitUntil("shows \"$text\"", 5_000) { ui.onAllNodesWithText(text, substring = true).fetchSemanticsNodes().isNotEmpty() }
    private fun list(text: String) = ui.onAllNodes(hasScrollToNodeAction()).onFirst().performScrollToNode(hasText(text, substring = true))
    private val secured get() = ui.activity.window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE

    @Test fun `a dose can be taken from today`() {
        open()
        waitFor("Examplol")
        ui.onNodeWithContentDescription("Mark Examplol as taken").performClick()
        ui.waitUntil(5_000) { repo.lastDrafts.isNotEmpty() }
        waitFor("Taken")
    }

    @Test fun `the history says why the dose changed`() {
        open("course/c1")
        waitFor("Taking now")
        list("Side effect")
        ui.onAllNodesWithText("Dose lowered", substring = true).onFirst().assertExists()
        ui.onAllNodesWithText("Decided by: Dr Example").onFirst().assertExists()
    }

    @Test fun `a missing dose is called unknown`() {
        open("course/c2")
        waitFor("Dose unknown")
    }

    @Test fun `none known and never asked look different`() {
        open("health")
        waitFor("Samplicillin")
        ui.onNodeWithText("Asthma (ruled out)", substring = true).assertExists()
        list("No known procedures")
        ui.onNodeWithText("No known procedures").assertIsDisplayed()
        list("Never asked")
    }

    @Test fun `notes on suggestions are shown`() {
        open("review?document=doc")
        waitFor("Compare each")
        // The pages of the original scroll too, so take the last list.
        ui.onAllNodes(hasScrollToNodeAction()).onLast().performScrollToNode(hasText("Breakfast and dinner were filled in", substring = true))
        ui.onNodeWithText("Please check").assertExists()
    }

    @Test fun `an agent's note carries its name`() {
        val note = "The unit on the report is mmol/L and it was taken fasting."
        open("review")
        ui.onAllNodes(hasScrollToNodeAction()).onLast().performScrollToNode(hasText(note))
        ui.onNodeWithText("Note from Desk assistant").assertExists()
    }

    @Test fun `an accepted agent's note keeps its name`() {
        val waiting = repo.waiting.first { it.authorIsAgent }.proposed
        runBlocking { repo.accept(Reviewed(waiting.id, waiting.envelope.versionId, null)) }
        open("record/lab")
        waitFor("mmol/L")
        list("Note from Desk assistant")
    }

    @Test fun `an unanswered question says so`() {
        open("ask")
        waitFor("Your question")
        ui.onNodeWithText("Your question").performTextInput("What is the weather?")
        ui.onNodeWithText("Ask").performScrollTo().performClick()
        waitFor("Your records do not answer this")
        ui.onNodeWithText("Based on these records").assertDoesNotExist()
    }

    @Test fun `recovery words are hidden from screenshots and must be typed back`() {
        openRoot(FakeRepository(SessionState.NO_ACCOUNT))
        waitFor("Create an account")
        ui.onNodeWithText("Create an account").performScrollTo().performClick()
        assertEquals(0, secured)
        ui.onNodeWithText("Create a passkey").performScrollTo().performClick()
        waitFor("1. amber")
        assertNotEquals(0, secured)
        ui.onNodeWithText("I have written them down").performScrollTo().performClick()
        waitFor("Check your words")
        assertNotEquals(0, secured)
        ui.onNodeWithText("Finish").assertIsNotEnabled()
        FakeRepository.WORDS.split(' ').forEachIndexed { i, word ->
            if (ui.onAllNodesWithText("Word ${i + 1}").fetchSemanticsNodes().isNotEmpty()) ui.onNodeWithText("Word ${i + 1}").performTextInput(word)
        }
        ui.onNodeWithText("Finish").performScrollTo().performClick()
        waitFor("Medicines")
        assertEquals("cleared afterwards", 0, secured)
    }

    @Test fun `deleting the account needs the word typed`() {
        open("delete-account")
        waitFor("Only your recovery words can undo this")
        ui.onNodeWithText("Delete my account").performScrollTo().assertIsNotEnabled()
        ui.onNodeWithText("Type DELETE to confirm").performTextInput("DELETE")
        ui.onNodeWithText("Delete my account").performScrollTo().assertIsEnabled().performClick()
        ui.waitUntil(5_000) { repo.session == SessionState.CLOSING }
    }

    @Test fun `revoking a device warns about theft`() {
        open("access")
        waitFor("Living room tablet")
        ui.onAllNodesWithText("Revoke").onFirst().performClick()
        waitFor("Revoke Living room tablet?")
        ui.onAllNodesWithText("Revoke").onLast().performClick()
        waitFor("Replace them with your recovery words.")
    }

    @Test fun `an agent is given the six words`() {
        open("approve")
        waitFor("Or type the code")
        ui.onNodeWithText("Or type the code").performScrollTo().performTextInput("7Q4K-2MXD-9TRA-HW3P")
        ui.onNodeWithText("Continue").performScrollTo().performClick()
        waitFor("Let in an AI agent?")
        ui.onNodeWithText("Approve").performScrollTo().performClick()
        waitFor("Give these six words to the agent")
        ui.onNodeWithText(FakeRepository.FINGERPRINT).assertExists()
    }

    @Test fun `an ended agent is listed without a revoke button`() {
        open("access")
        waitFor("Trial assistant")
        ui.onNodeWithText("Access ended").assertExists()
        assertEquals("the tablet and the working agent", 2, ui.onAllNodesWithText("Revoke").fetchSemanticsNodes().size)
    }

    @Test fun `screen readers can name the floating button`() {
        open("access")
        waitFor("Trial assistant")
        ui.onNodeWithContentDescription("Add a device or agent").assertExists()
    }

    private fun tap(text: String) = ui.onNodeWithText(text).performScrollTo().performClick()

    @Test fun `new recovery words come with a new account and never as help after a theft`() {
        openRoot(repo)
        waitFor("Examplol")
        ui.onNodeWithContentDescription("More options").performClick()
        ui.onNodeWithText("Settings").performClick()
        list("Get new recovery words")
        ui.onNodeWithText("Get new recovery words").performClick()
        waitFor("the app makes a new account")
        ui.onNodeWithText("Do not use this after a theft.", substring = true).assertExists()
    }

    @Test fun `a stolen device is locked out from the settings`() {
        openRoot(repo)
        waitFor("Examplol")
        ui.onNodeWithContentDescription("More options").performClick()
        ui.onNodeWithText("Settings").performClick()
        list("Lost or stolen device")
        ui.onNodeWithText("Lost or stolen device").performClick()
        waitFor("may already have copied everything")
        tap("Continue")
        ui.onNodeWithText("Recovery words").performTextInput(FakeRepository.WORDS)
        assertNotEquals("the words stay out of screenshots", 0, secured)
        tap("Lock my account")
        waitFor("Keep both papers")
        tap("I have written them down")
        waitFor("Type these words")
        FakeRepository.NEW_WORDS.split(' ').forEachIndexed { i, word ->
            if (ui.onAllNodesWithText("Word ${i + 1}").fetchSemanticsNodes().isNotEmpty()) ui.onNodeWithText("Word ${i + 1}").performTextInput(word)
        }
        tap("Finish")
        waitFor("Destroy the paper with the old words")
        tap("I have destroyed the old words")
        waitFor("Living room tablet")
        ui.onNodeWithText("Desk assistant").assertExists()
        tap("Continue, connect them later")
        waitFor("password manager may still send passkeys")
        assertEquals("no passkey is offered before that", 0, ui.onAllNodesWithText("Add a passkey").fetchSemanticsNodes().size)
        tap("I have removed it")
        waitFor("Add one only if")
        tap("Not now")
        tap("Not now")
        waitFor("Some devices or agents are not connected yet.")
    }

    @Test fun `an account that is being deleted says when, and the records stay readable`() {
        runBlocking { repo.deleteAccount() }
        openRoot(repo)
        waitFor("It will be erased on")
        ui.onNodeWithText("Keep my account").assertExists()
        ui.onNodeWithText("This wasn’t me").assertExists()
        tap("See my records")
        waitFor("Examplol")
        ui.onNodeWithText("Your account is being deleted").performClick()
        waitFor("It will be erased on")
    }

    @Test fun `every ended session has a page and a way back`() {
        val with = repo
        with.session = SessionState.ACCESS_ENDED
        openRoot(with)
        waitFor("This device no longer has access")
        listOf(SessionState.LOG_CHANGED to "do not match", SessionState.FROZEN to "Replace the keys", SessionState.CLOSING to "is being deleted", SessionState.ACCESS_ENDED to "Connect with my other device").forEach { (state, text) ->
            with.session = state
            with.changed()
            waitFor(text)
        }
        assertEquals("nothing was erased", true, with.versions.isNotEmpty())
    }

    @Test fun `the reminder leads to checking all words`() {
        repo.wordsDue = true
        open()
        waitFor("Do you still have your recovery words?")
        ui.onNodeWithText("Check them").performClick()
        waitFor("Get your paper")
        ui.onNodeWithText("I can’t find them").assertExists()
        ui.onNodeWithText("Recovery words").performTextInput(FakeRepository.WORDS)
        tap("Check them")
        waitFor("Your words are right.")
    }

    @Test fun `removing the last passkey warns first`() {
        open("passkeys")
        waitFor("My phone")
        ui.onNodeWithText("Remove").performClick()
        waitFor("This is your last passkey.")
        assertEquals("nothing happens before the answer", 1, repo.keys.size)
        ui.onAllNodesWithText("Remove").onLast().performClick()
        waitFor("This account has no passkey.")
        assertTrue(repo.keys.isEmpty())
    }

    @Test fun `every page opens`() {
        val pages = mapOf(
            "medicines" to "Taking now", "symptoms" to "Dizziness", "care" to "Follow-up", "record/a1" to "Record the visit", "new/ALLERGY" to "Substance", "new/INTAKE?about=c1" to "Amount taken",
            "edit/lab" to "Potassium", "add-medicine" to "Strength", "change-medicine/c1?change=STOP" to "It is not advice", "symptom/dizzy" to "Days logged", "section/VACCINATION" to "Your answer",
            "documents" to "Prescription from", "add-document" to "Take a photo", "document/doc" to "Details", "review?document=doc" to "Compare each", "review" to "Compare each",
            "ask" to "Your question", "prepare?appointment=a1" to "Write the summary", "search" to "Search your records", "summary" to "Samplicillin", "conflicts" to "The other device",
            "sync" to "Sync now", "passkeys" to "My phone", "approve" to "Or type the code", "check-words" to "Get your paper", "changes" to "No device was removed", "calendar-changes" to "Nothing to decide", "settings" to "Reminders",
        )
        var page by mutableStateOf("today")
        ui.setContent {
            CompositionLocalProvider(LocalBackend provides fakeBackend(repo), LocalSettings provides AppSettings(ui.activity)) { AnamnesisTheme { key(page) { Main(repo, page) } } }
        }
        pages.forEach { (route, text) ->
            page = route
            waitFor(text)
        }
    }

    // Pictures for looking at the design. Only with -Pscreenshots=<folder>.
    private fun picture(name: String, route: String, wait: String) {
        val folder = System.getProperty("anamnesis.screenshots")
        assumeTrue(folder != null)
        open(route)
        waitFor(wait)
        ui.waitForIdle()
        ui.onRoot().captureRoboImage("$folder/$name.png")
    }
    @Test fun `picture today`() = picture("today", "today", "Examplol")
    @Test @Config(qualifiers = "+night") fun `picture today dark`() = picture("today-dark", "today", "Examplol")
    @Test @Config(fontScale = 2f) fun `picture today large text`() = picture("today-large", "today", "Examplol")
    @Test @Config(qualifiers = "w1280dp-h800dp-mdpi") fun `picture review tablet`() = picture("review-tablet", "review?document=doc", "Compare each")
    @Test fun `picture medicines`() = picture("medicines", "medicines", "Taking now")
    @Test fun `picture course`() = picture("course", "course/c1", "Taking now")
    @Test fun `picture symptom`() = picture("symptom", "symptom/dizzy", "Days logged")
    @Test fun `picture health`() = picture("health", "health", "Samplicillin")
    @Test fun `picture review`() = picture("review", "review?document=doc", "Compare each")
    @Test fun `picture add medicine`() = picture("add-medicine", "add-medicine", "Strength")
    @Test fun `picture access`() = picture("access", "access", "Desk assistant")
    @Test fun `picture summary`() = picture("summary", "summary", "Samplicillin")
    @Test fun `picture conflicts`() = picture("conflicts", "conflicts", "The other device")
    @Test fun `picture appointment`() = picture("appointment", "record/a1", "Record the visit")
    @Test fun `picture welcome`() {
        assumeTrue(System.getProperty("anamnesis.screenshots") != null)
        openRoot(FakeRepository(SessionState.NO_ACCOUNT))
        waitFor("Create an account")
        ui.onRoot().captureRoboImage("${System.getProperty("anamnesis.screenshots")}/welcome.png")
    }
    private fun rootPicture(name: String, wait: String) {
        assumeTrue(System.getProperty("anamnesis.screenshots") != null)
        openRoot(repo)
        waitFor(wait)
        ui.waitForIdle()
        ui.onRoot().captureRoboImage("${System.getProperty("anamnesis.screenshots")}/$name.png")
    }
    @Test fun `picture closing`() { runBlocking { repo.deleteAccount() }; rootPicture("closing", "It will be erased on") }
    @Test @Config(fontScale = 2f) fun `picture access ended large text`() { repo.session = SessionState.ACCESS_ENDED; rootPicture("access-ended-large", "no longer has access") }
    @Test fun `picture settings`() = picture("settings", "settings", "Reminders")
    @Test @Config(qualifiers = "w900dp-h700dp-mdpi") fun `picture care tablet`() = picture("care-tablet", "care", "Follow-up")
}
