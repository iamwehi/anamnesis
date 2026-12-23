package app.anamnesis.ui.screens

import androidx.compose.material.icons.rounded.PhonelinkErase
import uniffi.anamnesis_ffi.AppException
import androidx.compose.material.icons.rounded.Add
import app.anamnesis.ui.kit.MainAction
import uniffi.anamnesis_ffi.PasskeyInfo
import app.anamnesis.text.UiText
import app.anamnesis.data.Backend
import androidx.compose.material.icons.rounded.Fingerprint
import androidx.activity.compose.LocalActivity
import android.app.Activity
import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Alarm
import androidx.compose.material.icons.rounded.CallSplit
import androidx.compose.material.icons.rounded.CloudDone
import androidx.compose.material.icons.rounded.CloudOff
import androidx.compose.material.icons.rounded.Devices
import androidx.compose.material.icons.rounded.DoneAll
import androidx.compose.material.icons.rounded.Key
import androidx.compose.material.icons.rounded.Sync
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.AnamnesisApp
import app.anamnesis.BuildConfig
import app.anamnesis.R
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.id
import app.anamnesis.data.kind
import app.anamnesis.data.names
import app.anamnesis.forms.forms
import app.anamnesis.security.LocalAppLock
import app.anamnesis.text.label
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.ActionModel
import app.anamnesis.ui.Load
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.LocalAccount
import app.anamnesis.ui.LocalSettings
import app.anamnesis.ui.ScreenModel
import app.anamnesis.ui.kit.Blank
import app.anamnesis.ui.kit.ColumnPage
import app.anamnesis.ui.kit.Confirm
import app.anamnesis.ui.kit.Grouped
import app.anamnesis.ui.kit.Item
import app.anamnesis.ui.kit.Labelled
import app.anamnesis.ui.kit.ListPage
import app.anamnesis.ui.kit.MainButton
import app.anamnesis.ui.kit.Notice
import app.anamnesis.ui.kit.SectionTitle
import app.anamnesis.ui.kit.SwitchRow
import app.anamnesis.ui.kit.TextInput
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import uniffi.anamnesis_core.Record
import uniffi.anamnesis_ffi.RecordConflict
import uniffi.anamnesis_ffi.RecordProblem
import uniffi.anamnesis_ffi.SecureStore
import uniffi.anamnesis_ffi.SyncStatus

class SettingsModel(repo: HealthRepository) : ScreenModel<SettingsModel.Data>(repo) {
    class Data(val sync: SyncStatus, val fingerprint: String?)

    override suspend fun load() = Data(repo.syncStatus(), repo.fingerprint())

    fun signOut() = act { repo.signOutAndErase() }
}

@Composable
fun SettingsScreen() {
    val door = LocalAccount.current
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val settings = LocalSettings.current
    val lock = LocalAppLock.current
    val context = LocalContext.current
    val app = context.applicationContext as? AnamnesisApp
    val scope = rememberCoroutineScope()
    val backend = LocalBackend.current
    val model = viewModel { SettingsModel(repo) }
    val state by model.state.collectAsStateWithLifecycle()
    val doses by settings.doseReminders.collectAsStateWithLifecycle()
    val checkIns by settings.checkInReminders.collectAsStateWithLifecycle()
    val locked by settings.appLock.collectAsStateWithLifecycle()
    val outside = rememberOutsideSettings()
    var signingOut by remember { mutableStateOf(false) }
    var onTime by remember { mutableStateOf(true) }
    var mayNotify by remember { mutableStateOf(true) }
    fun check() {
        onTime = app?.reminders?.canBeOnTime() ?: true
        mayNotify = Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU || ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED
    }
    LifecycleResumeEffect(Unit) {
        check()
        onPauseOrDispose {}
    }
    val askNotify = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { check() }
    fun remind(on: Boolean, save: (Boolean) -> Unit) {
        save(on)
        if (on && !mayNotify && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) askNotify.launch(Manifest.permission.POST_NOTIFICATIONS)
        app?.scope?.launch { app.keepUp() }
    }
    ListPage(stringResource(R.string.settings), nav::back, state, model) { data ->
        item { SectionTitle(stringResource(R.string.reminders)) }
        item { Grouped(0, 2) { SwitchRow(stringResource(R.string.remind_doses), doses, { remind(it, settings::setDoseReminders) }, support = stringResource(R.string.remind_doses_help)) } }
        item { Grouped(1, 2) { SwitchRow(stringResource(R.string.remind_check_ins), checkIns, { remind(it, settings::setCheckInReminders) }) } }
        if ((doses || checkIns) && !mayNotify) item(key = "notify") {
            Notice(stringResource(R.string.notifications_off), Icons.Rounded.Warning, Modifier.padding(top = 8.dp), action = stringResource(R.string.open_settings), onAction = {
                context.startActivity(Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName))
            })
        }
        if ((doses || checkIns) && !onTime && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) item(key = "exact") {
            Notice(stringResource(R.string.reminders_late), Icons.Rounded.Alarm, Modifier.padding(top = 8.dp), action = stringResource(R.string.allow_on_time), onAction = {
                context.startActivity(Intent(Settings.ACTION_REQUEST_SCHEDULE_EXACT_ALARM, Uri.fromParts("package", context.packageName, null)))
            })
        }

        outsideSettings(outside)

        item { SectionTitle(stringResource(R.string.privacy)) }
        item {
            val possible = lock?.available() == true
            Grouped(0, 2) {
                SwitchRow(
                    stringResource(R.string.app_lock), locked,
                    { on -> scope.launch { if (lock?.ask(if (on) R.string.app_lock_on else R.string.app_lock_off) == true) settings.setAppLock(on).also { app?.scope?.launch { app.keepUp() } } } },
                    support = stringResource(if (possible || locked) R.string.app_lock_help else R.string.app_lock_impossible), enabled = possible || locked,
                )
            }
        }
        item { Item(stringResource(R.string.access), 1, 2, stringResource(R.string.access_help), icon = Icons.Rounded.Devices) { nav.to("access") } }

        item { SectionTitle(stringResource(R.string.account)) }
        item {
            val format = rememberFormat()
            val status = data.sync.problem?.let { stringResource(R.string.sync_problem) } ?: data.sync.lastSynced?.let { stringResource(R.string.synced_at, format.timestamp(it)) } ?: stringResource(R.string.never_synced)
            Item(stringResource(R.string.sync), 0, 6, status, icon = Icons.Rounded.Sync) { nav.to("sync") }
        }
        item { Grouped(1, 6) { Labelled(stringResource(R.string.server), repo.serverUrl, Modifier.padding(16.dp)) } }
        item {
            Grouped(2, 6) {
                Column(Modifier.padding(16.dp), Arrangement.spacedBy(4.dp)) {
                    Labelled(stringResource(R.string.account_words), data.fingerprint ?: stringResource(R.string.unknown))
                    Text(stringResource(R.string.account_words_help), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
        item { Item(stringResource(R.string.passkeys), 3, 6, stringResource(R.string.passkeys_help), icon = Icons.Rounded.Fingerprint) { nav.to("passkeys") } }
        item { Item(stringResource(R.string.new_words), 4, 6, stringResource(R.string.new_words_help), icon = Icons.Rounded.Key, onClick = door.move) }
        item { Item(stringResource(R.string.stolen), 5, 6, stringResource(R.string.stolen_help), icon = Icons.Rounded.PhonelinkErase, onClick = door.stolen) }

        item { SectionTitle(stringResource(R.string.leaving)) }
        item { Item(stringResource(R.string.sign_out), 0, 2, stringResource(R.string.sign_out_help)) { signingOut = true } }
        item { Item(stringResource(R.string.delete_account), 1, 2, stringResource(R.string.delete_account_help)) { nav.to("delete-account") } }
        item { Text(stringResource(R.string.about, BuildConfig.VERSION_NAME), Modifier.padding(16.dp, 24.dp), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
    }
    outside.Dialogs()
    if (signingOut) {
        val waiting = (state as? Load.Ready)?.value?.sync?.waiting?.toInt() ?: 0
        val text = stringResource(R.string.sign_out_text) + if (waiting > 0) "\n\n" + pluralStringResource(R.plurals.sign_out_waiting, waiting, waiting) else "" +
            if (settings.calendar.value) "\n\n" + stringResource(if (outside.allowed) R.string.sign_out_calendar else R.string.sign_out_calendar_stays) else ""
        Confirm(stringResource(R.string.sign_out), text, stringResource(R.string.sign_out_confirm), onDismiss = { signingOut = false }) {
            model.signOut()
        }
    }
}

class PasskeysModel(repo: HealthRepository) : ScreenModel<List<PasskeyInfo>>(repo) {
    override suspend fun load() = repo.passkeys()

    fun add(backend: Backend, activity: Activity) = act(done = ::reload) {
        val request = repo.beginAddPasskey()
        val unlocks = repo.finishAddPasskey(request.ceremony, backend.passkeys.create(activity, request.optionsJson))
        say(UiText(if (unlocks) R.string.passkey_added else R.string.passkey_added_sign_in_only))
    }

    fun remove(passkey: PasskeyInfo) = act(done = ::reload) { repo.removePasskey(passkey.id) }
}

@Composable
fun PasskeysScreen() {
    val backend = LocalBackend.current
    val nav = LocalNav.current
    val activity = LocalActivity.current
    val lock = LocalAppLock.current
    val scope = rememberCoroutineScope()
    val format = rememberFormat()
    val model = viewModel { PasskeysModel(backend.repository) }
    val state by model.state.collectAsStateWithLifecycle()
    var removing by remember { mutableStateOf<PasskeyInfo?>(null) }
    ListPage(
        stringResource(R.string.passkeys), nav::back, state, model,
        floating = {
            MainAction(stringResource(R.string.add_passkey), Icons.Rounded.Add) {
                scope.launch { if (activity != null && (lock == null || lock.confirm(R.string.confirm_approve))) model.add(backend, activity) }
            }
        },
    ) { passkeys ->
        item { Text(stringResource(R.string.passkeys_text), Modifier.padding(4.dp, 0.dp, 4.dp, 12.dp), style = MaterialTheme.typography.bodyMedium) }
        if (passkeys.isEmpty()) item { Notice(stringResource(R.string.no_passkeys), Icons.Rounded.Warning, serious = true) }
        passkeys.forEachIndexed { i, passkey ->
            item(key = passkey.id) {
                Grouped(i, passkeys.size) {
                    Column(Modifier.padding(16.dp), Arrangement.spacedBy(2.dp)) {
                        Text(passkey.name, style = MaterialTheme.typography.titleMedium)
                        Text(stringResource(if (passkey.unlocks) R.string.passkey_unlocks else R.string.passkey_signs_in), style = MaterialTheme.typography.bodyMedium)
                        Text(stringResource(R.string.added_on, format.timestamp(passkey.createdAt)), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        Text(
                            passkey.lastUsedAt?.let { stringResource(R.string.last_used, format.timestamp(it)) } ?: stringResource(R.string.never_used),
                            style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        TextButton({ removing = passkey }) { Text(stringResource(R.string.remove_passkey), color = MaterialTheme.colorScheme.error) }
                    }
                }
            }
        }
    }
    removing?.let { passkey ->
        val last = (state as? Load.Ready)?.value?.size == 1
        val text = stringResource(R.string.remove_passkey_text) + if (last) "\n\n" + stringResource(R.string.remove_last_passkey) else ""
        Confirm(stringResource(R.string.remove_passkey_title, passkey.name), text, stringResource(R.string.remove_passkey), onDismiss = { removing = null }) {
            scope.launch { if (lock == null || lock.confirm(R.string.remove_passkey)) model.remove(passkey) }
        }
    }
}

class DeleteAccountModel(private val repo: HealthRepository) : ActionModel() {
    fun delete() = act { repo.deleteAccount() }
}

@Composable
fun DeleteAccountScreen() {
    val repo = LocalBackend.current.repository
    val nav = LocalNav.current
    val model = viewModel { DeleteAccountModel(repo) }
    ColumnPage(stringResource(R.string.delete_account), nav::back, model) {
        DeleteAccount(model, model::delete) {
            Text(stringResource(R.string.delete_account_export), style = MaterialTheme.typography.bodyLarge)
            OutlinedButton({ nav.to("summary") }) { Text(stringResource(R.string.summary)) }
        }
    }
}

/** What deleting means, and the button that needs a typed word first. Also used before the records are unlocked. */
@Composable
fun DeleteAccount(model: ActionModel, delete: () -> Unit, advice: @Composable () -> Unit) {
    val lock = LocalAppLock.current
    val scope = rememberCoroutineScope()
    val busy by model.busy.collectAsStateWithLifecycle()
    var typed by rememberSaveable { mutableStateOf("") }
    val word = stringResource(R.string.delete_word)
    Notice(stringResource(R.string.delete_account_text), Icons.Rounded.Warning, title = stringResource(R.string.delete_account_title), serious = true)
    advice()
    TextInput(stringResource(R.string.delete_type, word), typed, { typed = it }, capital = KeyboardCapitalization.Characters)
    Button(
        {
            scope.launch {
                if (lock == null || lock.confirm(R.string.delete_account)) delete()
            }
        },
        Modifier.fillMaxWidth(), enabled = !busy && typed.trim() == word,
        colors = ButtonDefaults.buttonColors(MaterialTheme.colorScheme.error, MaterialTheme.colorScheme.onError),
    ) { Text(stringResource(if (busy) R.string.deleting else R.string.delete_account_button)) }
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
        status.problem?.let { problem -> item(key = "problem") { Notice(problem, Icons.Rounded.CloudOff, Modifier.padding(top = 12.dp), title = stringResource(R.string.sync_problem), serious = true) } }
        if (status.problem != null) item(key = "problem-access") { Item(stringResource(R.string.access), support = stringResource(R.string.problem_access_help), icon = Icons.Rounded.Devices) { nav.to("access") } }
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
