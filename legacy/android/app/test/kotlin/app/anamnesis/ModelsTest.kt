package app.anamnesis

import app.anamnesis.data.fuzzy
import app.anamnesis.ui.screens.entry
import app.anamnesis.ui.screens.feltLately
import app.anamnesis.ui.screens.StrengthModel
import app.anamnesis.ui.kit.loggedRuns
import app.anamnesis.forms.forms
import uniffi.anamnesis_ffi.ScanFile
import app.anamnesis.ui.screens.comingUp
import app.anamnesis.ui.screens.ScanModel
import app.anamnesis.ui.screens.RecordsModel
import app.anamnesis.ui.screens.HomeModel
import app.anamnesis.ui.screens.paper
import app.anamnesis.ui.screens.thingsFound
import app.anamnesis.ui.screens.Thing
import app.anamnesis.ui.screens.GroupModel
import app.anamnesis.ui.screens.Group
import androidx.test.ext.junit.runners.AndroidJUnit4
import uniffi.anamnesis_ffi.Proposal
import uniffi.anamnesis_ffi.SecureStoreException
import app.anamnesis.data.noteAgent
import app.anamnesis.data.save
import uniffi.anamnesis_ffi.Reviewed
import app.anamnesis.data.id
import app.anamnesis.data.kind
import app.anamnesis.text.UiText
import app.anamnesis.ui.screens.AddMedicineModel
import app.anamnesis.ui.screens.ApproveModel
import app.anamnesis.ui.screens.ChangeMedicineModel
import app.anamnesis.ui.screens.OnboardingModel
import app.anamnesis.ui.screens.RecordFormModel
import app.anamnesis.ui.screens.ReviewModel
import app.anamnesis.ui.screens.SymptomModel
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

    @Test fun `a new medicine is saved as linked records`() = runTest {
        val model = AddMedicineModel(repo)
        model.ready()
        model.save(false) {}
        assertEquals("nothing is saved without a name", emptyList<Any>(), repo.lastDrafts)
        assertTrue("name" in model.problems.value)
        model.set("name", "Newdrug")
        model.set("schedule", Schedule(ScheduleKind.Daily(listOf("08:00"), emptyList()), null))
        var saved: Record? = null
        model.save(sensitive = true) { all -> saved = all.first { it.body is Body.Course } }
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

    private fun entries() = repo.versions.values.map { it.last() }.filter { it.envelope.state == RecordState.CONFIRMED && it.body is Body.SymptomEntry }
    private fun symptoms() = repo.versions.values.map { it.last() }.filter { it.envelope.state == RecordState.CONFIRMED && it.body is Body.Symptom }

    @Test fun `one tap on a number saves one entry, and another number corrects it`() = runTest {
        val (before, known) = entries().size to symptoms().size
        val model = StrengthModel(repo, null, "Nausea") { noon }
        model.choose(4)
        assertEquals(listOf(before + 1, known + 1), listOf(entries().size, symptoms().size))
        assertEquals(fuzzy(noon), model.noted.value.entry!!.entry.happenedAt)
        model.choose(7)
        assertEquals("not a second entry", listOf(before + 1, known + 1), listOf(entries().size, symptoms().size))
        assertEquals(7, model.noted.value.severity)
        model.finish("After lunch", null) {}
        assertEquals("After lunch", model.noted.value.entry!!.envelope.note)
        model.undo()
        assertEquals("nothing stays of a symptom made by mistake", listOf(before, known), listOf(entries().size, symptoms().size))
        assertNull(model.message.value)
        model.choose(2)
        assertEquals(before + 1, entries().size)
    }

    @Test fun `a symptom that is gone keeps its strength, and feeling it again means it is not over`() = runTest {
        fun ended() = (repo.versions.getValue("dizzy").last().body as Body.Symptom).value.ended
        val model = StrengthModel(repo, "dizzy", null) { noon }
        model.choose(5)
        model.gone()
        assertEquals(5, model.noted.value.severity)
        assertEquals(fuzzy(today), ended())
        model.undo()
        assertNull(ended())
        val count = entries().size
        StrengthModel(repo, "dizzy", null) { noon }.gone()
        assertEquals("gone without a number is an entry of zero", 0, entries().maxBy { it.envelope.recordedAt }.entry.severity!!.toInt())
        StrengthModel(repo, "dizzy", null) { noon }.choose(3)
        assertNull(ended())
        assertEquals(count + 2, entries().size)
    }

    @Test fun `an entry of a sensitive symptom is sensitive too`() = runTest {
        repo.put("private-symptom", Body.Symptom(Symptom(Term("Test", null, emptyList()), null, null, null, null, emptyList(), null)), Collection.SENSITIVE)
        val model = StrengthModel(repo, "private-symptom", null) { noon }
        model.choose(3)
        assertEquals(Collection.SENSITIVE, model.noted.value.entry!!.envelope.collection)
    }

    @Test fun `home shows what was noted in the last 30 days, and leaves empty days empty`() = runTest {
        val from = today.minusDays(29)
        val felt = repo.feltLately(from, today)
        assertEquals(listOf("dizzy", "headache", "sleep"), felt.map { it.symptom.id })
        assertEquals(4, felt[1].days[today.minusDays(2)])
        assertFalse(today.minusDays(3) in felt[1].days)
        assertTrue(loggedRuns(felt[1].days).none { run -> run.zipWithNext().any { (a, b) -> a.first.plusDays(1) != b.first } })
        assertTrue("longer ago is not now", repo.feltLately(today.plusDays(40), today.plusDays(69)).isEmpty())
    }

    @Test fun `the chart leaves days without an entry out`() = runTest {
        val data = SymptomModel(repo, "dizzy") { today }.ready()!!
        assertFalse(today.minusDays(18) in data.days)
        assertEquals("0 is an entry", 0, data.days[today.minusDays(1)])
        assertTrue(today.minusDays(12) in data.changes.map { it.day })
        assertEquals(data.days.size, data.stats.daysLogged.toInt())
    }

    @Test fun `an agent gets only the chosen collections and an end`() = runTest {
        val model = ApproveModel(repo) { noon }
        model.find("7Q4K")
        val preview = (model.step.value as ApproveModel.Step.Decide).preview
        model.approve(preview, setOf(Collection.GENERAL), canPropose = true, days = 7)
        assertEquals(Triple("pair-1", listOf(AgentGrant(Collection.GENERAL, true)), noon.plus(Duration.ofDays(7)).toEpochMilli()), repo.approved)
        assertEquals(FakeRepository.FINGERPRINT, (model.step.value as ApproveModel.Step.Done).words)
    }

    private val fresh = FakeRepository(SessionState.NO_ACCOUNT)
    private val backend = fakeBackend(fresh)
    private val activity = android.app.Activity()

    // Round 2: what was on the screen is what counts.

    private val Proposal.version get() = proposed.envelope.versionId
    private fun Proposal.regimen() = (proposed.body as Body.Regimen).value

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

    @Test fun `a note belongs to whoever first wrote it`() = runTest {
        suspend fun agentOf(id: String) = repo.noteAgent(repo.get(id)!!)
        val lab = repo.waiting.first { it.agentName != null }
        assertEquals("Desk assistant", repo.noteAgent(lab.proposed))
        repo.accept(Reviewed(lab.proposed.id, lab.version, null))
        assertEquals("accepting does not make it the person's own", "Desk assistant", agentOf("lab"))
        val now = repo.get("lab")!!
        repo.save(now, now.body, "My own words")
        assertNull(agentOf("lab"))
        assertNull("the app's own scan", repo.noteAgent(repo.waiting.first { it.agentName == null && it.proposed.envelope.note != null }.proposed))
    }

    @Test fun `an agent that repeats a person's note does not become its author`() = runTest {
        val record = repo.get("lab")!!
        repo.save(record, record.body, "Mine")
        val mine = repo.get("lab")!!
        val copied = mine.copy(envelope = mine.envelope.copy(version = mine.envelope.version + 1u, versionId = "x", recordedBy = "agent"))
        assertNull(repo.noteAgent(copied))
    }


    // Scanning and checking.

    @Test fun `none known is recorded and then changed, not repeated`() = runTest {
        repo.versions.keys.removeAll(setOf("allergy", "latex"))
        val model = GroupModel(repo, Group.ALLERGIES)
        assertEquals(Known.NOT_ASKED, model.ready().allergies)
        model.answerAllergies(Known.NONE_KNOWN)
        model.ready { it.allergies == Known.NONE_KNOWN }
        model.answerAllergies(Known.DECLINED)
        model.ready { it.allergies == Known.DECLINED }
        assertEquals(1, repo.list(RecordKind.SECTION_STATUS).count { (it.body as Body.SectionStatus).value.section == RecordKind.ALLERGY })
    }

    private val Thing.kinds get() = parts.map { it.proposed.body.kind() }
    private val Thing.last get() = parts.last()

    @Test fun `a medicine is one thing, and a dose nobody could read is asked about`() = runTest {
        val model = ReviewModel(repo, "doc")
        val data = model.ready()
        assertEquals(listOf(listOf(RecordKind.APPOINTMENT)), data.clear.map { it.kinds })
        val medicine = data.unsure.single()
        assertEquals(listOf(RecordKind.COURSE, RecordKind.PRODUCT, RecordKind.REGIMEN), medicine.kinds)
        // One tap saves what is clear, and only that.
        model.save(data.clear)
        assertEquals(1, model.saved.value.size)
        assertNull(repo.get(medicine.last.proposed.id))
        val next = model.ready { it.clear.isEmpty() }.unsure.single()
        model.askDose(next)
        assertTrue(model.editing.value!!.doseOnly)
        model.set(next.last.version, "dose", Quantity("1", "capsule", null))
        model.save(listOf(next))
        assertEquals(Quantity("1", "capsule", null), (repo.get(next.last.proposed.id)!!.body as Body.Regimen).value.dose)
        assertNotNull(repo.get(next.main.proposed.id))
        assertTrue(model.ready { it.unsure.isEmpty() }.clear.isEmpty())
        assertEquals(4, model.saved.value.size)
    }

    @Test fun `a dose that is not known is saved as unknown`() = runTest {
        val model = ReviewModel(repo, "doc")
        val medicine = model.ready().unsure.single()
        model.askDose(medicine)
        model.save(listOf(medicine))
        assertNull((repo.get(medicine.last.proposed.id)!!.body as Body.Regimen).value.dose)
    }

    @Test fun `only what is new and without doubt is clear`() = runTest {
        fun clear() = thingsFound(repo.waiting.filter { it.paper() == "doc" }).filter { it.isClear }.size
        assertEquals(1, clear())
        repo.waiting.replaceAll { p -> if (p.proposed.body !is Body.Appointment) p else p.copy(proposed = p.proposed.copy(envelope = p.proposed.envelope.copy(note = "The year was guessed."))) }
        assertEquals("a guess is asked about", 0, clear())
        assertTrue("an agent's suggestion is always asked about", thingsFound(repo.waiting.filter { it.agentName != null }).none { it.isClear })
        repo.waiting.replaceAll { p -> if (p.proposed.body !is Body.Appointment) p else p.copy(proposed = p.proposed.copy(envelope = p.proposed.envelope.copy(note = null)), current = p.proposed) }
        assertEquals("so is a change to what is already known", 0, clear())
    }

    @Test fun `what needs something unclear waits for it`() = runTest {
        val medicine = repo.waiting.first { it.proposed.body is Body.Course }.proposed.id
        repo.waiting.replaceAll { p -> (p.proposed.body as? Body.Appointment)?.let { p.copy(proposed = p.proposed.copy(body = Body.Appointment(it.value.copy(reasons = listOf(medicine))))) } ?: p }
        val data = ReviewModel(repo, "doc").ready()
        assertTrue(data.clear.isEmpty())
        assertEquals("the medicine is asked about first", medicine, data.unsure.first().main.proposed.id)
    }

    @Test fun `a corrected suggestion is saved with the correction`() = runTest {
        val model = ReviewModel(repo, null)
        val thing = model.ready().unsure.single()
        model.startEdit(thing)
        model.set(thing.main.version, "method", "Corrected")
        model.save(listOf(thing))
        val result = (repo.get("lab")!!.body as Body.LabResult).value
        assertEquals("Corrected", result.method)
        assertEquals("the lab is kept", "clinic", result.lab)
    }

    @Test fun `a suggestion that changes underneath is asked about, without the old corrections`() = runTest {
        val model = ReviewModel(repo, "doc")
        val visit = model.ready().clear.single()
        model.startEdit(visit)
        model.keepCorrection(visit)
        assertEquals(visit.versions.toSet(), model.corrections.value.keys)
        repo.replaceProposal(visit.main.proposed.id, visit.main.proposed.body)
        val now = model.ready { d -> d.clear.isEmpty() }
        assertEquals(UiText(R.string.suggestion_changed), model.message.value)
        assertTrue(model.corrections.value.isEmpty())
        assertEquals(1, model.changed.value.size)
        // The list on the screen was one step behind.
        model.messageShown()
        model.save(listOf(visit))
        assertEquals(UiText(R.string.suggestion_changed), model.message.value)
        assertNull("the new one was never seen, so it is not saved", repo.get(visit.main.proposed.id))
        model.messageShown()
        model.leaveOut(visit)
        assertEquals(UiText(R.string.suggestion_changed), model.message.value)
        assertEquals("nothing was thrown away either", 5, repo.waiting.size)
        assertEquals(2, now.unsure.size)
    }

    @Test fun `leaving out a medicine leaves out its box and instructions`() = runTest {
        val model = ReviewModel(repo, "doc")
        model.leaveOut(model.ready().unsure.single())
        assertEquals(setOf(RecordKind.APPOINTMENT), repo.waiting.filter { it.agentName == null }.map { it.proposed.body.kind() }.toSet())
    }

    @Test fun `home shows what waits and at most three things to come`() = runTest {
        val data = HomeModel(repo) { today }.ready()
        assertEquals("one paper, one agent, one record in two versions", 3, data.waiting.count)
        assertEquals(2, data.waiting.papers.single().second)
        assertEquals("the next visit first; a planned test is not named twice", listOf("a1", "a2"), data.coming.map { it.id })
        val many = (1..5).map { repo.put("more-$it", Body.Appointment((repo.get("a2")!!.body as Body.Appointment).value)) }
        assertEquals(3, comingUp(repo.list(RecordKind.APPOINTMENT) + many, emptyList(), today).size)
        assertEquals("yesterday is not coming up", emptyList<String>(), comingUp(listOf(repo.get("a1")!!), emptyList(), today.plusDays(10)).map { it.id })
    }

    @Test fun `an empty account shows only the two buttons`() = runTest {
        assertTrue(HomeModel(FakeRepository()) { today }.ready().empty)
        assertFalse(HomeModel(repo) { today }.ready().empty)
    }

    @Test fun `records name no empty group but allergies, and no stopped medicine`() = runTest {
        assertEquals(listOf(Group.ALLERGIES), RecordsModel(FakeRepository()).ready().lines.map { it.group })
        val medicines = RecordsModel(repo).ready().lines.first { it.group == Group.MEDICINES }
        assertEquals(setOf("c1", "c2", "c3"), medicines.short.map { it.id }.toSet())
    }

    @Test fun `every kind that can be added is in one group`() {
        val grouped = Group.entries.flatMap { it.kinds }
        assertEquals(grouped.size, grouped.toSet().size)
        // These come with a medicine or a symptom. Doses are no longer written down by hand.
        assertEquals(forms.keys - setOf(RecordKind.PRODUCT, RecordKind.REGIMEN, RecordKind.INTAKE, RecordKind.SYMPTOM_ENTRY), grouped.toSet() - setOf(RecordKind.COURSE, RecordKind.DOCUMENT) - (setOf(RecordKind.COURSE, RecordKind.DOCUMENT) - forms.keys) + (setOf(RecordKind.COURSE, RecordKind.DOCUMENT) intersect forms.keys))
    }

    @Test fun `a scan that fails keeps the pages`() = runTest {
        val model = ScanModel(repo)
        model.add(ScanFile("a.jpg", "image/jpeg", byteArrayOf(1)))
        repo.failure = AppException.Offline()
        model.read(false) { error("must not succeed") }
        assertFalse(model.reading.value)
        assertEquals(1, model.files.value.size)
        assertEquals("the reason stays on the page", UiText(R.string.error_offline), model.problem.value)
        assertNull("not said twice", model.message.value)
        repo.failure = null
        model.read(false) {}
        assertNull("gone with the next try", model.problem.value)
        var kept: String? = null
        model.keep("Document", "Document", true) { kept = it }
        assertEquals(Collection.SENSITIVE, repo.get(kept!!)!!.envelope.collection)
    }
}
