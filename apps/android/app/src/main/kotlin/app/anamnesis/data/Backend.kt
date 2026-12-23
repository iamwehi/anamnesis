package app.anamnesis.data

import android.app.Activity
import uniffi.anamnesis_ffi.SecureStore

/** What differs between the real app and the demo. Each flavour supplies its own `openBackend`. */
class Backend(
    val repository: HealthRepository,
    val passkeys: Passkeys,
    /** Encrypted by Android Keystore in the real app. */
    val secure: SecureStore,
    val isDemo: Boolean,
)

/** The platform passkey dialogs. Both take and return WebAuthn JSON, including any PRF result, unchanged. */
interface Passkeys {
    suspend fun create(activity: Activity, optionsJson: String): String
    suspend fun get(activity: Activity, optionsJson: String): String
}

/** The person closed the passkey dialog. Not an error. */
class Cancelled : Exception()

/** No passkey can be used on this device, or none was found. */
class PasskeyUnavailable(val noneFound: Boolean) : Exception()
