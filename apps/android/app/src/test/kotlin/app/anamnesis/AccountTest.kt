package app.anamnesis

import app.anamnesis.ui.screens.LateModel
import app.anamnesis.data.Losses
import app.anamnesis.ui.screens.SettingsModel
import android.app.Activity
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.anamnesis.data.Backend
import app.anamnesis.data.Cancelled
import app.anamnesis.data.Passkeys
import app.anamnesis.text.UiText
import app.anamnesis.ui.screens.AccountModel
import app.anamnesis.ui.screens.ApproveModel
import app.anamnesis.ui.screens.OnboardingModel
import app.anamnesis.ui.screens.OnboardingModel.Step
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import uniffi.anamnesis_ffi.AppException
import uniffi.anamnesis_ffi.SessionState

@RunWith(AndroidJUnit4::class)
class AccountTest {
    @get:Rule val main = MainThreadRule()
    private val repo = filled()
    private val activity: Activity = Robolectric.buildActivity(Activity::class.java).get()

    /** Counts how often the person is asked, and can say no. */
    private class Asked : Passkeys {
        var made = 0
        var used = 0
        var refuses = false
        var answer = "{}"
        override suspend fun create(activity: Activity, optionsJson: String): String { made++; return if (refuses) throw Cancelled() else answer }
        override suspend fun get(activity: Activity, optionsJson: String): String { used++; return if (refuses) throw Cancelled() else answer }
    }
    private val keys = Asked()
    private val backend = Backend(repo, keys, FakeSecureStore(), isDemo = true)
    private fun onboarding() = OnboardingModel(backend).also { it.begin() }
    private val OnboardingModel.step get() = state.value.step

    @Test fun `signing up is one question`() {
        repo.session = SessionState.NO_ACCOUNT
        val model = onboarding()
        assertEquals(Step.WELCOME, model.step)
        model.signUp(activity)
        assertEquals("one screen, with a way past it", Step.FIRST_SCAN, model.step)
        model.begin()
        assertTrue(model.state.value.finished)
        assertNull(model.state.value.first)
        assertEquals(1 to 0, keys.made to keys.used)
    }

    @Test fun `a passkey that needs one more use says so, and cancelling keeps the place`() {
        repo.session = SessionState.NO_ACCOUNT
        repo.secret = FakeRepository.Secret.AT_USE
        val model = onboarding()
        model.signUp(activity)
        assertEquals(Step.CONFIRM, model.step)
        assertNull("not an error", model.message.value)
        keys.refuses = true
        model.confirm(activity)
        assertEquals(Step.CONFIRM, model.step)
        assertNull(model.message.value)
        keys.refuses = false
        model.confirm(activity)
        assertEquals(Step.FIRST_SCAN, model.step)
        model.toScan()
        assertTrue(model.state.value.run { finished && first == "scan" })
        assertEquals("the passkey is made once only", 1, keys.made)
    }

    @Test fun `a passkey that cannot open records makes no account`() {
        repo.session = SessionState.NO_ACCOUNT
        repo.secret = FakeRepository.Secret.NEVER
        val model = onboarding()
        model.signUp(activity)
        assertEquals(Step.WELCOME, model.step)
        assertEquals(UiText(R.string.error_passkey_unsuitable), model.message.value)
        assertEquals(SessionState.NO_ACCOUNT, repo.session)
    }

    @Test fun `closing the passkey sheet changes nothing and is no error`() {
        repo.session = SessionState.NO_ACCOUNT
        keys.refuses = true
        val model = onboarding()
        model.signUp(activity)
        model.signIn(activity)
        assertEquals(Step.WELCOME, model.step)
        assertNull(model.message.value)
    }

    @Test fun `a new phone needs only the passkey`() {
        repo.session = SessionState.NO_ACCOUNT
        val model = onboarding()
        model.signIn(activity)
        assertTrue(model.state.value.finished)
        assertEquals(0 to 1, keys.made to keys.used)
    }

    @Test fun `signing in with another phone offers a passkey for this one, without asking again`() {
        repo.session = SessionState.NO_ACCOUNT
        keys.answer = """{"id":"x","authenticatorAttachment":"cross-platform"}"""
        val model = onboarding()
        model.signIn(activity)
        assertEquals(Step.ADD_PASSKEY, model.step)
        model.addPasskey(activity)
        assertTrue(model.state.value.finished)
        assertEquals(2, repo.passkeys)
        assertEquals(1 to 1, keys.made to keys.used)
    }

    @Test fun `a phone that was signed out keeps its records and goes on with the passkey`() {
        val records = repo.versions.size
        val model = onboarding()
        repo.session = SessionState.ACCESS_ENDED
        model.sessionIs(repo.session)
        assertEquals(Step.ENDED, model.step)
        model.toRecords()
        assertTrue(model.state.value.finished)
        model.sessionIs(repo.session)
        assertTrue("does not push itself in front again", model.state.value.finished)
        model.open()
        model.signIn(activity)
        assertTrue(model.state.value.finished)
        assertEquals(records, repo.versions.size)
    }

    @Test fun `deleting asks for the passkey, gives a date, and can be taken back`() {
        val model = AccountModel(backend)
        keys.refuses = true
        model.delete(activity)
        assertEquals("nothing without the passkey", SessionState.READY, repo.session)
        keys.refuses = false
        model.delete(activity)
        assertEquals(SessionState.CLOSING, repo.session)
        val page = onboarding()
        assertEquals(Step.ENDED, page.step)
        assertEquals(noon.plusSeconds(7 * 86_400L).toEpochMilli(), page.state.value.closesAt)
        assertTrue(repo.versions.isNotEmpty())
        // On another day the passkey is asked for again.
        repo.proved = false
        val before = keys.used
        page.keepAccount(activity)
        assertEquals(before + 1, keys.used)
        assertTrue(page.state.value.finished)
    }

    @Test fun `signing in before the date offers to keep the account`() {
        repo.session = SessionState.CLOSING
        val model = onboarding()
        model.signIn(activity)
        assertEquals(Step.ENDED, model.step)
        assertEquals(SessionState.CLOSING, model.state.value.session)
    }

    @Test fun `protected actions always ask, also right after signing in`() {
        repo.proved = true
        AccountModel(backend).signOutElsewhere(activity)
        assertEquals(1, keys.used)
        assertTrue(repo.agents.all { it.ended })
    }

    @Test fun `what would be lost is shown before anyone is signed out`() {
        repo.unreadable = 2
        val model = AccountModel(backend)
        model.signOutElsewhere(activity)
        assertEquals(2, (model.step.value as AccountModel.Step.Lost).what.records)
        assertFalse("nothing has happened yet", repo.agents.all { it.ended })
        repo.unreadable = 3
        model.signOutAnyway(activity, Losses(2, 0))
        assertEquals("one more than was on the screen, so asked again", 3, (model.step.value as AccountModel.Step.Lost).what.records)
        assertFalse(repo.agents.all { it.ended })
        model.signOutAnyway(activity, Losses(3, 0))
        assertEquals(AccountModel.Step.Done, model.step.value)
        assertTrue(repo.agents.all { it.ended })
    }

    @Test fun `without the check nobody is signed out`() {
        val model = AccountModel(backend)
        repo.failure = AppException.Offline()
        model.signOutElsewhere(activity)
        repo.failure = null
        assertEquals(AccountModel.Step.Explain, model.step.value)
        assertFalse(repo.agents.all { it.ended })
    }

    @Test fun `an added passkey can need one more use, and one without a secret is refused`() {
        repo.secret = FakeRepository.Secret.AT_USE
        val model = AccountModel(backend)
        model.addPasskey(activity)
        assertEquals(AccountModel.Step.Confirm, model.step.value)
        model.confirm(activity)
        assertEquals(AccountModel.Step.Done, model.step.value)
        assertEquals(2, repo.passkeys)
        repo.secret = FakeRepository.Secret.NEVER
        val other = AccountModel(backend)
        other.addPasskey(activity)
        assertEquals(UiText(R.string.error_passkey_unsuitable), other.message.value)
        assertEquals(2, repo.passkeys)
    }

    @Test fun `when the last use was too long ago the passkey is asked for and the action goes on`() {
        repo.session = SessionState.CLOSING
        repo.proved = false
        val model = onboarding()
        model.keepAccount(activity)
        assertEquals(1, keys.used)
        assertNull(model.message.value)
        assertTrue(model.state.value.finished)
    }

    @Test fun `too many phones offers to sign out the others right there, without asking again`() {
        repo.session = SessionState.NO_ACCOUNT
        repo.full = true
        repo.unreadable = 1
        val model = onboarding()
        model.signIn(activity)
        assertEquals(Step.OTHERS, model.step)
        assertNull("not an error", model.message.value)
        val account = AccountModel(backend)
        account.signOutElsewhere(activity, justUsed = true)
        assertEquals(1, (account.step.value as AccountModel.Step.Lost).what.records)
        account.signOutAnyway(activity, Losses(1, 0))
        assertEquals(AccountModel.Step.Done, account.step.value)
        assertEquals("the sign-in counted", 1, keys.used)
        model.begin()
        assertTrue(model.state.value.finished)
    }

    @Test fun `signing in fetches the records`() {
        repo.session = SessionState.ACCESS_ENDED
        val model = onboarding()
        assertEquals(0, repo.syncs)
        model.signIn(activity)
        assertEquals(1, repo.syncs)
        assertTrue("no list of agents after an ordinary sign-in", model.state.value.finished)
    }

    @Test fun `what came in while the server was out of date is shown first after signing out the others`() {
        repo.session = SessionState.LOG_CHANGED
        repo.restored = true
        repo.late += late()
        val model = onboarding()
        model.signIn(activity)
        assertEquals(Step.RESTORED, model.step)
        AccountModel(backend).signOutElsewhere(activity, justUsed = true)
        model.begin(elsewhereDone = true)
        assertEquals("late", model.state.value.first)
        assertNull("only then", onboarding().state.value.first)
    }

    private fun late(current: uniffi.anamnesis_core.Record? = null): uniffi.anamnesis_ffi.LateEntry {
        val entry = FakeRepository().put("late-1", uniffi.anamnesis_core.Body.Condition(uniffi.anamnesis_core.Condition(uniffi.anamnesis_core.Term("Late thing", null, emptyList()), uniffi.anamnesis_core.ConditionStatus.ACTIVE, null, null, null, null)))
        return uniffi.anamnesis_ffi.LateEntry(entry, current, null, 0)
    }

    @Test fun `a late entry counts only after the person keeps it`() {
        val entry = late()
        repo.late += entry
        val model = LateModel(repo)
        assertNull(repo.versions["late-1"])
        model.keep(entry) {}
        assertEquals(1, repo.versions["late-1"]?.size)
        assertTrue(repo.late.isEmpty())
        repo.late += entry
        model.discard(entry) {}
        assertTrue(repo.late.isEmpty())
        assertEquals("keeping is not repeated", 1, repo.versions["late-1"]?.size)
    }

    @Test fun `an entry that belongs to another late one says what to do first`() {
        val entry = late()
        repo.late += entry
        val model = LateModel(repo)
        repo.failure = AppException.Refused("another record that this one names must be kept first")
        var left = false
        model.keep(entry) { left = true }
        assertEquals(app.anamnesis.R.string.late_first, model.message.value?.id)
        assertFalse(left)
        assertEquals(1, repo.late.size)
    }

    @Test fun `files of older versions are offered once, and nothing is deleted without an answer`() {
        repeat(2) { repo.older += uniffi.anamnesis_ffi.OlderFiles("doc$it", "Scan $it", 20u, 3_000_000u) }
        val account = AccountModel(backend)
        account.signOutElsewhere(activity)
        assertEquals(2, (account.step.value as AccountModel.Step.Older).files.size)
        assertEquals(2, repo.older.size)
        account.deleteOlder("doc0")
        assertEquals(listOf("doc1"), (account.step.value as AccountModel.Step.Older).files.map { it.document })
        account.keepOlder()
        assertEquals(AccountModel.Step.Done, account.step.value)
        assertEquals(listOf("doc1"), repo.older.map { it.document })
    }

    @Test fun `a restored server seen while adding a passkey leads to signing out the others`() {
        repo.restored = true
        val account = AccountModel(backend)
        account.addPasskey(activity)
        assertTrue(account.restored.value)
        assertNull("not an error", account.message.value)
        assertFalse(repo.held)
    }

    @Test fun `a restored server has its own page, and nothing starts by itself`() {
        repo.session = SessionState.LOG_CHANGED
        repo.restored = true
        val model = onboarding()
        model.signIn(activity)
        assertEquals(Step.RESTORED, model.step)
        assertNull("not an error", model.message.value)
        assertFalse(repo.held)
        assertTrue("still restored", repo.restored)
        val account = AccountModel(backend)
        account.signOutElsewhere(activity, justUsed = true)
        assertEquals(AccountModel.Step.Done, account.step.value)
        assertEquals("the sign-in counted", 1, keys.used)
        assertFalse(repo.restored)
    }

    @Test fun `a lost file is asked about too, also when only records were agreed`() {
        repo.unreadable = 1
        repo.unreadableFiles = 1
        val account = AccountModel(backend)
        account.signOutElsewhere(activity)
        assertEquals(Losses(1, 1), (account.step.value as AccountModel.Step.Lost).what)
        account.signOutAnyway(activity, Losses(2, 0))
        assertTrue(account.step.value is AccountModel.Step.Lost)
        account.signOutAnyway(activity, Losses(1, 1))
        assertEquals(AccountModel.Step.Done, account.step.value)
    }

    @Test fun `going back after the check lets the other phones go on`() {
        repo.unreadable = 2
        val account = AccountModel(backend)
        account.signOutElsewhere(activity)
        assertTrue(repo.held)
        account.letGo()
        assertFalse(repo.held)
    }

    @Test fun `records that nobody can read are offered for deletion only after the person agreed to lose them`() {
        val id = repo.versions.keys.first()
        repo.unreadable = 1
        repo.lost = listOf(id)
        val account = AccountModel(backend)
        account.signOutElsewhere(activity)
        account.signOutAnyway(activity, Losses(1, 0))
        val step = account.step.value as AccountModel.Step.Unreadable
        assertEquals(listOf(id), step.records)
        assertTrue("nothing is deleted by itself", id in repo.versions)
        account.deleteUnreadable(step.records)
        assertFalse(id in repo.versions)
        assertEquals(AccountModel.Step.Done, account.step.value)

        val other = AccountModel(backend)
        repo.unreadable = 0
        other.signOutElsewhere(activity)
        assertEquals("not offered without a confirmed list", AccountModel.Step.Done, other.step.value)
    }

    @Test fun `an agent that does not fit offers to sign out the others, and goes on after it`() {
        repo.full = true
        val model = ApproveModel(repo)
        model.find("7Q4K")
        val preview = (model.step.value as ApproveModel.Step.Decide).preview
        fun approve() = model.approve(preview, setOf(uniffi.anamnesis_core.Collection.GENERAL), canPropose = false, days = 7)
        approve()
        assertTrue(model.step.value is ApproveModel.Step.Others)
        assertNull("not an error", model.message.value)
        assertNull(repo.approved)
        val account = AccountModel(backend)
        account.signOutElsewhere(activity)
        assertEquals("the passkey was not used just before", 1, keys.used)
        assertEquals(AccountModel.Step.Done, account.step.value)
        model.again(preview)
        approve()
        assertTrue(model.step.value is ApproveModel.Step.Done)
    }

    @Test fun `signing out keeps changes that are only here until the person agrees`() {
        repo.unsent = true
        val model = SettingsModel(repo)
        model.signOut(false)
        assertTrue(model.unsent.value)
        assertNull("not an error", model.message.value)
        assertEquals(SessionState.READY, repo.session)
        model.stay()
        assertEquals(SessionState.READY, repo.session)
        model.signOut(false)
        model.signOut(true)
        assertFalse(model.unsent.value)
        assertEquals(SessionState.NO_ACCOUNT, repo.session)
    }

    @Test fun `a signed-out phone also asks before losing changes`() {
        repo.session = SessionState.ACCESS_ENDED
        repo.unsent = true
        val model = onboarding()
        model.leave(false)
        assertTrue(model.unsent.value)
        assertEquals(Step.ENDED, model.step)
        model.leave(true)
        assertEquals(Step.WELCOME, model.step)
    }
}
