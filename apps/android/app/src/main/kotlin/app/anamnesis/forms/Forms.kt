package app.anamnesis.forms

import app.anamnesis.R
import app.anamnesis.data.term
import app.anamnesis.data.unknownDate
import app.anamnesis.text.label
import uniffi.anamnesis_core.*

private inline fun <reified E : Enum<E>> choice(optional: Boolean = false, noinline label: (E) -> Int): Input.Choice =
    Input.Choice(enumValues<E>().toList(), { label(it as E) }, optional)

private val providers = Input.Links(listOf(RecordKind.PROVIDER), many = false)
private val visits = Input.Links(listOf(RecordKind.VISIT), many = false)
private val problems = Input.Links(listOf(RecordKind.CONDITION, RecordKind.SYMPTOM), many = true)
private fun one(id: String?) = listOfNotNull(id)
private val codedTerms: (List<Term>) -> List<String> = { terms -> terms.map { it.text } }
private fun terms(lines: List<String>, old: List<Term>?) = lines.mapNotNull { line -> term(line, old?.find { it.text == line }) }

/** Forms for every record type the app can edit. Wearable types are not part of version 1. */
val forms: Map<RecordKind, Form> = listOf(
    Form(
        RecordKind.PRODUCT,
        listOf(
            Field("brand", R.string.field_brand, Input.Line()),
            Field("ingredients", R.string.field_ingredients, Input.Contents, required = true),
            Field("form", R.string.field_form, choice<ProductForm>(label = ProductForm::label)),
            Field("category", R.string.field_category, choice<ProductCategory>(label = ProductCategory::label)),
            Field("country", R.string.field_country_sold, Input.Line()),
        ),
        mapOf("form" to ProductForm.TABLET, "category" to ProductCategory.UNKNOWN),
        { (it as Body.Product).value.run { mapOf("brand" to brand?.text, "ingredients" to ingredients, "form" to form, "category" to category, "country" to country) } },
        { v, old ->
            val o = (old as Body.Product?)?.value
            Body.Product(Product(v.term("brand", o?.brand), v.ingredients("ingredients"), v.choice("form"), v.text("country"), v.choice("category")))
        },
    ),
    Form(
        RecordKind.COURSE,
        listOf(
            Field("ingredients", R.string.field_ingredients, Input.Lines, required = true, help = R.string.help_one_per_line),
            Field("reasons", R.string.field_treats, problems),
            Field("startedBy", R.string.field_started_by, providers),
            Field("goal", R.string.field_goal, Input.Line()),
        ),
        emptyMap(),
        { (it as Body.Course).value.run { mapOf("ingredients" to codedTerms(ingredients), "reasons" to reasons, "startedBy" to one(startedBy), "goal" to goal) } },
        { v, old -> Body.Course(Course(terms(v.lines("ingredients"), (old as Body.Course?)?.value?.ingredients), v.ids("reasons"), v.oneId("startedBy"), v.text("goal"))) },
    ),
    Form(
        RecordKind.REGIMEN,
        listOf(
            Field("course", R.string.kind_course, Input.Links(listOf(RecordKind.COURSE), many = false), required = true),
            Field("change", R.string.field_change, choice<RegimenChange>(label = RegimenChange::label)),
            Field("effectiveFrom", R.string.field_effective_from, Input.Date(), required = true),
            Field("product", R.string.kind_product, Input.Links(listOf(RecordKind.PRODUCT), many = false)),
            Field("dose", R.string.field_dose, Input.Amount(), help = R.string.help_dose),
            Field("route", R.string.field_route, Input.Line()),
            Field("schedule", R.string.field_schedule, Input.Timing),
            Field("instructions", R.string.field_instructions, Input.Line(multiline = true), help = R.string.help_instructions),
            Field("reason", R.string.field_change_reason, Input.Line()),
            Field("becauseOf", R.string.field_because_of, Input.Links(listOf(RecordKind.SYMPTOM, RecordKind.LAB_RESULT, RecordKind.ALLERGY, RecordKind.CONDITION, RecordKind.MEASUREMENT), many = true)),
            Field("decidedBy", R.string.field_decided_by, Input.DecidedBy),
            Field("decidedIn", R.string.field_decided_in, visits),
        ),
        mapOf("change" to RegimenChange.START, "decidedBy" to Decider.Unknown),
        {
            (it as Body.Regimen).value.run {
                mapOf(
                    "course" to one(course), "change" to change, "effectiveFrom" to effectiveFrom, "product" to one(product), "dose" to dose, "route" to route?.text,
                    "schedule" to schedule, "instructions" to instructions?.text, "reason" to reason, "becauseOf" to becauseOf, "decidedBy" to decidedBy, "decidedIn" to one(decidedIn),
                )
            }
        },
        { v, old ->
            val o = (old as Body.Regimen?)?.value
            Body.Regimen(
                Regimen(
                    checkNotNull(v.oneId("course")), v.choice("change"), v.date("effectiveFrom") ?: unknownDate, v.oneId("product"), v.amount("dose"), v.term("route", o?.route),
                    v["schedule"] as Schedule?, v.term("instructions", o?.instructions), v.text("reason"), v.ids("becauseOf"), v.choice("decidedBy"), v.oneId("decidedIn"),
                ),
            )
        },
    ),
    Form(
        RecordKind.INTAKE,
        listOf(
            Field("product", R.string.kind_product, Input.Links(listOf(RecordKind.PRODUCT), many = false), required = true),
            Field("status", R.string.field_what_happened, choice<IntakeStatus>(label = IntakeStatus::label)),
            Field("happenedAt", R.string.field_when, Input.Date(withTime = true), required = true),
            Field("amount", R.string.field_amount_taken, Input.Amount()),
            Field("reason", R.string.field_reason, Input.Line()),
            Field("reasonSymptom", R.string.field_reason_symptom, Input.Links(listOf(RecordKind.SYMPTOM), many = false)),
            Field("effect", R.string.field_effect, choice<IntakeEffect>(optional = true, label = IntakeEffect::label)),
        ),
        mapOf("status" to IntakeStatus.TAKEN),
        {
            (it as Body.Intake).value.run {
                mapOf(
                    "product" to one(product), "status" to status, "happenedAt" to happenedAt, "amount" to amount, "effect" to effect,
                    "reason" to (reason as? IntakeReason.Text)?.term?.text, "reasonSymptom" to one((reason as? IntakeReason.Symptom)?.id),
                )
            }
        },
        { v, old ->
            val o = (old as Body.Intake?)?.value
            val reason = v.oneId("reasonSymptom")?.let { IntakeReason.Symptom(it) }
                ?: v.term("reason", (o?.reason as? IntakeReason.Text)?.term)?.let { IntakeReason.Text(it) }
            Body.Intake(
                Intake(checkNotNull(v.oneId("product")), o?.course, o?.regimen, o?.plannedFor, v.date("happenedAt") ?: unknownDate, v.choice("status"), v.amount("amount"), reason, v.choice("effect")),
            )
        },
    ),
    Form(
        RecordKind.PROVIDER,
        listOf(
            Field("name", R.string.field_name, Input.Line(), required = true),
            Field("kind", R.string.field_kind, choice<ProviderKind>(label = ProviderKind::label)),
            Field("specialty", R.string.field_specialty, Input.Line()),
            Field("partOf", R.string.field_part_of, providers),
            Field("contact", R.string.field_contact, Input.Line(multiline = true)),
            Field("languages", R.string.field_languages, Input.Lines, help = R.string.help_one_per_line),
        ),
        mapOf("kind" to ProviderKind.CLINICIAN),
        { (it as Body.Provider).value.run { mapOf("name" to name, "kind" to kind, "specialty" to specialty?.text, "partOf" to one(partOf), "contact" to contact, "languages" to languages) } },
        { v, old -> Body.Provider(Provider(checkNotNull(v.text("name")), v.choice("kind"), v.term("specialty", (old as Body.Provider?)?.value?.specialty), v.oneId("partOf"), v.text("contact"), v.lines("languages"))) },
    ),
    Form(
        RecordKind.APPOINTMENT,
        listOf(
            Field("kind", R.string.field_kind, choice<AppointmentKind>(label = AppointmentKind::label)),
            Field("provider", R.string.field_with, providers),
            Field("plannedFor", R.string.field_when, Input.Date(withTime = true)),
            Field("status", R.string.field_status, choice<AppointmentStatus>(label = AppointmentStatus::label)),
            Field("questions", R.string.field_questions, Input.Questions),
            Field("preparation", R.string.field_preparation, Input.Lines, help = R.string.help_one_per_line),
            Field("reasons", R.string.field_reasons, Input.Links(listOf(RecordKind.CONDITION, RecordKind.SYMPTOM, RecordKind.RECOMMENDATION), many = true)),
            Field("visit", R.string.field_became_visit, visits),
        ),
        mapOf("kind" to AppointmentKind.CONSULTATION, "status" to AppointmentStatus.TO_BOOK),
        {
            (it as Body.Appointment).value.run {
                mapOf("kind" to kind, "provider" to one(provider), "plannedFor" to plannedFor, "status" to status, "questions" to questions, "preparation" to preparation, "reasons" to reasons, "visit" to one(visit))
            }
        },
        { v, old ->
            Body.Appointment(
                Appointment(
                    v.oneId("provider"), v.choice("kind"), v.date("plannedFor"), v.choice("status"), v.ids("reasons"), v.lines("preparation"), v.questions("questions"),
                    v.oneId("visit"), (old as Body.Appointment?)?.value?.replaces,
                ),
            )
        },
    ),
    Form(
        RecordKind.VISIT,
        listOf(
            Field("happenedAt", R.string.field_when, Input.Date(withTime = true), required = true),
            Field("provider", R.string.field_with, providers),
            Field("mode", R.string.field_mode, choice<VisitMode>(label = VisitMode::label)),
            Field("endedAt", R.string.field_ended, Input.Date()),
            Field("reasons", R.string.field_reasons, problems),
            Field("summary", R.string.field_summary, Input.Line(multiline = true), help = R.string.help_summary),
            Field("diagnoses", R.string.field_diagnoses, Input.Links(listOf(RecordKind.CONDITION), many = true)),
        ),
        mapOf("mode" to VisitMode.IN_PERSON),
        { (it as Body.Visit).value.run { mapOf("happenedAt" to happenedAt, "provider" to one(provider), "mode" to mode, "endedAt" to endedAt, "reasons" to reasons, "summary" to summary?.text, "diagnoses" to diagnoses) } },
        { v, old ->
            Body.Visit(
                Visit(v.date("happenedAt") ?: unknownDate, v.oneId("provider"), v.choice("mode"), v.date("endedAt"), v.ids("reasons"), v.term("summary", (old as Body.Visit?)?.value?.summary), v.ids("diagnoses")),
            )
        },
    ),
    Form(
        RecordKind.RECOMMENDATION,
        listOf(
            Field("text", R.string.field_advice_text, Input.Line(multiline = true), required = true, help = R.string.help_advice_text),
            Field("kind", R.string.field_kind, choice<RecommendationKind>(label = RecommendationKind::label)),
            Field("status", R.string.field_status, choice<RecommendationStatus>(label = RecommendationStatus::label)),
            Field("statusReason", R.string.field_status_reason, Input.Line()),
            Field("due", R.string.field_due, Input.Date()),
            Field("repeats", R.string.field_repeats, Input.Timing),
            Field("givenBy", R.string.field_given_by, providers),
            Field("givenIn", R.string.field_given_in, visits),
            Field("reasons", R.string.field_reasons, Input.Links(listOf(RecordKind.CONDITION), many = true)),
            Field("actedOnBy", R.string.field_acted_on_by, Input.Links(listOf(RecordKind.APPOINTMENT, RecordKind.COURSE, RecordKind.LAB_RESULT, RecordKind.PROCEDURE), many = true)),
            Field("conflictsWith", R.string.field_conflicts_with, Input.Links(listOf(RecordKind.RECOMMENDATION), many = true)),
        ),
        mapOf("kind" to RecommendationKind.TEST, "status" to RecommendationStatus.OPEN),
        {
            (it as Body.Recommendation).value.run {
                mapOf(
                    "text" to text.text, "kind" to kind, "status" to status, "statusReason" to statusReason, "due" to due, "repeats" to repeats, "givenBy" to one(givenBy),
                    "givenIn" to one(givenIn), "reasons" to reasons, "actedOnBy" to actedOnBy, "conflictsWith" to conflictsWith,
                )
            }
        },
        { v, old ->
            Body.Recommendation(
                Recommendation(
                    v.oneId("givenBy"), v.oneId("givenIn"), v.choice("kind"), v.needTerm("text", (old as Body.Recommendation?)?.value?.text), v.ids("reasons"), v.date("due"),
                    v["repeats"] as Schedule?, v.choice("status"), v.text("statusReason"), v.ids("actedOnBy"), v.ids("conflictsWith"),
                ),
            )
        },
    ),
    Form(
        RecordKind.ALLERGY,
        listOf(
            Field("substance", R.string.field_substance, Input.Line(), required = true, help = R.string.help_substance),
            Field("kind", R.string.field_kind, choice<ReactionKind>(label = ReactionKind::label)),
            Field("reaction", R.string.field_reaction, Input.Line()),
            Field("severity", R.string.field_severity, choice<Severity>(label = Severity::label)),
            Field("certainty", R.string.field_certainty, choice<Certainty>(label = Certainty::label)),
            Field("firstSeen", R.string.field_first_seen, Input.Date()),
            Field("status", R.string.field_status, choice<ActiveStatus>(label = ActiveStatus::label)),
        ),
        mapOf("kind" to ReactionKind.ALLERGY, "severity" to Severity.UNKNOWN, "certainty" to Certainty.UNKNOWN, "status" to ActiveStatus.ACTIVE),
        { (it as Body.Allergy).value.run { mapOf("substance" to substance.text, "kind" to kind, "reaction" to reaction?.text, "severity" to severity, "certainty" to certainty, "firstSeen" to firstSeen, "status" to status) } },
        { v, old ->
            val o = (old as Body.Allergy?)?.value
            Body.Allergy(Allergy(v.needTerm("substance", o?.substance), v.choice("kind"), v.term("reaction", o?.reaction), v.choice("severity"), v.choice("certainty"), v.date("firstSeen"), v.choice("status")))
        },
    ),
    Form(
        RecordKind.CONDITION,
        listOf(
            Field("name", R.string.field_name, Input.Line(), required = true),
            Field("status", R.string.field_status, choice<ConditionStatus>(label = ConditionStatus::label), help = R.string.help_condition_status),
            Field("began", R.string.field_began, Input.Date()),
            Field("ended", R.string.field_ended, Input.Date()),
            Field("bodySite", R.string.field_body_site, Input.Line()),
            Field("diagnosedIn", R.string.field_diagnosed_in, visits),
        ),
        mapOf("status" to ConditionStatus.ACTIVE),
        { (it as Body.Condition).value.run { mapOf("name" to name.text, "status" to status, "began" to began, "ended" to ended, "bodySite" to bodySite?.text, "diagnosedIn" to one(diagnosedIn)) } },
        { v, old ->
            val o = (old as Body.Condition?)?.value
            Body.Condition(Condition(v.needTerm("name", o?.name), v.choice("status"), v.date("began"), v.date("ended"), v.term("bodySite", o?.bodySite), v.oneId("diagnosedIn")))
        },
    ),
    Form(
        RecordKind.SYMPTOM,
        listOf(
            Field("name", R.string.field_symptom_name, Input.Line(), required = true),
            Field("checkIn", R.string.field_check_in, Input.Timing, help = R.string.help_check_in),
            Field("began", R.string.field_began, Input.Date()),
            Field("ended", R.string.field_ended, Input.Date()),
            Field("bodySite", R.string.field_body_site, Input.Line()),
            Field("pattern", R.string.field_pattern, Input.Line(), help = R.string.help_pattern),
            Field("suspectedCauses", R.string.field_suspected_causes, Input.Links(listOf(RecordKind.COURSE, RecordKind.INTAKE, RecordKind.CONDITION), many = true)),
        ),
        emptyMap(),
        { (it as Body.Symptom).value.run { mapOf("name" to name.text, "checkIn" to checkIn, "began" to began, "ended" to ended, "bodySite" to bodySite?.text, "pattern" to pattern, "suspectedCauses" to suspectedCauses) } },
        { v, old ->
            val o = (old as Body.Symptom?)?.value
            Body.Symptom(Symptom(v.needTerm("name", o?.name), v.date("began"), v.date("ended"), v.term("bodySite", o?.bodySite), v.text("pattern"), v.ids("suspectedCauses"), v["checkIn"] as Schedule?))
        },
    ),
    Form(
        RecordKind.SYMPTOM_ENTRY,
        listOf(
            Field("symptom", R.string.kind_symptom, Input.Links(listOf(RecordKind.SYMPTOM), many = false), required = true),
            Field("severity", R.string.field_severity, Input.Scale, help = R.string.help_scale),
            Field("happenedAt", R.string.field_when, Input.Date(withTime = true), required = true),
            Field("count", R.string.field_count, Input.Count, help = R.string.help_count),
            Field("triggers", R.string.field_triggers, Input.Lines, help = R.string.help_one_per_line),
            Field("related", R.string.field_related, Input.Links(listOf(RecordKind.INTAKE, RecordKind.MEASUREMENT), many = true)),
        ),
        emptyMap(),
        { (it as Body.SymptomEntry).value.run { mapOf("symptom" to one(symptom), "severity" to severity, "happenedAt" to happenedAt, "count" to count, "triggers" to codedTerms(triggers), "related" to related) } },
        { v, old ->
            Body.SymptomEntry(
                SymptomEntry(
                    checkNotNull(v.oneId("symptom")), v.date("happenedAt") ?: unknownDate, v["severity"] as UByte?, v.count("count"),
                    terms(v.lines("triggers"), (old as Body.SymptomEntry?)?.value?.triggers), v.ids("related"),
                ),
            )
        },
    ),
    Form(
        RecordKind.LAB_RESULT,
        listOf(
            Field("test", R.string.field_test, Input.Line(), required = true),
            Field("value", R.string.field_value, Input.Outcome, required = true),
            Field("referenceRange", R.string.field_reference_range, Input.Line(), help = R.string.help_reference_range),
            Field("flag", R.string.field_flag, choice<ResultFlag>(optional = true, label = ResultFlag::label), help = R.string.help_flag),
            Field("takenAt", R.string.field_taken_at, Input.Date()),
            Field("reportedAt", R.string.field_reported_at, Input.Date()),
            Field("lab", R.string.field_lab, providers),
            Field("method", R.string.field_method, Input.Line()),
            Field("visit", R.string.kind_visit, visits),
        ),
        mapOf("value" to ResultValue.Number(Quantity("", "", null))),
        {
            (it as Body.LabResult).value.run {
                mapOf(
                    "test" to test.text, "value" to value, "referenceRange" to referenceRange, "flag" to flag, "takenAt" to takenAt, "reportedAt" to reportedAt,
                    "lab" to one(lab), "method" to method, "visit" to one(visit),
                )
            }
        },
        { v, old ->
            val o = (old as Body.LabResult?)?.value
            Body.LabResult(
                LabResult(
                    v.needTerm("test", o?.test), v.outcome("value"), v.text("referenceRange"), v.choice("flag"), v.date("takenAt"), v.date("reportedAt"), v.oneId("lab"),
                    v.text("method"), o?.panel, v.oneId("visit"),
                ),
            )
        },
    ),
    Form(
        RecordKind.MEASUREMENT,
        listOf(
            Field("kind", R.string.field_measured, Input.Line(), required = true, help = R.string.help_measured),
            Field("value", R.string.field_value, Input.Amount(needsUnit = false), required = true),
            Field("happenedAt", R.string.field_when, Input.Date(withTime = true), required = true),
            Field("context", R.string.field_context, Input.Line(), help = R.string.help_context),
        ),
        emptyMap(),
        { (it as Body.Measurement).value.run { mapOf("kind" to kind.text, "value" to value, "happenedAt" to happenedAt, "context" to context) } },
        { v, old ->
            val o = (old as Body.Measurement?)?.value
            Body.Measurement(Measurement(v.needTerm("kind", o?.kind), checkNotNull(v.amount("value")), v.date("happenedAt") ?: unknownDate, o?.device, v.text("context")))
        },
    ),
    Form(
        RecordKind.VACCINATION,
        listOf(
            Field("vaccine", R.string.field_vaccine, Input.Line(), required = true),
            Field("targets", R.string.field_targets, Input.Lines, help = R.string.help_one_per_line),
            Field("doseNumber", R.string.field_dose_number, Input.Count),
            Field("givenAt", R.string.field_given_at, Input.Date(), required = true),
            Field("lot", R.string.field_lot, Input.Line(), help = R.string.help_lot),
            Field("givenBy", R.string.field_given_by, providers),
            Field("country", R.string.field_country, Input.Line()),
        ),
        emptyMap(),
        { (it as Body.Vaccination).value.run { mapOf("vaccine" to vaccine.text, "targets" to codedTerms(targets), "doseNumber" to doseNumber, "givenAt" to givenAt, "lot" to lot, "givenBy" to one(givenBy), "country" to country) } },
        { v, old ->
            val o = (old as Body.Vaccination?)?.value
            Body.Vaccination(Vaccination(v.needTerm("vaccine", o?.vaccine), terms(v.lines("targets"), o?.targets), v.count("doseNumber"), v.text("lot"), v.date("givenAt") ?: unknownDate, v.oneId("givenBy"), v.text("country")))
        },
    ),
    Form(
        RecordKind.PROCEDURE,
        listOf(
            Field("name", R.string.field_name, Input.Line(), required = true),
            Field("happenedAt", R.string.field_when, Input.Date(), required = true),
            Field("provider", R.string.field_with, providers),
            Field("bodySite", R.string.field_body_site, Input.Line()),
            Field("outcome", R.string.field_outcome, Input.Line(multiline = true)),
            Field("complications", R.string.field_complications, Input.Line(multiline = true)),
        ),
        emptyMap(),
        { (it as Body.Procedure).value.run { mapOf("name" to name.text, "happenedAt" to happenedAt, "provider" to one(provider), "bodySite" to bodySite?.text, "outcome" to outcome, "complications" to complications) } },
        { v, old ->
            val o = (old as Body.Procedure?)?.value
            Body.Procedure(Procedure(v.needTerm("name", o?.name), v.date("happenedAt") ?: unknownDate, v.oneId("provider"), v.term("bodySite", o?.bodySite), v.text("outcome"), v.text("complications")))
        },
    ),
    Form(
        RecordKind.IMAGING,
        listOf(
            Field("kind", R.string.field_kind, Input.Line(), required = true, help = R.string.help_imaging),
            Field("bodySite", R.string.field_body_site, Input.Line()),
            Field("happenedAt", R.string.field_when, Input.Date(), required = true),
            Field("report", R.string.field_report, Input.Line(multiline = true)),
            Field("conclusion", R.string.field_conclusion, Input.Line(multiline = true)),
        ),
        emptyMap(),
        { (it as Body.Imaging).value.run { mapOf("kind" to kind.text, "bodySite" to bodySite?.text, "happenedAt" to happenedAt, "report" to report?.text, "conclusion" to conclusion?.text) } },
        { v, old ->
            val o = (old as Body.Imaging?)?.value
            Body.Imaging(Imaging(v.needTerm("kind", o?.kind), v.term("bodySite", o?.bodySite), v.date("happenedAt") ?: unknownDate, v.term("report", o?.report), v.term("conclusion", o?.conclusion)))
        },
    ),
    Form(
        RecordKind.IMPLANT,
        listOf(
            Field("name", R.string.field_name, Input.Line(), required = true),
            Field("model", R.string.field_model, Input.Line()),
            Field("serial", R.string.field_serial, Input.Line()),
            Field("placedAt", R.string.field_placed_at, Input.Date()),
            Field("removedAt", R.string.field_removed_at, Input.Date()),
            Field("bodySite", R.string.field_body_site, Input.Line()),
        ),
        emptyMap(),
        { (it as Body.Implant).value.run { mapOf("name" to name.text, "model" to model, "serial" to serial, "placedAt" to placedAt, "removedAt" to removedAt, "bodySite" to bodySite?.text) } },
        { v, old ->
            val o = (old as Body.Implant?)?.value
            Body.Implant(Implant(v.needTerm("name", o?.name), v.text("model"), v.text("serial"), v.date("placedAt"), v.date("removedAt"), v.term("bodySite", o?.bodySite)))
        },
    ),
    Form(
        RecordKind.FAMILY_HISTORY,
        listOf(
            Field("relation", R.string.field_relation, Input.Line(), required = true, help = R.string.help_relation),
            Field("condition", R.string.kind_condition, Input.Line(), required = true),
            Field("status", R.string.field_status, choice<Known>(label = Known::label)),
            Field("ageAtOnset", R.string.field_age_at_onset, Input.Count),
        ),
        mapOf("status" to Known.PRESENT),
        { (it as Body.FamilyHistory).value.run { mapOf("relation" to relation, "condition" to condition.text, "status" to status, "ageAtOnset" to ageAtOnset) } },
        { v, old -> Body.FamilyHistory(FamilyHistory(checkNotNull(v.text("relation")), v.needTerm("condition", (old as Body.FamilyHistory?)?.value?.condition), v.count("ageAtOnset"), v.choice("status"))) },
    ),
    Form(
        RecordKind.HABIT,
        listOf(
            Field("kind", R.string.field_habit, Input.Line(), required = true, help = R.string.help_habit),
            Field("amount", R.string.field_amount, Input.Line()),
            Field("from", R.string.field_from, Input.Date()),
            Field("until", R.string.field_until, Input.Date()),
        ),
        emptyMap(),
        { (it as Body.Habit).value.run { mapOf("kind" to kind.text, "amount" to amount, "from" to from, "until" to until) } },
        { v, old -> Body.Habit(Habit(v.needTerm("kind", (old as Body.Habit?)?.value?.kind), v.text("amount"), v.date("from"), v.date("until"))) },
    ),
    Form(
        RecordKind.DOCUMENT,
        listOf(
            Field("title", R.string.field_title, Input.Line()),
            Field("kind", R.string.field_document_kind, Input.Line(), required = true, help = R.string.help_document_kind),
            Field("issuedAt", R.string.field_issued_at, Input.Date()),
            Field("issuer", R.string.field_issuer, providers),
            Field("expiresAt", R.string.field_expires_at, Input.Date()),
        ),
        emptyMap(),
        { (it as Body.Document).value.run { mapOf("title" to title, "kind" to kind, "issuedAt" to issuedAt, "issuer" to one(issuer), "expiresAt" to expiresAt) } },
        { v, old ->
            val o = checkNotNull(old as Body.Document?) { "a document needs a file" }.value
            Body.Document(o.copy(title = v.text("title"), kind = checkNotNull(v.text("kind")), issuedAt = v.date("issuedAt"), issuer = v.oneId("issuer"), expiresAt = v.date("expiresAt")))
        },
    ),
).associateBy { it.kind }
