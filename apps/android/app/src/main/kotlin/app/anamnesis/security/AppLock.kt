package app.anamnesis.security

import android.os.SystemClock
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricManager.Authenticators.BIOMETRIC_WEAK
import androidx.biometric.BiometricManager.Authenticators.DEVICE_CREDENTIAL
import androidx.biometric.BiometricPrompt
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import app.anamnesis.R
import app.anamnesis.data.AppSettings
import java.lang.ref.WeakReference
import kotlin.coroutines.resume
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.suspendCancellableCoroutine

val LocalAppLock = staticCompositionLocalOf<AppLock?> { null }

/** Remembers whether the app is open. Leaving for more than a short time closes it again. */
class LockState(private val settings: AppSettings, private val clock: () -> Long = SystemClock::elapsedRealtime) : ViewModel() {
    private val _locked = MutableStateFlow(settings.appLock.value)
    val locked: StateFlow<Boolean> = _locked
    private var leftAt: Long? = null

    fun left() {
        if (leftAt == null) leftAt = clock()
    }

    fun returned() {
        val away = leftAt?.let { clock() - it } ?: return
        leftAt = null
        if (settings.appLock.value && away > GRACE_MS) _locked.value = true
    }

    fun opened() {
        _locked.value = false
    }

    companion object {
        /** Long enough to pick a file or take a photo without unlocking again. */
        const val GRACE_MS = 60_000L
    }
}

/** Asks for a fingerprint, face or the screen lock. */
class AppLock(activity: FragmentActivity, val state: LockState) {
    private val activity = WeakReference(activity)

    fun left() = state.left()

    fun available(): Boolean = activity.get()?.let {
        BiometricManager.from(it).canAuthenticate(ALLOWED) == BiometricManager.BIOMETRIC_SUCCESS
    } ?: false

    /** True when the person proved it is them. */
    suspend fun ask(title: Int): Boolean {
        val host = activity.get() ?: return false
        return suspendCancellableCoroutine { result ->
            val prompt = BiometricPrompt(
                host,
                ContextCompat.getMainExecutor(host),
                object : BiometricPrompt.AuthenticationCallback() {
                    override fun onAuthenticationSucceeded(success: BiometricPrompt.AuthenticationResult) {
                        if (result.isActive) result.resume(true)
                    }

                    override fun onAuthenticationError(code: Int, message: CharSequence) {
                        if (result.isActive) result.resume(false)
                    }
                },
            )
            prompt.authenticate(
                BiometricPrompt.PromptInfo.Builder().setTitle(host.getString(title)).setAllowedAuthenticators(ALLOWED).build(),
            )
            result.invokeOnCancellation { host.runOnUiThread(prompt::cancelAuthentication) }
        }
    }

    /** For big steps such as letting in a device: asks when the phone has a screen lock, passes when it has none. */
    suspend fun confirm(title: Int): Boolean = !available() || ask(title)

    companion object {
        private const val ALLOWED = BIOMETRIC_WEAK or DEVICE_CREDENTIAL

        fun of(activity: FragmentActivity, settings: AppSettings): AppLock {
            val factory = viewModelFactory { initializer { LockState(settings) } }
            return AppLock(activity, ViewModelProvider(activity, factory)[LockState::class.java])
        }
    }
}
