package app.anamnesis.ui.screens

import app.anamnesis.ui.kit.Notice
import androidx.compose.material.icons.rounded.CheckCircle
import app.anamnesis.data.noteAgent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Edit
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.R
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.id
import app.anamnesis.data.kind
import app.anamnesis.data.names
import app.anamnesis.forms.forms
import app.anamnesis.text.label
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.ActionModel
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
import app.anamnesis.ui.kit.SectionTitle
import app.anamnesis.ui.kit.shown
import uniffi.anamnesis_core.AppointmentStatus
import uniffi.anamnesis_core.Body
import uniffi.anamnesis_core.Record
import uniffi.anamnesis_core.RecordKind

class RecordDetailModel(repo: HealthRepository, private val id: String) : ScreenModel<RecordDetailModel.Data?>(repo) {
    class Data(val record: Record, val names: Map<String, Record>, val documents: List<Record>, val versions: List<Record>, val noteAgent: String?)

    override suspend fun load(): Data? {
        val record = repo.get(id) ?: return null
        return Data(record, repo.names(listOf(record.body)), record.envelope.documents.mapNotNull { repo.get(it) }, repo.history(id).sortedByDescending { it.envelope.version }, repo.noteAgent(record))
    }
}

/** What any record screen can do with its record. */
class RecordActions(private val repo: HealthRepository, private val model: ActionModel) {
    fun markError(record: Record, done: () -> Unit) = model.act(done) { repo.markError(record.id, record.envelope.versionId) }
    /** Those that refer to others are the last, and go first. */
    fun undo(added: List<String>, done: () -> Unit) = model.act(done) { added.reversed().forEach { id -> repo.get(id)?.let { repo.markError(id, it.envelope.versionId) } } }
    fun deleteForever(id: String, done: () -> Unit) = model.act(done) { repo.deleteForever(id) }
}

/** Edit, "entered by mistake" and "delete forever", the same on every record screen. */
@Composable
fun RecordMenu(record: Record, actions: RecordActions, canEdit: Boolean = true) {
    val nav = LocalNav.current
    val id = record.id
    var open by remember { mutableStateOf(false) }
    var asking by remember { mutableStateOf(0) }
    if (canEdit) IconButton({ nav.edit(id) }) { Icon(Icons.Rounded.Edit, stringResource(R.string.edit)) }
    IconButton({ open = true }) { Icon(Icons.Rounded.MoreVert, stringResource(R.string.more)) }
    DropdownMenu(open, { open = false }) {
        DropdownMenuItem({ Text(stringResource(R.string.chat_ask_about)) }, { open = false; nav.to("chat?about=$id") })
        DropdownMenuItem({ Text(stringResource(R.string.mark_error)) }, { open = false; asking = 1 })
        DropdownMenuItem({ Text(stringResource(R.string.delete_forever)) }, { open = false; asking = 2 })
    }
    when (asking) {
        1 -> Confirm(stringResource(R.string.mark_error), stringResource(R.string.mark_error_text), stringResource(R.string.mark_error_confirm), onDismiss = { asking = 0 }) { actions.markError(record, nav::back) }
        2 -> Confirm(stringResource(R.string.delete_forever), stringResource(R.string.delete_forever_text), stringResource(R.string.delete_forever), onDismiss = { asking = 0 }) { actions.deleteForever(id, nav::back) }
    }
}

/** Above a record that the person has just typed in. */
fun LazyListScope.justAdded(added: List<String>, model: ActionModel, repo: HealthRepository, appointment: Record? = null) {
    if (added.isEmpty()) return
    item(key = "added") {
        val nav = LocalNav.current
        Column(Modifier.padding(bottom = 12.dp), Arrangement.spacedBy(12.dp)) {
            Notice(stringResource(R.string.saved_text), Icons.Rounded.CheckCircle, title = stringResource(R.string.saved_title), action = stringResource(R.string.undo), onAction = { RecordActions(repo, model).undo(added, nav::back) })
            appointment?.let { Offers(listOf(it)) }
        }
    }
}

@Composable
fun RecordDetailScreen(id: String, added: List<String> = emptyList()) {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val format = rememberFormat()
    val model = viewModel { RecordDetailModel(repo, id) }
    val state by model.state.collectAsStateWithLifecycle()
    val data = (state as? Load.Ready)?.value
    val title = data?.let { format.title(it.record, it.names) } ?: stringResource(R.string.record)
    ListPage(title, nav::back, state, model, actions = { if (data != null) RecordMenu(data.record, remember(model) { RecordActions(repo, model) }, data.record.body.kind() in forms) }) { loaded ->
        if (loaded == null) {
            item { Blank(Icons.Rounded.Description, stringResource(R.string.record_gone)) }
            return@ListPage
        }
        justAdded(added, model, repo, loaded.record.takeIf { it.body is Body.Appointment })
        recordBody(loaded.record.body, loaded.names)
        val appointment = (loaded.record.body as? Body.Appointment)?.value
        if (appointment != null) {
            item { SectionTitle(stringResource(R.string.next)) }
            if (appointment.visit == null && appointment.status != AppointmentStatus.CANCELLED) {
                item { Item(stringResource(R.string.record_visit), 0, 2, stringResource(R.string.record_visit_help)) { nav.new(RecordKind.VISIT, id) } }
            }
            item {
                val alone = appointment.visit != null || appointment.status == AppointmentStatus.CANCELLED
                Item(stringResource(R.string.prepare_visit), if (alone) 0 else 1, if (alone) 1 else 2, stringResource(R.string.prepare_visit_help)) { nav.to("prepare?appointment=$id") }
            }
        }
        provenance(loaded.record, loaded.documents, loaded.versions, loaded.noteAgent)
    }
}

/** Every filled-in field, in the order of the form. */
fun LazyListScope.recordBody(body: Body, names: Map<String, Record>) {
    if (body is Body.DailySummary) return dailyBody(body.value)
    val form = forms[body.kind()] ?: return
    val values = form.read(body)
    val filled = form.fields.filter { field -> values[field.key].let { it != null && it != "" && (it as? List<*>)?.isEmpty() != true } }
    filled.forEachIndexed { i, field ->
        item(key = "field-${field.key}") {
            val shown = shown(field, values[field.key]) ?: return@item
            val label = stringResource(shown.label)
            if (shown.text != null) Grouped(i, filled.size) { Labelled(label, shown.text, Modifier.padding(16.dp, 12.dp)) }
            else LinkRows(label, shown.links, names, i, filled.size)
        }
    }
}

@Composable
private fun LinkRows(label: String, links: List<String>, names: Map<String, Record>, index: Int, count: Int) {
    val nav = LocalNav.current
    val format = rememberFormat()
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        links.forEachIndexed { i, id ->
            val record = names[id]
            Item(
                record?.let { format.title(it, names) } ?: stringResource(R.string.unknown_record),
                index = if (i == 0) index else 1, count = if (i == links.lastIndex && index == count - 1) 2 else 3,
                over = label, support = record?.let { format.subtitle(it.body) }, onClick = record?.let { { nav.open(it) } },
            )
        }
    }
}

/** Where a record came from, its documents, notes and earlier versions. */
fun LazyListScope.provenance(record: Record, documents: List<Record>, versions: List<Record>, noteAgent: String?) {
    record.envelope.note?.let { note ->
        // Never let an agent's words pass for the person's or the app's.
        item { SectionTitle(noteAgent?.let { stringResource(R.string.note_from, it) } ?: stringResource(R.string.note)) }
        item { Grouped(0, 1) { Text(note, Modifier.padding(16.dp), style = MaterialTheme.typography.bodyLarge) } }
    }
    if (documents.isNotEmpty()) {
        item { SectionTitle(stringResource(R.string.kinds_document)) }
        documents.forEachIndexed { i, document ->
            item(key = "document-${document.id}") {
                val nav = LocalNav.current
                val format = rememberFormat()
                Item(format.title(document), i, documents.size, format.subtitle(document.body), icon = Icons.Rounded.Description) { nav.open(document) }
            }
        }
    }
    item { SectionTitle(stringResource(R.string.origin)) }
    item {
        Grouped(0, 2) { Labelled(stringResource(R.string.source), stringResource(record.envelope.source.kind.label()), Modifier.padding(16.dp, 12.dp)) }
    }
    item {
        Grouped(1, 2) { Labelled(stringResource(R.string.collection), stringResource(record.envelope.collection.label()), Modifier.padding(16.dp, 12.dp)) }
    }
    if (versions.isNotEmpty()) {
        item { SectionTitle(stringResource(R.string.versions)) }
        versions.forEachIndexed { i, version ->
            item(key = "version-${version.envelope.versionId}") {
                val format = rememberFormat()
                Item(
                    stringResource(R.string.version_line, version.envelope.version.toInt(), stringResource(version.envelope.state.label())), i, versions.size,
                    listOf(format.timestamp(version.envelope.recordedAt), format.subtitle(version.body)).filter(String::isNotBlank).joinToString("\n"),
                )
            }
        }
    }
}
