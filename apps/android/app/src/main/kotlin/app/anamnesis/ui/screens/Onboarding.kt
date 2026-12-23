package app.anamnesis.ui.screens

import app.anamnesis.text.rememberFormat
import kotlinx.coroutines.launch
import androidx.lifecycle.viewModelScope
import uniffi.anamnesis_ffi.SecureStoreException
import uniffi.anamnesis_ffi.SecureStore
import uniffi.anamnesis_ffi.AppException
import app.anamnesis.data.Cancelled
import android.app.Activity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Key
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.PhoneAndroid
import androidx.compose.material.icons.rounded.VerifiedUser
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.anamnesis.R
import app.anamnesis.data.Backend
import app.anamnesis.text.UiText
import app.anamnesis.ui.ActionModel
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.kit.ColumnPage
import app.anamnesis.ui.kit.Confirm
import app.anamnesis.ui.kit.Item
import app.anamnesis.ui.kit.MainButton
import app.anamnesis.ui.kit.NoScreenshots
import app.anamnesis.ui.kit.Notice
import app.anamnesis.ui.kit.QrCode
import app.anamnesis.ui.kit.TextInput
import kotlin.random.Random
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import uniffi.anamnesis_ffi.SessionState

/** Recovery words that were made but not yet confirmed as saved. Sealed like every other secret, then removed. */
const val PENDING_WORDS = "ui.pending-recovery-words"

class OnboardingModel(private val backend: Backend, private val random: Random = Random.Default) : ActionModel() {
    enum class Step { WELCOME, SIGN_UP, WORDS, CHECK, LOCKED, RECOVER, JOIN, COMPARE, TAMPERED, UNREADABLE, UNAVAILABLE, DELETE, ENDED, KEEP_ACCOUNT, DELETE_NOW, STOLEN, MOVE, RECONNECT }

    data class State(
        val step: Step? = null, val words: List<String> = emptyList(), val asked: List<Int> = emptyList(), val qr: String? = null,
        /** The six words to compare. */
        val fingerprint: String? = null,
        /** The main screens are open. */
        val finished: Boolean = false, val server: String = "",
        val session: SessionState = SessionState.NO_ACCOUNT,
        /** Where "back" leads from the steps above. */
        val home: Step = Step.WELCOME,
        /** This device has records of the account, so the main screens can be opened. */
        val hasRecords: Boolean = false,
        val closesAt: Long? = null,
        /** Goes up with every visit to a longer flow, so each starts fresh. */
        val visit: Int = 0,
        /** A page to open in the main screens. */
        val goTo: String? = null,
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
    fun begin() = act(failed = { go(if (it is AppException.LocalDataLost) Step.UNREADABLE else Step.UNAVAILABLE) }, done = ::resumeJoin) {
        val session = repo.state()
        val ready = session == SessionState.READY
        if (later != session) later = null
        val compare = if (ready) null else repo.joinToConfirm()
        val pending = if (ready || compare != null) null else repo.pendingJoin()
        val unfinished = when {
            later != null -> null
            repo.pendingKeyReplacement() != null -> Step.STOLEN
            ready && repo.pendingMove() != null -> Step.MOVE
            else -> null
        }
        val waiting = backend.secure.get(PENDING_WORDS)?.decodeToString()
        val home = when (session) {
            SessionState.NO_ACCOUNT, SessionState.READY -> Step.WELCOME
            SessionState.SIGNED_IN_LOCKED -> Step.LOCKED
            else -> Step.ENDED
        }
        val now = State(session = session, home = home, hasRecords = repo.fingerprint() != null, closesAt = repo.closingDate(), server = repo.serverUrl, visit = _state.value.visit + 1)
        _state.value = when {
            unfinished != null -> now.copy(step = unfinished)
            compare != null -> now.copy(step = Step.COMPARE, fingerprint = compare)
            pending != null -> now.copy(step = Step.JOIN, qr = pending)
            ready && waiting != null -> now.copy(step = Step.WORDS, words = waiting.split(' '))
            ready || later != null && now.hasRecords -> now.copy(finished = true)
            else -> now.copy(step = home)
        }
    }

    /** From a banner in the main screens. */
    fun open() { later = null; begin() }
    fun toRecords() { later = _state.value.session; _state.update { it.copy(finished = true, step = null) } }
    private fun visit(step: Step) = _state.update { it.copy(step = step, finished = false, visit = it.visit + 1) }
    fun stolen() = visit(Step.STOLEN)
    fun move() = visit(Step.MOVE)
    fun reconnect() = visit(Step.RECONNECT)
    /** After a longer flow. */
    fun leaveFlow(goTo: String? = null) {
        later = null
        act(done = { begin(); if (goTo != null) _state.update { it.copy(goTo = goTo) } }) {}
    }
    fun went() = _state.update { it.copy(goTo = null) }
    /** An unfinished flow goes on at the next start, or from the banner. */
    fun leaveForNow() = act(failed = { begin() }) {
        val session = repo.state()
        later = session
        _state.update { it.copy(session = session, finished = repo.fingerprint() != null, step = null, home = it.home) }
        if (!_state.value.finished) begin()
    }

    fun home() = _state.update { it.copy(step = it.home, qr = null) }
    fun keepAccount() = go(Step.KEEP_ACCOUNT)
    fun deleteNow() = go(Step.DELETE_NOW)
    fun cancelDeletion(words: String) = act(done = ::begin) { repo.cancelDeletion(tidyWords(words)) }
    fun deleteAccountNow(words: String) = act(done = ::begin) { repo.deleteAccountNow(tidyWords(words)) }

    fun startSignUp() = go(Step.SIGN_UP)
    fun welcome() = go(Step.WELCOME)
    fun askDelete() = go(Step.DELETE)
    fun recover() = go(Step.RECOVER)

    fun signUp(activity: Activity) = act {
        val request = repo.beginSignUp()
        val credential = backend.passkeys.create(activity, request.optionsJson)
        val account = repo.finishSignUp(request.ceremony, credential)
        val words = account.recoveryWords.trim().split(Regex("\\s+"))
        backend.secure.keepWords(words.joinToString(" "))
        _state.update { it.copy(step = Step.WORDS, words = words, fingerprint = account.fingerprint) }
    }

    private var signedIn = false

    fun signIn(activity: Activity) = act(done = { if (signedIn && _state.value.step != Step.DELETE) begin(); signedIn = false }) {
        val request = repo.beginSignIn()
        val credential = backend.passkeys.get(activity, request.optionsJson)
        val session = repo.finishSignIn(request.ceremony, credential)
        if (session == SessionState.NO_ACCOUNT) say(UiText(R.string.error_unknown)) else signedIn = true
    }

    fun wordsWritten() = _state.update { s -> s.copy(step = Step.CHECK, asked = s.words.indices.shuffled(random).take(3).sorted()) }
    fun showWordsAgain() = go(Step.WORDS)

    /** `typed` holds the answer for each asked position. */
    fun checkWords(typed: Map<Int, String>) {
        val s = _state.value
        if (s.asked.all { typed[it]?.trim()?.lowercase() == s.words[it].lowercase() }) {
            // If removing fails now, the words are asked for once more at the next start.
            try { backend.secure.remove(PENDING_WORDS) } catch (_: SecureStoreException) {}
            _state.update { it.copy(words = emptyList(), finished = true, session = SessionState.READY) }
        } else say(UiText(R.string.words_wrong))
    }

    fun unlock(words: String) = act(done = ::begin) { repo.unlockWithRecovery(tidyWords(words)) }

    /** Shows the code, waits until the other device says yes, then asks for the words to be compared. */
    fun join() {
        go(Step.JOIN)
        waitForOther { repo.beginJoin() }
    }

    /** The app was closed while a code was waiting: the same code still works. */
    private fun resumeJoin() {
        val code = _state.value.takeIf { it.step == Step.JOIN }?.qr ?: return
        waitForOther { code }
    }

    private var joinCancelled = false

    private fun waitForOther(code: suspend () -> String) {
        joinCancelled = false
        act(failed = { home() }) {
            try {
                val qr = code()
                _state.update { it.copy(qr = qr) }
                if (!joinCancelled) repo.waitForJoin()
            } catch (e: AppException) {
                // Cancelling makes the wait fail; that is not an error to show.
                throw if (joinCancelled) Cancelled() else e
            }
            if (joinCancelled) throw Cancelled()
            _state.update { it.copy(step = Step.COMPARE, qr = null, fingerprint = checkNotNull(repo.joinToConfirm())) }
        }
    }

    fun cancelJoin() {
        joinCancelled = true
        home()
        viewModelScope.launch {
            try { repo.cancelJoin() } catch (_: AppException) { say(UiText(R.string.error_storage)) }
        }
    }

    fun deleteAccount() = act(done = ::begin) { repo.deleteAccount() }

    fun wordsMatch() = act(done = ::begin) { repo.confirmJoin() }

    /** Nothing was taken over yet, so the records on this device stay as they are. */
    fun wordsDiffer() = act(done = { go(Step.TAMPERED) }) { repo.cancelJoin() }

    fun leave() = act(done = ::begin) { repo.signOutAndErase() }

    fun eraseUnreadable() = act(done = ::begin) { repo.eraseUnreadableData() }

    fun useServer(url: String, done: () -> Unit) = act(done) {
        repo.useServer(url)
        _state.update { it.copy(server = repo.serverUrl) }
    }
}

/** Keeps the words until they are typed back. If that fails they are still on the screen, so nothing is lost yet. */
fun SecureStore.keepWords(words: String) = try { set(PENDING_WORDS, words.encodeToByteArray()) } catch (_: SecureStoreException) {}

/** Words as the core expects them, however they were typed. */
fun tidyWords(words: String) = words.trim().lowercase().split(Regex("\\s+")).joinToString(" ")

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
        OnboardingModel.Step.WELCOME -> Welcome(state.server, model, busy, activity)
        OnboardingModel.Step.SIGN_UP -> {
            BackHandler(onBack = model::welcome)
            ColumnPage(stringResource(R.string.create_account), model::welcome, model) {
                Point(Icons.Rounded.Key, R.string.sign_up_passkey_title, R.string.sign_up_passkey)
                Point(Icons.Rounded.Lock, R.string.sign_up_keys_title, R.string.sign_up_keys)
                Notice(stringResource(R.string.sign_up_loss), Icons.Rounded.Warning, title = stringResource(R.string.sign_up_loss_title), serious = true)
                MainButton(stringResource(R.string.create_with_passkey), busy) { activity?.let(model::signUp) }
            }
        }
        OnboardingModel.Step.WORDS -> Words(state.words, model::wordsWritten)
        OnboardingModel.Step.CHECK -> CheckWords(state.asked, model, model::showWordsAgain, model::checkWords)
        OnboardingModel.Step.LOCKED -> ColumnPage(stringResource(R.string.unlock_title), null, model) {
            Text(stringResource(R.string.unlock_help), style = MaterialTheme.typography.bodyLarge)
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Item(stringResource(R.string.unlock_device), 0, 2, stringResource(R.string.unlock_device_help), icon = Icons.Rounded.PhoneAndroid, onClick = model::join)
                Item(stringResource(R.string.unlock_words), 1, 2, stringResource(R.string.unlock_words_help), icon = Icons.Rounded.Key, onClick = model::recover)
            }
            TextButton(model::leave, enabled = !busy) { Text(stringResource(R.string.use_other_account)) }
            TextButton(model::stolen, enabled = !busy) { Text(stringResource(R.string.stolen)) }
            TextButton(model::askDelete, enabled = !busy) { Text(stringResource(R.string.delete_account)) }
        }
        OnboardingModel.Step.RECOVER -> WordsEntry(R.string.unlock_words, R.string.recover_help, R.string.unlock, model, model::home, model::unlock)
        OnboardingModel.Step.ENDED -> Ended(state, model, busy)
        OnboardingModel.Step.KEEP_ACCOUNT -> WordsEntry(R.string.keep_account, R.string.keep_account_text, R.string.keep_account_button, model, model::home, model::cancelDeletion)
        OnboardingModel.Step.DELETE_NOW -> WordsEntry(R.string.delete_now, R.string.delete_now_text, R.string.delete_now, model, model::home, model::deleteAccountNow, serious = true)
        OnboardingModel.Step.STOLEN -> StolenFlow(state.visit, model)
        OnboardingModel.Step.MOVE -> MoveFlow(state.visit, model)
        OnboardingModel.Step.RECONNECT -> ReconnectFlow(state.visit, model)
        OnboardingModel.Step.JOIN -> ColumnPage(stringResource(R.string.unlock_device), model::cancelJoin, model) {
            BackHandler(onBack = model::cancelJoin)
            Text(stringResource(R.string.join_help), style = MaterialTheme.typography.bodyLarge)
            val qr = state.qr
            if (qr == null) CircularProgressIndicator(Modifier.align(Alignment.CenterHorizontally))
            else {
                QrCode(qr, Modifier.widthIn(max = 360.dp).fillMaxWidth().align(Alignment.CenterHorizontally))
                Text(stringResource(R.string.or_type_there, qr), Modifier.align(Alignment.CenterHorizontally), style = MaterialTheme.typography.titleMedium, fontFamily = FontFamily.Monospace)
                Text(stringResource(R.string.join_waiting), Modifier.align(Alignment.CenterHorizontally), style = MaterialTheme.typography.bodyMedium)
            }
            OutlinedButton(model::cancelJoin, Modifier.fillMaxWidth()) { Text(stringResource(R.string.cancel)) }
        }
        OnboardingModel.Step.COMPARE -> ColumnPage(stringResource(R.string.compare_words), null, model) {
            var refusing by remember { mutableStateOf(false) }
            Text(stringResource(R.string.compare_join_help), style = MaterialTheme.typography.bodyLarge)
            state.fingerprint?.let { Fingerprint(it) }
            MainButton(stringResource(R.string.they_match), busy, onClick = model::wordsMatch)
            OutlinedButton({ refusing = true }, Modifier.fillMaxWidth(), enabled = !busy) { Text(stringResource(R.string.they_differ)) }
            if (refusing) Confirm(stringResource(R.string.they_differ), stringResource(R.string.they_differ_text), stringResource(R.string.they_differ_confirm), onDismiss = { refusing = false }, onConfirm = model::wordsDiffer)
        }
        OnboardingModel.Step.UNREADABLE -> ColumnPage(stringResource(R.string.unreadable_data_title), null, model) {
            var erasing by remember { mutableStateOf(false) }
            Text(stringResource(R.string.unreadable_data_text), style = MaterialTheme.typography.bodyLarge)
            MainButton(stringResource(R.string.try_again), busy, onClick = model::begin)
            OutlinedButton({ erasing = true }, Modifier.fillMaxWidth(), enabled = !busy) { Text(stringResource(R.string.erase_here)) }
            if (erasing) Confirm(stringResource(R.string.erase_here), stringResource(R.string.erase_here_text), stringResource(R.string.erase_here_confirm), onDismiss = { erasing = false }, onConfirm = model::eraseUnreadable)
        }
        OnboardingModel.Step.UNAVAILABLE -> ColumnPage(stringResource(R.string.unavailable_title), null, model) {
            Text(stringResource(R.string.unavailable_text), style = MaterialTheme.typography.bodyLarge)
            MainButton(stringResource(R.string.try_again), busy, onClick = model::begin)
        }
        OnboardingModel.Step.DELETE -> {
            BackHandler(onBack = model::home)
            ColumnPage(stringResource(R.string.delete_account), model::home, model) {
                DeleteAccount(model, model::deleteAccount) {
                    Text(stringResource(R.string.delete_soon), style = MaterialTheme.typography.bodyLarge)
                    OutlinedButton({ activity?.let(model::signIn) }, enabled = !busy) { Text(stringResource(R.string.sign_in_again)) }
                }
            }
        }
        OnboardingModel.Step.TAMPERED -> ColumnPage(stringResource(R.string.tampered_title), null, model) {
            Notice(stringResource(R.string.tampered_text), Icons.Rounded.Warning, serious = true)
            MainButton(stringResource(R.string.start_again), onClick = model::home)
        }
    }
}

@Composable
private fun Welcome(server: String, model: OnboardingModel, busy: Boolean, activity: Activity?) {
    val demo = LocalBackend.current.isDemo
    var changing by rememberSaveable { mutableStateOf(false) }
    ColumnPage(stringResource(R.string.app_name), null, model) {
        Text(stringResource(R.string.welcome_line), style = MaterialTheme.typography.headlineSmall)
        if (demo) Notice(stringResource(R.string.demo_notice), Icons.Rounded.Warning)
        Point(Icons.Rounded.Lock, R.string.welcome_private_title, R.string.welcome_private)
        Point(Icons.Rounded.VerifiedUser, R.string.welcome_control_title, R.string.welcome_control)
        MainButton(stringResource(R.string.create_account), busy, onClick = model::startSignUp)
        OutlinedButton({ activity?.let(model::signIn) }, Modifier.fillMaxWidth(), enabled = !busy) { Text(stringResource(R.string.sign_in)) }
        OutlinedButton(model::join, Modifier.fillMaxWidth(), enabled = !busy) { Text(stringResource(R.string.connect_device)) }
        TextButton(model::stolen, enabled = !busy) { Text(stringResource(R.string.stolen)) }
        Text(stringResource(R.string.not_advice), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        TextButton({ changing = true }, enabled = !busy) { Text(stringResource(R.string.server_line, server)) }
    }
    if (changing) ServerDialog(server, { url, done -> model.useServer(url, done) }) { changing = false }
}

@Composable
private fun ServerDialog(server: String, onUse: (String, () -> Unit) -> Unit, onClose: () -> Unit) {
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
private fun Point(icon: ImageVector, title: Int, text: Int) = Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
    Icon(icon, null, Modifier.size(28.dp), tint = MaterialTheme.colorScheme.primary)
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(stringResource(title), style = MaterialTheme.typography.titleMedium)
        Text(stringResource(text), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun Words(words: List<String>, onWritten: () -> Unit, before: @Composable () -> Unit = {}, after: @Composable () -> Unit = {}) {
    NoScreenshots()
    ColumnPage(stringResource(R.string.recovery_words), null) {
        before()
        Text(stringResource(R.string.words_help), style = MaterialTheme.typography.bodyLarge)
        FlowRow(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp), Arrangement.spacedBy(8.dp)) {
            words.forEachIndexed { i, word ->
                Surface(shape = RoundedCornerShape(12.dp), color = MaterialTheme.colorScheme.surfaceContainerHigh) {
                    Text(stringResource(R.string.numbered_word, i + 1, word), Modifier.padding(12.dp, 10.dp), style = MaterialTheme.typography.bodyLarge, fontFamily = FontFamily.Monospace)
                }
            }
        }
        Notice(stringResource(R.string.words_warning), Icons.Rounded.Warning, serious = true)
        MainButton(stringResource(R.string.words_written), onClick = onWritten)
        after()
    }
}

@Composable
fun CheckWords(asked: List<Int>, model: ActionModel, onBack: () -> Unit, onCheck: (Map<Int, String>) -> Unit) {
    NoScreenshots()
    BackHandler(onBack = onBack)
    var typed by remember(asked) { mutableStateOf(mapOf<Int, String>()) }
    ColumnPage(stringResource(R.string.words_check_title), onBack, model) {
        Text(stringResource(R.string.words_check_help), style = MaterialTheme.typography.bodyLarge)
        asked.forEach { i ->
            TextInput(stringResource(R.string.word_number, i + 1), typed[i].orEmpty(), { typed = typed + (i to it) }, keyboard = KeyboardType.Password)
        }
        MainButton(stringResource(R.string.finish), enabled = asked.all { !typed[it].isNullOrBlank() }) { onCheck(typed) }
        TextButton(onBack) { Text(stringResource(R.string.show_words_again)) }
    }
}

/** Where the person types all their recovery words. */
@Composable
fun WordsEntry(title: Int, help: Int, button: Int, model: ActionModel, onBack: () -> Unit, onWords: (String) -> Unit, serious: Boolean = false, more: @Composable () -> Unit = {}) {
    BackHandler(onBack = onBack)
    NoScreenshots()
    val busy by model.busy.collectAsStateWithLifecycle()
    var words by remember { mutableStateOf("") }
    ColumnPage(stringResource(title), onBack, model) {
        if (serious) Notice(stringResource(help), Icons.Rounded.Warning, serious = true) else Text(stringResource(help), style = MaterialTheme.typography.bodyLarge)
        TextInput(
            stringResource(R.string.recovery_words), words, { words = it }, multiline = true, keyboard = KeyboardType.Password, capital = KeyboardCapitalization.None,
            help = R.string.recover_help_short,
        )
        MainButton(stringResource(button), busy, words.isNotBlank()) { onWords(words) }
        more()
    }
}

fun endedTitle(session: SessionState): Int = when (session) {
    SessionState.CLOSING -> R.string.closing_title
    SessionState.FROZEN -> R.string.frozen_title
    SessionState.LOG_CHANGED -> R.string.log_changed_title
    else -> R.string.access_ended_title
}

/** The server no longer lets this device in. It only says so: nothing here is erased unless the person asks. */
@Composable
private fun Ended(state: OnboardingModel.State, model: OnboardingModel, busy: Boolean) {
    var erasing by remember { mutableStateOf(false) }
    val format = rememberFormat()
    ColumnPage(stringResource(endedTitle(state.session)), null, model) {
        val closing = state.session == SessionState.CLOSING
        if (closing) state.closesAt?.let { Text(stringResource(R.string.closing_on, format.timestamp(it)), style = MaterialTheme.typography.titleMedium) }
        Text(
            stringResource(
                when (state.session) {
                    SessionState.CLOSING -> R.string.closing_text
                    SessionState.FROZEN -> R.string.frozen_text
                    SessionState.LOG_CHANGED -> R.string.log_changed_text
                    else -> R.string.access_ended_text
                },
            ),
            style = MaterialTheme.typography.bodyLarge,
        )
        if (state.hasRecords) {
            Text(stringResource(R.string.records_still_here), style = MaterialTheme.typography.bodyLarge)
            if (closing || state.session == SessionState.FROZEN) MainButton(stringResource(R.string.see_records), onClick = model::toRecords)
            else OutlinedButton(model::toRecords, Modifier.fillMaxWidth()) { Text(stringResource(R.string.see_records)) }
        }
        when (state.session) {
            SessionState.CLOSING -> Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Item(stringResource(R.string.keep_account), 0, 3, stringResource(R.string.keep_account_help), onClick = model::keepAccount)
                Item(stringResource(R.string.not_me), 1, 3, stringResource(R.string.not_me_help), onClick = model::stolen)
                Item(stringResource(R.string.delete_now), 2, 3, stringResource(R.string.delete_now_help), onClick = model::deleteNow)
            }
            SessionState.FROZEN -> Item(stringResource(R.string.replace_keys), support = stringResource(R.string.frozen_replace_help), onClick = model::stolen)
            else -> Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Item(stringResource(R.string.scan_again), 0, 2, stringResource(R.string.unlock_device_help), icon = Icons.Rounded.PhoneAndroid, onClick = model::join)
                Item(stringResource(R.string.unlock_words), 1, 2, stringResource(R.string.unlock_words_help), icon = Icons.Rounded.Key, onClick = model::recover)
            }
        }
        TextButton({ erasing = true }, enabled = !busy) { Text(stringResource(R.string.erase_here)) }
        if (erasing) Confirm(stringResource(R.string.erase_here), stringResource(R.string.erase_ended_text), stringResource(R.string.erase_here_confirm), onDismiss = { erasing = false }, onConfirm = model::leave)
    }
}
