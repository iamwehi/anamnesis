package app.anamnesis.ui.screens

import app.anamnesis.text.UiText
import uniffi.anamnesis_ffi.AppException
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Info
import androidx.compose.material.icons.rounded.VisibilityOff
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.R
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.id
import app.anamnesis.data.kind
import app.anamnesis.data.names
import app.anamnesis.text.label
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.Load
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.ScreenModel
import app.anamnesis.ui.kit.Blank
import app.anamnesis.ui.kit.Confirm
import app.anamnesis.ui.kit.Grouped
import app.anamnesis.ui.kit.Item
import app.anamnesis.ui.kit.Labelled
import app.anamnesis.ui.kit.ListPage
import app.anamnesis.ui.kit.MainButton
import app.anamnesis.ui.kit.Notice
import app.anamnesis.ui.kit.OtherButton
import app.anamnesis.ui.kit.SectionTitle
import app.anamnesis.ui.kit.ZoomablePage
import uniffi.anamnesis_core.Body
import uniffi.anamnesis_core.Record
import uniffi.anamnesis_core.RecordState
import uniffi.anamnesis_ffi.LateEntry

/** What others wrote while the server was out of date. None of it counts until the person keeps it, one by one. */
class LateModel(repo: HealthRepository) : ScreenModel<LateModel.Data>(repo) {
    class Data(val entries: List<LateEntry>, val names: Map<String, Record>)

    override suspend fun load(): Data {
        val entries = repo.lateEntries()
        // They often name each other.
        return Data(entries, entries.associate { it.entry.id to it.entry } + repo.names(entries.flatMap { listOfNotNull(it.entry.body, it.current?.body) }))
    }
    fun keep(entry: LateEntry, done: () -> Unit) = act(done, failed = { if (it is AppException.Refused) say(UiText(R.string.late_first)) }) { repo.keepLateEntry(entry.entry.envelope.versionId) }
    fun discard(entry: LateEntry, done: () -> Unit) = act(done) { repo.discardLateEntry(entry.entry.envelope.versionId) }
}

/** It says that a record of the person is wrong. It adds nothing. */
private val LateEntry.marksWrong get() = entry.envelope.state == RecordState.ENTERED_IN_ERROR

/** Never by the source that the entry names: whoever wrote it chose that. */
@Composable
private fun LateEntry.who(): String = agentName ?: stringResource(R.string.late_phone)

@Composable
fun LateScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { LateModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    ListPage(stringResource(R.string.late_title), nav::back, state, model) { data ->
        if (data.entries.isEmpty()) {
            item { Blank(Icons.Rounded.CheckCircle, stringResource(R.string.late_none)) }
            return@ListPage
        }
        item(key = "about") {
            Column(Modifier.padding(4.dp, 0.dp, 4.dp, 12.dp), Arrangement.spacedBy(12.dp)) {
                Text(stringResource(R.string.late_text), style = MaterialTheme.typography.bodyLarge)
                Notice(stringResource(R.string.late_phones_first), Icons.Rounded.Info)
            }
        }
        data.entries.forEachIndexed { i, late ->
            item(key = late.entry.envelope.versionId) {
                val format = rememberFormat()
                Item(
                    format.title(late.entry, data.names), i, data.entries.size, listOfNotNull(late.who(), late.at?.let(format::timestamp)).joinToString("\n"),
                    over = stringResource(late.entry.body.kind().label()).let { if (late.marksWrong) stringResource(R.string.late_marked, it) else it },
                ) { nav.to("late/${late.entry.envelope.versionId}") }
            }
        }
    }
}

@Composable
fun LateEntryScreen(version: String) {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val context = LocalContext.current
    val model = viewModel { LateModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    var asking by remember { mutableStateOf<LateEntry?>(null) }
    val wrong = (state as? Load.Ready)?.value?.entries?.any { it.entry.envelope.versionId == version && it.marksWrong } == true
    ListPage(stringResource(if (wrong) R.string.late_wrong_title else R.string.late_one_title), nav::back, state, model) { data ->
        val late = data.entries.firstOrNull { it.entry.envelope.versionId == version }
        if (late == null) {
            item { Blank(Icons.Rounded.CheckCircle, stringResource(R.string.late_gone)) }
            return@ListPage
        }
        val entry = late.entry
        item(key = "who") {
            val format = rememberFormat()
            Grouped(0, 1) {
                Column(Modifier.padding(16.dp), Arrangement.spacedBy(12.dp)) {
                    Text(format.title(entry, data.names), style = MaterialTheme.typography.titleLarge)
                    Labelled(stringResource(R.string.late_who), late.who())
                    late.at?.let { Labelled(stringResource(R.string.late_when), format.timestamp(it)) }
                    if (wrong) Text(stringResource(R.string.late_wrong_text), style = MaterialTheme.typography.bodyLarge)
                }
            }
        }
        item { SectionTitle(stringResource(R.string.late_content)) }
        recordBody(entry.body, data.names)
        entry.envelope.note?.let { note -> item(key = "note") { Grouped(0, 1, Modifier.padding(top = 8.dp)) { Labelled(stringResource(R.string.note), note, Modifier.padding(16.dp, 12.dp)) } } }
        if (entry.body is Body.Document) item(key = "pages") {
            val original = viewModel(key = "pages") { PagesModel(repo, entry.id, late = entry) }
            LaunchedEffect(original) { original.open(context) }
            val pages by original.pages.collectAsStateWithLifecycle()
            Column(Modifier.padding(top = 12.dp), Arrangement.spacedBy(8.dp)) {
                val shown = pages
                if (shown == null) CircularProgressIndicator()
                else if (shown.isEmpty()) Blank(Icons.Rounded.VisibilityOff, stringResource(R.string.original_unavailable))
                else shown.forEachIndexed { i, page -> ZoomablePage(page, stringResource(R.string.page_of, i + 1, shown.size)) }
            }
        }
        item { SectionTitle(stringResource(R.string.late_now)) }
        item(key = "now") {
            val format = rememberFormat()
            val current = late.current
            if (current == null) Grouped(0, 1) { Text(stringResource(R.string.late_nothing), Modifier.padding(16.dp)) }
            else Item(format.title(current, data.names), support = format.subtitle(current.body)) { nav.open(current) }
        }
        item(key = "choose") {
            Column(Modifier.padding(top = 16.dp), Arrangement.spacedBy(12.dp)) {
                MainButton(stringResource(if (wrong) R.string.late_wrong_keep else R.string.late_keep), busy) { model.keep(late, nav::back) }
                OtherButton(stringResource(R.string.delete), !busy) { asking = late }
            }
        }
    }
    asking?.let { late ->
        val text = if (late.current == null) R.string.late_delete_all else R.string.late_delete_text
        Confirm(stringResource(R.string.delete_forever), stringResource(text), stringResource(R.string.delete), onDismiss = { asking = null }) { model.discard(late, nav::back) }
    }
}
