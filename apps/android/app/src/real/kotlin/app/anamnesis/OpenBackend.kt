package app.anamnesis

import app.anamnesis.health.HealthStore
import app.anamnesis.health.SystemHealthStore
import android.app.Activity
import android.app.Application
import androidx.credentials.CreatePublicKeyCredentialRequest
import androidx.credentials.CreatePublicKeyCredentialResponse
import androidx.credentials.CredentialManager
import androidx.credentials.GetCredentialRequest
import androidx.credentials.GetPublicKeyCredentialOption
import androidx.credentials.PublicKeyCredential
import androidx.credentials.exceptions.CreateCredentialCancellationException
import androidx.credentials.exceptions.CreateCredentialNoCreateOptionException
import androidx.credentials.exceptions.CreateCredentialProviderConfigurationException
import androidx.credentials.exceptions.CreateCredentialUnsupportedException
import androidx.credentials.exceptions.GetCredentialCancellationException
import androidx.credentials.exceptions.GetCredentialProviderConfigurationException
import androidx.credentials.exceptions.GetCredentialUnsupportedException
import androidx.credentials.exceptions.NoCredentialException
import app.anamnesis.data.AppSettings
import app.anamnesis.data.Backend
import app.anamnesis.data.Cancelled
import app.anamnesis.data.PasskeyUnavailable
import app.anamnesis.data.Passkeys
import app.anamnesis.security.KeystoreSecureStore

fun openBackend(app: Application, settings: AppSettings): Backend {
    OpenSslCpu.prepare()
    val secure = KeystoreSecureStore.open(app)
    return Backend(
        repository = CoreRepository(
            dataDir = app.noBackupFilesDir.resolve("vault"),
            secure = secure,
            server = settings.serverUrl,
            rememberServer = { settings.serverUrl = it },
        ),
        passkeys = passkeysFor(app, settings),
        secure = secure,
        isDemo = false,
    )
}

fun openHealthStore(app: Application): HealthStore = SystemHealthStore(app)

/** The passkeys of the phone and its password managers. */
class CredentialManagerPasskeys(app: Application) : Passkeys {
    private val manager = CredentialManager.create(app)

    override suspend fun create(activity: Activity, optionsJson: String): String = try {
        val made = manager.createCredential(activity, CreatePublicKeyCredentialRequest(optionsJson))
        (made as CreatePublicKeyCredentialResponse).registrationResponseJson
    } catch (_: CreateCredentialCancellationException) {
        throw Cancelled()
    } catch (_: CreateCredentialNoCreateOptionException) {
        throw PasskeyUnavailable(noneFound = false)
    } catch (_: CreateCredentialUnsupportedException) {
        throw PasskeyUnavailable(noneFound = false)
    } catch (_: CreateCredentialProviderConfigurationException) {
        throw PasskeyUnavailable(noneFound = false)
    }

    override suspend fun get(activity: Activity, optionsJson: String): String = try {
        val found = manager.getCredential(activity, GetCredentialRequest(listOf(GetPublicKeyCredentialOption(optionsJson))))
        (found.credential as PublicKeyCredential).authenticationResponseJson
    } catch (_: GetCredentialCancellationException) {
        throw Cancelled()
    } catch (_: NoCredentialException) {
        throw PasskeyUnavailable(noneFound = true)
    } catch (_: GetCredentialUnsupportedException) {
        throw PasskeyUnavailable(noneFound = false)
    } catch (_: GetCredentialProviderConfigurationException) {
        throw PasskeyUnavailable(noneFound = false)
    }
}
