package app.anamnesis.ui.screens

import uniffi.anamnesis_core.SourceKind
import androidx.compose.material.icons.rounded.SmartToy
import androidx.compose.material.icons.rounded.Warning
import app.anamnesis.data.noteAgent
import uniffi.anamnesis_ffi.Reviewed
import uniffi.anamnesis_ffi.AppException
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.DoneAll
import androidx.compose.material.icons.rounded.Info
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.VisibilityOff
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.R
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.id
import app.anamnesis.data.kind
import app.anamnesis.data.links
import app.anamnesis.data.names
import app.anamnesis.forms.Field
import app.anamnesis.forms.Form
import app.anamnesis.forms.Values
import app.anamnesis.forms.forms
import app.anamnesis.text.UiText
import app.anamnesis.text.label
import app.anamnesis.text.rememberFormat
import app.anamnesis.text.resolve
import app.anamnesis.ui.Load
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.ScreenModel
import app.anamnesis.ui.kit.Blank
import app.anamnesis.ui.kit.FormFields
import app.anamnesis.ui.kit.LinkOptions
import app.anamnesis.ui.kit.Notice
import app.anamnesis.ui.kit.Page
import app.anamnesis.ui.kit.ZoomablePage
import app.anamnesis.ui.kit.shown
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import uniffi.anamnesis_core.Body
import uniffi.anamnesis_core.Record
import uniffi.anamnesis_core.RecordKind
import uniffi.anamnesis_core.RegimenChange
import uniffi.anamnesis_ffi.Proposal

/** Suggestions that mention each other, directly or through another one, in the order they must be accepted. */
fun linkedGroups(proposals: List<Proposal>): List<List<Proposal>> {
    val group = proposals.associate { it.proposed.id to mutableSetOf(it.proposed.id) }.toMutableMap()
    for (proposal in proposals) for (link in proposal.proposed.body.links()) {
        val a = group.getValue(proposal.proposed.id)
        val b = group[link] ?: continue
        if (a !== b) {
            a += b
            b.forEach { group[it] = a }
        }
    }
    // Records that others point to come first.
    val order = listOf(RecordKind.PROVIDER, RecordKind.CONDITION, RecordKind.SYMPTOM, RecordKind.PRODUCT, RecordKind.COURSE, RecordKind.VISIT, RecordKind.REGIMEN)
    val sorted = proposals.sortedBy { p -> order.indexOf(p.proposed.body.kind()).let { if (it < 0) order.size else it } }
    return sorted.groupBy { p -> group.getValue(p.proposed.id).min() }.values.sortedByDescending { it.size }
}

/** A correction being typed, or finished, for exactly one version of a suggestion. */
class Edit(val versionId: String, val values: Values)

class ReviewModel(repo: HealthRepository, private val document: String?) : ScreenModel<ReviewModel.Data>(repo) {
    class Data(val groups: List<List<Proposal>>, val names: Map<String, Record>, val options: LinkOptions, /** By suggestion: others that must be accepted first. */ val missing: Map<String, List<String>>, /** By version: the agent that wrote the note. */ val noteAgents: Map<String, String>)

    // Everything the person decides is kept by version id, never by record id. A suggestion that changes underneath
    // loses its tick and its corrections, and has to be looked at again.
    private val _editing = MutableStateFlow<Edit?>(null)
    val editing: StateFlow<Edit?> = _editing
    private val _problems = MutableStateFlow<Map<String, Int>>(emptyMap())
    val problems: StateFlow<Map<String, Int>> = _problems
    private val _checked = MutableStateFlow<Set<String>>(emptySet())
    val checked: StateFlow<Set<String>> = _checked
    private val _corrections = MutableStateFlow<Map<String, Body>>(emptyMap())
    val corrections: StateFlow<Map<String, Body>> = _corrections
    /** Versions that took the place of one the person was looking at. */
    private val _changed = MutableStateFlow<Set<String>>(emptySet())
    val changed: StateFlow<Set<String>> = _changed
    private var shown: Map<String, String> = emptyMap()

    override suspend fun load(): Data {
        val waiting = repo.proposals().filter { document == null || document in it.proposed.envelope.documents || it.proposed.id == document }
        val fields = waiting.mapNotNull { forms[it.proposed.body.kind()] }.flatMap(Form::fields)
        val found = repo.names(waiting.map { it.proposed.body } + waiting.mapNotNull { it.current?.body })
        val options = repo.linkOptions(fields.map { it.input })
        val missing = waiting.associate { it.proposed.id to repo.missingReferences(it.proposed.id) }
        val noteAgents = waiting.mapNotNull { p -> repo.noteAgent(p.proposed)?.let { p.proposed.envelope.versionId to it } }.toMap()
        forgetOldVersions(waiting.associate { it.proposed.envelope.versionId to it.proposed.id })
        return Data(linkedGroups(waiting), found, LinkOptions(options.byKind, options.names + found), missing, noteAgents)
    }

    /** `now` holds the record id of each waiting version. */
    private fun forgetOldVersions(now: Map<String, String>) {
        val before = shown.values.toSet()
        val replaced = now.filter { (version, id) -> version !in shown && id in before }.keys
        _changed.update { (it intersect now.keys) + replaced }
        _checked.update { it intersect now.keys }
        _corrections.update { it.filterKeys(now::containsKey) }
        _editing.update { it?.takeIf { edit -> edit.versionId in now } }
        shown = now
        if (replaced.isNotEmpty()) say(UiText(R.string.suggestion_changed))
    }

    override fun describe(error: Exception) = if (error is AppException.Conflict) UiText(R.string.suggestion_changed) else super.describe(error)

    fun startEdit(proposal: Proposal) {
        val form = forms[proposal.proposed.body.kind()] ?: return
        val version = proposal.proposed.envelope.versionId
        _problems.value = emptyMap()
        _editing.value = Edit(version, form.read(_corrections.value[version] ?: proposal.proposed.body))
    }

    fun cancelEdit() { _editing.value = null }

    fun set(key: String, value: Any?) {
        _editing.update { it?.let { edit -> Edit(edit.versionId, edit.values + (key to value)) } }
        _problems.update { it - key }
    }

    fun check(version: String, on: Boolean) = _checked.update { if (on) it + version else it - version }

    /** The corrected body, or null after marking what is wrong. */
    private fun corrected(proposal: Proposal, edit: Edit): Body? {
        val form = forms.getValue(proposal.proposed.body.kind())
        val problems = form.check(edit.values)
        _problems.value = problems
        if (problems.isEmpty()) return form.write(edit.values, proposal.proposed.body)
        say(UiText(R.string.problem_fix_marked))
        return null
    }

    /** For linked suggestions: keeps the correction and ticks it, to be accepted with the others. */
    fun keepCorrection(proposal: Proposal) {
        val version = proposal.proposed.envelope.versionId
        val edit = _editing.value?.takeIf { it.versionId == version } ?: return
        val body = corrected(proposal, edit) ?: return
        _corrections.update { it + (version to body) }
        check(version, true)
        cancelEdit()
    }

    fun undoCorrection(version: String) {
        _corrections.update { it - version }
        check(version, false)
    }

    private fun reviewed(proposal: Proposal, edited: Body?) = Reviewed(proposal.proposed.id, proposal.proposed.envelope.versionId, edited)

    /** `proposal` is the one that was on the screen when the person tapped. */
    fun accept(proposal: Proposal) {
        val edit = _editing.value?.takeIf { it.versionId == proposal.proposed.envelope.versionId }
        val edited = if (edit == null) null else corrected(proposal, edit) ?: return
        act(done = ::cancelEdit, failed = { reload() }) { repo.accept(reviewed(proposal, edited)) }
    }

    fun acceptChecked(group: List<Proposal>) = act(failed = { reload() }) {
        val chosen = group.filter { it.proposed.envelope.versionId in _checked.value }
        repo.acceptAll(chosen.map { reviewed(it, _corrections.value[it.proposed.envelope.versionId]) })
    }

    fun reject(proposal: Proposal) = act(done = ::cancelEdit, failed = { reload() }) { repo.reject(proposal.proposed.id, proposal.proposed.envelope.versionId) }
}

@Composable
fun ReviewScreen(document: String?) {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { ReviewModel(repo, document) }
    val original = viewModel(key = "pages") { PagesModel(repo, document) }
    val state by model.state.collectAsStateWithLifecycle()
    val unreadable = if (document != null && LastScan.document == document) LastScan.unreadable else emptyList()
    Page(stringResource(R.string.review_title), nav::back, model) { padding ->
        BoxWithConstraints(Modifier.fillMaxSize().padding(top = padding.calculateTopPadding())) {
            val end = padding.calculateBottomPadding() + 24.dp
            val room = PaddingValues(16.dp, 8.dp, 16.dp, end)
            val third = maxHeight * 0.38f
            when {
                document == null -> ProposalList(model, state, unreadable, room, Modifier.fillMaxSize(), null)
                maxWidth >= 720.dp -> Row(Modifier.fillMaxSize()) {
                    OriginalPages(original, Modifier.weight(1f).fillMaxHeight().padding(start = 16.dp), PaddingValues(bottom = end))
                    ProposalList(model, state, unreadable, room, Modifier.weight(1f).fillMaxHeight(), document)
                }
                else -> Column(Modifier.fillMaxSize()) {
                    Surface(tonalElevation = 2.dp) { OriginalPages(original, Modifier.fillMaxWidth().height(third)) }
                    ProposalList(model, state, unreadable, room, Modifier.weight(1f), document)
                }
            }
        }
    }
}

@Composable
private fun OriginalPages(model: PagesModel, modifier: Modifier = Modifier, padding: PaddingValues = PaddingValues()) {
    val context = LocalContext.current
    LaunchedEffect(model) { model.open(context) }
    val pages by model.pages.collectAsStateWithLifecycle()
    val loaded = pages
    when {
        loaded == null -> Box(modifier, Alignment.Center) { CircularProgressIndicator() }
        loaded.isEmpty() -> Box(modifier, Alignment.Center) { Blank(Icons.Rounded.VisibilityOff, stringResource(R.string.original_unavailable)) }
        else -> LazyColumn(modifier, contentPadding = padding, verticalArrangement = Arrangement.spacedBy(8.dp)) {
            itemsIndexed(loaded) { i, page -> ZoomablePage(page, stringResource(R.string.page_of, i + 1, loaded.size)) }
        }
    }
}

@Composable
private fun ProposalList(model: ReviewModel, state: Load<ReviewModel.Data>, unreadable: List<String>, padding: PaddingValues, modifier: Modifier, document: String?) {
    val data = when (state) {
        is Load.Loading -> return Box(modifier, Alignment.Center) { CircularProgressIndicator() }
        is Load.Failed -> return Box(modifier, Alignment.Center) { Blank(Icons.Rounded.ErrorOutline, state.why.resolve()) }
        is Load.Ready -> state.value
    }
    val editing by model.editing.collectAsStateWithLifecycle()
    val corrections by model.corrections.collectAsStateWithLifecycle()
    val problems by model.problems.collectAsStateWithLifecycle()
    val checked by model.checked.collectAsStateWithLifecycle()
    val changed by model.changed.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    // Linked suggestions are named by what the person corrected, not by what was read.
    val names = data.names + data.groups.flatten().mapNotNull { p -> corrections[p.proposed.envelope.versionId]?.let { p.proposed.id to p.proposed.copy(body = it) } }
    LazyColumn(modifier, contentPadding = padding, verticalArrangement = Arrangement.spacedBy(12.dp)) {
        if (unreadable.isNotEmpty()) item(key = "unreadable") {
            Notice(unreadable.joinToString("\n") { "• $it" }, Icons.Rounded.VisibilityOff, title = stringResource(R.string.unreadable_title), serious = true)
        }
        if (data.groups.isEmpty()) item(key = "empty") { Blank(Icons.Rounded.DoneAll, stringResource(R.string.nothing_to_review)) }
        else item(key = "help") { Text(stringResource(R.string.review_help), style = MaterialTheme.typography.bodyMedium) }
        data.groups.forEach { group ->
            val linked = group.size > 1
            val name = group.first().proposed.id
            if (linked) item(key = "group-$name") {
                Column(Modifier.padding(top = 12.dp)) {
                    Text(pluralStringResource(R.plurals.belong_together, group.size, group.size), style = MaterialTheme.typography.titleMedium)
                    Text(stringResource(R.string.belong_together_help), style = MaterialTheme.typography.bodyMedium)
                }
            }
            items(group, key = { it.proposed.envelope.versionId }) { proposal ->
                val version = proposal.proposed.envelope.versionId
                ProposalCard(
                    proposal, data, names, version in changed, editing?.takeIf { it.versionId == version }?.values, corrections[version], problems, busy, model,
                    showOriginal = document == null, checked = if (linked) version in checked else null,
                )
            }
            if (linked) item(key = "accept-$name") {
                val count = group.count { it.proposed.envelope.versionId in checked }
                Button({ model.acceptChecked(group) }, Modifier.fillMaxWidth(), enabled = !busy && count > 0 && editing == null) {
                    Text(if (count == 0) stringResource(R.string.tick_first) else pluralStringResource(R.plurals.accept_checked, count, count))
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ProposalCard(proposal: Proposal, data: ReviewModel.Data, names: Map<String, Record>, changed: Boolean, editing: Values?, correction: Body?, problems: Map<String, Int>, busy: Boolean, model: ReviewModel, showOriginal: Boolean, checked: Boolean?) {
    val nav = LocalNav.current
    val format = rememberFormat()
    val body = correction ?: proposal.proposed.body
    val id = proposal.proposed.id
    val version = proposal.proposed.envelope.versionId
    val form = forms[body.kind()]
    val missing = data.missing[id].orEmpty()
    Surface(Modifier.fillMaxWidth(), RoundedCornerShape(20.dp), MaterialTheme.colorScheme.surfaceContainer) {
        Column(Modifier.padding(16.dp), Arrangement.spacedBy(12.dp)) {
            Column {
                Text(
                    stringResource(if (proposal.current == null) R.string.proposal_new else R.string.proposal_change, stringResource(body.kind().label()).lowercase()),
                    style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary,
                )
                Text(format.title(body, names), style = MaterialTheme.typography.titleLarge)
                Text(
                    if (proposal.authorIsAgent) stringResource(R.string.suggested_by_agent, proposal.authorName) else stringResource(R.string.suggested_by_scan),
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (changed) Notice(stringResource(R.string.suggestion_changed), Icons.Rounded.Warning, serious = true)
            // Comes before the values: our own scan says here what was guessed or left uncertain. Anyone else's note
            // carries their name, so that it cannot pass for the app's own words.
            proposal.proposed.envelope.note?.takeIf { it.isNotBlank() }?.let { note ->
                val agent = data.noteAgents[version]
                when {
                    agent != null -> Notice(note, Icons.Rounded.SmartToy, title = stringResource(R.string.note_from, agent))
                    !proposal.authorIsAgent && proposal.proposed.envelope.source.kind == SourceKind.AI_SCAN -> Notice(note, Icons.Rounded.Info, title = stringResource(R.string.please_check))
                    else -> Notice(note, Icons.Rounded.Info, title = stringResource(R.string.note))
                }
            }
            if (form != null && editing != null) FormFields(form.fields, editing, problems, data.options) { key, value -> model.set(key, value) }
            else if (form != null) {
                if (correction != null) Text(stringResource(R.string.corrected_by_you), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary)
                Comparison(form, proposal.current?.body, body, names)
            }
            if (missing.isNotEmpty()) {
                val first = missing.map { link -> names[link]?.let { format.title(it, names) } ?: stringResource(R.string.unknown_record) }.distinct().joinToString(", ")
                Text(stringResource(R.string.accept_first, first), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            if (checked != null && editing == null) Row(
                Modifier.fillMaxWidth().toggleable(checked, enabled = !busy, role = Role.Checkbox) { model.check(version, it) }.padding(vertical = 12.dp),
                Arrangement.spacedBy(12.dp), Alignment.CenterVertically,
            ) {
                Checkbox(checked, null)
                Text(stringResource(R.string.i_checked_this))
            }
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (checked != null && editing != null) Button({ model.keepCorrection(proposal) }, enabled = !busy) { Text(stringResource(R.string.use_corrections)) }
                else if (checked == null) Button({ model.accept(proposal) }, enabled = !busy && missing.isEmpty()) { Text(stringResource(if (editing == null) R.string.accept else R.string.accept_edited)) }
                if (editing == null) {
                    if (form != null) OutlinedButton({ model.startEdit(proposal) }, enabled = !busy) { Text(stringResource(R.string.correct)) }
                    if (correction != null) TextButton({ model.undoCorrection(version) }, enabled = !busy) { Text(stringResource(R.string.undo_corrections)) }
                    TextButton({ model.reject(proposal) }, enabled = !busy) { Text(stringResource(R.string.reject)) }
                    val document = proposal.proposed.envelope.documents.firstOrNull()
                    if (showOriginal && document != null) TextButton({ nav.to("review?document=$document") }) { Text(stringResource(R.string.see_original)) }
                } else TextButton(model::cancelEdit, enabled = !busy) { Text(stringResource(R.string.cancel)) }
            }
        }
    }
}

/** Fields of one version, or of two with the differences marked. A missing dose is said out loud. */
@Composable
fun Comparison(form: Form, before: Body?, after: Body, names: Map<String, Record>) {
    val new = form.read(after)
    val old = before?.let(form.read)
    val needsDose = (after as? Body.Regimen)?.value?.change.let { it != null && it != RegimenChange.PAUSE && it != RegimenChange.STOP }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        form.fields.forEach { field ->
            val now = words(field, new[field.key], names)
            val was = old?.let { words(field, it[field.key], names) }
            val changed = old != null && now != was
            if (now == null && !changed && !(needsDose && field.key == "dose")) return@forEach
            Column {
                Text(stringResource(field.label), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                if (changed) Text(stringResource(R.string.was, was ?: stringResource(R.string.empty)), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                Text(
                    if (changed) stringResource(R.string.becomes, now ?: stringResource(R.string.empty)) else now ?: stringResource(R.string.dose_unknown),
                    style = MaterialTheme.typography.bodyLarge, color = if (changed) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
                )
            }
        }
    }
}

@Composable
private fun words(field: Field, value: Any?, names: Map<String, Record>): String? {
    val format = rememberFormat()
    val shown = shown(field, value) ?: return null
    return shown.text ?: shown.links.map { id -> names[id]?.let { format.title(it, names) } ?: stringResource(R.string.unknown_record) }.joinToString(", ")
}

/** Every filled field of one version, with those that differ from the other version stressed. */
@Composable
fun Differences(form: Form, body: Body, other: Body, names: Map<String, Record>) {
    val mine = form.read(body)
    val theirs = form.read(other)
    form.fields.forEach { field ->
        val here = words(field, mine[field.key], names)
        val differs = here != words(field, theirs[field.key], names)
        if (here == null && !differs) return@forEach
        Column {
            Text(
                stringResource(field.label).let { if (differs) stringResource(R.string.differs, it) else it },
                style = MaterialTheme.typography.labelMedium, color = if (differs) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Text(here ?: stringResource(R.string.empty), style = MaterialTheme.typography.bodyLarge)
        }
    }
}
