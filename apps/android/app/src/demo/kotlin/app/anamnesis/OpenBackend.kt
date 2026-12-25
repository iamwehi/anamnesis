package app.anamnesis

import app.anamnesis.health.HealthStore
import android.app.Activity
import android.app.AlertDialog
import android.app.Application
import app.anamnesis.data.AppSettings
import app.anamnesis.data.Backend
import app.anamnesis.data.Cancelled
import app.anamnesis.data.Passkeys
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.suspendCancellableCoroutine
import uniffi.anamnesis_ffi.SessionState

/** The demo starts at the welcome screen, so signing up can be tried too. Nothing is saved or sent. */
@Suppress("UNUSED_PARAMETER")
fun openBackend(app: Application, settings: AppSettings): Backend =
    Backend(FakeRepository(SessionState.NO_ACCOUNT, pause = 350).fill(), DemoPasskeys, FakeSecureStore(), isDemo = true, ::samplePaper)

@Suppress("UNUSED_PARAMETER")
fun openHealthStore(app: Application): HealthStore = FakeHealthStore().fill()

/** Stands where the phone would ask for a fingerprint or face, so the demo has the same steps as the real app. */
object DemoPasskeys : Passkeys {
    override suspend fun create(activity: Activity, optionsJson: String) = ask(activity, R.string.demo_passkey_create, false)
    override suspend fun get(activity: Activity, optionsJson: String) = ask(activity, R.string.demo_passkey_use, true)

    private suspend fun ask(activity: Activity, text: Int, otherPhone: Boolean): String = suspendCancellableCoroutine { answer ->
        val dialog = AlertDialog.Builder(activity).setTitle(R.string.demo_passkey_title).setMessage(text)
            .setPositiveButton(R.string.demo_passkey_yes) { _, _ -> answer.resume("{}") }
            .setNegativeButton(R.string.cancel) { _, _ -> answer.resumeWithException(Cancelled()) }
            .setOnCancelListener { answer.resumeWithException(Cancelled()) }
        if (otherPhone) dialog.setNeutralButton(R.string.demo_passkey_other) { _, _ -> answer.resume("""{"authenticatorAttachment":"cross-platform"}""") }
        val shown = dialog.show()
        answer.invokeOnCancellation { activity.runOnUiThread(shown::dismiss) }
    }
}
