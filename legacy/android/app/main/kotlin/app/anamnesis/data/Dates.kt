package app.anamnesis.data

import java.time.DateTimeException
import java.time.Instant
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.LocalTime
import java.time.Year
import java.time.YearMonth
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.temporal.ChronoUnit
import uniffi.anamnesis_core.FuzzyDate
import uniffi.anamnesis_core.Precision

private val MINUTES = DateTimeFormatter.ofPattern("yyyy-MM-dd'T'HH:mm")

fun fuzzy(day: LocalDate) = FuzzyDate(day.toString(), null, Precision.DAY, null)
fun fuzzy(month: YearMonth) = FuzzyDate(month.toString(), null, Precision.MONTH, null)
fun fuzzy(year: Year) = FuzzyDate("%04d".format(year.value), null, Precision.YEAR, null)
fun fuzzy(at: LocalDateTime, zone: ZoneId = ZoneId.systemDefault()) =
    FuzzyDate(at.truncatedTo(ChronoUnit.MINUTES).format(MINUTES), null, Precision.MINUTE, zone.id)
fun fuzzy(at: Instant, zone: ZoneId = ZoneId.systemDefault()) = fuzzy(LocalDateTime.ofInstant(at, zone), zone)
val unknownDate = FuzzyDate(null, null, Precision.UNKNOWN, null)

/** The local day, when the date is that exact. */
fun FuzzyDate.dayOrNull(): LocalDate? =
    if (precision != Precision.MINUTE && precision != Precision.DAY) null else start?.take(10)?.let(::parseDay)

fun FuzzyDate.timeOrNull(): LocalTime? =
    if (precision != Precision.MINUTE) null else try { start?.let(LocalDateTime::parse)?.toLocalTime() } catch (_: DateTimeException) { null }

/** The first day it could mean. Used only for sorting and "is this still ahead". */
fun FuzzyDate.earliestDay(): LocalDate? = start?.let {
    when (it.length) {
        4 -> parseDay("$it-01-01")
        7 -> parseDay("$it-01")
        else -> parseDay(it.take(10))
    }
}

/** The last day it could mean. */
fun FuzzyDate.latestDay(): LocalDate? {
    val first = (end?.let { FuzzyDate(it, null, precision, timeZone) } ?: this).earliestDay() ?: return null
    return when (precision) {
        Precision.YEAR -> first.plusYears(1).minusDays(1)
        Precision.SEASON -> first.plusMonths(3).minusDays(1)
        Precision.MONTH -> first.plusMonths(1).minusDays(1)
        else -> first
    }
}

private fun parseDay(text: String): LocalDate? = try { LocalDate.parse(text) } catch (_: DateTimeException) { null }
