package app.anamnesis

import android.app.Activity
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.anamnesis.text.UiText
import app.anamnesis.ui.screens.ChangesModel
import app.anamnesis.ui.screens.CheckWordsModel
import app.anamnesis.ui.screens.ConflictsModel
import app.anamnesis.ui.screens.OnboardingModel
import app.anamnesis.ui.screens.RecoveryModel
import app.anamnesis.ui.screens.RecoveryModel.Kind
import app.anamnesis.ui.screens.RecoveryModel.Step
import app.anamnesis.ui.screens.accountTodo
import kotlin.random.Random
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import uniffi.anamnesis_core.*
import uniffi.anamnesis_ffi.AppException
import uniffi.anamnesis_ffi.PendingMove
import uniffi.anamnesis_ffi.PendingReplacement
import uniffi.anamnesis_ffi.ReviewChange
import uniffi.anamnesis_ffi.ReviewItem
import uniffi.anamnesis_ffi.SessionState

@RunWith(AndroidJUnit4::class)
class RecoveryTest {
    @get:Rule val main = MainThreadRule()
    private val repo = filled()
    private val activity: Activity = Robolectric.buildActivity(Activity::class.java).get()
    private fun model(kind: Kind = Kind.STOLEN) = RecoveryModel(fakeBackend(repo), kind, Random(1))
    private fun onboarding() = OnboardingModel(fakeBackend(repo), Random(1)).also { it.begin() }
    private fun RecoveryModel.typeBack() { written(); check(state.value.asked.associateWith { state.value.words[it] }) }
    private val RecoveryModel.step get() = state.value.step

    @Test fun `ended access never erases, and offers a way back`() {
        for (session in listOf(SessionState.ACCESS_ENDED, SessionState.FROZEN, SessionState.CLOSING, SessionState.LOG_CHANGED)) {
            repo.session = session
            val records = repo.versions.size
            val model = onboarding()
            assertEquals("$session", OnboardingModel.Step.ENDED, model.state.value.step)
            assertTrue(model.state.value.hasRecords)
            model.toRecords()
            assertTrue(model.state.value.finished)
            model.sessionIs(session)
            assertTrue("does not push itself in front again", model.state.value.finished)
            model.open()
            assertEquals(OnboardingModel.Step.ENDED, model.state.value.step)
            assertEquals(session, repo.session)
            assertEquals(records, repo.versions.size)
        }
    }

    @Test fun `a session that ends while the records are open is explained`() {
        val model = onboarding()
        assertTrue(model.state.value.finished)
        repo.session = SessionState.ACCESS_ENDED
        model.sessionIs(repo.session)
        assertEquals(OnboardingModel.Step.ENDED, model.state.value.step)
        repo.session = SessionState.READY
        model.sessionIs(repo.session)
        assertTrue(model.state.value.finished)
    }

    @Test fun `joining again compares the words, and no keeps everything`() {
        repo.session = SessionState.ACCESS_ENDED
        repo.answer = CompletableDeferred(true)
        val model = onboarding()
        model.join()
        assertEquals(OnboardingModel.Step.COMPARE, model.state.value.step)
        val records = repo.versions.size
        model.wordsDiffer()
        assertEquals(OnboardingModel.Step.TAMPERED, model.state.value.step)
        assertEquals("not signed out", SessionState.ACCESS_ENDED, repo.session)
        assertEquals(records, repo.versions.size)
        model.home()
        assertEquals(OnboardingModel.Step.ENDED, model.state.value.step)
    }

    @Test fun `deleting gives a date, keeps the records here and can be cancelled only with the words`() = runTest {
        repo.deleteAccount()
        val model = onboarding()
        assertEquals(noon.plusSeconds(7 * 86_400L).toEpochMilli(), model.state.value.closesAt)
        assertTrue(repo.versions.isNotEmpty())
        model.keepAccount()
        model.cancelDeletion("wrong words")
        assertEquals(SessionState.CLOSING, repo.session)
        model.cancelDeletion("  " + FakeRepository.WORDS.uppercase().replace(" ", "  \n") + " ")
        assertEquals(SessionState.READY, repo.session)
        assertTrue(model.state.value.finished)
    }

    @Test fun `deleting at once empties this device`() = runTest {
        repo.deleteAccount()
        val model = onboarding()
        model.deleteNow()
        model.deleteAccountNow(FakeRepository.WORDS)
        assertEquals(OnboardingModel.Step.WELCOME, model.state.value.step)
        assertTrue(repo.versions.isEmpty())
    }

    @Test fun `a stolen device is locked out step by step`() {
        val model = model()
        assertEquals(Step.LIMITS, model.step)
        model.understood()
        model.freeze("not my words")
        assertEquals(Step.OLD_WORDS, model.step)
        assertEquals(SessionState.READY, repo.session)
        model.freeze(FakeRepository.WORDS)
        assertEquals(SessionState.FROZEN, repo.session)
        model.written()
        model.check(model.state.value.asked.associateWith { "wrong" })
        assertEquals("the keys are not replaced before the new words are proven", SessionState.FROZEN, repo.session)
        model.back()
        model.typeBack()
        assertEquals(Step.DESTROY, model.step)
        assertTrue("the words are gone from memory", model.state.value.words.isEmpty())
        assertEquals(SessionState.READY, repo.session)
        model.destroyed()
        assertEquals(listOf("Living room tablet"), model.state.value.devices.map { it.name })
        assertEquals("ended agents are left out", listOf("Desk assistant"), model.state.value.agents.map { it.name })
        model.reconnected(all = false)
        assertNotNull("still on the list for later", repo.reconnect)
        assertEquals(Step.CLEAN_UP, model.step)
        val keys = repo.keys.size
        model.cleanedUp()
        model.addPasskey(activity)
        assertEquals(keys + 1, repo.keys.size)
        assertEquals(Step.REVIEW, model.step)
    }

    @Test fun `an interrupted replacement goes on where it was`() {
        repo.session = SessionState.FROZEN
        repo.replacing = PendingReplacement(FakeRepository.NEW_WORDS, false)
        assertEquals(OnboardingModel.Step.STOLEN, onboarding().state.value.step)
        model().let {
            assertEquals(Step.NEW_WORDS, it.step)
            assertEquals(FakeRepository.NEW_WORDS, it.state.value.words.joinToString(" "))
        }
        repo.replacing = PendingReplacement(FakeRepository.NEW_WORDS, true)
        val sent = model()
        assertEquals(Step.REPLACE, sent.step)
        repo.failure = AppException.Offline()
        sent.replace()
        assertEquals(Step.REPLACE, sent.step)
        assertTrue(sent.state.value.stopped)
        repo.failure = null
        sent.replace()
        assertEquals(Step.DESTROY, sent.step)
    }

    @Test fun `when another device was faster the new words are called void`() {
        val model = model()
        model.understood()
        model.freeze(FakeRepository.WORDS)
        repo.beforeReplace = { repo.replacing = null; throw AppException.Refused("void") }
        model.typeBack()
        assertEquals(Step.OVERTAKEN, model.step)
        assertTrue(model.state.value.words.isEmpty())
    }

    @Test fun `stopping before it was sent unlocks the account`() {
        val model = model()
        model.understood()
        model.freeze(FakeRepository.WORDS)
        var left = false
        model.unfreeze { left = true }
        assertTrue(left)
        assertEquals(SessionState.READY, repo.session)
        assertNull(repo.replacing)
    }

    @Test fun `moving to a new account shows progress, resumes, and asks about the old one last`() {
        val model = model(Kind.MOVE)
        assertEquals(Step.EXPLAIN, model.step)
        model.signUp(activity)
        assertEquals(Step.NEW_WORDS, model.step)
        repo.failure = AppException.Offline()
        model.typeBack()
        assertEquals(Step.COPY, model.step)
        assertTrue(model.state.value.stopped)
        assertFalse(repo.oldAccount)
        repo.failure = null
        repo.missingFiles = listOf("Prescription from Dr Example")
        val resumed = model(Kind.MOVE)
        assertEquals("it goes on by itself", Step.MISSING, resumed.step)
        assertEquals(40 to 40, resumed.state.value.run { done to total })
        resumed.seenMissing()
        assertEquals(Step.RECONNECT, resumed.step)
        resumed.reconnected(all = true)
        assertNull(repo.reconnect)
        assertEquals(Step.OLD_ACCOUNT, resumed.step)
        assertTrue(repo.oldAccount)
        resumed.deleteOld()
        assertNotNull(resumed.state.value.oldAccountEnds)
        assertFalse(repo.oldAccount)
    }

    @Test fun `an unfinished move can be left for later and is mentioned`() = runTest {
        repo.moving = PendingMove(FakeRepository.NEW_WORDS)
        val model = onboarding()
        assertEquals(OnboardingModel.Step.MOVE, model.state.value.step)
        model.leaveForNow()
        assertTrue(model.state.value.finished)
        assertTrue(repo.accountTodo(noon)!!.finishMove)
        model.open()
        assertEquals(OnboardingModel.Step.MOVE, model.state.value.step)
    }

    @Test fun `the words reminder accepts the right words and can wait`() {
        repo.wordsDue = true
        val model = CheckWordsModel(repo) { noon }
        model.check("wrong")
        assertFalse(model.right.value)
        assertEquals(UiText(R.string.words_wrong), model.message.value)
        assertTrue(repo.wordsDue)
        model.check(FakeRepository.WORDS)
        assertTrue(model.right.value)
        assertFalse(repo.wordsDue)
        repo.wordsDue = true
        var closed = false
        CheckWordsModel(repo) { noon }.later { closed = true }
        assertTrue(closed)
        assertFalse(repo.wordsDue)
    }

    @Test fun `an edit by a removed device can be undone, unless it changed since`() = runTest {
        val before = repo.get("allergy")!!
        val edited = repo.put("allergy", Body.Allergy((before.body as Body.Allergy).value.copy(severity = Severity.MILD)))
        repo.removed += repo.devices.first { it.id == "tablet" }
        val item = ReviewItem("allergy", noon.toEpochMilli(), ReviewChange.Wrote(edited, before, true))
        repo.changes["tablet"] = listOf(item, ReviewItem("gone", noon.toEpochMilli(), ReviewChange.Deleted), ReviewItem("old", noon.minusSeconds(20 * 86_400L).toEpochMilli(), ReviewChange.Deleted))
        val model = ChangesModel(repo, { noon }, zone)
        assertEquals("only since the chosen day", 2, model.ready().items.size)
        model.from(today.minusDays(30))
        assertEquals(3, model.ready { it.items.size == 3 }.items.size)
        model.restore(item)
        assertEquals(Severity.MODERATE, (repo.get("allergy")!!.body as Body.Allergy).value.severity)
        model.restore(item)
        assertEquals("the version on the screen was no longer the newest", UiText(R.string.changed_meanwhile), model.message.value)
    }

    @Test fun `a conflict that changed is shown again and nothing is chosen`() = runTest {
        val model = ConflictsModel(repo)
        val shown = model.ready().conflicts.single()
        repo.clashes[0] = shown.copy(theirs = shown.theirs.copy(envelope = shown.theirs.envelope.copy(versionId = "newer")))
        model.keep(shown, mine = false)
        assertEquals(UiText(R.string.conflict_changed), model.message.value)
        val again = model.ready { it.conflicts.single().theirs.envelope.versionId == "newer" }.conflicts.single()
        model.keep(again, mine = false)
        assertTrue(repo.clashes.isEmpty())
        assertEquals(again.theirs.body, repo.get("bp")!!.body)
    }
}
