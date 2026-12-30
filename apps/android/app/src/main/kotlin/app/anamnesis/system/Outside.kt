package app.anamnesis.system

import android.Manifest
import android.annotation.SuppressLint
import android.app.AlarmManager
import android.app.Notification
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
import androidx.core.content.getSystemService
import androidx.work.CoroutineWorker
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import app.anamnesis.AnamnesisApp
import app.anamnesis.MainActivity
import app.anamnesis.R
import app.anamnesis.data.AppSettings
import app.anamnesis.data.CardStore
import app.anamnesis.data.EmergencyCard
import app.anamnesis.data.ReminderPlan
import java.time.Instant
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/** Everything that can be seen without opening the app: reminders, alerts and the emergency card. */
class Outside(private val context: Context, val cards: CardStore, private val settings: AppSettings) {
    private val alarms = context.getSystemService<AlarmManager>()!!
    private val notes = NotificationManagerCompat.from(context)

    init {
        fun channel(id: String, name: String, importance: Int, change: NotificationChannel.() -> Unit = {}) =
            notes.createNotificationChannel(NotificationChannel(id, name, importance).apply(change))
        channel(DOSES, "Doses", NotificationManager.IMPORTANCE_HIGH)
        channel(ALERTS, "Doses of others that are not logged", NotificationManager.IMPORTANCE_HIGH)
        channel(CARD, "Emergency card", NotificationManager.IMPORTANCE_LOW) { setShowBadge(false) }
    }

    fun mayNotify() = notes.areNotificationsEnabled()
    /** The user can allow alarms on the minute. Without that, Android may be some minutes late. */
    fun mayBeExact() = Build.VERSION.SDK_INT < Build.VERSION_CODES.S || alarms.canScheduleExactAlarms()

    data class Planned(val at: Long, val id: String, val text: String, val color: String? = null)

    /** Replaces everything that was planned. The core decides what comes, and plans at most 60. */
    @SuppressLint("MissingPermission") // `mayBeExact` asks.
    fun remind(plan: ReminderPlan, naming: Boolean, now: Long = System.currentTimeMillis()) {
        val exact = mayBeExact()
        val all = planned(plan, naming, now)
        for ((i, one) in all.withIndex()) {
            val intent = alarm(i, one)
            if (exact) alarms.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, one.at, intent) else alarms.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, one.at, intent)
        }
        for (i in all.size..MOST) cancel(i)
        catchUp(plan, naming, now)
        // Android throws the exact alarms away when the user forbids them, and tells nobody. This inexact one stays, and
        // plans everything again. Without a network the work still runs, because it plans the reminders too.
        val again = PendingIntent.getBroadcast(context, 0, Intent(context, KeepUpReceiver::class.java).setAction(KeepUpReceiver.AGAIN), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
        if (all.isEmpty()) alarms.cancel(again) else alarms.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, all[0].at + 60_000, again)
        val work = PeriodicWorkRequestBuilder<DailyWork>(8, TimeUnit.HOURS).setInitialDelay(8, TimeUnit.HOURS).build()
        WorkManager.getInstance(context).enqueueUniquePeriodicWork(DAILY, ExistingPeriodicWorkPolicy.UPDATE, work)
    }
    /** A reminder that came too late or never is shown now. One whose dose was logged goes away, or it could lead to a second dose. */
    private fun catchUp(plan: ReminderPlan, naming: Boolean, now: Long) {
        val open = (plan.due + plan.reminders).map { it.id }.toSet()
        val shown = context.getSystemService<NotificationManager>()!!.activeNotifications
        for (one in shown) if (one.notification.channelId == DOSES && one.tag != END && one.tag !in open) notes.cancel(one.tag, one.id)
        for (one in plan.due) {
            val planned = planned(one, naming)
            if (now - planned.at < LATE && !settings.wasShown(one.id)) remindNow(planned.id, planned.text, planned.color)
        }
    }
    fun remindNow(id: String, text: String, color: String?) {
        settings.markShown(id)
        notify(DOSES, id, text) { color?.let { setColor(tint(it)) } }
    }

    private fun intent() = Intent(context, ReminderReceiver::class.java)
    // The text waits in the memory of the system and is never written to the disk. It is what the lock screen may show.
    private fun alarm(i: Int, one: Planned) =
        PendingIntent.getBroadcast(context, i, intent().putExtra(ID, one.id).putExtra(TEXT, one.text).putExtra(COLOR, one.color), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
    private fun cancel(i: Int) {
        val old = PendingIntent.getBroadcast(context, i, intent(), PendingIntent.FLAG_NO_CREATE or PendingIntent.FLAG_IMMUTABLE) ?: return
        alarms.cancel(old)
        old.cancel()
    }

    fun notify(channel: String, id: String, text: String, change: NotificationCompat.Builder.() -> Unit = {}) {
        if (Build.VERSION.SDK_INT >= 33 && ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) return
        val open = PendingIntent.getActivity(context, 0, Intent(context, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        val note = NotificationCompat.Builder(context, channel).setSmallIcon(R.drawable.ic_launcher_mono).setContentTitle(text).setContentIntent(open)
            .setAutoCancel(true).setCategory(NotificationCompat.CATEGORY_REMINDER).setVisibility(NotificationCompat.VISIBILITY_PUBLIC).apply(change).build()
        notes.notify(id, 1, note)
    }

    /** Null takes the card away. */
    suspend fun show(card: EmergencyCard?, onLockScreen: Boolean) {
        val changed = cards.shown != card
        if (changed) { cards.shown = card; CardWidget().refresh(context) }
        if (card == null || !onLockScreen) notes.cancel(CARD, 1)
        else notify(CARD, CARD, card.name?.let { "Emergency card: $it" } ?: "Emergency card") {
            val lines = card.lines.joinToString("\n") { "${sectionName(it.section)}: ${it.text}" }
            setContentText(lines).setStyle(NotificationCompat.BigTextStyle().bigText(lines)).setOngoing(true).setAutoCancel(false).setSilent(true).setCategory(Notification.CATEGORY_STATUS)
        }
    }

    suspend fun forget() {
        for (i in 0..MOST) cancel(i)
        PendingIntent.getBroadcast(context, 0, Intent(context, KeepUpReceiver::class.java).setAction(KeepUpReceiver.AGAIN), PendingIntent.FLAG_NO_CREATE or PendingIntent.FLAG_IMMUTABLE)?.let { alarms.cancel(it) }
        cards.choice = null
        show(null, false)
        notes.cancelAll()
        WorkManager.getInstance(context).cancelUniqueWork(DAILY)
    }

    companion object {
        const val DOSES = "doses"
        const val ALERTS = "alerts"
        const val CARD = "card"
        const val ID = "id"
        const val TEXT = "text"
        const val COLOR = "color"
        private const val END = "end"
        /** Later than this, a reminder that never came is no help any more. The app still shows the dose as not logged. */
        private const val LATE = 60 * 60_000L
        const val NEUTRAL = "You have a reminder"
        private const val DAILY = "daily"
        const val MOST = 63

        /** Medicines are named only if the user wants that: the lock screen shows it to everyone. */
        fun planned(plan: ReminderPlan, naming: Boolean, now: Long): List<Planned> {
            val all = plan.reminders.map { planned(it, naming) }
            return (all + listOfNotNull(plan.end?.let { Planned(Instant.parse(it.instant).toEpochMilli(), END, it.text) })).filter { it.at > now }.take(MOST + 1)
        }
        private fun planned(one: ReminderPlan.Item, naming: Boolean) = Planned(Instant.parse(one.instant).toEpochMilli(), one.id, if (naming) one.text else one.shortText, one.color)
        fun sectionName(section: String) = when (section) {
            "allergies" -> "Allergies"
            "medicines" -> "Medicines"
            "diagnoses" -> "Diagnoses"
            "implants" -> "Implants"
            "contacts" -> "Contacts"
            else -> "Blood type"
        }
    }
}

/** The colour of a person, as on the pages. */
fun tint(name: String): Int = when (name) {
    "orange" -> 0xFFE07A00
    "green" -> 0xFF2E9E4F
    "purple" -> 0xFF9250D6
    "red" -> 0xFFD9423C
    "teal" -> 0xFF129A9A
    "pink" -> 0xFFD8478F
    "brown" -> 0xFF94704A
    else -> 0xFF2E78D6
}.toInt()

/** It is time for a dose. Nothing has to be opened for this, so it cannot fail. */
class ReminderReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val text = intent.getStringExtra(Outside.TEXT) ?: return
        (context.applicationContext as AnamnesisApp).outside.remindNow(intent.getStringExtra(Outside.ID) ?: "dose", text, intent.getStringExtra(Outside.COLOR))
    }
}

/** After a restart, an update, or a change of the clock, the zone or the permission, everything is planned anew. */
class KeepUpReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        // Android sends these only itself, but the name is checked anyway.
        if (intent.action !in ACTIONS) return
        val app = context.applicationContext as AnamnesisApp
        val pending = goAsync()
        app.model.scope.launch { try { withTimeoutOrNull(8_000) { app.model.keepUp() } } finally { pending.finish() } }
    }
    companion object {
        const val AGAIN = "app.anamnesis.AGAIN"
        private val ACTIONS = setOf(
            AGAIN,
            Intent.ACTION_BOOT_COMPLETED, Intent.ACTION_MY_PACKAGE_REPLACED, Intent.ACTION_TIMEZONE_CHANGED, Intent.ACTION_TIME_CHANGED,
            "android.app.action.SCHEDULE_EXACT_ALARM_PERMISSION_STATE_CHANGED",
        )
    }
}

/** Some times a day, so that a medicine that someone else changed does not keep an old reminder here. */
class DailyWork(context: Context, parameters: WorkerParameters) : CoroutineWorker(context, parameters) {
    override suspend fun doWork(): Result {
        // After a restart the key may not be readable yet. Then no reminder is planned, so this must come again soon.
        return if ((applicationContext as AnamnesisApp).model.keepUp()) Result.success() else Result.retry()
    }
}

/** A push from our server carries the ID of a timer and nothing else. The phone finds out what it is about. */
object Push {
    const val TIMER = "timer"
    private val valid = Regex("[0-9a-f]{32}")
    suspend fun received(app: AnamnesisApp, timer: String?) {
        val about = timer?.takeIf(valid::matches)?.let { withTimeoutOrNull(15_000) { app.model.find(it) } }
        app.outside.notify(Outside.ALERTS, timer ?: "push", about?.text ?: Outside.NEUTRAL) { about?.let { setColor(tint(it.color)) } }
    }
}
