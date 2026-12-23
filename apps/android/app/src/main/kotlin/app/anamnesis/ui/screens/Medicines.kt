package app.anamnesis.ui.screens

import app.anamnesis.data.noteAgent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Medication
import androidx.compose.material3.Button
import app.anamnesis.ui.kit.MainAction
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.R
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.fuzzy
import app.anamnesis.data.id
import app.anamnesis.data.names
import app.anamnesis.data.newestFirst
import app.anamnesis.data.ownDraft
import app.anamnesis.data.term
import app.anamnesis.forms.Field
import app.anamnesis.forms.Input
import app.anamnesis.forms.Values
import app.anamnesis.forms.amount
import app.anamnesis.forms.choice
import app.anamnesis.forms.forms
import app.anamnesis.forms.ids
import app.anamnesis.forms.problems
import app.anamnesis.forms.text
import app.anamnesis.text.label
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.Load
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.ScreenModel
import app.anamnesis.ui.kit.Blank
import app.anamnesis.ui.kit.Chips
import app.anamnesis.ui.kit.ColumnPage
import app.anamnesis.ui.kit.FieldLabel
import app.anamnesis.ui.kit.FormFields
import app.anamnesis.ui.kit.Grouped
import app.anamnesis.ui.kit.Item
import app.anamnesis.ui.kit.Labelled
import app.anamnesis.ui.kit.LinkOptions
import app.anamnesis.ui.kit.ListPage
import app.anamnesis.ui.kit.MainButton
import app.anamnesis.ui.kit.SectionTitle
import app.anamnesis.ui.kit.SwitchRow
import app.anamnesis.ui.kit.decider
import java.time.LocalDate
import uniffi.anamnesis_core.*
import uniffi.anamnesis_core.Collection

/** The instructions in force; for a planned course, the ones it will start with. */
val CourseView.regimen: Regimen? get() =
    ((current ?: history.lastOrNull().takeIf { status == CourseStatus.PLANNED || status == CourseStatus.UNKNOWN })?.body as? Body.Regimen)?.value

/** When it was stopped. Null when it simply ran to its planned end. */
val CourseView.stoppedOn: FuzzyDate? get() = (history.lastOrNull()?.body as? Body.Regimen)?.value?.takeIf { it.change == RegimenChange.STOP }?.effectiveFrom

class MedicinesModel(repo: HealthRepository) : ScreenModel<MedicinesModel.Data>(repo) {
    class Data(val courses: List<CourseView>, val oneOff: List<Record>, val names: Map<String, Record>)

    override suspend fun load(): Data {
        val oneOff = repo.list(RecordKind.INTAKE).filter { (it.body as Body.Intake).value.course == null }.sortedWith(newestFirst).take(10)
        return Data(repo.courses(LocalDate.now().toString()), oneOff, repo.names(oneOff.map { it.body }))
    }
}

@Composable
fun MedicinesScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { MedicinesModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    ListPage(
        stringResource(R.string.tab_medicines), null, state, model, actions = { CommonActions() },
        floating = { MainAction(stringResource(R.string.add_medicine), Icons.Rounded.Add) { nav.to("add-medicine") } },
    ) { data ->
        if (data.courses.isEmpty() && data.oneOff.isEmpty()) item { Blank(Icons.Rounded.Medication, stringResource(R.string.no_medicines)) }
        listOf(CourseStatus.ACTIVE, CourseStatus.PLANNED, CourseStatus.PAUSED, CourseStatus.UNKNOWN, CourseStatus.STOPPED).forEach { status ->
            val courses = data.courses.filter { it.status == status }
            if (courses.isEmpty()) return@forEach
            item(key = status) { SectionTitle(stringResource(status.label())) }
            courses.forEachIndexed { i, view ->
                item(key = view.course.id) {
                    val format = rememberFormat()
                    val regimen = view.regimen
                    val support = when (status) {
                        CourseStatus.STOPPED -> view.stoppedOn?.let { stringResource(R.string.stopped_on, format.date(it)) } ?: stringResource(R.string.finished_as_planned)
                        CourseStatus.PAUSED -> regimen?.effectiveFrom?.let { stringResource(R.string.since, format.date(it)) }
                        else -> listOfNotNull(
                            if (status == CourseStatus.ACTIVE) null else regimen?.effectiveFrom?.let { stringResource(R.string.starts_on, format.date(it)) },
                            regimen?.dose?.let(format::quantity) ?: stringResource(R.string.dose_unknown), regimen?.schedule?.let(format::schedule),
                        ).joinToString(" · ")
                    }
                    Item(format.title(view.course), i, courses.size, support) { nav.open(view.course) }
                }
            }
        }
        item { SectionTitle(stringResource(R.string.one_time_doses)) }
        data.oneOff.forEachIndexed { i, record ->
            item(key = record.id) {
                val format = rememberFormat()
                Item(format.title(record, data.names), i, data.oneOff.size + 1, format.subtitle(record.body)) { nav.open(record) }
            }
        }
        item { Item(stringResource(R.string.log_one_time), data.oneOff.size, data.oneOff.size + 1, stringResource(R.string.log_one_time_help), icon = Icons.Rounded.Add) { nav.new(RecordKind.INTAKE) } }
    }
}

class CourseModel(repo: HealthRepository, private val id: String) : ScreenModel<CourseModel.Data?>(repo) {
    class Data(val view: CourseView, val names: Map<String, Record>, val intakes: List<Record>, val documents: List<Record>, val versions: List<Record>, val noteAgent: String?)

    override suspend fun load(): Data? {
        val view = repo.course(id, LocalDate.now().toString()) ?: return null
        val intakes = repo.list(RecordKind.INTAKE).filter { (it.body as Body.Intake).value.course == id }.sortedWith(newestFirst)
        return Data(
            view, repo.names(listOf(view.course.body) + view.history.map { it.body } + intakes.map { it.body }), intakes,
            view.course.envelope.documents.mapNotNull { repo.get(it) }, repo.history(id).sortedByDescending { it.envelope.version }, repo.noteAgent(view.course),
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun CourseScreen(id: String) {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val format = rememberFormat()
    val model = viewModel { CourseModel(repo, id) }
    val state by model.state.collectAsStateWithLifecycle()
    val data = (state as? Load.Ready)?.value
    ListPage(
        data?.let { format.title(it.view.course) } ?: stringResource(R.string.kind_course), nav::back, state, model,
        actions = { if (data != null) RecordMenu(data.view.course, remember(model) { RecordActions(repo, model) }) },
    ) { loaded ->
        if (loaded == null) {
            item { Blank(Icons.Rounded.Medication, stringResource(R.string.record_gone)) }
            return@ListPage
        }
        val view = loaded.view
        val course = (view.course.body as Body.Course).value
        val regimen = view.regimen
        item {
            Grouped(0, 1) {
                Column(Modifier.padding(20.dp), Arrangement.spacedBy(12.dp)) {
                    Text(stringResource(view.status.label()), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary)
                    val running = view.status != CourseStatus.STOPPED && view.status != CourseStatus.PAUSED
                    if (running) {
                        Text(regimen?.dose?.let(format::quantity) ?: stringResource(R.string.dose_unknown), style = MaterialTheme.typography.headlineMedium)
                        regimen?.schedule?.let { Text(format.schedule(it), style = MaterialTheme.typography.bodyLarge) }
                    }
                    when (view.status) {
                        CourseStatus.PLANNED, CourseStatus.UNKNOWN -> regimen?.effectiveFrom?.let { stringResource(R.string.starts_on, format.date(it)) }
                        CourseStatus.PAUSED -> regimen?.effectiveFrom?.let { stringResource(R.string.since, format.date(it)) }
                        CourseStatus.STOPPED -> view.stoppedOn?.let { stringResource(R.string.stopped_on, format.date(it)) } ?: stringResource(R.string.finished_as_planned)
                        CourseStatus.ACTIVE -> null
                    }?.let { Text(it, style = MaterialTheme.typography.bodyLarge) }
                    regimen?.instructions?.let { Labelled(stringResource(R.string.field_instructions), it.text) }
                    if (course.reasons.isNotEmpty()) Labelled(stringResource(R.string.field_treats), course.reasons.joinToString(", ") { r -> loaded.names[r]?.let { format.title(it) } ?: "" })
                    course.goal?.let { Labelled(stringResource(R.string.field_goal), it) }
                    view.product?.let { Labelled(stringResource(R.string.kind_product), listOf(format.title(it), format.subtitle(it.body)).joinToString(" · ")) }
                    if (view.status != CourseStatus.STOPPED) FlowRow(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp)) {
                        if (view.product != null) Button({ nav.new(RecordKind.INTAKE, id) }) { Text(stringResource(R.string.log_dose)) }
                        FilledTonalButton({ nav.to("change-medicine/$id") }) { Text(stringResource(R.string.change)) }
                        OutlinedButton({ nav.to("change-medicine/$id?change=" + (if (view.status == CourseStatus.PAUSED) RegimenChange.RESUME else RegimenChange.PAUSE)) }) {
                            Text(stringResource(if (view.status == CourseStatus.PAUSED) R.string.change_resume_action else R.string.change_pause_action))
                        }
                        OutlinedButton({ nav.to("change-medicine/$id?change=" + RegimenChange.STOP) }) { Text(stringResource(R.string.change_stop_action)) }
                    } else Text(stringResource(R.string.stopped_help), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
        item { SectionTitle(stringResource(R.string.what_changed)) }
        val changes = view.history.reversed()
        changes.forEachIndexed { i, record -> item(key = record.id) { ChangeRow(record, i, changes.size, loaded.names) } }
        if (loaded.intakes.isNotEmpty()) {
            item { SectionTitle(stringResource(R.string.recent_doses)) }
            val recent = loaded.intakes.take(14)
            recent.forEachIndexed { i, record ->
                item(key = record.id) {
                    val intake = (record.body as Body.Intake).value
                    Item(stringResource(intake.status.label()), i, recent.size, listOfNotNull(format.date(intake.happenedAt), intake.amount?.let(format::quantity)).joinToString(" · ")) { nav.open(record) }
                }
            }
        }
        provenance(view.course, loaded.documents, loaded.versions, loaded.noteAgent)
    }
}

/** One change, with why it happened, what led to it and who decided. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ChangeRow(record: Record, index: Int, count: Int, names: Map<String, Record>) {
    val nav = LocalNav.current
    val format = rememberFormat()
    val regimen = (record.body as Body.Regimen).value
    Grouped(index, count, onClick = { nav.open(record) }) {
        Column(Modifier.padding(16.dp), Arrangement.spacedBy(6.dp)) {
            Text(format.date(regimen.effectiveFrom), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(
                listOfNotNull(stringResource(regimen.change.label()), regimen.dose?.let(format::quantity)).joinToString(": "),
                style = MaterialTheme.typography.titleMedium,
            )
            regimen.schedule?.let { Text(format.schedule(it), style = MaterialTheme.typography.bodyMedium) }
            val why = listOfNotNull(regimen.reason, regimen.becauseOf.mapNotNull { names[it] }.joinToString(", ") { format.title(it, names) }.ifEmpty { null })
            Text(
                if (why.isEmpty()) stringResource(R.string.why_not_recorded) else stringResource(R.string.why, why.joinToString(". ")),
                style = MaterialTheme.typography.bodyMedium,
                color = if (why.isEmpty()) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.onSurface,
            )
            val provider = (regimen.decidedBy as? Decider.Provider)?.id?.let(names::get)?.let { format.title(it) }
            Text(stringResource(R.string.decided_by, decider(regimen.decidedBy, provider)), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            val linked = (regimen.becauseOf + listOfNotNull(regimen.decidedIn)).mapNotNull(names::get)
            if (linked.isNotEmpty()) FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                linked.forEach { link -> TextButton({ nav.open(link) }) { Text(format.title(link, names)) } }
            }
        }
    }
}

// Adding and changing.

private val course = forms.getValue(RecordKind.COURSE).fields.associateBy { it.key }
private val product = forms.getValue(RecordKind.PRODUCT).fields.associateBy { it.key }
private val regimen = forms.getValue(RecordKind.REGIMEN).fields.associateBy { it.key }

class AddMedicineModel(repo: HealthRepository) : FormModel<LinkOptions>(repo) {
    init {
        start(
            mapOf(
                "form" to ProductForm.TABLET, "category" to ProductCategory.UNKNOWN, "decidedBy" to Decider.Unknown, "effectiveFrom" to fuzzy(LocalDate.now()),
                "schedule" to Schedule(ScheduleKind.Daily(emptyList(), emptyList()), null),
            ),
        )
    }

    override suspend fun load() = repo.linkOptions(FIELDS.map { it.input })

    fun save(sensitive: Boolean, done: (Record) -> Unit) {
        val v = values.value
        if (!ready(problems(FIELDS, v))) return
        var saved: Record? = null
        act(done = { saved?.let(done) }) {
            val where = if (sensitive) Collection.SENSITIVE else Collection.GENERAL
            saved = repo.createAll(drafts(v).map { ownDraft(it, where) }).first { it.body is Body.Course }
        }
    }

    companion object {
        val FIELDS = listOf(
            Field("name", R.string.field_medicine_name, Input.Line(), required = true, help = R.string.help_medicine_name),
            Field("strength", R.string.field_strength, Input.Amount(), help = R.string.help_strength),
            product.getValue("brand"), product.getValue("form"), product.getValue("category"),
            regimen.getValue("dose"), regimen.getValue("route"), regimen.getValue("schedule"), regimen.getValue("instructions"),
            Field("effectiveFrom", R.string.field_started, Input.Date(), required = true),
            course.getValue("reasons"), course.getValue("goal"),
            regimen.getValue("decidedBy"), regimen.getValue("decidedIn"),
        )

        /** The box, why it is taken, and the first instructions, linked by position. */
        fun drafts(v: Values): List<Body> {
            val name = checkNotNull(term(v.text("name")))
            val decidedBy = v.choice<Decider>("decidedBy")
            return listOf(
                Body.Product(Product(term(v.text("brand")), listOf(Ingredient(name, v.amount("strength"))), v.choice("form"), null, v.choice("category"))),
                Body.Course(Course(listOf(name), v.ids("reasons"), (decidedBy as? Decider.Provider)?.id, v.text("goal"))),
                Body.Regimen(
                    Regimen(
                        "@1", RegimenChange.START, v["effectiveFrom"] as FuzzyDate, "@0", v.amount("dose"), term(v.text("route")), v["schedule"] as Schedule?, term(v.text("instructions")),
                        null, emptyList(), decidedBy, v.ids("decidedIn").firstOrNull(),
                    ),
                ),
            )
        }
    }
}

@Composable
fun AddMedicineScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { AddMedicineModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    val values by model.values.collectAsStateWithLifecycle()
    val problems by model.problems.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    var sensitive by rememberSaveable { mutableStateOf(false) }
    val options = (state as? Load.Ready)?.value ?: LinkOptions(emptyMap(), emptyMap())
    val save = { model.save(sensitive) { nav.replace("course/${it.id}") } }
    ColumnPage(stringResource(R.string.add_medicine), nav::back, model, actions = { TextButton(save, enabled = !busy) { Text(stringResource(R.string.save)) } }) {
        FormFields(AddMedicineModel.FIELDS, values, problems, options, model::set)
        SwitchRow(stringResource(R.string.keep_sensitive), sensitive, { sensitive = it }, support = stringResource(R.string.keep_sensitive_help))
        MainButton(stringResource(R.string.save), busy, onClick = save)
    }
}

class ChangeMedicineModel(repo: HealthRepository, private val id: String, first: RegimenChange?) : FormModel<ChangeMedicineModel.Data?>(repo) {
    class Data(val view: CourseView, val options: LinkOptions, val choices: List<RegimenChange>)

    private var begun = false
    private val wanted = first

    override suspend fun load(): Data? {
        val view = repo.course(id, LocalDate.now().toString()) ?: return null
        val choices = when (view.status) {
            CourseStatus.PAUSED -> listOf(RegimenChange.RESUME, RegimenChange.STOP)
            else -> listOf(RegimenChange.INCREASE, RegimenChange.DECREASE, RegimenChange.RESCHEDULE, RegimenChange.SWITCH_PRODUCT, RegimenChange.PAUSE, RegimenChange.STOP)
        }
        if (!begun) {
            // A pause has no dose, so carry on from the last instructions that had one.
            val last = view.history.map { (it.body as Body.Regimen).value }.lastOrNull { it.change != RegimenChange.PAUSE && it.change != RegimenChange.STOP }
            start(
                mapOf(
                    "change" to (wanted?.takeIf(choices::contains) ?: choices.first()), "effectiveFrom" to fuzzy(LocalDate.now()), "product" to listOfNotNull(last?.product ?: view.product?.id),
                    "dose" to last?.dose, "route" to last?.route?.text, "schedule" to last?.schedule, "decidedBy" to Decider.Unknown,
                ),
            )
            begun = true
        }
        return Data(view, repo.linkOptions(regimen.values.map { it.input }), choices)
    }

    fun save(done: () -> Unit) {
        val data = (state.value as? Load.Ready)?.value ?: return
        val v = values.value
        val shown = fieldsFor(v.choice("change"))
        val kept = v.filterKeys { key -> key == "change" || shown.any { it.key == key } } + ("course" to listOf(id))
        if (!ready(problems(shown, kept))) return
        act(done) { repo.create(ownDraft(forms.getValue(RecordKind.REGIMEN).write(kept, null), data.view.course.envelope.collection)) }
    }

    companion object {
        fun fieldsFor(change: RegimenChange): List<Field> {
            val instructions = listOf("dose", "route", "schedule", "instructions")
            val what = when (change) {
                RegimenChange.PAUSE, RegimenChange.STOP -> emptyList()
                RegimenChange.SWITCH_PRODUCT -> listOf("product") + instructions
                else -> instructions
            }
            return (listOf("effectiveFrom") + what + listOf("reason", "becauseOf", "decidedBy", "decidedIn")).map(regimen::getValue)
        }
    }
}

@Composable
fun ChangeMedicineScreen(id: String, first: RegimenChange?) {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val format = rememberFormat()
    val model = viewModel { ChangeMedicineModel(repo, id, first) }
    val state by model.state.collectAsStateWithLifecycle()
    val data = (state as? Load.Ready)?.value ?: return ListPage(stringResource(R.string.change_medicine), nav::back, state) { }
    val values by model.values.collectAsStateWithLifecycle()
    val problems by model.problems.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    val change = values["change"] as RegimenChange
    ColumnPage(format.title(data.view.course), nav::back, model, actions = { TextButton({ model.save(nav::back) }, enabled = !busy) { Text(stringResource(R.string.save)) } }) {
        Text(stringResource(R.string.change_help), style = MaterialTheme.typography.bodyMedium)
        FieldLabel(stringResource(R.string.field_change))
        Chips(data.choices, { it == change }, { stringResource(it.label()) }) { model.set("change", it) }
        if (change == RegimenChange.SWITCH_PRODUCT) Text(stringResource(R.string.switch_help), style = MaterialTheme.typography.bodyMedium)
        if (change == RegimenChange.STOP) Text(stringResource(R.string.stop_help), style = MaterialTheme.typography.bodyMedium)
        FormFields(ChangeMedicineModel.fieldsFor(change), values, problems, data.options, model::set)
        MainButton(stringResource(R.string.save), busy) { model.save(nav::back) }
    }
}
