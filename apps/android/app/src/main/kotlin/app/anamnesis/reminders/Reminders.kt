package app.anamnesis.reminders

import uniffi.anamnesis_core.PlannedDose
import uniffi.anamnesis_core.AppointmentStatus
import uniffi.anamnesis_core.Appointment
import app.anamnesis.reminders.Reminder.Kind
import app.anamnesis.data.earliestDay
import app.anamnesis.quick.key
import app.anamnesis.quick.Tap
import app.anamnesis.quick.Logged
import app.anamnesis.quick.DoseKey
import androidx.core.net.toUri
import android.Manifest
import android.app.AlarmManager
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import androidx.core.content.edit
import app.anamnesis.AnamnesisApp
import app.anamnesis.MainActivity
import app.anamnesis.R
import app.anamnesis.data.AppSettings
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.dayOrNull
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withTimeoutOrNull
import uniffi.anamnesis_core.Body
import uniffi.anamnesis_core.DoseState
import uniffi.anamnesis_core.RecordKind

/** Only a kind and a time. No names, so nothing readable about health is stored outside the core. */
data class Reminder(val at: Long, val kind: Kind, /** Put off: the time it was first due. */ val since: Long? = null) {
    enum class Kind(val letter: Char) { DOSE('d'), CHECK_IN('c'), PLAN('p') }

    fun encode() = "$at${kind.letter}${since ?: ""}"

    companion object {
        private val FORM = Regex("(\\d+)([a-z])(\\d*)")
        fun decode(text: String): Reminder? {
            val (at, letter, since) = FORM.matchEntire(text)?.destructured ?: return null
            return Reminder(at.toLongOrNull() ?: return null, Kind.entries.firstOrNull { it.letter == letter[0] } ?: return null, since.toLongOrNull())
        }
    }
}

/** Reminders for the next days. Doses already logged are left out; several at one minute become one. */
suspend fun upcomingReminders(repo: HealthRepository, doses: Boolean, checkIns: Boolean, now: Instant, zone: ZoneId, days: Long = 7, plans: Boolean = false): List<Reminder> {
    val today = now.atZone(zone).toLocalDate()
    val found = mutableSetOf<Reminder>()
    for (offset in 0 until days) {
        val day = today.plusDays(offset)
        if (doses) repo.dosesForDay(day.toString(), zone.id, now.toEpochMilli()).filter { it.state == DoseState.UPCOMING }.mapTo(found) { Reminder(it.plannedFor, Kind.DOSE) }
        if (checkIns) repo.checkInsForDay(day.toString(), zone.id, now.toEpochMilli()).filter { !it.logged }.mapTo(found) { Reminder(it.plannedFor, Kind.CHECK_IN) }
    }
    if (plans) repo.list(RecordKind.APPOINTMENT).mapNotNull { planningDay((it.body as Body.Appointment).value) }
        .filter { it < today.plusDays(days) }.mapTo(found) { Reminder(it.atTime(9, 0).atZone(zone).toInstant().toEpochMilli(), Kind.PLAN) }
    return found.filter { it.at > now.toEpochMilli() }.sortedWith(compareBy(Reminder::at, Reminder::kind))
}

/**
 * When to remind of an appointment that cannot be in the calendar yet: a week before a day that is still to book, or
 * the first day of a vague time such as "March". Null for those the calendar has, and those without any date.
 */
fun planningDay(appointment: Appointment): LocalDate? {
    val date = appointment.plannedFor ?: return null
    val exact = date.dayOrNull()
    return when {
        appointment.status == AppointmentStatus.TO_BOOK && exact != null -> exact.minusDays(7)
        appointment.status == AppointmentStatus.TO_BOOK || appointment.status == AppointmentStatus.BOOKED && exact == null -> date.earliestDay()
        else -> null
    }
}

/**
 * Sets one alarm at a time for the next reminder. The plan for the coming week is kept on disk, so a restart can set
 * the alarm again before the core is opened. When an alarm goes off the plan is worked out again.
 */
class Reminders(private val context: Context, private val settings: AppSettings, private val repo: () -> HealthRepository) {
    private val prefs = context.getSharedPreferences("reminder_plan", Context.MODE_PRIVATE)
    private val alarms = context.getSystemService(AlarmManager::class.java)
    private val one = Mutex()

    /** False on Android 12 and later until the person allows "Alarms and reminders". */
    fun canBeOnTime(): Boolean = Build.VERSION.SDK_INT < Build.VERSION_CODES.S || alarms.canScheduleExactAlarms()

    suspend fun refresh() = one.withLock {
        val doses = settings.doseReminders.value
        val checkIns = settings.checkInReminders.value
        val plans = settings.calendar.value
        if (!doses && !checkIns && !plans) save(emptyList())
        else try {
            val now = Instant.now()
            val later = plan().filter { it.since != null && it.at > now.toEpochMilli() && if (it.kind == Kind.DOSE) doses else checkIns }
            save((upcomingReminders(repo(), doses, checkIns, now, ZoneId.systemDefault(), plans = plans) + later).sortedBy { it.at })
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            // Signed out or the store cannot be opened now: keep the plan we have.
        }
        arm()
        armMidnight()
    }

    internal fun plan(): List<Reminder> = prefs.getString(PLAN, null).orEmpty().split(' ').mapNotNull(Reminder::decode)
    internal fun save(plan: List<Reminder>) = prefs.edit(commit = true) { putString(PLAN, plan.joinToString(" ", transform = Reminder::encode)) }

    /** Sets the alarm for the next planned reminder, or clears it. */
    fun arm(now: Long = System.currentTimeMillis()) {
        val intent = PendingIntent.getBroadcast(context, 0, Intent(context, ReminderReceiver::class.java), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
        val next = plan().firstOrNull { it.at > now } ?: return alarms.cancel(intent)
        if (canBeOnTime()) {
            try {
                return alarms.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, next.at, intent)
            } catch (_: SecurityException) {
                // The permission was taken away just now. Use the kind that needs none.
            }
        }
        alarms.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, next.at, intent)
    }

    /** Shows what has come due since the last alarm. Anything older than two hours is let go. */
    internal suspend fun fire(now: Long = System.currentTimeMillis()) {
        val due = plan().filter { it.at in (now - 2 * 60 * 60_000)..now }
        save(plan().filter { it.at > now })
        val doses = due.filter { it.kind == Kind.DOSE }
        if (doses.isNotEmpty() && settings.doseReminders.value) {
            val since = doses.minOf { it.since ?: it.at }
            val open = openDoses(since, now)
            // An empty list means that all of them were logged in the meantime.
            if (open == null) show(Kind.DOSE, since, null, emptyList()) else if (open.isNotEmpty()) show(Kind.DOSE, since, open.joinToString(", ") { it.name }, open.map { it.key() })
        }
        due.filter { it.kind == Kind.CHECK_IN }.minOfOrNull { it.since ?: it.at }?.let { if (settings.checkInReminders.value) show(Kind.CHECK_IN, it, null, emptyList()) }
        due.firstOrNull { it.kind == Kind.PLAN }?.let { if (settings.calendar.value) show(Kind.PLAN, it.at, null, emptyList()) }
    }

    /** Null when the core cannot be opened, which gives a plain reminder. */
    private suspend fun openDoses(since: Long, now: Long): List<PlannedDose>? = withTimeoutOrNull(5_000) {
        try {
            val zone = ZoneId.systemDefault()
            fun day(at: Long) = Instant.ofEpochMilli(at).atZone(zone).toLocalDate()
            listOf(day(since), day(now)).distinct().flatMap { repo().dosesForDay(it.toString(), zone.id, now) }.filter { it.plannedFor in since..now && it.intake == null }
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            null
        }
    }

    private fun mayNotify() = Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
        ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED

    private fun open(): PendingIntent =
        PendingIntent.getActivity(context, 1, Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)

    /** The actions are on the lock screen version too. They name nothing there. */
    private fun show(kind: Kind, since: Long, names: String?, doses: List<DoseKey>) {
        if (!mayNotify()) return
        createChannels()
        fun action(what: String) = PendingIntent.getBroadcast(
            context, 0,
            // The address makes each action of each notification its own.
            Intent(context, NotificationActionReceiver::class.java).setAction(what).setData("anamnesis:$what/${kind.letter}/$since".toUri())
                .putExtra(DOSE_KEYS, doses.map { it.encode() }.toTypedArray()),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        fun build(text: String?) = NotificationCompat.Builder(context, when (kind) { Kind.DOSE -> DOSES; Kind.CHECK_IN -> CHECK_INS; Kind.PLAN -> PLANS })
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(context.getString(when (kind) { Kind.DOSE -> R.string.notify_dose; Kind.CHECK_IN -> R.string.notify_check_in; Kind.PLAN -> R.string.notify_plan }))
            .setContentText(text)
            .setContentIntent(open())
            .setCategory(NotificationCompat.CATEGORY_REMINDER)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setAutoCancel(true)
            .apply {
                if (doses.isNotEmpty()) {
                    addAction(0, context.getString(if (doses.size == 1) R.string.take else R.string.take_all), action(TAKE))
                    addAction(0, context.getString(if (doses.size == 1) R.string.skip else R.string.skip_all), action(SKIP))
                }
                if (kind != Kind.PLAN) addAction(0, context.getString(R.string.remind_later), action(LATER))
            }
        // On the lock screen only the plain version is shown, whatever the system setting for private content.
        val plain = build(context.getString(if (kind == Kind.PLAN) R.string.notify_plan_text else R.string.notify_open)).build()
        val full = build(names ?: context.getString(if (kind == Kind.PLAN) R.string.notify_plan_text else R.string.notify_open)).setVisibility(NotificationCompat.VISIBILITY_PRIVATE).setPublicVersion(plain).build()
        NotificationManagerCompat.from(context).notify(tag(kind, since), 1, full)
    }

    private fun tag(kind: Kind, since: Long) = "${kind.letter}$since"

    internal suspend fun put(off: Kind, since: Long, now: Long = System.currentTimeMillis()) = one.withLock {
        save((plan().filterNot { it.kind == off && it.since == since } + Reminder(now + LATER_MS, off, since)).sortedBy { it.at })
        arm()
    }

    internal fun dismiss(kind: Kind, since: Long) = NotificationManagerCompat.from(context).cancel(tag(kind, since), 1)

    /** Says that a tap on a notification did not lead to an entry. */
    internal fun explain(changed: Boolean) {
        if (!mayNotify()) return
        createChannels()
        val note = NotificationCompat.Builder(context, DOSES).setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(context.getString(if (changed) R.string.not_logged_title else R.string.logged_later_title))
            .setContentText(context.getString(if (changed) R.string.tap_not_logged_short else R.string.logged_later_text))
            .setContentIntent(open()).setAutoCancel(true).build()
        NotificationManagerCompat.from(context).notify("explain", 1, note)
    }

    /** Wakes the app a little after midnight, so the widgets show the new day. It need not be exact. */
    private fun armMidnight() {
        val zone = ZoneId.systemDefault()
        val at = Instant.now().atZone(zone).toLocalDate().plusDays(1).atStartOfDay(zone).plusMinutes(1).toInstant().toEpochMilli()
        alarms.setAndAllowWhileIdle(AlarmManager.RTC, at, PendingIntent.getBroadcast(context, 2, Intent(context, RearmReceiver::class.java).setAction(NEW_DAY), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE))
    }

    fun createChannels() {
        val manager = context.getSystemService(NotificationManager::class.java)
        listOf(DOSES to R.string.channel_doses, CHECK_INS to R.string.channel_check_ins, PLANS to R.string.channel_plans).forEach { (id, name) ->
            manager.createNotificationChannel(
                NotificationChannel(id, context.getString(name), NotificationManager.IMPORTANCE_HIGH).apply { lockscreenVisibility = NotificationCompat.VISIBILITY_PRIVATE },
            )
        }
    }

    fun forget() {
        save(emptyList())
        arm()
        NotificationManagerCompat.from(context).cancelAll()
    }

    companion object {
        const val DOSES = "doses"
        const val CHECK_INS = "check_ins"
        const val PLANS = "plans"
        const val TAKE = "take"
        const val SKIP = "skip"
        const val LATER = "later"
        const val NEW_DAY = "new-day"
        const val DOSE_KEYS = "doses"
        const val LATER_MS = 15 * 60_000L
        private const val PLAN = "plan"
    }
}

private fun BroadcastReceiver.work(context: Context, block: suspend Reminders.(AnamnesisApp) -> Unit) {
    val app = context.applicationContext as AnamnesisApp
    val pending = goAsync()
    app.scope.launch {
        try {
            app.reminders.block(app)
        } finally {
            pending.finish()
        }
    }
}

class ReminderReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) = work(context) {
        fire()
        arm()
        withTimeoutOrNull(8_000) { it.keepUp() }
    }
}

/** Take, Skip and Remind me later on a notification. */
class NotificationActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val (letter, since) = intent.data?.schemeSpecificPart?.split('/')?.takeIf { it.size == 3 }?.let { it[1] to it[2].toLongOrNull() } ?: return
        val kind = Kind.entries.firstOrNull { "${it.letter}" == letter } ?: return
        val now = System.currentTimeMillis()
        val keys = intent.getStringArrayExtra(Reminders.DOSE_KEYS).orEmpty().mapNotNull(DoseKey::decode)
        work(context) { app ->
            dismiss(kind, since ?: return@work)
            if (intent.action == Reminders.LATER) return@work put(kind, since, now)
            val results = withTimeoutOrNull(8_000) { app.tapped(keys.map { Tap.Dose(it, intent.action == Reminders.TAKE, now) }) }
            // Without an answer the tap is written down and applied at the next chance.
            if (results == null || Logged.WAITING in results) explain(changed = false) else if (Logged.CHANGED in results) explain(changed = true)
        }
    }
}

class RearmReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        // Exported to nobody, but the system actions are checked anyway.
        if (intent.action !in ALLOWED) return
        work(context) {
            arm()
            withTimeoutOrNull(8_000) { it.keepUp() }
        }
    }

    private companion object {
        val ALLOWED = setOf(
            Intent.ACTION_BOOT_COMPLETED, Intent.ACTION_MY_PACKAGE_REPLACED, Intent.ACTION_TIME_CHANGED, Intent.ACTION_TIMEZONE_CHANGED,
            AlarmManager.ACTION_SCHEDULE_EXACT_ALARM_PERMISSION_STATE_CHANGED, Reminders.NEW_DAY,
        )
    }
}
