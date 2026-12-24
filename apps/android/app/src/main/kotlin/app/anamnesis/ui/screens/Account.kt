package app.anamnesis.ui.screens

import androidx.compose.material.icons.rounded.Description
import androidx.compose.ui.platform.LocalContext
import android.text.format.Formatter
import uniffi.anamnesis_ffi.OlderFiles
import app.anamnesis.data.Losses
import androidx.compose.runtime.setValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateOf
import kotlinx.coroutines.launch
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.CoroutineScope
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.ui.Modifier
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.runtime.DisposableEffect
import androidx.compose.ui.platform.LocalView
import uniffi.anamnesis_ffi.AppException
import app.anamnesis.ui.kit.Confirm
import app.anamnesis.data.protected
import app.anamnesis.data.confirm
import app.anamnesis.data.OneMoreUse
import app.anamnesis.data.prove
import app.anamnesis.data.addPasskey
import android.app.Activity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.R
import app.anamnesis.data.Backend
import app.anamnesis.ui.ActionModel
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.LocalNav
import app.anamnesis.ui.kit.ColumnPage
import app.anamnesis.ui.kit.MainButton
import app.anamnesis.ui.kit.Notice
import app.anamnesis.ui.kit.OtherButton
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

/** Adding a passkey, signing out everywhere else, and deleting the account. Each asks for the passkey first. */
class AccountModel(private val backend: Backend) : ActionModel() {
    sealed interface Step {
        data object Explain : Step
        /** Nobody could read these records after signing out everywhere else. Nothing has happened yet. */
        class Lost(val what: Losses) : Step
        /** The new passkey has to be used once before it opens the records. */
        data object Confirm : Step
        /** The others are signed out. These records are left, and nobody can read them. */
        class Unreadable(val records: List<String>) : Step
        /** Files that only older versions name. The person never sees them, but they are on the server. */
        class Older(val files: List<OlderFiles>) : Step
        data object Done : Step
    }

    private val repo = backend.repository
    private val _step = MutableStateFlow<Step>(Step.Explain)
    val step: StateFlow<Step> = _step

    /** Kept so that closing the sheet does not lose the new passkey. */
    private var use: OneMoreUse? = null

    fun restart() { letGo(); use = null; _step.value = Step.Explain }

    private fun made(next: OneMoreUse?) {
        use = next
        _step.value = if (next == null) Step.Done else Step.Confirm
    }

    /** The server went back to an older copy. Now everyone else has to be signed out first. */
    private val _restored = MutableStateFlow(false)
    val restored: StateFlow<Boolean> = _restored
    private suspend fun making(make: suspend () -> OneMoreUse?) {
        try { made(make()) } catch (_: AppException.ServerRestored) { use = null; _restored.value = true; _step.value = Step.Explain }
    }

    fun addPasskey(activity: Activity) = act { making { backend.addPasskey(activity) } }

    /** After a failure the request cannot be used again. Only closing the sheet or being offline keeps it. */
    fun confirm(activity: Activity) {
        val now = use ?: return restart()
        act(failed = { if (it !is AppException.Offline) restart() }) { making { backend.confirm(activity, now) } }
    }

    /** Always asks for the passkey, unless the person used it just now on the page before. */
    fun signOutElsewhere(activity: Activity, justUsed: Boolean = false) = act {
        if (!justUsed) signIn(activity)
        check(activity, Losses.NONE)
    }

    /** `lost` is what was on the screen. If it grew since, the person is asked again. */
    fun signOutAnyway(activity: Activity, lost: Losses) = act { check(activity, lost) }

    private suspend fun signIn(activity: Activity) = try {
        backend.prove(activity)
    } catch (_: AppException.OthersMustSignOut) {
        // The sign-in counts, and this is what it asks for.
    } catch (_: AppException.ServerRestored) {
        // The same.
    }

    /** After a break this goes on where it was, or needs the passkey and starts again. */
    private suspend fun check(activity: Activity, agreed: Losses) = try {
        go(agreed)
    } catch (_: AppException.PasskeyNeeded) {
        signIn(activity)
        go(agreed)
    }

    private suspend fun go(agreed: Losses) {
        holding = true
        val lost = repo.unreadableRecords()
        if (!lost.within(agreed)) {
            _step.value = Step.Lost(lost)
            return
        }
        repo.signOutElsewhere()
        holding = false
        val left = if (agreed != Losses.NONE) repo.lostRecords() else emptyList()
        older = try { repo.olderFiles() } catch (_: AppException) { emptyList() } // They stay, and are offered the next time.
        _step.value = if (left.isEmpty()) last() else Step.Unreadable(left)
    }

    private var older = emptyList<OlderFiles>()
    private fun last(): Step = if (older.isEmpty()) Step.Done else Step.Older(older)
    fun keepOlder() { older = emptyList(); _step.value = Step.Done }
    fun deleteOlder(document: String) = act {
        repo.deleteOlderFiles(document)
        older = older.filter { it.document != document }
        _step.value = last()
    }

    /** From the check on, the person's other phones cannot send anything. */
    private var holding = false

    /** The person left before the end. Goes on without the page, and is not worth an error: it also ends by itself. */
    fun letGo() {
        if (!holding) return
        holding = false
        CoroutineScope(Dispatchers.Main.immediate).launch { try { repo.cancelSignOutElsewhere() } catch (_: AppException) {} }
    }
    override fun onCleared() = letGo()

    fun keepUnreadable() { _step.value = last() }
    fun deleteUnreadable(records: List<String>) = act {
        var left = records
        try {
            for (record in records) {
                repo.deleteForever(record)
                left = left - record
            }
        } finally {
            _step.value = if (left.isEmpty()) last() else Step.Unreadable(left)
        }
    }

    /** The session changes then, so the page about the deletion opens by itself. */
    fun delete(activity: Activity) = act {
        backend.prove(activity)
        backend.protected(activity) { repo.deleteAccount() }
    }
}

@Composable
private fun Say(text: Int) = Text(stringResource(text), style = MaterialTheme.typography.bodyLarge)

@Composable
fun AddPasskeyScreen() {
    val backend = LocalBackend.current
    val nav = LocalNav.current
    val activity = LocalActivity.current
    val model = viewModel { AccountModel(backend) }
    val step by model.step.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    val restored by model.restored.collectAsStateWithLifecycle()
    if (restored) return SignOutElsewhere(model, R.string.restored_text, nav::back, addPasskey = null, title = R.string.restored_title)
    ColumnPage(stringResource(R.string.add_passkey), nav::back, model) {
        if (step == AccountModel.Step.Done) {
            Notice(stringResource(R.string.passkey_added), Icons.Rounded.CheckCircle)
            MainButton(stringResource(R.string.done), onClick = nav::back)
        } else if (step == AccountModel.Step.Confirm) {
            Text(stringResource(R.string.one_more_time), style = MaterialTheme.typography.headlineSmall)
            MainButton(stringResource(R.string.go_on), busy) { activity?.let(model::confirm) }
        } else {
            Say(R.string.add_passkey_text)
            MainButton(stringResource(R.string.add_passkey), busy) { activity?.let(model::addPasskey) }
        }
    }
}

@Composable
fun SignOutElsewhereScreen() {
    val backend = LocalBackend.current
    val nav = LocalNav.current
    val model = viewModel { AccountModel(backend) }
    SignOutElsewhere(model, null, nav::back, addPasskey = { nav.replace("add-passkey") })
}

/** `reason` is set when something else asks for this first. After a sign-in the passkey was used just now. */
@Composable
fun SignOutElsewhere(model: AccountModel, reason: Int?, onClose: () -> Unit, addPasskey: (() -> Unit)?, justUsed: Boolean = reason != null, title: Int = R.string.sign_out_elsewhere) {
    val activity = LocalActivity.current
    val step by model.step.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    // Everything is locked anew, which takes a while. Leaving the page would stop it halfway.
    val close = { model.letGo(); onClose() }.takeUnless { busy }
    when (val now = step) {
        AccountModel.Step.Explain, AccountModel.Step.Confirm -> ColumnPage(stringResource(title), close, model) {
            BackHandler { close?.invoke() }
            Say(reason ?: R.string.elsewhere_text)
            Notice(stringResource(R.string.elsewhere_warning), Icons.Rounded.Warning)
            if (busy) StayHere()
            MainButton(stringResource(R.string.sign_out_elsewhere), busy) { activity?.let { model.signOutElsewhere(it, justUsed) } }
        }
        is AccountModel.Step.Lost -> ColumnPage(stringResource(R.string.lost_title), close, model) {
            BackHandler { close?.invoke() }
            val (records, files) = now.what
            if (records > 0) Notice(pluralStringResource(R.plurals.lost_text, records, records), Icons.Rounded.Warning, serious = true)
            if (files > 0) Notice(pluralStringResource(R.plurals.lost_files, files, files), Icons.Rounded.Warning, serious = true)
            Say(R.string.lost_other)
            if (busy) StayHere()
            MainButton(stringResource(R.string.lost_stop), enabled = !busy) { close?.invoke() }
            OtherButton(stringResource(R.string.lost_go_on), !busy) { activity?.let { model.signOutAnyway(it, now.what) } }
        }
        is AccountModel.Step.Unreadable -> ColumnPage(stringResource(R.string.elsewhere_done), null, model) {
            var asking by remember { mutableStateOf(false) }
            BackHandler { if (!busy) model.keepUnreadable() }
            Text(pluralStringResource(R.plurals.nobody_reads, now.records.size, now.records.size), style = MaterialTheme.typography.headlineSmall)
            Say(R.string.nobody_reads_text)
            MainButton(stringResource(R.string.nobody_reads_delete), busy, serious = true) { asking = true }
            OtherButton(stringResource(R.string.nobody_reads_keep), !busy, model::keepUnreadable)
            if (asking) Confirm(stringResource(R.string.delete_forever), stringResource(R.string.nobody_reads_text), stringResource(R.string.nobody_reads_delete), onDismiss = { asking = false }) { model.deleteUnreadable(now.records) }
        }
        is AccountModel.Step.Older -> ColumnPage(stringResource(R.string.elsewhere_done), null, model) {
            var asking by remember { mutableStateOf<OlderFiles?>(null) }
            val context = LocalContext.current
            BackHandler { if (!busy) model.keepOlder() }
            Text(stringResource(R.string.older_files_title), style = MaterialTheme.typography.headlineSmall)
            Say(R.string.older_files_text)
            now.files.forEach { old ->
                val count = pluralStringResource(R.plurals.older_files, old.files.toInt(), old.files.toInt(), Formatter.formatShortFileSize(context, old.bytes.toLong()))
                Notice(count, Icons.Rounded.Description, title = old.title ?: stringResource(R.string.kind_document), action = stringResource(R.string.delete), onAction = { if (!busy) asking = old })
            }
            MainButton(stringResource(R.string.older_files_keep), busy, onClick = model::keepOlder)
            asking?.let { old -> Confirm(stringResource(R.string.delete_forever), stringResource(R.string.older_files_confirm), stringResource(R.string.delete), onDismiss = { asking = null }) { model.deleteOlder(old.document) } }
        }
        AccountModel.Step.Done -> ColumnPage(stringResource(R.string.elsewhere_done), null, model) {
            BackHandler(onBack = onClose)
            Say(R.string.elsewhere_done_text)
            Notice(stringResource(R.string.elsewhere_password), Icons.Rounded.Warning)
            MainButton(stringResource(R.string.done), onClick = onClose)
            addPasskey?.let { OtherButton(stringResource(R.string.add_passkey), onClick = it) }
        }
    }
}

/** The screen stays on, because the phone may stop an app that is not seen. */
@Composable
private fun StayHere() {
    val view = LocalView.current
    DisposableEffect(view) {
        view.keepScreenOn = true
        onDispose { view.keepScreenOn = false }
    }
    LinearProgressIndicator(Modifier.fillMaxWidth())
    Text(stringResource(R.string.elsewhere_wait), Modifier.semantics { liveRegion = LiveRegionMode.Polite }, style = MaterialTheme.typography.titleMedium)
}

/** Signing out could not send everything. Nothing is erased until the person agrees. */
@Composable
fun LoseUnsent(onDismiss: () -> Unit, onConfirm: () -> Unit) =
    Confirm(stringResource(R.string.unsent_title), stringResource(R.string.unsent_text), stringResource(R.string.unsent_confirm), onDismiss = onDismiss, onConfirm = onConfirm)

@Composable
fun DeleteAccountScreen() {
    val backend = LocalBackend.current
    val nav = LocalNav.current
    val activity = LocalActivity.current
    val model = viewModel { AccountModel(backend) }
    val busy by model.busy.collectAsStateWithLifecycle()
    ColumnPage(stringResource(R.string.delete_account), nav::back, model) {
        Say(R.string.delete_account_text)
        Notice(stringResource(R.string.delete_account_undo), Icons.Rounded.Warning)
        MainButton(stringResource(R.string.delete_account_button), busy, serious = true) { activity?.let(model::delete) }
        OtherButton(stringResource(R.string.delete_account_save), !busy) { nav.to("summary") }
    }
}
