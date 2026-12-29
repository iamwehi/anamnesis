package app.anamnesis

import java.time.format.FormatStyle
import java.time.format.DateTimeFormatter
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import app.anamnesis.data.Backend
import app.anamnesis.data.Passkeys
import app.anamnesis.data.fuzzy
import java.io.ByteArrayOutputStream
import java.time.LocalDate
import java.time.YearMonth
import java.time.ZoneId
import uniffi.anamnesis_core.*
import uniffi.anamnesis_core.Collection
import uniffi.anamnesis_ffi.AgentGrant
import uniffi.anamnesis_ffi.Agent
import uniffi.anamnesis_ffi.Proposal
import uniffi.anamnesis_ffi.RecordConflict
import uniffi.anamnesis_ffi.ScanFile
import uniffi.anamnesis_ffi.SecureStore

class FakeSecureStore : SecureStore {
    private val values = mutableMapOf<String, ByteArray>()
    override fun get(name: String) = values[name]
    override fun set(name: String, value: ByteArray) { values[name] = value }
    override fun remove(name: String) { values.remove(name) }
}

object FakePasskeys : Passkeys {
    override suspend fun create(activity: android.app.Activity, optionsJson: String) = "{}"
    override suspend fun get(activity: android.app.Activity, optionsJson: String) = "{}"
}

fun fakeBackend(repo: FakeRepository) = Backend(repo, FakePasskeys, FakeSecureStore(), isDemo = true, ::samplePaper)

private fun t(text: String) = Term(text, null, emptyList())
private fun q(value: String, unit: String) = Quantity(value, unit, null)
private fun daily(vararg times: String) = Schedule(ScheduleKind.Daily(times.toList(), emptyList()), null)

/** An invented person. The medicines do not exist. */
fun FakeRepository.fill(): FakeRepository = apply {
    val zone = ZoneId.systemDefault()
    val today = now().atZone(zone).toLocalDate()
    fun ago(days: Int) = today.minusDays(days.toLong())
    fun at(day: LocalDate, hour: Int = 9) = day.atTime(hour, 0).atZone(zone).toInstant()
    val self = Source(SourceKind.MYSELF, null, null)
    val doctor = Source(SourceKind.CLINICIAN, "dr", null)

    put("clinic", Body.Provider(Provider("Riverside Clinic", ProviderKind.CLINIC, null, null, "12 Example Street", emptyList())))
    put("dr", Body.Provider(Provider("Dr Example", ProviderKind.CLINICIAN, t("General practice"), "clinic", null, listOf("en"))))
    put("pressure", Body.Condition(Condition(t("High blood pressure"), ConditionStatus.ACTIVE, fuzzy(YearMonth.from(ago(70))), null, null, "v1")), source = doctor)
    put("asthma", Body.Condition(Condition(t("Asthma"), ConditionStatus.RULED_OUT, null, null, null, null)), source = doctor)
    put("allergy", Body.Allergy(Allergy(t("Samplicillin"), ReactionKind.ALLERGY, t("Hives"), Severity.MODERATE, Certainty.CONFIRMED, FuzzyDate("2009", null, Precision.YEAR, null), ActiveStatus.ACTIVE)), source = self)
    put("latex", Body.Allergy(Allergy(t("Latex"), ReactionKind.INTOLERANCE, t("Itchy skin"), Severity.MILD, Certainty.SUSPECTED, null, ActiveStatus.ACTIVE)), source = self)

    put("v1", Body.Visit(Visit(fuzzy(ago(26)), "dr", VisitMode.IN_PERSON, null, listOf("pressure"), t("Blood pressure high on three readings. Start treatment."), listOf("pressure"))), source = doctor)
    put("p1", Body.Product(Product(t("Examplol Daily"), listOf(Ingredient(t("Examplol"), q("10", "mg"))), ProductForm.TABLET, "US", ProductCategory.PRESCRIPTION)))
    put("c1", Body.Course(Course(listOf(t("Examplol")), listOf("pressure"), "dr", "Three months, then review")))
    put("r1", Body.Regimen(Regimen("c1", RegimenChange.START, fuzzy(ago(25)), "p1", q("20", "mg"), t("By mouth"), daily("08:00"), t("2 tablets every morning"), "Blood pressure was high", listOf("pressure"), Decider.Provider("dr"), "v1")), source = doctor)
    put("dizzy", Body.Symptom(Symptom(t("Dizziness"), fuzzy(ago(22)), null, null, "Mostly when standing up", listOf("c1"), daily("20:00"))), at = at(ago(22)))
    put("headache", Body.Symptom(Symptom(t("Headache"), null, null, t("Forehead"), null, emptyList(), null)), at = at(ago(60)))
    put("v2", Body.Visit(Visit(fuzzy(ago(13)), "dr", VisitMode.PHONE, null, listOf("dizzy"), t("Lower the dose and see whether the dizziness settles."), emptyList())), source = doctor)
    put("r2", Body.Regimen(Regimen("c1", RegimenChange.DECREASE, fuzzy(ago(12)), "p1", q("10", "mg"), t("By mouth"), daily("08:00"), t("1 tablet every morning"), "Side effect", listOf("dizzy"), Decider.Provider("dr"), "v2")), source = doctor)

    put("p2", Body.Product(Product(null, listOf(Ingredient(t("Demozine"), q("5", "mg"))), ProductForm.CAPSULE, null, ProductCategory.PRESCRIPTION)))
    put("c2", Body.Course(Course(listOf(t("Demozine")), emptyList(), null, null)))
    put("r3", Body.Regimen(Regimen("c2", RegimenChange.START, fuzzy(ago(40)), "p2", null, null, Schedule(ScheduleKind.Daily(emptyList(), listOf(Meal.DINNER)), null), null, null, emptyList(), Decider.Unknown, null)))
    put("p3", Body.Product(Product(t("Testaminol"), listOf(Ingredient(t("Testaminol"), q("200", "mg"))), ProductForm.TABLET, null, ProductCategory.OVER_THE_COUNTER)))
    put("c3", Body.Course(Course(listOf(t("Testaminol")), listOf("headache"), null, null)))
    put("r4", Body.Regimen(Regimen("c3", RegimenChange.START, fuzzy(ago(60)), "p3", q("1", "tablet"), null, Schedule(ScheduleKind.AsNeeded("headache", 6u, q("4", "tablets")), null), null, null, emptyList(), Decider.Myself, null)))
    put("c4", Body.Course(Course(listOf(t("Vitamin sample")), emptyList(), null, null)))
    put("r5", Body.Regimen(Regimen("c4", RegimenChange.START, fuzzy(ago(200)), null, q("1", "capsule"), null, daily("09:00"), null, null, emptyList(), Decider.Myself, null)))
    put("r6", Body.Regimen(Regimen("c4", RegimenChange.STOP, fuzzy(ago(90)), null, null, null, null, null, "Blood level was back to normal", emptyList(), Decider.Myself, null)))
    put("i1", Body.Intake(Intake("p3", null, null, null, fuzzy(ago(31).atTime(21, 0)), IntakeStatus.TAKEN, q("1", "tablet"), IntakeReason.Text(t("Headache")), IntakeEffect.HELPED)))

    // Doses: mostly taken, one skipped, one never logged.
    for (days in 1..11) {
        if (days == 6) continue
        val planned = ago(days).atTime(8, 0).atZone(zone).toInstant()
        val skipped = days == 3
        put("dose-$days", Body.Intake(Intake("p1", "c1", "r2", planned.toEpochMilli(), fuzzy(planned, zone), if (skipped) IntakeStatus.SKIPPED else IntakeStatus.TAKEN, if (skipped) null else q("10", "mg"), if (skipped) IntakeReason.Text(t("Felt sick")) else null, null)), at = planned)
    }
    // Days without an entry stay empty.
    mapOf(22 to 4, 21 to 5, 20 to 6, 19 to 6, 17 to 7, 16 to 7, 15 to 6, 14 to 7, 11 to 6, 10 to 5, 9 to 5, 8 to 4, 5 to 3, 4 to 2, 3 to 2, 2 to 1, 1 to 0).forEach { (days, severity) ->
        put("e-$days", Body.SymptomEntry(SymptomEntry("dizzy", fuzzy(ago(days).atTime(20, 5)), severity.toUByte(), null, if (days == 16) listOf(t("Hot day")) else emptyList(), emptyList())), at = at(ago(days), 20))
    }

    mapOf(28 to 4, 27 to 3, 23 to 5, 22 to 6, 18 to 2, 12 to 6, 11 to 4, 6 to 3, 2 to 4).forEach { (days, severity) ->
        put("h-$days", Body.SymptomEntry(SymptomEntry("headache", fuzzy(ago(days).atTime(18, 30)), severity.toUByte(), null, emptyList(), emptyList())), at = at(ago(days), 18), note = if (days == 12) "After a bad night" else null)
    }

    put("sleep", Body.Symptom(Symptom(t("Poor sleep"), null, null, null, null, emptyList(), null)), at = at(ago(14)))
    mapOf(14 to 5, 13 to 4, 12 to 6, 8 to 3, 4 to 2).forEach { (days, severity) ->
        put("s-$days", Body.SymptomEntry(SymptomEntry("sleep", fuzzy(ago(days).atTime(7, 45)), severity.toUByte(), null, emptyList(), emptyList())), at = at(ago(days), 7))
    }

    put("rec", Body.Recommendation(Recommendation("dr", "v2", RecommendationKind.TEST, t("Repeat the blood test in three months"), listOf("pressure"), fuzzy(YearMonth.from(today.plusDays(75))), null, RecommendationStatus.PLANNED, null, listOf("a2"), emptyList())), source = doctor)
    put("rec2", Body.Recommendation(Recommendation("dr", "v2", RecommendationKind.RETURN_IF, t("Come back if you faint or the dizziness gets worse"), emptyList(), null, null, RecommendationStatus.OPEN, null, emptyList(), emptyList())), source = doctor)
    put("a1", Body.Appointment(Appointment("dr", AppointmentKind.FOLLOW_UP, fuzzy(today.plusDays(9).atTime(10, 30)), AppointmentStatus.BOOKED, listOf("pressure"), listOf("Bring the home readings"), listOf(Question("Do I still need this medicine?", null), Question("Can I take it in the evening?", null)), null, null)))
    put("a2", Body.Appointment(Appointment(null, AppointmentKind.TEST, fuzzy(YearMonth.from(today.plusDays(75))), AppointmentStatus.TO_BOOK, listOf("rec"), emptyList(), emptyList(), null, null)))
    put("lab", Body.LabResult(LabResult(t("Potassium"), ResultValue.Number(q("4.1", "mmol/L")), "3.5–5.1", ResultFlag.NORMAL, fuzzy(ago(27)), fuzzy(ago(26)), "clinic", null, null, "v1")), source = doctor)
    put("inr", Body.LabResult(LabResult(t("INR"), ResultValue.Number(q("1.1", "1")), null, null, fuzzy(ago(27)), null, "clinic", null, null, "v1")), source = doctor)
    put("bp", Body.Measurement(Measurement(t("Blood pressure, upper"), q("128", "mmHg"), fuzzy(ago(2).atTime(7, 40)), null, "At rest, left arm")))
    put("none", Body.SectionStatus(SectionStatus(RecordKind.PROCEDURE, Known.NONE_KNOWN, at(ago(26)).toEpochMilli())))
    put("private", Body.Condition(Condition(t("Low mood"), ConditionStatus.RESOLVED, FuzzyDate("2021-03", null, Precision.SEASON, null), FuzzyDate("2022", null, Precision.YEAR, null), null, null)), Collection.SENSITIVE)

    put("doc", Body.Document(Document("Prescription", "Prescription from Dr Example", fuzzy(ago(1)), "dr", "en", listOf(FileRef("blob", "0".repeat(64), "image/png", 1u)), 1u, null, null)), source = Source(SourceKind.DOCUMENT, null, null))
    files["doc"] = listOf(ScanFile("prescription.png", "image/png", paper()))
    proposePrescription("doc")
    val agent = Envelope("lab", Collection.GENERAL, 2u, null, FakeRepository.newId(), at(ago(0)).toEpochMilli(), at(ago(26)).toEpochMilli(), "agent", self, RecordState.PROPOSED, emptyList(), "The unit on the report is mmol/L and it was taken fasting.")
    val lab = versions.getValue("lab").last()
    waiting += Proposal(Record(agent, Body.LabResult((lab.body as Body.LabResult).value.copy(method = "Fasting sample"))), lab, "Desk assistant")

    val bp = versions.getValue("bp").last()
    val theirs = bp.copy(envelope = bp.envelope.copy(versionId = FakeRepository.newId(), recordedAt = at(ago(1), 18).toEpochMilli()), body = Body.Measurement((bp.body as Body.Measurement).value.copy(value = q("182", "mmHg"))))
    clashes += RecordConflict("bp", bp, theirs)

    agents += Agent("agent", "Desk assistant", listOf(AgentGrant(Collection.GENERAL, true)), at(ago(4)).toEpochMilli(), at(today.plusDays(26)).toEpochMilli(), false)
    agents += Agent("old-agent", "Trial assistant", listOf(AgentGrant(Collection.GENERAL, false)), at(ago(20)).toEpochMilli(), at(ago(13)).toEpochMilli(), true)
}

private fun nextVisit(today: LocalDate) = today.plusDays(21)

/** What a scan finds on [paper]: a medicine with a dose nobody could read, and the next appointment. */
fun FakeRepository.proposePrescription(document: String): List<String> {
    val scan = Source(SourceKind.AI_SCAN, null, 0.82)
    val ids = List(4) { FakeRepository.newId() }
    val today = now().atZone(ZoneId.systemDefault()).toLocalDate()
    val bodies = listOf(
        Body.Product(Product(null, listOf(Ingredient(t("Placebex"), q("250", "mg"))), ProductForm.CAPSULE, null, ProductCategory.PRESCRIPTION)),
        Body.Course(Course(listOf(t("Placebex")), emptyList(), "dr", null)),
        Body.Regimen(Regimen(ids[1], RegimenChange.START, fuzzy(today), ids[0], null, t("By mouth"), Schedule(ScheduleKind.Daily(listOf("08:00", "20:00"), emptyList()), ScheduleEnd.AfterDays(7u)), t("Take at 8:00 and 20:00 for 7 days"), null, emptyList(), Decider.Provider("dr"), null)),
        Body.Appointment(Appointment("dr", AppointmentKind.FOLLOW_UP, fuzzy(nextVisit(today).atTime(10, 30)), AppointmentStatus.BOOKED, emptyList(), emptyList(), emptyList(), null, null)),
    )
    ids.zip(bodies) { id, body ->
        waiting += Proposal(Record(Envelope(id, Collection.GENERAL, 1u, null, FakeRepository.newId(), now().toEpochMilli(), now().toEpochMilli(), "this-device", scan, RecordState.PROPOSED, listOf(document), if (body is Body.Regimen) "The paper does not say when to start. Today was filled in." else null), body), null, null)
    }
    return ids
}

fun samplePaper() = ScanFile("paper.png", "image/png", paper())

/** A drawn, made-up prescription. */
fun paper(): ByteArray {
    val page = Bitmap.createBitmap(900, 700, Bitmap.Config.ARGB_8888)
    val canvas = Canvas(page)
    canvas.drawColor(Color.rgb(252, 251, 246))
    val ink = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.rgb(30, 34, 48); textSize = 40f }
    val small = Paint(ink).apply { textSize = 30f }
    canvas.drawText("Riverside Clinic", 60f, 90f, Paint(ink).apply { textSize = 52f; isFakeBoldText = true })
    canvas.drawText("Dr Example · General practice", 60f, 145f, small)
    canvas.drawLine(60f, 175f, 840f, 175f, small)
    canvas.drawText("Placebex 250 mg capsules", 60f, 270f, ink)
    canvas.drawText("Take       at 8:00 and 20:00", 60f, 340f, ink)
    canvas.drawText("for 7 days", 60f, 400f, ink)
    canvas.drawText("Next visit: ${nextVisit(LocalDate.now()).format(DateTimeFormatter.ofLocalizedDate(FormatStyle.LONG))}, 10:30", 60f, 490f, small)
    // The smudge over the amount.
    canvas.drawOval(150f, 300f, 235f, 356f, Paint().apply { color = Color.rgb(120, 120, 135) })
    canvas.drawText("Invented sample. Not a real prescription.", 60f, 640f, small)
    return ByteArrayOutputStream().also { page.compress(Bitmap.CompressFormat.PNG, 100, it) }.toByteArray()
}
