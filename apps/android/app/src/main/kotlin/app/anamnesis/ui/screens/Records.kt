package app.anamnesis.ui.screens

import app.anamnesis.data.Daily
import app.anamnesis.data.daily
import app.anamnesis.data.isImportedWeight
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.material.icons.rounded.ExpandMore
import app.anamnesis.ui.Nav
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.R
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.id
import app.anamnesis.data.kind
import app.anamnesis.data.names
import app.anamnesis.data.newestFirst
import app.anamnesis.data.ownDraft
import app.anamnesis.data.save
import app.anamnesis.text.Format
import app.anamnesis.text.label
import app.anamnesis.text.noneKnown
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.ScreenModel
import app.anamnesis.ui.kit.Blank
import app.anamnesis.ui.kit.Chips
import app.anamnesis.ui.kit.Item
import app.anamnesis.ui.kit.ListPage
import app.anamnesis.ui.kit.MainAction
import app.anamnesis.ui.kit.OtherButton
import app.anamnesis.ui.kit.SectionTitle
import app.anamnesis.ui.kit.TextInput
import java.time.Instant
import java.time.LocalDate
import uniffi.anamnesis_core.*

/** The headings of the Records tab. Every kind that a person can add belongs to exactly one. */
enum class Group(val title: Int, val icon: ImageVector, vararg kinds: RecordKind) {
    MEDICINES(R.string.group_medicines, Icons.Rounded.Medication, RecordKind.COURSE),
    CONDITIONS(R.string.kinds_condition, Icons.Rounded.MonitorHeart, RecordKind.CONDITION),
    ALLERGIES(R.string.group_allergies, Icons.Rounded.Warning, RecordKind.ALLERGY),
    RESULTS(R.string.kinds_lab_result, Icons.Rounded.Science, RecordKind.LAB_RESULT, RecordKind.MEASUREMENT, RecordKind.IMAGING),
    VISITS(R.string.group_visits, Icons.Rounded.Event, RecordKind.APPOINTMENT, RecordKind.VISIT, RecordKind.RECOMMENDATION, RecordKind.PROCEDURE),
    VACCINATIONS(R.string.kinds_vaccination, Icons.Rounded.Vaccines, RecordKind.VACCINATION),
    SYMPTOMS(R.string.group_symptoms, Icons.Rounded.SentimentDissatisfied, RecordKind.SYMPTOM),
    DOCUMENTS(R.string.kinds_document, Icons.Rounded.Description, RecordKind.DOCUMENT),
    OTHER(R.string.group_other, Icons.Rounded.MoreHoriz, RecordKind.IMPLANT, RecordKind.FAMILY_HISTORY, RecordKind.HABIT, RecordKind.PROVIDER);

    val kinds = kinds.toList()
}

/** Without the weights from the health store, which would bury the results. They have a group of their own. */
private suspend fun Group.records(repo: HealthRepository) = kinds.flatMap { repo.list(it) }.filter { !it.body.isImportedWeight(it.envelope.source.kind) }.sortedWith(newestFirst)

class RecordsModel(repo: HealthRepository) : ScreenModel<RecordsModel.Data>(repo) {
    /** [short] is what the overview names. A medicine that was stopped is never among them. */
    class Line(val group: Group, val short: List<Record>)
    /** [allergies] tells "none known" from "nobody asked". */
    /** [daily] holds the metrics that have values from the phone's health store. */
    class Data(val lines: List<Line>, val allergies: Known, val daily: List<Daily>)

    override suspend fun load(): Data {
        val allergies = repo.sectionKnown(RecordKind.ALLERGY)
        val lines = Group.entries.mapNotNull { g ->
            val records = g.records(repo)
            if (records.isEmpty() && g != Group.ALLERGIES) return@mapNotNull null
            Line(g, if (g == Group.MEDICINES) repo.courses(LocalDate.now().toString()).filter { it.status == CourseStatus.ACTIVE }.map { it.course } else shortList(records))
        }
        return Data(lines, allergies, repo.daily().keys.toList())
    }
}

@Composable
fun RecordsScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { RecordsModel(repo) }
    val search = viewModel { SearchModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    val found by search.found.collectAsStateWithLifecycle()
    var text by rememberSaveable { mutableStateOf("") }
    var adding by rememberSaveable { mutableStateOf(false) }
    // After the app was closed in between, the text is still there but the results are not.
    LaunchedEffect(Unit) { if (text.isNotBlank()) search.search(text) }
    ListPage(
        stringResource(R.string.tab_records), null, state, model,
        floating = { MainAction(stringResource(R.string.add), Icons.Rounded.Add) { adding = true } },
    ) { data ->
        item(key = "search") { TextInput(stringResource(R.string.search_records), text, { text = it; search.search(it) }, Modifier.padding(bottom = 12.dp)) }
        val result = found
        if (text.isNotBlank() && result != null) results(result)
        else {
            val rows = data.lines.size + if (data.daily.isEmpty()) 0 else 1
            data.lines.forEachIndexed { i, line ->
                item(key = line.group) {
                    val support = when {
                        line.short.isNotEmpty() -> line.short.map { overview(it, rememberFormat()) }.joinToString(", ")
                        line.group == Group.MEDICINES -> stringResource(R.string.none_now)
                        else -> knownText(RecordKind.ALLERGY, data.allergies)
                    }
                    Item(stringResource(line.group.title), i, rows, support, icon = line.group.icon) { nav.to("group/${line.group.name}") }
                }
            }
            if (data.daily.isNotEmpty()) item(key = "daily") {
                Item(stringResource(R.string.group_daily), rows - 1, rows, data.daily.map { stringResource(it.title) }.joinToString(", "), icon = Icons.Rounded.DirectionsWalk) { nav.to("daily") }
            }
            item(key = "doctor") {
                Column(Modifier.padding(top = 16.dp)) { Item(stringResource(R.string.summary), support = stringResource(R.string.summary_help), icon = Icons.Rounded.Share) { nav.to("summary") } }
            }
        }
    }
    if (adding) AddSheet(null) { adding = false }
}

private fun LazyListScope.results(result: SearchModel.Found) {
    if (result.records.isEmpty()) item(key = "nothing") { Blank(Icons.Rounded.Search, stringResource(R.string.search_nothing)) }
    val shown = result.records.take(100)
    shown.forEachIndexed { i, record ->
        item(key = record.id) {
            val nav = LocalNav.current
            val format = rememberFormat()
            Item(format.title(record, result.names), i, shown.size, format.subtitle(record.body), over = stringResource(record.body.kind().label())) { nav.open(record) }
        }
    }
}

/** What people add most, in this order. The others are behind "More". */
private val COMMON = listOf(RecordKind.COURSE, RecordKind.SYMPTOM, RecordKind.CONDITION, RecordKind.ALLERGY, RecordKind.LAB_RESULT, RecordKind.APPOINTMENT)
private val TYPED = COMMON + (Group.entries.flatMap { it.kinds } - COMMON.toSet() - RecordKind.DOCUMENT)

/** The form for one kind. */
fun Nav.type(kind: RecordKind) = when (kind) {
    RecordKind.COURSE -> to("add-medicine")
    RecordKind.SYMPTOM -> to("feel")
    else -> new(kind)
}

/** What to type in. Null shows all kinds. A group with only one kind needs no list: see [addTo]. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AddSheet(group: Group?, onClose: () -> Unit) {
    val nav = LocalNav.current
    var more by rememberSaveable { mutableStateOf(group != null) }
    val all = group?.kinds ?: TYPED
    val kinds = if (more) all else COMMON
    val count = kinds.size + if (more) 0 else 1
    ModalBottomSheet(onClose, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).padding(bottom = 24.dp), Arrangement.spacedBy(12.dp)) {
            Text(stringResource(R.string.type_what), Modifier.semantics { heading() }, style = MaterialTheme.typography.titleLarge)
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                kinds.forEachIndexed { i, kind -> Item(stringResource(kind.label()), i, count) { onClose(); nav.type(kind) } }
                if (!more) Item(stringResource(R.string.more_kinds), count - 1, count, icon = Icons.Rounded.ExpandMore) { more = true }
            }
            OtherButton(stringResource(R.string.scan_instead)) { onClose(); nav.to("scan") }
        }
    }
}

/** Straight to the form, or true when a list is needed first. */
private fun Nav.addTo(group: Group): Boolean = when {
    group == Group.DOCUMENTS -> { to("scan"); false }
    group.kinds.size == 1 -> { type(group.kinds.single()); false }
    else -> true
}

class GroupModel(repo: HealthRepository, private val group: Group) : ScreenModel<GroupModel.Data>(repo) {
    class Data(val records: List<Record>, /** For medicines only. */ val courses: List<CourseView>, val allergies: Known, val names: Map<String, Record>, /** Noted in the last 30 days. */ val felt: List<Felt>, val from: LocalDate, val to: LocalDate)

    override suspend fun load(): Data {
        val records = group.records(repo)
        val courses = if (group == Group.MEDICINES) repo.courses(LocalDate.now().toString()) else emptyList()
        val to = LocalDate.now()
        val from = to.minusDays(29)
        return Data(records, courses, repo.sectionKnown(RecordKind.ALLERGY), repo.names(records.map { it.body }), if (group == Group.SYMPTOMS) repo.feltLately(from, to) else emptyList(), from, to)
    }

    fun answerAllergies(known: Known) = act {
        val body = Body.SectionStatus(SectionStatus(RecordKind.ALLERGY, known, Instant.now().toEpochMilli()))
        val old = repo.list(RecordKind.SECTION_STATUS).firstOrNull { (it.body as Body.SectionStatus).value.section == RecordKind.ALLERGY }
        if (old == null) repo.create(ownDraft(body)) else repo.save(old, body)
    }
}

/** What is still to come, for visits. */
fun isOpen(body: Body): Boolean = when (body) {
    is Body.Appointment -> body.value.status == AppointmentStatus.TO_BOOK || body.value.status == AppointmentStatus.BOOKED
    is Body.Recommendation -> body.value.status == RecommendationStatus.OPEN || body.value.status == RecommendationStatus.PLANNED
    else -> false
}

@Composable
fun GroupScreen(group: Group) {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { GroupModel(repo, group) }
    val state by model.state.collectAsStateWithLifecycle()
    var adding by rememberSaveable { mutableStateOf(false) }
    ListPage(stringResource(group.title), nav::back, state, model, floating = { MainAction(stringResource(R.string.add), Icons.Rounded.Add) { adding = nav.addTo(group) } }) { data ->
        if (data.records.isEmpty()) {
            if (group == Group.ALLERGIES) {
                item { Item(knownText(RecordKind.ALLERGY, data.allergies), support = stringResource(if (data.allergies == Known.NOT_ASKED) R.string.not_asked_help else R.string.none_known_help)) }
                item { SectionTitle(stringResource(R.string.your_answer)) }
                item { Chips(listOf(Known.NONE_KNOWN, Known.DECLINED), { it == data.allergies }, { stringResource(if (it == Known.NONE_KNOWN) RecordKind.ALLERGY.noneKnown() else it.label()) }, model::answerAllergies) }
            } else item { Blank(group.icon, stringResource(R.string.nothing_yet)) }
        } else if (group == Group.MEDICINES) medicines(data.courses)
        else {
            if (data.felt.isNotEmpty()) item { SectionTitle(stringResource(R.string.used_lately)) }
            data.felt.forEachIndexed { i, felt -> item(key = felt.symptom.id) { FeltRow(felt, data.from, data.to, i, data.felt.size) { nav.open(felt.symptom) } } }
            val lately = data.felt.map { it.symptom.id }
            val (open, others) = data.records.filter { it.id !in lately }.partition { isOpen(it.body) }
            if (open.isNotEmpty()) item { SectionTitle(stringResource(R.string.still_open)) }
            rows(open.reversed(), data.names, group.kinds.size > 1)
            if ((open.isNotEmpty() || lately.isNotEmpty()) && others.isNotEmpty()) item { SectionTitle(stringResource(R.string.earlier)) }
            rows(others, data.names, group.kinds.size > 1)
        }
    }
    if (adding) AddSheet(group) { adding = false }
}

private fun LazyListScope.rows(records: List<Record>, names: Map<String, Record>, showKind: Boolean) = records.forEachIndexed { i, record ->
    item(key = record.id) {
        val nav = LocalNav.current
        val format = rememberFormat()
        Item(format.title(record, names), i, records.size, format.subtitle(record.body), over = if (showKind) stringResource(record.body.kind().label()) else null) { nav.open(record) }
    }
}

private fun LazyListScope.medicines(all: List<CourseView>) =
    listOf(CourseStatus.ACTIVE, CourseStatus.PLANNED, CourseStatus.PAUSED, CourseStatus.UNKNOWN, CourseStatus.STOPPED).forEach { status ->
        val courses = all.filter { it.status == status }
        if (courses.isEmpty()) return@forEach
        item(key = status) { SectionTitle(stringResource(status.label())) }
        courses.forEachIndexed { i, view ->
            item(key = view.course.id) {
                val nav = LocalNav.current
                val format = rememberFormat()
                val regimen = view.regimen
                val support = when (status) {
                    CourseStatus.STOPPED -> view.stoppedOn?.let { stringResource(R.string.stopped_on, format.date(it)) } ?: stringResource(R.string.finished_as_planned)
                    CourseStatus.PAUSED -> regimen?.effectiveFrom?.let { stringResource(R.string.since, format.date(it)) }
                    else -> listOfNotNull(
                        if (status == CourseStatus.ACTIVE) null else regimen?.effectiveFrom?.let { stringResource(R.string.starts_on, format.date(it)) },
                        regimen?.dose?.let(format::quantity) ?: stringResource(R.string.dose_unknown), regimen?.schedule?.let(format::schedule),
                    ).joinToString(" · ")
                }
                Item(format.title(view.course), i, courses.size, support) { nav.open(view.course) }
            }
        }
    }

/** The first few, active conditions first. Those that may be active are never left out. */
fun shortList(records: List<Record>): List<Record> {
    fun over(record: Record) = when ((record.body as? Body.Condition)?.value?.status) {
        null, ConditionStatus.ACTIVE -> 0
        ConditionStatus.SUSPECTED, ConditionStatus.UNKNOWN -> 1
        ConditionStatus.IN_REMISSION, ConditionStatus.RESOLVED, ConditionStatus.RULED_OUT -> 2
    }
    return records.sortedBy(::over).run { take(maxOf(3, count { it.body is Body.Condition && over(it) < 2 })) }
}

/** A condition that is not active, such as one that was ruled out, must never look like one the person has. */
@Composable
private fun overview(record: Record, format: Format): String {
    val status = (record.body as? Body.Condition)?.value?.status
    return if (status == null || status == ConditionStatus.ACTIVE) format.title(record)
    else stringResource(R.string.with_status, format.title(record), stringResource(status.label()).lowercase())
}

/** "None known", "never asked" and "not said" are different facts, so each has its own words. */
@Composable
private fun knownText(kind: RecordKind, known: Known): String = when (known) {
    Known.NONE_KNOWN -> stringResource(kind.noneKnown())
    Known.DECLINED -> stringResource(R.string.known_declined)
    Known.NOT_ASKED, Known.PRESENT -> stringResource(R.string.known_not_asked)
}
