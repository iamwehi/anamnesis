package app.anamnesis.ui.screens

import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.heightIn
import app.anamnesis.ui.kit.OtherButton
import app.anamnesis.ui.kit.MainButton
import app.anamnesis.ui.kit.ColumnPage
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.activity.compose.BackHandler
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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.DoneAll
import androidx.compose.material.icons.rounded.Info
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.VisibilityOff
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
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

/** One thing that was found: usually one record. A medicine comes with its box and instructions, because that is one thing to a person. */
class Thing(val parts: List<Proposal>) {
    /** Gives the thing its name. */
    val main: Proposal = parts.first()
    val versions = parts.map { it.proposed.envelope.versionId }
    val ids = parts.map { it.proposed.id }.toSet()
    /** Instructions in which the dose is not said. The person is asked for it. */
    val withoutDose: Proposal? = parts.firstOrNull { p -> (p.proposed.body as? Body.Regimen)?.value?.let { it.dose == null && it.change != RegimenChange.PAUSE && it.change != RegimenChange.STOP } == true }

    /** Read from a paper without any doubt, and new. Everything else is asked about by itself. */
    val isClear = withoutDose == null && parts.all { it.agentName == null && it.current == null && it.proposed.envelope.note.isNullOrBlank() }
}

/** Puts what belongs together into one thing, in the order in which things must be saved. */
fun thingsFound(proposals: List<Proposal>): List<Thing> {
    val byId = proposals.associateBy { it.proposed.id }
    val used = mutableSetOf<String>()
    fun box(of: Proposal) = (of.proposed.body as Body.Regimen).value.product?.let(byId::get)?.takeIf { used.add(it.proposed.id) }
    val instructions = proposals.filter { it.proposed.body is Body.Regimen }
    val medicines = proposals.filter { it.proposed.body is Body.Course }.map { course ->
        val steps = instructions.filter { (it.proposed.body as Body.Regimen).value.course == course.proposed.id }
        Thing(listOf(course) + steps.mapNotNull(::box) + steps).also { used += it.ids }
    } + instructions.filter { it.proposed.id !in used }.map { step -> Thing(listOfNotNull(step, box(step))).also { used += it.ids } }
    // Records that others point to come first.
    val order = listOf(RecordKind.PROVIDER, RecordKind.CONDITION, RecordKind.SYMPTOM, RecordKind.VISIT, RecordKind.PRODUCT, RecordKind.COURSE, RecordKind.REGIMEN)
    return (medicines + proposals.filter { it.proposed.id !in used }.map { Thing(listOf(it)) })
        .sortedBy { thing -> order.indexOf(thing.main.proposed.body.kind()).let { if (it < 0) order.size else it } }
}

class ReviewModel(repo: HealthRepository, private val document: String?) : ScreenModel<ReviewModel.Data>(repo) {
    class Data(
        /** Can all be saved with one tap. */
        val clear: List<Thing>,
        /** Asked about one at a time, the first one now. */
        val unsure: List<Thing>,
        val names: Map<String, Record>, val options: LinkOptions, /** By version: the agent that wrote the note. */ val noteAgents: Map<String, String>,
        /** By id: suggestions elsewhere that have to be saved first. */ val missing: Map<String, List<String>>,
    )

    /** What is being typed. With [doseOnly] only the dose is asked. */
    class Editing(val values: Map<String, Values>, val doseOnly: Boolean)

    // Everything the person decides is kept by version id, never by record id. A suggestion that changes underneath
    // loses its corrections, and has to be looked at again.
    private val _editing = MutableStateFlow<Editing?>(null)
    val editing: StateFlow<Editing?> = _editing
    /** By version, then by field. */
    private val _problems = MutableStateFlow<Map<String, Map<String, Int>>>(emptyMap())
    val problems: StateFlow<Map<String, Map<String, Int>>> = _problems
    private val _corrections = MutableStateFlow<Map<String, Body>>(emptyMap())
    val corrections: StateFlow<Map<String, Body>> = _corrections
    /** Versions that took the place of one the person was looking at. */
    private val _changed = MutableStateFlow<Set<String>>(emptySet())
    val changed: StateFlow<Set<String>> = _changed
    private val _saved = MutableStateFlow<List<Record>>(emptyList())
    val saved: StateFlow<List<Record>> = _saved
    private var shown: Map<String, String> = emptyMap()

    override suspend fun load(): Data {
        val waiting = repo.proposals().filter { if (document != null) it.paper() == document else it.paper() == null }
        val fields = waiting.mapNotNull { forms[it.proposed.body.kind()] }.flatMap(Form::fields)
        val found = repo.names(waiting.map { it.proposed.body } + waiting.mapNotNull { it.current?.body })
        val options = repo.linkOptions(fields.map { it.input })
        val missing = waiting.associate { it.proposed.id to repo.missingReferences(it.proposed.id) }
        val noteAgents = waiting.mapNotNull { p -> repo.noteAgent(p.proposed)?.let { p.proposed.envelope.versionId to it } }.toMap()
        forgetOldVersions(waiting.associate { it.proposed.envelope.versionId to it.proposed.id })
        val things = thingsFound(waiting)
        // What needs something unclear has to wait for it.
        var clear = things.filter { it.isClear && it.versions.none(_changed.value::contains) }
        while (true) {
            val together = clear.flatMap { it.ids }.toSet()
            val left = clear.filter { thing -> thing.ids.all { id -> missing[id].orEmpty().all(together::contains) } }
            if (left.size == clear.size) break
            clear = left
        }
        val unsure = things.filter { it !in clear }.sortedBy { thing -> thing.ids.any { id -> missing[id].orEmpty().any { it !in thing.ids } } }
        return Data(clear, unsure, found, LinkOptions(options.byKind, options.names + found), noteAgents, missing)
    }

    /** `now` holds the record id of each waiting version. */
    private fun forgetOldVersions(now: Map<String, String>) {
        val before = shown.values.toSet()
        val replaced = now.filter { (version, id) -> version !in shown && id in before }.keys
        _changed.update { (it intersect now.keys) + replaced }
        _corrections.update { it.filterKeys(now::containsKey) }
        _editing.update { it?.takeIf { edit -> now.keys.containsAll(edit.values.keys) } }
        shown = now
        if (replaced.isNotEmpty()) say(UiText(R.string.suggestion_changed))
    }

    override fun describe(error: Exception) = if (error is AppException.Conflict) UiText(R.string.suggestion_changed) else super.describe(error)

    fun startEdit(thing: Thing) = edit(thing.parts, false)
    fun askDose(thing: Thing) = edit(listOfNotNull(thing.withoutDose), true)

    private fun edit(parts: List<Proposal>, doseOnly: Boolean) {
        _problems.value = emptyMap()
        _editing.value = Editing(parts.mapNotNull { p ->
            val version = p.proposed.envelope.versionId
            forms[p.proposed.body.kind()]?.let { version to it.read(_corrections.value[version] ?: p.proposed.body) }
        }.toMap(), doseOnly)
    }

    fun cancelEdit() { _editing.value = null }

    fun set(version: String, key: String, value: Any?) {
        _editing.update { it?.run { Editing(values + (version to values.getValue(version) + (key to value)), doseOnly) } }
        _problems.update { it + (version to it[version].orEmpty() - key) }
    }

    /** What was typed for this thing, by version. Null after marking what is wrong. */
    private fun typed(thing: Thing): Map<String, Body>? {
        val edit = _editing.value ?: return emptyMap()
        val parts = thing.parts.filter { it.proposed.envelope.versionId in edit.values }
        fun form(p: Proposal) = forms.getValue(p.proposed.body.kind())
        fun values(p: Proposal) = edit.values.getValue(p.proposed.envelope.versionId)
        val problems = parts.associate { it.proposed.envelope.versionId to form(it).check(values(it)) }
        _problems.value = problems
        if (problems.values.all { it.isEmpty() }) return parts.associate { it.proposed.envelope.versionId to form(it).write(values(it), it.proposed.body) }
        say(UiText(R.string.problem_fix_marked))
        return null
    }

    /** Keeps the changes to one of the clear things, to be saved with the others. */
    fun keepCorrection(thing: Thing) {
        val bodies = typed(thing) ?: return
        _corrections.update { it + bodies }
        cancelEdit()
    }

    /** `things` are those that were on the screen when the person tapped. */
    fun save(things: List<Thing>) {
        val typed = things.singleOrNull()?.let { typed(it) ?: return }.orEmpty()
        act(done = ::cancelEdit, failed = { reload() }) {
            val all = things.flatMap { it.parts }.map { p -> p.proposed.envelope.versionId.let { Reviewed(p.proposed.id, it, typed[it] ?: _corrections.value[it]) } }
            val records = repo.acceptAll(all)
            _saved.update { it + records }
        }
    }

    fun leaveOut(thing: Thing) = act(done = ::cancelEdit, failed = { reload() }) {
        // Those that mention others go first, so nothing is left pointing at what is gone.
        thing.parts.sortedByDescending { it.proposed.body.links().count(thing.ids::contains) }.forEach { repo.reject(it.proposed.id, it.proposed.envelope.versionId) }
    }
}

/** What was found on a paper, or what agents suggest. First all that is clear, then one question at a time. */
@Composable
fun FoundScreen(document: String?) {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { ReviewModel(repo, document) }
    val original = viewModel(key = "pages") { PagesModel(repo, document) }
    val state by model.state.collectAsStateWithLifecycle()
    val saved by model.saved.collectAsStateWithLifecycle()
    val data = (state as? Load.Ready)?.value
    val left = data == null || data.clear.isNotEmpty() || data.unsure.isNotEmpty()
    if (!left && (saved.isNotEmpty() || document != null)) return SavedPage(saved, model, nav::back)
    val title = when {
        data == null -> R.string.scan_document
        data.clear.isNotEmpty() -> R.string.found_title
        data.unsure.isNotEmpty() -> R.string.unsure_title
        else -> R.string.to_check
    }
    Page(stringResource(title), nav::back, model) { padding ->
        // Above the keyboard, so that the field being typed in stays in sight.
        BoxWithConstraints(Modifier.fillMaxSize().padding(top = padding.calculateTopPadding()).imePadding()) {
            val end = padding.calculateBottomPadding() + 24.dp
            val room = PaddingValues(16.dp, 8.dp, 16.dp, end)
            val third = maxHeight * 0.33f
            when {
                document == null -> Things(model, state, emptyList(), room, Modifier.fillMaxSize())
                maxWidth >= 720.dp -> Row(Modifier.fillMaxSize()) {
                    OriginalPages(original, Modifier.weight(1f).fillMaxHeight().padding(start = 16.dp), PaddingValues(bottom = end))
                    Things(model, state, unreadable(document), room, Modifier.weight(1f).fillMaxHeight())
                }
                else -> Column(Modifier.fillMaxSize()) {
                    Surface(tonalElevation = 2.dp) { OriginalPages(original, Modifier.fillMaxWidth().height(third)) }
                    Things(model, state, unreadable(document), room, Modifier.weight(1f))
                }
            }
        }
    }
}

private fun unreadable(document: String) = if (LastScan.document == document) LastScan.unreadable else emptyList()

@Composable
private fun SavedPage(saved: List<Record>, model: ReviewModel, onDone: () -> Unit) =
    ColumnPage(stringResource(if (saved.isEmpty()) R.string.nothing_found_title else R.string.saved_title), null, model) {
        BackHandler(onBack = onDone)
        val format = rememberFormat()
        if (saved.isEmpty()) Text(stringResource(R.string.nothing_found_text), style = MaterialTheme.typography.bodyLarge)
        else {
            val names = saved.associateBy { it.id }
            // The box and the instructions belong to the medicine and are not named again.
            val shown = saved.filter { it.body !is Body.Product && (it.body as? Body.Regimen)?.value?.course !in names }
            Notice(shown.joinToString("\n") { format.title(it, names) }, Icons.Rounded.CheckCircle, title = stringResource(R.string.saved_text))
        }
        Offers(saved)
        MainButton(stringResource(R.string.done), onClick = onDone)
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
private fun Things(model: ReviewModel, state: Load<ReviewModel.Data>, unreadable: List<String>, padding: PaddingValues, modifier: Modifier) {
    val data = when (state) {
        is Load.Loading -> return Box(modifier, Alignment.Center) { CircularProgressIndicator() }
        is Load.Failed -> return Box(modifier, Alignment.Center) { Blank(Icons.Rounded.ErrorOutline, state.why.resolve()) }
        is Load.Ready -> state.value
    }
    val editing by model.editing.collectAsStateWithLifecycle()
    val corrections by model.corrections.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    // Things are named by what the person corrected, not by what was read.
    val names = data.names + (data.clear + data.unsure).flatMap { it.parts }.mapNotNull { p -> corrections[p.proposed.envelope.versionId]?.let { p.proposed.id to p.proposed.copy(body = it) } }
    val now = data.unsure.firstOrNull()
    LaunchedEffect(now?.versions, data.clear.isEmpty()) { if (data.clear.isEmpty() && now?.withoutDose != null && model.editing.value == null) model.askDose(now) }
    val list = rememberLazyListState()
    LaunchedEffect(now?.main?.proposed?.id, data.clear.isEmpty()) { list.scrollToItem(0) }
    // What is wrong is marked above the button that was tapped, often out of sight.
    val wrong by model.problems.collectAsStateWithLifecycle()
    LaunchedEffect(wrong) { if (wrong.values.any { it.isNotEmpty() }) list.animateScrollToItem(0) }
    LazyColumn(modifier, list, padding, verticalArrangement = Arrangement.spacedBy(12.dp)) {
        if (data.clear.isNotEmpty()) {
            item(key = "help") { Text(stringResource(R.string.found_help), style = MaterialTheme.typography.bodyLarge) }
            items(data.clear, key = { it.versions.first() }) { thing -> ThingCard(thing, data, names, model, asking = false) }
            if (data.unsure.isNotEmpty()) item(key = "next") { Notice(pluralStringResource(R.plurals.unsure_next, data.unsure.size, data.unsure.size), Icons.Rounded.Info) }
            if (unreadable.isNotEmpty()) item(key = "unreadable") { Unreadable(unreadable) }
            item(key = "save") { MainButton(stringResource(if (data.clear.size == 1) R.string.save else R.string.save_all), busy, enabled = editing == null) { model.save(data.clear) } }
        } else if (now != null) {
            item(key = now.versions.first()) { ThingCard(now, data, names, model, asking = true) }
            if (unreadable.isNotEmpty()) item(key = "unreadable") { Unreadable(unreadable) }
        } else item(key = "empty") { Blank(Icons.Rounded.DoneAll, stringResource(R.string.nothing_to_review)) }
    }
}

@Composable
private fun Unreadable(lines: List<String>) = Notice(lines.joinToString("\n") { "• $it" }, Icons.Rounded.VisibilityOff, title = stringResource(R.string.unreadable_title))

/** `asking`: the only one on the page, with its own buttons. */
@Composable
private fun ThingCard(thing: Thing, data: ReviewModel.Data, names: Map<String, Record>, model: ReviewModel, asking: Boolean) {
    val nav = LocalNav.current
    val format = rememberFormat()
    val editing by model.editing.collectAsStateWithLifecycle()
    val corrections by model.corrections.collectAsStateWithLifecycle()
    val problems by model.problems.collectAsStateWithLifecycle()
    val changed by model.changed.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    val mine = editing?.takeIf { edit -> thing.versions.any(edit.values::containsKey) }
    fun body(p: Proposal) = corrections[p.proposed.envelope.versionId] ?: p.proposed.body
    val kind = thing.main.proposed.body.kind()
    val elsewhere = thing.ids.flatMap { data.missing[it].orEmpty() }.filter { it !in thing.ids }.distinct()
    Surface(Modifier.fillMaxWidth(), RoundedCornerShape(20.dp), MaterialTheme.colorScheme.surfaceContainer) {
        Column(Modifier.padding(16.dp), Arrangement.spacedBy(12.dp)) {
            Column {
                val label = stringResource(kind.label())
                Text(if (thing.main.current == null) label else stringResource(R.string.proposal_change, label.lowercase()), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary)
                Text(format.title(body(thing.main), names), style = MaterialTheme.typography.titleLarge)
                thing.main.agentName?.let { Text(stringResource(R.string.suggested_by_agent, it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
            }
            if (thing.versions.any(changed::contains)) Notice(stringResource(R.string.suggestion_changed), Icons.Rounded.Warning, serious = true)
            // The one open question comes before what is already known.
            if (mine != null && mine.doseOnly) thing.withoutDose?.let { part ->
                val version = part.proposed.envelope.versionId
                Text(stringResource(R.string.ask_dose), style = MaterialTheme.typography.titleMedium)
                FormFields(forms.getValue(RecordKind.REGIMEN).fields.filter { it.key == "dose" }, mine.values.getValue(version), problems[version].orEmpty(), data.options) { key, value -> model.set(version, key, value) }
            }
            thing.parts.forEach { part ->
                val version = part.proposed.envelope.versionId
                // Our own scan says here what was guessed. Anyone else's note carries their name, so that it cannot pass
                // for the app's own words.
                part.proposed.envelope.note?.takeIf { it.isNotBlank() }?.let { note ->
                    val agent = data.noteAgents[version]
                    when {
                        agent != null -> Notice(note, Icons.Rounded.SmartToy, title = stringResource(R.string.note_from, agent))
                        part.agentName == null && part.proposed.envelope.source.kind == SourceKind.AI_SCAN -> Notice(note, Icons.Rounded.Info, title = stringResource(R.string.please_check))
                        else -> Notice(note, Icons.Rounded.Info, title = stringResource(R.string.note))
                    }
                }
                val form = forms[part.proposed.body.kind()] ?: return@forEach
                val values = mine?.values?.get(version)
                if (values == null || mine.doseOnly) Comparison(form, part.current?.body, body(part), names, within = thing.ids)
                if (values != null && !mine.doseOnly) {
                    val fields = form.fields.filter { f -> (values[f.key] as? List<*>)?.any(thing.ids::contains) != true }
                    FormFields(fields, values, problems[version].orEmpty(), data.options) { key, value -> model.set(version, key, value) }
                }
            }
            if (elsewhere.isNotEmpty()) {
                val first = elsewhere.map { link -> names[link]?.let { format.title(it, names) } ?: stringResource(R.string.unknown_record) }.distinct().joinToString(", ")
                Text(stringResource(R.string.accept_first, first), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            val typing = mine != null && !mine.doseOnly
            if (asking) {
                MainButton(stringResource(R.string.save), busy, enabled = elsewhere.isEmpty()) { model.save(listOf(thing)) }
                if (typing) OtherButton(stringResource(R.string.cancel), !busy, model::cancelEdit)
                else OtherButton(stringResource(R.string.change), !busy) { model.startEdit(thing) }
                val paper = thing.main.proposed.envelope.documents.firstOrNull()
                if (thing.main.agentName != null && paper != null) OtherButton(stringResource(R.string.see_original), !busy) { nav.to("document/$paper") }
                TextButton({ model.leaveOut(thing) }, Modifier.fillMaxWidth().heightIn(min = 48.dp), enabled = !busy) { Text(stringResource(R.string.leave_out)) }
            } else if (typing) {
                MainButton(stringResource(R.string.use_corrections), busy) { model.keepCorrection(thing) }
                TextButton(model::cancelEdit, Modifier.fillMaxWidth().heightIn(min = 48.dp)) { Text(stringResource(R.string.cancel)) }
            } else Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                TextButton({ model.startEdit(thing) }, Modifier.heightIn(min = 48.dp), enabled = !busy && editing == null) { Text(stringResource(R.string.change)) }
                TextButton({ model.leaveOut(thing) }, Modifier.heightIn(min = 48.dp), enabled = !busy && editing == null) { Text(stringResource(R.string.leave_out)) }
            }
        }
    }
}

/** Fields of one version, or of two with the differences marked. A missing dose is said out loud. Links to `within` are left out. */
@Composable
fun Comparison(form: Form, before: Body?, after: Body, names: Map<String, Record>, within: Set<String> = emptySet()) {
    val new = form.read(after)
    val old = before?.let(form.read)
    val needsDose = (after as? Body.Regimen)?.value?.change.let { it != null && it != RegimenChange.PAUSE && it != RegimenChange.STOP }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        form.fields.forEach { field ->
            if ((new[field.key] as? List<*>)?.let { it.isNotEmpty() && within.containsAll(it) } == true) return@forEach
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
