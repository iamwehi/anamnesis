package app.anamnesis.ui

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ArrowDropDown
import androidx.compose.material.icons.rounded.Edit
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import app.anamnesis.data.Clock
import app.anamnesis.data.Field
import app.anamnesis.data.Person
import app.anamnesis.data.RecordList
import app.anamnesis.data.Shown
import app.anamnesis.data.get
import app.anamnesis.data.items
import app.anamnesis.data.pruned
import app.anamnesis.data.read
import app.anamnesis.data.string
import app.anamnesis.data.text
import app.anamnesis.data.whole
import app.anamnesis.data.with
import java.time.DayOfWeek
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.LocalTime
import java.time.ZoneId
import java.time.format.TextStyle
import kotlinx.serialization.json.Json
import uniffi.hl_mobile.isUnclear
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/** Every form is made from the type table in the core. It edits the data as JSON, so what it does not know stays as it is. */
@Composable
fun FormPage(person: Person, route: Route.Form) {
    val model = LocalModel.current
    val nav = LocalNav.current
    val form = model.book.form(route.type)
    if (form == null) return Page("Entry", person = person) { Blank(Icons.Rounded.Edit, "This cannot be changed here") }
    var data by remember { mutableStateOf<JsonElement?>(null) }
    var time by remember { mutableStateOf<LocalDateTime?>(null) }
    var reason by remember { mutableStateOf("") }
    /** What the entry was when this page opened. */
    var seen by remember { mutableStateOf<JsonElement?>(null) }
    LaunchedEffect(Unit) {
        if (data != null) return@LaunchedEffect
        val linked = route.linked
        data = when {
            route.correcting != null -> model.orShow { load { exact(it.record(person.id, route.correcting))["record"]["data"] } }.also { seen = it }
            route.link != null && linked != null -> JsonObject(mapOf(route.link to text(linked)) + form.fields.filter { it.kind == "date" && it.required }.associate { it.id to text(LocalDate.now().toString()) })
            else -> JsonObject(emptyMap())
        }
    }
    Page(form.title, person = person) {
        val now = data ?: return@Page
        Group(note = "Only you and the people in this record can read it. It never appears in lists, on the emergency card or in the chat unless you ask for it.".takeIf { form.private }) {
            // What the page before has set already is not asked again.
            for (field in form.fields) if (route.correcting != null || field.id != route.link) FieldEditor(field, person, now[field.id]) { data = data.with(field.id, it) }
        }
        Group { if (route.correcting != null) TextLine("Why it changes (optional)", reason) { reason = it } else OtherTime("It was at another time", time) { time = it } }
        MainButton("Save for ${person.name}", "save") {
            val done = Json.encodeToString(JsonElement.serializer(), now.pruned())
            if (route.correcting != null) {
                val before = Json.encodeToString(JsonElement.serializer(), seen ?: return@MainButton)
                model.write { it.correct(person.id, route.correcting, before, done, reason.ifBlank { null }) }
                nav.finish()
            } else {
                val saved = read<Shown>(model.write { it.add(person.id, route.type, done, time?.let(Clock::utc), route.refs) })
                nav.saved(Route.Saved(person.id, saved.id, route.refs))
            }
        }
    }
}
/** With the exact names of the fields: for what goes back into the record. */
private fun exact(text: String): JsonElement = Json.parseToJsonElement(text)

@Composable
fun FieldEditor(field: Field, person: Person, value: JsonElement?, change: (JsonElement?) -> Unit) {
    val title = if (field.required || field.kind == "bool") field.title else "${field.title} (optional)"
    val now = value.string.orEmpty()
    fun set(new: String?) = change(if (new.isNullOrEmpty()) null else text(new))
    when (field.kind) {
        "text" -> TextLine(title, now) { set(it) }
        "unit" -> Suggested(title, now, units.map { it to it }) { set(it) }
        "open" -> Suggested(title, now, field.choices.map { it.value to it.label }) { set(it) }
        "decimal" -> NumberLine(title, now) { set(it) }
        "whole" -> TextLine(title, value.whole?.toString().orEmpty(), keyboard = KeyboardType.Number) { new -> change(new.toIntOrNull()?.let(::JsonPrimitive)) }
        "bool" -> Toggle(title, value == JsonPrimitive(true)) { change(JsonPrimitive(it)) }
        "choice" -> Choice(title, now, field.choices.map { it.value to it.label }, field.required) { set(it) }
        "date" -> {
            if (field.required) LaunchedEffect(Unit) { if (now.isEmpty()) set(LocalDate.now().toString()) }
            DateItem(title, Clock.date(now), { set(null) }.takeIf { !field.required }) { set(it.toString()) }
        }
        "time" -> TimeItem(title, Clock.hour(now), { set(null) }.takeIf { !field.required && now.isNotEmpty() }) { set(Clock.hour(it)) }
        // A stored moment has more than the local time. It stays whole unless it is changed here.
        "moment" -> {
            if (field.required) LaunchedEffect(Unit) { if (value == null) set(Clock.local(LocalDateTime.now())) }
            // It is the time on the clock where it was entered, and stays so.
            val zone = remember { value["zone"].string }.takeIf { it != ZoneId.systemDefault().id }
            MomentItems(if (zone == null) title else "$title, $zone", Clock.local(now.ifEmpty { value["local"].string.orEmpty() }), { set(null) }.takeIf { !field.required }) { set(Clock.local(it)) }
        }
        "partial_date" -> TextLine(title, now, "A year, a month or a day: 2019, 2019-04 or 2019-04-27") { set(it) }
        "record" -> RecordChoice(title, field, person, now) { set(it) }
        "group" -> {
            if (field.label != null) SmallHeading(title)
            Column(Modifier.padding(start = if (field.label == null) 0.dp else 12.dp)) {
                for (part in field.fields) FieldEditor(part, person, value[part.id]) { new ->
                    // An empty group was not filled in.
                    change(value.with(part.id, new).takeIf { it.isNotEmpty() })
                }
            }
        }
        "list" -> ListEditor(field, person, value, change)
        "schedule" -> ScheduleEditor(value, change)
    }
}
/** A decimal comma is what many people type. One that can also stand for a thousand stays, and the core refuses it. */
private fun number(text: String) = text.trim().let { if (isUnclear(it)) it.replace('.', ',') else it.replace(',', '.') }
@Composable
private fun NumberLine(title: String, value: String, change: (String) -> Unit) {
    val whole = value.filter { it.isDigit() }
    TextLine(title, value, if (isUnclear(value) && ',' in value) "This can mean two numbers. Write $whole, or ${value.replace(',', '.')}0 for the smaller one." else null, KeyboardType.Decimal) { change(number(it)) }
}
private val units = listOf("mg", "g", "µg", "mL", "IU", "%", "°C", "kg", "cm", "mmHg", "/min", "mmol/L", "mg/dL")
@Composable
private fun SmallHeading(text: String) = Text(text, Modifier.padding(start = 16.dp, top = 14.dp, bottom = 4.dp), style = MaterialTheme.typography.titleSmall)

@Composable
private fun Menu(open: Boolean, close: () -> Unit, choices: List<Pair<String, String>>, pick: (String) -> Unit) = DropdownMenu(open && !LocalLocked.current, close) {
    for ((value, label) in choices) DropdownMenuItem({ Text(label) }, { close(); pick(value) })
}
/** Suggestions, and any other word. */
@Composable
private fun Suggested(title: String, value: String, choices: List<Pair<String, String>>, change: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    TextLine(title, value, trailing = { IconButton({ open = true }) { Icon(Icons.Rounded.ArrowDropDown, "Suggestions for $title") }; Menu(open, { open = false }, choices, change) }, change = change)
}
@Composable
fun Choice(title: String, value: String, choices: List<Pair<String, String>>, required: Boolean, change: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        Item(title, choices.firstOrNull { it.first == value }?.second ?: if (required) "Choose" else "Not said", trailing = { Icon(Icons.Rounded.ArrowDropDown, null) }) { open = true }
        Menu(open, { open = false }, (if (required) emptyList() else listOf("" to "Not said")) + choices, change)
    }
}
@Composable
private fun RecordChoice(title: String, field: Field, person: Person, value: String, change: (String) -> Unit) {
    val model = LocalModel.current
    var list by remember { mutableStateOf<List<Shown>>(emptyList()) }
    LaunchedEffect(model.revision) {
        list = model.orShow { get<RecordList> { it.records(person.id, field.types, false, 500u) } }?.records.orEmpty()
        // With one there is nothing to choose.
        if (field.required && value.isEmpty() && list.size == 1) change(list[0].id)
    }
    Choice(title, value, list.map { it.id to it.line }, field.required, change)
}
@Composable
private fun ListEditor(field: Field, person: Person, value: JsonElement?, change: (JsonElement?) -> Unit) {
    val item = field.item ?: return
    val blank = if (item.kind == "group") JsonObject(emptyMap()) else text("")
    val all = value.items
    if (field.min > 0) LaunchedEffect(Unit) { if (all.isEmpty()) change(JsonArray(listOf(blank))) }
    SmallHeading(field.title)
    Column(Modifier.padding(start = 12.dp)) {
        all.forEachIndexed { i, one ->
            FieldEditor(item, person, one) { new -> change(JsonArray(all.toMutableList().also { it[i] = new ?: blank })) }
            if (all.size > field.min) SmallButton("Remove", serious = true, about = "${field.title} ${i + 1}") { change(all.filterIndexed { n, _ -> n != i }.takeIf { it.isNotEmpty() }?.let(::JsonArray)) }
        }
    }
    Item("Add one more", icon = Icons.Rounded.Add) { change(JsonArray(all + blank)) }
}

/** When a medicine is taken. The core turns it into slots. */
@Composable
fun ScheduleEditor(value: JsonElement?, change: (JsonElement?) -> Unit) {
    val base = value ?: JsonObject(mapOf("zone" to text(ZoneId.systemDefault().id), "follow" to text("zone"), "times" to JsonArray(emptyList())))
    val rule = value["rule"]
    val kind = rule["kind"].string.orEmpty()
    val times = value["times"].items
    fun at(hour: String) = JsonObject(mapOf("at" to text(hour)))
    fun rule(name: String, new: JsonElement?) = change(base.with("rule", rule.with(name, new)))
    fun times(new: List<JsonElement>) = change(base.with("times", JsonArray(new)))
    Choice("How often", kind, listOf("daily" to "Every day", "weekdays" to "On some weekdays", "every_n_days" to "Every few days", "as_needed" to "When needed"), true) { new ->
        val parts = when (new) {
            "weekdays" -> mapOf("days" to JsonArray(emptyList()))
            "every_n_days" -> mapOf("n" to JsonPrimitive(2), "anchor" to text(LocalDate.now().toString()))
            else -> emptyMap()
        }
        val next = if (new == "as_needed") emptyList() else times.ifEmpty { listOf(at("08:00")) }
        change(base.with("rule", JsonObject(mapOf("kind" to text(new)) + parts)).with("times", JsonArray(next)))
    }
    when (kind) {
        "weekdays" -> {
            val days = rule["days"].items.mapNotNull { it.whole }.toSet()
            val locale = LocalConfiguration.current.locales[0]
            for (day in DayOfWeek.entries) Toggle(day.getDisplayName(TextStyle.FULL_STANDALONE, locale), day.value in days) { on ->
                rule("days", JsonArray((if (on) days + day.value else days - day.value).sorted().map(::JsonPrimitive)))
            }
        }
        "every_n_days" -> {
            TextLine("Every how many days", rule["n"].whole?.toString().orEmpty(), keyboard = KeyboardType.Number) { new -> rule("n", new.toIntOrNull()?.let(::JsonPrimitive)) }
            DateItem("Counted from", Clock.date(rule["anchor"].string.orEmpty())) { rule("anchor", text(it.toString())) }
        }
        "as_needed" -> TextLine("At most so many a day, as prescribed (optional)", rule["max_per_day"].string.orEmpty(), keyboard = KeyboardType.Decimal) { new -> rule("max_per_day", number(new).takeIf { it.isNotEmpty() }?.let(::text)) }
    }
    if (kind.isEmpty() || kind == "as_needed") return
    times.forEachIndexed { i, one ->
        TimeItem("Time", Clock.hour(one["at"].string.orEmpty()) ?: LocalTime.of(8, 0), { times(times.filterIndexed { n, _ -> n != i }) }.takeIf { times.size > 1 }) { new ->
            times(times.toMutableList().also { it[i] = one.with("at", text(Clock.hour(new))) })
        }
    }
    Item("Add a time", icon = Icons.Rounded.Add) { times(times + at("20:00")) }
    Choice("When travelling", value["follow"].string.orEmpty(), listOf("zone" to "Keep the times of home", "traveller" to "Use the local time"), true) { change(base.with("follow", text(it))) }
}
