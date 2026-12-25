package app.anamnesis.text

import java.math.RoundingMode
import java.text.NumberFormat
import app.anamnesis.data.Daily
import app.anamnesis.forms.NO_UNIT
import android.content.Context
import android.text.format.DateFormat
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import app.anamnesis.R
import java.time.DateTimeException
import java.time.DayOfWeek
import java.time.Instant
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.LocalTime
import java.time.Year
import java.time.YearMonth
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle
import java.time.format.TextStyle
import java.util.Locale
import uniffi.anamnesis_core.*

/** Turns record values into words. Values are shown as they were written; nothing is converted or rounded. */
class Format(private val context: Context, private val zone: ZoneId = ZoneId.systemDefault()) {
    private val locale: Locale = context.resources.configuration.locales[0]
    private fun pattern(skeleton: String) = DateTimeFormatter.ofPattern(DateFormat.getBestDateTimePattern(locale, skeleton), locale)
    private val dayFormat = DateTimeFormatter.ofLocalizedDate(FormatStyle.MEDIUM).withLocale(locale)
    private val monthFormat = pattern("yMMMM")
    private val shortMonth = pattern("yMMM")
    private val timeFormat = pattern(if (DateFormat.is24HourFormat(context)) "Hm" else "hm")
    private val weekdayFormat = pattern("EEEEdMMMM")
    private val shortDay = pattern("dMMM")

    private val whole = NumberFormat.getIntegerInstance(locale).apply { roundingMode = RoundingMode.HALF_UP }

    private fun s(id: Int, vararg args: Any) = context.getString(id, *args)
    private fun n(id: Int, count: Int, vararg args: Any) = context.resources.getQuantityString(id, count, *args)

    fun day(at: Long): String = dayLong(Instant.ofEpochMilli(at).atZone(zone).toLocalDate())
    fun day(day: LocalDate): String = day.format(dayFormat)
    fun dayShort(day: LocalDate): String = day.format(shortDay)
    fun dayLong(day: LocalDate): String = day.format(weekdayFormat)
    fun time(time: LocalTime): String = time.format(timeFormat)
    fun time(at: Long): String = time(Instant.ofEpochMilli(at).atZone(zone).toLocalTime())
    fun timestamp(at: Long): String = Instant.ofEpochMilli(at).atZone(zone).let { s(R.string.date_and_time, day(it.toLocalDate()), time(it.toLocalTime())) }

    fun date(date: FuzzyDate?): String {
        val start = date?.start ?: return s(R.string.date_unknown)
        if (date.precision == Precision.UNKNOWN) return s(R.string.date_unknown)
        val from = point(start, date.precision) ?: return start
        val until = date.end?.let { point(it, date.precision) ?: it }
        val text = if (until == null) from else s(R.string.date_range, from, until)
        val elsewhere = date.timeZone?.takeIf { date.precision == Precision.MINUTE && it != zone.id }
        return if (elsewhere == null) text else s(R.string.date_in_zone, text, elsewhere)
    }

    /** A date as the core writes it: "2026", "2026-03", "2026-03-21" or with "T21:00". */
    fun isoDate(text: String): String = point(text, when (text.length) { 4 -> Precision.YEAR; 7 -> Precision.MONTH; 10 -> Precision.DAY; else -> Precision.MINUTE }) ?: text

    private fun point(text: String, precision: Precision): String? = try {
        when (precision) {
            Precision.MINUTE -> LocalDateTime.parse(text).let { s(R.string.date_and_time, day(it.toLocalDate()), time(it.toLocalTime())) }
            Precision.DAY -> day(LocalDate.parse(text.take(10)))
            Precision.MONTH -> YearMonth.parse(text.take(7)).format(monthFormat)
            // Named by months: spring is not the same time of year everywhere.
            Precision.SEASON -> YearMonth.parse(text.take(7)).let { s(R.string.date_range, it.format(shortMonth), it.plusMonths(2).format(shortMonth)) }
            Precision.YEAR -> Year.parse(text.take(4)).toString()
            Precision.UNKNOWN -> null
        }
    } catch (_: DateTimeException) {
        null
    }

    fun quantity(quantity: Quantity): String {
        val sign = when (quantity.comparator) {
            Comparator.LESS -> "<"
            Comparator.LESS_OR_EQUAL -> "≤"
            Comparator.GREATER -> ">"
            Comparator.GREATER_OR_EQUAL -> "≥"
            null -> ""
        }
        return "$sign${quantity.value} ${if (quantity.unit == NO_UNIT) "" else quantity.unit}".trim()
    }

    fun result(value: ResultValue): String = when (value) {
        is ResultValue.Number -> quantity(value.quantity)
        is ResultValue.Coded -> value.code.label.ifBlank { value.code.code }
        is ResultValue.Text -> value.text
        ResultValue.Positive -> s(R.string.result_positive)
        ResultValue.Negative -> s(R.string.result_negative)
    }

    private fun metric(name: String) = Daily.of(name)?.let { s(it.title) } ?: name

    /** A daily value from a health store. Whole numbers are grouped, and minutes of sleep are shown as hours. */
    fun daily(metric: String, value: Quantity): String {
        val number = value.value.toDoubleOrNull() ?: return quantity(value)
        return when (Daily.of(metric)) {
            Daily.STEPS -> whole.format(number)
            Daily.SLEEP -> number.toLong().let { s(R.string.hours_minutes, (it / 60).toInt(), (it % 60).toInt()) }
            Daily.PULSE -> s(R.string.beats_per_minute, whole.format(number))
            Daily.WEIGHT, null -> quantity(value)
        }
    }

    fun ingredient(ingredient: Ingredient): String =
        listOfNotNull(ingredient.name.text, ingredient.strength?.let(::quantity)).joinToString(" ")

    fun weekday(day: Weekday): String = DayOfWeek.of(day.ordinal + 1).getDisplayName(TextStyle.SHORT_STANDALONE, locale)
    fun weekdayFull(day: Weekday): String = DayOfWeek.of(day.ordinal + 1).getDisplayName(TextStyle.FULL_STANDALONE, locale)
    fun clock(time: String): String = try { time(LocalTime.parse(time)) } catch (_: DateTimeException) { time }

    fun schedule(schedule: Schedule): String {
        val main = when (val kind = schedule.kind) {
            is ScheduleKind.Once -> s(R.string.schedule_once).at(listOfNotNull(kind.time))
            is ScheduleKind.Daily -> {
                val meals = kind.meals.map { s(it.label()).lowercase(locale) }
                (listOf(s(R.string.schedule_daily).at(kind.times)) + meals).joinToString(", ")
            }
            is ScheduleKind.IntervalHours -> n(R.plurals.schedule_every_hours, kind.every.toInt(), kind.every.toInt())
            is ScheduleKind.IntervalDays -> n(R.plurals.schedule_every_days, kind.every.toInt(), kind.every.toInt()).at(kind.times)
            is ScheduleKind.Weekly -> s(R.string.schedule_weekly, kind.days.joinToString(", ", transform = ::weekday)).at(kind.times)
            is ScheduleKind.Cycle -> s(R.string.schedule_cycle, kind.daysOn.toInt(), kind.daysOff.toInt()).at(kind.times)
            is ScheduleKind.Steps -> kind.steps.joinToString(", ") {
                n(R.plurals.schedule_step, it.days.toInt(), quantity(it.dose), it.days.toInt())
            }.at(kind.times)
            is ScheduleKind.AsNeeded -> listOfNotNull(
                if (kind.condition.isBlank()) s(R.string.schedule_as_needed) else s(R.string.schedule_as_needed_for, kind.condition),
                kind.minimumGapHours?.let { n(R.plurals.schedule_gap, it.toInt(), it.toInt()) },
                kind.dailyMaximum?.let { s(R.string.schedule_maximum, quantity(it)) },
            ).joinToString(", ")
        }
        val end = when (val end = schedule.end) {
            is ScheduleEnd.On -> s(R.string.schedule_until, try { day(LocalDate.parse(end.date)) } catch (_: DateTimeException) { end.date })
            is ScheduleEnd.AfterDays -> n(R.plurals.schedule_for_days, end.days.toInt(), end.days.toInt())
            is ScheduleEnd.AfterDoses -> n(R.plurals.schedule_for_doses, end.doses.toInt(), end.doses.toInt())
            null -> null
        }
        return listOfNotNull(main, end).joinToString(", ")
    }

    private fun String.at(times: List<String>) = if (times.isEmpty()) this else s(R.string.schedule_at, this, times.joinToString(", ", transform = ::clock))

    /** A short name for any record. `names` finds linked records. */
    fun title(record: Record, names: Map<String, Record> = emptyMap()): String = title(record.body, names)

    fun title(body: Body, names: Map<String, Record> = emptyMap()): String {
        fun linked(id: String?) = id?.let(names::get)?.let { title(it.body, names - id) }
        return when (body) {
            is Body.Product -> body.value.run { brand?.text ?: ingredients.joinToString(" + ", transform = ::ingredient) }
            is Body.Course -> body.value.ingredients.joinToString(" + ") { it.text }
            is Body.Regimen -> listOfNotNull(linked(body.value.course), s(body.value.change.label())).joinToString(": ")
            is Body.Intake -> linked(body.value.product) ?: s(R.string.kind_intake)
            is Body.Provider -> body.value.name
            is Body.Appointment -> listOfNotNull(s(body.value.kind.label()), linked(body.value.provider)).joinToString(", ")
            is Body.Visit -> listOfNotNull(s(body.value.mode.label()), linked(body.value.provider)).joinToString(", ")
            is Body.Recommendation -> body.value.text.text
            is Body.Allergy -> body.value.substance.text
            is Body.Condition -> body.value.name.text
            is Body.Symptom -> body.value.name.text
            is Body.SymptomEntry -> linked(body.value.symptom) ?: s(R.string.kind_symptom_entry)
            is Body.LabResult -> body.value.test.text
            is Body.Measurement -> body.value.kind.text
            is Body.Vaccination -> body.value.vaccine.text
            is Body.Procedure -> body.value.name.text
            is Body.Imaging -> body.value.kind.text
            is Body.Implant -> body.value.name.text
            is Body.FamilyHistory -> s(R.string.family_title, body.value.relation, body.value.condition.text)
            is Body.Habit -> body.value.kind.text
            is Body.SectionStatus -> s(body.value.section.plural())
            is Body.Document -> body.value.title ?: body.value.kind
            is Body.Stream -> metric(body.value.metric)
            is Body.DailySummary -> metric(body.value.metric)
            is Body.Session -> s(R.string.kind_session)
            is Body.DeviceAlert -> body.value.kind
        }.ifBlank { s(R.string.unknown) }
    }

    /** One more line that tells similar records apart. */
    fun subtitle(body: Body): String = when (body) {
        is Body.Product -> body.value.run { listOfNotNull(if (brand == null) null else ingredients.joinToString(" + ", transform = ::ingredient), s(form.label())) }
        is Body.Course -> listOfNotNull(body.value.goal)
        is Body.Regimen -> body.value.run { listOfNotNull(date(effectiveFrom), dose?.let(::quantity), schedule?.let(::schedule)) }
        is Body.Intake -> body.value.run { listOfNotNull(date(happenedAt), s(status.label()), amount?.let(::quantity)) }
        is Body.Provider -> listOfNotNull(s(body.value.kind.label()), body.value.specialty?.text)
        is Body.Appointment -> listOf(date(body.value.plannedFor), s(body.value.status.label()))
        is Body.Visit -> listOfNotNull(date(body.value.happenedAt), body.value.summary?.text)
        is Body.Recommendation -> body.value.run { listOfNotNull(s(kind.label()), s(status.label()), due?.let { s(R.string.due, date(it)) }) }
        is Body.Allergy -> body.value.run {
            listOfNotNull(
                s(kind.label()), reaction?.text, s(R.string.severity_is, s(severity.label()).lowercase(locale)),
                when (certainty) { Certainty.CONFIRMED -> null; Certainty.UNKNOWN -> s(R.string.certainty_not_stated); else -> s(certainty.label()) },
                if (status == ActiveStatus.INACTIVE) s(status.label()) else null,
            )
        }
        is Body.Condition -> listOfNotNull(s(body.value.status.label()), body.value.began?.let { s(R.string.since, date(it)) })
        is Body.Symptom -> body.value.run { listOfNotNull(bodySite?.text, began?.let { s(R.string.since, date(it)) }, ended?.let { s(R.string.ended, date(it)) }) }
        is Body.SymptomEntry -> body.value.run {
            listOfNotNull(date(happenedAt), severity?.let { s(R.string.severity_of_ten, it.toInt()) }, count?.let { n(R.plurals.times_counted, it.toInt(), it.toInt()) })
        }
        is Body.LabResult -> body.value.run { listOfNotNull(result(value), flag?.let { s(it.label()) }, takenAt?.let(::date)) }
        is Body.Measurement -> listOf(quantity(body.value.value), date(body.value.happenedAt))
        is Body.Vaccination -> body.value.run { listOfNotNull(date(givenAt), doseNumber?.let { s(R.string.dose_number, it.toInt()) }) }
        is Body.Procedure -> listOfNotNull(date(body.value.happenedAt), body.value.outcome)
        is Body.Imaging -> body.value.run { listOfNotNull(bodySite?.text, date(happenedAt), conclusion?.text) }
        is Body.Implant -> listOfNotNull(body.value.model, body.value.placedAt?.let(::date))
        is Body.FamilyHistory -> body.value.run {
            listOfNotNull(if (status == Known.PRESENT) null else s(status.label()), ageAtOnset?.let { s(R.string.age_at_onset, it.toInt()) })
        }
        is Body.Habit -> body.value.run { listOfNotNull(amount, from?.let { s(R.string.since, date(it)) }) }
        is Body.SectionStatus -> listOf(s(body.value.known.label()))
        is Body.Document -> body.value.run { listOfNotNull(kind.takeIf { title != null }, issuedAt?.let(::date)) }
        is Body.DailySummary -> body.value.run { listOfNotNull((total ?: average)?.let { daily(metric, it) }, isoDate(day)) }
        is Body.Stream, is Body.Session -> emptyList()
        is Body.DeviceAlert -> listOf(body.value.text)
    }.filter { it.isNotBlank() }.joinToString(" · ")
}

@Composable
fun rememberFormat(): Format {
    val context = LocalContext.current
    val configuration = LocalConfiguration.current
    return remember(context, configuration) { Format(context) }
}
