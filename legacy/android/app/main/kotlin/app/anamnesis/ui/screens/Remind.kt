package app.anamnesis.ui.screens

import androidx.annotation.StringRes
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Info
import androidx.compose.material.icons.rounded.NotificationsActive
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.AnamnesisApp
import app.anamnesis.R
import app.anamnesis.calendar.MedicinePlan
import app.anamnesis.calendar.Series
import app.anamnesis.calendar.Why
import app.anamnesis.calendar.checkedPlan
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.id
import app.anamnesis.text.Format
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.LocalSettings
import app.anamnesis.ui.ScreenModel
import app.anamnesis.ui.kit.ListPage
import app.anamnesis.ui.kit.MainButton
import app.anamnesis.ui.kit.Notice
import app.anamnesis.ui.kit.OtherButton
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import uniffi.anamnesis_core.AppointmentStatus
import uniffi.anamnesis_core.Body
import uniffi.anamnesis_core.Collection
import uniffi.anamnesis_core.Record

class RemindModel(repo: HealthRepository, private val course: String) : ScreenModel<RemindModel.Data?>(repo) {
    class Data(val course: Record, val plan: MedicinePlan)

    override suspend fun load(): Data? {
        val today = LocalDate.now()
        val view = repo.course(course, today.toString()) ?: return null
        return Data(view.course, checkedPlan(repo, view, today, Instant.now(), ZoneId.systemDefault()))
    }
}

/** Shows exactly what the calendar will say before anything is written there. */
@Composable
fun RemindScreen(course: String) {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val settings = LocalSettings.current
    val model = viewModel { RemindModel(repo, course) }
    val state by model.state.collectAsStateWithLifecycle()
    val outside = rememberOutsideSettings()
    val locked by settings.appLock.collectAsStateWithLifecycle()
    var chosen by rememberSaveable { mutableStateOf<Boolean?>(null) }
    var refused by rememberSaveable { mutableStateOf(false) }
    ListPage(stringResource(R.string.add_reminders), nav::back, state, model) { data ->
        val plan = data?.plan ?: MedicinePlan.Not(Why.NOT_TAKING)
        if (plan is MedicinePlan.Not) {
            item { Notice(stringResource(plan.why.text()), Icons.Rounded.Info, title = stringResource(R.string.no_reminders_title)) }
            if (plan.why == Why.DOSE_UNKNOWN || plan.why == Why.NO_TIMES) item { Column(Modifier.padding(top = 16.dp)) { MainButton(stringResource(R.string.change_medicine)) { nav.replace("change-medicine/$course") } } }
            return@ListPage
        }
        // Who locks the app, or keeps the medicine private, does not want its name on the lock screen.
        val plain = chosen ?: (locked || data!!.course.envelope.collection == Collection.SENSITIVE)
        previews(data!!.course, (plan as MedicinePlan.Ready).series, plain)
        item(key = "choice") {
            Column(Modifier.padding(top = 20.dp).selectableGroup()) {
                Text(stringResource(R.string.reminder_text_question), style = MaterialTheme.typography.titleMedium)
                Choice(stringResource(R.string.reminder_with_name), !plain) { chosen = false }
                Choice(stringResource(R.string.reminder_plain), plain) { chosen = true }
                for (note in listOf(R.string.reminder_seen, R.string.reminder_other_phone)) {
                    Text(stringResource(note), Modifier.padding(top = 8.dp), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
        if (refused && !outside.allowed) item(key = "refused") { CalendarNotAllowed(R.string.reminders_need_calendar, Modifier.padding(top = 12.dp)) }
        item(key = "add") {
            Column(Modifier.padding(top = 16.dp)) { MainButton(stringResource(R.string.add_reminders)) { refused = true; outside.remind(course, plain, nav::back) } }
        }
    }
}

private fun LazyListScope.previews(course: Record, series: List<Series>, plain: Boolean) = series.forEachIndexed { i, one ->
    item(key = one.key) {
        val format = rememberFormat()
        val what = if (plain) stringResource(R.string.event_medicine) else "${format.title(course)}, ${format.quantity(one.dose)}"
        app.anamnesis.ui.kit.Item("$what, ${format.time(one.time)}", i, series.size, one.repeats(format), icon = Icons.Rounded.NotificationsActive)
    }
}

@Composable
private fun Series.repeats(format: Format): String {
    val days = when {
        until == from -> format.day(from)
        weekdays.isNotEmpty() -> weekdays.sorted().joinToString(", ") { format.weekdayFull(uniffi.anamnesis_core.Weekday.entries[it.ordinal]) }
        else -> androidx.compose.ui.res.pluralStringResource(R.plurals.schedule_every_days, everyDays, everyDays)
    }
    val start = if (until != from && from > LocalDate.now()) stringResource(R.string.reminder_from, format.day(from)) else null
    val end = if (until == from) null else until?.let { stringResource(R.string.reminder_until, format.day(it)) } ?: stringResource(R.string.reminder_no_end)
    return listOfNotNull(days, start, end).joinToString(" · ")
}

@Composable
private fun Choice(text: String, on: Boolean, onChoose: () -> Unit) = Row(
    Modifier.fillMaxWidth().heightIn(min = 56.dp).selectable(on, role = Role.RadioButton, onClick = onChoose), Arrangement.spacedBy(12.dp), Alignment.CenterVertically,
) {
    RadioButton(on, null, Modifier.padding(start = 8.dp))
    Text(text, style = MaterialTheme.typography.bodyLarge)
}

@StringRes private fun Why.text() = when (this) {
    Why.NOT_TAKING -> R.string.no_reminders_not_taking
    Why.DOSE_UNKNOWN -> R.string.no_reminders_dose
    Why.NO_TIMES -> R.string.no_reminders_times
    Why.AS_NEEDED -> R.string.no_reminders_as_needed
    Why.NOT_POSSIBLE -> R.string.no_reminders_not_possible
    Why.UNSURE -> R.string.no_reminders_unsure
}

/** On the page of a medicine: add, or see that they are on. */
@Composable
fun ReminderButton(course: String) {
    val nav = LocalNav.current
    val outside = rememberOutsideSettings()
    if (course in outside.medicines()) {
        Text(stringResource(R.string.reminders_on), style = MaterialTheme.typography.bodyLarge)
        CalendarSilent(outside)
        OtherButton(stringResource(R.string.remove_reminders)) { outside.stopReminding(course) }
    } else MainButton(stringResource(R.string.add_reminders)) { nav.to("remind/$course") }
}

/** After a scan, where they fit. */
@Composable
fun Offers(saved: List<Record>) {
    val nav = LocalNav.current
    val settings = LocalSettings.current
    val format = rememberFormat()
    val outside = rememberOutsideSettings()
    val calendar by settings.calendar.collectAsStateWithLifecycle()
    val medicines = outside.medicines()
    val courses = saved.filter { it.body is Body.Course }
    CalendarSilent(outside)
    courses.filter { it.id !in medicines }.forEach { course ->
        OtherButton(if (courses.size == 1) stringResource(R.string.add_reminders) else stringResource(R.string.add_reminders_for, format.title(course))) { nav.to("remind/${course.id}") }
    }
    if (!calendar && saved.any { (it.body as? Body.Appointment)?.value?.run { status == AppointmentStatus.BOOKED && plannedFor?.start != null } == true }) {
        OtherButton(stringResource(R.string.add_to_calendar)) { outside.turn(true) }
        Text(stringResource(R.string.add_to_calendar_help), style = MaterialTheme.typography.bodyMedium)
    }
}

/** What happened to reminders since the person last looked. */
@Composable
fun ReminderNotices(names: suspend (String) -> Record?) {
    val app = LocalContext.current.applicationContext as? AnamnesisApp ?: return
    val news by app.calendar.news.collectAsStateWithLifecycle()
    val stuck by app.calendar.stuck.collectAsStateWithLifecycle()
    val format = rememberFormat()
    if (stuck) CalendarNotAllowed(R.string.reminders_stuck, Modifier.padding(top = 12.dp))
    if (news.isEmpty()) return
    val titles by androidx.compose.runtime.produceState(emptyMap<String, String>(), news) {
        value = news.associate { it.course to try { names(it.course)?.let(format::title) } catch (e: kotlinx.coroutines.CancellationException) { throw e } catch (_: Exception) { null } }.mapNotNull { (k, v) -> v?.let { k to it } }.toMap()
    }
    val unknown = stringResource(R.string.kind_course)
    val gone = news.filter { it.gone }.map { titles[it.course] ?: unknown }
    val changed = news.filter { !it.gone }.map { titles[it.course] ?: unknown }
    val text = listOfNotNull(
        if (changed.isEmpty()) null else stringResource(R.string.reminders_changed, changed.joinToString(", ")),
        if (gone.isEmpty()) null else stringResource(R.string.reminders_gone, gone.joinToString(", ")),
    ).joinToString("\n")
    Notice(text, Icons.Rounded.NotificationsActive, Modifier.padding(top = 12.dp), action = stringResource(R.string.ok), onAction = app.calendar::newsSeen)
}
