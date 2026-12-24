package app.anamnesis.ui.screens

import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.R
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.earliestDay
import app.anamnesis.data.fuzzy
import app.anamnesis.data.id
import app.anamnesis.data.kind
import app.anamnesis.data.names
import app.anamnesis.data.newestFirst
import app.anamnesis.data.ownDraft
import app.anamnesis.data.save
import app.anamnesis.forms.Field
import app.anamnesis.forms.Form
import app.anamnesis.forms.Input
import app.anamnesis.forms.Values
import app.anamnesis.forms.forms
import app.anamnesis.text.UiText
import app.anamnesis.text.label
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.ScreenModel
import app.anamnesis.ui.kit.ColumnPage
import app.anamnesis.ui.kit.FormFields
import app.anamnesis.ui.kit.NewFields
import app.anamnesis.ui.kit.LinkOptions
import app.anamnesis.ui.kit.MainButton
import app.anamnesis.ui.kit.SwitchRow
import app.anamnesis.ui.kit.TextInput
import app.anamnesis.ui.Load
import app.anamnesis.ui.kit.ListPage
import java.time.Instant
import java.time.LocalDate
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import uniffi.anamnesis_core.*
import uniffi.anamnesis_core.Collection

/** Loads every record the given inputs can link to. */
suspend fun HealthRepository.linkOptions(inputs: List<Input>): LinkOptions {
    val kinds = inputs.flatMap { input ->
        when (input) {
            is Input.Links -> input.kinds
            Input.DecidedBy -> listOf(RecordKind.PROVIDER)
            else -> emptyList()
        }
    }.distinct()
    val byKind = kinds.associateWith { list(it).sortedWith(newestFirst) }
    val all = byKind.values.flatten()
    return LinkOptions(byKind, names(all.map { it.body }) + all.associateBy { it.id })
}

/** Holds what is being typed. Kept over rotation; never written to disk until saved. */
abstract class FormModel<T>(repo: HealthRepository) : ScreenModel<T>(repo) {
    private val _values = MutableStateFlow<Values>(emptyMap())
    val values: StateFlow<Values> = _values
    private val _problems = MutableStateFlow<Map<String, Int>>(emptyMap())
    val problems: StateFlow<Map<String, Int>> = _problems

    /** What a new record has to be asked for. What is filled in already, such as today, is not among it. */
    var lead: Set<String> = emptySet()
        private set

    protected fun start(values: Values, fields: List<Field> = emptyList()) {
        _values.value = values
        lead = fields.filter { it.required && values[it.key].let { v -> v == null || v == "" || (v as? List<*>)?.isEmpty() == true } }.map { it.key }.toSet()
            .ifEmpty { fields.map { it.key }.filter { it == "plannedFor" || it == "status" }.toSet() }
    }

    fun set(key: String, value: Any?) {
        _values.update { it + (key to value) }
        _problems.update { it - key }
    }

    protected fun ready(problems: Map<String, Int>): Boolean {
        _problems.value = problems
        if (problems.isNotEmpty()) say(UiText(R.string.problem_fix_marked))
        return problems.isEmpty()
    }
}

class RecordFormModel(repo: HealthRepository, private val newKind: RecordKind?, private val editId: String?, private val about: String?, private val now: () -> Instant = Instant::now) :
    FormModel<RecordFormModel.Data>(repo) {
    class Data(val form: Form, val options: LinkOptions, val existing: Record?)

    private var started = false
    /** For a new record: parts the form does not show, such as the course of a dose. */
    private var base: Body? = null
    private var existing: Record? = null

    override suspend fun load(): Data {
        if (!started) {
            existing = editId?.let { checkNotNull(repo.get(it)) { "not found" } }
            val kind = existing?.body?.kind() ?: checkNotNull(newKind)
            val form = forms.getValue(kind)
            val old = existing
            if (old != null) start(form.read(old.body) + ("note" to old.envelope.note))
            else {
                base = preset(kind)
                start(form.blank + base?.let(form.read).orEmpty() + if (base == null) today(kind) else emptyMap(), form.fields)
            }
            started = true
        }
        val form = forms.getValue(existing?.body?.kind() ?: checkNotNull(newKind))
        return Data(form, repo.linkOptions(form.fields.map { it.input }), existing)
    }

    private fun today(kind: RecordKind): Values = when (kind) {
        RecordKind.MEASUREMENT, RecordKind.SYMPTOM_ENTRY, RecordKind.INTAKE -> mapOf("happenedAt" to fuzzy(now()))
        else -> emptyMap()
    }

    private suspend fun preset(kind: RecordKind): Body? {
        val source = about?.let { repo.get(it) } ?: return null
        val body = source.body
        return when {
            kind == RecordKind.SYMPTOM_ENTRY && body is Body.Symptom ->
                Body.SymptomEntry(SymptomEntry(source.id, fuzzy(now()), null, null, emptyList(), emptyList()))
            kind == RecordKind.VISIT && body is Body.Appointment -> {
                val planned = body.value.plannedFor
                val day = planned?.takeIf { p -> p.earliestDay()?.isAfter(LocalDate.now()) == false } ?: fuzzy(LocalDate.now())
                Body.Visit(Visit(day, body.value.provider, VisitMode.IN_PERSON, null, body.value.reasons, null, emptyList()))
            }
            kind == RecordKind.INTAKE && body is Body.Course -> {
                val course = repo.course(source.id, LocalDate.now().toString())
                val regimen = course?.current
                val dose = (regimen?.body as? Body.Regimen)?.value?.dose
                course?.product?.let { Body.Intake(Intake(it.id, source.id, regimen?.id, null, fuzzy(now()), IntakeStatus.TAKEN, dose, null, null)) }
            }
            else -> null
        }
    }

    fun save(sensitive: Boolean, done: (Record) -> Unit) {
        val form = (state.value as? Load.Ready)?.value?.form ?: return
        val values = values.value
        if (!ready(form.check(values))) return
        var saved: Record? = null
        act(done = { saved?.let(done) }) {
            val note = values["note"] as String?
            val old = existing
            saved = if (old != null) repo.save(old, form.write(values, old.body), note)
            else repo.create(ownDraft(form.write(values, base), if (sensitive) Collection.SENSITIVE else Collection.GENERAL, note)).also { afterCreate(it) }
        }
    }

    /** Recording a visit closes the appointment it came from. */
    private suspend fun afterCreate(record: Record) {
        val source = about?.let { repo.get(it) } ?: return
        val appointment = source.body as? Body.Appointment ?: return
        if (record.body is Body.Visit) {
            repo.save(source, Body.Appointment(appointment.value.copy(visit = record.id, status = AppointmentStatus.DONE)))
        }
    }
}

@Composable
fun RecordFormScreen(kind: RecordKind?, id: String?, about: String?) {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { RecordFormModel(repo, kind, id, about) }
    val state by model.state.collectAsStateWithLifecycle()
    val data = (state as? Load.Ready)?.value
    if (data == null) return ListPage(stringResource(R.string.loading), nav::back, state) {}
    val values by model.values.collectAsStateWithLifecycle()
    val problems by model.problems.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    var sensitive by rememberSaveable { mutableStateOf(false) }
    val name = stringResource(data.form.kind.label())
    val save = { model.save(sensitive) { if (data.existing == null && about == null) nav.added(it, listOf(it)) else nav.back() } }
    ColumnPage(
        stringResource(if (data.existing == null) R.string.add_title else R.string.edit_title, name.lowercase()), nav::back, model,
        actions = { TextButton(save, enabled = !busy) { Text(stringResource(R.string.save)) } },
    ) {
        if (data.existing == null) NewFields(data.form.fields, model.lead, values, problems, data.options, model::set)
        else FormFields(data.form.fields, values, problems, data.options, onChange = model::set)
        TextInput(stringResource(R.string.note), values["note"] as String? ?: "", { model.set("note", it) }, multiline = true)
        if (data.existing == null) SwitchRow(stringResource(R.string.keep_sensitive), sensitive, { sensitive = it }, support = stringResource(R.string.keep_sensitive_help))
        MainButton(stringResource(R.string.save), busy, onClick = save)
    }
}
