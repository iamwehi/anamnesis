package app.anamnesis.data

import app.anamnesis.R
import java.time.LocalDate
import uniffi.anamnesis_core.Body
import uniffi.anamnesis_core.FuzzyDate
import uniffi.anamnesis_core.Precision
import uniffi.anamnesis_core.Quantity
import uniffi.anamnesis_core.Record
import uniffi.anamnesis_core.RecordKind
import uniffi.anamnesis_core.SourceKind

/** What the import from the phone's health store saves for each day. [metric] is the core's name for it. */
enum class Daily(val metric: String, val title: Int) {
    STEPS("steps", R.string.daily_steps),
    SLEEP("sleep", R.string.daily_sleep),
    PULSE("resting_heart_rate", R.string.daily_pulse),
    WEIGHT("weight", R.string.daily_weight);

    companion object {
        fun of(metric: String): Daily? = entries.firstOrNull { it.metric == metric }
    }
}

class DayValue(val value: Quantity, val record: Record)

/** A weight is a measurement like one typed by hand. These came from a health store, one a day. */
fun Body.isImportedWeight(source: SourceKind) =
    this is Body.Measurement && source == SourceKind.DEVICE && value.kind.codes.any { it.system == "loinc" && it.code == "29463-7" }

/** The saved values by day. A day that is missing has no value: that is not a zero. */
suspend fun HealthRepository.daily(): Map<Daily, Map<LocalDate, DayValue>> {
    val found = sortedMapOf<Daily, MutableMap<LocalDate, DayValue>>()
    fun add(daily: Daily, day: LocalDate?, value: Quantity?, record: Record) {
        if (day != null && value != null) found.getOrPut(daily) { mutableMapOf() }.putIfAbsent(day, DayValue(value, record))
    }
    for (record in list(RecordKind.DAILY_SUMMARY)) {
        val summary = (record.body as Body.DailySummary).value
        Daily.of(summary.metric)?.let { add(it, fuzzyDay(summary.day), summary.total ?: summary.average, record) }
    }
    for (record in list(RecordKind.MEASUREMENT)) {
        if (record.body.isImportedWeight(record.envelope.source.kind)) (record.body as Body.Measurement).value.run { add(Daily.WEIGHT, happenedAt.dayOrNull(), value, record) }
    }
    return found
}

private fun fuzzyDay(day: String) = FuzzyDate(day, null, Precision.DAY, null).dayOrNull()
