package app.anamnesis.ui.screens

import android.content.ActivityNotFoundException
import app.anamnesis.calendar.Ringer
import androidx.compose.material.icons.rounded.Event
import androidx.compose.ui.res.pluralStringResource
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import app.anamnesis.calendar.Reminded
import android.content.Intent
import android.net.Uri
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.DoneAll
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.AnamnesisApp
import app.anamnesis.R
import app.anamnesis.calendar.CalendarChange
import app.anamnesis.calendar.PhoneCalendar
import app.anamnesis.calendar.SystemCalendar
import app.anamnesis.data.AppSettings
import app.anamnesis.data.names
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.ActionModel
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.LocalSettings
import app.anamnesis.ui.Load
import app.anamnesis.ui.kit.Blank
import app.anamnesis.ui.kit.Confirm
import app.anamnesis.ui.kit.Grouped
import app.anamnesis.ui.kit.ListPage
import app.anamnesis.ui.kit.Notice
import app.anamnesis.ui.kit.SectionTitle
import app.anamnesis.ui.kit.SwitchRow
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

/** What the app shows outside itself: the phone's calendar and the widget. */
class OutsideSettings(private val settings: AppSettings, private val app: AnamnesisApp?, private val ask: () -> Unit) {
    var allowed by mutableStateOf(app?.calendar?.allowed() ?: true)
        private set
    var ringer by mutableStateOf(app?.let(Ringer::of) ?: Ringer.READY)
        private set
    private var stopping by mutableStateOf(false)

    fun check() {
        allowed = app?.calendar?.allowed() ?: true
        ringer = app?.let(Ringer::of) ?: Ringer.READY
    }
    fun apply() { app?.scope?.launch { app.keepUp() } }

    fun turn(on: Boolean) {
        when {
            !on -> stopping = true
            else -> withCalendar { settings.setCalendar(true); apply() }
        }
    }

    private var then: (() -> Unit)? = null
    /** Asks for the calendar first if need be. Without it nothing happens, and the page says so. */
    fun withCalendar(what: () -> Unit) {
        check()
        if (allowed) return what()
        then = what
        ask()
    }

    fun remind(course: String, plain: Boolean, done: () -> Unit) = withCalendar { app?.scope?.launch { app.calendar.remind(course, plain); withContext(Dispatchers.Main) { done() } } }
    fun stopReminding(course: String) { app?.scope?.launch { app.calendar.stopReminding(course) } }

    fun remindFeel(time: String, done: () -> Unit) = withCalendar { app?.scope?.launch { app.calendar.remindFeel(time); withContext(Dispatchers.Main) { done() } } }
    fun stopFeel() { app?.scope?.launch { app.calendar.remindFeel(null) } }
    /** The time of day, when it is on. */
    @Composable
    fun feelReminder(): String? = app?.calendar?.feel?.collectAsStateWithLifecycle()?.value?.time

    @Composable
    fun hasMedicines() = medicines().isNotEmpty()
    @Composable
    fun medicines(): Map<String, Reminded> = app?.calendar?.medicines?.collectAsStateWithLifecycle()?.value.orEmpty()

    fun answered(granted: Boolean) {
        check()
        if (granted) then?.invoke()
        then = null
    }

    @Composable
    fun Dialogs() {
        if (stopping) Confirm(stringResource(R.string.calendar_off_title), stringResource(R.string.calendar_off_text), stringResource(R.string.calendar_off), serious = false, onDismiss = { stopping = false }) {
            settings.setCalendar(false)
            apply()
        }
    }
}

@Composable
fun rememberOutsideSettings(): OutsideSettings {
    val settings = LocalSettings.current
    val app = LocalContext.current.applicationContext as? AnamnesisApp
    var outside: OutsideSettings? = null
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { answers -> outside?.answered(answers.values.all { it }) }
    outside = remember { OutsideSettings(settings, app) { launcher.launch(SystemCalendar.PERMISSIONS) } }
    LifecycleResumeEffect(Unit) {
        outside.check()
        onPauseOrDispose {}
    }
    return outside
}

fun LazyListScope.outsideSettings(outside: OutsideSettings) {
    item { SectionTitle(stringResource(R.string.reminders)) }
    item(key = "calendar") {
        val settings = LocalSettings.current
        val on by settings.calendar.collectAsStateWithLifecycle()
        val details by settings.calendarDetails.collectAsStateWithLifecycle()
        val rows = if (on) 2 else 1
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Grouped(0, rows) { SwitchRow(stringResource(R.string.calendar_on), on, outside::turn, support = stringResource(R.string.calendar_on_help)) }
            if (on) {
                Grouped(1, rows) { SwitchRow(stringResource(R.string.calendar_details), details, { settings.setCalendarDetails(it); outside.apply() }, support = stringResource(R.string.calendar_details_help)) }
            }
            if ((on || outside.hasMedicines()) && !outside.allowed) CalendarNotAllowed(R.string.calendar_not_allowed, Modifier.padding(top = 8.dp))
            CalendarSilent(outside, Modifier.padding(top = 8.dp))
            Text(stringResource(R.string.medicine_reminders_where), Modifier.padding(4.dp, 12.dp), style = MaterialTheme.typography.bodyMedium)
        }
    }
    item(key = "widgets") {
        val settings = LocalSettings.current
        val choice by settings.widgetNamesChoice.collectAsStateWithLifecycle()
        val locked by settings.appLock.collectAsStateWithLifecycle()
        Grouped(0, 1, Modifier.padding(top = 2.dp)) { SwitchRow(stringResource(R.string.widget_names), choice ?: !locked, { settings.setWidgetNames(it); outside.apply() }, support = stringResource(R.string.widget_names_help)) }
    }
}

/** Shown wherever reminders are on: without this step they would stay silent, and nobody would know. */
@Composable
fun CalendarSilent(outside: OutsideSettings, modifier: Modifier = Modifier) {
    val calendar by LocalSettings.current.calendar.collectAsStateWithLifecycle()
    if (!calendar && !outside.hasMedicines() && outside.feelReminder() == null) return
    val context = LocalContext.current
    when (outside.ringer) {
        Ringer.READY -> {}
        Ringer.NEVER_OPENED -> Notice(stringResource(R.string.calendar_never_opened), Icons.Rounded.Warning, modifier, serious = true, title = stringResource(R.string.calendar_silent_title), action = stringResource(R.string.open_calendar), onAction = {
            try { context.startActivity(Ringer.OPEN) } catch (_: ActivityNotFoundException) { outside.check() }
        })
        Ringer.NONE -> Notice(stringResource(R.string.calendar_none), Icons.Rounded.Warning, modifier, serious = true, title = stringResource(R.string.calendar_silent_title))
    }
}

@Composable
fun CalendarNotAllowed(text: Int, modifier: Modifier = Modifier) {
    val context = LocalContext.current
    Notice(stringResource(text), Icons.Rounded.Warning, modifier, serious = true, action = stringResource(R.string.open_settings), onAction = {
        context.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null)))
    })
}

class CalendarChangesModel(private val calendar: PhoneCalendar) : ActionModel() {
    fun accept(change: CalendarChange) = act { calendar.accept(change) }
    fun keep(change: CalendarChange) = act { calendar.keep(change) }
    fun putBack(change: CalendarChange) = act { calendar.putBack(change) }
}

/** Something was moved or deleted in the calendar app. */
@Composable
fun CalendarChangesNotice() {
    val app = LocalContext.current.applicationContext as? AnamnesisApp ?: return
    val nav = LocalNav.current
    val changes by app.calendar.changes.collectAsStateWithLifecycle()
    if (changes.isNotEmpty()) Notice(pluralStringResource(R.plurals.calendar_changes, changes.size, changes.size), Icons.Rounded.Event, Modifier.padding(top = 12.dp), action = stringResource(R.string.to_check), onAction = { nav.to("calendar-changes") })
}

/** What the person changed in the calendar app, with a choice for each. */
@Composable
fun CalendarChangesScreen() {
    val app = LocalContext.current.applicationContext as AnamnesisApp
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val format = rememberFormat()
    val model = viewModel { CalendarChangesModel(app.calendar) }
    val busy by model.busy.collectAsStateWithLifecycle()
    val changes by app.calendar.changes.collectAsStateWithLifecycle()
    val titles by produceState(emptyMap<String, String>(), changes) {
        value = try {
            changes.mapNotNull { repo.get(it.record) }.let { records -> repo.names(records.map { it.body }).let { names -> records.associate { it.envelope.id to format.title(it, names) } } }
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            emptyMap()
        }
    }
    ListPage(stringResource(R.string.calendar_changes_title), nav::back, Load.Ready(changes), model) { all ->
        if (all.isEmpty()) item { Blank(Icons.Rounded.DoneAll, stringResource(R.string.calendar_changes_none)) }
        else item { Text(stringResource(R.string.calendar_changes_help), Modifier.padding(bottom = 12.dp), style = MaterialTheme.typography.bodyLarge) }
        all.forEachIndexed { i, change ->
            item(key = change.record) {
                Grouped(i, all.size) {
                    Column(Modifier.padding(16.dp), Arrangement.spacedBy(8.dp)) {
                        Text(titles[change.record].orEmpty(), style = MaterialTheme.typography.titleMedium)
                        val moved = change as? CalendarChange.Moved
                        Text(if (moved != null) stringResource(R.string.calendar_moved, format.date(moved.to)) else stringResource(R.string.calendar_deleted))
                        Button({ model.accept(change) }, enabled = !busy) { Text(stringResource(if (moved != null) R.string.calendar_accept_move else R.string.calendar_accept_delete)) }
                        OutlinedButton({ model.putBack(change) }, enabled = !busy) { Text(stringResource(R.string.calendar_put_back)) }
                        TextButton({ model.keep(change) }, enabled = !busy) { Text(stringResource(R.string.calendar_keep)) }
                    }
                }
            }
        }
    }
}
