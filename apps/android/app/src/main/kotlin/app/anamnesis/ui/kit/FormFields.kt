package app.anamnesis.ui.kit

import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.runtime.setValue
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.remember
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import app.anamnesis.R
import app.anamnesis.data.id
import app.anamnesis.forms.Field
import app.anamnesis.forms.Input
import app.anamnesis.forms.Values
import app.anamnesis.text.Format
import app.anamnesis.text.label
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.LocalNav
import uniffi.anamnesis_core.*

private val canAddFromForm = setOf(RecordKind.PROVIDER, RecordKind.PRODUCT, RecordKind.CONDITION, RecordKind.SYMPTOM, RecordKind.VISIT)

/** Everything a form can link to, by type. */
class LinkOptions(val byKind: Map<RecordKind, List<Record>>, val names: Map<String, Record>) {
    fun of(kinds: List<RecordKind>, format: Format): List<Pair<String, String>> =
        kinds.flatMap { byKind[it].orEmpty() }.map { it.id to named(it, format) }

    private fun named(record: Record, format: Format): String {
        val title = format.title(record, names)
        val detail = when (record.body) {
            is Body.Visit, is Body.LabResult, is Body.Intake, is Body.Measurement, is Body.Appointment -> format.subtitle(record.body)
            else -> ""
        }
        return if (detail.isEmpty()) title else "$title · $detail"
    }
}

@Composable
fun FormFields(fields: List<Field>, values: Values, problems: Map<String, Int>, options: LinkOptions, first: Modifier = Modifier, onChange: (String, Any?) -> Unit) {
    fields.forEachIndexed { i, field -> FieldInput(field, values[field.key], problems[field.key], options, if (i == 0) first else Modifier) { onChange(field.key, it) } }
}

/** A new record: first what has to be known, with the keyboard open for it. The rest can stay as it is. */
@Composable
fun NewFields(fields: List<Field>, lead: Set<String>, values: Values, problems: Map<String, Int>, options: LinkOptions, onChange: (String, Any?) -> Unit) {
    val (needed, rest) = fields.partition { it.key in lead }
    val focus = remember { FocusRequester() }
    var asked by rememberSaveable { mutableStateOf(false) }
    val typed = needed.firstOrNull()?.input.let { it is Input.Line || it == Input.Lines }
    // The list this page is opened from is a window of its own. While it closes, the keyboard would not come.
    val ready = LocalWindowInfo.current.isWindowFocused
    val keyboard = LocalSoftwareKeyboardController.current
    LaunchedEffect(ready) {
        if (!ready || asked) return@LaunchedEffect
        asked = true
        if (typed) { focus.requestFocus(); keyboard?.show() }
    }
    FormFields(needed, values, problems, options, if (typed) Modifier.focusRequester(focus) else Modifier, onChange)
    if (needed.isNotEmpty() && rest.isNotEmpty()) SectionTitle(stringResource(R.string.form_optional))
    FormFields(rest, values, problems, options, onChange = onChange)
}

@Suppress("UNCHECKED_CAST")
@Composable
fun FieldInput(field: Field, value: Any?, problem: Int?, options: LinkOptions, modifier: Modifier = Modifier, onChange: (Any?) -> Unit) {
    val format = rememberFormat()
    val nav = LocalNav.current
    val label = stringResource(field.label)
    when (val input = field.input) {
        is Input.Line -> TextInput(label, value as String? ?: "", onChange, modifier, help = field.help, problem = problem, multiline = input.multiline)
        Input.Lines -> TextInput(label, (value as List<String>?).orEmpty().joinToString("\n"), { onChange(if (it.isEmpty()) emptyList() else it.split('\n')) }, modifier, help = field.help, problem = problem, multiline = true)
        is Input.Choice -> {
            val all: List<Enum<*>?> = if (input.optional) listOf(null) + input.options else input.options
            Dropdown(label, value as Enum<*>?, all, { it?.let { e -> stringResource(input.label(e)) } ?: stringResource(R.string.not_set) }, onChange, help = field.help)
        }
        is Input.Date -> DateInput(label, value as FuzzyDate?, onChange, input.withTime, field.required, field.help, problem)
        is Input.Amount -> QuantityInput(label, value as Quantity?, onChange, field.help, problem)
        Input.Count -> NumberInput(label, value as UInt?, onChange, help = field.help, problem = problem)
        Input.Scale -> Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            FieldLabel(label, field.help, problem)
            ScaleInput(value as UByte?, onChange)
        }
        is Input.Links -> LinksInput(label, (value as List<String>?).orEmpty(), options.of(input.kinds, format), input.many, onChange, field.help, problem,
            onNew = input.kinds.singleOrNull()?.takeIf { it in canAddFromForm }?.let { kind -> { nav.new(kind) } },
        )
        Input.Timing -> ScheduleInput(label, value as Schedule?, onChange, field.help, problem)
        Input.DecidedBy -> {
            val providers = options.of(listOf(RecordKind.PROVIDER), format)
            val names = providers.toMap()
            val choices = listOf(Decider.Unknown, Decider.Myself) + providers.map { Decider.Provider(it.first) }
            Dropdown(label, value as Decider? ?: Decider.Unknown, choices, { decider(it, names[(it as? Decider.Provider)?.id]) }, onChange, help = field.help)
        }
        Input.Questions -> QuestionsInput(label, (value as List<Question>?).orEmpty(), onChange)
        Input.Outcome -> OutcomeInput(label, value as ResultValue, problem, onChange)
        Input.Contents -> ContentsInput(label, (value as List<Ingredient>?).orEmpty(), problem, onChange)
    }
}

@Composable
fun decider(value: Decider, provider: String?): String = when (value) {
    is Decider.Provider -> provider ?: stringResource(R.string.unknown_record)
    Decider.Myself -> stringResource(R.string.decided_myself)
    Decider.Unknown -> stringResource(R.string.unknown)
}

@Composable
private fun QuestionsInput(label: String, questions: List<Question>, onChange: (List<Question>) -> Unit) = Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
    FieldLabel(label, R.string.help_questions)
    questions.forEachIndexed { i, question ->
        fun change(next: Question?) = onChange(questions.toMutableList().apply { if (next == null) removeAt(i) else set(i, next) })
        Row {
            Column(Modifier.weight(1f)) {
                TextInput(stringResource(R.string.question_number, i + 1), question.question, { change(question.copy(question = it)) })
                TextInput(stringResource(R.string.answer), question.answer.orEmpty(), { change(question.copy(answer = it)) }, multiline = question.answer?.contains('\n') == true)
            }
            IconButton({ change(null) }) { Icon(Icons.Rounded.Close, stringResource(R.string.remove_item, stringResource(R.string.question_number, i + 1))) }
        }
    }
    TextButton({ onChange(questions + Question("", null)) }) { Text(stringResource(R.string.add_question)) }
}

@Composable
private fun OutcomeInput(label: String, value: ResultValue, problem: Int?, onChange: (ResultValue) -> Unit) = Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
    val format = rememberFormat()
    FieldLabel(label)
    val kinds = listOf(R.string.result_number, R.string.result_words, R.string.result_positive, R.string.result_negative)
    val now = when (value) { is ResultValue.Number -> 0; is ResultValue.Text, is ResultValue.Coded -> 1; ResultValue.Positive -> 2; ResultValue.Negative -> 3 }
    Chips(kinds.indices.toList(), { it == now }, { stringResource(kinds[it]) }) {
        if (it != now) onChange(
            when (it) {
                0 -> ResultValue.Number(Quantity("", "", null))
                1 -> ResultValue.Text("")
                2 -> ResultValue.Positive
                else -> ResultValue.Negative
            },
        )
    }
    when (value) {
        is ResultValue.Number -> QuantityInput(stringResource(R.string.field_value), value.quantity, { onChange(ResultValue.Number(it ?: Quantity("", "", null))) }, problem = problem, comparator = true)
        is ResultValue.Text, is ResultValue.Coded -> TextInput(stringResource(R.string.field_value), format.result(value), { onChange(ResultValue.Text(it)) }, problem = problem)
        else -> {}
    }
}

@Composable
private fun ContentsInput(label: String, contents: List<Ingredient>, problem: Int?, onChange: (List<Ingredient>) -> Unit) = Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
    FieldLabel(label, problem = problem)
    val shown = contents.ifEmpty { listOf(Ingredient(Term("", null, emptyList()), null)) }
    shown.forEachIndexed { i, item ->
        fun change(next: Ingredient?) = onChange(shown.toMutableList().apply { if (next == null) removeAt(i) else set(i, next) })
        Row {
            Column(Modifier.weight(1f)) {
                TextInput(stringResource(R.string.field_name), item.name.text, { change(item.copy(name = Term(it, null, emptyList()))) })
                QuantityInput(stringResource(R.string.field_strength), item.strength, { change(item.copy(strength = it)) })
            }
            if (shown.size > 1) IconButton({ change(null) }) { Icon(Icons.Rounded.Close, stringResource(R.string.remove_item, item.name.text)) }
        }
    }
    TextButton({ onChange(shown + Ingredient(Term("", null, emptyList()), null)) }) { Text(stringResource(R.string.add_ingredient)) }
}

/** One field of a stored record as text, or null when it is empty. Links are given as ids. */
class Shown(val label: Int, val text: String?, val links: List<String> = emptyList())

@Composable
fun shown(field: Field, value: Any?): Shown? {
    val format = rememberFormat()
    @Suppress("UNCHECKED_CAST")
    val text: String? = when (val input = field.input) {
        is Input.Line -> value as String?
        Input.Lines -> (value as List<String>?)?.joinToString("\n")
        is Input.Choice -> (value as Enum<*>?)?.let { stringResource(input.label(it)) }
        is Input.Date -> (value as FuzzyDate?)?.let(format::date)
        is Input.Amount -> (value as Quantity?)?.let(format::quantity)
        Input.Count -> (value as UInt?)?.toString()
        Input.Scale -> (value as UByte?)?.let { stringResource(R.string.severity_of_ten, it.toInt()) }
        is Input.Links -> return (value as List<String>?)?.takeIf { it.isNotEmpty() }?.let { Shown(field.label, null, it) }
        Input.Timing -> (value as Schedule?)?.let(format::schedule)
        Input.DecidedBy -> when (value) {
            is Decider.Provider -> return Shown(field.label, null, listOf(value.id))
            else -> (value as Decider?)?.let { decider(it, null) }
        }
        Input.Questions -> (value as List<Question>?)?.joinToString("\n\n") { q -> listOfNotNull(q.question, q.answer?.let { "→ $it" }).joinToString("\n") }
        Input.Outcome -> (value as ResultValue?)?.let(format::result)
        Input.Contents -> (value as List<Ingredient>?)?.joinToString("\n", transform = format::ingredient)
    }
    return text?.takeIf { it.isNotBlank() }?.let { Shown(field.label, it) }
}
