package app.anamnesis.text

import androidx.annotation.StringRes
import app.anamnesis.R
import uniffi.anamnesis_core.ActiveStatus
import uniffi.anamnesis_core.AppointmentKind
import uniffi.anamnesis_core.AppointmentStatus
import uniffi.anamnesis_core.Certainty
import uniffi.anamnesis_core.Collection
import uniffi.anamnesis_core.ConditionStatus
import uniffi.anamnesis_core.CourseStatus
import uniffi.anamnesis_core.DoseState
import uniffi.anamnesis_core.IntakeEffect
import uniffi.anamnesis_core.IntakeStatus
import uniffi.anamnesis_core.Known
import uniffi.anamnesis_core.Meal
import uniffi.anamnesis_core.ProductCategory
import uniffi.anamnesis_core.ProductForm
import uniffi.anamnesis_core.ProviderKind
import uniffi.anamnesis_core.ReactionKind
import uniffi.anamnesis_core.RecommendationKind
import uniffi.anamnesis_core.RecommendationStatus
import uniffi.anamnesis_core.RecordKind
import uniffi.anamnesis_core.RecordState
import uniffi.anamnesis_core.RegimenChange
import uniffi.anamnesis_core.ResultFlag
import uniffi.anamnesis_core.Severity
import uniffi.anamnesis_core.SourceKind
import uniffi.anamnesis_core.VisitMode

@StringRes fun Collection.label(): Int = when (this) {
    Collection.GENERAL -> R.string.collection_general
    Collection.SENSITIVE -> R.string.collection_sensitive
    Collection.WEARABLE_RAW -> R.string.collection_wearable_raw
}

@StringRes fun Collection.explained(): Int = when (this) {
    Collection.GENERAL -> R.string.collection_general_help
    Collection.SENSITIVE -> R.string.collection_sensitive_help
    Collection.WEARABLE_RAW -> R.string.collection_wearable_raw_help
}

@StringRes fun SourceKind.label(): Int = when (this) {
    SourceKind.CLINICIAN -> R.string.source_clinician
    SourceKind.MYSELF -> R.string.source_myself
    SourceKind.DOCUMENT -> R.string.source_document
    SourceKind.AI_SCAN -> R.string.source_ai_scan
    SourceKind.IMPORT -> R.string.source_import
    SourceKind.DEVICE -> R.string.source_device
}

@StringRes fun RecordState.label(): Int = when (this) {
    RecordState.PROPOSED -> R.string.state_proposed
    RecordState.CONFIRMED -> R.string.state_confirmed
    RecordState.REJECTED -> R.string.state_rejected
    RecordState.ENTERED_IN_ERROR -> R.string.state_entered_in_error
}

@StringRes fun ProductForm.label(): Int = when (this) {
    ProductForm.TABLET -> R.string.form_tablet
    ProductForm.CAPSULE -> R.string.form_capsule
    ProductForm.LIQUID -> R.string.form_liquid
    ProductForm.INJECTION -> R.string.form_injection
    ProductForm.CREAM -> R.string.form_cream
    ProductForm.INHALER -> R.string.form_inhaler
    ProductForm.DROPS -> R.string.form_drops
    ProductForm.PATCH -> R.string.form_patch
    ProductForm.OTHER -> R.string.other
}

@StringRes fun ProductCategory.label(): Int = when (this) {
    ProductCategory.PRESCRIPTION -> R.string.category_prescription
    ProductCategory.OVER_THE_COUNTER -> R.string.category_over_the_counter
    ProductCategory.SUPPLEMENT -> R.string.category_supplement
    ProductCategory.UNKNOWN -> R.string.unknown
}

@StringRes fun RegimenChange.label(): Int = when (this) {
    RegimenChange.START -> R.string.change_start
    RegimenChange.INCREASE -> R.string.change_increase
    RegimenChange.DECREASE -> R.string.change_decrease
    RegimenChange.SWITCH_PRODUCT -> R.string.change_switch_product
    RegimenChange.RESCHEDULE -> R.string.change_reschedule
    RegimenChange.PAUSE -> R.string.change_pause
    RegimenChange.RESUME -> R.string.change_resume
    RegimenChange.STOP -> R.string.change_stop
}

@StringRes fun Meal.label(): Int = when (this) {
    Meal.BREAKFAST -> R.string.meal_breakfast
    Meal.LUNCH -> R.string.meal_lunch
    Meal.DINNER -> R.string.meal_dinner
    Meal.BEDTIME -> R.string.meal_bedtime
}

@StringRes fun IntakeStatus.label(): Int = when (this) {
    IntakeStatus.TAKEN -> R.string.dose_taken
    IntakeStatus.PARTLY_TAKEN -> R.string.dose_partly_taken
    IntakeStatus.SKIPPED -> R.string.dose_skipped
}

@StringRes fun DoseState.label(): Int = when (this) {
    DoseState.UPCOMING -> R.string.dose_upcoming
    DoseState.NOT_LOGGED -> R.string.dose_not_logged
    DoseState.TAKEN -> R.string.dose_taken
    DoseState.PARTLY_TAKEN -> R.string.dose_partly_taken
    DoseState.SKIPPED -> R.string.dose_skipped
}

@StringRes fun CourseStatus.label(): Int = when (this) {
    CourseStatus.PLANNED -> R.string.course_planned
    CourseStatus.ACTIVE -> R.string.course_active
    CourseStatus.PAUSED -> R.string.course_paused
    CourseStatus.STOPPED -> R.string.course_stopped
    CourseStatus.UNKNOWN -> R.string.course_unknown
}

@StringRes fun IntakeEffect.label(): Int = when (this) {
    IntakeEffect.HELPED -> R.string.effect_helped
    IntakeEffect.NO_CHANGE -> R.string.effect_no_change
    IntakeEffect.WORSE -> R.string.effect_worse
    IntakeEffect.UNSURE -> R.string.effect_unsure
}

@StringRes fun ProviderKind.label(): Int = when (this) {
    ProviderKind.CLINICIAN -> R.string.provider_clinician
    ProviderKind.CLINIC -> R.string.provider_clinic
    ProviderKind.LAB -> R.string.provider_lab
    ProviderKind.PHARMACY -> R.string.provider_pharmacy
}

@StringRes fun AppointmentKind.label(): Int = when (this) {
    AppointmentKind.CONSULTATION -> R.string.appointment_consultation
    AppointmentKind.FOLLOW_UP -> R.string.appointment_follow_up
    AppointmentKind.TEST -> R.string.appointment_test
    AppointmentKind.PROCEDURE -> R.string.appointment_procedure
    AppointmentKind.VACCINATION -> R.string.appointment_vaccination
}

@StringRes fun AppointmentStatus.label(): Int = when (this) {
    AppointmentStatus.TO_BOOK -> R.string.appointment_to_book
    AppointmentStatus.BOOKED -> R.string.appointment_booked
    AppointmentStatus.DONE -> R.string.appointment_done
    AppointmentStatus.CANCELLED -> R.string.appointment_cancelled
    AppointmentStatus.MISSED -> R.string.appointment_missed
}

@StringRes fun VisitMode.label(): Int = when (this) {
    VisitMode.IN_PERSON -> R.string.visit_in_person
    VisitMode.VIDEO -> R.string.visit_video
    VisitMode.PHONE -> R.string.visit_phone
    VisitMode.MESSAGE -> R.string.visit_message
    VisitMode.EMERGENCY -> R.string.visit_emergency
    VisitMode.HOSPITAL_STAY -> R.string.visit_hospital_stay
}

@StringRes fun RecommendationKind.label(): Int = when (this) {
    RecommendationKind.MEDICINE -> R.string.advice_medicine
    RecommendationKind.TEST -> R.string.advice_test
    RecommendationKind.REFERRAL -> R.string.advice_referral
    RecommendationKind.PROCEDURE -> R.string.advice_procedure
    RecommendationKind.LIFESTYLE -> R.string.advice_lifestyle
    RecommendationKind.MONITORING -> R.string.advice_monitoring
    RecommendationKind.AVOID -> R.string.advice_avoid
    RecommendationKind.RETURN_IF -> R.string.advice_return_if
}

@StringRes fun RecommendationStatus.label(): Int = when (this) {
    RecommendationStatus.OPEN -> R.string.advice_open
    RecommendationStatus.PLANNED -> R.string.advice_planned
    RecommendationStatus.DONE -> R.string.advice_done
    RecommendationStatus.DECLINED -> R.string.advice_declined
    RecommendationStatus.REPLACED -> R.string.advice_replaced
}

@StringRes fun ReactionKind.label(): Int = when (this) {
    ReactionKind.ALLERGY -> R.string.reaction_allergy
    ReactionKind.INTOLERANCE -> R.string.reaction_intolerance
    ReactionKind.SIDE_EFFECT -> R.string.reaction_side_effect
}

@StringRes fun Severity.label(): Int = when (this) {
    Severity.MILD -> R.string.severity_mild
    Severity.MODERATE -> R.string.severity_moderate
    Severity.SEVERE -> R.string.severity_severe
    Severity.LIFE_THREATENING -> R.string.severity_life_threatening
    Severity.UNKNOWN -> R.string.unknown
}

@StringRes fun Certainty.label(): Int = when (this) {
    Certainty.SUSPECTED -> R.string.certainty_suspected
    Certainty.CONFIRMED -> R.string.certainty_confirmed
    Certainty.REFUTED -> R.string.certainty_refuted
    Certainty.UNKNOWN -> R.string.certainty_unknown
}

@StringRes fun ActiveStatus.label(): Int = when (this) {
    ActiveStatus.ACTIVE -> R.string.status_active
    ActiveStatus.INACTIVE -> R.string.status_inactive
    ActiveStatus.UNKNOWN -> R.string.unknown
}

@StringRes fun ConditionStatus.label(): Int = when (this) {
    ConditionStatus.SUSPECTED -> R.string.condition_suspected
    ConditionStatus.ACTIVE -> R.string.condition_active
    ConditionStatus.IN_REMISSION -> R.string.condition_in_remission
    ConditionStatus.RESOLVED -> R.string.condition_resolved
    ConditionStatus.RULED_OUT -> R.string.condition_ruled_out
    ConditionStatus.UNKNOWN -> R.string.condition_unknown
}

@StringRes fun ResultFlag.label(): Int = when (this) {
    ResultFlag.LOW -> R.string.flag_low
    ResultFlag.NORMAL -> R.string.flag_normal
    ResultFlag.HIGH -> R.string.flag_high
    ResultFlag.CRITICAL_LOW -> R.string.flag_critical_low
    ResultFlag.CRITICAL_HIGH -> R.string.flag_critical_high
    ResultFlag.ABNORMAL -> R.string.flag_abnormal
}

@StringRes fun Known.label(): Int = when (this) {
    Known.PRESENT -> R.string.known_present
    Known.NONE_KNOWN -> R.string.known_none
    Known.NOT_ASKED -> R.string.known_not_asked
    Known.DECLINED -> R.string.known_declined
}

@StringRes fun RecordKind.label(): Int = when (this) {
    RecordKind.PRODUCT -> R.string.kind_product
    RecordKind.COURSE -> R.string.kind_course
    RecordKind.REGIMEN -> R.string.kind_regimen
    RecordKind.INTAKE -> R.string.kind_intake
    RecordKind.PROVIDER -> R.string.kind_provider
    RecordKind.APPOINTMENT -> R.string.kind_appointment
    RecordKind.VISIT -> R.string.kind_visit
    RecordKind.RECOMMENDATION -> R.string.kind_recommendation
    RecordKind.ALLERGY -> R.string.kind_allergy
    RecordKind.CONDITION -> R.string.kind_condition
    RecordKind.SYMPTOM -> R.string.kind_symptom
    RecordKind.SYMPTOM_ENTRY -> R.string.kind_symptom_entry
    RecordKind.LAB_RESULT -> R.string.kind_lab_result
    RecordKind.MEASUREMENT -> R.string.kind_measurement
    RecordKind.VACCINATION -> R.string.kind_vaccination
    RecordKind.PROCEDURE -> R.string.kind_procedure
    RecordKind.IMAGING -> R.string.kind_imaging
    RecordKind.IMPLANT -> R.string.kind_implant
    RecordKind.FAMILY_HISTORY -> R.string.kind_family_history
    RecordKind.HABIT -> R.string.kind_habit
    RecordKind.SECTION_STATUS -> R.string.kind_section_status
    RecordKind.DOCUMENT -> R.string.kind_document
    RecordKind.STREAM -> R.string.kind_stream
    RecordKind.DAILY_SUMMARY -> R.string.kind_daily_summary
    RecordKind.SESSION -> R.string.kind_session
    RecordKind.DEVICE_ALERT -> R.string.kind_device_alert
}

@StringRes fun RecordKind.plural(): Int = when (this) {
    RecordKind.APPOINTMENT -> R.string.kinds_appointment
    RecordKind.VISIT -> R.string.kinds_visit
    RecordKind.RECOMMENDATION -> R.string.kinds_recommendation
    RecordKind.PROVIDER -> R.string.kinds_provider
    RecordKind.ALLERGY -> R.string.kinds_allergy
    RecordKind.CONDITION -> R.string.kinds_condition
    RecordKind.LAB_RESULT -> R.string.kinds_lab_result
    RecordKind.MEASUREMENT -> R.string.kinds_measurement
    RecordKind.VACCINATION -> R.string.kinds_vaccination
    RecordKind.PROCEDURE -> R.string.kinds_procedure
    RecordKind.IMAGING -> R.string.kinds_imaging
    RecordKind.IMPLANT -> R.string.kinds_implant
    RecordKind.HABIT -> R.string.kinds_habit
    RecordKind.DOCUMENT -> R.string.kinds_document
    else -> label()
}

/** "No known allergies": the person was asked and has nothing in this section. */
@StringRes fun RecordKind.noneKnown(): Int = when (this) {
    RecordKind.ALLERGY -> R.string.none_allergy
    RecordKind.CONDITION -> R.string.none_condition
    RecordKind.LAB_RESULT -> R.string.none_lab_result
    RecordKind.MEASUREMENT -> R.string.none_measurement
    RecordKind.VACCINATION -> R.string.none_vaccination
    RecordKind.PROCEDURE -> R.string.none_procedure
    RecordKind.IMAGING -> R.string.none_imaging
    RecordKind.IMPLANT -> R.string.none_implant
    RecordKind.FAMILY_HISTORY -> R.string.none_family_history
    RecordKind.HABIT -> R.string.none_habit
    else -> R.string.known_none
}
