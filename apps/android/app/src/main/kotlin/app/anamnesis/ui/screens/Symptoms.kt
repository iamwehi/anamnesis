package app.anamnesis.ui.screens

import app.anamnesis.data.noteAgent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.MonitorHeart
import app.anamnesis.ui.kit.MainAction
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.R
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.dayOrNull
import app.anamnesis.data.fuzzy
import app.anamnesis.data.id
import app.anamnesis.data.names
import app.anamnesis.data.newestFirst
import app.anamnesis.data.ownDraft
import app.anamnesis.data.term
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.Load
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.ScreenModel
import app.anamnesis.ui.kit.Blank
import app.anamnesis.ui.kit.Chips
import app.anamnesis.ui.kit.Grouped
import app.anamnesis.ui.kit.Item
import app.anamnesis.ui.kit.Labelled
import app.anamnesis.ui.kit.ListPage
import app.anamnesis.ui.kit.SectionTitle
import app.anamnesis.ui.kit.SymptomChart
import java.time.Instant
import java.time.LocalDate
import java.text.NumberFormat
import uniffi.anamnesis_core.*

private val Record.entry get() = (body as Body.SymptomEntry).value

suspend fun HealthRepository.logSymptom(symptom: Record, severity: UByte, triggers: String, note: String) {
    val entry = SymptomEntry(symptom.id, fuzzy(Instant.now()), severity, null, triggers.split(',', '\n').mapNotNull { term(it) }, emptyList())
    create(ownDraft(Body.SymptomEntry(entry), symptom.envelope.collection, note))
}

class SymptomsModel(repo: HealthRepository) : ScreenModel<List<SymptomsModel.Line>>(repo) {
    class Line(val symptom: Record, val latest: Record?)

    override suspend fun load(): List<Line> {
        val entries = repo.list(RecordKind.SYMPTOM_ENTRY).groupBy { it.entry.symptom }
        return repo.list(RecordKind.SYMPTOM).map { s -> Line(s, entries[s.id]?.sortedWith(newestFirst)?.firstOrNull()) }
            .sortedBy { (it.symptom.body as Body.Symptom).value.ended != null }
    }

    fun log(symptom: Record, severity: UByte, triggers: String, note: String, done: () -> Unit) = act(done) { repo.logSymptom(symptom, severity, triggers, note) }
}

@Composable
fun SymptomsScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { SymptomsModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    var checking by remember { mutableStateOf<Record?>(null) }
    ListPage(
        stringResource(R.string.tab_symptoms), null, state, model, actions = { CommonActions() },
        floating = { MainAction(stringResource(R.string.add_symptom), Icons.Rounded.Add) { nav.new(RecordKind.SYMPTOM) } },
    ) { lines ->
        if (lines.isEmpty()) item { Blank(Icons.Rounded.MonitorHeart, stringResource(R.string.no_symptoms)) }
        val (past, current) = lines.partition { (it.symptom.body as Body.Symptom).value.ended != null }
        listOf(R.string.current_symptoms to current, R.string.past_symptoms to past).forEach { (heading, group) ->
            if (group.isEmpty()) return@forEach
            item(key = heading) { SectionTitle(stringResource(heading)) }
            group.forEachIndexed { i, line ->
                item(key = line.symptom.id) {
                    val format = rememberFormat()
                    Item(
                        format.title(line.symptom), i, group.size,
                        line.latest?.let { stringResource(R.string.last_entry, format.subtitle(it.body)) } ?: stringResource(R.string.never_logged),
                        trailing = if (group === current) ({ FilledTonalButton({ checking = line.symptom }) { Text(stringResource(R.string.log)) } }) else null,
                    ) { nav.open(line.symptom) }
                }
            }
        }
    }
    checking?.let { symptom -> CheckInSheet(symptom, { severity, triggers, note, done -> model.log(symptom, severity, triggers, note, done) }) { checking = null } }
}

/** A change to a medicine, numbered on the chart and named below it. */
private const val SHOWN_ENTRIES = 60

class ChartChange(val day: LocalDate, val regimen: Record)

class SymptomModel(repo: HealthRepository, private val id: String, private val today: () -> LocalDate = LocalDate::now) : ScreenModel<SymptomModel.Data?>(repo) {
    class Data(
        val symptom: Record, val names: Map<String, Record>, val stats: SymptomStats, val from: LocalDate, val to: LocalDate,
        /** The worst severity logged on each day. A day that is missing was not logged. */
        val days: Map<LocalDate, Int>, val changes: List<ChartChange>, val entries: List<Record>, val documents: List<Record>, val versions: List<Record>, val range: Int, val noteAgent: String?,
        /** By entry: the agent that wrote its note. */
        val entryNoteAgents: Map<String, String>,
    )

    private var range = 30

    fun show(days: Int) {
        range = days
        reload()
    }

    override suspend fun load(): Data? {
        val symptom = repo.get(id) ?: return null
        val to = today()
        val from = to.minusDays(range - 1L)
        val entries = repo.list(RecordKind.SYMPTOM_ENTRY).filter { it.entry.symptom == id }.sortedWith(newestFirst)
        val days = entries.mapNotNull { e -> e.entry.happenedAt.dayOrNull()?.takeIf { it in from..to }?.let { day -> e.entry.severity?.let { day to it.toInt() } } }
            .groupBy({ it.first }, { it.second }).mapValues { it.value.max() }
        val changes = repo.courses(to.toString()).flatMap { it.history }
            .mapNotNull { r -> (r.body as Body.Regimen).value.effectiveFrom.dayOrNull()?.takeIf { it in from..to }?.let { ChartChange(it, r) } }.sortedBy { it.day }
        return Data(
            symptom, repo.names(listOf(symptom.body) + changes.map { it.regimen.body }), repo.symptomStats(id, from.toString(), to.toString()), from, to, days, changes, entries,
            symptom.envelope.documents.mapNotNull { repo.get(it) }, repo.history(id).sortedByDescending { it.envelope.version }, range, repo.noteAgent(symptom),
            entries.take(SHOWN_ENTRIES).mapNotNull { e -> repo.noteAgent(e)?.let { e.id to it } }.toMap(),
        )
    }

    fun log(symptom: Record, severity: UByte, triggers: String, note: String, done: () -> Unit) = act(done) { repo.logSymptom(symptom, severity, triggers, note) }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun SymptomScreen(id: String) {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val format = rememberFormat()
    val model = viewModel { SymptomModel(repo, id) }
    val state by model.state.collectAsStateWithLifecycle()
    var checking by remember { mutableStateOf(false) }
    val data = (state as? Load.Ready)?.value
    ListPage(
        data?.let { format.title(it.symptom) } ?: stringResource(R.string.kind_symptom), nav::back, state, model,
        actions = { if (data != null) RecordMenu(data.symptom, remember(model) { RecordActions(repo, model) }) },
        floating = { if (data != null) MainAction(stringResource(R.string.add_entry), Icons.Rounded.Add) { checking = true } },
    ) { loaded ->
        if (loaded == null) {
            item { Blank(Icons.Rounded.MonitorHeart, stringResource(R.string.record_gone)) }
            return@ListPage
        }
        item(key = "range") { Chips(listOf(14, 30, 90), { it == loaded.range }, { pluralStringResource(R.plurals.days, it, it) }, model::show) }
        item(key = "chart") {
            Grouped(0, 2) {
                Column(Modifier.padding(16.dp), Arrangement.spacedBy(12.dp)) {
                    Text(stringResource(R.string.chart_title), style = MaterialTheme.typography.titleSmall)
                    SymptomChart(loaded.from, loaded.to, loaded.days, loaded.changes.map { it.day })
                    Text(stringResource(R.string.chart_gaps), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
        item(key = "stats") {
            Grouped(1, 2) {
                FlowRow(Modifier.padding(16.dp), Arrangement.spacedBy(24.dp), Arrangement.spacedBy(12.dp)) {
                    val none = stringResource(R.string.not_logged_short)
                    val number = remember { NumberFormat.getNumberInstance().apply { maximumFractionDigits = 1 } }
                    Labelled(stringResource(R.string.stat_current), loaded.stats.current?.toString() ?: none)
                    Labelled(stringResource(R.string.stat_average), loaded.stats.average?.let(number::format) ?: none)
                    Labelled(stringResource(R.string.stat_worst), loaded.stats.worst?.toString() ?: none)
                    Labelled(stringResource(R.string.stat_logged), stringResource(R.string.stat_logged_value, loaded.stats.daysLogged.toInt(), loaded.stats.daysInRange.toInt()))
                }
            }
        }
        if (loaded.changes.isNotEmpty()) {
            item { SectionTitle(stringResource(R.string.changes_in_range)) }
            loaded.changes.forEachIndexed { i, change ->
                item(key = "change-${change.regimen.id}") {
                    val regimen = (change.regimen.body as Body.Regimen).value
                    Item(
                        "${i + 1}. ${format.title(change.regimen, loaded.names)}", i, loaded.changes.size,
                        listOfNotNull(format.day(change.day), regimen.dose?.let(format::quantity), regimen.reason).joinToString(" · "),
                    ) { nav.open(RecordKind.COURSE, regimen.course) }
                }
            }
            item { Text(stringResource(R.string.not_a_cause), Modifier.padding(16.dp, 8.dp), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
        }
        item { SectionTitle(stringResource(R.string.entries)) }
        if (loaded.entries.isEmpty()) item { Item(stringResource(R.string.never_logged)) }
        val recent = loaded.entries.take(SHOWN_ENTRIES)
        recent.forEachIndexed { i, entry ->
            item(key = entry.id) {
                val e = entry.entry
                val agent = loaded.entryNoteAgents[entry.id]
                val note = entry.envelope.note?.let { if (agent == null) it else stringResource(R.string.note_from_with_text, agent, it) }
                Item(
                    e.severity?.let { stringResource(if (it.toInt() == 0) R.string.severity_absent else R.string.severity_of_ten, it.toInt()) }
                        ?: e.count?.let { pluralStringResource(R.plurals.times_counted, it.toInt(), it.toInt()) } ?: stringResource(R.string.no_severity),
                    i, recent.size,
                    listOfNotNull(format.date(e.happenedAt), e.triggers.joinToString(", ") { it.text }.ifEmpty { null }, note).joinToString(" · "),
                ) { nav.open(entry) }
            }
        }
        item { SectionTitle(stringResource(R.string.about_symptom)) }
        recordBody(loaded.symptom.body, loaded.names)
        provenance(loaded.symptom, loaded.documents, loaded.versions, loaded.noteAgent)
    }
    if (checking && data != null) CheckInSheet(data.symptom, { severity, triggers, note, done -> model.log(data.symptom, severity, triggers, note, done) }) { checking = false }
}
