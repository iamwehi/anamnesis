package app.anamnesis.ui

import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Chat
import androidx.compose.material.icons.automirrored.rounded.Undo
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.AttachFile
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Delete
import androidx.compose.material.icons.rounded.Edit
import androidx.compose.material.icons.rounded.Event
import androidx.compose.material.icons.rounded.DocumentScanner
import androidx.compose.material.icons.rounded.FileOpen
import androidx.compose.material.icons.rounded.History
import androidx.compose.material.icons.rounded.Medication
import androidx.compose.material.icons.rounded.People
import androidx.compose.material.icons.rounded.PersonAdd
import androidx.compose.material.icons.rounded.PhotoCamera
import androidx.compose.material.icons.rounded.Share
import androidx.compose.material.icons.rounded.Spa
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import app.anamnesis.data.AllergyList
import app.anamnesis.data.Appointments
import app.anamnesis.data.Clock
import app.anamnesis.data.Conflicts
import app.anamnesis.data.DoseAlert
import app.anamnesis.data.History
import app.anamnesis.data.Medicines
import app.anamnesis.data.OpenItems
import app.anamnesis.data.Person
import app.anamnesis.data.Problem
import app.anamnesis.data.RecordList
import app.anamnesis.data.Shown
import app.anamnesis.data.asSentence
import app.anamnesis.data.read
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

@Composable
private fun Stack(content: @Composable () -> Unit) = Column(verticalArrangement = Arrangement.spacedBy(16.dp)) { content() }

@Composable
fun AddPerson() {
    val model = LocalModel.current
    var asks by remember { mutableStateOf(false) }
    var name by remember { mutableStateOf("") }
    Group { Item("Add a person", icon = Icons.Rounded.PersonAdd, tag = "add-person") { name = ""; asks = true } }
    if (asks) Ask("Who is it?", "The name is encrypted like everything else.", "Add", close = { asks = false }, field = { TextLine("Name", name) { name = it } }) { model.write { it.addPerson(name) } }
}

/** The person switcher: every record has its own page. */
@Composable
fun PeoplePage() {
    val model = LocalModel.current
    val nav = LocalNav.current
    Page("People", back = null) {
        val here = model.people.filter { !it.pending }
        if (here.isNotEmpty()) Group { here.forEachIndexed { i, person -> if (i > 0) Line(); PersonItem(person, "Shared, ${person.members.size} accounts".takeIf { person.members.size > 1 }) { nav.to(Route.Record(person.id)) } } }
        AddPerson()
    }
}

private data class Overview(val allergies: AllergyList, val open: OpenItems, val appointments: Appointments, val latest: RecordList)

@Composable
fun PersonPage(person: Person) {
    val nav = LocalNav.current
    Page(person.name, person = person, actions = { if (person.canWrite) IconButton({ nav.to(Route.LogKind(person.id)) }, Modifier.testTag("add")) { Icon(Icons.Rounded.Add, "Add") } }) {
        Loaded(person.id, { Overview(read(it.allergies(person.id)), read(it.openItems(person.id)), read(it.appointments(person.id)), read(it.records(person.id, emptyList(), false, 5u))) }) { (allergies, open, appointments, latest) ->
            Stack {
                if (person.conflicts > 0) Group { Item("${person.conflicts} entries contradict each other", icon = Icons.Rounded.Warning) { nav.to(Route.Conflicts(person.id)) } }
                Group {
                    Item("Allergies", if (allergies.state == "active") allergies.records.joinToString { it.line } else allergies.headline, icon = Icons.Rounded.Spa) { nav.to(Route.Allergies(person.id)) }
                    Line()
                    Item("Medicines", icon = Icons.Rounded.Medication) { nav.to(Route.Medicines(person.id)) }
                    Line()
                    val coming = appointments.appointments.count { it.status == "planned" }
                    Item("Appointments", "$coming planned".takeIf { coming > 0 }, icon = Icons.Rounded.Event) { nav.to(Route.Appointments(person.id)) }
                    Line()
                    Item("Timeline", icon = Icons.Rounded.History) { nav.to(Route.Timeline(person.id)) }
                    Line()
                    Item("Chat", icon = Icons.AutoMirrored.Rounded.Chat, tag = "chat") { nav.to(Route.Chat(person.id)) }
                }
                for ((title, list) in listOf("Symptoms that go on" to open.symptoms, "Diagnoses" to open.diagnoses, "Still to do" to open.recommendations, "Implants" to open.implants)) if (list.isNotEmpty()) Group(title) { Records(person, list, false) }
                if (latest.records.isNotEmpty()) Group("Latest entries") { Records(person, latest.records) }
                Group {
                    Item("Sharing", icon = Icons.Rounded.People) { nav.to(Route.Sharing(person.id)) }
                    Line()
                    Item("Export", icon = Icons.Rounded.Share) { nav.to(Route.Export(person.id)) }
                }
            }
        }
    }
}

@Composable
fun AllergiesPage(person: Person) {
    val model = LocalModel.current
    val nav = LocalNav.current
    var asks by remember { mutableStateOf(false) }
    Page("Allergies", person = person) {
        Loaded(person.id, { read<AllergyList>(it.allergies(person.id)) }) { list ->
            Stack {
                // Always one of three statements. An empty list would look like "none".
                Group(note = "Nobody has written down yet whether there are allergies. That does not mean that there are none.".takeIf { list.state == "not_recorded" }) {
                    Item(list.headline)
                    if (list.records.isNotEmpty()) Line()
                    Records(person, list.records, false)
                }
                if (person.canWrite) Group {
                    Item("Add an allergy", icon = Icons.Rounded.Add) { nav.to(Route.Form(person.id, "AllergyRecorded")) }
                    if (list.state == "not_recorded") { Line(); Item("There are no known allergies", icon = Icons.Rounded.Check) { asks = true } }
                }
            }
        }
    }
    if (asks) Ask("Write down for ${person.name} that no allergies are known?", yes = "No known allergies", close = { asks = false }) { model.write { it.add(person.id, "NoKnownAllergies", "{}", null, emptyList()) } }
}

@Composable
fun AppointmentsPage(person: Person) {
    val nav = LocalNav.current
    Page("Appointments", person = person) {
        Loaded(person.id, { read<Appointments>(it.appointments(person.id)) }) { all ->
            Stack {
                val (planned, before) = all.appointments.partition { it.status == "planned" }
                for ((title, list) in listOf("Planned" to planned, "Before" to before)) if (list.isNotEmpty()) Group(title) {
                    list.forEachIndexed { i, item ->
                        if (i > 0) Line()
                        Item(
                            item.starts.joinToString(" or ") { it.here },
                            listOfNotNull(
                                "Moved to different times on different devices".takeIf { item.starts.size > 1 },
                                listOfNotNull(item.appointment.data.clinician?.name, item.appointment.data.purpose).joinToString().ifEmpty { null },
                                item.status.replace('_', ' ').asSentence().takeIf { item.status != "planned" },
                            ).joinToString("\n"),
                        ) { nav.to(Route.Entry(person.id, item.appointment.id)) }
                    }
                }
                if (all.appointments.isEmpty()) Note("Nothing is planned.")
                if (person.canWrite) Group { Item("Add an appointment", icon = Icons.Rounded.Add) { nav.to(Route.Form(person.id, "AppointmentPlanned")) } }
            }
        }
    }
}

@Composable
fun TimelinePage(person: Person) {
    val model = LocalModel.current
    var type by remember { mutableStateOf("") }
    var private by remember { mutableStateOf(false) }
    var limit by remember { mutableStateOf(100u) }
    Page("Timeline", person = person) {
        Group {
            Choice("Kind", type, listOf("" to "Everything", "DoseTaken" to "Dose") + model.book.groups.flatMap { it.forms }.map { it.type to it.title }, true) { type = it }
            Toggle("Show private entries", private) { private = it }
        }
        Loaded(Triple(type, private, limit), { read<RecordList>(it.records(person.id, listOfNotNull(type.ifEmpty { null }), private, limit)) }) { list ->
            Stack {
                if (list.records.isEmpty()) Note("Nothing is written down here yet.") else Group { Records(person, list.records) }
                if (list.more) OtherButton("Show older entries") { limit += 200u }
            }
        }
    }
}

@Composable
fun EntryPage(person: Person, record: String) {
    val model = LocalModel.current
    val nav = LocalNav.current
    var asks by remember { mutableStateOf(false) }
    var reason by remember { mutableStateOf("") }
    Page("Entry", person = person) {
        Loaded(record, { read<Shown>(it.record(person.id, record)) to read<History>(it.history(person.id, record)).history }) { (shown, history) ->
            Stack {
                if (shown.isConflict) Group { Item("This was corrected in different ways. Choose what is right.", icon = Icons.Rounded.Warning) { nav.to(Route.Conflicts(person.id)) } }
                shown.fields.forEachIndexed { i, fields ->
                    Group(if (shown.isConflict) "Version ${i + 1}" else shown.title) {
                        if (fields.isEmpty()) Item(shown.line)
                        for (field in fields) Labelled(field.name, field.value)
                    }
                }
                Group { Labelled("When", shown.whenHere); Labelled("Written by", shown.author); if (shown.isPrivate) Item("Private") }
                if (shown.record.type == "AttachmentAdded") {
                    val reads = person.canWrite && !shown.record.retracted
                    Group(note = if (reads) "Its text is read on this phone. You see it before anything is sent to the chat." else null) {
                        Item("Open the file", icon = Icons.Rounded.FileOpen) { nav.to(Route.File(person.id, record)) }
                        if (reads) { Line(); Item("Suggest entries from it", icon = Icons.Rounded.DocumentScanner, tag = "read-document") { nav.to(Route.Chat(person.id, record)) } }
                    }
                }
                // What can follow an entry of this kind: a plan ends, a symptom is over, an appointment moves.
                if (person.canWrite && !shown.record.retracted) Group {
                    for (form in model.book.actions) {
                        val field = form.fields.firstOrNull { it.kind == "record" && it.required && it.types == listOf(shown.record.type) }
                        if (field != null && form.type != "DoseTaken") Item(form.title, icon = Icons.Rounded.Check) { nav.to(Route.Form(person.id, form.type, field.id, shown.id)) }
                    }
                    Item("Add a file", icon = Icons.Rounded.AttachFile) { nav.to(Route.Attach(person.id, record)) }
                    if (!shown.isConflict && model.book.form(shown.record.type) != null) Item("Correct", icon = Icons.Rounded.Edit, tag = "correct") { nav.to(Route.Form(person.id, shown.record.type, correcting = record)) }
                    Item("Entered by mistake", icon = Icons.AutoMirrored.Rounded.Undo, serious = true, tag = "retract") { asks = true }
                }
                if (history.size > 1) Group("History") { history.forEachIndexed { i, one -> if (i > 0) Line(); ShownItem(one) } }
            }
        }
    }
    if (asks) Ask("Mark this as entered by mistake?", "It no longer counts, but stays in the history.", "Mark as a mistake", serious = true, close = { asks = false }, field = { TextLine("Reason (optional)", reason) { reason = it } }) {
        model.write { it.retract(person.id, record, reason.ifBlank { null }) }
    }
}

/** Only in memory: nothing readable is written to the disk. */
@Composable
fun FilePage(person: Person, record: String) {
    val context = LocalContext.current
    Page("File", person = person) {
        Loaded(record, { it.file(person.id, record) }) { data ->
            var pages by remember { mutableStateOf<Pages?>(null) }
            LaunchedEffect(data) { pages = runCatching { pages(context, data, if (data.isPdf()) "application/pdf" else "image/*") }.getOrDefault(Pages(emptyList(), 0)) }
            val all = pages ?: return@Loaded
            if (all.shown.isEmpty()) Blank(Icons.Rounded.Delete, "This file cannot be shown here")
            else Stack {
                val missing = all.count - all.shown.size
                if (missing > 0) Item("Only the first ${all.shown.size} of ${all.count} pages are shown here", icon = Icons.Rounded.Warning, serious = true)
                all.shown.forEachIndexed { i, page -> ZoomablePage(page, "Page ${i + 1} of ${all.count}") }
            }
        }
    }
}
fun ByteArray.isPdf() = size > 5 && String(this, 0, 5, Charsets.ISO_8859_1) == "%PDF-"

class PickedFile(val name: String, val mediaType: String, val data: ByteArray)
const val MOST_BYTES = 25_000_000
/** Pictures are drawn again, which leaves out where and when they were taken. */
fun prepare(name: String, data: ByteArray): PickedFile {
    if (data.size > MOST_BYTES) throw Problem("The file is too large", "Files can have at most 25 MB.")
    if (data.isPdf()) return PickedFile(name, "application/pdf", data)
    val picture = cleanJpeg(data) ?: throw Problem("This kind of file does not work", "Choose a PDF or a picture.")
    return PickedFile(name.substringBeforeLast('.') + ".jpg", "image/jpeg", picture)
}

@Composable
fun AttachPage(person: Person, record: String?) {
    val model = LocalModel.current
    val nav = LocalNav.current
    val context = LocalContext.current
    val act = rememberActor()
    var file by remember { mutableStateOf<PickedFile?>(null) }
    var takes by remember { mutableStateOf(false) }
    fun open(uri: Uri) = act {
        file = withContext(Dispatchers.IO) {
            val name = context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) it.getString(0) else null } ?: "file"
            // One byte more than allowed is enough to refuse it.
            val data = context.contentResolver.openInputStream(uri)?.use { it.readNBytesUpTo(MOST_BYTES + 1) } ?: throw Problem("The file cannot be read", "Please choose another one.")
            prepare(name, data)
        }
    }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { if (it != null) open(it) }
    Page(if (record == null) "Add a document" else "Add a file", person = person) {
        if (takes) {
            val taker = remember { PhotoTaker() }
            WithCamera("The camera is needed to take a picture of a document.") { PhotoPreview(taker, Modifier.fillMaxWidth().aspectRatio(0.75f)) }
            MainButton("Take the picture") {
                val data = taker.take(ContextCompat.getMainExecutor(context))
                file = withContext(Dispatchers.IO) { prepare("scan.jpg", data) }
                takes = false
            }
            OtherButton("Back") { takes = false }
        } else {
            Group {
                Item("Choose a file", icon = Icons.Rounded.FileOpen) { pick.launch(arrayOf("application/pdf", "image/*")) }
                Line()
                Item("Take a picture", icon = Icons.Rounded.PhotoCamera) { takes = true }
            }
            file?.let { chosen ->
                Group { Labelled("File", chosen.name) }
                MainButton("Save for ${person.name}", "save") {
                    val saved = read<Shown>(model.write { it.attach(person.id, chosen.name, chosen.mediaType, chosen.data, record) })
                    if (record == null) nav.attached(Route.Entry(person.id, saved.id)) else nav.back()
                }
            }
        }
    }
}
private fun java.io.InputStream.readNBytesUpTo(most: Int): ByteArray {
    val out = java.io.ByteArrayOutputStream()
    val part = ByteArray(64 * 1024)
    while (out.size() < most) { val n = read(part, 0, minOf(part.size, most - out.size())); if (n < 0) break; out.write(part, 0, n) }
    return out.toByteArray()
}

@Composable
fun ConflictsPage(person: Person) {
    val model = LocalModel.current
    Page("Contradictions", person = person) {
        Loaded(person.id, { read<Conflicts>(it.conflicts(person.id)) }) { all ->
            Stack {
                if (all.conflicts.isEmpty()) Note("Nothing contradicts itself.")
                for (conflict in all.conflicts) Group(note = "They were written on different devices at the same time. We do not choose for you.") {
                    val ids = conflict.choices.map { it.id }
                    for (choice in conflict.choices) {
                        ShownItem(choice)
                        Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp), Arrangement.SpaceBetween) {
                            Note("Written by ${choice.author}")
                            if (person.canEdit) SmallButton("This one is right", about = choice.line) { model.write { it.resolve(person.id, ids, listOf(choice.id)) } }
                        }
                        Line()
                    }
                    if (person.canEdit) SmallButton("All of them are right") { model.write { it.resolve(person.id, ids, ids) } }
                }
            }
        }
    }
}

@Composable
fun ExportPage(person: Person) {
    val model = LocalModel.current
    val context = LocalContext.current
    val act = rememberActor()
    var format by remember { mutableStateOf("json") }
    var private by remember { mutableStateOf(false) }
    var asks by remember { mutableStateOf(false) }
    val save = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/json")) { to ->
        if (to != null) act { val text = model.load { it.export(person.id, format, private && format == "json") }; writeTo(context, to, text.toByteArray()) }
    }
    Page("Export", person = person) {
        Group {
            Choice("Format", format, listOf("json" to "Everything (JSON)", "fhir" to "For clinics (FHIR R4)"), true) { format = it }
            if (format == "json") Toggle("With private entries", private) { private = it }
        }
        MainButton("Export") { asks = true }
        Note("The file is not encrypted. Whoever gets it can read it.")
    }
    if (asks) Ask("Make a readable file with the record of ${person.name}?", "Anyone who gets the file can read it.", "Export without encryption", close = { asks = false }) { save.launch("record.json") }
}
suspend fun writeTo(context: android.content.Context, to: Uri, data: ByteArray) = withContext(Dispatchers.IO) {
    context.contentResolver.openOutputStream(to, "wt")?.use { it.write(data) } ?: throw Problem("The file could not be written", "Please choose another place.")
}

@Composable
fun MedicinesPage(person: Person) {
    val nav = LocalNav.current
    Page("Medicines", person = person) {
        Loaded(person.id, { read<Medicines>(it.medicines(person.id)) }) { all ->
            Stack {
                val (now, before) = all.plans.partition { it.current }
                Group("Taken now") { Plans(person, now); if (now.isEmpty()) Item("No plan is written down.") }
                if (before.isNotEmpty()) Group("Before") { Plans(person, before) }
                val planned = all.plans.mapNotNull { it.plan.medicine }.toSet()
                val rest = all.medicines.filter { it.id !in planned }
                if (rest.isNotEmpty()) Group("Without a plan") { Records(person, rest, false) }
                if (person.canWrite) Group {
                    Item("Add a medicine", icon = Icons.Rounded.Add, tag = "add-medicine") { nav.to(Route.Form(person.id, "MedicineDefined")) }
                    if (all.medicines.isNotEmpty()) { Line(); Item("Start a plan", icon = Icons.Rounded.Event) { nav.to(Route.Form(person.id, "RegimenStarted")) } }
                }
            }
        }
    }
}
@Composable
private fun Plans(person: Person, list: List<Medicines.Plan>) {
    val nav = LocalNav.current
    list.forEachIndexed { i, one ->
        if (i > 0) Line()
        val words = one.today
        val next = one.next?.let { "\nFrom ${Clock.day(it.from)}: " + if (it.stopped) "stopped" else it.dose }.orEmpty()
        Item(one.plan.medicineName ?: "Unknown medicine", when { one.plan.conflict != null -> "The plans contradict each other"; words == null -> null; words.stopped -> "Stopped on ${Clock.day(words.from)}"; else -> (if (one.now == null) "From ${Clock.day(words.from)}: " else "") + "${words.dose}, ${words.schedule}$next" }) { nav.to(Route.Plan(person.id, one.plan.id)) }
    }
}

@Composable
fun PlanPage(person: Person, plan: String) {
    val model = LocalModel.current
    val nav = LocalNav.current
    Page("Plan", person = person) {
        Loaded(plan, { read<Medicines>(it.medicines(person.id)).plans.filter { one -> one.plan.id == plan } to read<DoseAlert?>(it.alert(person.id, plan)) }) { (found, alert) ->
            val one = found.firstOrNull() ?: return@Loaded Note("This plan is gone.")
            Stack {
                if (one.plan.conflict != null) Group { Item("The plans contradict each other. Choose what is right.", icon = Icons.Rounded.Warning) { nav.to(Route.Conflicts(person.id)) } }
                for (words in one.words.reversed()) Group(one.plan.medicineName ?: "Unknown medicine") {
                    Labelled("From", Clock.day(words.from))
                    if (words.stopped) Item("Stopped") else {
                        Labelled("Dose", words.dose)
                        Labelled("When", words.schedule)
                        words.until?.let { Labelled("Last day", Clock.day(it)) }
                    }
                    words.reason?.let { Labelled("Reason", it) }
                }
                if (person.canWrite && one.current) Group {
                    Item("Change the dose or the times", icon = Icons.Rounded.Edit) { nav.to(Route.Form(person.id, "RegimenChanged", "regimen", plan)) }
                    Line()
                    Item("End this plan", icon = Icons.Rounded.Check) { nav.to(Route.Form(person.id, "RegimenStopped", "regimen", plan)) }
                }
                if (person.members.size > 1 && model.status?.server != null && one.current) Alerts(person, plan, alert)
                Group { Item("The entry itself") { nav.to(Route.Entry(person.id, plan)) } }
            }
        }
    }
}
/** "Tell us if this is not logged in time." Off unless someone turns it on for this plan. */
@Composable
private fun Alerts(person: Person, plan: String, alert: DoseAlert?) {
    val model = LocalModel.current
    val act = rememberActor()
    val accounts = alert?.accounts.orEmpty().toSet()
    val minutes = alert?.graceMinutes ?: 60
    fun save(minutes: Int, accounts: Set<String>) = act { model.write { it.setAlert(person.id, plan, minutes.toUInt(), accounts.sorted()) } }
    Group("Tell them when a dose is not logged", "It can also mean that the phone of ${person.name} is offline. Our server learns only that some reminder of yours was due, not whose or for what.") {
        for (member in person.members) Toggle(
            if (member.me) "Me" else model.name(member.account), member.account in accounts,
            "This phone cannot receive these alerts yet.".takeIf { member.me && model.pushToken == null },
            enabled = !act.busy && (!member.me || model.pushToken != null || member.account in accounts),
        ) { on -> save(minutes, if (on) accounts + member.account else accounts - member.account) }
        if (accounts.isNotEmpty()) Choice("How long after the time", "$minutes", listOf(5, 15, 30, 60, 120, 240, 480, 720).plus(minutes).distinct().sorted().map { "$it" to "$it minutes" }, true) { save(it.toInt(), accounts) }
    }
}
