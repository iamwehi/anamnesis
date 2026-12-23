package app.anamnesis

import kotlinx.coroutines.flow.MutableStateFlow
import android.app.Application
import app.anamnesis.calendar.CalendarWords
import app.anamnesis.calendar.PhoneCalendar
import app.anamnesis.calendar.SystemCalendar
import app.anamnesis.data.AppSettings
import app.anamnesis.data.Backend
import app.anamnesis.quick.Box
import app.anamnesis.quick.Logged
import app.anamnesis.quick.QuickActions
import app.anamnesis.quick.Tap
import app.anamnesis.reminders.Reminders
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
    val reminders by lazy { Reminders(this, settings) { backend.repository } }
    val widgets by lazy { Widgets(this, settings, box) { backend.repository } }
    val quick by lazy { QuickActions(box, { backend.repository }) }
    val calendar by lazy {
        val name = getString(R.string.app_name)
        PhoneCalendar(settings, box, SystemCalendar(this, if (BuildConfig.FLAVOR == "demo") "$name demo" else name, name, getColor(R.color.launcher_background)), ::calendarWords, { backend.repository })
    }
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val keeping = Mutex()
    /** A page that a widget asked for. */
    val asked = MutableStateFlow<String?>(null)

    private fun calendarWords() = CalendarWords(
        getString(R.string.event_appointment), getString(R.string.event_task), getString(R.string.event_dose), getString(R.string.event_check_in),
        { getString(R.string.event_at, it) }, getString(R.string.event_prepare), getString(R.string.event_questions),
    )

    /** While the app is open, keeps everything outside it in step with the records. */
    @OptIn(FlowPreview::class)
    fun followChanges(whileOpen: CoroutineScope) = whileOpen.launch(Dispatchers.Default) {
        launch { widgets.offerPreviews() }
        backend.repository.revision.debounce(1_000).collect { keepUp() }
    }

    /** Brings reminders, widgets and the calendar up to date, or clears them when the account is gone from this device. */
    suspend fun keepUp() = keeping.withLock {
        val session = try {
            backend.repository.state()
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            null // Cannot be opened now: everything stays as it is.
        }
        when (session) {
            SessionState.NO_ACCOUNT -> forget()
            SessionState.SIGNED_IN_LOCKED -> widgets.clear()
            else -> {
                if (session != null && quick.catchUp()) widgets.problem(true)
                reminders.refresh()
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
        reminders.forget()
        widgets.clear()
        try { calendar.remove() } catch (e: CancellationException) { throw e } catch (_: Exception) {}
        // The links are needed until the calendar is gone.
        if (!settings.calendarLeft) box.clear()
    }

    /** Taps on widgets and notifications all come through here. */
    suspend fun tapped(taps: List<Tap>): List<Logged> {
        val results = quick.tap(taps)
        if (Logged.CHANGED in results) widgets.problem(true)
        keepUp()
        return results
    }
}
