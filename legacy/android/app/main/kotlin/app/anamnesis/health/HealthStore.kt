package app.anamnesis.health

import android.content.Intent
import androidx.activity.result.contract.ActivityResultContract
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneOffset
import uniffi.anamnesis_ffi.ImportMetric

/**
 * The phone's own store of health data, as far as this app reads it. Health Connect in the real app, invented
 * values in the demo and tests. Every read may throw: `SecurityException` when it is not allowed.
 */
interface HealthStore {
    enum class Presence { READY, /** Its app is missing or too old. */ NEEDS_APP, /** Not possible on this phone. */ NONE }

    fun presence(): Presence
    /** What to give to [ask]. */
    val permissions: Set<String>
    /** The phone's own page, on which the person picks what to share. Afterwards see [allowed]. */
    val ask: ActivityResultContract<Set<String>, Set<String>>
    suspend fun allowed(): Set<ImportMetric>
    /** Where to get the app of the store, or where to change what it shares. */
    fun settings(): Intent?

    /** The well-known health apps on this phone, with what opens them. They share only after the person turns that on in them. */
    fun apps(): Map<HealthApp, Intent>

    /** By local day, both ends included. Days without data are missing. */
    suspend fun steps(from: LocalDate, to: LocalDate): Map<LocalDate, Long>
    /** Minutes asleep from 18:00 the day before until 18:00. */
    suspend fun sleep(from: LocalDate, to: LocalDate): Map<LocalDate, Long>
    /** Beats per minute, from every app. */
    suspend fun restingPulse(from: LocalDate, to: LocalDate): List<Reading>
    /** Kilograms, from every app. */
    suspend fun weight(from: LocalDate, to: LocalDate): List<Reading>
}

/** Apps that write to the store, and whose way to turn that on is explained here. Every other app that writes to it works too. */
enum class HealthApp { SAMSUNG, GOOGLE }

/** [offset] is the clock where it was measured, when the app that wrote it said so. */
data class Reading(val app: String, val at: Instant, val offset: ZoneOffset?, val value: Double)
