package app.anamnesis.ui.screens

import app.anamnesis.health.HealthStore
import app.anamnesis.ui.LocalHealth
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.MutableStateFlow
import app.anamnesis.data.trySignOut
import androidx.compose.material.icons.rounded.SmartToy
import uniffi.anamnesis_ffi.AppException
import app.anamnesis.text.UiText
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CallSplit
import androidx.compose.material.icons.rounded.CloudDone
import androidx.compose.material.icons.rounded.CloudOff
import androidx.compose.material.icons.rounded.DoneAll
import androidx.compose.material.icons.rounded.Sync
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.AnamnesisApp
import app.anamnesis.BuildConfig
import app.anamnesis.R
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.kind
import app.anamnesis.data.names
import app.anamnesis.forms.forms
import app.anamnesis.security.LocalAppLock
import app.anamnesis.text.label
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.LocalSettings
import app.anamnesis.ui.ScreenModel
import app.anamnesis.ui.kit.Blank
import app.anamnesis.ui.kit.Confirm
import app.anamnesis.ui.kit.Grouped
import app.anamnesis.ui.kit.Item
import app.anamnesis.ui.kit.Labelled
import app.anamnesis.ui.kit.ListPage
import app.anamnesis.ui.kit.MainButton
import app.anamnesis.ui.kit.Notice
import app.anamnesis.ui.kit.SectionTitle
import app.anamnesis.ui.kit.SwitchRow
import kotlinx.coroutines.launch
import uniffi.anamnesis_core.Record
import uniffi.anamnesis_ffi.RecordConflict
import uniffi.anamnesis_ffi.RecordProblem
import uniffi.anamnesis_ffi.SyncStatus

class SettingsModel(repo: HealthRepository) : ScreenModel<SettingsModel.Data>(repo) {
    class Data(val sync: SyncStatus)

    override suspend fun load() = Data(repo.syncStatus())

    /** Signing out would lose changes that are only on this phone. */
    private val _unsent = MutableStateFlow(false)
    val unsent: StateFlow<Boolean> = _unsent
    fun stay() { _unsent.value = false }
    fun signOut(loseUnsent: Boolean) = act {
        _unsent.value = false
        _unsent.value = !repo.trySignOut(loseUnsent)
    }
}

@Composable
fun SettingsScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val settings = LocalSettings.current
    val lock = LocalAppLock.current
    val context = LocalContext.current
    val app = context.applicationContext as? AnamnesisApp
    val scope = rememberCoroutineScope()
    val health = LocalHealth.current
    val model = viewModel { SettingsModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    val locked by settings.appLock.collectAsStateWithLifecycle()
    val chat by settings.chat.collectAsStateWithLifecycle()
    val calendar by settings.calendar.collectAsStateWithLifecycle()
    val outside = rememberOutsideSettings()
    val medicines = outside.hasMedicines()
    var signingOut by remember { mutableStateOf(false) }
    ListPage(stringResource(R.string.settings), nav::back, state, model) { data ->
        item { SectionTitle(stringResource(R.string.account)) }
        item { Item(stringResource(R.string.add_passkey), 0, 4, stringResource(R.string.add_passkey_help)) { nav.to("add-passkey") } }
        item { Item(stringResource(R.string.sign_out_elsewhere), 1, 4, stringResource(R.string.sign_out_elsewhere_help)) { nav.to("sign-out-elsewhere") } }
        item { Item(stringResource(R.string.sign_out), 2, 4, stringResource(R.string.sign_out_help)) { signingOut = true } }
        item { Item(stringResource(R.string.delete_account), 3, 4, stringResource(R.string.delete_account_help)) { nav.to("delete-account") } }

        outsideSettings(outside)

        if (health != null && health.store.presence() != HealthStore.Presence.NONE) healthSettings(health)

        item { SectionTitle(stringResource(R.string.privacy)) }
        item {
            val possible = lock?.available() == true
            Grouped(0, 3) {
                SwitchRow(
                    stringResource(R.string.app_lock), locked,
                    { on -> scope.launch { if (lock?.ask(if (on) R.string.app_lock_on else R.string.app_lock_off) == true) settings.setAppLock(on).also { app?.scope?.launch { app.keepUp() } } } },
                    support = stringResource(if (possible || locked) R.string.app_lock_help else R.string.app_lock_impossible), enabled = possible || locked,
                )
            }
        }
        item {
            // Turning it on shows first what the chat sends.
            Grouped(1, 3) { SwitchRow(stringResource(R.string.chat), chat, { if (it) nav.to("chats") else settings.setChat(false) }, support = stringResource(R.string.chat_setting_help)) }
        }
        item { Item(stringResource(R.string.agents), 2, 3, stringResource(R.string.access_help), icon = Icons.Rounded.SmartToy) { nav.to("access") } }

        item { SectionTitle(stringResource(R.string.this_app)) }
        item {
            val format = rememberFormat()
            val status = data.sync.problem?.let { stringResource(R.string.sync_problem) } ?: data.sync.lastSynced?.let { stringResource(R.string.synced_at, format.timestamp(it)) } ?: stringResource(R.string.never_synced)
            Item(stringResource(R.string.sync), 0, 1, status, icon = Icons.Rounded.Sync) { nav.to("sync") }
        }
        item { Text(stringResource(R.string.about, BuildConfig.VERSION_NAME), Modifier.padding(16.dp, 24.dp), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
    }
    outside.Dialogs()
    if (signingOut) {
        val text = listOfNotNull(
            stringResource(R.string.sign_out_text),
            if (calendar || medicines) stringResource(if (outside.allowed) R.string.sign_out_calendar else R.string.sign_out_calendar_stays) else null,
        ).joinToString("\n\n")
        Confirm(stringResource(R.string.sign_out), text, stringResource(R.string.sign_out_confirm), onDismiss = { signingOut = false }) {
            model.signOut(false)
        }
    }
    val unsent by model.unsent.collectAsStateWithLifecycle()
    if (unsent) LoseUnsent(model::stay) { model.signOut(true) }
}

class SyncModel(repo: HealthRepository) : ScreenModel<SyncModel.Data>(repo) {
    class Data(val status: SyncStatus, val problems: List<Pair<RecordProblem, Record?>>, val names: Map<String, Record>)

    override suspend fun load(): Data {
        val problems = repo.problems().map { it to repo.get(it.record) }
        return Data(repo.syncStatus(), problems, repo.names(problems.mapNotNull { it.second?.body }))
    }
    fun sync() = act { repo.sync() }
}

@Composable
fun SyncScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { SyncModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    ListPage(stringResource(R.string.sync), nav::back, state, model) { data ->
        val status = data.status
        item {
            val format = rememberFormat()
            Item(
                status.lastSynced?.let { stringResource(R.string.synced_at, format.timestamp(it)) } ?: stringResource(R.string.never_synced), 0, 3,
                icon = if (status.problem == null) Icons.Rounded.CloudDone else Icons.Rounded.CloudOff,
            )
        }
        item { Item(pluralStringResource(R.plurals.waiting_to_send, status.waiting.toInt(), status.waiting.toInt()), 1, 3, stringResource(R.string.waiting_help)) }
        item {
            val count = status.conflicts.toInt()
            Item(pluralStringResource(R.plurals.conflicts_waiting, count, count), 2, 3, icon = Icons.Rounded.CallSplit, onClick = if (count == 0) null else ({ nav.to("conflicts") }))
        }
        status.problem?.let { problem -> item(key = "problem") { Notice(problem.replaceFirstChar(Char::uppercase).trimEnd('.') + ".", Icons.Rounded.CloudOff, Modifier.padding(top = 12.dp), title = stringResource(R.string.sync_problem)) } }
        if (data.problems.isNotEmpty()) {
            item { SectionTitle(stringResource(R.string.untrusted)) }
            item { Text(stringResource(R.string.untrusted_help), Modifier.padding(4.dp, 0.dp, 4.dp, 8.dp), style = MaterialTheme.typography.bodyMedium) }
            data.problems.forEachIndexed { i, (problem, record) ->
                item(key = problem.versionId) {
                    val format = rememberFormat()
                    Item(record?.let { format.title(it, data.names) } ?: stringResource(R.string.unknown_record), i, data.problems.size, problem.message, onClick = record?.let { { nav.open(it) } })
                }
            }
        }
        item { Column(Modifier.padding(top = 16.dp)) { Labelled(stringResource(R.string.server), repo.serverUrl, Modifier.padding(16.dp)) } }
        item { Column(Modifier.padding(top = 16.dp)) { MainButton(stringResource(R.string.sync_now), busy, onClick = model::sync) } }
    }
}

class ConflictsModel(repo: HealthRepository) : ScreenModel<ConflictsModel.Data>(repo) {
    class Data(val conflicts: List<RecordConflict>, val names: Map<String, Record>)

    override suspend fun load(): Data {
        val conflicts = repo.conflicts()
        return Data(conflicts, repo.names(conflicts.flatMap { listOf(it.mine.body, it.theirs.body) }))
    }

    override fun describe(error: Exception) = if (error is AppException.Conflict) UiText(R.string.conflict_changed) else super.describe(error)

    /** `conflict` is the pair that was on the screen. If either changed since, nothing is chosen. */
    fun keep(conflict: RecordConflict, mine: Boolean) = act(failed = { reload() }) {
        repo.resolveConflict(conflict.record, conflict.mine.envelope.versionId, conflict.theirs.envelope.versionId, mine)
    }
}

@Composable
fun ConflictsScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { ConflictsModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    ListPage(stringResource(R.string.conflicts), nav::back, state, model) { data ->
        if (data.conflicts.isEmpty()) item { Blank(Icons.Rounded.DoneAll, stringResource(R.string.no_conflicts)) }
        else item { Text(stringResource(R.string.conflicts_help), Modifier.padding(bottom = 12.dp), style = MaterialTheme.typography.bodyLarge) }
        data.conflicts.forEach { conflict ->
            item(key = conflict.record) {
                val format = rememberFormat()
                Column(Modifier.padding(bottom = 16.dp), Arrangement.spacedBy(2.dp)) {
                    SectionTitle(stringResource(conflict.mine.body.kind().label()) + ": " + format.title(conflict.mine, data.names))
                    listOf(R.string.this_device to conflict.mine, R.string.other_device to conflict.theirs).forEachIndexed { i, (whose, version) ->
                        val other = if (i == 0) conflict.theirs else conflict.mine
                        Grouped(i, 2) {
                            Column(Modifier.padding(16.dp), Arrangement.spacedBy(8.dp)) {
                                Text(stringResource(whose), style = MaterialTheme.typography.titleMedium)
                                Text(format.timestamp(version.envelope.recordedAt), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                val form = forms[version.body.kind()]
                                if (form != null) Differences(form, version.body, other.body, data.names) else Text(format.subtitle(version.body))
                                OutlinedButton({ model.keep(conflict, i == 0) }, enabled = !busy) { Text(stringResource(R.string.keep_this)) }
                            }
                        }
                    }
                }
            }
        }
    }
}
