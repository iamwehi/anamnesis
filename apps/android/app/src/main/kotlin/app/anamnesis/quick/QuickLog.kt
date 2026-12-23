package app.anamnesis.quick

import app.anamnesis.data.HealthRepository
import app.anamnesis.data.fuzzy
import app.anamnesis.data.id
import app.anamnesis.data.ownDraft
import java.security.MessageDigest
import java.time.Duration
import java.time.Instant
import java.time.LocalDateTime
import java.time.ZoneId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import uniffi.anamnesis_core.*
import uniffi.anamnesis_core.Collection
import uniffi.anamnesis_ffi.AppException
import uniffi.anamnesis_ffi.SecureStoreException
import uniffi.anamnesis_ffi.SessionState

/** Which planned dose was shown. [mark] stands for what it said, so a changed plan is noticed without storing it. */
data class DoseKey(val course: String, val plannedFor: Long, val mark: String) {
    fun encode() = "$plannedFor $mark $course"

    companion object {
        fun decode(text: String): DoseKey? = text.split(' ', limit = 3).takeIf { it.size == 3 }?.let { (at, mark, course) -> at.toLongOrNull()?.let { DoseKey(course, it, mark) } }
    }
}

fun PlannedDose.key(): DoseKey {
    val said = listOf(regimen, product, name, dose?.value, dose?.unit, dose?.comparator).joinToString("\u0000")
    val hash = MessageDigest.getInstance("SHA-256").digest(said.toByteArray())
    return DoseKey(course, plannedFor, hash.take(12).joinToString("") { "%02x".format(it) })
}

enum class Logged {
    NOW,
    /** There is an entry for it. Nothing was added. */
    ALREADY,
    /** The plan is no longer what was shown. Nothing was added. */
    CHANGED,
    /** The records cannot be opened right now. Kept, and logged later with the time of the tap. */
    WAITING,
}

private val logging = Mutex()

/** The one place where a planned dose gets its entry: for the app, the widgets and the notifications. Never two for one dose. */
suspend fun HealthRepository.logPlanned(
    key: DoseKey, status: IntakeStatus, at: FuzzyDate, zone: ZoneId, now: Instant, why: IntakeReason? = null,
    amount: (PlannedDose) -> Quantity? = { if (status == IntakeStatus.TAKEN) it.dose else null },
): Logged = logging.withLock {
    val day = Instant.ofEpochMilli(key.plannedFor).atZone(zone).toLocalDate()
    val dose = dosesForDay(day.toString(), zone.id, now.toEpochMilli()).firstOrNull { it.course == key.course && it.plannedFor == key.plannedFor }
    when {
        dose == null -> Logged.CHANGED
        dose.intake != null -> Logged.ALREADY
        dose.key() != key -> Logged.CHANGED
        else -> {
            val body = Intake(dose.product ?: productFor(dose), dose.course, dose.regimen, dose.plannedFor, at, status, amount(dose), why, null)
            create(ownDraft(Body.Intake(body), get(dose.course)?.envelope?.collection ?: Collection.GENERAL))
            Logged.NOW
        }
    }
}

/** An intake must name a product. When the instructions do not, use one with the same ingredients, or record one. */
private suspend fun HealthRepository.productFor(dose: PlannedDose): String {
    val record = checkNotNull(get(dose.course))
    val course = (record.body as Body.Course).value
    val wanted = course.ingredients.map { it.text.lowercase() }.toSet()
    list(RecordKind.PRODUCT).firstOrNull { p -> (p.body as Body.Product).value.ingredients.map { it.name.text.lowercase() }.toSet() == wanted }?.let { return it.id }
    val product = Product(null, course.ingredients.map { Ingredient(it, null) }, ProductForm.OTHER, null, ProductCategory.UNKNOWN)
    return create(ownDraft(Body.Product(product), record.envelope.collection)).id
}

/** One tap outside the app. */
sealed interface Tap {
    val at: Long

    data class Dose(val key: DoseKey, val taken: Boolean, override val at: Long) : Tap
    data class Symptom(val symptom: String, val severity: Int, override val at: Long) : Tap
}

/**
 * Applies taps from widgets and notifications through the repository. A tap is written down first, sealed, so it is not
 * lost when the records cannot be opened or the app is stopped; applying one twice adds nothing.
 */
class QuickActions(private val box: Box, private val repo: () -> HealthRepository, private val now: () -> Instant = Instant::now, private val zone: () -> ZoneId = ZoneId::systemDefault) {
    private val one = Mutex()

    suspend fun tap(taps: List<Tap>): List<Logged> = one.withLock {
        val waiting = read()
        val all = waiting + taps.filter { tap -> waiting.none { same(it, tap) } }
        write(all)
        val results = apply(all)
        taps.map { tap -> results.entries.firstOrNull { same(it.key, tap) }?.value ?: Logged.WAITING }
    }

    /** Tries again what is still waiting. True when something can no longer be logged. */
    suspend fun catchUp(): Boolean = one.withLock { read().let { it.isNotEmpty() && apply(it).containsValue(Logged.CHANGED) } }

    private suspend fun apply(taps: List<Tap>): Map<Tap, Logged> {
        val results = linkedMapOf<Tap, Logged>()
        for (tap in taps) {
            results[tap] = try {
                if (repo().state() in CLOSED) Logged.CHANGED else apply(tap)
            } catch (e: CancellationException) {
                throw e
            } catch (_: AppException.Refused) {
                Logged.CHANGED
            } catch (_: AppException.Conflict) {
                Logged.CHANGED
            } catch (_: Exception) {
                break
            }
        }
        write(taps.filter { it !in results })
        return results
    }

    private suspend fun apply(tap: Tap): Logged {
        val time = Instant.ofEpochMilli(tap.at)
        return when (tap) {
            is Tap.Dose -> repo().logPlanned(tap.key, if (tap.taken) IntakeStatus.TAKEN else IntakeStatus.SKIPPED, fuzzy(time, zone()), zone(), now())
            is Tap.Symptom -> {
                val symptom = repo().get(tap.symptom) ?: return Logged.CHANGED
                val there = repo().list(RecordKind.SYMPTOM_ENTRY).any {
                    val entry = (it.body as Body.SymptomEntry).value
                    entry.symptom == tap.symptom && entry.severity?.toInt() == tap.severity && near(entry.happenedAt, time)
                }
                if (there) return Logged.ALREADY
                val entry = SymptomEntry(tap.symptom, fuzzy(time, zone()), tap.severity.toUByte(), null, emptyList(), emptyList())
                repo().create(ownDraft(Body.SymptomEntry(entry), symptom.envelope.collection))
                Logged.NOW
            }
        }
    }

    /** The same answer within a minute is a double tap. */
    private fun near(date: FuzzyDate, time: Instant): Boolean {
        if (date.precision != Precision.MINUTE) return false
        val at = LocalDateTime.parse(date.start!!).atZone(date.timeZone?.let(ZoneId::of) ?: zone()).toInstant()
        return Duration.between(at, time).abs() < Duration.ofMinutes(2)
    }

    private fun same(a: Tap, b: Tap) = when {
        a is Tap.Dose && b is Tap.Dose -> a.key == b.key
        a is Tap.Symptom && b is Tap.Symptom -> a.symptom == b.symptom && a.severity == b.severity && kotlin.math.abs(a.at - b.at) < 60_000
        else -> false
    }

    private fun read(): List<Tap> = try {
        val list = JSONArray(box.read(QUEUE) ?: "[]")
        List(list.length()) { list.getJSONObject(it) }.mapNotNull { o ->
            if (o.has("dose")) DoseKey.decode(o.getString("dose"))?.let { Tap.Dose(it, o.getBoolean("taken"), o.getLong("at")) }
            else Tap.Symptom(o.getString("symptom"), o.getInt("severity"), o.getLong("at"))
        }
    } catch (_: JSONException) {
        emptyList()
    }

    private fun write(taps: List<Tap>) {
        if (taps.isEmpty()) return box.remove(QUEUE)
        val list = JSONArray()
        taps.forEach { tap ->
            list.put(
                when (tap) {
                    is Tap.Dose -> JSONObject().put("dose", tap.key.encode()).put("taken", tap.taken)
                    is Tap.Symptom -> JSONObject().put("symptom", tap.symptom).put("severity", tap.severity)
                }.put("at", tap.at),
            )
        }
        box.write(QUEUE, list.toString())
    }

    private companion object {
        const val QUEUE = "taps"
        val CLOSED = setOf(SessionState.NO_ACCOUNT, SessionState.SIGNED_IN_LOCKED)
    }
}
