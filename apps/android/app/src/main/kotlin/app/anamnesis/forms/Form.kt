package app.anamnesis.forms

import androidx.annotation.StringRes
import app.anamnesis.R
import app.anamnesis.data.dayOrNull
import app.anamnesis.data.term
import uniffi.anamnesis_core.Body
import uniffi.anamnesis_core.FuzzyDate
import uniffi.anamnesis_core.Ingredient
import uniffi.anamnesis_core.Quantity
import uniffi.anamnesis_core.Question
import uniffi.anamnesis_core.RecordKind
import uniffi.anamnesis_core.ResultValue
import uniffi.anamnesis_core.Schedule
import uniffi.anamnesis_core.ScheduleKind
import uniffi.anamnesis_core.Term

/** What a field holds. The type in each comment is the value kept in [Values]. */
sealed interface Input {
    /** String */
    data class Line(val multiline: Boolean = false) : Input
    /** List<String>, one per line */
    data object Lines : Input
    /** Enum */
    class Choice(val options: List<Enum<*>>, val label: (Enum<*>) -> Int, val optional: Boolean) : Input
    /** FuzzyDate */
    data class Date(val withTime: Boolean = false) : Input
    /** Quantity */
    data class Amount(val needsUnit: Boolean = true) : Input
    /** UInt */
    data object Count : Input
    /** UByte, 0 to 10 */
    data object Scale : Input
    /** List<String> of record ids */
    data class Links(val kinds: List<RecordKind>, val many: Boolean) : Input
    /** Schedule */
    data object Timing : Input
    /** Decider */
    data object DecidedBy : Input
    /** List<Question> */
    data object Questions : Input
    /** ResultValue */
    data object Outcome : Input
    /** List<Ingredient> */
    data object Contents : Input
}

class Field(val key: String, @param:StringRes val label: Int, val input: Input, val required: Boolean = false, @param:StringRes val help: Int? = null)

typealias Values = Map<String, Any?>

/**
 * How one record type is shown, edited and compared. The same description drives the edit form, the detail screen,
 * the scan review and conflicts, so none of them can leave a field out.
 */
class Form(
    val kind: RecordKind,
    val fields: List<Field>,
    val blank: Values,
    val read: (Body) -> Values,
    /** Builds the record. Parts of `old` that the form does not show are kept. */
    val write: (Values, old: Body?) -> Body,
) {
    fun check(values: Values): Map<String, Int> = problems(fields, values)
}

fun problems(fields: List<Field>, values: Values): Map<String, Int> = buildMap {
    for (field in fields) problem(field, values[field.key])?.let { put(field.key, it) }
    // Days are counted from the start, so these schedules need to know exactly when that was.
    val counted = when ((values["schedule"] as Schedule?)?.kind) {
        is ScheduleKind.Cycle, is ScheduleKind.Steps, is ScheduleKind.IntervalDays, is ScheduleKind.Once -> true
        else -> false
    }
    val start = values["effectiveFrom"] as FuzzyDate?
    if (counted && start != null && start.dayOrNull() == null && fields.any { it.key == "effectiveFrom" }) put("effectiveFrom", R.string.problem_exact_day)
}

private val NUMBER = Regex("-?\\d+(\\.\\d+)?")
private val CLOCK = Regex("([01]\\d|2[0-3]):[0-5]\\d")

/** A decimal typed with either separator, or null. Kept as text so no digit changes. */
fun decimal(text: String): String? = text.trim().replace(',', '.').takeIf(NUMBER::matches)

@StringRes
fun problem(field: Field, value: Any?): Int? {
    val empty = when (value) {
        null -> true
        is String -> value.isBlank()
        is List<*> -> value.isEmpty()
        is Quantity -> value.value.isBlank() && value.unit.isBlank()
        else -> false
    }
    if (empty) return if (field.required) R.string.problem_required else null
    return when (value) {
        is Quantity -> quantityProblem(value, (field.input as? Input.Amount)?.needsUnit ?: true)
        is ResultValue.Number -> quantityProblem(value.quantity, needsUnit = false)
        is ResultValue.Text -> if (value.text.isBlank()) R.string.problem_required else null
        is Schedule -> scheduleProblem(value)
        is List<*> -> value.firstNotNullOfOrNull { item ->
            when (item) {
                is Ingredient -> if (item.name.text.isBlank()) R.string.problem_required else item.strength?.let { quantityProblem(it, true) }
                else -> null
            }
        }
        else -> null
    }
}

/** How the core writes a number that has no unit, such as an INR. Never used for doses, and never shown. */
const val NO_UNIT = "1"

private fun quantityProblem(quantity: Quantity, needsUnit: Boolean): Int? = when {
    decimal(quantity.value) == null -> R.string.problem_number
    needsUnit && (quantity.unit.isBlank() || quantity.unit.trim() == NO_UNIT) -> R.string.problem_unit
    else -> null
}

private fun scheduleProblem(schedule: Schedule): Int? {
    fun times(list: List<String>) = if (list.all(CLOCK::matches)) null else R.string.problem_time
    return when (val kind = schedule.kind) {
        is ScheduleKind.Once -> times(listOfNotNull(kind.time))
        is ScheduleKind.Daily -> if (kind.times.isEmpty() && kind.meals.isEmpty()) R.string.problem_when else times(kind.times)
        is ScheduleKind.IntervalHours -> if (kind.every == 0u) R.string.problem_number else null
        is ScheduleKind.IntervalDays -> if (kind.every == 0u) R.string.problem_number else times(kind.times)
        is ScheduleKind.Weekly -> if (kind.days.isEmpty()) R.string.problem_weekday else times(kind.times)
        is ScheduleKind.Cycle -> if (kind.daysOn == 0u || kind.daysOff == 0u) R.string.problem_number else times(kind.times)
        is ScheduleKind.Steps -> if (kind.steps.isEmpty()) R.string.problem_steps
            else kind.steps.firstNotNullOfOrNull { step -> if (step.days == 0u) R.string.problem_number else quantityProblem(step.dose, true) } ?: times(kind.times)
        is ScheduleKind.AsNeeded -> kind.dailyMaximum?.let { quantityProblem(it, true) }
    }
}

// Reading typed values back out of the map.

internal fun Values.text(key: String): String? = (this[key] as String?)?.trim()?.ifEmpty { null }
internal fun Values.term(key: String, old: Term?): Term? = term(text(key), old)
internal fun Values.needTerm(key: String, old: Term?): Term = checkNotNull(term(key, old)) { key }
internal fun Values.date(key: String): FuzzyDate? = this[key] as FuzzyDate?
internal fun Values.count(key: String): UInt? = this[key] as UInt?
internal fun Values.amount(key: String): Quantity? = (this[key] as Quantity?)?.tidy()
internal fun Quantity.tidy(): Quantity? = decimal(value)?.let { copy(value = it, unit = unit.trim().ifEmpty { NO_UNIT }) }
@Suppress("UNCHECKED_CAST") internal fun Values.ids(key: String): List<String> = this[key] as List<String>? ?: emptyList()
internal fun Values.oneId(key: String): String? = ids(key).firstOrNull()
internal fun Values.lines(key: String): List<String> = ids(key).map(String::trim).filter(String::isNotEmpty)
@Suppress("UNCHECKED_CAST") internal fun Values.questions(key: String): List<Question> =
    (this[key] as List<Question>? ?: emptyList()).mapNotNull { q ->
        q.question.trim().ifEmpty { null }?.let { Question(it, q.answer?.trim()?.ifEmpty { null }) }
    }
@Suppress("UNCHECKED_CAST") internal fun Values.ingredients(key: String): List<Ingredient> =
    (this[key] as List<Ingredient>? ?: emptyList()).map { it.copy(strength = it.strength?.tidy()) }
@Suppress("UNCHECKED_CAST") internal fun <E> Values.choice(key: String): E = this[key] as E
internal fun Values.outcome(key: String): ResultValue = when (val value = this[key] as ResultValue) {
    is ResultValue.Number -> ResultValue.Number(checkNotNull(value.quantity.tidy()) { key })
    is ResultValue.Text -> ResultValue.Text(value.text.trim())
    else -> value
}
