package app.anamnesis.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Chat
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowLeft
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.CloudOff
import androidx.compose.material.icons.rounded.DocumentScanner
import androidx.compose.material.icons.rounded.Error
import androidx.compose.material.icons.rounded.Exposure
import androidx.compose.material.icons.rounded.NotificationsOff
import androidx.compose.material.icons.rounded.PanTool
import androidx.compose.material.icons.rounded.PersonAdd
import androidx.compose.material.icons.rounded.RadioButtonUnchecked
import androidx.compose.material.icons.rounded.RemoveCircle
import androidx.compose.material.icons.rounded.Repeat
import androidx.compose.material.icons.rounded.Save
import androidx.compose.material.icons.rounded.Schedule
import androidx.compose.material.icons.rounded.Shield
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import app.anamnesis.AppModel
import app.anamnesis.data.AsNeeded
import app.anamnesis.data.Clock
import app.anamnesis.data.DayPlan
import app.anamnesis.data.Medicines
import app.anamnesis.data.Person
import app.anamnesis.data.Problem
import app.anamnesis.data.SlotNow
import app.anamnesis.data.SlotRow
import app.anamnesis.data.asSentence
import app.anamnesis.data.read
import java.time.LocalDate
import java.time.LocalDateTime
import uniffi.hl_mobile.Health

/** The doses of everybody, and what needs attention. */
@Composable
fun TodayPage() {
    val model = LocalModel.current
    val nav = LocalNav.current
    var day by remember { mutableStateOf<LocalDate?>(null) }
    fun move(days: Long) { day = (day ?: LocalDate.now()).plusDays(days).takeIf { it != LocalDate.now() } }
    Page(day?.let { Clock.day(it.toString()) } ?: "Today", back = null, actions = {
        if (day != null) TextButton({ day = null }) { Text("Today") }
        IconButton({ move(-1) }) { Icon(Icons.AutoMirrored.Rounded.KeyboardArrowLeft, "Day before") }
        IconButton({ move(1) }) { Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, "Day after") }
        IconButton({ nav.to(Route.LogPerson) }, Modifier.testTag("log"), enabled = model.writable.isNotEmpty()) { Icon(Icons.Rounded.Add, "Log") }
    }) {
        Starts()
        Notices()
        Loaded(day, { read<DayPlan>(it.day(day?.toString())) }) { plan ->
            Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
                for (one in plan.people) Group {
                    PersonItem(one.person) { nav.to(Route.Record(one.person.id)) }
                    for (row in one.slots) {
                        Line()
                        Item(
                            "${Clock.time(row.slot.local)}  ${row.slot.medicineName ?: "Unknown medicine"}",
                            listOfNotNull(row.dose.ifEmpty { null }, "The plans contradict each other".takeIf { row.slot.regimenConflict }, row.state.replaceFirstChar { it.uppercase() }).joinToString("\n"),
                            icon = symbol(row.slot.state), enabled = one.person.canWrite || row.slot.entries.isNotEmpty(),
                        ) { nav.to(Route.SlotOf(one.person.id, row.slot.id, plan.date)) }
                    }
                    for (row in one.asNeeded) {
                        Line()
                        Item(row.plan.medicineName ?: "Unknown medicine", "When needed: ${row.dose}\n${counted(row.plan, plan.date.takeIf { day != null })}", icon = Icons.Rounded.PanTool, enabled = one.person.canWrite && row.plan.medicine != null) {
                            nav.to(Route.Take(one.person.id, row.plan.medicine.orEmpty(), row.plan.regimen))
                        }
                    }
                    if (one.slots.isEmpty() && one.asNeeded.isEmpty()) { Line(); Item("No doses are planned.") }
                }
                if (plan.people.isEmpty()) { Blank(Icons.Rounded.PersonAdd, "Who is this record for? Add yourself or someone you care for."); AddPerson() }
            }
        }
    }
}
/** What begins with one tap. With large text the buttons stand below each other. */
@Composable
private fun Starts() {
    val model = LocalModel.current
    val nav = LocalNav.current
    val people = model.people.filter { !it.pending }
    if (people.isEmpty()) return
    // With one person there is nobody to confuse them with.
    FlowRow(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp)) {
        Start("Ask", Icons.AutoMirrored.Rounded.Chat, "ask") { nav.to(people.singleOrNull()?.let { Route.Chat(it.id) } ?: Route.PickPerson(document = false)) }
        if (model.writable.isNotEmpty()) Start("Scan a document", Icons.Rounded.DocumentScanner, "scan") { nav.to(model.writable.singleOrNull()?.let { Route.Attach(it.id) } ?: Route.PickPerson(document = true)) }
    }
}
@Composable
private fun Start(title: String, icon: ImageVector, tag: String, go: () -> Unit) = FilledTonalButton(go, Modifier.testTag(tag)) {
    Icon(icon, null, Modifier.padding(end = 8.dp))
    Text(title)
}
/** Two numbers next to each other, and no conclusion. */
private fun counted(plan: AsNeeded, day: String? = null) = "Logged ${day?.let { "on " + Clock.day(it) } ?: "today"}: ${plan.loggedToday}" + plan.maxPerDay?.let { ". Prescribed at most: $it a day" }.orEmpty()
/** Always a symbol and words, never only a colour. */
private fun symbol(state: String): ImageVector = when (state) {
    "taken" -> Icons.Rounded.CheckCircle
    "skipped" -> Icons.Rounded.RemoveCircle
    "upcoming" -> Icons.Rounded.Schedule
    "logged_twice" -> Icons.Rounded.Exposure
    "conflict" -> Icons.Rounded.Warning
    else -> Icons.Rounded.RadioButtonUnchecked
}

@Composable
private fun Notices() {
    val model = LocalModel.current
    val nav = LocalNav.current
    val outside = LocalOutside.current
    for (person in model.people.filter { it.pending }) Group {
        Item("Someone wants to share a record with you.", "Everyone in it can see who the others are and who wrote what.")
        Row(Modifier.fillMaxWidth().padding(8.dp), Arrangement.End) {
            SmallButton("Refuse", serious = true, about = "the shared record") { model.write { it.leave(person.id) } }
            SmallButton("Accept", about = "the shared record") { model.write { it.accept(person.id) } }
        }
    }
    val rows = buildList<@Composable () -> Unit> {
        for (one in model.status?.problems.orEmpty()) add { Item(listOfNotNull(one.person?.let(model::person)?.name, one.text).joinToString(": ").asSentence(), icon = Icons.Rounded.Shield, serious = true) }
        for (one in model.broken) add { Item(one.why.asSentence(), icon = Icons.Rounded.Error, serious = true) }
        for (person in model.people.filter { it.conflicts > 0 }) add { Item("${person.name}: ${person.conflicts} entries contradict each other", "Choose what is right", icon = Icons.Rounded.Warning) { nav.to(Route.Conflicts(person.id)) } }
        for (person in model.people.filter { it.damaged }) add { Item("${person.name}: part of the record is damaged, so something may be missing here.", icon = Icons.Rounded.Error, serious = true) }
        val status = model.status
        val why = model.syncProblem
        // Someone else may have logged a dose that is still "not logged" here.
        if (status?.server != null && why != null) add { Item("What others wrote may be missing here" + if (status.unsent > 0) ", and ${status.unsent} changes are only on this phone" else "", why.text, icon = Icons.Rounded.CloudOff) }
        if (model.remindersFail) add { Item("Reminders could not be planned", "This phone may not remind you. Open the app again, or restart the phone.", icon = Icons.Rounded.NotificationsOff, serious = true) }
        if (status?.backedUp == false && model.people.isNotEmpty()) add { Item("Not backed up", "If you lose this phone, the records are gone.", icon = Icons.Rounded.Save) { nav.to(Route.Backup) } }
        if (model.people.isNotEmpty() && !outside.mayNotify()) add { Item("Reminders are off", "This phone cannot remind you until you allow notifications.", icon = Icons.Rounded.NotificationsOff) { nav.to(Route.Reminders) } }
        else if (model.people.isNotEmpty() && !outside.mayBeExact()) add { Item("Reminders can come late", "Android may delay them by some minutes until you allow exact alarms.", icon = Icons.Rounded.Schedule) { nav.to(Route.Reminders) } }
    }
    if (rows.isNotEmpty()) Group { rows.forEachIndexed { i, row -> if (i > 0) Line(); row() } }
}

/** One dose: what is logged already, then what to add. */
@Composable
fun SlotPage(person: Person, slot: String, date: String) {
    val model = LocalModel.current
    val nav = LocalNav.current
    var skips by remember { mutableStateOf(false) }
    var differs by remember { mutableStateOf(false) }
    var amount by remember { mutableStateOf("") }
    var time by remember { mutableStateOf<LocalDateTime?>(null) }
    var reason by remember { mutableStateOf("") }
    Page("Dose", person = person) {
        Loaded(slot, { health -> read<SlotNow>(health.slot(person.id, slot)) to planned(health, person, slot, date) }) { (now, row) ->
            val current = now.slot ?: row?.slot
            val dose = if (now.slot != null) now.dose else row?.dose.orEmpty()
            if (current == null) Blank(Icons.Rounded.Repeat, "This dose is no longer planned")
            else Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
                Group {
                    Labelled("Medicine", current.medicineName ?: "Unknown medicine")
                    Labelled("Planned", Clock.moment(current.local))
                    if (dose.isNotEmpty()) Labelled("Dose", dose)
                }
                if (current.entries.isNotEmpty()) Group("Logged already") {
                    current.entries.forEachIndexed { i, entry ->
                        val what = if (entry.taken) "Taken" + now.amounts.getOrElse(i) { "" }.let { if (it.isEmpty()) "" else ": $it" } else "Skipped"
                        Item(what, listOfNotNull(entry.otherMedicine?.let { "Another medicine: $it" }, Clock.moment(entry.local) + " · " + now.authors.getOrElse(i) { "" }).joinToString("\n")) { nav.to(Route.Entry(person.id, entry.id)) }
                    }
                }
                // The entries on this screen go along. If there are more by now, the core refuses, and the screen shows them.
                val known = current.entries.map { it.id }
                if (person.canWrite && !skips) {
                    Group {
                        Toggle("Another amount than planned", differs) { differs = it }
                        if (differs) TextLine("Such as 25 mg", amount) { amount = it }
                        OtherTime("Taken at another time", time) { time = it }
                    }
                    MainButton(if (known.isEmpty()) "Taken" else "Log one more dose", "take") {
                        val medicine = current.medicine ?: throw Problem("Unknown medicine", "This plan points to a medicine that is not here yet.")
                        if (differs && amount.isBlank()) throw Problem("Write the amount", "Or turn off “Another amount than planned”.")
                        model.send { it.take(person.id, medicine, slot, amount.takeIf { differs }, dose.ifEmpty { null }, time?.let(Clock::utc), null, known) }
                        nav.back()
                    }
                    OtherButton("Not taken") { skips = true }
                } else if (person.canWrite) {
                    Group { TextLine("Reason (optional)", reason) { reason = it } }
                    MainButton("Save as skipped") { model.send { it.skip(person.id, slot, reason.ifBlank { null }, known) }; nav.back() }
                    OtherButton("Back") { skips = false }
                }
            }
        }
    }
}
private fun planned(health: Health, person: Person, slot: String, date: String): SlotRow? = read<DayPlan>(health.day(date)).people.firstOrNull { it.person.id == person.id }?.slots?.firstOrNull { it.slot.id == slot }
/** When someone else was faster, the core refuses. Then the page has to show what they wrote. */
private suspend fun AppModel.send(work: (Health) -> Unit) = try { write(work) } catch (e: Exception) { refresh(); throw e }

/** A dose without a slot. */
@Composable
fun TakePage(person: Person, medicine: String, regimen: String?) {
    val model = LocalModel.current
    val nav = LocalNav.current
    var amount by remember { mutableStateOf("") }
    var time by remember { mutableStateOf<LocalDateTime?>(null) }
    var note by remember { mutableStateOf("") }
    Page("Dose", person = person) {
        Loaded(medicine, { health ->
            val name = read<Medicines>(health.medicines(person.id)).medicines.firstOrNull { it.id == medicine }?.line
            name.orEmpty() to read<DayPlan>(health.day(null)).people.firstOrNull { it.person.id == person.id }?.asNeeded?.firstOrNull { if (regimen == null) it.plan.medicine == medicine else it.plan.regimen == regimen }
        }) { (name, row) ->
            val dose = row?.dose.orEmpty()
            Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
                Group {
                    Labelled("Medicine", row?.plan?.medicineName ?: name.ifEmpty { "Unknown medicine" })
                    if (row != null) Item(counted(row.plan))
                    TextLine(if (dose.isEmpty()) "Amount, such as 25 mg" else "Amount: $dose, or type another", amount) { amount = it }
                    OtherTime("Taken at another time", time) { time = it }
                    TextLine("Note (optional)", note) { note = it }
                }
                MainButton("Taken", "take") {
                    model.write { it.take(person.id, medicine, null, amount.ifBlank { null }, dose.ifEmpty { null }, time?.let(Clock::utc), note.ifBlank { null }, emptyList()) }
                    nav.finish()
                }
            }
        }
    }
}
