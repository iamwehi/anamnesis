package app.anamnesis.calendar

import app.anamnesis.data.HealthRepository
import app.anamnesis.data.dayOrNull
import app.anamnesis.data.id
import app.anamnesis.data.timeOrNull
import java.time.DateTimeException
import java.time.DayOfWeek
import java.time.Instant
import java.time.LocalDate
import java.time.LocalTime
import java.time.ZoneId
import java.time.ZoneOffset
import java.time.format.DateTimeFormatter
import java.time.temporal.ChronoUnit
import uniffi.anamnesis_core.Body
import uniffi.anamnesis_core.CourseStatus
import uniffi.anamnesis_core.CourseView
import uniffi.anamnesis_core.Precision
import uniffi.anamnesis_core.Quantity
import uniffi.anamnesis_core.Record
import uniffi.anamnesis_core.Regimen
import uniffi.anamnesis_core.RegimenChange
import uniffi.anamnesis_core.ScheduleEnd
import uniffi.anamnesis_core.ScheduleKind

/** One repeating event: one time of day, with one dose. */
data class Series(
    /** Stays the same while the instructions do. */
    val key: String,
    val time: LocalTime, val from: LocalDate, /** The last day. Null: no end. */ val until: LocalDate?,
    val everyDays: Int, /** Empty: any day. */ val weekdays: Set<DayOfWeek>, val dose: Quantity,
) {
    fun on(day: LocalDate) = day >= from && (until == null || day <= until) &&
        ChronoUnit.DAYS.between(from, day) % everyDays == 0L && (weekdays.isEmpty() || day.dayOfWeek in weekdays)

    fun at(day: LocalDate, zone: ZoneId): Instant = day.atTime(time).atZone(zone).toInstant()

    /** How calendars write a repeat. Null: only once. */
    fun rule(zone: ZoneId): String? = if (until == from) null else listOfNotNull(
        if (weekdays.isEmpty()) "FREQ=DAILY" else "FREQ=WEEKLY",
        "INTERVAL=$everyDays".takeIf { everyDays > 1 },
        until?.let { "UNTIL=" + at(it, zone).atOffset(ZoneOffset.UTC).format(UNTIL) },
        weekdays.takeIf { it.isNotEmpty() }?.sorted()?.joinToString(",", "BYDAY=") { it.name.take(2) },
    ).joinToString(";")

    private companion object { val UNTIL: DateTimeFormatter = DateTimeFormatter.ofPattern("yyyyMMdd'T'HHmmss'Z'") }
}

/** Why a medicine has no reminders. */
enum class Why { NOT_TAKING, DOSE_UNKNOWN, NO_TIMES, AS_NEEDED, NOT_POSSIBLE, UNSURE }

sealed interface MedicinePlan {
    data class Ready(val series: List<Series>) : MedicinePlan
    data class Not(val why: Why) : MedicinePlan
}

private class NoPlan(val why: Why) : Exception()

/** The dose times of a medicine as repeating events, from the day `since`. Says why when that cannot be done exactly. */
fun medicinePlan(view: CourseView, since: LocalDate): MedicinePlan = try {
    if (view.status == CourseStatus.UNKNOWN) throw NoPlan(Why.UNSURE)
    if (view.status != CourseStatus.ACTIVE && view.status != CourseStatus.PLANNED) throw NoPlan(Why.NOT_TAKING)
    val steps = view.current?.let { now -> view.history.dropWhile { it.id != now.id } } ?: view.history
    // A change on a vague day ahead: nobody knows from when the new dose counts.
    if (steps.drop(1).any { it.regimen.effectiveFrom.exactDay() == null }) throw NoPlan(Why.UNSURE)
    val series = steps.flatMapIndexed { i, step -> if (step.regimen.ends) emptyList() else series(step, steps.getOrNull(i + 1)?.regimen, since) }
    if (series.isEmpty()) MedicinePlan.Not(Why.NOT_TAKING) else MedicinePlan.Ready(series)
} catch (no: NoPlan) {
    MedicinePlan.Not(no.why)
}

private val Record.regimen get() = (body as Body.Regimen).value
private val Regimen.ends get() = change == RegimenChange.PAUSE || change == RegimenChange.STOP
private fun uniffi.anamnesis_core.FuzzyDate.exactDay(): LocalDate? = dayOrNull()
private operator fun LocalDate.plus(days: Long) = plusDays(days)

/** Days in a row with one dose. */
private class Part(val offset: Long, val days: Long?, val dose: Quantity?)

private fun series(record: Record, next: Regimen?, since: LocalDate): List<Series> {
    val regimen = record.regimen
    val schedule = regimen.schedule ?: throw NoPlan(Why.NO_TIMES)
    val began = regimen.effectiveFrom.exactDay()
    val beganAt = regimen.effectiveFrom.timeOrNull()
    var every = 1
    var weekdays = emptySet<DayOfWeek>()
    var parts = listOf(Part(0, null, regimen.dose))
    val written = when (val kind = schedule.kind) {
        is ScheduleKind.Once -> { parts = listOf(Part(0, 1, regimen.dose)); listOfNotNull(kind.time ?: beganAt?.toString()) }
        is ScheduleKind.Daily -> kind.times
        is ScheduleKind.IntervalDays -> { every = kind.every.toInt(); kind.times }
        is ScheduleKind.Weekly -> { weekdays = kind.days.map { DayOfWeek.of(it.ordinal + 1) }.toSet(); kind.times }
        is ScheduleKind.Steps -> {
            var offset = 0L
            parts = kind.steps.map { step -> Part(offset, step.days.toLong(), step.dose).also { offset += step.days.toLong() } }
            kind.times
        }
        is ScheduleKind.AsNeeded -> throw NoPlan(Why.AS_NEEDED)
        // A calendar repeats by the clock, not by hours passed, and cannot leave out a week.
        is ScheduleKind.IntervalHours, is ScheduleKind.Cycle -> throw NoPlan(Why.NOT_POSSIBLE)
    }
    if (parts.any { it.dose == null }) throw NoPlan(Why.DOSE_UNKNOWN)
    // Without a time, or only "with dinner", any alarm would be a guess.
    val times = try { written.map(LocalTime::parse).distinct().sorted() } catch (_: DateTimeException) { emptyList() }
    if (times.isEmpty() || every < 1) throw NoPlan(Why.NO_TIMES)
    val end = schedule.end
    val counted = every > 1 || parts.any { it.days != null } || end is ScheduleEnd.AfterDays || end is ScheduleEnd.AfterDoses
    if (counted && began == null) throw NoPlan(Why.UNSURE)

    val first = began ?: since
    fun takes(day: LocalDate, time: LocalTime) = ChronoUnit.DAYS.between(first, day) % every == 0L && (weekdays.isEmpty() || day.dayOfWeek in weekdays) &&
        (day != began || beganAt == null || time >= beganAt || schedule.kind is ScheduleKind.Once)

    /** By time of day: the last day on which one of the counted doses falls. */
    val lastDose: Map<LocalTime, LocalDate>? = (end as? ScheduleEnd.AfterDoses)?.let {
        val last = mutableMapOf<LocalTime, LocalDate>()
        var left = it.doses.toInt()
        for (n in 0L until 3_660L) for (time in times) if (left > 0 && takes(first + n, time)) { last[time] = first + n; left-- }
        if (left > 0) throw NoPlan(Why.NOT_POSSIBLE)
        last
    }
    return parts.flatMapIndexed { i, part ->
        times.mapNotNull { time ->
            val stops = listOfNotNull(
                part.days?.let { first + part.offset + (it - 1) },
                (end as? ScheduleEnd.On)?.let { LocalDate.parse(it.date) },
                (end as? ScheduleEnd.AfterDays)?.let { first + (it.days.toLong() - 1) },
                if (lastDose == null) null else lastDose[time] ?: return@mapNotNull null,
                next?.effectiveFrom?.let { change -> change.exactDay()!!.let { day -> if (change.precision == Precision.MINUTE && time < change.timeOrNull()!!) day else day.minusDays(1) } },
            )
            val until = stops.minOrNull()
            // The first day that counts, not before `since`.
            var from = maxOf(first + part.offset, since)
            while (!takes(from, time) && ChronoUnit.DAYS.between(since, from) < 3_660 && (until == null || from <= until)) from += 1L
            if (until != null && from > until) null else Series("dose:${regimen.course}:${record.id}:$i:$time", time, from, until, every, weekdays, part.dose!!)
        }
    }
}

/**
 * The plan, held against what the core itself plans for the next two weeks. They work it out separately; when they
 * disagree there are no reminders, because a wrong one is worse than none.
 */
suspend fun checkedPlan(repo: HealthRepository, view: CourseView, since: LocalDate, now: Instant, zone: ZoneId): MedicinePlan {
    val plan = medicinePlan(view, since) as? MedicinePlan.Ready ?: return medicinePlan(view, since)
    val today = now.atZone(zone).toLocalDate()
    val same = (0L until 14L).map(today::plusDays).filter { it >= since }.all { day ->
        val core = repo.dosesForDay(day.toString(), zone.id, now.toEpochMilli()).filter { it.course == view.course.id }
        val ours = plan.series.filter { it.on(day) }.map { it.at(day, zone).toEpochMilli() to it.dose }.toSet()
        // A dose written down against older instructions is listed too. It is not planned any more.
        core.none { it.approximate } && core.filter { it.intake == null }.all { (it.plannedFor to it.dose) in ours } && core.map { it.plannedFor to it.dose }.containsAll(ours)
    }
    return if (same) plan else MedicinePlan.Not(Why.UNSURE)
}
