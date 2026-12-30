package app.anamnesis

import app.anamnesis.health.HealthImport
import kotlinx.coroutines.withTimeoutOrNull
import android.content.Intent
import android.content.Context
import android.content.BroadcastReceiver
import app.anamnesis.text.Format
import app.anamnesis.data.Box
import kotlinx.coroutines.flow.MutableStateFlow
import android.app.Application
import app.anamnesis.calendar.CalendarWords
import app.anamnesis.calendar.PhoneCalendar
import app.anamnesis.calendar.SystemCalendar
import app.anamnesis.data.AppSettings
import app.anamnesis.data.Backend
import app.anamnesis.security.KeystoreSecureStore
import app.anamnesis.widgets.Widgets
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.FlowPreview
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.debounce
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import uniffi.anamnesis_ffi.SessionState

class AnamnesisApp : Application() {
    val settings by lazy { AppSettings(this) }
    val backend: Backend by lazy { openBackend(this, settings) }
    private val box by lazy { noBackupFilesDir.resolve("outside").let { dir -> Box(KeystoreSecureStore.open(dir, "anamnesis.outside.v1")) { dir.deleteRecursively() } } }
    val widgets by lazy { Widgets(this, settings, box) { backend.repository } }
    val calendar by lazy {
        val name = getString(R.string.app_name)
        PhoneCalendar(settings, box, SystemCalendar(this, if (BuildConfig.FLAVOR == "demo") "$name demo" else name, name, getColor(R.color.launcher_background)), ::calendarWords, { backend.repository })
    }
    val health by lazy { HealthImport(settings, box, openHealthStore(this), { backend.repository }) }
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val keeping = Mutex()
    /** A page that a widget asked for. */
    val asked = MutableStateFlow<String?>(null)

    private fun calendarWords(): CalendarWords {
        val format = Format(this)
        return CalendarWords(
            getString(R.string.event_appointment), getString(R.string.event_task), { getString(R.string.event_at, it) }, getString(R.string.event_prepare), getString(R.string.event_questions),
            getString(R.string.event_medicine), { course, dose -> "${format.title(course)}, ${format.quantity(dose)}" },
            getString(R.string.event_feel),
        )
    }

    /** While the app is open, keeps everything outside it in step with the records. */
    @OptIn(FlowPreview::class)
    fun followChanges(whileOpen: CoroutineScope) = whileOpen.launch(Dispatchers.Default) {
        launch { widgets.offerPreview() }
        launch { health.update() }
        backend.repository.revision.debounce(1_000).collect { keepUp() }
    }

    /** Brings the widget and the calendar up to date, or clears them when the account is gone from this device. */
    suspend fun keepUp() = keeping.withLock {
        val session = try {
            backend.repository.state()
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            null // Cannot be opened now: everything stays as it is.
        }
        if (session != null) DailySync.follow(this, signedIn = session != SessionState.NO_ACCOUNT)
        when (session) {
            SessionState.NO_ACCOUNT -> forget()
            else -> {
                if (session == SessionState.ACCESS_ENDED) widgets.clear() else widgets.refresh()
                if (session != null) refreshCalendar()
            }
        }
    }

    private suspend fun refreshCalendar() = try {
        calendar.refresh()
    } catch (e: CancellationException) {
        throw e
    } catch (_: Exception) {
        // The permission was taken away just now, or the calendar app is being replaced. The next run tries again.
    }

    /** After signing out: nothing about the person stays behind. */
    private suspend fun forget() {
        settings.clearPersonal()
        health.stop()
        widgets.clear()
        try { calendar.remove() } catch (e: CancellationException) { throw e } catch (_: Exception) {}
        // The links are needed until the calendar is gone.
        if (!settings.calendarLeft) box.clear()
    }
}

/** A new time zone moves every reminder. */
class KeepUpReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        // Exported to nobody, but the system's action is checked anyway.
        if (intent.action != Intent.ACTION_TIMEZONE_CHANGED && intent.action != Intent.ACTION_MY_PACKAGE_REPLACED) return
        val app = context.applicationContext as AnamnesisApp
        val pending = goAsync()
        app.scope.launch {
            try { withTimeoutOrNull(8_000) { app.keepUp() } } finally { pending.finish() }
        }
    }
}
