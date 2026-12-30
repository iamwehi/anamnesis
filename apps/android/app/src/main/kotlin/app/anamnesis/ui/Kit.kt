package app.anamnesis.ui

import android.app.DatePickerDialog
import android.app.TimePickerDialog
import android.text.format.DateFormat
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import app.anamnesis.AppModel
import app.anamnesis.data.Clock
import app.anamnesis.data.Person
import app.anamnesis.system.tint
import app.anamnesis.data.Problem
import app.anamnesis.data.Shown
import app.anamnesis.system.Passkeys
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.LocalTime
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import uniffi.hl_mobile.Health

val LocalModel = staticCompositionLocalOf<AppModel> { error("no model") }
val LocalPasskeys = staticCompositionLocalOf<Passkeys> { error("no passkeys") }
/** Dialogs are windows of their own and would lie above the lock. */
val LocalLocked = staticCompositionLocalOf { false }

// MARK: Pages

/** Text and rows stop growing here, so lines stay readable on tablets. */
private val ReadableWidth = 720.dp

/** Every screen that belongs to one record names its person on top. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun Page(title: String, back: (() -> Unit)? = LocalNav.current::back, person: Person? = null, actions: @Composable RowScope.() -> Unit = {}, bottom: (@Composable () -> Unit)? = null, scroll: ScrollState = rememberScrollState(), content: @Composable ColumnScope.() -> Unit) = Scaffold(
    topBar = {
        TopAppBar(
            title = { Text(title, Modifier.semantics { heading() }) }, actions = actions,
            navigationIcon = { if (back != null) IconButton(back) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, "Back") } },
        )
    },
) { padding ->
    Column(Modifier.fillMaxSize().padding(padding).imePadding(), horizontalAlignment = Alignment.CenterHorizontally) {
        Column(
            Modifier.weight(1f).widthIn(max = ReadableWidth).fillMaxWidth().verticalScroll(scroll).padding(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 32.dp),
            Arrangement.spacedBy(16.dp),
        ) {
            if (person != null) ForPerson(person)
            content()
        }
        if (bottom != null) Box(Modifier.widthIn(max = ReadableWidth).fillMaxWidth()) { bottom() }
    }
}

/** Rows that belong together. */
@Composable
fun Group(title: String? = null, note: String? = null, content: @Composable ColumnScope.() -> Unit) = Column(Modifier.fillMaxWidth(), Arrangement.spacedBy(6.dp)) {
    if (title != null) Heading(title)
    Surface(Modifier.fillMaxWidth(), RoundedCornerShape(20.dp), MaterialTheme.colorScheme.surfaceContainer) { Column(content = content) }
    if (note != null) Note(note)
}
@Composable
fun Heading(text: String) = Text(text, Modifier.padding(start = 4.dp, top = 4.dp).semantics { heading() }, style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary)
@Composable
fun Note(text: String) = Text(text, Modifier.padding(horizontal = 4.dp), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
@Composable
fun Line() = HorizontalDivider(Modifier.padding(horizontal = 16.dp))

@Composable
fun Item(
    title: String, support: String? = null, over: String? = null, icon: ImageVector? = null, tag: String? = null, serious: Boolean = false, enabled: Boolean = true,
    trailing: (@Composable () -> Unit)? = null, onClick: (() -> Unit)? = null,
) {
    val colours = MaterialTheme.colorScheme
    val named = Modifier.fillMaxWidth().then(if (tag == null) Modifier else Modifier.testTag(tag))
    val leading: (@Composable () -> Unit)? = icon?.let { { Icon(it, null, tint = if (serious) colours.error else colours.primary) } }
    val above: (@Composable () -> Unit)? = over?.let { { Text(it) } }
    val below: (@Composable () -> Unit)? = support?.takeIf { it.isNotBlank() }?.let { { Text(it) } }
    val name = @Composable { Text(title, color = if (serious) colours.error else Color.Unspecified) }
    if (onClick == null) ListItem(named, leadingContent = leading, trailingContent = trailing, overlineContent = above, supportingContent = below, colors = plain(), content = name)
    // The clickable kind is one thing for TalkBack. A `Surface(onClick)` around the other kind would be a button without a name.
    else ListItem(onClick, named, enabled, leading, trailing, above, below, colors = plain(), content = name)
}
/** The group behind the rows has the colour. */
@Composable
private fun plain() = ListItemDefaults.colors(containerColor = Color.Transparent, disabledContainerColor = Color.Transparent)
@Composable
fun Toggle(title: String, on: Boolean, support: String? = null, enabled: Boolean = true, change: (Boolean) -> Unit) = ListItem(
    checked = on, onCheckedChange = change, modifier = Modifier.fillMaxWidth().semantics { role = Role.Switch }, enabled = enabled, trailingContent = { Switch(on, null, enabled = enabled) },
    supportingContent = support?.let { { Text(it) } }, colors = ListItemDefaults.colors(containerColor = Color.Transparent, disabledContainerColor = Color.Transparent, selectedContainerColor = Color.Transparent),
) { Text(title) }
@Composable
fun Labelled(label: String, value: String) = Item(value, over = label)

// MARK: People

val Person.tint get() = Color(tint(color))
/** The colour helps to tell people apart, and the name always stands beside it. */
@Composable
fun Badge(person: Person, size: Dp = 32.dp) = Box(Modifier.size(size).clip(CircleShape).background(person.tint.copy(alpha = 0.25f)).clearAndSetSemantics {}, Alignment.Center) {
    Text(person.name.take(1).uppercase(), fontWeight = FontWeight.Bold, style = MaterialTheme.typography.labelLarge)
}
@Composable
fun ForPerson(person: Person) = Surface(Modifier.fillMaxWidth().testTag("for-person"), RoundedCornerShape(16.dp), person.tint.copy(alpha = 0.16f)) {
    Row(Modifier.padding(12.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
        Badge(person)
        Text("For ${person.name}", style = MaterialTheme.typography.titleLarge)
    }
}
@Composable
fun PersonItem(person: Person, support: String? = null, chosen: Boolean = false, onClick: () -> Unit) = ListItem(
    onClick, Modifier.fillMaxWidth(), leadingContent = { Badge(person) }, trailingContent = if (chosen) ({ Text("Chosen") }) else null,
    supportingContent = support?.let { { Text(it) } }, colors = plain(),
) { Text(person.name, style = MaterialTheme.typography.titleMedium) }
/** A line of the record in a list. */
@Composable
fun ShownItem(shown: Shown, showsTitle: Boolean = true, onClick: (() -> Unit)? = null) {
    val marks = listOfNotNull(
        shown.whenHere, "private".takeIf { shown.isPrivate },
        when { shown.isConflict -> "contradicting versions"; shown.record.setAside == true -> "does not count"; shown.record.corrected -> "corrected"; else -> null },
    )
    Item(shown.line, marks.joinToString(" · "), shown.title.takeIf { showsTitle }, onClick = onClick)
}
@Composable
fun Records(person: Person, list: List<Shown>, showsTitle: Boolean = true) {
    val nav = LocalNav.current
    list.forEachIndexed { i, shown ->
        if (i > 0) Line()
        ShownItem(shown, showsTitle) { nav.to(Route.Entry(person.id, shown.id)) }
    }
}

// MARK: Work

/** Loads from the core, shows the result, and loads again after every change. [key] names anything else that it depends on. */
@Composable
fun <T : Any> Loaded(key: Any? = Unit, load: (Health) -> T, content: @Composable (T) -> Unit) {
    val model = LocalModel.current
    var value by remember { mutableStateOf<T?>(null) }
    var problem by remember { mutableStateOf<Problem?>(null) }
    var attempt by remember { mutableIntStateOf(0) }
    LaunchedEffect(key, model.revision, attempt) {
        try {
            value = model.load(load)
            problem = null
        } catch (e: Exception) {
            problem = Problem.of(e) ?: throw e
        }
    }
    val now = value
    when {
        problem != null -> Blank(Icons.Rounded.ErrorOutline, "${problem?.title}. ${problem?.text}", action = "Try again") { attempt++ }
        now != null -> content(now)
        else -> Box(Modifier.fillMaxWidth().padding(48.dp), Alignment.Center) { CircularProgressIndicator() }
    }
}

/** Runs work that can fail, one at a time: a double tap cannot save twice. A failure is shown to the user. */
class Actor(private val run: (suspend () -> Unit) -> Unit, val busy: Boolean) { operator fun invoke(work: suspend () -> Unit) = run(work) }
@Composable
fun rememberActor(): Actor {
    val model = LocalModel.current
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    return Actor({ work ->
        if (!busy) {
            busy = true
            scope.launch { try { work() } catch (e: CancellationException) { throw e } catch (e: Exception) { model.problem = Problem.of(e) } finally { busy = false } }
        }
    }, busy)
}

@Composable
fun MainButton(text: String, tag: String? = null, enabled: Boolean = true, action: suspend () -> Unit) {
    val act = rememberActor()
    Button({ act(action) }, Modifier.fillMaxWidth().heightIn(min = 56.dp).then(if (tag == null) Modifier else Modifier.testTag(tag)), enabled && !act.busy) {
        Text(text, style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
    }
}
/** The second choice on a page, as large as the first. */
@Composable
fun OtherButton(text: String, tag: String? = null, serious: Boolean = false, action: suspend () -> Unit) {
    val act = rememberActor()
    val colours = if (serious) ButtonDefaults.outlinedButtonColors(contentColor = MaterialTheme.colorScheme.error) else ButtonDefaults.outlinedButtonColors()
    OutlinedButton({ act(action) }, Modifier.fillMaxWidth().heightIn(min = 56.dp).then(if (tag == null) Modifier else Modifier.testTag(tag)), !act.busy, colors = colours) {
        Text(text, style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
    }
}
@Composable
fun SmallButton(text: String, serious: Boolean = false, about: String? = null, action: suspend () -> Unit) {
    val act = rememberActor()
    // Several of them on a page look alike to someone who hears them.
    TextButton({ act(action) }, if (about == null) Modifier else Modifier.semantics { contentDescription = "$text: $about" }, enabled = !act.busy, colors = if (serious) ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error) else ButtonDefaults.textButtonColors()) { Text(text) }
}

@Composable
fun Blank(icon: ImageVector, text: String, action: String? = null, onAction: () -> Unit = {}) = Column(Modifier.fillMaxWidth().padding(24.dp), Arrangement.spacedBy(16.dp), Alignment.CenterHorizontally) {
    Icon(icon, null, Modifier.size(40.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
    Text(text, style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center)
    if (action != null) Button(onAction) { Text(action) }
}

// MARK: Questions

@Composable
fun Ask(title: String, text: String? = null, yes: String, serious: Boolean = false, close: () -> Unit, field: (@Composable () -> Unit)? = null, action: suspend () -> Unit) {
    if (LocalLocked.current) return
    val act = rememberActor()
    AlertDialog(
        close, title = { Text(title) },
        text = { Column(Modifier.verticalScroll(rememberScrollState()), Arrangement.spacedBy(12.dp)) { if (text != null) Text(text); field?.invoke() } },
        confirmButton = {
            TextButton({ act { try { action() } finally { close() } } }, enabled = !act.busy, colors = if (serious) ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error) else ButtonDefaults.textButtonColors()) { Text(yes) }
        },
        dismissButton = { TextButton(close) { Text("Cancel") } },
    )
}
@Composable
fun ProblemDialog(problem: Problem?, close: () -> Unit) {
    if (problem == null || LocalLocked.current) return
    AlertDialog(close, title = { Text(problem.title) }, text = { Text(problem.text) }, confirmButton = { TextButton(close) { Text("OK") } })
}

// MARK: Fields

@Composable
fun TextLine(title: String, value: String, note: String? = null, keyboard: KeyboardType = KeyboardType.Text, trailing: (@Composable () -> Unit)? = null, change: (String) -> Unit) = OutlinedTextField(
    value, change, Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp).testTag("field:$title"), label = { Text(title) }, supportingText = note?.let { { Text(it) } }, trailingIcon = trailing,
    keyboardOptions = KeyboardOptions(keyboardType = keyboard, autoCorrectEnabled = false), maxLines = 8,
)

/** The pickers of the system, which follow its settings for the clock and the calendar. */
@Composable
fun DateItem(title: String, value: LocalDate?, clear: (() -> Unit)? = null, change: (LocalDate) -> Unit) {
    val activity = LocalActivity.current
    Item(title, value?.let { Clock.day(it.toString()) } ?: "Choose", trailing = clear?.takeIf { value != null }?.let { { TextButton(it) { Text("Remove") } } }) {
        val at = value ?: LocalDate.now()
        if (activity != null) DatePickerDialog(activity, { _, y, m, d -> change(LocalDate.of(y, m + 1, d)) }, at.year, at.monthValue - 1, at.dayOfMonth).show()
    }
}
@Composable
fun TimeItem(title: String, value: LocalTime?, clear: (() -> Unit)? = null, change: (LocalTime) -> Unit) {
    val activity = LocalActivity.current
    Item(title, value?.let { Clock.time("2000-01-01T" + Clock.hour(it)) } ?: "Choose", trailing = clear?.let { { TextButton(it) { Text("Remove") } } }) {
        val at = value ?: LocalTime.now()
        if (activity != null) TimePickerDialog(activity, { _, h, m -> change(LocalTime.of(h, m)) }, at.hour, at.minute, DateFormat.is24HourFormat(activity)).show()
    }
}
@Composable
fun MomentItems(title: String, value: LocalDateTime?, clear: (() -> Unit)? = null, change: (LocalDateTime) -> Unit) {
    DateItem(title, value?.toLocalDate(), clear) { change(it.atTime(value?.toLocalTime() ?: LocalTime.now().withSecond(0).withNano(0))) }
    if (value != null) TimeItem("$title: time", value.toLocalTime()) { change(value.toLocalDate().atTime(it)) }
}
/** Off: now. */
@Composable
fun OtherTime(title: String, value: LocalDateTime?, change: (LocalDateTime?) -> Unit) {
    Toggle(title, value != null) { change(if (it) LocalDateTime.now().withSecond(0).withNano(0) else null) }
    if (value != null) MomentItems("When", value) { change(it) }
}
