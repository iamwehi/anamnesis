package app.anamnesis

import android.content.Context
import android.content.Intent
import androidx.activity.result.contract.ActivityResultContract
import app.anamnesis.health.HealthApp
import app.anamnesis.health.HealthStore
import app.anamnesis.health.Reading
import java.time.LocalDate
import java.time.ZoneId
import uniffi.anamnesis_ffi.ImportMetric

/** A health store in memory. Like the real one it gives nothing without permission. */
class FakeHealthStore : HealthStore {
    var there = HealthStore.Presence.READY
    val given = mutableSetOf<ImportMetric>()
    /** What the person picks when asked. */
    var willGive = ImportMetric.entries.toSet()
    val steps = mutableMapOf<LocalDate, Long>()
    val sleep = mutableMapOf<LocalDate, Long>()
    val pulse = mutableListOf<Reading>()
    val weight = mutableListOf<Reading>()
    /** Thrown when this metric is read. */
    val failures = mutableMapOf<ImportMetric, Exception>()
    /** What was asked for, in order. */
    val reads = mutableListOf<Pair<ImportMetric, ClosedRange<LocalDate>>>()

    override fun presence() = there
    override val permissions = ImportMetric.entries.map { it.name }.toSet()
    override val ask = object : ActivityResultContract<Set<String>, Set<String>>() {
        override fun createIntent(context: Context, input: Set<String>) = Intent()
        override fun parseResult(resultCode: Int, intent: Intent?) = emptySet<String>()
        override fun getSynchronousResult(context: Context, input: Set<String>): SynchronousResult<Set<String>> {
            given += willGive
            return SynchronousResult(willGive.map { it.name }.toSet())
        }
    }
    override suspend fun allowed() = given.toSet()
    override fun settings(): Intent? = null
    var installed = emptyMap<HealthApp, Intent>()
    override fun apps() = installed

    private fun read(metric: ImportMetric, days: ClosedRange<LocalDate>) {
        reads += metric to days
        failures[metric]?.let { throw it }
        if (metric !in given) throw SecurityException("not allowed")
    }
    private fun Reading.day() = at.atZone(offset ?: ZoneId.systemDefault()).toLocalDate()
    override suspend fun steps(from: LocalDate, to: LocalDate) = read(ImportMetric.STEPS, from..to).let { steps.filterKeys { it in from..to } }
    override suspend fun sleep(from: LocalDate, to: LocalDate) = read(ImportMetric.SLEEP, from..to).let { sleep.filterKeys { it in from..to } }
    override suspend fun restingPulse(from: LocalDate, to: LocalDate) = read(ImportMetric.RESTING_HEART_RATE, from..to).let { pulse.filter { it.day() in from..to } }
    override suspend fun weight(from: LocalDate, to: LocalDate) = read(ImportMetric.WEIGHT, from..to).let { weight.filter { it.day() in from..to } }

    /** Invented values for the last month, with days on which the watch was not worn. */
    fun fill(today: LocalDate = LocalDate.now()): FakeHealthStore = apply {
        for (ago in 0L..29L) {
            val day = today.minusDays(ago)
            if (ago in 11L..13L) continue
            val turn = (ago * 37 % 23).toInt()
            steps[day] = 3_100L + turn * 390
            if (ago != 5L) sleep[day] = 355L + turn * 6
            if (ago != 5L) pulse += Reading("watch.example", at(day, 6), null, 56.0 + turn % 7)
            if (ago % 3 == 0L) weight += Reading("scale.example", at(day, 7), null, 72.4 + ago * 0.05)
        }
    }

    companion object {
        fun at(day: LocalDate, hour: Int) = day.atTime(hour, 5).atZone(ZoneId.systemDefault()).toInstant()!!
    }
}
