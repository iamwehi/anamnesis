package app.anamnesis

import androidx.compose.ui.test.assertIsFocused
import app.anamnesis.data.fuzzy
import uniffi.anamnesis_core.SymptomEntry
import uniffi.anamnesis_core.Symptom
import uniffi.anamnesis_core.RecordState
import androidx.compose.ui.test.swipeLeft
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.hasScrollToIndexAction
import androidx.compose.ui.test.assertHasClickAction
import androidx.compose.ui.test.hasClickAction
import uniffi.anamnesis_core.Term
import uniffi.anamnesis_core.ConditionStatus
import uniffi.anamnesis_core.Condition
import uniffi.anamnesis_core.Body
import app.anamnesis.ui.Nav
import app.anamnesis.ui.LocalNav
import androidx.compose.ui.test.isRoot
import androidx.compose.runtime.Composable
import app.anamnesis.ui.screens.ChatScreen
import app.anamnesis.ui.screens.ApprovalChoices
import uniffi.anamnesis_ffi.ApprovalScope
import uniffi.anamnesis_ffi.ApprovalRequest
import uniffi.anamnesis_ffi.ApprovalItem
import uniffi.anamnesis_core.RecordKind
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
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

    private fun open(route: String = "home") = ui.setContent {
        CompositionLocalProvider(LocalBackend provides fakeBackend(repo), LocalSettings provides AppSettings(ui.activity)) { AnamnesisTheme { Main(repo, route) } }
    }
    private fun openRoot(with: FakeRepository) {
        val backend = fakeBackend(with)
        ui.setContent { CompositionLocalProvider(LocalBackend provides backend, LocalSettings provides AppSettings(ui.activity)) { AnamnesisTheme { Root() } } }
    }
    private fun waitFor(text: String) = ui.waitUntil("shows \"$text\"", 5_000) { ui.onAllNodesWithText(text, substring = true).fetchSemanticsNodes().isNotEmpty() }
    private fun list(text: String) = ui.onAllNodes(hasScrollToNodeAction()).onFirst().performScrollToNode(hasText(text, substring = true))
    private val secured get() = ui.activity.window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE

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

    @Test fun `a condition whose status the paper does not say is shown, and not as active`() {
        fun add(name: String, status: ConditionStatus) = repo.put(name, Body.Condition(Condition(Term(name, null, emptyList()), status, null, null, null, null)))
        listOf("Test A", "Test B", "Test C").forEach { add(it, ConditionStatus.ACTIVE) }
        add("Test migraine", ConditionStatus.UNKNOWN)
        open("records")
        waitFor("Test migraine (status unknown)")
        ui.onNodeWithText("Test migraine (status unknown)", substring = true).performClick()
        waitFor("Status unknown")
    }

    @Test fun `an agent's note carries its name`() {
        val note = "The unit on the report is mmol/L and it was taken fasting."
        open("found")
        waitFor("Potassium")
        ui.onAllNodes(hasScrollToNodeAction()).onLast().performScrollToNode(hasText(note))
        ui.onNodeWithText("Note from Desk assistant").assertExists()
    }

    @Test fun `an accepted agent's note keeps its name`() {
        val waiting = repo.waiting.first { it.agentName != null }.proposed
        runBlocking { repo.accept(Reviewed(waiting.id, waiting.envelope.versionId, null)) }
        open("record/lab")
        waitFor("mmol/L")
        list("Note from Desk assistant")
    }

    @Test fun `an unanswered question says so`() {
        openChat("chat")
        ask("What is the weather?")
        waitFor("Your records do not say.")
        ui.onNodeWithText("Based on these records").assertDoesNotExist()
    }

    private fun openChat(route: String) {
        AppSettings(ui.activity).setChat(true)
        open(route)
        waitFor("Your question")
    }
    private fun ask(question: String) {
        ui.onNodeWithText("Your question").performTextInput(question)
        ui.onNodeWithContentDescription("Send").performClick()
    }

    @Test fun `the chat explains itself before the first use`() {
        AppSettings(ui.activity).setChat(false)
        open("chat")
        waitFor("What leaves this phone")
        ui.onNodeWithText("Your question").assertDoesNotExist()
        ui.onNodeWithText("Turn on the chat").performScrollTo().performClick()
        waitFor("Your question")
    }

    @Test fun `an answer links to its records`() {
        openChat("chat")
        ask("Why was my dose lowered?")
        waitFor("Based on these records")
        ui.onNodeWithText("Dizziness", substring = true, useUnmergedTree = false).assertExists()
    }

    @Test fun `sensitive records are listed by the phone, and not sharing is one tap`() {
        openChat("chat")
        ask("What about my mood?")
        waitFor("Share 1 sensitive record with the AI?")
        ui.onNodeWithText("Low mood").assertIsDisplayed()
        listOf("Share for just this answer", "Share for this chat", "Don’t share").forEach { ui.onNodeWithText(it).assertIsDisplayed() }
        ui.onNodeWithText("Don’t share").performClick()
        waitFor("You kept some records private")
        assertEquals(emptyList<String>(), repo.lastAllowed)
    }

    @Test fun `a hundred records leave the three answers in sight, and can be unticked together`() {
        val items = List(100) { ApprovalItem("r$it", "v$it", "Record $it", RecordKind.CONDITION, "2026-03", it == 1) }
        var answer: Pair<Set<String>, ApprovalScope>? = null
        ui.setContent { AnamnesisTheme { ApprovalChoices(ApprovalRequest("q", items)) { allowed, scope -> answer = allowed to scope } } }
        ui.onNodeWithText("earlier version", substring = true).assertExists()
        ui.onNodeWithText("Untick all").performClick()
        ui.onNodeWithText("Share for this chat").assertIsDisplayed().assertIsNotEnabled()
        ui.onNodeWithText("Don’t share").assertIsDisplayed()
        ui.onNodeWithText("Record 2").performClick()
        ui.onAllNodes(hasScrollToNodeAction()).onFirst().performScrollToNode(hasText("Record 99"))
        listOf("Share for just this answer", "Don’t share").forEach { ui.onNodeWithText(it).assertIsDisplayed() }
        ui.onNodeWithText("Share for this chat").performClick()
        assertEquals(setOf("v2") to ApprovalScope.THIS_CHAT, answer)
    }

    @Test fun `a sensitive record is not written into the question`() {
        openChat("chat?about=private")
        waitFor("not filled in for you")
        ui.onNodeWithText("Low mood", substring = true).assertDoesNotExist()
    }

    @Test fun `ask about this starts the question`() {
        openChat("chat?about=lab")
        waitFor("About ")
    }

    private fun account(item: String) {
        openRoot(repo)
        waitFor("Ask a question")
        ui.onNodeWithText("Settings").performClick()
        waitFor("Reminders")
        list("Delete account")
        listOf("Add a passkey", "Sign out everywhere else", "Sign out", "Delete account").forEach { ui.onNodeWithText(it).assertExists() }
        ui.onNodeWithText(item).performScrollTo().performClick()
    }

    @Test fun `signing out everywhere else says what stops, and offers a new passkey`() {
        account("Sign out everywhere else")
        waitFor("AI agents and your other passkeys stop working too")
        ui.onNode(hasText("Sign out everywhere else") and hasClickAction()).performClick()
        waitFor("Signed out everywhere else")
        ui.onNodeWithText("change your Google or Apple password", substring = true).assertExists()
        ui.onNodeWithText("Add a passkey").performClick()
        waitFor("spare key")
    }

    @Test fun `deleting leads to a page with the date, and keeping is one tap`() {
        account("Delete account")
        waitFor("erased in 7 days")
        ui.onNodeWithText("Delete my account").performScrollTo().performClick()
        waitFor("It will be erased on")
        ui.onNodeWithText("Keep my account").performClick()
        waitFor("Ask a question")
        assertEquals(SessionState.READY, repo.session)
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
        assertEquals("only the working agent", 1, ui.onAllNodesWithText("End access").fetchSemanticsNodes().size)
    }

    @Test fun `screen readers can name the floating button`() {
        open("access")
        waitFor("Trial assistant")
        ui.onNodeWithContentDescription("Add an AI agent").assertExists()
    }

    private fun tap(text: String) = ui.onNodeWithText(text).performScrollTo().performClick()

    @Test fun `an account that is being deleted says when, and the records stay readable`() {
        runBlocking { repo.finishSignIn("", ""); repo.deleteAccount() }
        openRoot(repo)
        waitFor("It will be erased on")
        ui.onNodeWithText("Keep my account").assertExists()
        tap("See my records")
        waitFor("Ask a question")
        ui.onNodeWithText("Your account is being deleted").performClick()
        waitFor("It will be erased on")
    }

    @Test fun `every ended session has a page and a way back`() {
        val with = repo
        with.session = SessionState.ACCESS_ENDED
        openRoot(with)
        waitFor("You were signed out")
        listOf(SessionState.LOG_CHANGED to "does not match", SessionState.CLOSING to "is being deleted", SessionState.ACCESS_ENDED to "nothing you added is lost").forEach { (state, text) ->
            with.session = state
            with.changed()
            waitFor(text)
        }
        assertEquals("nothing was erased", true, with.versions.isNotEmpty())
    }

    @Test fun `every page opens`() {
        val pages = mapOf(
            "home" to "My health now", "records" to "Search your records", "group/MEDICINES" to "Taking now", "group/SYMPTOMS" to "Dizziness", "group/VISITS" to "Follow-up", "group/DOCUMENTS" to "Prescription from", "to-check" to "Suggested by Desk", "scan" to "Choose a photo or file", "record/a1" to "Record the visit", "new/ALLERGY" to "Substance", "new/INTAKE?about=c1" to "Amount taken",
            "edit/lab" to "Potassium", "add-medicine" to "Strength", "change-medicine/c1?change=STOP" to "It is not advice", "symptom/dizzy" to "Days noted", "feel" to "Something else", "strength?symptom=dizzy" to "How strong", "remind-feel" to "never says which", "group/VACCINATIONS" to "Nothing here yet",
            "document/doc" to "Details", "found?document=doc" to "We found this", "found" to "Please check this",
            "chats" to "What leaves this phone", "prepare?appointment=a1" to "Write the summary", "summary" to "Samplicillin", "conflicts" to "The other phone",
            "sync" to "Update now", "add-passkey" to "spare key", "sign-out-elsewhere" to "lost or stolen", "delete-account" to "erased in 7 days", "access" to "Trial assistant", "approve" to "Or type the code", "calendar-changes" to "Nothing to decide", "settings" to "Reminders",
        )
        var page by mutableStateOf("home")
        ui.setContent {
            CompositionLocalProvider(LocalBackend provides fakeBackend(repo), LocalSettings provides AppSettings(ui.activity)) { AnamnesisTheme { key(page) { Main(repo, page) } } }
        }
        pages.forEach { (route, text) ->
            page = route
            waitFor(text)
        }
    }

    private fun page(content: @Composable () -> Unit) = ui.setContent {
        CompositionLocalProvider(LocalBackend provides fakeBackend(repo), LocalSettings provides AppSettings(ui.activity), LocalNav provides Nav(null)) { AnamnesisTheme(content = content) }
    }
    @Test @Config(sdk = [32]) fun `before Android 13 the chat hides itself from the app switcher when the app is locked`() {
        AppSettings(ui.activity).run { setChat(true); setAppLock(true) }
        page { ChatScreen(null, null) }
        waitFor("Your question")
        assertNotEquals(0, secured)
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
    @Test fun `picture home`() = picture("home", "home", "My health now")
    @Test @Config(qualifiers = "+night") fun `picture home dark`() = picture("home-dark", "home", "My health now")
    @Test @Config(fontScale = 2f) fun `picture home large text`() = picture("home-large", "home", "Ask a question")
    @Test @Config(qualifiers = "w1280dp-h800dp-mdpi") fun `picture found tablet`() = picture("found-tablet", "found?document=doc", "We found this")
    @Test fun `picture records`() = picture("records", "records", "Allergies")
    @Test fun `picture medicines`() = picture("medicines", "group/MEDICINES", "Taking now")
    @Test fun `picture visits`() = picture("visits", "group/VISITS", "Follow-up")
    @Test fun `picture to check`() = picture("to-check", "to-check", "Prescription from")
    private fun pictureOf(name: String) { ui.waitForIdle(); System.getProperty("anamnesis.screenshots")?.let { ui.onAllNodes(isRoot()).onLast().captureRoboImage("$it/$name.png") } }

    @Test fun `an empty home explains itself`() {
        repo.versions.clear(); repo.waiting.clear(); repo.clashes.clear()
        open()
        waitFor("What you scan or type in")
        listOf("Scan a document", "Ask a question", "How do I feel?").forEach { ui.onNodeWithText(it).assertIsDisplayed().assertHasClickAction() }
        ui.onNodeWithText("To check").assertDoesNotExist()
        pictureOf("home-empty")
    }

    @Test @Config(fontScale = 2f) fun `with the largest text the three buttons are there without scrolling`() {
        open()
        waitFor("Ask a question")
        listOf("Scan a document", "Ask a question", "How do I feel?").forEach { ui.onNodeWithText(it).assertIsDisplayed() }
    }

    @Test fun `from a new account to a saved document`() {
        val fresh = FakeRepository(SessionState.NO_ACCOUNT)
        openRoot(fresh)
        waitFor("Scan your papers")
        pictureOf("intro-1")
        listOf("Ask about your health", "Only you can read it").forEachIndexed { i, title ->
            ui.onNodeWithText(title, substring = true).assertDoesNotExist()
            ui.onNode(hasScrollToIndexAction()).performTouchInput { swipeLeft() }
            waitFor(title)
            listOf("Create an account", "Sign in").forEach { ui.onNodeWithText(it).assertIsDisplayed() }
            pictureOf("intro-${i + 2}")
        }
        ui.onNodeWithText("Create an account").performClick()
        waitFor("only key to your records")
        pictureOf("about-passkey")
        tap("Continue")
        waitFor("Scan your first document")
        pictureOf("first-scan")
        tap("Scan a document")
        waitFor("Use an invented paper")
        pictureOf("scan-camera")
        ui.onNodeWithText("Use an invented paper").performClick()
        waitFor("Yes, read it")
        pictureOf("scan-page")
        tap("Yes, read it")
        waitFor("We found this")
        ui.onNodeWithText("We are not sure about 1 more", substring = true).assertExists()
        pictureOf("found")
        assertTrue("nothing is saved before the person has seen it", fresh.saved(RecordKind.APPOINTMENT))
        bottom("Save")
        ui.onNodeWithText("Save").performClick()
        waitFor("Please check this")
        waitFor("We could not read the dose")
        pictureOf("found-dose")
        ui.onAllNodes(hasScrollToNodeAction()).onLast().performScrollToNode(hasText("Leave it out"))
        ui.onNodeWithText("Save").performClick()
        waitFor("Now in your records")
        listOf("Add to reminders", "Add to calendar").forEach { ui.onNodeWithText(it).assertExists() }
        pictureOf("saved")
        ui.onNodeWithText("Done").performClick()
        waitFor("Coming up")
    }
    private fun assertTrue(why: String, list: List<*>) = assertEquals(why, emptyList<Any>(), list)
    private fun FakeRepository.saved(kind: RecordKind) = runBlocking { list(kind) }
    /** The pages of the original scroll too, so take the last list. */
    private fun bottom(text: String) = ui.onAllNodes(hasScrollToNodeAction()).onLast().performScrollToNode(hasText(text))

    /** The one in the title bar, which is always in sight. */
    private fun save() {
        val all = ui.onAllNodesWithText("Save")
        val top = all.fetchSemanticsNodes().withIndex().minBy { it.value.positionInRoot.y }.index
        all[top].assertIsDisplayed().performClick()
    }
    private fun textField() = ui.onAllNodes(androidx.compose.ui.test.hasSetTextAction()).onFirst()

    @Test fun `from home to a saved allergy in three taps, and back again`() {
        val before = repo.saved(RecordKind.ALLERGY).size
        open()
        waitFor("Add a record")
        ui.onNodeWithText("Add a record").performClick()
        waitFor("What do you want to add?")
        listOf("Medicine", "Symptom", "Condition", "Test result", "Appointment", "More", "Scan a document instead").forEach { ui.onNodeWithText(it).assertExists() }
        ui.onNodeWithText("Vaccination").assertDoesNotExist()
        pictureOf("add")
        ui.onNodeWithText("Allergy or reaction").performClick()
        waitFor("Optional.")
        textField().assertIsFocused().performTextInput("Peanut")
        pictureOf("add-allergy")
        save()
        waitFor("Now in your records")
        ui.onAllNodesWithText("Peanut").onFirst().assertExists()
        pictureOf("added")
        assertEquals(before + 1, repo.saved(RecordKind.ALLERGY).size)
        ui.onNodeWithText("Undo").performClick()
        waitFor("Add a record")
        assertEquals(before, repo.saved(RecordKind.ALLERGY).size)
    }

    @Test fun `a typed medicine offers its reminder, and undo takes all of it back`() {
        fun all() = listOf(RecordKind.COURSE, RecordKind.REGIMEN, RecordKind.PRODUCT).map { repo.saved(it).size }
        val before = all()
        open("group/MEDICINES")
        waitFor("Taking now")
        ui.onNodeWithContentDescription("Add").performClick()
        waitFor("Optional.")
        textField().performTextInput("Typedol")
        save()
        waitFor("Now in your records")
        list("Add to reminders")
        assertEquals(before.map { it + 1 }, all())
        ui.onAllNodes(hasScrollToNodeAction()).onFirst().performScrollToNode(hasText("Undo"))
        ui.onNodeWithText("Undo").performClick()
        waitFor("Taking now")
        assertEquals(before, all())
    }

    @Test fun `a group with several kinds asks which, and More shows the rest`() {
        open("group/RESULTS")
        waitFor("Test result")
        ui.onNodeWithContentDescription("Add").performClick()
        waitFor("What do you want to add?")
        ui.onNodeWithText("Scan a document instead").assertExists()
        ui.onNodeWithText("Medicine").assertDoesNotExist()
    }

    @Test fun `the same list from records, with everything else behind More`() {
        open("records")
        waitFor("Search your records")
        ui.onNodeWithContentDescription("Add").performClick()
        waitFor("What do you want to add?")
        ui.onNodeWithText("More").performScrollTo().performClick()
        ui.onNodeWithText("Vaccination").performScrollTo().performClick()
        waitFor("Save")
    }

    @Test @Config(qualifiers = "w360dp-h640dp-xhdpi") fun `on a small phone home shows all four ways`() {
        open()
        waitFor("Add a record")
        listOf("Scan a document", "Ask a question", "How do I feel?", "Add a record").forEach { ui.onNodeWithText(it).assertIsDisplayed() }
        pictureOf("home-small")
    }

    @Test @Config(fontScale = 2f) fun `picture add large text`() {
        open()
        waitFor("Add a record")
        ui.onNodeWithText("Add a record").performScrollTo().performClick()
        waitFor("What do you want to add?")
        pictureOf("add-large")
    }
    @Test @Config(fontScale = 2f) fun `picture add allergy large text`() = picture("add-allergy-large", "new/ALLERGY", "Optional.")
    @Test @Config(qualifiers = "+night") fun `picture add allergy dark`() = picture("add-allergy-dark", "new/ALLERGY", "Optional.")

    @Test fun `the daily limit is a wait, not a fault`() {
        repo.status = uniffi.anamnesis_ffi.SyncStatus(0, 12u, 0u, "much was added today, so the server takes the rest tomorrow. It is safe on this device until then")
        open("sync")
        waitFor("Much was added today, so the server takes the rest tomorrow. It is safe on this device until then.")
        ui.onNodeWithText("Not everything is up to date yet.").assertExists()
        pictureOf("daily-limit")
    }

    @Test fun `search replaces the list`() {
        open("records")
        waitFor("Medicines")
        ui.onNodeWithText("Search your records").performTextInput("Samplicillin")
        ui.waitUntil(5_000) { ui.onAllNodesWithText("Visits and appointments").fetchSemanticsNodes().isEmpty() }
        waitFor("Samplicillin")
    }
    @Test fun `picture course`() = picture("course", "course/c1", "Taking now")
    @Test fun `three taps note a headache, and it can be undone`() {
        val before = repo.versions.size
        open()
        waitFor("How do I feel?")
        ui.onNodeWithText("How do I feel?").performClick()
        waitFor("Lately")
        pictureOf("feel")
        ui.onNodeWithText("Headache").performClick()
        waitFor("How strong is it now?")
        ui.onNodeWithContentDescription("5, Moderate").performClick()
        waitFor("Saved")
        assertEquals(before + 1, repo.versions.size)
        pictureOf("strength")
        ui.onNodeWithText("Undo").performClick()
        ui.waitUntil("undone", 5_000) { ui.onAllNodesWithText("Undo").fetchSemanticsNodes().isEmpty() }
        assertEquals(RecordState.ENTERED_IN_ERROR, repo.versions.values.last().last().envelope.state)
    }

    @Test fun `home shows three symptoms and three medicines, and the way to the others`() {
        fun symptom(id: String) {
            repo.put(id, Body.Symptom(Symptom(Term("Test $id", null, emptyList()), null, null, null, null, emptyList(), null)))
            repo.put("$id-1", Body.SymptomEntry(SymptomEntry(id, fuzzy(noon.minusSeconds(864_000)), 2u, null, emptyList(), emptyList())))
        }
        symptom("oldest")
        open()
        waitFor("My health now")
        list("Show all symptoms")
        ui.onNodeWithText("Test oldest").assertDoesNotExist()
        ui.onNodeWithText("Show all medicines").assertDoesNotExist()
        ui.onNodeWithText("Show all symptoms").performClick()
        waitFor("Test oldest")
    }

    @Test fun `words of an emergency are answered at once`() {
        open("feel")
        waitFor("Something else")
        list("Something else")
        ui.onNodeWithText("Something else").performClick()
        waitFor("What do you feel?")
        ui.onNodeWithText("What do you feel?").performTextInput("chest pain")
        waitFor("call your local emergency number")
    }

    @Test @Config(fontScale = 2f) fun `picture strength large text`() = picture("strength-large", "strength?symptom=headache", "How strong")
    @Test @Config(fontScale = 2f) fun `picture feel large text`() = picture("feel-large", "feel", "Lately")
    @Test fun `picture my health now`() {
        assumeTrue(System.getProperty("anamnesis.screenshots") != null)
        open()
        waitFor("My health now")
        list("Coming up")
        pictureOf("home-health")
    }

    @Test fun `after a restored server the person decides, then looks at what came in`() {
        repo.session = SessionState.LOG_CHANGED
        repo.restored = true
        openRoot(repo)
        waitFor("does not match")
        ui.onNodeWithText("Sign in again").performScrollTo().performClick()
        waitFor("The server went back to an older copy")
        ui.waitForIdle()
        pictureOf("restored")
        assertEquals("nothing starts by itself", false, repo.held)
        val old = repo.versions.getValue("allergy").last()
        val entry = FakeRepository().put("late-1", Body.Condition(Condition(Term("Late thing", null, emptyList()), ConditionStatus.ACTIVE, null, null, null, null)))
        repo.late += uniffi.anamnesis_ffi.LateEntry(entry, null, null, 1_766_000_000_000)
        repo.late += uniffi.anamnesis_ffi.LateEntry(old, old, "Desk assistant", 1_766_000_000_000)
        repo.older += uniffi.anamnesis_ffi.OlderFiles("doc", "Scan", 20u, 3_000_000u)
        ui.onNodeWithText("Sign out everywhere else").performScrollTo().performClick()
        waitFor("Delete old files?")
        ui.onNodeWithText("20 old files", substring = true).assertExists()
        pictureOf("older-files")
        tap("Go on without deleting")
        waitFor("Signed out everywhere else")
        tap("Done")
        waitFor("Added while the server was out of date")
        ui.onNodeWithText("Desk assistant", substring = true).assertExists()
        pictureOf("late")
        ui.onNodeWithText("Late thing").performClick()
        waitFor("Nothing. You have no such record.")
        pictureOf("late-one")
        tap("Keep this entry")
        waitFor("First sign in again on your other phones")
        assertEquals(1, repo.late.size)
        assertEquals(1, repo.versions["late-1"]?.size)
    }

    @Test fun `a late entry that marks a record as wrong is not shown as something new`() {
        val old = repo.versions.getValue("allergy").last()
        val entry = FakeRepository().put("allergy", old.body, state = uniffi.anamnesis_core.RecordState.ENTERED_IN_ERROR)
        repo.late += uniffi.anamnesis_ffi.LateEntry(entry, old, null, 1_766_000_000_000)
        open("late")
        waitFor("marked as wrong")
        ui.onNodeWithText("Another phone: one of yours, or a stolen one", substring = true).assertExists()
        ui.onNodeWithText("marked as wrong", substring = true).performClick()
        waitFor("Mark as wrong?")
        ui.onNodeWithText("Keep this entry").assertDoesNotExist()
        // The source is chosen by whoever wrote it.
        ui.onNodeWithText("Where it came from").assertDoesNotExist()
        pictureOf("late-wrong")
    }

    @Test fun `earlier chats can be opened and deleted from the chat page`() {
        AppSettings(ui.activity).setChat(true)
        runBlocking { repo.renameChat(repo.startChat(), "Old question") }
        open("chat")
        waitFor("Earlier chats")
        ui.onNodeWithText("Earlier chats").performClick()
        waitFor("Old question")
        ui.onNodeWithText("Delete all").assertExists()
        ui.onNodeWithText("Old question").performClick()
        waitFor("Your question")
        ui.onNodeWithText("Earlier chats").assertDoesNotExist()
    }

    @Test fun `picture symptoms`() = picture("symptoms", "group/SYMPTOMS", "Poor sleep")
    @Test fun `picture symptom`() = picture("symptom", "symptom/dizzy", "Days noted")
    @Test fun `picture allergies`() = picture("allergies", "group/ALLERGIES", "Samplicillin")
    @Test fun `picture found`() = picture("found-doc", "found?document=doc", "We found this")
    @Test fun `picture add medicine`() = picture("add-medicine", "add-medicine", "Strength")
    @Test fun `picture access`() = picture("access", "access", "Desk assistant")
    @Test fun `picture summary`() = picture("summary", "summary", "Samplicillin")
    @Test fun `picture conflicts`() = picture("conflicts", "conflicts", "The other phone")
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
    @Test fun `picture closing`() { runBlocking { repo.finishSignIn("", ""); repo.deleteAccount() }; rootPicture("closing", "It will be erased on") }
    @Test @Config(fontScale = 2f) fun `picture access ended large text`() { repo.session = SessionState.ACCESS_ENDED; rootPicture("access-ended-large", "You were signed out") }
    private fun chatPicture(name: String, question: String, wait: String) {
        assumeTrue(System.getProperty("anamnesis.screenshots") != null)
        openChat("chat")
        ask(question)
        waitFor(wait)
        ui.waitForIdle()
        ui.onAllNodes(isRoot()).onLast().captureRoboImage("${System.getProperty("anamnesis.screenshots")}/$name.png")
    }
    @Test fun `picture chat`() = chatPicture("chat", "Why was my dose lowered?", "Based on these records")
    @Test fun `picture chat approval`() = chatPicture("chat-approval", "What about my mood?", "Share 1 sensitive record")
    @Test fun `picture chat consent`() { AppSettings(ui.activity).setChat(false); picture("chat-consent", "chat", "What leaves this phone") }
    @Test fun `picture sign out elsewhere`() = picture("elsewhere", "sign-out-elsewhere", "lost or stolen")
    @Test fun `picture add passkey`() = picture("add-passkey", "add-passkey", "spare key")
    @Test fun `picture delete account`() = picture("delete-account", "delete-account", "7 days")
    @Test fun `picture lost`() {
        assumeTrue(System.getProperty("anamnesis.screenshots") != null)
        repo.unreadable = 3
        open("sign-out-elsewhere")
        waitFor("lost or stolen")
        ui.onNode(hasText("Sign out everywhere else") and hasClickAction()).performClick()
        waitFor("Something would be lost")
        ui.onRoot().captureRoboImage("${System.getProperty("anamnesis.screenshots")}/lost.png")
    }
    @Test fun `picture settings`() = picture("settings", "settings", "Reminders")
    @Test @Config(qualifiers = "w900dp-h700dp-mdpi") fun `picture home tablet`() = picture("home-tablet", "home", "My health now")

    @Test fun `the exact text is shown before a reminder is added`() {
        open("remind/c1")
        waitFor("Examplol, 10 mg, 8:00")
        ui.onNodeWithText("no end", substring = true).assertExists()
        pictureOf("remind")
        tap("Only say: take your medicine")
        waitFor("Take your medicine, 8:00")
        ui.onNodeWithText("Examplol", substring = true).assertDoesNotExist()
    }

    @Test fun `a locked app starts with the text that names nothing`() {
        AppSettings(ui.activity).setAppLock(true)
        open("remind/c1")
        waitFor("Take your medicine, 8:00")
    }

    @Test fun `a medicine without a known dose offers to add the dose, not a reminder`() {
        open("remind/c2")
        waitFor("We do not know the dose")
        ui.onNodeWithText("Add to reminders").assertExists() // the title
        ui.onNodeWithText("What should the reminder say?").assertDoesNotExist()
        pictureOf("remind-not")
    }
}
