package app.anamnesis.ui.kit

import app.anamnesis.forms.NO_UNIT
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.CalendarToday
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Schedule
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.AssistChip
import androidx.compose.material3.Checkbox
import androidx.compose.material3.DatePicker
import androidx.compose.material3.DatePickerDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExposedDropdownMenuAnchorType
import androidx.compose.material3.ExposedDropdownMenuBox
import androidx.compose.material3.ExposedDropdownMenuDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.InputChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TimePicker
import androidx.compose.material3.rememberDatePickerState
import androidx.compose.material3.rememberTimePickerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import app.anamnesis.R
import app.anamnesis.data.dayOrNull
import app.anamnesis.data.fuzzy
import app.anamnesis.data.timeOrNull
import app.anamnesis.data.unknownDate
import app.anamnesis.text.label
import app.anamnesis.text.rememberFormat
import java.time.Instant
import java.time.LocalDate
import java.time.LocalTime
import java.time.Year
import java.time.YearMonth
import java.time.ZoneOffset
import java.time.format.TextStyle
import java.util.Locale
import uniffi.anamnesis_core.*

@Composable
fun FieldLabel(text: String, help: Int? = null, problem: Int? = null) = Column {
    Text(text, style = MaterialTheme.typography.titleSmall)
    if (problem != null) Text(stringResource(problem), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
    else if (help != null) Text(stringResource(help), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
fun TextInput(
    label: String,
    value: String,
    onChange: (String) -> Unit,
    modifier: Modifier = Modifier,
    help: Int? = null,
    problem: Int? = null,
    multiline: Boolean = false,
    keyboard: KeyboardType = KeyboardType.Text,
    capital: KeyboardCapitalization = KeyboardCapitalization.Sentences,
) = OutlinedTextField(
    value, onChange, modifier.fillMaxWidth(),
    label = { Text(label) },
    supportingText = (problem ?: help)?.let { { Text(stringResource(it)) } },
    isError = problem != null,
    singleLine = !multiline,
    minLines = if (multiline) 3 else 1,
    keyboardOptions = KeyboardOptions(keyboardType = keyboard, capitalization = if (keyboard == KeyboardType.Text) capital else KeyboardCapitalization.None),
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun <T> Dropdown(label: String, value: T, options: List<T>, name: @Composable (T) -> String, onChange: (T) -> Unit, modifier: Modifier = Modifier, help: Int? = null) {
    var open by remember { mutableStateOf(false) }
    ExposedDropdownMenuBox(open, { open = it }, modifier) {
        OutlinedTextField(
            name(value), {}, Modifier.fillMaxWidth().menuAnchor(ExposedDropdownMenuAnchorType.PrimaryNotEditable),
            readOnly = true, singleLine = true, label = { Text(label) },
            supportingText = help?.let { { Text(stringResource(it)) } },
            trailingIcon = { ExposedDropdownMenuDefaults.TrailingIcon(open) },
        )
        DropdownMenu(open, { open = false }, Modifier.exposedDropdownSize()) {
            options.forEach { option ->
                DropdownMenuItem({ Text(name(option)) }, { onChange(option); open = false }, contentPadding = ExposedDropdownMenuDefaults.ItemContentPadding)
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun <T> Chips(options: List<T>, chosen: (T) -> Boolean, name: @Composable (T) -> String, onPick: (T) -> Unit) =
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        options.forEach { option -> FilterChip(chosen(option), { onPick(option) }, { Text(name(option)) }) }
    }

@Composable
fun SwitchRow(title: String, on: Boolean, onChange: (Boolean) -> Unit, modifier: Modifier = Modifier, support: String? = null, enabled: Boolean = true) = Row(
    modifier.fillMaxWidth().toggleable(on, enabled = enabled, role = Role.Switch, onValueChange = onChange).padding(16.dp),
    Arrangement.spacedBy(16.dp), Alignment.CenterVertically,
) {
    Column(Modifier.weight(1f)) {
        Text(title, style = MaterialTheme.typography.bodyLarge)
        if (support != null) Text(support, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    Switch(on, null, enabled = enabled)
}

@Composable
fun QuantityInput(label: String, value: Quantity?, onChange: (Quantity?) -> Unit, help: Int? = null, problem: Int? = null, comparator: Boolean = false) =
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        val now = value ?: Quantity("", "", null)
        fun set(next: Quantity) = onChange(next.takeUnless { it.value.isBlank() && it.unit.isBlank() })
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (comparator) {
                val none = stringResource(R.string.comparator_exactly)
                Dropdown(
                    stringResource(R.string.comparator), now.comparator, listOf(null) + Comparator.entries,
                    { when (it) { null -> none; Comparator.LESS -> "<"; Comparator.LESS_OR_EQUAL -> "≤"; Comparator.GREATER -> ">"; Comparator.GREATER_OR_EQUAL -> "≥" } },
                    { onChange(now.copy(comparator = it)) }, Modifier.weight(1f),
                )
            }
            TextInput(label, now.value, { set(now.copy(value = it)) }, Modifier.weight(1f), keyboard = KeyboardType.Decimal)
            TextInput(stringResource(R.string.unit), if (now.unit == NO_UNIT) "" else now.unit, { set(now.copy(unit = it)) }, Modifier.weight(1f), capital = KeyboardCapitalization.None)
        }
        (problem ?: help)?.let {
            Text(
                stringResource(it), Modifier.padding(horizontal = 16.dp), style = MaterialTheme.typography.bodySmall,
                color = if (problem != null) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }

private enum class Exactness(val label: Int) {
    NONE(R.string.date_not_set), DAY(R.string.date_day), MONTH(R.string.date_month), YEAR(R.string.date_year), UNKNOWN(R.string.date_dont_know)
}

/** People remember "spring 2019", so a date can be as exact as they know it. */
@Composable
fun DateInput(label: String, value: FuzzyDate?, onChange: (FuzzyDate?) -> Unit, withTime: Boolean = false, required: Boolean = false, help: Int? = null, problem: Int? = null) {
    val format = rememberFormat()
    var picking by remember { mutableStateOf(false) }
    var pickingTime by remember { mutableStateOf(false) }
    val exactness = when (value?.precision) {
        null -> Exactness.NONE
        Precision.MINUTE, Precision.DAY -> Exactness.DAY
        Precision.MONTH, Precision.SEASON -> Exactness.MONTH
        Precision.YEAR -> Exactness.YEAR
        Precision.UNKNOWN -> Exactness.UNKNOWN
    }
    val near = value?.start?.take(7)?.takeIf { it.length == 7 }?.let(YearMonth::parse) ?: YearMonth.now()
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        FieldLabel(label, help, problem)
        Chips(
            Exactness.entries.filter { it != Exactness.NONE || !required }, { it == exactness }, { stringResource(it.label) },
        ) {
            when (it) {
                Exactness.NONE -> onChange(null)
                Exactness.DAY -> picking = true
                Exactness.MONTH -> onChange(fuzzy(near))
                Exactness.YEAR -> onChange(fuzzy(value?.start?.take(4)?.toIntOrNull()?.let(Year::of) ?: Year.now()))
                Exactness.UNKNOWN -> onChange(unknownDate)
            }
        }
        when (exactness) {
            Exactness.DAY -> Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                val day = value?.dayOrNull() ?: LocalDate.now()
                AssistChip({ picking = true }, { Text(format.day(day)) }, leadingIcon = { Icon(Icons.Rounded.CalendarToday, null) })
                if (withTime) {
                    val time = value?.timeOrNull()
                    AssistChip({ pickingTime = true }, { Text(time?.let(format::time) ?: stringResource(R.string.add_time)) }, leadingIcon = { Icon(Icons.Rounded.Schedule, null) })
                    if (time != null) IconButton({ onChange(fuzzy(day)) }) { Icon(Icons.Rounded.Close, stringResource(R.string.remove_time)) }
                }
            }
            Exactness.MONTH -> Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Dropdown(stringResource(R.string.month), near.month, java.time.Month.entries, { it.getDisplayName(TextStyle.FULL_STANDALONE, LocalConfiguration.current.locales[0]) }, { onChange(fuzzy(near.withMonth(it.value))) }, Modifier.weight(1f))
                YearInput(near.year, Modifier.weight(1f)) { onChange(fuzzy(near.withYear(it))) }
            }
            Exactness.YEAR -> YearInput(value?.start?.take(4)?.toIntOrNull() ?: Year.now().value) { onChange(fuzzy(Year.of(it))) }
            else -> {}
        }
    }
    if (picking) DayDialog(value?.dayOrNull() ?: LocalDate.now(), { picking = false }) { day ->
        onChange(value?.timeOrNull()?.let { fuzzy(day.atTime(it)) } ?: fuzzy(day))
    }
    if (pickingTime) TimeDialog(value?.timeOrNull() ?: LocalTime.now(), { pickingTime = false }) { time ->
        onChange(fuzzy((value?.dayOrNull() ?: LocalDate.now()).atTime(time)))
    }
}

@Composable
private fun YearInput(year: Int, modifier: Modifier = Modifier, onChange: (Int) -> Unit) {
    var text by rememberSaveable(year) { mutableStateOf(year.toString()) }
    val good = text.toIntOrNull()?.takeIf { it in 1880..2200 } != null
    TextInput(stringResource(R.string.date_year), text, { typed ->
        text = typed.filter(Char::isDigit).take(4)
        text.toIntOrNull()?.takeIf { it in 1880..2200 }?.let(onChange)
    }, modifier, keyboard = KeyboardType.Number, problem = if (good) null else R.string.problem_year)
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun DayDialog(day: LocalDate, onDismiss: () -> Unit, onPick: (LocalDate) -> Unit) {
    val picker = rememberDatePickerState(initialSelectedDateMillis = day.atStartOfDay(ZoneOffset.UTC).toInstant().toEpochMilli())
    DatePickerDialog(
        onDismiss,
        confirmButton = {
            TextButton({
                onDismiss()
                picker.selectedDateMillis?.let { onPick(Instant.ofEpochMilli(it).atZone(ZoneOffset.UTC).toLocalDate()) }
            }) { Text(stringResource(R.string.ok)) }
        },
        dismissButton = { TextButton(onDismiss) { Text(stringResource(R.string.cancel)) } },
    ) { DatePicker(picker) }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TimeDialog(time: LocalTime, onDismiss: () -> Unit, onPick: (LocalTime) -> Unit) {
    val picker = rememberTimePickerState(time.hour, time.minute)
    AlertDialog(
        onDismiss,
        confirmButton = { TextButton({ onDismiss(); onPick(LocalTime.of(picker.hour, picker.minute)) }) { Text(stringResource(R.string.ok)) } },
        dismissButton = { TextButton(onDismiss) { Text(stringResource(R.string.cancel)) } },
        text = { TimePicker(picker) },
    )
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun TimesInput(times: List<String>, onChange: (List<String>) -> Unit) {
    val format = rememberFormat()
    var adding by remember { mutableStateOf(false) }
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        times.forEach { time ->
            val remove = stringResource(R.string.remove_item, format.clock(time))
            InputChip(true, { onChange(times - time) }, { Text(format.clock(time)) }, Modifier.semantics { contentDescription = remove }, trailingIcon = { Icon(Icons.Rounded.Close, null) })
        }
        AssistChip({ adding = true }, { Text(stringResource(R.string.add_time)) }, leadingIcon = { Icon(Icons.Rounded.Add, null) })
    }
    if (adding) TimeDialog(LocalTime.of(8, 0), { adding = false }) { onChange((times + "%02d:%02d".format(Locale.ROOT, it.hour, it.minute)).distinct().sorted()) }
}

private enum class ScheduleType(val label: Int) {
    DAILY(R.string.schedule_type_daily), WEEKLY(R.string.schedule_type_weekly), AS_NEEDED(R.string.schedule_type_as_needed), HOURS(R.string.schedule_type_hours),
    DAYS(R.string.schedule_type_days), CYCLE(R.string.schedule_type_cycle), STEPS(R.string.schedule_type_steps), ONCE(R.string.schedule_type_once)
}

private fun typeOf(kind: ScheduleKind) = when (kind) {
    is ScheduleKind.Daily -> ScheduleType.DAILY
    is ScheduleKind.Weekly -> ScheduleType.WEEKLY
    is ScheduleKind.AsNeeded -> ScheduleType.AS_NEEDED
    is ScheduleKind.IntervalHours -> ScheduleType.HOURS
    is ScheduleKind.IntervalDays -> ScheduleType.DAYS
    is ScheduleKind.Cycle -> ScheduleType.CYCLE
    is ScheduleKind.Steps -> ScheduleType.STEPS
    is ScheduleKind.Once -> ScheduleType.ONCE
}

@Composable
fun NumberInput(label: String, value: UInt?, onChange: (UInt?) -> Unit, modifier: Modifier = Modifier, help: Int? = null, problem: Int? = null) =
    TextInput(label, value?.toString().orEmpty(), { onChange(it.filter(Char::isDigit).take(5).toUIntOrNull()) }, modifier, help, problem, keyboard = KeyboardType.Number)

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ScheduleInput(label: String, value: Schedule?, onChange: (Schedule?) -> Unit, help: Int? = null, problem: Int? = null, forCheckIns: Boolean = false) = Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
    FieldLabel(label, help, problem)
    val kind = value?.kind
    fun set(next: ScheduleKind) = onChange(Schedule(next, value?.end))
    val times = when (kind) {
        is ScheduleKind.Daily -> kind.times
        is ScheduleKind.Weekly -> kind.times
        is ScheduleKind.IntervalDays -> kind.times
        is ScheduleKind.Cycle -> kind.times
        is ScheduleKind.Steps -> kind.times
        is ScheduleKind.Once -> listOfNotNull(kind.time)
        else -> emptyList()
    }
    val types = if (forCheckIns) listOf(ScheduleType.DAILY, ScheduleType.WEEKLY, ScheduleType.DAYS) else ScheduleType.entries
    Dropdown(stringResource(R.string.schedule_type), kind?.let(::typeOf), listOf(null) + types, { stringResource(it?.label ?: R.string.schedule_type_none) }, { type ->
        when (type) {
            null -> onChange(null)
            ScheduleType.DAILY -> set(ScheduleKind.Daily(times, emptyList()))
            ScheduleType.WEEKLY -> set(ScheduleKind.Weekly(emptyList(), times))
            ScheduleType.AS_NEEDED -> set(ScheduleKind.AsNeeded("", null, null))
            ScheduleType.HOURS -> set(ScheduleKind.IntervalHours(8u))
            ScheduleType.DAYS -> set(ScheduleKind.IntervalDays(2u, times))
            ScheduleType.CYCLE -> set(ScheduleKind.Cycle(21u, 7u, times))
            ScheduleType.STEPS -> set(ScheduleKind.Steps(listOf(DoseStep(Quantity("", "", null), 7u)), times))
            ScheduleType.ONCE -> set(ScheduleKind.Once(times.firstOrNull()))
        }
    })
    val format = rememberFormat()
    when (kind) {
        null -> {}
        is ScheduleKind.Daily -> {
            TimesInput(kind.times) { set(ScheduleKind.Daily(it, emptyList())) }
            if (!forCheckIns) {
                Text(stringResource(R.string.or_with_meals), style = MaterialTheme.typography.bodyMedium)
                Chips(Meal.entries, { it in kind.meals }, { stringResource(it.label()) }) { meal ->
                    set(ScheduleKind.Daily(emptyList(), if (meal in kind.meals) kind.meals - meal else (kind.meals + meal).sorted()))
                }
            }
        }
        is ScheduleKind.Weekly -> {
            Chips(Weekday.entries, { it in kind.days }, { format.weekday(it) }) { day ->
                set(kind.copy(days = if (day in kind.days) kind.days - day else (kind.days + day).sorted()))
            }
            TimesInput(kind.times) { set(kind.copy(times = it)) }
        }
        is ScheduleKind.IntervalHours -> NumberInput(stringResource(R.string.every_hours), kind.every, { set(ScheduleKind.IntervalHours(it ?: 0u)) })
        is ScheduleKind.IntervalDays -> {
            NumberInput(stringResource(R.string.every_days), kind.every, { set(kind.copy(every = it ?: 0u)) })
            TimesInput(kind.times) { set(kind.copy(times = it)) }
        }
        is ScheduleKind.Cycle -> {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                NumberInput(stringResource(R.string.days_on), kind.daysOn, { set(kind.copy(daysOn = it ?: 0u)) }, Modifier.weight(1f))
                NumberInput(stringResource(R.string.days_off), kind.daysOff, { set(kind.copy(daysOff = it ?: 0u)) }, Modifier.weight(1f))
            }
            TimesInput(kind.times) { set(kind.copy(times = it)) }
        }
        is ScheduleKind.Steps -> {
            kind.steps.forEachIndexed { i, step ->
                fun change(next: DoseStep?) = set(kind.copy(steps = kind.steps.toMutableList().apply { if (next == null) removeAt(i) else set(i, next) }))
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text(stringResource(R.string.step_number, i + 1), style = MaterialTheme.typography.labelLarge)
                        QuantityInput(stringResource(R.string.field_dose), step.dose, { change(step.copy(dose = it ?: Quantity("", "", null))) })
                        NumberInput(stringResource(R.string.for_days), step.days, { change(step.copy(days = it ?: 0u)) })
                    }
                    IconButton({ change(null) }) { Icon(Icons.Rounded.Close, stringResource(R.string.remove_item, stringResource(R.string.step_number, i + 1))) }
                }
            }
            TextButton({ set(kind.copy(steps = kind.steps + DoseStep(Quantity("", kind.steps.lastOrNull()?.dose?.unit.orEmpty(), null), 7u))) }) { Text(stringResource(R.string.add_step)) }
            TimesInput(kind.times) { set(kind.copy(times = it)) }
        }
        is ScheduleKind.AsNeeded -> {
            TextInput(stringResource(R.string.needed_for), kind.condition, { set(kind.copy(condition = it)) })
            NumberInput(stringResource(R.string.minimum_gap), kind.minimumGapHours, { set(kind.copy(minimumGapHours = it)) }, help = R.string.help_from_label)
            QuantityInput(stringResource(R.string.daily_maximum), kind.dailyMaximum, { set(kind.copy(dailyMaximum = it)) }, help = R.string.help_from_label)
        }
        is ScheduleKind.Once -> TimesInput(listOfNotNull(kind.time)) { set(ScheduleKind.Once(it.lastOrNull())) }
    }
    if (kind != null && !forCheckIns && kind !is ScheduleKind.Once && kind !is ScheduleKind.Steps) EndInput(value.end) { onChange(value.copy(end = it)) }
}

@Composable
private fun EndInput(end: ScheduleEnd?, onChange: (ScheduleEnd?) -> Unit) {
    val format = rememberFormat()
    var picking by remember { mutableStateOf(false) }
    val kinds = listOf(R.string.end_none, R.string.end_date, R.string.end_days, R.string.end_doses)
    val now = when (end) { null -> 0; is ScheduleEnd.On -> 1; is ScheduleEnd.AfterDays -> 2; is ScheduleEnd.AfterDoses -> 3 }
    Dropdown(stringResource(R.string.schedule_end), now, kinds.indices.toList(), { stringResource(kinds[it]) }, {
        when (it) {
            0 -> onChange(null)
            1 -> picking = true
            2 -> onChange(ScheduleEnd.AfterDays(7u))
            3 -> onChange(ScheduleEnd.AfterDoses(10u))
        }
    })
    when (end) {
        is ScheduleEnd.On -> AssistChip({ picking = true }, { Text(format.day(LocalDate.parse(end.date))) }, leadingIcon = { Icon(Icons.Rounded.CalendarToday, null) })
        is ScheduleEnd.AfterDays -> NumberInput(stringResource(R.string.for_days), end.days, { onChange(ScheduleEnd.AfterDays(it ?: 1u)) })
        is ScheduleEnd.AfterDoses -> NumberInput(stringResource(R.string.number_of_doses), end.doses, { onChange(ScheduleEnd.AfterDoses(it ?: 1u)) })
        null -> {}
    }
    if (picking) DayDialog((end as? ScheduleEnd.On)?.let { LocalDate.parse(it.date) } ?: LocalDate.now().plusDays(7), { picking = false }) { onChange(ScheduleEnd.On(it.toString())) }
}

/** 0 to 10 as separate buttons, so nothing is chosen until the person chooses it. */
@Composable
fun ScaleInput(value: UByte?, onChange: (UByte?) -> Unit) = Column {
    Chips((0..10).toList(), { value?.toInt() == it }, { it.toString() }) { onChange(if (value?.toInt() == it) null else it.toUByte()) }
    Text(
        stringResource(if (value?.toInt() == 0) R.string.scale_zero else R.string.scale_ends),
        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

/** Picks linked records from a list of what is already recorded. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun LinksInput(label: String, chosen: List<String>, options: List<Pair<String, String>>, many: Boolean, onChange: (List<String>) -> Unit, help: Int? = null, problem: Int? = null, onNew: (() -> Unit)? = null) {
    var open by remember { mutableStateOf(false) }
    val names = remember(options) { options.toMap() }
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        FieldLabel(label, help, problem)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            chosen.forEach { id ->
                val name = names[id] ?: stringResource(R.string.unknown_record)
                val remove = stringResource(R.string.remove_item, name)
                InputChip(true, { onChange(chosen - id) }, { Text(name) }, Modifier.semantics { contentDescription = remove }, trailingIcon = { Icon(Icons.Rounded.Close, null) })
            }
            if (many || chosen.isEmpty()) AssistChip({ open = true }, { Text(stringResource(R.string.choose)) }, leadingIcon = { Icon(Icons.Rounded.Add, null) })
        }
    }
    if (open) AlertDialog(
        { open = false },
        title = { Text(label) },
        text = {
            if (options.isEmpty()) Text(stringResource(R.string.nothing_to_choose))
            else LazyColumn(Modifier.heightIn(max = 420.dp)) {
                itemsIndexed(options) { _, (id, name) ->
                    Row(
                        Modifier.fillMaxWidth().toggleable(id in chosen, role = Role.Checkbox) { on ->
                            onChange(if (!many) (if (on) listOf(id) else emptyList()) else if (on) chosen + id else chosen - id)
                            if (!many) open = false
                        }.padding(vertical = 8.dp),
                        Arrangement.spacedBy(12.dp), Alignment.CenterVertically,
                    ) {
                        Checkbox(id in chosen, null)
                        Text(name, style = MaterialTheme.typography.bodyLarge)
                    }
                }
            }
        },
        confirmButton = { TextButton({ open = false }) { Text(stringResource(R.string.done)) } },
        dismissButton = onNew?.let { { TextButton({ open = false; it() }) { Text(stringResource(R.string.add_new)) } } },
    )
}
