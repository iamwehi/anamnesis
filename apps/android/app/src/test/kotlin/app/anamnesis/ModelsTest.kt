package app.anamnesis

import androidx.test.ext.junit.runners.AndroidJUnit4
import app.anamnesis.data.Backend
import app.anamnesis.ui.screens.PasskeysModel
import kotlinx.coroutines.CompletableDeferred
import uniffi.anamnesis_ffi.Proposal
import uniffi.anamnesis_ffi.SecureStore
import uniffi.anamnesis_ffi.SecureStoreException
import app.anamnesis.data.noteAgent
import app.anamnesis.data.save
import uniffi.anamnesis_ffi.Reviewed
import app.anamnesis.data.dayOrNull
import app.anamnesis.data.id
import app.anamnesis.data.kind
import app.anamnesis.text.UiText
import app.anamnesis.ui.screens.AddMedicineModel
import app.anamnesis.ui.screens.ApproveModel
import app.anamnesis.ui.screens.AskModel
import app.anamnesis.ui.screens.ChangeMedicineModel
import app.anamnesis.ui.screens.OnboardingModel
import app.anamnesis.ui.screens.PENDING_WORDS
import app.anamnesis.ui.screens.RecordFormModel
import app.anamnesis.ui.screens.ReviewModel
import app.anamnesis.ui.screens.SectionModel
import app.anamnesis.ui.screens.SymptomModel
import app.anamnesis.ui.screens.TodayModel
import java.time.Duration
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.anamnesis_core.*
import uniffi.anamnesis_core.Collection
import uniffi.anamnesis_ffi.AgentGrant
import uniffi.anamnesis_ffi.AppException
import uniffi.anamnesis_ffi.SessionState

@RunWith(AndroidJUnit4::class)
class ModelsTest {
    @get:Rule val main = MainThreadRule()
    private val repo = filled()
    private fun todayModel() = TodayModel(repo, { noon }, zone)

    @Test fun `taking a planned dose links it to its plan`() = runTest {
        val model = todayModel()
        val dose = model.ready().doses.first { it.name == "Examplol" }
        assertEquals(DoseState.NOT_LOGGED, dose.state)
        model.log(dose, IntakeStatus.TAKEN, dose.dose, null, atPlannedTime = false)
        val intake = (repo.lastDrafts.single().body as Body.Intake).value
        assertEquals(listOf(dose.course, dose.regimen, dose.plannedFor, "p1"), listOf(intake.course, intake.regimen, intake.plannedFor, intake.product))
        assertEquals(DoseState.TAKEN, model.ready { d -> d.doses.any { it.intake != null } }.doses.first { it.name == "Examplol" }.state)
    }

    @Test fun `changing a logged dose makes a new version, not a second dose`() = runTest {
        val model = todayModel()
        val dose = model.ready().doses.first { it.name == "Examplol" }
        model.log(dose, IntakeStatus.TAKEN, dose.dose, null, false)
        val logged = model.ready { d -> d.doses.any { it.intake != null } }.doses.first { it.name == "Examplol" }
        model.log(logged, IntakeStatus.SKIPPED, null, "Felt sick", true)
        assertEquals(2, repo.history(logged.intake!!).size)
        assertEquals(DoseState.SKIPPED, model.ready { d -> d.doses.any { it.state == DoseState.SKIPPED } }.doses.first { it.name == "Examplol" }.state)
    }

    @Test fun `a failed save says so and changes nothing`() = runTest {
        val model = todayModel()
        val dose = model.ready().doses.first()
        val before = repo.versions.size
        repo.failure = AppException.Offline()
        model.log(dose, IntakeStatus.TAKEN, null, null, false)
        assertEquals(UiText(R.string.error_offline), model.message.value)
        assertEquals(before, repo.versions.size)
        assertFalse(model.busy.value)
    }

    @Test fun `only symptoms with a check-in are asked about`() = runTest {
        assertEquals(listOf("dizzy"), todayModel().ready().checkIns.map { it.symptom.id })
    }

    @Test fun `a new medicine is saved as linked records`() = runTest {
        val model = AddMedicineModel(repo)
        model.ready()
        model.save(false) {}
        assertEquals("nothing is saved without a name", emptyList<Any>(), repo.lastDrafts)
        assertTrue("name" in model.problems.value)
        model.set("name", "Newdrug")
        model.set("schedule", Schedule(ScheduleKind.Daily(listOf("08:00"), emptyList()), null))
        var saved: Record? = null
        model.save(sensitive = true) { saved = it }
        val regimen = (repo.lastDrafts[2].body as Body.Regimen).value
        assertEquals("@1" to "@0", regimen.course to regimen.product)
        assertNull("an unknown dose stays empty", regimen.dose)
        assertTrue(repo.lastDrafts.all { it.collection == Collection.SENSITIVE })
        assertTrue(saved!!.body is Body.Course)
    }

    @Test fun `a pause has no dose and resuming repeats the last one`() = runTest {
        val pause = ChangeMedicineModel(repo, "c1", RegimenChange.PAUSE)
        pause.ready()
        pause.save {}
        (repo.lastDrafts.single().body as Body.Regimen).value.run { assertEquals(listOf(null, null, null), listOf(dose, schedule, product)) }
        val resume = ChangeMedicineModel(repo, "c1", null)
        assertEquals(listOf(RegimenChange.RESUME, RegimenChange.STOP), resume.ready()!!.choices)
        resume.save {}
        (repo.lastDrafts.single().body as Body.Regimen).value.run {
            assertEquals(RegimenChange.RESUME, change)
            assertEquals(Quantity("10", "mg", null), dose)
            assertNotNull(schedule)
        }
    }

    @Test fun `recording a visit closes its appointment`() = runTest {
        val model = RecordFormModel(repo, RecordKind.VISIT, null, "a1") { noon }
        model.ready()
        var visit: Record? = null
        model.save(false) { visit = it }
        val appointment = (repo.get("a1")!!.body as Body.Appointment).value
        assertEquals(visit!!.id to AppointmentStatus.DONE, appointment.visit to appointment.status)
    }

    @Test fun `saving over a newer version is a conflict`() = runTest {
        val model = RecordFormModel(repo, null, "allergy", null)
        model.ready()
        repo.put("allergy", repo.get("allergy")!!.body)
        model.save(false) { error("must not succeed") }
        assertEquals(UiText(R.string.error_conflict), model.message.value)
    }

    @Test fun `the chart leaves days without an entry out`() = runTest {
        val data = SymptomModel(repo, "dizzy") { today }.ready()!!
        assertFalse(today.minusDays(18) in data.days)
        assertEquals("0 is an entry", 0, data.days[today.minusDays(1)])
        assertTrue(today.minusDays(12) in data.changes.map { it.day })
        assertEquals(data.days.size, data.stats.daysLogged.toInt())
    }

    @Test fun `none known is recorded and then changed, not repeated`() = runTest {
        val model = SectionModel(repo, RecordKind.VACCINATION)
        assertEquals(Known.NOT_ASKED, model.ready().known)
        model.answer(Known.NONE_KNOWN)
        model.ready { it.known == Known.NONE_KNOWN }
        model.answer(Known.DECLINED)
        model.ready { it.known == Known.DECLINED }
        assertEquals(1, repo.list(RecordKind.SECTION_STATUS).count { (it.body as Body.SectionStatus).value.section == RecordKind.VACCINATION })
    }

    @Test fun `linked suggestions are grouped and only the ticked ones accepted`() = runTest {
        val model = ReviewModel(repo, "doc")
        val group = model.ready().groups.single()
        assertEquals(listOf(RecordKind.PRODUCT, RecordKind.COURSE, RecordKind.REGIMEN), group.map { it.proposed.body.kind() })
        assertEquals("the instructions wait for the box and the medicine", 2, model.ready().missing.getValue(group[2].proposed.id).size)
        group.take(2).forEach { model.check(it.proposed.envelope.versionId, true) }
        model.acceptChecked(group)
        assertNotNull(repo.get(group[0].proposed.id))
        assertNull(repo.get(group[2].proposed.id))
        assertTrue(model.ready { it.groups.single().size == 1 }.missing[group[2].proposed.id].isNullOrEmpty())
    }

    @Test fun `a corrected suggestion is accepted with the correction`() = runTest {
        val model = ReviewModel(repo, null)
        val proposal = model.ready().groups.flatten().first { it.authorIsAgent }
        model.startEdit(proposal)
        model.set("method", "Corrected")
        model.accept(proposal)
        val result = (repo.get("lab")!!.body as Body.LabResult).value
        assertEquals("Corrected", result.method)
        assertEquals("the lab is kept", "clinic", result.lab)
    }

    @Test fun `an agent gets only the chosen collections and an end`() = runTest {
        val model = ApproveModel(repo) { noon }
        model.find("7Q4K")
        val preview = (model.step.value as ApproveModel.Step.Decide).preview
        model.approve(preview, setOf(Collection.GENERAL), canPropose = true, days = 7)
        assertEquals(Triple("pair-1", listOf(AgentGrant(Collection.GENERAL, true)), noon.plus(Duration.ofDays(7)).toEpochMilli()), repo.approved)
        assertEquals(FakeRepository.FINGERPRINT, (model.step.value as ApproveModel.Step.Done).words)
    }

    @Test fun `answers show the records they rely on`() = runTest {
        val model = AskModel(repo)
        model.ask("why?", false) {}
        assertEquals(setOf("r2", "dizzy"), model.answers.value.single().records.map { it.id }.toSet())
        repo.failure = AppException.Attestation("detail")
        model.ask("again?", false) {}
        assertEquals(UiText(R.string.error_attestation), model.message.value)
        assertEquals(1, model.answers.value.size)
    }

    private val fresh = FakeRepository(SessionState.NO_ACCOUNT)
    private val backend = fakeBackend(fresh)
    private val activity = android.app.Activity()

    @Test fun `sign-up is finished only when the words were typed back`() {
        val model = OnboardingModel(backend)
        model.begin()
        model.signUp(activity)
        assertEquals(12, model.state.value.words.size)
        // Closing the app here must not lose the words.
        val again = OnboardingModel(backend)
        again.begin()
        assertEquals(OnboardingModel.Step.WORDS, again.state.value.step)
        again.wordsWritten()
        val asked = again.state.value.asked
        again.checkWords(asked.associateWith { "wrong" })
        assertFalse(again.state.value.finished)
        again.checkWords(asked.associateWith { " " + again.state.value.words[it].uppercase() })
        assertTrue(again.state.value.finished)
        assertNull("the words are not kept", backend.secure.get(PENDING_WORDS))
    }

    @Test fun `joining waits for the words to be compared`() {
        val model = OnboardingModel(backend)
        model.begin()
        model.signIn(activity)
        assertEquals(OnboardingModel.Step.LOCKED, model.state.value.step)
        model.join()
        assertEquals(OnboardingModel.Step.COMPARE, model.state.value.step)
        assertFalse(model.state.value.finished)
        val restarted = OnboardingModel(backend)
        restarted.begin()
        assertEquals("also after a restart", OnboardingModel.Step.COMPARE, restarted.state.value.step)
        model.wordsMatch()
        assertTrue(model.state.value.finished)
    }

    @Test fun `different words connect nothing and explain`() {
        val model = OnboardingModel(backend)
        model.signIn(activity)
        model.join()
        model.wordsDiffer()
        assertEquals(SessionState.NO_ACCOUNT, fresh.session)
        assertEquals(OnboardingModel.Step.TAMPERED, model.state.value.step)
    }

    @Test fun `a dose logged later keeps the day it was planned for`() = runTest {
        val model = todayModel()
        model.show(today.minusDays(6))
        val dose = model.ready { it.day == today.minusDays(6) }.doses.first { it.name == "Examplol" }
        assertEquals(DoseState.NOT_LOGGED, dose.state)
        model.log(dose, IntakeStatus.TAKEN, dose.dose, null, atPlannedTime = true)
        assertEquals(today.minusDays(6), (repo.lastDrafts.single().body as Body.Intake).value.happenedAt.dayOrNull())
    }

    // Round 2: what was on the screen is what counts.

    private val Proposal.version get() = proposed.envelope.versionId
    private fun Proposal.regimen() = (proposed.body as Body.Regimen).value

    @Test fun `a suggestion that changes loses its tick and must be checked again`() = runTest {
        val model = ReviewModel(repo, "doc")
        val group = model.ready().groups.single()
        group.forEach { model.check(it.version, true) }
        val changed = group.last()
        repo.replaceProposal(changed.proposed.id, Body.Regimen(changed.regimen().copy(dose = Quantity("5000", "mg", null))))
        val now = model.ready { it.groups.single().last().version != changed.version }.groups.single()
        assertEquals(UiText(R.string.suggestion_changed), model.message.value)
        assertEquals(group.take(2).map { it.version }.toSet(), model.checked.value)
        model.acceptChecked(now)
        assertNull("the new dose was never seen, so it is not accepted", repo.get(changed.proposed.id))
    }

    @Test fun `accepting an old version changes nothing and says why`() = runTest {
        val model = ReviewModel(repo, "doc")
        val group = model.ready().groups.single()
        // The list on the screen is one step behind.
        repo.waiting.replaceAll { p -> if (p.proposed.id != group[0].proposed.id) p else p.copy(proposed = p.proposed.copy(envelope = p.proposed.envelope.copy(versionId = "newer"))) }
        model.accept(group[0])
        assertEquals(UiText(R.string.suggestion_changed), model.message.value)
        assertNull(repo.get(group[0].proposed.id))
        model.messageShown()
        model.reject(group[0])
        assertEquals(UiText(R.string.suggestion_changed), model.message.value)
        assertEquals("nothing was rejected either", 4, repo.waiting.size)
    }

    @Test fun `corrections are accepted together with the linked suggestions`() = runTest {
        val model = ReviewModel(repo, "doc")
        val group = model.ready().groups.single()
        val regimen = group.last()
        model.startEdit(regimen)
        model.set("dose", Quantity("1", "capsule", null))
        model.keepCorrection(regimen)
        assertTrue("a correction counts as checked", regimen.version in model.checked.value)
        group.take(2).forEach { model.check(it.version, true) }
        model.acceptChecked(group)
        assertEquals(Quantity("1", "capsule", null), (repo.get(regimen.proposed.id)!!.body as Body.Regimen).value.dose)
        assertNotNull(repo.get(group[0].proposed.id))
    }

    @Test fun `a correction does not carry over to a changed suggestion`() = runTest {
        val model = ReviewModel(repo, "doc")
        val regimen = model.ready().groups.single().last()
        model.startEdit(regimen)
        model.set("dose", Quantity("1", "capsule", null))
        model.keepCorrection(regimen)
        repo.replaceProposal(regimen.proposed.id, regimen.proposed.body)
        model.ready { it.groups.single().last().version != regimen.version }
        assertTrue(model.corrections.value.isEmpty())
        assertTrue(model.checked.value.isEmpty())
    }

    @Test fun `clearing a dose that changed elsewhere is refused`() = runTest {
        val model = todayModel()
        model.show(today.minusDays(2))
        val dose = model.ready { it.day == today.minusDays(2) }.doses.first { it.intake != null }
        val body = repo.get(dose.intake!!)!!.body
        repo.put(dose.intake!!, body)
        model.clear(dose) { error("must not succeed") }
        assertEquals(UiText(R.string.error_conflict), model.message.value)
        assertNotNull(repo.get(dose.intake!!))
    }

    @Test fun `erasing is offered only when the key is really gone`() {
        fun stepAfter(failure: Exception) = FakeRepository(SessionState.READY).let { broken ->
            broken.failure = failure
            OnboardingModel(fakeBackend(broken)).also { it.begin() }.state.value.step
        }
        assertEquals(OnboardingModel.Step.UNREADABLE, stepAfter(AppException.LocalDataLost("x")))
        listOf(AppException.StorageUnavailable("x"), AppException.Other("x"), SecureStoreException.Failed(), IllegalStateException()).forEach {
            assertEquals("$it", OnboardingModel.Step.UNAVAILABLE, stepAfter(it))
        }
    }

    @Test fun `recovery words are shown even when they cannot be kept`() {
        val failing = object : SecureStore by FakeSecureStore() {
            override fun set(name: String, value: ByteArray) = throw SecureStoreException.Failed()
        }
        val model = OnboardingModel(Backend(fresh, FakePasskeys, failing, isDemo = true))
        model.signUp(activity)
        assertEquals(12, model.state.value.words.size)
        assertEquals(OnboardingModel.Step.WORDS, model.state.value.step)
    }

    @Test fun `a new device can join without signing in, also after a restart`() {
        fresh.pending = "7Q4K-2MXD-9TRA-HW3P"
        fresh.answer = CompletableDeferred()
        val model = OnboardingModel(backend)
        model.begin()
        assertEquals(OnboardingModel.Step.JOIN, model.state.value.step)
        assertEquals("the same code is shown again", "7Q4K-2MXD-9TRA-HW3P", model.state.value.qr)
        fresh.answer.complete(true)
        assertEquals(OnboardingModel.Step.COMPARE, model.state.value.step)
        assertEquals(FakeRepository.FINGERPRINT, model.state.value.fingerprint)
    }

    @Test fun `cancelling a join goes back without an error`() {
        fresh.answer = CompletableDeferred()
        val model = OnboardingModel(backend)
        model.begin()
        model.join()
        model.cancelJoin()
        assertEquals(OnboardingModel.Step.WELCOME, model.state.value.step)
        assertNull(model.message.value)
        assertFalse(model.busy.value)
    }

    @Test fun `an account can be deleted before its records are opened`() {
        val model = OnboardingModel(backend)
        model.signIn(activity)
        model.askDelete()
        model.deleteAccount()
        assertEquals(SessionState.CLOSING, fresh.session)
        assertEquals(OnboardingModel.Step.ENDED, model.state.value.step)
        assertNotNull(model.state.value.closesAt)
    }

    @Test fun `adding a passkey says what it can do`() {
        val model = PasskeysModel(repo)
        model.add(fakeBackend(repo), activity)
        assertEquals(UiText(R.string.passkey_added), model.message.value)
        repo.passkeyUnlocks = false
        model.add(fakeBackend(repo), activity)
        assertEquals(UiText(R.string.passkey_added_sign_in_only), model.message.value)
    }

    @Test fun `a note belongs to whoever first wrote it`() = runTest {
        suspend fun agentOf(id: String) = repo.noteAgent(repo.get(id)!!)
        val lab = repo.waiting.first { it.authorIsAgent }
        assertEquals("Desk assistant", repo.noteAgent(lab.proposed))
        repo.accept(Reviewed(lab.proposed.id, lab.version, null))
        assertEquals("accepting does not make it the person's own", "Desk assistant", agentOf("lab"))
        val now = repo.get("lab")!!
        repo.save(now, now.body, "My own words")
        assertNull(agentOf("lab"))
        assertNull("the app's own scan", repo.noteAgent(repo.waiting.first { !it.authorIsAgent && it.proposed.envelope.note != null }.proposed))
    }

    @Test fun `an agent that repeats a person's note does not become its author`() = runTest {
        val record = repo.get("lab")!!
        repo.save(record, record.body, "Mine")
        val mine = repo.get("lab")!!
        val copied = mine.copy(envelope = mine.envelope.copy(version = mine.envelope.version + 1u, versionId = "x", recordedBy = "agent"))
        assertNull(repo.noteAgent(copied))
    }

    @Test fun `a replaced suggestion is marked even when nothing was ticked`() = runTest {
        val model = ReviewModel(repo, null)
        val old = model.ready().groups.flatten().first { it.authorIsAgent }
        assertTrue("nothing is marked at first", model.changed.value.isEmpty())
        repo.replaceProposal(old.proposed.id, old.proposed.body)
        val new = model.ready { d -> d.groups.flatten().none { it.version == old.version } }.groups.flatten().first { it.authorIsAgent }
        assertEquals(setOf(new.version), model.changed.value)
        assertEquals(UiText(R.string.suggestion_changed), model.message.value)
    }
}
