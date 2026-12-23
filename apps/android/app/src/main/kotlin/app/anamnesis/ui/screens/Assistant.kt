package app.anamnesis.ui.screens

import android.content.Context
import android.content.Intent
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Share
import androidx.compose.material.icons.rounded.SearchOff
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.R
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.dayOrNull
import app.anamnesis.data.id
import app.anamnesis.data.kind
import app.anamnesis.data.names
import app.anamnesis.text.UiText
import app.anamnesis.text.describeError
import app.anamnesis.text.label
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.ActionModel
import app.anamnesis.ui.Load
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.ScreenModel
import app.anamnesis.ui.kit.Blank
import app.anamnesis.ui.kit.ColumnPage
import app.anamnesis.ui.kit.DateInput
import app.anamnesis.ui.kit.Item
import app.anamnesis.ui.kit.ListPage
import app.anamnesis.ui.kit.MainButton
import app.anamnesis.ui.kit.Notice
import app.anamnesis.ui.kit.SwitchRow
import app.anamnesis.ui.kit.TextInput
import java.io.IOException
import java.time.Instant
import java.time.LocalDate
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.anamnesis_core.FuzzyDate
import uniffi.anamnesis_core.IpsPatient
import uniffi.anamnesis_core.Record
import uniffi.anamnesis_ffi.Answer

/** An answer with the records it relies on. */
class Cited(val question: String?, val answer: Answer, val records: List<Record>, val names: Map<String, Record>)

suspend fun HealthRepository.cited(question: String?, answer: Answer): Cited {
    val records = answer.cites.distinct().mapNotNull { get(it) }
    return Cited(question, answer, records, names(records.map { it.body }))
}

class AskModel(private val repo: HealthRepository) : ActionModel() {
    /** Newest last. Kept in memory only. */
    private val _answers = MutableStateFlow<List<Cited>>(emptyList())
    val answers: StateFlow<List<Cited>> = _answers

    fun ask(question: String, includeSensitive: Boolean, done: () -> Unit) {
        val asked = question.trim()
        if (asked.isEmpty()) return
        act(done) { _answers.value += repo.cited(asked, repo.ask(asked, includeSensitive)) }
    }
}

@Composable
fun AskScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { AskModel(repo) }
    val answers by model.answers.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    var question by rememberSaveable { mutableStateOf("") }
    var sensitive by rememberSaveable { mutableStateOf(false) }
    ColumnPage(stringResource(R.string.ask), nav::back, model) {
        TextInput(stringResource(R.string.your_question), question, { question = it }, multiline = true, help = R.string.ask_help)
        SwitchRow(stringResource(R.string.include_sensitive), sensitive, { sensitive = it }, support = stringResource(R.string.include_sensitive_help))
        MainButton(stringResource(if (busy) R.string.asking else R.string.ask_button), busy, question.isNotBlank()) { model.ask(question, sensitive) { question = "" } }
        PrivateNote()
        answers.asReversed().forEach { CitedAnswer(it) }
    }
}

@Composable
private fun PrivateNote() = Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
    Icon(Icons.Rounded.Lock, null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
    Text(stringResource(R.string.private_ai_note), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
private fun CitedAnswer(cited: Cited) = Column(Modifier.fillMaxWidth().semantics { liveRegion = LiveRegionMode.Polite }, Arrangement.spacedBy(12.dp)) {
    val nav = LocalNav.current
    val format = rememberFormat()
    cited.question?.let { Text(it, Modifier.semantics { heading() }, style = MaterialTheme.typography.titleMedium) }
    if (!cited.answer.complete) Notice(stringResource(R.string.answer_incomplete), Icons.Rounded.Warning, serious = true)
    if (!cited.answer.supported) Notice(cited.answer.text, Icons.Rounded.SearchOff, title = stringResource(R.string.answer_unsupported))
    else SelectionContainer { Column(verticalArrangement = Arrangement.spacedBy(8.dp)) { Markdown(cited.answer.text) } }
    if (cited.answer.supported || cited.records.isNotEmpty()) Text(stringResource(if (cited.records.isEmpty()) R.string.no_citations else R.string.based_on), style = MaterialTheme.typography.titleSmall)
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        cited.records.forEachIndexed { i, record ->
            Item(format.title(record, cited.names), i, cited.records.size, format.subtitle(record.body), over = stringResource(record.body.kind().label())) { nav.open(record) }
        }
    }
}

/** Headings, bullets and bold. The core writes nothing else. */
@Composable
fun ColumnScope.Markdown(text: String) = text.lines().forEach { line ->
    val trimmed = line.trim()
    when {
        trimmed.isEmpty() -> {}
        trimmed.startsWith("#") -> Text(
            trimmed.trimStart('#').trim(), Modifier.padding(top = 8.dp).semantics { heading() },
            style = if (trimmed.startsWith("##")) MaterialTheme.typography.titleMedium else MaterialTheme.typography.titleLarge,
        )
        trimmed.startsWith("- ") || trimmed.startsWith("* ") -> Row(Modifier.padding(start = if (line.startsWith("  ")) 20.dp else 4.dp), Arrangement.spacedBy(8.dp)) {
            Text("•", style = MaterialTheme.typography.bodyLarge)
            Text(bold(trimmed.drop(2)), style = MaterialTheme.typography.bodyLarge)
        }
        else -> Text(bold(trimmed), style = MaterialTheme.typography.bodyLarge)
    }
}

fun bold(text: String): AnnotatedString = buildAnnotatedString {
    val parts = text.split("**")
    parts.forEachIndexed { i, part ->
        if (i % 2 == 1 && i < parts.lastIndex) withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) { append(part) }
        else append(if (i % 2 == 1) "**$part" else part)
    }
}

class PrepareModel(private val repo: HealthRepository, private val appointment: String?) : ActionModel() {
    private val _answer = MutableStateFlow<Cited?>(null)
    val answer: StateFlow<Cited?> = _answer

    fun prepare(includeSensitive: Boolean) = act { _answer.value = repo.cited(null, repo.visitSummary(appointment, includeSensitive)) }
}

@Composable
fun PrepareScreen(appointment: String?) {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val context = LocalContext.current
    val model = viewModel { PrepareModel(repo, appointment) }
    val answer by model.answer.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    var sensitive by rememberSaveable { mutableStateOf(false) }
    ColumnPage(stringResource(R.string.prepare_visit), nav::back, model) {
        Text(stringResource(R.string.prepare_help), style = MaterialTheme.typography.bodyLarge)
        SwitchRow(stringResource(R.string.include_sensitive), sensitive, { sensitive = it }, support = stringResource(R.string.include_sensitive_help))
        MainButton(stringResource(R.string.write_summary), busy) { model.prepare(sensitive) }
        PrivateNote()
        answer?.let { cited ->
            CitedAnswer(cited)
            OutlinedButton({ shareText(context, cited.answer.text) }) { Text(stringResource(R.string.share)) }
        }
    }
}

fun shareText(context: Context, text: String) {
    val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text)
    context.startActivity(Intent.createChooser(send, null))
}

// Searching.

class SearchModel(private val repo: HealthRepository) : ActionModel() {
    class Found(val records: List<Record>, val names: Map<String, Record>)

    private val _found = MutableStateFlow<Found?>(null)
    val found: StateFlow<Found?> = _found
    private var running: Job? = null

    fun search(text: String) {
        running?.cancel()
        if (text.isBlank()) {
            _found.value = null
            return
        }
        running = viewModelScope.launch {
            delay(200)
            _found.value = try {
                val records = repo.search(text.trim())
                Found(records, repo.names(records.map { it.body }))
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                say(describeError(e))
                null
            }
        }
    }
}

@Composable
fun SearchScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val format = rememberFormat()
    val model = viewModel { SearchModel(repo) }
    val found by model.found.collectAsStateWithLifecycle()
    var text by rememberSaveable { mutableStateOf("") }
    ColumnPage(stringResource(R.string.search), nav::back, model) {
        TextInput(stringResource(R.string.search_records), text, { text = it; model.search(it) })
        val result = found
        when {
            result == null -> Blank(Icons.Rounded.Search, stringResource(R.string.search_help))
            result.records.isEmpty() -> Blank(Icons.Rounded.Search, stringResource(R.string.search_nothing))
            else -> Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                result.records.take(100).forEachIndexed { i, record ->
                    Item(format.title(record, result.names), i, minOf(result.records.size, 100), format.subtitle(record.body), over = stringResource(record.body.kind().label())) { nav.open(record) }
                }
            }
        }
    }
}

// Summary for a clinician, and export.

class SummaryModel(repo: HealthRepository) : ScreenModel<String>(repo) {
    override suspend fun load() = repo.clinicianSummary(LocalDate.now().toString())

    suspend fun export(name: String, born: LocalDate?): String = repo.exportIpsFor(Instant.now().toEpochMilli(), IpsPatient(name.trim().ifEmpty { null }, born?.toString()))
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun SummaryScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val context = LocalContext.current
    val model = viewModel { SummaryModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    // Not saved over process death: they are used once and never stored.
    var name by remember { mutableStateOf("") }
    var born by remember { mutableStateOf<FuzzyDate?>(null) }
    val create = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/json")) { uri ->
        if (uri != null) model.act(done = { model.say(UiText(R.string.exported)) }) {
            val file = model.export(name, born?.dayOrNull())
            withContext(Dispatchers.IO) { (context.contentResolver.openOutputStream(uri, "wt") ?: throw IOException()).use { it.write(file.toByteArray()) } }
        }
    }
    ColumnPage(stringResource(R.string.summary), nav::back, model) {
        when (val loaded = state) {
            is Load.Loading -> LinearProgressIndicator(Modifier.fillMaxWidth())
            is Load.Failed -> Text(stringResource(loaded.why.id, *loaded.why.args.toTypedArray()))
            is Load.Ready -> {
                SelectionContainer { Column(verticalArrangement = Arrangement.spacedBy(6.dp)) { Markdown(loaded.value) } }
                Button({ shareText(context, loaded.value) }) {
                    Icon(Icons.Rounded.Share, null, Modifier.padding(end = 8.dp))
                    Text(stringResource(R.string.share_summary))
                }
                Text(stringResource(R.string.share_warning), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        Text(stringResource(R.string.export_title), Modifier.padding(top = 16.dp).semantics { heading() }, style = MaterialTheme.typography.titleLarge)
        Text(stringResource(R.string.export_help), style = MaterialTheme.typography.bodyMedium)
        Notice(stringResource(R.string.export_missing), Icons.Rounded.Warning, title = stringResource(R.string.export_missing_title))
        val vague = born != null && born?.dayOrNull() == null
        TextInput(stringResource(R.string.export_name), name, { name = it }, help = R.string.export_not_stored)
        DateInput(stringResource(R.string.export_born), born, { born = it }, problem = if (vague) R.string.problem_exact_day else null)
        OutlinedButton({ create.launch("health-summary.fhir.json") }, Modifier.fillMaxWidth(), enabled = !busy && !vague) {
            if (busy) CircularProgressIndicator(Modifier.padding(end = 8.dp))
            Text(stringResource(R.string.export_button))
        }
    }
}
