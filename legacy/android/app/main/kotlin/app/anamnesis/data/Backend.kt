package app.anamnesis.data

import uniffi.anamnesis_ffi.ScanFile
import uniffi.anamnesis_ffi.PasskeyStep
import uniffi.anamnesis_ffi.PasskeyRequest
import uniffi.anamnesis_ffi.AppException
import android.app.Activity
import uniffi.anamnesis_ffi.SecureStore

/** What differs between the real app and the demo. Each flavour supplies its own `openBackend`. */
class Backend(
    val repository: HealthRepository,
    val passkeys: Passkeys,
    /** Encrypted by Android Keystore in the real app. */
    val secure: SecureStore,
    val isDemo: Boolean,
    /** An invented paper to try the scan with, where there is nothing to photograph. Only in the demo. */
    val samplePaper: (() -> ScanFile)? = null,
)

/** Asks for the passkey. Protected actions need it, so that an unlocked phone in the wrong hands is not enough. */
suspend fun Backend.prove(activity: Activity) {
    val request = repository.beginSignIn()
    repository.finishSignIn(request.ceremony, passkeys.get(activity, request.optionsJson))
}

/** Asks for the passkey only when the core says that the last use was too long ago, and then goes on where it was. */
suspend fun <T> Backend.protected(activity: Activity, call: suspend () -> T): T = try {
    call()
} catch (_: AppException.PasskeyNeeded) {
    prove(activity)
    call()
}

/** Makes a passkey and hands it to the account. What comes back is null, or the one more use that it needs. */
suspend fun Backend.signUp(activity: Activity): OneMoreUse? {
    val request = repository.beginSignUp()
    return next(repository.finishSignUp(request.ceremony, passkeys.create(activity, request.optionsJson)), repository::finishSignUp)
}

suspend fun Backend.addPasskey(activity: Activity): OneMoreUse? {
    val request = protected(activity) { repository.beginAddPasskey() }
    val made = passkeys.create(activity, request.optionsJson)
    return next(protected(activity) { repository.finishAddPasskey(request.ceremony, made) }) { ceremony, used ->
        protected(activity) { repository.finishAddPasskey(ceremony, used) }
    }
}

/** Some passkeys show only when they are used whether they can protect the records. */
class OneMoreUse(val request: PasskeyRequest, val finish: suspend (String, String) -> PasskeyStep)

private fun next(step: PasskeyStep, finish: suspend (String, String) -> PasskeyStep): OneMoreUse? = when (step) {
    is PasskeyStep.Done -> null
    is PasskeyStep.Confirm -> OneMoreUse(step.request, finish)
}

/** Can be repeated after the person closed the sheet: the passkey is there already, and is not made again. */
suspend fun Backend.confirm(activity: Activity, use: OneMoreUse): OneMoreUse? =
    next(use.finish(use.request.ceremony, passkeys.get(activity, use.request.optionsJson)), use.finish)

/** False when some changes are only on this phone. Then nothing was erased, and the person decides. */
suspend fun HealthRepository.trySignOut(loseUnsent: Boolean): Boolean = try {
    signOut(loseUnsent)
    true
} catch (e: AppException) {
    if (loseUnsent || (e !is AppException.Refused && e !is AppException.Offline)) throw e
    false
}

/** The platform passkey dialogs. Both take and return WebAuthn JSON, including any PRF result, unchanged. */
interface Passkeys {
    suspend fun create(activity: Activity, optionsJson: String): String
    suspend fun get(activity: Activity, optionsJson: String): String
}

/** The person closed the passkey dialog. Not an error. */
class Cancelled : Exception()

/** No passkey can be used on this device, or none was found. */
class PasskeyUnavailable(val noneFound: Boolean) : Exception()
