package app.anamnesis.ui.screens

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Devices
import androidx.compose.material.icons.rounded.DoneAll
import androidx.compose.material.icons.rounded.Key
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.R
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.kind
import app.anamnesis.data.names
import app.anamnesis.forms.forms
import app.anamnesis.text.UiText
import app.anamnesis.text.label
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.ActionModel
import app.anamnesis.ui.AccountDoor
import app.anamnesis.ui.LocalAccount
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.Nav
import app.anamnesis.ui.ScreenModel
import app.anamnesis.ui.kit.Blank
import app.anamnesis.ui.kit.Chips
import app.anamnesis.ui.kit.Confirm
import app.anamnesis.ui.kit.DayDialog
import app.anamnesis.ui.kit.Grouped
import app.anamnesis.ui.kit.Item
import app.anamnesis.ui.kit.ListPage
import app.anamnesis.ui.kit.Notice
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import uniffi.anamnesis_core.Record
import uniffi.anamnesis_ffi.AppException
import uniffi.anamnesis_ffi.Principal
import uniffi.anamnesis_ffi.ReviewChange
import uniffi.anamnesis_ffi.ReviewItem

/** Account matters that wait for the person, shown on the first page. */
data class AccountTodo(val finishMove: Boolean, val reconnect: Boolean, val oldAccount: Boolean, val checkWords: Boolean)

/** Never stands in the way of the day's doses: what cannot be found out is left out. */
suspend fun HealthRepository.accountTodo(now: Instant): AccountTodo? = try {
    AccountTodo(pendingMove() != null, toReconnect() != null, hasOldAccount(), wordsCheckDue(now.toEpochMilli()))
} catch (_: AppException) {
    null
}

fun LazyListScope.accountTodo(todo: AccountTodo?, door: AccountDoor, nav: Nav) {
    if (todo == null) return
    val gap = Modifier.padding(vertical = 4.dp)
    when {
        todo.finishMove -> item(key = "move") { Notice(stringResource(R.string.move_unfinished), Icons.Rounded.Key, gap, action = stringResource(R.string.go_on), onAction = door.open) }
        todo.reconnect -> item(key = "reconnect") { Notice(stringResource(R.string.reconnect_waiting), Icons.Rounded.Devices, gap, action = stringResource(R.string.details), onAction = door.reconnect) }
        todo.oldAccount -> item(key = "old-account") { Notice(stringResource(R.string.old_account_waiting), Icons.Rounded.Key, gap, action = stringResource(R.string.details), onAction = door.reconnect) }
        todo.checkWords -> item(key = "words") { Notice(stringResource(R.string.words_due), Icons.Rounded.Key, gap, action = stringResource(R.string.words_due_check), onAction = { nav.to("check-words") }) }
    }
}

class CheckWordsModel(private val repo: HealthRepository, private val now: () -> Instant = Instant::now) : ActionModel() {
    private val _right = MutableStateFlow(false)
    val right: StateFlow<Boolean> = _right

    fun check(words: String) = act { if (repo.checkWords(tidyWords(words))) _right.value = true else say(UiText(R.string.words_wrong)) }
    fun later(done: () -> Unit) = act(done) { repo.snoozeWordsCheck(now().toEpochMilli()) }
}

@Composable
fun CheckWordsScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val door = LocalAccount.current
    val model = viewModel { CheckWordsModel(repo) }
    val right by model.right.collectAsStateWithLifecycle()
    if (right) app.anamnesis.ui.kit.ColumnPage(stringResource(R.string.words_check_title), nav::back, model) {
        Blank(Icons.Rounded.DoneAll, stringResource(R.string.words_right), action = stringResource(R.string.done), onAction = nav::back)
    } else WordsEntry(R.string.words_check_title, R.string.words_all_help, R.string.words_due_check, model, nav::back, model::check) {
        OutlinedButton(door.move) { Text(stringResource(R.string.words_lost)) }
        TextButton({ model.later(nav::back) }) { Text(stringResource(R.string.remind_later)) }
    }
}

/** What a removed device wrote or deleted. Shows it and restores what the person picks; judges nothing by itself. */
class ChangesModel(repo: HealthRepository, now: () -> Instant = Instant::now, private val zone: ZoneId = ZoneId.systemDefault()) : ScreenModel<ChangesModel.Data>(repo) {
    class Data(val devices: List<Principal>, val chosen: Principal?, val since: LocalDate, val items: List<ReviewItem>, val names: Map<String, Record>)

    private var chosen: String? = null
    private var since: LocalDate = now().atZone(zone).toLocalDate().minusDays(7)

    override suspend fun load(): Data {
        val devices = repo.removedDevices()
        val device = devices.firstOrNull { it.id == chosen } ?: devices.firstOrNull()
        val items = device?.let { repo.changesBy(it.id, since.atStartOfDay(zone).toInstant().toEpochMilli()) }.orEmpty()
        return Data(devices, device, since, items, repo.names(items.mapNotNull { (it.change as? ReviewChange.Wrote)?.version?.body }))
    }

    fun choose(device: Principal) { chosen = device.id; reload() }
    fun from(day: LocalDate) { since = day; reload() }

    override fun describe(error: Exception) = if (error is AppException.Conflict) UiText(R.string.changed_meanwhile) else super.describe(error)

    /** Only while the version on the screen is still the newest. */
    fun restore(item: ReviewItem) {
        val change = item.change as? ReviewChange.Wrote ?: return
        val before = change.before ?: return
        act(done = { say(UiText(R.string.restored)); reload() }, failed = { reload() }) { repo.restoreVersion(item.record, before.envelope.versionId, change.version.envelope.versionId) }
    }
}

@Composable
fun ChangesScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { ChangesModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    val format = rememberFormat()
    var picking by remember { mutableStateOf<LocalDate?>(null) }
    var restoring by remember { mutableStateOf<ReviewItem?>(null) }
    ListPage(stringResource(R.string.review_changes), nav::back, state, model) { data ->
        if (data.chosen == null) {
            item { Blank(Icons.Rounded.DoneAll, stringResource(R.string.no_removed_devices)) }
            return@ListPage
        }
        item { Text(stringResource(R.string.changes_help), Modifier.padding(bottom = 12.dp), style = MaterialTheme.typography.bodyLarge) }
        if (data.devices.size > 1) item { Chips(data.devices, { it.id == data.chosen.id }, { it.name }, model::choose) }
        else item { Text(data.chosen.name, style = MaterialTheme.typography.titleMedium) }
        item { OutlinedButton({ picking = data.since }) { Text(stringResource(R.string.changes_since, format.day(data.since))) } }
        if (data.items.isEmpty()) item { Blank(Icons.Rounded.DoneAll, stringResource(R.string.no_changes_found)) }
        data.items.forEachIndexed { i, item ->
            item {
                when (val change = item.change) {
                    is ReviewChange.Deleted -> Item(stringResource(R.string.deleted_record), i, data.items.size, stringResource(R.string.deleted_record_help), over = item.at?.let(format::timestamp))
                    is ReviewChange.Wrote -> Grouped(i, data.items.size, onClick = { nav.open(change.version.body.kind(), item.record) }) {
                        Column(Modifier.padding(16.dp), Arrangement.spacedBy(8.dp)) {
                            item.at?.let { Text(format.timestamp(it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
                            Text(stringResource(change.version.body.kind().label()) + ": " + format.title(change.version, data.names), style = MaterialTheme.typography.titleMedium)
                            val before = change.before
                            val form = forms[change.version.body.kind()]
                            when {
                                before == null -> Text(stringResource(R.string.change_new) + ". " + format.subtitle(change.version.body))
                                form != null -> {
                                    Text(stringResource(R.string.change_edited))
                                    Differences(form, change.version.body, before.body, data.names)
                                }
                                else -> Text(format.subtitle(change.version.body))
                            }
                            when {
                                !change.current -> Text(stringResource(R.string.changed_since), style = MaterialTheme.typography.bodyMedium)
                                before != null -> OutlinedButton({ restoring = item }, enabled = !busy) { Text(stringResource(R.string.restore)) }
                            }
                        }
                    }
                }
            }
        }
    }
    picking?.let { day -> DayDialog(day, { picking = null }, model::from) }
    restoring?.let { item ->
        Confirm(stringResource(R.string.restore), stringResource(R.string.restore_text), stringResource(R.string.restore), serious = false, onDismiss = { restoring = null }) { model.restore(item) }
    }
}
