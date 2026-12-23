package app.anamnesis.ui

import uniffi.anamnesis_ffi.SessionState
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import app.anamnesis.data.AppSettings
import app.anamnesis.data.Backend
import app.anamnesis.data.HealthRepository
import app.anamnesis.data.Cancelled
import app.anamnesis.text.UiText
import app.anamnesis.text.describeError
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.mapLatest
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

val LocalBackend = staticCompositionLocalOf<Backend> { error("no backend") }
val LocalSettings = staticCompositionLocalOf<AppSettings> { error("no settings") }

/** The state of the account, and the ways out of the main screens into the flows that change it. */
class AccountDoor(
    val session: SessionState = SessionState.READY,
    /** Explains a session that has ended, or goes on with something unfinished. */
    val open: () -> Unit = {},
    val stolen: () -> Unit = {},
    val move: () -> Unit = {},
    /** Reconnecting devices, after a key replacement or a move. */
    val reconnect: () -> Unit = {},
)

val LocalAccount = staticCompositionLocalOf { AccountDoor() }

sealed interface Load<out T> {
    data object Loading : Load<Nothing>
    data class Ready<T>(val value: T) : Load<T>
    data class Failed(val why: UiText) : Load<Nothing>
}

/** Runs actions one at a time and turns failures into a message. */
open class ActionModel : ViewModel() {
    private val _message = MutableStateFlow<UiText?>(null)
    val message: StateFlow<UiText?> = _message
    private val _busy = MutableStateFlow(false)
    val busy: StateFlow<Boolean> = _busy

    fun say(text: UiText) {
        _message.value = text
    }

    fun messageShown() {
        _message.value = null
    }

    protected open fun describe(error: Exception): UiText = describeError(error)

    /** Ignored while another action is running, so a double tap cannot save twice. */
    fun act(done: () -> Unit = {}, failed: (Exception) -> Unit = {}, action: suspend () -> Unit) {
        if (_busy.value) return
        _busy.value = true
        viewModelScope.launch {
            val failure = try {
                action()
                null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                e
            } finally {
                // Before `done`, which may start the next action.
                _busy.value = false
            }
            when (failure) {
                null -> done()
                is Cancelled -> {} // The person closed or cancelled it. Nothing to say.
                else -> {
                    _message.value = describe(failure)
                    failed(failure)
                }
            }
        }
    }
}

/** Loads what one screen shows, and loads it again whenever records change. */
abstract class ScreenModel<T>(protected val repo: HealthRepository) : ActionModel() {
    private val again = MutableStateFlow(0)

    protected abstract suspend fun load(): T

    protected fun reload() = again.update { it + 1 }

    @OptIn(ExperimentalCoroutinesApi::class)
    val state: StateFlow<Load<T>> = combine(repo.revision, again, ::Pair).mapLatest {
        try {
            Load.Ready(load())
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            Load.Failed(describeError(e))
        }
    }.stateIn(viewModelScope, SharingStarted.WhileSubscribed(5_000), Load.Loading)
}
