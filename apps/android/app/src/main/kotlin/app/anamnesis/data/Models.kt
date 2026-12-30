package app.anamnesis.data

import java.time.LocalDate
import java.time.LocalDateTime
import java.time.LocalTime
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle
import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNamingStrategy
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/** Reads the answers of the core, which `hl --json` gives too. */
@OptIn(ExperimentalSerializationApi::class)
val answers = Json {
    ignoreUnknownKeys = true
    explicitNulls = false
    namingStrategy = JsonNamingStrategy.SnakeCase
}
inline fun <reified T> read(text: String): T = answers.decodeFromString(text)

@Serializable data class Member(val account: String, val role: String, val me: Boolean)
@Serializable data class Person(
    val id: String, val name: String, val color: String, val role: String? = null, val members: List<Member> = emptyList(),
    val pending: Boolean = false, val damaged: Boolean = false, val conflicts: Int = 0,
) {
    val canWrite get() = !pending && role != null && role != "viewer"
    val canEdit get() = !pending && (role == "owner" || role == "editor")
    val isOwner get() = role == "owner"
    fun canAdd(form: EntryForm) = canEdit || (canWrite && form.logger)
}
@Serializable data class Broken(val id: String, val why: String)
@Serializable data class People(val people: List<Person>, val broken: List<Broken>, val account: String, val names: Map<String, String>)

@Serializable data class Dose(val amount: String, val unit: String)
@Serializable data class SlotEntry(val id: String, val taken: Boolean, val dose: Dose? = null, val otherMedicine: String? = null, val at: String, val local: String)
@Serializable data class Slot(
    val id: String, val regimen: String, val medicine: String? = null, val medicineName: String? = null, val local: String,
    val doses: List<Dose>, val state: String, val entries: List<SlotEntry>, val regimenConflict: Boolean,
) {
    val isOpen get() = state == "upcoming" || state == "not_logged"
}
/** [state] is in words, and never "missed". */
@Serializable data class SlotRow(val slot: Slot, val state: String, val dose: String, val authors: List<String>, val amounts: List<String>)
@Serializable data class AsNeeded(val regimen: String, val medicine: String? = null, val medicineName: String? = null, val loggedToday: Int, val maxPerDay: String? = null)
@Serializable data class AsNeededRow(val dose: String, val plan: AsNeeded)
@Serializable data class PersonDay(val person: Person, val slots: List<SlotRow>, val asNeeded: List<AsNeededRow>)
@Serializable data class DayPlan(val date: String, val people: List<PersonDay>)
@Serializable data class SlotNow(val slot: Slot? = null, val dose: String = "", val authors: List<String> = emptyList(), val amounts: List<String> = emptyList())

@Serializable data class Moment(val instant: String, val local: String, val zone: String) {
    /** With the zone only if it is another one than here. */
    val here get() = Clock.moment(local) + if (zone == ZoneId.systemDefault().id) "" else " ($zone)"
}
@Serializable data class ShownField(val name: String, val value: String)
/** An entry in words. */
@Serializable data class Shown(
    val record: Entry, val title: String, val line: String, @SerialName("when") val whenText: String, val author: String,
    /** More than one while corrections contradict each other. */
    val fields: List<List<ShownField>>,
) {
    @Serializable data class Entry(
        val id: String, val type: String, val at: Moment, val collection: String, val corrected: Boolean = false, val retracted: Boolean = false,
        val setAside: Boolean? = null, val data: JsonElement = JsonNull,
    )
    val id get() = record.id
    val isPrivate get() = record.collection == "private"
    val isConflict get() = fields.size > 1
    /** With the zone only if it is another one than here. */
    val whenHere get() = if (record.at.zone == ZoneId.systemDefault().id) Clock.moment(record.at.local) else whenText
}
@Serializable data class RecordList(val records: List<Shown>, val more: Boolean)

@Serializable data class Medicines(val medicines: List<Shown>, val plans: List<Plan>) {
    @Serializable data class Words(val from: String, val until: String? = null, val dose: String, val schedule: String, val stopped: Boolean, val reason: String? = null)
    @Serializable data class Regimen(val id: String, val medicine: String? = null, val medicineName: String? = null, val start: String, val conflict: JsonElement? = null)
    @Serializable data class Plan(val current: Boolean, val now: Int? = null, val words: List<Words>, val plan: Regimen) {
        /** What counts today; for a plan that has not begun, what it begins with. */
        val today get() = now?.let(words::getOrNull) ?: words.firstOrNull()
        val next get() = words.getOrNull((now ?: 0) + 1)
    }
}
@Serializable data class AllergyList(val state: String, val headline: String, val records: List<Shown>)
@Serializable data class Appointments(val appointments: List<Item>) {
    @Serializable data class Item(val appointment: Entry, val starts: List<Moment>, val status: String)
    @Serializable data class Entry(val id: String, val data: Data)
    @Serializable data class Data(val purpose: String? = null, val clinician: Clinician? = null)
    @Serializable data class Clinician(val name: String? = null)
}
@Serializable data class OpenItems(val diagnoses: List<Shown>, val implants: List<Shown>, val symptoms: List<Shown>, val recommendations: List<Shown>)
@Serializable data class Conflicts(val conflicts: List<Item>) {
    @Serializable data class Item(val about: String, val choices: List<Shown>)
}
@Serializable data class History(val history: List<Shown>)
@Serializable data class CardLines(val name: String, val lines: List<Line>) {
    @Serializable data class Line(val section: String, val key: String, val text: String) { val id get() = section + key }
}
@Serializable data class Status(val server: String? = null, val unsent: Int, val problems: List<Trouble>, val backedUp: Boolean, val account: String) {
    @Serializable data class Trouble(val person: String? = null, val text: String)
}
@Serializable data class DeviceList(val devices: List<Device>) {
    @Serializable data class Device(val id: String, val kind: String, val label: String, val `this`: Boolean)
}
@Serializable data class AppList(val apps: List<App>) {
    @Serializable data class App(val id: String, val name: String, val write: Boolean, val collections: List<String>, val lastDay: String? = null)
}
/** What another app asks for. [name] is what it calls itself. */
@Serializable data class AppWish(val name: String, val write: Boolean, val collections: List<Part>) {
    @Serializable data class Part(val id: String, val title: String, val private: Boolean)
}
@Serializable data class DoseAlert(val graceMinutes: Int, val accounts: List<String>)
@Serializable data class AlertText(val person: String, val name: String, val color: String, val text: String)
/** [due]: the time has come within a day, and nothing is logged. */
@Serializable data class ReminderPlan(val reminders: List<Item>, val end: End? = null, val due: List<Item> = emptyList()) {
    @Serializable data class Item(val id: String, val person: String, val color: String, val instant: String, val shortText: String, val text: String)
    @Serializable data class End(val instant: String, val text: String)
}

/** The forms, made from the type table in the core. */
@Serializable data class Field(
    val name: String? = null, val label: String? = null, val kind: String, val required: Boolean = false, val choices: List<Choice> = emptyList(),
    val types: List<String> = emptyList(), val fields: List<Field> = emptyList(), val item: Field? = null, val min: Int = 0,
) {
    @Serializable data class Choice(val value: String, val label: String)
    val id get() = name ?: kind
    val title get() = label.orEmpty()
}
@Serializable data class EntryForm(val type: String, val title: String, val private: Boolean = false, val logger: Boolean = false, val fields: List<Field>)
@Serializable data class FormBook(val groups: List<Group> = emptyList(), val actions: List<EntryForm> = emptyList()) {
    @Serializable data class Group(val title: String, val forms: List<EntryForm>)
    fun form(type: String) = (groups.flatMap { it.forms } + actions).firstOrNull { it.type == type }
}

// The data of an entry, whose shape only its form knows. What a form does not know stays as it is.
val JsonElement?.string get() = (this as? JsonPrimitive)?.takeIf { it.isString }?.content
val JsonElement?.whole get() = (this as? JsonPrimitive)?.takeIf { !it.isString }?.content?.toIntOrNull()
val JsonElement?.items: List<JsonElement> get() = (this as? JsonArray).orEmpty()
operator fun JsonElement?.get(name: String): JsonElement? = (this as? JsonObject)?.get(name)
fun JsonElement?.with(name: String, value: JsonElement?): JsonObject {
    val all = (this as? JsonObject).orEmpty()
    return JsonObject(if (value == null) all - name else all + (name to value))
}
fun text(value: String) = JsonPrimitive(value)
/** Without lines that were added and never filled in. */
fun JsonElement.pruned(): JsonElement = when (this) {
    is JsonObject -> JsonObject(mapValues { it.value.pruned() }.filterValues { it != JsonNull && it != JsonObject(emptyMap()) })
    is JsonArray -> JsonArray(map { it.pruned() }.filter { it != text("") && it != JsonObject(emptyMap()) })
    else -> this
}

object Clock {
    private fun parse(local: String): LocalDateTime? = runCatching { LocalDateTime.parse(local.take(16)) }.getOrNull()
    fun time(local: String): String = parse(local)?.format(DateTimeFormatter.ofLocalizedTime(FormatStyle.SHORT)) ?: local
    fun moment(local: String): String = parse(local)?.format(DateTimeFormatter.ofLocalizedDateTime(FormatStyle.MEDIUM, FormatStyle.SHORT)) ?: local
    fun day(date: String): String = date(date)?.format(DateTimeFormatter.ofLocalizedDate(FormatStyle.MEDIUM)) ?: date
    fun date(text: String): LocalDate? = runCatching { LocalDate.parse(text) }.getOrNull()
    fun local(at: LocalDateTime): String = at.format(DateTimeFormatter.ofPattern("yyyy-MM-dd'T'HH:mm"))
    fun local(text: String): LocalDateTime? = parse(text)
    fun hour(at: LocalTime): String = at.format(DateTimeFormatter.ofPattern("HH:mm"))
    fun hour(text: String): LocalTime? = runCatching { LocalTime.parse(text) }.getOrNull()
    fun utc(at: LocalDateTime): String = at.atZone(ZoneId.systemDefault()).toInstant().toString()
}

/** The core writes without a capital and a full stop. */
fun String.asSentence() = if (isEmpty()) this else replaceFirstChar { it.uppercase() } + if (last() in ".!?…") "" else "."

/** What the chat answered, and the IDs of its new cards. */
@Serializable data class Said(val text: String, val cards: List<String>, val notKept: String? = null)
/** An entry that waits for a yes. */
@Serializable data class ChatCard(
    val id: String, val personName: String, val type: String, val title: String, val fields: List<ShownField>, val notes: List<String>, val private: Boolean,
    @SerialName("when") val whenText: String? = null, val data: JsonElement, val state: String,
)
@Serializable data class ChatCards(val cards: List<ChatCard>)
@Serializable data class SavedChat(val id: String, val began: String, val messages: List<Message>) {
    @Serializable data class Message(val id: String, val from: String, val text: String)
}
@Serializable data class SavedChats(val chats: List<SavedChat>)
