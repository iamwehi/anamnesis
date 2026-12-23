package app.anamnesis.ui.screens

import androidx.compose.material.icons.rounded.EditCalendar
import androidx.compose.ui.platform.LocalContext
import app.anamnesis.AnamnesisApp
import app.anamnesis.quick.logPlanned
import app.anamnesis.quick.key
import app.anamnesis.quick.Logged
import app.anamnesis.ui.LocalAccount
import uniffi.anamnesis_ffi.AppException
import app.anamnesis.ui.Load
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowLeft
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.AutoAwesome
import androidx.compose.material.icons.rounded.CallSplit
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.CloudOff
import androidx.compose.material.icons.rounded.EventAvailable
import androidx.compose.material.icons.rounded.HelpOutline
import androidx.compose.material.icons.rounded.RemoveCircleOutline
import androidx.compose.material.icons.rounded.Schedule
import androidx.compose.material.icons.rounded.Tonality
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.R
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.dayOrNull
import app.anamnesis.data.fuzzy
import app.anamnesis.data.id
import app.anamnesis.data.latestDay
import app.anamnesis.data.names
import app.anamnesis.data.ownDraft
import app.anamnesis.data.save
import app.anamnesis.data.term
import app.anamnesis.forms.decimal
import app.anamnesis.text.label
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.ScreenModel
import app.anamnesis.ui.kit.Chips
import app.anamnesis.ui.kit.Grouped
import app.anamnesis.ui.kit.Item
import app.anamnesis.ui.kit.ListPage
import app.anamnesis.ui.kit.MainButton
import app.anamnesis.ui.kit.Notice
import app.anamnesis.ui.kit.QuantityInput
import app.anamnesis.ui.kit.ScaleInput
import app.anamnesis.ui.kit.SectionTitle
import app.anamnesis.ui.kit.TextInput
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import uniffi.anamnesis_core.*

/** One symptom's check-ins of a day, and what was logged that day. */
class SymptomCheckIns(val symptom: Record, val planned: List<CheckIn>, val entries: List<Record>)

class TodayModel(repo: HealthRepository, private val now: () -> Instant = Instant::now, private val zone: ZoneId = ZoneId.systemDefault()) : ScreenModel<TodayModel.Data>(repo) {
    class Data(
        val day: LocalDate, val isToday: Boolean, val doses: List<PlannedDose>, val asNeeded: List<CourseView>, val checkIns: List<SymptomCheckIns>,
        val appointments: List<Record>, val proposals: Int, val conflicts: Int, val syncProblem: Boolean, val hasMedicines: Boolean, val names: Map<String, Record>,
        /** Logged doses as shown, so a change applies to exactly these versions. */
        val intakes: Map<String, Record>,
        val todo: AccountTodo?,
    )

    private val _day = MutableStateFlow(today())
    val day: StateFlow<LocalDate> = _day
    private fun today() = now().atZone(zone).toLocalDate()

    fun show(day: LocalDate) {
        _day.value = day
        reload()
    }

    override suspend fun load(): Data {
        val day = _day.value
        val today = today()
        val courses = repo.courses(day.toString())
        val moment = now().toEpochMilli()
        val doses = repo.dosesForDay(day.toString(), zone.id, moment)
        val entries = repo.list(RecordKind.SYMPTOM_ENTRY).filter { (it.body as Body.SymptomEntry).value.happenedAt.dayOrNull() == day }
        val checkIns = repo.checkInsForDay(day.toString(), zone.id, moment).groupBy { it.symptom }.mapNotNull { (symptom, planned) ->
            repo.get(symptom)?.let { SymptomCheckIns(it, planned, entries.filter { e -> (e.body as Body.SymptomEntry).value.symptom == symptom }) }
        }
        val appointments = if (day != today) emptyList() else repo.list(RecordKind.APPOINTMENT).filter {
            val a = (it.body as Body.Appointment).value
            (a.status == AppointmentStatus.BOOKED || a.status == AppointmentStatus.TO_BOOK) && a.plannedFor?.latestDay()?.isBefore(today) != true
        }.sortedBy { (it.body as Body.Appointment).value.plannedFor?.start ?: "9999" }.take(4)
        val status = repo.syncStatus()
        return Data(
            day, day == today, doses,
            courses.filter { it.status == CourseStatus.ACTIVE && it.regimen?.schedule?.kind is ScheduleKind.AsNeeded },
            checkIns, appointments, repo.proposals().size, status.conflicts.toInt(), status.problem != null, courses.isNotEmpty(), repo.names(appointments.map { it.body }),
            doses.mapNotNull { it.intake }.mapNotNull { repo.get(it) }.associateBy { it.id },
            repo.accountTodo(now()),
        )
    }

    /** `atPlannedTime` is for a dose taken on time but logged later. */
    fun log(dose: PlannedDose, status: IntakeStatus, amount: Quantity?, reason: String?, atPlannedTime: Boolean, done: () -> Unit = {}) = act(done) {
        val whenTaken = fuzzy(if (atPlannedTime) Instant.ofEpochMilli(dose.plannedFor) else now(), zone)
        val why = term(reason)?.let { IntakeReason.Text(it) }
        val old = shown(dose)
        if (old != null) {
            val before = (old.body as Body.Intake).value
            repo.save(old, Body.Intake(before.copy(status = status, happenedAt = whenTaken, amount = amount, reason = why)))
        } else {
            if (repo.logPlanned(dose.key(), status, whenTaken, zone, now(), why) { amount } != Logged.NOW) throw AppException.Conflict()
        }
    }

    fun clear(dose: PlannedDose, done: () -> Unit) = act(done) { shown(dose)?.let { repo.markError(it.id, it.envelope.versionId) } }

    private fun shown(dose: PlannedDose): Record? = dose.intake?.let { (state.value as? Load.Ready)?.value?.intakes?.get(it) ?: throw AppException.Conflict() }

    fun checkIn(symptom: Record, severity: UByte, triggers: String, note: String, done: () -> Unit) = act(done) {
        val at = if (_day.value == today()) fuzzy(now(), zone) else fuzzy(_day.value)
        val causes = triggers.split(',', '\n').mapNotNull { term(it) }
        repo.create(ownDraft(Body.SymptomEntry(SymptomEntry(symptom.id, at, severity, null, causes, emptyList())), symptom.envelope.collection, note))
    }
}

@Composable
fun TodayScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { TodayModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    var dose by remember { mutableStateOf<PlannedDose?>(null) }
    var checking by remember { mutableStateOf<Record?>(null) }
    val door = LocalAccount.current
    val app = LocalContext.current.applicationContext as? AnamnesisApp
    val moved = app?.calendar?.changes?.collectAsStateWithLifecycle()?.value.orEmpty()
    ListPage(stringResource(R.string.tab_today), null, state, model, actions = { CommonActions() }) { data ->
        item(key = "day") { DaySwitcher(data.day, data.isToday, model::show) }
        if (data.proposals > 0) item(key = "proposals") {
            Notice(
                pluralStringResource(R.plurals.proposals_waiting, data.proposals, data.proposals), Icons.Rounded.AutoAwesome, Modifier.padding(vertical = 4.dp),
                action = stringResource(R.string.review), onAction = { nav.to("review") },
            )
        }
        if (data.conflicts > 0) item(key = "conflicts") {
            Notice(
                pluralStringResource(R.plurals.conflicts_waiting, data.conflicts, data.conflicts), Icons.Rounded.CallSplit, Modifier.padding(vertical = 4.dp),
                action = stringResource(R.string.choose), onAction = { nav.to("conflicts") },
            )
        }
        if (data.syncProblem) item(key = "sync") {
            Notice(stringResource(R.string.sync_problem), Icons.Rounded.CloudOff, Modifier.padding(vertical = 4.dp), action = stringResource(R.string.details), onAction = { nav.to("sync") })
        }

        accountTodo(data.todo, door, nav)
        if (moved.isNotEmpty()) item(key = "calendar") {
            Notice(
                pluralStringResource(R.plurals.calendar_changes, moved.size, moved.size), Icons.Rounded.EditCalendar, Modifier.padding(vertical = 4.dp),
                action = stringResource(R.string.review), onAction = { nav.to("calendar-changes") },
            )
        }

        item { SectionTitle(stringResource(R.string.doses)) }
        if (data.doses.isEmpty()) item {
            if (data.hasMedicines) Item(stringResource(R.string.no_doses))
            else Item(stringResource(R.string.no_medicines), support = stringResource(R.string.add_medicine)) { nav.to("add-medicine") }
        }
        data.doses.forEachIndexed { i, planned ->
            item(key = "dose-${planned.regimen}-${planned.plannedFor}") {
                DoseRow(planned, i, data.doses.size, onTake = { model.log(planned, IntakeStatus.TAKEN, planned.dose, null, atPlannedTime = !data.isToday) }, onSkip = { model.log(planned, IntakeStatus.SKIPPED, null, null, atPlannedTime = !data.isToday) }) { dose = planned }
            }
        }
        if (data.asNeeded.isNotEmpty()) {
            item { SectionTitle(stringResource(R.string.when_needed)) }
            data.asNeeded.forEachIndexed { i, view ->
                item(key = "needed-${view.course.id}") {
                    val format = rememberFormat()
                    Item(
                        format.title(view.course), i, data.asNeeded.size, listOfNotNull(view.regimen?.dose?.let(format::quantity), view.regimen?.schedule?.let(format::schedule)).joinToString(" · "),
                        trailing = { TextButton({ nav.new(RecordKind.INTAKE, view.course.id) }) { Text(stringResource(R.string.log)) } },
                    ) { nav.open(view.course) }
                }
            }
        }

        if (data.checkIns.isNotEmpty()) {
            item { SectionTitle(stringResource(R.string.check_ins)) }
            data.checkIns.forEachIndexed { i, due ->
                item(key = "check-${due.symptom.id}") {
                    val format = rememberFormat()
                    val latest = due.entries.maxByOrNull { (it.body as Body.SymptomEntry).value.happenedAt.start.orEmpty() }?.let { (it.body as Body.SymptomEntry).value.severity }
                    Item(
                        format.title(due.symptom), i, data.checkIns.size,
                        latest?.let { stringResource(R.string.logged_severity, it.toInt()) } ?: stringResource(if (due.planned.all { it.logged }) R.string.logged else R.string.dose_not_logged),
                        trailing = { FilledTonalButton({ checking = due.symptom }) { Text(stringResource(if (due.planned.any { !it.logged }) R.string.check_in else R.string.log_again)) } },
                    ) { nav.open(due.symptom) }
                }
            }
        }

        if (data.appointments.isNotEmpty()) {
            item { SectionTitle(stringResource(R.string.coming_up)) }
            data.appointments.forEachIndexed { i, record ->
                item(key = "appointment-${record.id}") {
                    val format = rememberFormat()
                    Item(format.title(record, data.names), i, data.appointments.size, format.subtitle(record.body), icon = Icons.Rounded.EventAvailable) { nav.open(record) }
                }
            }
        }
    }
    dose?.let { DoseSheet(it, model) { dose = null } }
    checking?.let { CheckInSheet(it, { severity, triggers, note, done -> model.checkIn(it, severity, triggers, note, done) }) { checking = null } }
}

@Composable
private fun DaySwitcher(day: LocalDate, isToday: Boolean, onDay: (LocalDate) -> Unit) = Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
    val format = rememberFormat()
    Text(format.dayLong(day), Modifier.weight(1f).padding(start = 4.dp), style = MaterialTheme.typography.titleMedium)
    if (!isToday) TextButton({ onDay(LocalDate.now()) }) { Text(stringResource(R.string.tab_today)) }
    IconButton({ onDay(day.minusDays(1)) }) { Icon(Icons.AutoMirrored.Rounded.KeyboardArrowLeft, stringResource(R.string.previous_day)) }
    IconButton({ onDay(day.plusDays(1)) }) { Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, stringResource(R.string.next_day)) }
}

private fun DoseState.icon(): ImageVector = when (this) {
    DoseState.UPCOMING -> Icons.Rounded.Schedule
    DoseState.NOT_LOGGED -> Icons.Rounded.HelpOutline
    DoseState.TAKEN -> Icons.Rounded.CheckCircle
    DoseState.PARTLY_TAKEN -> Icons.Rounded.Tonality
    DoseState.SKIPPED -> Icons.Rounded.RemoveCircleOutline
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun DoseRow(dose: PlannedDose, index: Int, count: Int, onTake: () -> Unit, onSkip: () -> Unit, onMore: () -> Unit) {
    val format = rememberFormat()
    val logged = dose.state in setOf(DoseState.TAKEN, DoseState.PARTLY_TAKEN, DoseState.SKIPPED)
    val time = format.time(dose.plannedFor).let { if (dose.approximate) stringResource(R.string.about_time, it) else it }
    Grouped(index, count, onClick = onMore) {
        Column(Modifier.padding(16.dp), Arrangement.spacedBy(8.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(16.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(dose.state.icon(), null, tint = if (logged) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant)
                Column(Modifier.weight(1f)) {
                    Text(dose.name, style = MaterialTheme.typography.titleMedium)
                    Text(
                        listOf(time, dose.dose?.let(format::quantity) ?: stringResource(R.string.dose_unknown), stringResource(dose.state.label())).joinToString(" · "),
                        style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            if (!logged) FlowRow(Modifier.padding(start = 40.dp), Arrangement.spacedBy(8.dp)) {
                val take = stringResource(R.string.take_named, dose.name)
                val skip = stringResource(R.string.skip_named, dose.name)
                val partly = stringResource(R.string.partly_named, dose.name)
                Button(onTake, Modifier.semantics { contentDescription = take }) { Text(stringResource(R.string.take), Modifier.clearAndSetSemantics {}) }
                OutlinedButton(onSkip, Modifier.semantics { contentDescription = skip }) { Text(stringResource(R.string.skip), Modifier.clearAndSetSemantics {}) }
                TextButton(onMore, Modifier.semantics { contentDescription = partly }) { Text(stringResource(R.string.partly), Modifier.clearAndSetSemantics {}) }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun DoseSheet(dose: PlannedDose, model: TodayModel, onClose: () -> Unit) {
    val format = rememberFormat()
    var status by remember { mutableStateOf(if (dose.state == DoseState.SKIPPED) IntakeStatus.SKIPPED else if (dose.state == DoseState.TAKEN) IntakeStatus.TAKEN else IntakeStatus.PARTLY_TAKEN) }
    var amount by remember { mutableStateOf(dose.dose?.copy(value = "")) }
    var reason by remember { mutableStateOf("") }
    var onTime by remember { mutableStateOf(dose.state != DoseState.UPCOMING) }
    val busy by model.busy.collectAsStateWithLifecycle()
    ModalBottomSheet(onClose) {
        Column(Modifier.padding(horizontal = 24.dp).padding(bottom = 24.dp).navigationBarsPadding().verticalScroll(rememberScrollState()), Arrangement.spacedBy(16.dp)) {
            Text(dose.name, style = MaterialTheme.typography.headlineSmall)
            Text(listOfNotNull(format.time(dose.plannedFor), dose.dose?.let(format::quantity)).joinToString(" · "), style = MaterialTheme.typography.bodyLarge)
            Chips(IntakeStatus.entries, { it == status }, { stringResource(it.label()) }) { status = it }
            if (status == IntakeStatus.PARTLY_TAKEN) QuantityInput(stringResource(R.string.field_amount_taken), amount, { amount = it }, help = R.string.help_leave_empty)
            Text(stringResource(R.string.field_when), style = MaterialTheme.typography.titleSmall)
            Chips(listOf(true, false), { it == onTime }, { if (it) stringResource(R.string.at_planned_time, format.time(dose.plannedFor)) else stringResource(R.string.now) }) { onTime = it }
            if (status != IntakeStatus.TAKEN) TextInput(stringResource(R.string.field_reason), reason, { reason = it }, help = R.string.optional)
            val badAmount = status == IntakeStatus.PARTLY_TAKEN && amount?.value?.isNotBlank() == true && (decimal(amount!!.value) == null || amount!!.unit.isBlank())
            MainButton(stringResource(R.string.save), busy, enabled = !badAmount) {
                val taken = when (status) {
                    IntakeStatus.TAKEN -> dose.dose
                    IntakeStatus.PARTLY_TAKEN -> amount?.let { a -> decimal(a.value)?.let { a.copy(value = it) } }
                    IntakeStatus.SKIPPED -> null
                }
                model.log(dose, status, taken, reason, onTime, onClose)
            }
            if (dose.intake != null) TextButton({ model.clear(dose, onClose) }, Modifier.align(Alignment.CenterHorizontally)) { Text(stringResource(R.string.clear_log)) }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun CheckInSheet(symptom: Record, onSave: (UByte, String, String, () -> Unit) -> Unit, onClose: () -> Unit) {
    val format = rememberFormat()
    var severity by remember { mutableStateOf<UByte?>(null) }
    var triggers by remember { mutableStateOf("") }
    var note by remember { mutableStateOf("") }
    ModalBottomSheet(onClose) {
        Column(Modifier.padding(horizontal = 24.dp).padding(bottom = 24.dp).navigationBarsPadding().verticalScroll(rememberScrollState()), Arrangement.spacedBy(16.dp)) {
            Text(format.title(symptom), style = MaterialTheme.typography.headlineSmall)
            Text(stringResource(R.string.how_strong), style = MaterialTheme.typography.bodyLarge)
            ScaleInput(severity) { severity = it }
            TextInput(stringResource(R.string.field_triggers), triggers, { triggers = it }, help = R.string.help_triggers)
            TextInput(stringResource(R.string.note), note, { note = it }, help = R.string.optional)
            MainButton(stringResource(R.string.save), enabled = severity != null) { severity?.let { onSave(it, triggers, note, onClose) } }
        }
    }
}
