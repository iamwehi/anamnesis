package app.anamnesis.health

import app.anamnesis.data.AppSettings
import app.anamnesis.data.Box
import app.anamnesis.data.HealthRepository
import java.math.BigDecimal
import java.math.RoundingMode
import java.time.Instant
import java.time.LocalDate
import java.time.LocalTime
import java.time.OffsetDateTime
import java.time.ZoneId
import java.time.ZoneOffset
import java.time.temporal.ChronoUnit
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.json.JSONException
import org.json.JSONObject
import uniffi.anamnesis_ffi.ImportMetric
import uniffi.anamnesis_ffi.ImportSource
import uniffi.anamnesis_ffi.ImportedDay
import uniffi.anamnesis_ffi.ImportedValue
import uniffi.anamnesis_ffi.SessionState

/**
 * Copies finished days from the phone's health store into the records while the app is open: see docs/health-connect.md.
 * What may be written, and by which phone, is decided in the core. This only reads, and says what stands in the way.
 */
class HealthImport(
    private val settings: AppSettings,
    private val box: Box,
    val store: HealthStore,
    private val repo: () -> HealthRepository,
    private val now: () -> Instant = Instant::now,
    private val here: () -> ZoneId = ZoneId::systemDefault,
) {
    enum class Problem { NEEDS_APP, NO_ACCESS, OTHER_PHONE, /** This phone signed in again, so nobody imports now. */ ASK_AGAIN, /** All was read, and no finished day has a value. */ NOTHING_YET }
    data class Status(val lastDone: Long? = null, val problem: Problem? = null)

    private val _status = MutableStateFlow(Status())
    val status: StateFlow<Status> = _status
    private val once = Mutex()

    /** When the app opens. At most once an hour, unless something was in the way. */
    suspend fun update() = once.withLock { if (settings.health.value) run() }

    /** The person wants the import on this phone, also when another one did it until now. */
    suspend fun start() = once.withLock {
        settings.setHealth(true)
        write(Saved(pending = true, since = firstDay()))
        run()
    }

    /** What was saved stays in the records. */
    suspend fun stop() = once.withLock {
        settings.setHealth(false)
        box.remove(FILE)
        _status.value = Status()
    }

    private fun today() = now().atZone(here()).toLocalDate()
    private fun firstDay() = today().minusDays(FIRST_DAYS - 1)

    private suspend fun run() {
        var saved = read() ?: Saved(pending = false, since = firstDay())
        _status.value = Status(saved.done, _status.value.problem)
        try {
            if (repo().state() != SessionState.READY) return
            val problem = inTheWay()
            if (problem != null) {
                if (problem == Problem.NO_ACCESS) write(saved.copy(lost = true, tried = null))
                _status.value = Status(saved.done, problem)
                return
            }
            // The store lets us read 30 days back from when access was given, so a new start counts from today.
            if (saved.lost) saved = saved.copy(lost = false, since = firstDay())
            val recently = saved.tried?.let { now().toEpochMilli() - it in 0 until HOUR } == true
            if (recently && !saved.pending && _status.value.problem == null) return
            saved = saved.copy(tried = now().toEpochMilli())
            write(saved)
            quietly { repo().sync() }
            if (!saved.pending) {
                val importer = repo().importer()
                val other = if (importer == null) Problem.ASK_AGAIN else if (!importer.isThisDevice) Problem.OTHER_PHONE else null
                if (other != null) {
                    write(saved.copy(tried = null)) // Looks again at every opening.
                    _status.value = Status(saved.done, other)
                    return
                }
            }
            copy(saved)
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            // Such as a busy health store. The next opening tries again, and the page shows how old the values are.
        }
    }

    private suspend fun inTheWay(): Problem? = when {
        store.presence() != HealthStore.Presence.READY -> Problem.NEEDS_APP
        store.allowed().isEmpty() -> Problem.NO_ACCESS
        else -> null
    }

    private suspend fun copy(start: Saved) {
        var saved = start
        var complete = true
        var wrote = false
        for (metric in ImportMetric.entries.filter(store.allowed()::contains)) {
            val days = try {
                val from = maxOf(saved.since, saved.last[metric]?.minusDays(LATE_DAYS) ?: saved.since)
                val (days, app) = days(metric, from, saved.pulseApp)
                saved = saved.copy(pulseApp = app)
                days
            } catch (_: SecurityException) {
                complete = false // Taken away just now. The others may still be allowed.
                continue
            }
            if (days.isEmpty()) continue
            if (saved.pending) {
                // Not before there is something: the newest stream is what tells the other phones who imports.
                repo().beginImport(listOf(ImportSource(metric, days.first().source)))
                saved = saved.copy(pending = false)
                wrote = true
            }
            val outcome = repo().importDays(days)
            wrote = wrote || outcome.added + outcome.changed > 0u
            saved = saved.copy(last = saved.last + (metric to days.maxOf { LocalDate.parse(it.day) }))
            write(saved)
        }
        if (complete) saved = saved.copy(done = now().toEpochMilli())
        write(saved)
        _status.value = Status(saved.done, if (complete && saved.last.isEmpty()) Problem.NOTHING_YET else null)
        if (wrote) quietly { repo().sync() }
    }

    /** The finished days of one metric since [from], and the app that the resting pulse comes from. */
    private suspend fun days(metric: ImportMetric, from: LocalDate, pulseApp: String?): Pair<List<ImportedDay>, String?> {
        val zone = here()
        val yesterday = today().minusDays(1)
        fun day(day: LocalDate, value: ImportedValue, source: String = MERGED, where: String = zone.id) = ImportedDay(day.toString(), where, source, value)
        fun Reading.local(): OffsetDateTime = at.atOffset(offset ?: zone.rules.getOffset(at))
        return when (metric) {
            ImportMetric.STEPS -> store.steps(from, yesterday).filterValues { it > 0 }.map { (d, n) -> day(d, ImportedValue.Steps(n.toString())) } to pulseApp
            ImportMetric.SLEEP -> {
                val last = if (now().atZone(zone).toLocalTime() >= SLEEP_ENDS) today() else yesterday
                store.sleep(from, last).filterValues { it > 0 }.map { (d, n) -> day(d, ImportedValue.Sleep(n.toString())) } to pulseApp
            }
            ImportMetric.RESTING_HEART_RATE -> {
                // Apps disagree, and the store does not merge them. So one app counts, for as long as it has values.
                val all = store.restingPulse(minOf(from, firstDay()), yesterday).filter { it.value > 0 }.groupBy { it.app }.mapValues { (_, own) -> own.groupBy { it.local().toLocalDate() } }
                val app = pulseApp?.takeIf(all::containsKey) ?: all.entries.sortedBy { it.key }.maxByOrNull { it.value.size }?.key
                all[app].orEmpty().filterKeys { it in from..yesterday }.map { (d, own) ->
                    val values = own.map { it.value }
                    day(d, ImportedValue.RestingHeartRate(decimal(values.average(), 0), decimal(values.min(), 0), decimal(values.max(), 0)), app!!)
                } to (app ?: pulseApp)
            }
            ImportMetric.WEIGHT -> store.weight(from, yesterday).filter { it.value > 0 }.groupBy { it.local().toLocalDate() }.mapNotNull { (d, all) ->
                val first = all.minBy { it.at }
                val where = zoneOf(first, zone)
                val over = d in from..yesterday && d.plusDays(1).atStartOfDay(ZoneId.of(where)).toInstant() <= now()
                if (over) day(d, ImportedValue.Weight(decimal(first.value, 2), first.local().toLocalTime().truncatedTo(ChronoUnit.MINUTES).toString()), where = where) else null
            } to pulseApp
        }
    }

    private suspend fun quietly(call: suspend () -> Unit) = try { call() } catch (e: CancellationException) { throw e } catch (_: Exception) {}

    /** What this phone remembers between two openings. */
    private data class Saved(
        /** The person chose this phone, and the other phones do not know yet. */
        val pending: Boolean,
        /** Nothing before this day is read. */
        val since: LocalDate,
        /** Access was taken away. */
        val lost: Boolean = false,
        val tried: Long? = null,
        val done: Long? = null,
        /** The last day with a value. */
        val last: Map<ImportMetric, LocalDate> = emptyMap(),
        val pulseApp: String? = null,
    )

    private fun write(saved: Saved) = box.write(FILE, saved.run {
        JSONObject().put("pending", pending).put("since", since.toString()).put("lost", lost).put("tried", tried).put("done", done)
            .put("last", JSONObject(last.entries.associate { it.key.name to it.value.toString() })).put("pulse_app", pulseApp).toString()
    })

    private fun read(): Saved? = try {
        box.read(FILE)?.let(::JSONObject)?.run {
            fun long(name: String) = if (has(name)) getLong(name) else null
            val days = getJSONObject("last")
            Saved(
                getBoolean("pending"), LocalDate.parse(getString("since")), getBoolean("lost"), long("tried"), long("done"),
                days.keys().asSequence().associate { ImportMetric.valueOf(it) to LocalDate.parse(days.getString(it)) }, if (has("pulse_app")) getString("pulse_app") else null,
            )
        }
    } catch (_: JSONException) {
        null
    }

    private companion object {
        const val FILE = "health"
        const val HOUR = 3_600_000L
        const val FIRST_DAYS = 30L
        /** A watch may hand over its days late. */
        const val LATE_DAYS = 7L
        /** The store itself merged the apps, or it does not matter which one it was. */
        const val MERGED = "Health Connect"
        val SLEEP_ENDS: LocalTime = LocalTime.of(18, 0)
    }
}

private fun decimal(value: Double, places: Int): String = BigDecimal.valueOf(value).setScale(places, RoundingMode.HALF_UP).run { if (scale() > 0) stripTrailingZeros() else this }.toPlainString()

/** The time zone for a reading. One measured on a trip gets the clock of that place, where that is a full hour. */
private fun zoneOf(reading: Reading, here: ZoneId): String {
    val offset = reading.offset ?: return here.id
    if (offset == here.rules.getOffset(reading.at) || offset.totalSeconds % 3600 != 0) return here.id
    val hours = offset.totalSeconds / 3600
    // The signs in these names are the other way round.
    return if (offset == ZoneOffset.UTC) "Etc/GMT" else "Etc/GMT" + (if (hours > 0) "-" else "+") + kotlin.math.abs(hours)
}
