package app.anamnesis.ui.screens

import android.content.ActivityNotFoundException
import android.content.Intent
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.DirectionsWalk
import androidx.compose.material.icons.rounded.SmartToy
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material.icons.rounded.Watch
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.R
import app.anamnesis.data.Daily
import app.anamnesis.data.DayValue
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.daily
import app.anamnesis.health.HealthApp
import app.anamnesis.health.HealthImport
import app.anamnesis.health.HealthImport.Problem
import app.anamnesis.health.HealthStore
import app.anamnesis.text.Format
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.ActionModel
import app.anamnesis.ui.Load
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalHealth
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.LocalSettings
import app.anamnesis.ui.ScreenModel
import app.anamnesis.ui.kit.Blank
import app.anamnesis.ui.kit.Chips
import app.anamnesis.ui.kit.DailyChart
import app.anamnesis.ui.kit.Grouped
import app.anamnesis.ui.kit.Labelled
import app.anamnesis.ui.kit.ListPage
import app.anamnesis.ui.kit.MainButton
import app.anamnesis.ui.kit.Notice
import app.anamnesis.ui.kit.SectionTitle
import app.anamnesis.ui.kit.SwitchRow
import app.anamnesis.ui.kit.marks
import java.text.NumberFormat
import java.time.LocalDate
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import uniffi.anamnesis_core.Collection
import uniffi.anamnesis_core.DailySummary
import uniffi.anamnesis_core.Quantity

class HealthSwitchModel(private val health: HealthImport) : ActionModel() {
    fun start() = act { health.start() }
    fun stop() = act { health.stop() }
}

/** The one entry in Settings: a switch, when it was last updated, and what stands in the way. */
fun LazyListScope.healthSettings(health: HealthImport) {
    item(key = "health-title") { SectionTitle(stringResource(R.string.group_daily)) }
    item(key = "health") {
        val nav = LocalNav.current
        val format = rememberFormat()
        val on by LocalSettings.current.health.collectAsStateWithLifecycle()
        val status by health.status.collectAsStateWithLifecycle()
        val model = viewModel { HealthSwitchModel(health) }
        val busy by model.busy.collectAsStateWithLifecycle()
        val support = when {
            !on -> stringResource(R.string.health_off_help)
            else -> status.lastDone?.let { stringResource(R.string.synced_at, format.timestamp(it)) } ?: stringResource(R.string.health_never)
        }
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            // Turning it on shows first what is read, and who can see it.
            Grouped(0, 1) { SwitchRow(stringResource(R.string.health_connect), on, { if (it) nav.to("health") else model.stop() }, support = support, enabled = !busy) }
            if (on) HealthProblem(health)
        }
    }
}

/** Nothing when all is well. */
@Composable
private fun HealthProblem(health: HealthImport, modifier: Modifier = Modifier) {
    val nav = LocalNav.current
    val status by health.status.collectAsStateWithLifecycle()
    val model = viewModel { HealthSwitchModel(health) }
    val (text, action) = when (status.problem ?: return) {
        Problem.NEEDS_APP -> R.string.health_needs_app to R.string.health_get_app
        Problem.NO_ACCESS -> R.string.health_no_access to R.string.health_allow
        Problem.OTHER_PHONE -> R.string.health_other_phone to R.string.health_import_here
        Problem.ASK_AGAIN -> R.string.health_again to R.string.health_import_here
        Problem.NOTHING_YET -> R.string.health_nothing_yet to R.string.health_show_how
    }
    val here = status.problem == Problem.OTHER_PHONE || status.problem == Problem.ASK_AGAIN
    Notice(stringResource(text), Icons.Rounded.Warning, modifier, action = stringResource(action), onAction = { if (here) model.start() else nav.to("health") })
}

class HealthModel(repo: HealthRepository, private val health: HealthImport) : ScreenModel<HealthModel.Data>(repo) {
    /** [agents] can already read where the values go. Null when that cannot be found out now. */
    class Data(val agents: List<String>?, val otherPhone: Boolean)

    override suspend fun load(): Data {
        val agents = try {
            repo.agents().filter { agent -> !agent.ended && agent.grants.any { it.collection == Collection.GENERAL } }.map { it.name }
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            null
        }
        return Data(agents, repo.importer()?.isThisDevice == false)
    }

    private val _refused = MutableStateFlow(false)
    /** The person came back from the phone's page without sharing anything. */
    val refused: StateFlow<Boolean> = _refused

    fun answered(done: () -> Unit) {
        var given = false
        act({ if (given) done() }) {
            given = health.store.allowed().isNotEmpty()
            _refused.value = !given
            if (given) health.start()
        }
    }
}

/** What is read and who can see it, before the phone asks what to share. */
@Composable
fun HealthScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val context = LocalContext.current
    val health = LocalHealth.current ?: return
    val model = viewModel { HealthModel(repo, health) }
    val state by model.state.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    val refused by model.refused.collectAsStateWithLifecycle()
    var presence by remember { mutableStateOf(health.store.presence()) }
    LifecycleResumeEffect(Unit) {
        presence = health.store.presence()
        onPauseOrDispose {}
    }
    val ask = rememberLauncherForActivityResult(health.store.ask) { model.answered(nav::back) }
    fun open(page: Intent?) { try { page?.let(context::startActivity) } catch (_: ActivityNotFoundException) {} }
    fun open() = open(health.store.settings())
    val apps = remember(presence) { health.store.apps() }
    ListPage(stringResource(R.string.health_connect), nav::back, state, model) { data ->
        item(key = "about") { HealthExplained(listOf(R.string.health_explained, R.string.health_explained_more, R.string.health_explained_choose)) }
        apps.forEach { (app, page) ->
            val (how, name) = when (app) {
                HealthApp.SAMSUNG -> R.string.health_from_samsung to R.string.health_open_samsung
                HealthApp.GOOGLE -> R.string.health_from_google to R.string.health_open_google
            }
            item(key = app) { Notice(stringResource(how), Icons.Rounded.Watch, Modifier.padding(top = 12.dp), action = stringResource(name), onAction = { open(page) }) }
        }
        if (data.agents?.isEmpty() != true) item(key = "agents") {
            Notice(data.agents?.let { stringResource(R.string.health_agents, it.joinToString(", ")) } ?: stringResource(R.string.health_agents_unknown), Icons.Rounded.SmartToy, Modifier.padding(top = 12.dp))
        }
        if (data.otherPhone) item(key = "other") { Notice(stringResource(R.string.health_other_phone_now), Icons.Rounded.Warning, Modifier.padding(top = 12.dp)) }
        if (refused) item(key = "refused") { Notice(stringResource(R.string.health_nothing_shared), Icons.Rounded.Warning, Modifier.padding(top = 12.dp), action = stringResource(R.string.health_open), onAction = ::open) }
        item(key = "go") {
            Column(Modifier.padding(top = 20.dp), Arrangement.spacedBy(12.dp)) {
                if (presence == HealthStore.Presence.READY) MainButton(stringResource(if (data.otherPhone) R.string.health_import_here else R.string.health_continue), busy) { ask.launch(health.store.permissions) }
                else {
                    Notice(stringResource(R.string.health_needs_app), Icons.Rounded.Warning)
                    MainButton(stringResource(R.string.health_get_app), onClick = ::open)
                }
            }
        }
    }
}

@Composable
fun HealthExplained(texts: List<Int>, modifier: Modifier = Modifier) = Column(modifier.padding(horizontal = 4.dp), Arrangement.spacedBy(12.dp)) {
    texts.forEach { Text(stringResource(it), style = MaterialTheme.typography.bodyLarge) }
}

class DailyModel(repo: HealthRepository, private val today: () -> LocalDate = LocalDate::now) : ScreenModel<DailyModel.Data>(repo) {
    class Data(val from: LocalDate, val to: LocalDate, val range: Int, /** Every metric that has values at all, with those in the range. */ val metrics: Map<Daily, Map<LocalDate, DayValue>>)

    private var range = 30

    fun show(days: Int) {
        range = days
        reload()
    }

    override suspend fun load(): Data {
        val to = today()
        val from = to.minusDays(range - 1L)
        return Data(from, to, range, repo.daily().mapValues { (_, days) -> days.filterKeys { it in from..to } })
    }
}

@Composable
fun DailyScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val health = LocalHealth.current
    val on by LocalSettings.current.health.collectAsStateWithLifecycle()
    val model = viewModel { DailyModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    ListPage(stringResource(R.string.group_daily), nav::back, state, model) { data ->
        // Otherwise the charts would just end, and nobody would know why.
        if (health != null && on) item(key = "problem") { HealthProblem(health, Modifier.padding(bottom = 12.dp)) }
        if (data.metrics.isEmpty()) {
            item(key = "none") { Blank(Icons.Rounded.DirectionsWalk, stringResource(R.string.nothing_yet)) }
            return@ListPage
        }
        item(key = "range") { Chips(listOf(30, 365), { it == data.range }, { stringResource(if (it == 30) R.string.range_month else R.string.range_year) }, model::show) }
        item(key = "gaps") { Text(stringResource(R.string.daily_gaps), Modifier.padding(4.dp, 8.dp), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant) }
        data.metrics.entries.forEachIndexed { i, (daily, days) -> item(key = daily) { Grouped(i, data.metrics.size) { DailyCard(daily, days, data) } } }
    }
}

@Composable
private fun DailyCard(daily: Daily, days: Map<LocalDate, DayValue>, data: DailyModel.Data) = Column(Modifier.padding(16.dp), Arrangement.spacedBy(8.dp)) {
    val nav = LocalNav.current
    val format = rememberFormat()
    val title = stringResource(daily.title)
    var picked by rememberSaveable(data.range) { mutableStateOf<LocalDate?>(null) }
    Text(title, style = MaterialTheme.typography.titleMedium)
    val numbers = remember(days) { days.mapNotNull { (day, v) -> v.value.value.toDoubleOrNull()?.let { day to it } }.toMap() }
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    if (numbers.isEmpty()) return@Column Text(stringResource(R.string.daily_none_in_range), style = MaterialTheme.typography.bodyMedium, color = quiet)
    val count = pluralStringResource(R.plurals.daily_days, numbers.size, numbers.size, data.range)
    Text(listOf(summary(daily, days, numbers, format), count).joinToString(" · "), style = MaterialTheme.typography.bodyLarge)
    val bars = daily == Daily.STEPS || daily == Daily.SLEEP
    val hours = stringResource(R.string.hours_short)
    val whole = remember { NumberFormat.getIntegerInstance() }
    DailyChart(
        data.from, data.to, numbers, bars, marks(numbers.values.min(), numbers.values.max(), fromZero = bars, inMinutes = daily == Daily.SLEEP),
        axis = { if (daily == Daily.SLEEP) hours.format((it / 60).toInt()) else whole.format(it) },
        spoken = stringResource(R.string.daily_spoken, title, count), picked = picked, onPick = { picked = it },
    )
    picked?.let { day ->
        val value = days[day]
        Text(format.day(day) + ": " + (value?.let { format.daily(daily.metric, it.value) } ?: stringResource(R.string.daily_no_value)), style = MaterialTheme.typography.bodyMedium)
        if (value != null) TextButton({ nav.open(value.record) }) { Text(stringResource(R.string.daily_open)) }
    }
    if (daily == Daily.SLEEP) Text(stringResource(R.string.daily_sleep_help), style = MaterialTheme.typography.bodySmall, color = quiet)
}

/** The mean of the days that have a value. For the weight, the last one says more. */
@Composable
private fun summary(daily: Daily, days: Map<LocalDate, DayValue>, numbers: Map<LocalDate, Double>, format: Format): String =
    if (daily == Daily.WEIGHT) stringResource(R.string.daily_latest, format.daily(daily.metric, days.getValue(numbers.keys.max()).value))
    else stringResource(R.string.daily_average, format.daily(daily.metric, Quantity(numbers.values.average().toString(), "", null)))

/** Every value of one day. */
fun LazyListScope.dailyBody(summary: DailySummary) {
    val values = listOf(R.string.daily_total to summary.total, R.string.daily_mean to summary.average, R.string.daily_lowest to summary.minimum, R.string.daily_highest to summary.maximum).filter { it.second != null }
    item(key = "daily-day") { Grouped(0, values.size + 1) { Labelled(stringResource(R.string.daily_day), rememberFormat().isoDate(summary.day), Modifier.padding(16.dp, 12.dp)) } }
    values.forEachIndexed { i, (label, value) ->
        item(key = "daily-$label") { Grouped(i + 1, values.size + 1) { Labelled(stringResource(label), rememberFormat().daily(summary.metric, value!!), Modifier.padding(16.dp, 12.dp)) } }
    }
}
