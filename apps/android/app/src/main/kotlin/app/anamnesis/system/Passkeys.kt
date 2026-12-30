package app.anamnesis.system

import android.app.Activity
import android.content.Context
import androidx.credentials.CreatePublicKeyCredentialRequest
import androidx.credentials.CreatePublicKeyCredentialResponse
import androidx.credentials.CredentialManager
import androidx.credentials.GetCredentialRequest
import androidx.credentials.GetPublicKeyCredentialOption
import androidx.credentials.PublicKeyCredential
import androidx.credentials.exceptions.CreateCredentialCancellationException
import androidx.credentials.exceptions.CreateCredentialException
import androidx.credentials.exceptions.GetCredentialCancellationException
import androidx.credentials.exceptions.GetCredentialException
import androidx.credentials.exceptions.NoCredentialException
import app.anamnesis.data.Problem

/** Asks the person for a passkey. Takes and gives the JSON of WebAuthn. */
interface Passkeys {
    suspend fun create(activity: Activity, options: String): String
    suspend fun get(activity: Activity, options: String): String
}
/** The person closed the question. Nothing to say. */
class Cancelled : Exception()

/** The passkeys of the phone and its password managers. */
class CredentialManagerPasskeys(context: Context) : Passkeys {
    private val manager = CredentialManager.create(context)

    override suspend fun create(activity: Activity, options: String): String = try {
        (manager.createCredential(activity, CreatePublicKeyCredentialRequest(options)) as CreatePublicKeyCredentialResponse).registrationResponseJson
    } catch (_: CreateCredentialCancellationException) {
        throw Cancelled()
    } catch (_: CreateCredentialException) {
        throw Problem("No passkey was made", "Turn on a password manager that can keep passkeys in the settings of this phone, and set a screen lock.")
    }

    override suspend fun get(activity: Activity, options: String): String = try {
        (manager.getCredential(activity, GetCredentialRequest(listOf(GetPublicKeyCredentialOption(options)))).credential as PublicKeyCredential).authenticationResponseJson
    } catch (_: GetCredentialCancellationException) {
        throw Cancelled()
    } catch (_: NoCredentialException) {
        throw Problem("No passkey found", "This phone has no passkey for these records. Use the phone or password manager that has it.")
    } catch (_: GetCredentialException) {
        throw Problem("The passkey could not be used", "Please try again.")
    }
}
