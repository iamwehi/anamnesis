package app.anamnesis.ui.screens

import android.app.Activity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Devices
import androidx.compose.material.icons.rounded.SmartToy
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import app.anamnesis.R
import app.anamnesis.data.Backend
import app.anamnesis.security.LocalAppLock
import app.anamnesis.text.UiText
import app.anamnesis.text.rememberFormat
import app.anamnesis.ui.ActionModel
import app.anamnesis.ui.LocalBackend
import app.anamnesis.ui.kit.ColumnPage
import app.anamnesis.ui.kit.Confirm
import app.anamnesis.ui.kit.Item
import app.anamnesis.ui.kit.MainButton
import app.anamnesis.ui.kit.Notice
import kotlin.random.Random
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import uniffi.anamnesis_ffi.Principal

/** Replacing the keys after a theft, and moving to a new account when the words are lost. One step per page. */
class RecoveryModel(private val backend: Backend, private val kind: Kind, private val random: Random = Random.Default) : ActionModel() {
    enum class Kind { STOLEN, MOVE, RECONNECT }
    enum class Step { LIMITS, OLD_WORDS, NEW_WORDS, CHECK, REPLACE, OVERTAKEN, DESTROY, EXPLAIN, COPY, MISSING, RECONNECT, CLEAN_UP, ADD_PASSKEY, REVIEW, OLD_ACCOUNT, LEAVE }

    data class State(
        val step: Step? = null,
        /** The new words, only until they were typed back. */
        val words: List<String> = emptyList(), val asked: List<Int> = emptyList(),
        val moving: Boolean = false,
        val devices: List<Principal> = emptyList(), val agents: List<Principal> = emptyList(),
        val done: Int = 0, val total: Int = 0, val missing: List<String> = emptyList(),
        /** The last attempt at a long step failed and can be repeated. */
        val stopped: Boolean = false,
        val oldAccountEnds: Long? = null,
        val passkeyAdded: Boolean = false,
    )

    private val repo = backend.repository
    private val _state = MutableStateFlow(State(moving = kind == Kind.MOVE))
    val state: StateFlow<State> = _state

    private fun go(step: Step) = _state.update { it.copy(step = step) }
    private fun split(words: String) = words.trim().split(Regex("\\s+"))

    init { resume() }

    /** Goes on where the person was, also after the app was closed. */
    fun resume() = act(done = { if (_state.value.step == Step.COPY) copy() }) {
        when (kind) {
            Kind.STOLEN -> {
                val pending = repo.pendingKeyReplacement()
                _state.update {
                    when {
                        pending == null -> it.copy(step = Step.LIMITS)
                        pending.sent -> it.copy(step = Step.REPLACE, stopped = true)
                        else -> it.copy(step = Step.NEW_WORDS, words = split(pending.newWords))
                    }
                }
            }
            Kind.MOVE -> {
                val pending = repo.pendingMove()
                val words = pending?.newWords
                _state.update {
                    when {
                        pending == null -> it.copy(step = Step.EXPLAIN)
                        words != null -> it.copy(step = Step.NEW_WORDS, words = split(words))
                        else -> it.copy(step = Step.COPY)
                    }
                }
            }
            Kind.RECONNECT -> {
                val moved = repo.hasOldAccount()
                val waiting = repo.toReconnect()
                _state.update {
                    it.copy(
                        moving = moved, devices = waiting?.devices.orEmpty(), agents = waiting?.agents.orEmpty(),
                        step = when { !moved -> Step.DESTROY; waiting == null -> Step.OLD_ACCOUNT; else -> Step.RECONNECT },
                    )
                }
            }
        }
    }

    // A lost or stolen device

    fun understood() = go(Step.OLD_WORDS)
    fun back() = go(if (_state.value.step == Step.OLD_WORDS) Step.LIMITS else Step.NEW_WORDS)

    fun freeze(oldWords: String) = act {
        val words = split(repo.beginKeyReplacement(tidyWords(oldWords)))
        _state.update { it.copy(step = Step.NEW_WORDS, words = words) }
    }

    fun unfreeze(done: () -> Unit) = act(done) {
        repo.cancelKeyReplacement()
        forget()
    }

    fun replace() {
        _state.update { it.copy(step = Step.REPLACE, stopped = false) }
        act(failed = { lookAgain() }) {
            val result = repo.finishKeyReplacement()
            forget()
            _state.update { it.copy(step = Step.DESTROY, devices = result.devices, agents = result.agents) }
        }
    }

    /** Nothing pending after a failure means that another device was faster. Then the words shown here open nothing. */
    private fun lookAgain() = act(failed = { _state.update { it.copy(stopped = true) } }) {
        if (repo.pendingKeyReplacement() == null) {
            messageShown()
            forget()
            go(Step.OVERTAKEN)
        } else _state.update { it.copy(stopped = true) }
    }

    fun destroyed() = act {
        val s = _state.value
        if (s.devices.isEmpty() && s.agents.isEmpty()) {
            repo.reconnectDone()
            go(Step.CLEAN_UP)
        } else go(Step.RECONNECT)
    }

    fun cleanedUp() = go(Step.ADD_PASSKEY)
    fun toReview() = go(Step.REVIEW)

    fun addPasskey(activity: Activity) = act {
        val request = repo.beginAddPasskey()
        val unlocks = repo.finishAddPasskey(request.ceremony, backend.passkeys.create(activity, request.optionsJson))
        say(UiText(if (unlocks) R.string.passkey_added else R.string.passkey_added_sign_in_only))
        _state.update { it.copy(step = Step.REVIEW, passkeyAdded = true) }
    }

    // New words, for both

    fun written() = _state.update { s -> s.copy(step = Step.CHECK, asked = s.words.indices.shuffled(random).take(3).sorted()) }

    fun check(typed: Map<Int, String>) {
        val s = _state.value
        when {
            !s.asked.all { typed[it]?.trim()?.lowercase() == s.words[it].lowercase() } -> say(UiText(R.string.words_wrong))
            s.moving -> copy()
            else -> replace()
        }
    }

    private fun forget() = _state.update { it.copy(words = emptyList(), asked = emptyList()) }

    // A new account

    fun signUp(activity: Activity) = act {
        val request = repo.beginMove()
        val account = repo.finishMoveSignUp(request.ceremony, backend.passkeys.create(activity, request.optionsJson))
        _state.update { it.copy(step = Step.NEW_WORDS, words = split(account.recoveryWords)) }
    }

    fun copy() {
        _state.update { it.copy(step = Step.COPY, stopped = false) }
        act(failed = { _state.update { it.copy(stopped = true) } }) {
            val result = repo.runMove { done, total -> _state.update { it.copy(done = done, total = total) } }
            forget()
            _state.update { it.copy(devices = result.reconnect.devices, agents = result.reconnect.agents, missing = result.missingFiles) }
            if (result.missingFiles.isEmpty()) moved() else go(Step.MISSING)
        }
    }

    fun seenMissing() = act { moved() }

    private suspend fun moved() {
        val s = _state.value
        if (s.devices.isEmpty() && s.agents.isEmpty()) {
            repo.reconnectDone()
            go(Step.OLD_ACCOUNT)
        } else go(Step.RECONNECT)
    }

    fun abandon(done: () -> Unit) = act(done) {
        repo.abandonMove()
        forget()
    }

    fun deleteOld() = act {
        val ends = repo.deleteOldAccount()
        _state.update { it.copy(oldAccountEnds = ends) }
    }

    fun keepOld() = act { repo.forgetOldAccount(); go(Step.LEAVE) }

    // Both

    /** `all`: everything is connected again, so the list is not needed any more. */
    fun reconnected(all: Boolean) = act {
        if (all) repo.reconnectDone()
        go(if (_state.value.moving) Step.OLD_ACCOUNT else Step.CLEAN_UP)
    }
}

@Composable
fun StolenFlow(visit: Int, onboarding: OnboardingModel) = Recovery(RecoveryModel.Kind.STOLEN, visit, onboarding)

@Composable
fun MoveFlow(visit: Int, onboarding: OnboardingModel) = Recovery(RecoveryModel.Kind.MOVE, visit, onboarding)

@Composable
fun ReconnectFlow(visit: Int, onboarding: OnboardingModel) = Recovery(RecoveryModel.Kind.RECONNECT, visit, onboarding)

@Composable
private fun Recovery(kind: RecoveryModel.Kind, visit: Int, onboarding: OnboardingModel) {
    val backend = LocalBackend.current
    val model = viewModel(key = "recovery-$kind-$visit") { RecoveryModel(backend, kind) }
    RecoveryPages(model, onboarding::leaveForNow, onboarding::leaveFlow)
}

/** `later` keeps an unfinished flow for another time; `leave` ends it and may open a page. */
@Composable
fun RecoveryPages(model: RecoveryModel, later: () -> Unit, leave: (String?) -> Unit) {
    val state by model.state.collectAsStateWithLifecycle()
    val busy by model.busy.collectAsStateWithLifecycle()
    val activity = LocalActivity.current
    val lock = LocalAppLock.current
    val scope = rememberCoroutineScope()
    val format = rememberFormat()
    var stopping by remember { mutableStateOf(false) }
    val end = { leave(null) }

    @Composable
    fun Say(text: Int) = Text(stringResource(text), style = MaterialTheme.typography.bodyLarge)

    @Composable
    fun Later(text: Int = R.string.finish_later) = TextButton(later, enabled = !busy) { Text(stringResource(text)) }

    when (state.step) {
        null -> ColumnPage(stringResource(if (state.moving) R.string.new_words else R.string.stolen), end, model) {
            if (busy) LinearProgressIndicator(Modifier.fillMaxWidth()) else MainButton(stringResource(R.string.try_again), onClick = model::resume)
        }

        RecoveryModel.Step.LIMITS -> {
            BackHandler(onBack = end)
            ColumnPage(stringResource(R.string.stolen), end, model) {
                Say(R.string.stolen_what)
                Notice(stringResource(R.string.stolen_limits), Icons.Rounded.Warning, title = stringResource(R.string.stolen_limits_title), serious = true)
                Say(R.string.stolen_need)
                MainButton(stringResource(R.string.go_on), onClick = model::understood)
                Text(stringResource(R.string.stolen_no_words), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        RecoveryModel.Step.OLD_WORDS -> WordsEntry(R.string.old_words_title, R.string.old_words_help, R.string.lock_account, model, model::back, model::freeze)

        RecoveryModel.Step.NEW_WORDS -> {
            BackHandler(onBack = later)
            Words(
                state.words, model::written,
                before = { Notice(stringResource(if (state.moving) R.string.new_words_moving else R.string.new_words_frozen), Icons.Rounded.CheckCircle) },
                after = {
                    TextButton({ stopping = true }, enabled = !busy) { Text(stringResource(if (state.moving) R.string.stop_move else R.string.unlock_account)) }
                    Later()
                },
            )
        }
        RecoveryModel.Step.CHECK -> CheckWords(state.asked, model, model::back, model::check)

        RecoveryModel.Step.REPLACE -> {
            BackHandler(onBack = later)
            ColumnPage(stringResource(R.string.replacing), null, model) {
                if (state.stopped) {
                    Say(R.string.replacing_stopped)
                    MainButton(stringResource(R.string.go_on), busy, onClick = model::replace)
                    Later()
                } else {
                    Say(R.string.replacing_text)
                    LinearProgressIndicator(Modifier.fillMaxWidth())
                }
            }
        }
        RecoveryModel.Step.OVERTAKEN -> {
            BackHandler(onBack = end)
            ColumnPage(stringResource(R.string.overtaken_title), null, model) {
                Notice(stringResource(R.string.overtaken_text), Icons.Rounded.Warning, serious = true)
                MainButton(stringResource(R.string.go_on), onClick = end)
            }
        }
        RecoveryModel.Step.DESTROY -> {
            BackHandler(onBack = later)
            ColumnPage(stringResource(R.string.replaced_title), null, model) {
                Say(R.string.replaced_text)
                Notice(stringResource(R.string.destroy_words), Icons.Rounded.Warning, serious = true)
                MainButton(stringResource(R.string.words_destroyed), busy, onClick = model::destroyed)
            }
        }

        RecoveryModel.Step.EXPLAIN -> {
            BackHandler(onBack = end)
            ColumnPage(stringResource(R.string.new_words), end, model) {
                Say(R.string.move_what)
                Say(R.string.move_after)
                Notice(stringResource(R.string.move_not_stolen), Icons.Rounded.Warning, serious = true)
                MainButton(stringResource(R.string.create_with_passkey), busy) {
                    scope.launch { if (activity != null && (lock == null || lock.confirm(R.string.new_words))) model.signUp(activity) }
                }
            }
        }
        RecoveryModel.Step.COPY -> {
            BackHandler(onBack = later)
            KeepAwake()
            ColumnPage(stringResource(R.string.copying), null, model) {
                Say(if (state.stopped) R.string.copying_stopped else R.string.copying_text)
                if (state.total > 0) {
                    LinearProgressIndicator({ state.done.toFloat() / state.total }, Modifier.fillMaxWidth())
                    Text(stringResource(R.string.copied_of, state.done, state.total), style = MaterialTheme.typography.bodyMedium)
                } else if (!state.stopped) LinearProgressIndicator(Modifier.fillMaxWidth())
                if (state.stopped) {
                    MainButton(stringResource(R.string.go_on), busy, onClick = model::copy)
                    Later()
                    TextButton({ stopping = true }, enabled = !busy) { Text(stringResource(R.string.stop_move)) }
                }
            }
        }
        RecoveryModel.Step.MISSING -> ColumnPage(stringResource(R.string.missing_files), null, model) {
            BackHandler {}
            Say(R.string.missing_files_text)
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) { state.missing.forEachIndexed { i, title -> Item(title, i, state.missing.size) } }
            MainButton(stringResource(R.string.go_on), busy, onClick = model::seenMissing)
        }

        RecoveryModel.Step.RECONNECT -> {
            BackHandler(onBack = later)
            ColumnPage(stringResource(R.string.reconnect_title), null, model) {
                Say(if (state.moving) R.string.reconnect_moved else R.string.reconnect_text)
                if (state.devices.isNotEmpty()) {
                    Text(stringResource(R.string.reconnect_devices), style = MaterialTheme.typography.titleMedium)
                    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) { state.devices.forEachIndexed { i, it -> Item(it.name, i, state.devices.size, icon = Icons.Rounded.Devices) } }
                }
                if (state.agents.isNotEmpty()) {
                    Text(stringResource(R.string.reconnect_agents), style = MaterialTheme.typography.titleMedium)
                    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) { state.agents.forEachIndexed { i, it -> Item(it.name, i, state.agents.size, icon = Icons.Rounded.SmartToy) } }
                }
                MainButton(stringResource(R.string.reconnect_later), busy) { model.reconnected(all = false) }
                OutlinedButton({ leave("approve") }, Modifier.fillMaxWidth(), enabled = !busy) { Text(stringResource(R.string.reconnect_now)) }
                TextButton({ model.reconnected(all = true) }, enabled = !busy) { Text(stringResource(R.string.reconnect_all)) }
            }
        }
        RecoveryModel.Step.CLEAN_UP -> {
            BackHandler(onBack = end)
            ColumnPage(stringResource(R.string.clean_up_title), null, model) {
                Say(R.string.clean_up_text)
                Say(R.string.clean_up_passkeys)
                MainButton(stringResource(R.string.clean_up_done), onClick = model::cleanedUp)
                TextButton(model::toReview) { Text(stringResource(R.string.clean_up_later)) }
            }
        }
        RecoveryModel.Step.ADD_PASSKEY -> {
            BackHandler(onBack = model::toReview)
            ColumnPage(stringResource(R.string.add_passkey), null, model) {
                Say(R.string.add_passkey_after)
                MainButton(stringResource(R.string.add_passkey), busy) { activity?.let(model::addPasskey) }
                TextButton(model::toReview, enabled = !busy) { Text(stringResource(R.string.not_now)) }
            }
        }
        RecoveryModel.Step.REVIEW -> {
            BackHandler(onBack = end)
            ColumnPage(stringResource(R.string.review_changes), null, model) {
                Say(R.string.review_changes_offer)
                MainButton(stringResource(R.string.review_changes)) { leave("changes") }
                TextButton(end) { Text(stringResource(R.string.not_now)) }
            }
        }
        RecoveryModel.Step.OLD_ACCOUNT -> {
            BackHandler(onBack = end)
            var deleting by remember { mutableStateOf(false) }
            ColumnPage(stringResource(R.string.old_account), null, model) {
                val ends = state.oldAccountEnds
                if (ends != null) {
                    Text(stringResource(R.string.old_account_ends, format.timestamp(ends)), style = MaterialTheme.typography.bodyLarge)
                    MainButton(stringResource(R.string.done), onClick = end)
                } else {
                    Say(R.string.old_account_text)
                    MainButton(stringResource(R.string.old_account_later), onClick = end)
                    OutlinedButton({ deleting = true }, Modifier.fillMaxWidth(), enabled = !busy) { Text(stringResource(R.string.old_account_delete)) }
                    TextButton(model::keepOld, enabled = !busy) { Text(stringResource(R.string.old_account_keep)) }
                }
            }
            if (deleting) Confirm(stringResource(R.string.old_account_delete), stringResource(R.string.old_account_delete_text), stringResource(R.string.old_account_delete), onDismiss = { deleting = false }, onConfirm = model::deleteOld)
        }
        RecoveryModel.Step.LEAVE -> DisposableEffect(Unit) {
            end()
            onDispose {}
        }
    }
    if (stopping) {
        if (state.moving) Confirm(stringResource(R.string.stop_move), stringResource(R.string.stop_move_text), stringResource(R.string.stop_move), onDismiss = { stopping = false }) { model.abandon(end) }
        else Confirm(stringResource(R.string.unlock_account), stringResource(R.string.unlock_account_text), stringResource(R.string.unlock_account), onDismiss = { stopping = false }) { model.unfreeze(end) }
    }
}

@Composable
private fun KeepAwake() {
    val view = LocalView.current
    DisposableEffect(view) {
        view.keepScreenOn = true
        onDispose { view.keepScreenOn = false }
    }
}
