package app.anamnesis.ui.screens

import androidx.compose.material.icons.rounded.History
import androidx.compose.foundation.layout.Column
import androidx.compose.material.icons.rounded.Edit
import androidx.compose.foundation.BorderStroke
import androidx.compose.ui.graphics.Color
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import app.anamnesis.ui.Nav
import androidx.compose.foundation.lazy.LazyListScope
import uniffi.anamnesis_core.CourseView
import uniffi.anamnesis_core.CourseStatus
import app.anamnesis.data.dayOrNull
import app.anamnesis.data.newestFirst
import app.anamnesis.ui.kit.Grouped
import app.anamnesis.ui.kit.SmallChart
import androidx.compose.material.icons.rounded.Medication
import androidx.compose.material.icons.rounded.Mood
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CalendarMonth
import androidx.compose.material.icons.rounded.CallSplit
import androidx.compose.material.icons.rounded.CloudOff
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.DoneAll
import androidx.compose.material.icons.rounded.DocumentScanner
import androidx.compose.material.icons.rounded.Forum
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material.icons.rounded.SmartToy
import androidx.compose.material.icons.rounded.TaskAlt
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.R
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.id
import app.anamnesis.data.names
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.ScreenModel
import app.anamnesis.ui.kit.Blank
import app.anamnesis.ui.kit.Item
import app.anamnesis.ui.kit.ListPage
import app.anamnesis.ui.kit.Notice
import app.anamnesis.ui.kit.SectionTitle
import java.time.LocalDate
import uniffi.anamnesis_core.AppointmentStatus
import uniffi.anamnesis_core.Body
import uniffi.anamnesis_core.Record
import uniffi.anamnesis_core.RecordKind
import uniffi.anamnesis_core.RecommendationKind
import uniffi.anamnesis_core.RecommendationStatus
import uniffi.anamnesis_ffi.Proposal

/** Everything that waits for the person, whatever it came from. */
class Waiting(/** By document: how many things were found on it. */ val papers: List<Pair<Record, Int>>, /** By agent. */ val suggestions: Map<String, Int>, val twoVersions: Int) {
    val count get() = papers.size + suggestions.size + if (twoVersions > 0) 1 else 0
}

/** The papers a suggestion of our own scan came from. An agent's suggestion is never shown as one. */
fun Proposal.paper(): String? = proposed.envelope.documents.firstOrNull().takeIf { agentName == null }

suspend fun HealthRepository.waiting(): Waiting {
    val all = proposals()
    val papers = all.groupBy { it.paper() }.mapNotNull { (id, found) -> id?.let { get(it) }?.let { it to thingsFound(found).size } }
    val others = all.filter { it.paper().let { id -> id == null || papers.none { p -> p.first.id == id } } }
    return Waiting(papers, others.groupingBy { it.agentName.orEmpty() }.eachCount(), conflicts().size)
}

/** The next appointment and what is still to do, three at most. */
fun comingUp(appointments: List<Record>, advice: List<Record>, today: LocalDate): List<Record> {
    fun start(r: Record) = when (val b = r.body) { is Body.Appointment -> b.value.plannedFor; is Body.Recommendation -> b.value.due; else -> null }?.start ?: "9999"
    val next = appointments.filter { r -> (r.body as Body.Appointment).value.run { status == AppointmentStatus.BOOKED && plannedFor?.start?.let { it.take(10) >= today.toString().take(minOf(it.length, 10)) } == true } }.minByOrNull(::start)
    val toBook = appointments.filter { (it.body as Body.Appointment).value.status == AppointmentStatus.TO_BOOK }
    val open = advice.filter { r ->
        (r.body as Body.Recommendation).value.run {
            // "Come back if it gets worse" has no moment of its own, and an appointment for it already stands here.
            (status == RecommendationStatus.OPEN || status == RecommendationStatus.PLANNED) && kind != RecommendationKind.RETURN_IF && toBook.none { it.id in actedOnBy } && next?.id !in actedOnBy
        }
    }
    return (listOfNotNull(next) + (toBook + open).sortedBy(::start)).take(3)
}

class HomeModel(repo: HealthRepository, private val today: () -> LocalDate = LocalDate::now) : ScreenModel<HomeModel.Data>(repo) {
    class Data(
        val waiting: Waiting, val coming: List<Record>, val names: Map<String, Record>, val empty: Boolean, val notSaved: Boolean,
        val symptoms: List<Felt>, val medicines: List<CourseView>, val from: LocalDate, val to: LocalDate,
        /** Written by others while the server was out of date. */ val late: Int,
    )

    override suspend fun load(): Data {
        val coming = comingUp(repo.list(RecordKind.APPOINTMENT), repo.list(RecordKind.RECOMMENDATION), today())
        val waiting = repo.waiting()
        val empty = waiting.count == 0 && coming.isEmpty() && Group.entries.all { g -> g.kinds.all { repo.list(it).isEmpty() } }
        val to = today()
        val from = to.minusDays(29)
        val medicines = repo.courses(to.toString()).filter { it.status == CourseStatus.ACTIVE }
        return Data(waiting, coming, repo.names(coming.map { it.body }), empty, repo.syncStatus().problem != null, repo.feltLately(from, to), medicines, from, to, repo.lateEntries().size)
    }
}

/** A symptom noted in the last 30 days, with its last entry. */
class Felt(val symptom: Record, val last: Record, val days: Map<LocalDate, Int>)

suspend fun HealthRepository.feltLately(from: LocalDate, to: LocalDate): List<Felt> {
    val entries = list(RecordKind.SYMPTOM_ENTRY).filter { e -> e.entry.severity != null && e.entry.happenedAt.dayOrNull()?.let { it in from..to } == true }.groupBy { it.entry.symptom }
    return list(RecordKind.SYMPTOM).mapNotNull { symptom ->
        val mine = entries[symptom.id]?.sortedWith(newestFirst) ?: return@mapNotNull null
        Felt(symptom, mine.first(), strongestByDay(mine, from..to))
    }.sortedWith { a, b -> newestFirst.compare(a.last, b.last) }
}

@Composable
fun HomeScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { HomeModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    ListPage(
        stringResource(R.string.tab_home), null, state, model,
        actions = {
            TextButton({ nav.to("settings") }) {
                Icon(Icons.Rounded.Settings, null, Modifier.padding(end = 8.dp))
                Text(stringResource(R.string.settings))
            }
        },
    ) { data ->
        item(key = "scan") { Large(stringResource(R.string.scan_document), Icons.Rounded.DocumentScanner, true) { nav.to("scan") } }
        item(key = "ask") { Large(stringResource(R.string.ask_question), Icons.Rounded.Forum, false) { nav.to("chat") } }
        item(key = "feel") { Large(stringResource(R.string.how_do_i_feel), Icons.Rounded.Mood, false) { nav.to("feel") } }
        item(key = "add") {
            var adding by rememberSaveable { mutableStateOf(false) }
            Quieter(stringResource(R.string.add_record), stringResource(R.string.add_record_help)) { adding = true }
            if (adding) AddSheet(null) { adding = false }
        }
        if (data.empty) item(key = "empty") { Text(stringResource(R.string.home_empty), Modifier.padding(8.dp, 20.dp), style = MaterialTheme.typography.bodyLarge) }
        if (data.notSaved) item(key = "sync") {
            Notice(stringResource(R.string.not_saved_online), Icons.Rounded.CloudOff, Modifier.padding(top = 12.dp), action = stringResource(R.string.details), onAction = { nav.to("sync") })
        }
        if (data.late > 0) item(key = "late") {
            Notice(pluralStringResource(R.plurals.late_count, data.late, data.late), Icons.Rounded.History, Modifier.padding(top = 12.dp), title = stringResource(R.string.late_title), action = stringResource(R.string.look), onAction = { nav.to("late") })
        }
        item(key = "silent") { CalendarSilent(rememberOutsideSettings(), Modifier.padding(top = 12.dp)) }
        item(key = "reminders") { ReminderNotices { repo.get(it) } }
        item(key = "calendar") { CalendarChangesNotice() }
        if (data.waiting.count > 0) {
            item { SectionTitle(stringResource(R.string.to_check)) }
            item(key = "check") {
                Item(pluralStringResource(R.plurals.to_check, data.waiting.count, data.waiting.count), support = stringResource(R.string.to_check_help), icon = Icons.Rounded.TaskAlt) { nav.to("to-check") }
            }
        }
        health(data, nav)
        if (data.coming.isNotEmpty()) {
            item { SectionTitle(stringResource(R.string.coming_up)) }
            data.coming.forEachIndexed { i, record ->
                item(key = record.id) {
                    val format = rememberFormat()
                    Item(format.title(record, data.names), i, data.coming.size, format.subtitle(record.body), icon = Icons.Rounded.CalendarMonth) { nav.open(record) }
                }
            }
        }
    }
}

private const val SHOWN = 3

/** To read and to open. Nothing here has to be ticked. */
private fun LazyListScope.health(data: HomeModel.Data, nav: Nav) {
    val symptoms = data.symptoms.take(SHOWN)
    val medicines = data.medicines.take(SHOWN)
    val more = listOfNotNull(
        if (data.symptoms.size > SHOWN) R.string.all_symptoms to Group.SYMPTOMS else null,
        if (data.medicines.size > SHOWN) R.string.all_medicines to Group.MEDICINES else null,
    )
    val rows = symptoms.size + medicines.size + more.size
    if (rows == 0) return
    item { SectionTitle(stringResource(R.string.my_health_now)) }
    symptoms.forEachIndexed { i, felt -> item(key = "felt-${felt.symptom.id}") { FeltRow(felt, data.from, data.to, i, rows) { nav.open(felt.symptom) } } }
    medicines.forEachIndexed { i, view ->
        item(key = "medicine-${view.course.id}") {
            val format = rememberFormat()
            val regimen = view.regimen
            Item(
                format.title(view.course), symptoms.size + i, rows,
                listOfNotNull(regimen?.dose?.let(format::quantity) ?: stringResource(R.string.dose_unknown), regimen?.schedule?.let(format::schedule)).joinToString(" · "),
                icon = Icons.Rounded.Medication,
            ) { nav.open(view.course) }
        }
    }
    more.forEachIndexed { i, (text, group) ->
        item(key = group) {
            Grouped(symptoms.size + medicines.size + i, rows, onClick = { nav.to("group/${group.name}") }) {
                Text(stringResource(text), Modifier.heightIn(min = 48.dp).padding(16.dp, 14.dp), style = MaterialTheme.typography.titleMedium, color = MaterialTheme.colorScheme.primary)
            }
        }
    }
}

/** A symptom with its last strength in words and the line of the last 30 days. */
@Composable
fun FeltRow(felt: Felt, from: LocalDate, to: LocalDate, index: Int, count: Int, onClick: () -> Unit) = Grouped(index, count, onClick = onClick) {
    val format = rememberFormat()
    Row(Modifier.padding(16.dp, 12.dp), Arrangement.spacedBy(16.dp), Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            val value = felt.last.entry.severity!!.toInt()
            val day = felt.last.entry.happenedAt.dayOrNull()!!
            val at = when (day) { to -> stringResource(R.string.today); to.minusDays(1) -> stringResource(R.string.yesterday); else -> format.dayShort(day) }
            Text(format.title(felt.symptom), style = MaterialTheme.typography.titleMedium)
            Text(stringResource(R.string.last_strength, stringResource(strengthWord(value)).lowercase(), value, at), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        SmallChart(from, to, felt.days, Modifier.size(112.dp, 44.dp))
    }
}

/** The three things this app is for. */
@Composable
private fun Large(text: String, icon: ImageVector, first: Boolean, onClick: () -> Unit) {
    val colours = MaterialTheme.colorScheme
    Surface(
        onClick, Modifier.fillMaxWidth().padding(vertical = 5.dp), shape = RoundedCornerShape(28.dp),
        color = if (first) colours.primary else colours.primaryContainer, contentColor = if (first) colours.onPrimary else colours.onPrimaryContainer,
    ) {
        Row(Modifier.heightIn(min = 88.dp).padding(24.dp, 12.dp), Arrangement.spacedBy(20.dp), Alignment.CenterVertically) {
            Icon(icon, null, Modifier.size(40.dp))
            Text(text, style = MaterialTheme.typography.headlineSmall)
        }
    }
}

/** The way without a scan. As wide as the three, but only an outline. */
@Composable
private fun Quieter(text: String, help: String, onClick: () -> Unit) = Surface(
    onClick, Modifier.fillMaxWidth().padding(vertical = 5.dp), shape = RoundedCornerShape(28.dp), color = Color.Transparent,
    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outline),
) {
    Row(Modifier.heightIn(min = 64.dp).padding(24.dp, 10.dp), Arrangement.spacedBy(28.dp), Alignment.CenterVertically) {
        Icon(Icons.Rounded.Edit, null, Modifier.padding(start = 4.dp).size(28.dp), tint = MaterialTheme.colorScheme.primary)
        Column {
            Text(text, style = MaterialTheme.typography.titleLarge)
            Text(help, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

class ToCheckModel(repo: HealthRepository) : ScreenModel<Waiting>(repo) {
    override suspend fun load() = repo.waiting()
}

@Composable
fun ToCheckScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { ToCheckModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    ListPage(stringResource(R.string.to_check), nav::back, state, model) { waiting ->
        val total = waiting.count
        if (total == 0) item { Blank(Icons.Rounded.DoneAll, stringResource(R.string.nothing_to_review)) }
        waiting.papers.forEachIndexed { i, (paper, found) ->
            item(key = paper.id) {
                Item(rememberFormat().title(paper), i, total, pluralStringResource(R.plurals.things_found, found, found), icon = Icons.Rounded.Description) { nav.to("found?document=${paper.id}") }
            }
        }
        waiting.suggestions.entries.forEachIndexed { i, (agent, found) ->
            item(key = "agent-$agent") {
                val title = if (agent.isEmpty()) stringResource(R.string.suggestions) else stringResource(R.string.suggested_by_agent, agent)
                Item(title, waiting.papers.size + i, total, pluralStringResource(R.plurals.things_found, found, found), icon = Icons.Rounded.SmartToy) { nav.to("found") }
            }
        }
        if (waiting.twoVersions > 0) item(key = "versions") {
            Item(stringResource(R.string.changed_twice), total - 1, total, pluralStringResource(R.plurals.conflicts_waiting, waiting.twoVersions, waiting.twoVersions), icon = Icons.Rounded.CallSplit) { nav.to("conflicts") }
        }
    }
}
