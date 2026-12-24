package app.anamnesis.ui.screens

import app.anamnesis.data.trySignOut
import app.anamnesis.data.signUp
import app.anamnesis.data.protected
import app.anamnesis.data.confirm
import app.anamnesis.data.OneMoreUse
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.compose.foundation.layout.heightIn
import app.anamnesis.ui.kit.OtherButton
import app.anamnesis.data.addPasskey
import org.json.JSONException
import org.json.JSONObject
import app.anamnesis.text.rememberFormat
import uniffi.anamnesis_ffi.AppException
import android.app.Activity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.anamnesis.R
import app.anamnesis.data.Backend
import app.anamnesis.ui.ActionModel
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.kit.ColumnPage
import app.anamnesis.ui.kit.Confirm
import app.anamnesis.ui.kit.MainButton
import app.anamnesis.ui.kit.TextInput
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import uniffi.anamnesis_ffi.SessionState

class OnboardingModel(private val backend: Backend) : ActionModel() {
    enum class Step { WELCOME, ABOUT_PASSKEY, CONFIRM, FIRST_SCAN, ADD_PASSKEY, OTHERS, RESTORED, ENDED, UNREADABLE, UNAVAILABLE }

    data class State(
        val step: Step? = null,
        /** The main screens are open. */
        val finished: Boolean = false, val server: String = "",
        val session: SessionState = SessionState.NO_ACCOUNT,
        val closesAt: Long? = null,
        /** The page to open first: the scan after signing up, or what came in while the server was out of date. */
        val first: String? = null,
    )

    private val repo = backend.repository
    private val _state = MutableStateFlow(State(server = repo.serverUrl))
    val state: StateFlow<State> = _state

    /** The person chose to look at the records first. Not asked again until the app is opened anew or the state changes. */
    private var later: SessionState? = null

    private fun go(step: Step) = _state.update { it.copy(step = step, finished = false) }

    /** Also notices a session that was ended from elsewhere, or came back. */
    fun sessionIs(session: SessionState?) {
        val s = _state.value
        val changed = session != null && session != s.session
        if (s.step == null && !s.finished || changed && (s.finished || s.step == Step.ENDED)) begin()
    }

    /** Works out where the person is. Also run when the session changes, such as after signing out. */
    fun begin(elsewhereDone: Boolean = false) = act(failed = { go(if (it is AppException.LocalDataLost) Step.UNREADABLE else Step.UNAVAILABLE) }) {
        val session = repo.state()
        if (later != session) later = null
        val now = State(session = session, closesAt = repo.closingDate(), server = repo.serverUrl)
        _state.value = when {
            session == SessionState.NO_ACCOUNT -> now.copy(step = Step.WELCOME)
            session == SessionState.READY && isNew -> now.copy(step = Step.FIRST_SCAN).also { isNew = false }
            session == SessionState.READY || later != null -> now.copy(finished = true, first = "late".takeIf { elsewhereDone && repo.lateEntries().isNotEmpty() })
            else -> now.copy(step = Step.ENDED)
        }
    }

    /** From the banner in the main screens. */
    fun open() { later = null; begin() }
    fun toRecords() { later = _state.value.session; _state.update { it.copy(finished = true, step = null) } }

    fun aboutPasskey() = go(Step.ABOUT_PASSKEY)
    fun welcome() = go(Step.WELCOME)

    /** A new account starts with its first document. */
    private var isNew = false
    fun signUp(activity: Activity) { isNew = true; made { backend.signUp(activity) } }
    fun toScan() { _state.update { it.copy(step = null, finished = true, first = "scan") } }
    fun wentFirst() = _state.update { it.copy(first = null) }

    /** Kept while the page asks for one more use, so closing the sheet does not lose the new passkey. */
    private var use: OneMoreUse? = null

    /** `make` makes or uses a passkey, and tells whether it has to be used once more first. */
    private fun made(make: suspend () -> OneMoreUse?) {
        var restored = false
        act(done = { if (restored) go(Step.RESTORED) else if (use == null) begin() else go(Step.CONFIRM) }) {
            use = try { make() } catch (_: AppException.ServerRestored) { restored = true; null }
        }
    }

    fun confirm(activity: Activity) {
        val now = use ?: return begin()
        // After a failure this request cannot be used again. Only closing the sheet keeps it.
        var restored = false
        act(done = { if (restored) go(Step.RESTORED) else if (use == null) begin() }, failed = { if (it !is AppException.Offline) { use = null; begin() } }) {
            use = try { backend.confirm(activity, now) } catch (_: AppException.ServerRestored) { restored = true; null }
        }
    }

    /** For a new phone, and for one whose access has ended. Changes that were not sent yet stay on it. */
    fun signIn(activity: Activity) {
        isNew = false
        var elsewhere = false
        var first: Step? = null
        act(done = { if (first != null) go(first!!) else if (elsewhere) go(Step.ADD_PASSKEY) else begin() }) {
            val request = repo.beginSignIn()
            val credential = backend.passkeys.get(activity, request.optionsJson)
            try {
                elsewhere = repo.finishSignIn(request.ceremony, credential) == SessionState.READY && fromAnotherDevice(credential)
                // Signing in does not fetch the records. A failure shows on Home, and they are fetched again later.
                try { repo.sync() } catch (_: AppException) {}
            } catch (_: AppException.OthersMustSignOut) {
                first = Step.OTHERS
            } catch (_: AppException.ServerRestored) {
                first = Step.RESTORED
            }
        }
    }

    fun addPasskey(activity: Activity) = made { backend.addPasskey(activity) }

    fun keepAccount(activity: Activity) = act(done = { begin() }) {
        backend.protected(activity) { repo.keepAccount() }
    }

    /** Asked for sign-out, but some changes are only on this phone. */
    private val _unsent = MutableStateFlow(false)
    val unsent: StateFlow<Boolean> = _unsent
    fun stay() { _unsent.value = false }
    fun leave(loseUnsent: Boolean) = act(done = { if (!_unsent.value) begin() }) {
        _unsent.value = false
        _unsent.value = !repo.trySignOut(loseUnsent)
    }

    fun eraseUnreadable() = act(done = { begin() }) { repo.eraseUnreadableData() }

    fun useServer(url: String, done: () -> Unit) = act(done) {
        repo.useServer(url)
        _state.update { it.copy(server = repo.serverUrl) }
    }
}

/** True when the passkey came from another phone through the system's own sheet, so this phone has none yet. */
fun fromAnotherDevice(credentialJson: String): Boolean = try {
    JSONObject(credentialJson).optString("authenticatorAttachment") == "cross-platform"
} catch (_: JSONException) {
    false
}

/** A server address the app will accept. Plain http only for a computer on the desk. */
fun serverAddress(text: String): String? {
    val url = text.trim().trimEnd('/')
    val uri = try { java.net.URI(url) } catch (_: java.net.URISyntaxException) { return null }
    if (uri.host.isNullOrBlank() || uri.userInfo != null || uri.query != null || uri.fragment != null) return null
    val local = uri.host in setOf("localhost", "127.0.0.1", "10.0.2.2")
    return url.takeIf { uri.scheme == "https" || (uri.scheme == "http" && local) }
}

@Composable
fun Onboarding(model: OnboardingModel) {
    val state by model.state.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    val activity = LocalActivity.current
    when (state.step) {
        null -> {}
        OnboardingModel.Step.WELCOME -> Intro(state.server, model, busy, model::aboutPasskey) { activity?.let(model::signIn) }
        OnboardingModel.Step.ABOUT_PASSKEY -> AboutPasskey(model, busy, model::welcome) { activity?.let(model::signUp) }
        OnboardingModel.Step.FIRST_SCAN -> FirstScan(model, model::toScan, { model.begin() })
        OnboardingModel.Step.CONFIRM -> ColumnPage(stringResource(R.string.almost_done), null, model) {
            BackHandler {}
            Text(stringResource(R.string.one_more_time), style = MaterialTheme.typography.headlineSmall)
            MainButton(stringResource(R.string.go_on), busy) { activity?.let(model::confirm) }
        }
        OnboardingModel.Step.ADD_PASSKEY -> ColumnPage(stringResource(R.string.passkey_here_title), null, model) {
            BackHandler(onBack = { model.begin() })
            Text(stringResource(R.string.passkey_here), style = MaterialTheme.typography.bodyLarge)
            MainButton(stringResource(R.string.passkey_here_button), busy) { activity?.let(model::addPasskey) }
            OtherButton(stringResource(R.string.not_now), !busy, { model.begin() })
        }
        OnboardingModel.Step.OTHERS, OnboardingModel.Step.RESTORED -> {
            val backend = LocalBackend.current
            val account = viewModel(key = "others") { AccountModel(backend) }
            fun close() { val done = account.step.value == AccountModel.Step.Done; account.restart(); model.begin(done) }
            if (state.step == OnboardingModel.Step.OTHERS) SignOutElsewhere(account, R.string.others_must_sign_out, ::close, addPasskey = null)
            // Only the person starts this. Until then the records stay here and nothing is sent.
            else SignOutElsewhere(account, R.string.restored_text, ::close, addPasskey = null, title = R.string.restored_title)
        }
        OnboardingModel.Step.ENDED -> Ended(state, model, busy, activity)
        OnboardingModel.Step.UNREADABLE -> ColumnPage(stringResource(R.string.unreadable_data_title), null, model) {
            var erasing by remember { mutableStateOf(false) }
            Text(stringResource(R.string.unreadable_data_text), style = MaterialTheme.typography.bodyLarge)
            MainButton(stringResource(R.string.try_again), busy, onClick = { model.begin() })
            OtherButton(stringResource(R.string.erase_here), !busy) { erasing = true }
            if (erasing) Confirm(stringResource(R.string.erase_here), stringResource(R.string.erase_here_text), stringResource(R.string.erase_here_confirm), onDismiss = { erasing = false }, onConfirm = model::eraseUnreadable)
        }
        OnboardingModel.Step.UNAVAILABLE -> ColumnPage(stringResource(R.string.unavailable_title), null, model) {
            Text(stringResource(R.string.unavailable_text), style = MaterialTheme.typography.bodyLarge)
            MainButton(stringResource(R.string.try_again), busy, onClick = { model.begin() })
        }
    }
}

@Composable
fun ServerDialog(server: String, onUse: (String, () -> Unit) -> Unit, onClose: () -> Unit) {
    var url by rememberSaveable { mutableStateOf(server) }
    val good = serverAddress(url)
    AlertDialog(
        onClose,
        title = { Text(stringResource(R.string.server)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(stringResource(R.string.server_help))
                TextInput(stringResource(R.string.server_address), url, { url = it }, keyboard = KeyboardType.Uri, problem = if (good == null) R.string.problem_server else null)
            }
        },
        confirmButton = { TextButton({ good?.let { onUse(it, onClose) } }, enabled = good != null) { Text(stringResource(R.string.use_server)) } },
        dismissButton = { TextButton(onClose) { Text(stringResource(R.string.cancel)) } },
    )
}

@Composable
fun Point(icon: ImageVector, title: Int, text: Int) = Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
    Icon(icon, null, Modifier.size(28.dp), tint = MaterialTheme.colorScheme.primary)
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(stringResource(title), style = MaterialTheme.typography.titleMedium)
        Text(stringResource(text), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

fun endedTitle(session: SessionState): Int = when (session) {
    SessionState.CLOSING -> R.string.closing_title
    SessionState.LOG_CHANGED -> R.string.log_changed_title
    else -> R.string.access_ended_title
}

/** The server no longer lets this phone in. It only says so: nothing here is erased unless the person asks. */
@Composable
private fun Ended(state: OnboardingModel.State, model: OnboardingModel, busy: Boolean, activity: Activity?) {
    var erasing by remember { mutableStateOf(false) }
    val format = rememberFormat()
    ColumnPage(stringResource(endedTitle(state.session)), null, model) {
        if (state.session == SessionState.CLOSING) {
            state.closesAt?.let { Text(stringResource(R.string.closing_on, format.day(it)), style = MaterialTheme.typography.titleLarge) }
            Text(stringResource(R.string.closing_text), style = MaterialTheme.typography.bodyLarge)
            MainButton(stringResource(R.string.keep_account), busy) { activity?.let(model::keepAccount) }
        } else {
            Text(stringResource(if (state.session == SessionState.LOG_CHANGED) R.string.log_changed_text else R.string.access_ended_text), style = MaterialTheme.typography.bodyLarge)
            MainButton(stringResource(R.string.sign_in_again), busy) { activity?.let(model::signIn) }
        }
        OtherButton(stringResource(R.string.see_records), !busy, model::toRecords)
        TextButton({ erasing = true }, Modifier.fillMaxWidth().heightIn(min = 56.dp), enabled = !busy) { Text(stringResource(R.string.erase_here), style = MaterialTheme.typography.titleMedium) }
        if (erasing) Confirm(stringResource(R.string.erase_here), stringResource(R.string.erase_ended_text), stringResource(R.string.erase_here_confirm), onDismiss = { erasing = false }, onConfirm = { model.leave(false) })
        val unsent by model.unsent.collectAsStateWithLifecycle()
        if (unsent) LoseUnsent(model::stay) { model.leave(true) }
    }
}
