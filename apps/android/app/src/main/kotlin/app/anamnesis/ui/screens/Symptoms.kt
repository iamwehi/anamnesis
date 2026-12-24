package app.anamnesis.ui.screens

import app.anamnesis.ui.kit.OtherButton
import app.anamnesis.ui.kit.MainButton
import app.anamnesis.data.noteAgent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.MonitorHeart
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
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
import app.anamnesis.data.id
import app.anamnesis.data.names
import app.anamnesis.data.newestFirst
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
import java.time.LocalDate
import java.text.NumberFormat
import uniffi.anamnesis_core.*

val Record.entry get() = (body as Body.SymptomEntry).value

private const val SHOWN_ENTRIES = 60

/** The strongest entry of each day in the range. A day that is missing here was not noted: that is not a zero. */
fun strongestByDay(entries: List<Record>, range: ClosedRange<LocalDate>): Map<LocalDate, Int> =
    entries.mapNotNull { e -> e.entry.happenedAt.dayOrNull()?.takeIf { it in range }?.let { day -> e.entry.severity?.let { day to it.toInt() } } }
        .groupBy({ it.first }, { it.second }).mapValues { it.value.max() }

/** A change to a medicine, numbered on the chart and named below it. */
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
        val days = strongestByDay(entries, from..to)
        val changes = repo.courses(to.toString()).flatMap { it.history }
            .mapNotNull { r -> (r.body as Body.Regimen).value.effectiveFrom.dayOrNull()?.takeIf { it in from..to }?.let { ChartChange(it, r) } }.sortedBy { it.day }
        return Data(
            symptom, repo.names(listOf(symptom.body) + changes.map { it.regimen.body }), repo.symptomStats(id, from.toString(), to.toString()), from, to, days, changes, entries,
            symptom.envelope.documents.mapNotNull { repo.get(it) }, repo.history(id).sortedByDescending { it.envelope.version }, range, repo.noteAgent(symptom),
            entries.take(SHOWN_ENTRIES).mapNotNull { e -> repo.noteAgent(e)?.let { e.id to it } }.toMap(),
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun SymptomScreen(id: String) {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val format = rememberFormat()
    val model = viewModel { SymptomModel(repo, id) }
    val state by model.state.collectAsStateWithLifecycle()
    val data = (state as? Load.Ready)?.value
    ListPage(
        data?.let { format.title(it.symptom) } ?: stringResource(R.string.kind_symptom), nav::back, state, model,
        actions = { if (data != null) RecordMenu(data.symptom, remember(model) { RecordActions(repo, model) }) },
    ) { loaded ->
        if (loaded == null) {
            item { Blank(Icons.Rounded.MonitorHeart, stringResource(R.string.record_gone)) }
            return@ListPage
        }
        item(key = "now") { Column(Modifier.padding(bottom = 12.dp)) { MainButton(stringResource(R.string.note_it_now)) { nav.to("strength?symptom=$id") } } }
        item(key = "range") { Chips(listOf(7, 30, 365), { it == loaded.range }, { stringResource(when (it) { 7 -> R.string.range_week; 30 -> R.string.range_month; else -> R.string.range_year }) }, model::show) }
        item(key = "chart") {
            Grouped(0, 2) {
                Column(Modifier.padding(16.dp), Arrangement.spacedBy(12.dp)) {
                    Text(stringResource(R.string.chart_title), style = MaterialTheme.typography.titleSmall)
                    SymptomChart(loaded.from, loaded.to, loaded.days, loaded.changes.map { it.day })
                    val notes = listOfNotNull(R.string.chart_gaps, if (loaded.changes.isEmpty()) null else R.string.not_a_cause)
                    notes.forEach { Text(stringResource(it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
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
        }
        item(key = "more") {
            Column(Modifier.padding(top = 16.dp), Arrangement.spacedBy(8.dp)) {
                OtherButton(stringResource(R.string.chat_ask_about)) { nav.to("chat?about=$id") }
                OtherButton(stringResource(R.string.show_to_doctor)) { nav.to("summary") }
                OtherButton(stringResource(R.string.remind_feel)) { nav.to("remind-feel") }
            }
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
                    e.severity?.let { stringResource(R.string.strength_line, it.toInt(), stringResource(strengthWord(it.toInt()))) }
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
}
