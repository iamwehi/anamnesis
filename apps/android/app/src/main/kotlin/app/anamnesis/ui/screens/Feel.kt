package app.anamnesis.ui.screens

import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.FocusRequester
import androidx.activity.compose.BackHandler
import androidx.annotation.StringRes
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.NotificationsActive
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.R
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.fuzzy
import app.anamnesis.data.id
import app.anamnesis.data.ownDraft
import app.anamnesis.data.save
import app.anamnesis.data.term
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.ActionModel
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.ScreenModel
import app.anamnesis.ui.kit.ColumnPage
import app.anamnesis.ui.kit.DayDialog
import app.anamnesis.ui.kit.Item
import app.anamnesis.ui.kit.ListPage
import app.anamnesis.ui.kit.MainButton
import app.anamnesis.ui.kit.Notice
import app.anamnesis.ui.kit.OtherButton
import app.anamnesis.ui.kit.SectionTitle
import app.anamnesis.ui.kit.TextInput
import app.anamnesis.ui.kit.TimeDialog
import java.time.Instant
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.LocalTime
import java.time.ZoneId
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import uniffi.anamnesis_core.Body
import uniffi.anamnesis_core.FuzzyDate
import uniffi.anamnesis_core.Record
import uniffi.anamnesis_core.RecordKind
import uniffi.anamnesis_core.Symptom
import uniffi.anamnesis_core.SymptomEntry

private val Record.symptomName get() = (body as Body.Symptom).value.name.text
private fun same(a: String, b: String) = a.trim().equals(b.trim(), ignoreCase = true)

class FeelModel(repo: HealthRepository) : ScreenModel<List<Record>>(repo) {
    /** Symptoms that are already in the records, the last used first. */
    override suspend fun load(): List<Record> {
        val used = repo.list(RecordKind.SYMPTOM_ENTRY).groupBy { it.entry.symptom }.mapValues { (_, all) -> all.maxOf { it.entry.happenedAt.start.orEmpty() } }
        return repo.list(RecordKind.SYMPTOM).sortedWith(compareByDescending<Record> { used[it.id].orEmpty() }.thenByDescending { it.envelope.recordedAt })
    }
}

/** Which symptom? One tap for those used before and for common ones. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun FeelScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { FeelModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    var typing by rememberSaveable { mutableStateOf(false) }
    var typed by rememberSaveable { mutableStateOf("") }
    val back = { if (typing) typing = false else nav.back() }
    BackHandler(typing) { typing = false }
    ListPage(stringResource(R.string.how_do_i_feel), back, state, model) { known ->
        // Typed words that sound like an emergency are answered at once, whatever happens with the rest.
        if (typing) return@ListPage item(key = "typed") {
            val focus = remember { FocusRequester() }
            LaunchedEffect(Unit) { focus.requestFocus() }
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                TextInput(stringResource(R.string.what_do_you_feel), typed, { typed = it }, Modifier.focusRequester(focus))
                Emergency(typed)
                MainButton(stringResource(R.string.go_on), enabled = typed.isNotBlank()) { nav.to(strengthRoute(known.firstOrNull { same(it.symptomName, typed) }?.id, typed)) }
            }
        }
        if (known.isNotEmpty()) {
            item(key = "used") { SectionTitle(stringResource(R.string.used_lately)) }
            known.take(4).forEach { symptom -> item(key = symptom.id) { Pick(rememberFormat().title(symptom), true) { nav.to(strengthRoute(symptom.id, null)) } } }
        }
        item(key = "common") {
            val names = COMMON.map { stringResource(it) }.filter { name -> known.take(4).none { same(it.symptomName, name) } }
            Column {
                SectionTitle(stringResource(R.string.common_symptoms))
                FlowRow(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp), Arrangement.spacedBy(8.dp)) {
                    names.forEach { name -> Pick(name, false) { nav.to(strengthRoute(known.firstOrNull { same(it.symptomName, name) }?.id, name)) } }
                }
                Column(Modifier.padding(top = 20.dp)) { OtherButton(stringResource(R.string.something_else)) { typing = true } }
            }
        }
    }
}

private val COMMON = listOf(R.string.common_headache, R.string.common_tired, R.string.common_dizzy, R.string.common_pain, R.string.common_nausea, R.string.common_cough, R.string.common_fever, R.string.common_sleep)

private fun strengthRoute(symptom: String?, name: String?) = if (symptom != null) "strength?symptom=$symptom" else "strength?name=${android.net.Uri.encode(name.orEmpty().trim())}"

@Composable
private fun Pick(text: String, large: Boolean, onClick: () -> Unit) = Surface(
    onClick, if (large) Modifier.fillMaxWidth().padding(vertical = 4.dp) else Modifier, shape = RoundedCornerShape(20.dp),
    color = if (large) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surfaceContainer,
) { Box(Modifier.heightIn(min = if (large) 72.dp else 56.dp).padding(20.dp, 12.dp), Alignment.CenterStart) { Text(text, style = if (large) MaterialTheme.typography.titleLarge else MaterialTheme.typography.titleMedium) } }

/** The core's fixed sentence, for typed words only. No network is needed. */
@Composable
private fun Emergency(text: String) {
    val repo = LocalBackend.current.repository
    val note = remember(text) { if (text.isBlank()) null else repo.emergencyNote(text) }
    if (note != null) Notice(note, Icons.Rounded.Warning, Modifier.semantics { liveRegion = LiveRegionMode.Assertive }, serious = true)
}

/** One entry, from the first tap on. Choosing another value corrects it and never adds a second one. */
class StrengthModel(private val repo: HealthRepository, private val id: String?, private val name: String?, private val now: () -> Instant = Instant::now) : ActionModel() {
    data class Noted(val symptom: Record? = null, val entry: Record? = null, /** The person said that it is over. */ val gone: Boolean = false, /** What the symptom said before, and null when it was made here. */ val before: Symptom? = null) {
        val severity get() = entry?.entry?.severity?.toInt()
    }

    private val _noted = MutableStateFlow(Noted())
    val noted: StateFlow<Noted> = _noted

    init { act { load() } }

    private suspend fun load() {
        val symptom = id?.let { repo.get(it) } ?: return
        if (_noted.value.symptom == null) _noted.value = Noted(symptom, before = (symptom.body as Body.Symptom).value)
    }

    fun choose(severity: Int) = act { write(severity, gone = false) }

    /** Keeps a strength that was chosen before: it was there, and now it is over. */
    fun gone() = act { write(_noted.value.severity ?: 0, gone = true) }

    private suspend fun write(severity: Int, gone: Boolean) {
        load()
        val old = _noted.value
        val at = fuzzy(now())
        val symptom = old.symptom ?: repo.create(ownDraft(Body.Symptom(Symptom(term(name)!!, null, null, null, null, emptyList(), null))))
        // Kept at once, so that a failure below cannot lead to a second symptom.
        _noted.value = old.copy(symptom = symptom)
        val entry = old.entry?.let { repo.save(it, Body.SymptomEntry(it.entry.copy(severity = severity.toUByte()))) }
            ?: repo.create(ownDraft(Body.SymptomEntry(SymptomEntry(symptom.id, at, severity.toUByte(), null, emptyList(), emptyList())), symptom.envelope.collection))
        _noted.value = _noted.value.copy(entry = entry)
        val about = (symptom.body as Body.Symptom).value
        // Feeling it again means that it was not over.
        val ended = if (gone) entry.entry.happenedAt.day() else if (severity > 0) null else about.ended
        val saved = if (ended == about.ended) symptom else repo.save(symptom, Body.Symptom(about.copy(ended = ended)))
        _noted.value = _noted.value.copy(symptom = saved, gone = gone)
    }

    fun undo() = act {
        val old = _noted.value
        old.entry?.let { repo.markError(it.id, it.envelope.versionId) }
        _noted.value = old.copy(entry = null, gone = false)
        val symptom = old.symptom ?: return@act
        val before = old.before
        if (before == null) {
            repo.markError(symptom.id, symptom.envelope.versionId)
            _noted.value = Noted()
        } else {
            val back = if (symptom.body == Body.Symptom(before)) symptom else repo.save(symptom, Body.Symptom(before))
            _noted.value = Noted(back, before = before)
        }
    }

    /** The optional details. Nothing is written when they are as before. */
    fun finish(note: String, at: FuzzyDate?, done: () -> Unit) = act(done) {
        val noted = _noted.value
        val entry = noted.entry ?: return@act
        val time = at ?: entry.entry.happenedAt
        if (note.trim() != entry.envelope.note.orEmpty() || time != entry.entry.happenedAt) {
            _noted.value = noted.copy(entry = repo.save(entry, Body.SymptomEntry(entry.entry.copy(happenedAt = time)), note))
        }
    }

    private fun FuzzyDate.day() = start?.let { fuzzy(LocalDate.parse(it.take(10))) }
}

/** Saved with the first tap on a number. Everything below is optional. */
@Composable
fun StrengthScreen(id: String?, name: String?) {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { StrengthModel(repo, id, name) }
    val noted by model.noted.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    var note by rememberSaveable { mutableStateOf("") }
    // As text, so that it survives turning the phone.
    var moved by rememberSaveable { mutableStateOf<String?>(null) }
    // Nobody can have felt it later than now.
    val at = moved?.let { fuzzy(minOf(LocalDateTime.parse(it), LocalDateTime.now()), ZoneId.systemDefault()) }
    val leave = { if (noted.entry == null) nav.back() else model.finish(note, at, nav::back) }
    val finish = { model.finish(note, at, nav::afterNoting) }
    BackHandler(onBack = leave)
    ColumnPage(noted.symptom?.symptomName ?: name.orEmpty(), leave, model) {
        // The words of a symptom that was typed on the page before.
        Emergency(listOf(name.orEmpty(), note).joinToString(" "))
        Text(stringResource(R.string.how_strong), style = MaterialTheme.typography.headlineSmall)
        Strengths(noted.severity, busy, model::choose)
        if (noted.entry == null) {
            OtherButton(stringResource(R.string.it_is_gone), !busy, model::gone)
        } else {
            Row(Modifier.fillMaxWidth().semantics { liveRegion = LiveRegionMode.Polite }, Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
                Icon(Icons.Rounded.CheckCircle, null, tint = MaterialTheme.colorScheme.primary)
                Text(stringResource(if (noted.gone) R.string.saved_gone else R.string.saved_title), Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                TextButton({ note = ""; moved = null; model.undo() }, Modifier.heightIn(min = 48.dp), enabled = !busy) { Text(stringResource(R.string.undo), style = MaterialTheme.typography.titleMedium) }
            }
            MainButton(stringResource(R.string.done), busy, onClick = finish)
            SectionTitle(stringResource(R.string.if_you_like))
            TextInput(stringResource(R.string.note), note, { note = it }, multiline = true)
            noted.entry?.entry?.happenedAt?.start?.takeIf { it.length > 10 }?.let { start -> When(LocalDateTime.parse(moved ?: start)) { moved = it.toString() } }
            if (!noted.gone) OtherButton(stringResource(R.string.it_is_gone), !busy, model::gone)
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun When(at: LocalDateTime, onChange: (LocalDateTime) -> Unit) {
    val format = rememberFormat()
    var day by remember { mutableStateOf(false) }
    var time by remember { mutableStateOf(false) }
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(stringResource(R.string.when_was_it), style = MaterialTheme.typography.titleSmall)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedButton({ day = true }, Modifier.heightIn(min = 48.dp)) { Text(format.day(at.toLocalDate()), style = MaterialTheme.typography.titleMedium) }
            OutlinedButton({ time = true }, Modifier.heightIn(min = 48.dp)) { Text(format.time(at.toLocalTime()), style = MaterialTheme.typography.titleMedium) }
        }
    }
    if (day) DayDialog(at.toLocalDate(), { day = false }) { onChange(it.atTime(at.toLocalTime())) }
    if (time) TimeDialog(at.toLocalTime(), { time = false }) { onChange(at.toLocalDate().atTime(it)) }
}

/** None, mild, moderate, severe: the words the person thinks in, with the numbers a doctor asks for. */
@Composable
private fun Strengths(chosen: Int?, busy: Boolean, onChoose: (Int) -> Unit) = Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
    for ((word, values) in listOf(R.string.strength_none to 0..0, R.string.severity_mild to 1..3, R.string.severity_moderate to 4..6, R.string.severity_severe to 7..10)) {
        val label = stringResource(word)
        Text(label, Modifier.padding(start = 4.dp).clearAndSetSemantics {}, style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            for (value in values) {
                val on = value == chosen
                Surface(
                    { onChoose(value) }, Modifier.weight(1f).semantics { contentDescription = "$value, $label"; role = Role.RadioButton; selected = on }, enabled = !busy, shape = RoundedCornerShape(16.dp),
                    color = if (on) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.surfaceContainerHigh,
                ) { Box(Modifier.heightIn(min = 60.dp), Alignment.Center) { Text(value.toString(), style = MaterialTheme.typography.titleLarge) } }
            }
        }
    }
}

/** What to call a value, in the same words as on the scale. */
@StringRes fun strengthWord(value: Int) = when (value) { 0 -> R.string.strength_none; in 1..3 -> R.string.severity_mild; in 4..6 -> R.string.severity_moderate; else -> R.string.severity_severe }

/** One daily reminder from the phone's calendar. It never says for what. */
@Composable
fun RemindFeelScreen() {
    val nav = LocalNav.current
    val format = rememberFormat()
    val outside = rememberOutsideSettings()
    val on = outside.feelReminder()
    var time by rememberSaveable { mutableStateOf("20:00") }
    var picking by rememberSaveable { mutableStateOf(false) }
    var refused by rememberSaveable { mutableStateOf(false) }
    ColumnPage(stringResource(R.string.remind_feel), nav::back) {
        Item("${stringResource(R.string.event_feel)} ${format.clock(on ?: time)}", support = "${androidx.compose.ui.res.pluralStringResource(R.plurals.schedule_every_days, 1, 1)} · ${stringResource(R.string.reminder_no_end)}", icon = Icons.Rounded.NotificationsActive)
        Text(stringResource(R.string.remind_feel_text), style = MaterialTheme.typography.bodyLarge)
        if (on != null) {
            Text(stringResource(R.string.reminders_on), style = MaterialTheme.typography.bodyLarge)
            CalendarSilent(outside)
            OtherButton(stringResource(R.string.remove_reminder), onClick = outside::stopFeel)
        } else {
            if (refused && !outside.allowed) CalendarNotAllowed(R.string.reminders_need_calendar, Modifier)
            OtherButton(stringResource(R.string.another_time)) { picking = true }
            MainButton(stringResource(R.string.add_reminders)) { refused = true; outside.remindFeel(time, nav::back) }
        }
    }
    if (picking) TimeDialog(LocalTime.parse(time), { picking = false }) { time = "%02d:%02d".format(java.util.Locale.ROOT, it.hour, it.minute) }
}
