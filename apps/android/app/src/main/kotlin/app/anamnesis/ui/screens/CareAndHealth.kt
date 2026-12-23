package app.anamnesis.ui.screens

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.AutoAwesome
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.EventNote
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Share
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import app.anamnesis.ui.kit.MainAction
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.R
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.id
import app.anamnesis.data.names
import app.anamnesis.data.newestFirst
import app.anamnesis.data.ownDraft
import app.anamnesis.data.save
import app.anamnesis.text.label
import app.anamnesis.text.noneKnown
import app.anamnesis.text.plural
import app.anamnesis.text.Format
import uniffi.anamnesis_core.ConditionStatus
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.ScreenModel
import app.anamnesis.ui.kit.Blank
import app.anamnesis.ui.kit.Chips
import app.anamnesis.ui.kit.Item
import app.anamnesis.ui.kit.ListPage
import app.anamnesis.ui.kit.SectionTitle
import java.time.Instant
import uniffi.anamnesis_core.*

/** Search, ask and settings, on every main screen. */
@Composable
fun CommonActions() {
    val nav = LocalNav.current
    var open by remember { mutableStateOf(false) }
    IconButton({ nav.to("search") }) { Icon(Icons.Rounded.Search, stringResource(R.string.search)) }
    IconButton({ nav.to("ask") }) { Icon(Icons.Rounded.AutoAwesome, stringResource(R.string.ask)) }
    IconButton({ open = true }) { Icon(Icons.Rounded.MoreVert, stringResource(R.string.more)) }
    DropdownMenu(open, { open = false }) {
        listOf(R.string.documents to "documents", R.string.summary to "summary", R.string.access to "access", R.string.settings to "settings").forEach { (name, route) ->
            DropdownMenuItem({ Text(stringResource(name)) }, { open = false; nav.to(route) })
        }
    }
}

private val careKinds = listOf(RecordKind.APPOINTMENT, RecordKind.VISIT, RecordKind.RECOMMENDATION, RecordKind.PROVIDER)

class CareModel(repo: HealthRepository) : ScreenModel<CareModel.Data>(repo) {
    class Data(val records: Map<RecordKind, List<Record>>, val names: Map<String, Record>)

    override suspend fun load(): Data {
        val records = careKinds.associateWith { repo.list(it).sortedWith(newestFirst) }
        return Data(records, repo.names(records.values.flatten().map { it.body }))
    }
}

/** Splits care records into what is still open and what is behind the person. */
fun isOpen(body: Body): Boolean = when (body) {
    is Body.Appointment -> body.value.status == AppointmentStatus.TO_BOOK || body.value.status == AppointmentStatus.BOOKED
    is Body.Recommendation -> body.value.status == RecommendationStatus.OPEN || body.value.status == RecommendationStatus.PLANNED
    else -> true
}

@Composable
fun CareScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { CareModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    var kind by rememberSaveable { mutableStateOf(RecordKind.APPOINTMENT) }
    ListPage(
        stringResource(R.string.tab_care), null, state, model, actions = { CommonActions() },
        floating = { MainAction(stringResource(R.string.add_title, stringResource(kind.label()).lowercase()), Icons.Rounded.Add) { nav.new(kind) } },
    ) { data ->
        item(key = "kinds") { Chips(careKinds, { it == kind }, { stringResource(it.plural()) }) { kind = it } }
        val records = data.records.getValue(kind)
        if (records.isEmpty()) item(key = "empty") { Blank(Icons.Rounded.EventNote, stringResource(R.string.nothing_yet)) }
        val (open, closed) = records.partition { isOpen(it.body) }
        val split = kind == RecordKind.APPOINTMENT || kind == RecordKind.RECOMMENDATION
        listOf(
            (if (split) R.string.still_open else kind.plural()) to if (kind == RecordKind.APPOINTMENT) open.reversed() else open,
            R.string.earlier to closed,
        ).forEach { (heading, group) ->
            if (group.isEmpty()) return@forEach
            item(key = "$kind-$heading") { SectionTitle(stringResource(heading)) }
            group.forEachIndexed { i, record ->
                item(key = record.id) {
                    val format = rememberFormat()
                    Item(format.title(record, data.names), i, group.size, format.subtitle(record.body)) { nav.open(record) }
                }
            }
        }
    }
}

/** Allergies come first: they are the first thing a new clinician should read. */
val healthKinds = listOf(
    RecordKind.ALLERGY, RecordKind.CONDITION, RecordKind.LAB_RESULT, RecordKind.VACCINATION, RecordKind.PROCEDURE, RecordKind.MEASUREMENT,
    RecordKind.IMAGING, RecordKind.IMPLANT, RecordKind.FAMILY_HISTORY, RecordKind.HABIT,
)

class HealthModel(repo: HealthRepository) : ScreenModel<HealthModel.Data>(repo) {
    class Section(val kind: RecordKind, val known: Known, val records: List<Record>)
    class Data(val sections: List<Section>, val documents: Int)

    override suspend fun load() = Data(
        healthKinds.map { Section(it, repo.sectionKnown(it), repo.list(it).sortedWith(newestFirst)) },
        repo.list(RecordKind.DOCUMENT).size,
    )
}

@Composable
fun HealthScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { HealthModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    ListPage(stringResource(R.string.tab_health), null, state, model, actions = { CommonActions() }) { data ->
        val allergies = data.sections.first()
        item { SectionTitle(stringResource(RecordKind.ALLERGY.plural())) }
        allergies.records.forEachIndexed { i, record ->
            item(key = record.id) {
                val format = rememberFormat()
                Item(format.title(record), i, allergies.records.size + 1, format.subtitle(record.body), icon = Icons.Rounded.Warning) { nav.open(record) }
            }
        }
        item(key = "allergies") {
            val known = if (allergies.records.isEmpty()) knownText(allergies.kind, allergies.known) else stringResource(R.string.see_all_and_add)
            Item(known, allergies.records.size, allergies.records.size + 1) { nav.to("section/${RecordKind.ALLERGY.name}") }
        }
        item { SectionTitle(stringResource(R.string.health_facts)) }
        val others = data.sections.drop(1)
        others.forEachIndexed { i, section ->
            item(key = section.kind) {
                val format = rememberFormat()
                val support = if (section.records.isEmpty()) knownText(section.kind, section.known) else section.records.sortedBy { (it.body as? Body.Condition)?.value?.status.let { s -> s != null && s != ConditionStatus.ACTIVE } }.take(3).map { overview(it, format) }.joinToString(", ")
                Item(
                    stringResource(section.kind.plural()), i, others.size, support,
                    trailing = if (section.records.isEmpty()) null else ({ Text(section.records.size.toString()) }),
                ) { nav.to("section/${section.kind.name}") }
            }
        }
        item { SectionTitle(stringResource(R.string.papers)) }
        item {
            val count = if (data.documents == 0) stringResource(R.string.documents_none) else pluralStringResource(R.plurals.documents_count, data.documents, data.documents)
            Item(stringResource(R.string.documents), 0, 2, count, icon = Icons.Rounded.Description) { nav.to("documents") }
        }
        item { Item(stringResource(R.string.summary), 1, 2, stringResource(R.string.summary_help), icon = Icons.Rounded.Share) { nav.to("summary") } }
    }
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

class SectionModel(repo: HealthRepository, private val kind: RecordKind) : ScreenModel<SectionModel.Data>(repo) {
    class Data(val known: Known, val records: List<Record>, val names: Map<String, Record>)

    override suspend fun load(): Data {
        val records = repo.list(kind).sortedWith(newestFirst)
        return Data(repo.sectionKnown(kind), records, repo.names(records.map { it.body }))
    }

    fun answer(known: Known) = act {
        val body = Body.SectionStatus(SectionStatus(kind, known, Instant.now().toEpochMilli()))
        val old = repo.list(RecordKind.SECTION_STATUS).firstOrNull { (it.body as Body.SectionStatus).value.section == kind }
        if (old == null) repo.create(ownDraft(body)) else repo.save(old, body)
    }
}

@Composable
fun SectionScreen(kind: RecordKind) {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { SectionModel(repo, kind) }
    val state by model.state.collectAsStateWithLifecycle()
    ListPage(
        stringResource(kind.plural()), nav::back, state, model,
        floating = { MainAction(stringResource(R.string.add_title, stringResource(kind.label()).lowercase()), Icons.Rounded.Add) { nav.new(kind) } },
    ) { data ->
        if (data.records.isEmpty()) {
            item { Item(knownText(kind, data.known), support = stringResource(if (data.known == Known.NOT_ASKED) R.string.not_asked_help else R.string.none_known_help)) }
            item { SectionTitle(stringResource(R.string.your_answer)) }
            item { Chips(listOf(Known.NONE_KNOWN, Known.DECLINED), { it == data.known }, { stringResource(if (it == Known.NONE_KNOWN) kind.noneKnown() else it.label()) }, model::answer) }
        }
        data.records.forEachIndexed { i, record ->
            item(key = record.id) {
                val format = rememberFormat()
                Item(format.title(record, data.names), i, data.records.size, format.subtitle(record.body)) { nav.open(record) }
            }
        }
    }
}
