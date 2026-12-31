package app.anamnesis.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.NoteAdd
import androidx.compose.material.icons.automirrored.rounded.Assignment
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Edit
import androidx.compose.material.icons.rounded.Event
import androidx.compose.material.icons.rounded.HealthAndSafety
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.Medication
import androidx.compose.material.icons.rounded.MonitorHeart
import androidx.compose.material.icons.rounded.Phone
import androidx.compose.material.icons.rounded.Science
import androidx.compose.material.icons.rounded.Sick
import androidx.compose.material.icons.rounded.Vaccines
import androidx.compose.runtime.Composable
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.foundation.layout.Box
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import app.anamnesis.data.Clock
import app.anamnesis.data.DayPlan
import app.anamnesis.data.Medicines
import app.anamnesis.data.Person
import app.anamnesis.data.Shown
import app.anamnesis.data.read

/** First whose record, then what. Nothing is chosen in advance, not even the person of last time. */
@Composable
fun LogPersonPage() {
    val model = LocalModel.current
    val nav = LocalNav.current
    // With one person there is nobody to confuse them with.
    val only = model.writable.singleOrNull()
    if (only != null) LogKindPage(only)
    else Page("For whom?") { Group { model.writable.forEachIndexed { i, person -> if (i > 0) Line(); PersonItem(person) { nav.to(Route.LogKind(person.id)) } } } }
}

/** Whose record, before a page that belongs to one person. Nobody is chosen in advance. */
@Composable
fun PickPersonPage(document: Boolean) {
    val model = LocalModel.current
    val nav = LocalNav.current
    val people = if (document) model.writable else model.people.filter { !it.pending }
    Page("For whom?") { Group { people.forEachIndexed { i, person -> if (i > 0) Line(); PersonItem(person) { nav.picked(if (document) Route.Attach(person.id) else Route.Chat(person.id)) } } } }
}

fun symbolOf(type: String) = when (type) {
    "SymptomObserved" -> Icons.Rounded.Sick
    "MeasurementRecorded" -> Icons.Rounded.MonitorHeart
    "VisitResultRecorded" -> Icons.Rounded.HealthAndSafety
    "AppointmentPlanned" -> Icons.Rounded.Event
    "TestResultRecorded", "TestOrdered" -> Icons.Rounded.Science
    "DiagnosisRecorded", "RecommendationRecorded" -> Icons.AutoMirrored.Rounded.Assignment
    "MedicineDefined", "RegimenStarted", "SupplyUpdated" -> Icons.Rounded.Medication
    "VaccinationRecorded" -> Icons.Rounded.Vaccines
    "PrivateRecordAdded" -> Icons.Rounded.Lock
    "NoteAdded" -> Icons.AutoMirrored.Rounded.NoteAdd
    "ContactRecorded" -> Icons.Rounded.Phone
    else -> Icons.Rounded.Edit
}
private val first = listOf("SymptomObserved", "MeasurementRecorded", "VisitResultRecorded", "NoteAdded")

@Composable
fun LogKindPage(person: Person) {
    val model = LocalModel.current
    val nav = LocalNav.current
    Page("What happened?", person = person) {
        Group {
            Item("Dose", icon = Icons.Rounded.Medication) { nav.to(Route.LogDose(person.id)) }
            for (form in first.mapNotNull(model.book::form).filter(person::canAdd)) { Line(); Item(form.title, icon = symbolOf(form.type), tag = form.type) { nav.to(Route.Form(person.id, form.type)) } }
        }
        for (group in model.book.groups) {
            val rest = group.forms.filter { it.type !in first && person.canAdd(it) }
            if (rest.isNotEmpty()) Group(group.title) { rest.forEachIndexed { i, form -> if (i > 0) Line(); Item(form.title, icon = symbolOf(form.type), tag = form.type) { nav.to(Route.Form(person.id, form.type)) } } }
        }
    }
}

/** The medicines of one person. A dose that is planned for now is logged for its slot. */
@Composable
fun LogDosePage(person: Person) {
    val nav = LocalNav.current
    Page("Dose", person = person) {
        Loaded(Unit, { read<DayPlan>(it.day(null)) to read<Medicines>(it.medicines(person.id)) }) { (day, all) ->
            Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
                val open = day.people.firstOrNull { it.person.id == person.id }?.slots.orEmpty().filter { it.slot.isOpen }
                if (open.isNotEmpty()) Group("Planned today") {
                    open.forEachIndexed { i, row -> if (i > 0) Line(); Item("${Clock.time(row.slot.local)}  ${row.slot.medicineName.orEmpty()}", row.dose) { nav.finish(); nav.to(Route.SlotOf(person.id, row.slot.id, day.date)) } }
                }
                Group("One time") {
                    all.medicines.forEachIndexed { i, one -> if (i > 0) Line(); Item(one.line) { nav.to(Route.Take(person.id, one.id)) } }
                    if (all.medicines.isEmpty()) Item("Add the medicine first.")
                }
            }
        }
    }
}

/** What was saved and for whom, and what usually comes next. */
@Composable
fun SavedPage(person: Person, route: Route.Saved) {
    val model = LocalModel.current
    val nav = LocalNav.current
    Page("Saved", back = null, person = person) {
        Loaded(route.record, { read<Shown>(it.record(person.id, route.record)) }) { shown ->
            val type = shown.record.type
            val visit = if (type == "VisitResultRecorded") listOf(shown.id) else route.refs
            // A visit leads to separate entries: what was tested, found, advised. Each of them leads back to the rest of the visit.
            val more = when {
                type == "MedicineDefined" -> listOf("RegimenStarted")
                visit.isNotEmpty() -> listOf("TestResultRecorded", "DiagnosisRecorded", "RecommendationRecorded", "TestOrdered", "MedicineDefined", "AppointmentPlanned")
                else -> emptyList()
            }
            Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
                Group {
                    Box(Modifier.semantics { liveRegion = LiveRegionMode.Polite }) { Item("Saved", icon = Icons.Rounded.CheckCircle) }
                    Line()
                    ShownItem(shown)
                }
                if (more.isNotEmpty()) Group(if (type == "MedicineDefined") "When is it taken?" else "What else came out of the visit?") {
                    more.mapNotNull(model.book::form).forEachIndexed { i, form ->
                        if (i > 0) Line()
                        Item(form.title, icon = symbolOf(form.type)) { nav.to(if (type == "MedicineDefined") Route.Form(person.id, form.type, "medicine", shown.id, refs = visit) else Route.Form(person.id, form.type, refs = visit)) }
                    }
                }
                MainButton("Done", "done") { nav.finish() }
            }
        }
    }
}
