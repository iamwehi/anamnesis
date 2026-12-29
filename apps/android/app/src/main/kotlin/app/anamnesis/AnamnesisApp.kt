package app.anamnesis

import android.app.Application
import app.anamnesis.data.AppSettings
import app.anamnesis.data.CardStore
import app.anamnesis.system.OpenSslCpu
import app.anamnesis.system.Outside
import app.anamnesis.system.Passkeys
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob

class AnamnesisApp : Application() {
    override fun onCreate() {
        super.onCreate()
        // Files on their way to another place, from a run that was ended in the middle.
        noBackupFilesDir.listFiles { file -> file.name.startsWith("out-") || file.name.startsWith("page") }?.forEach { it.deleteRecursively() }
    }

    val settings by lazy { AppSettings(this) }
    val outside by lazy { Outside(this, CardStore(noBackupFilesDir.resolve("card")), settings) }
    val passkeys: Passkeys by lazy { passkeys(this) }
    /** One for the whole app: the screens, the reminders and the daily sync use the same open record. */
    val model by lazy {
        OpenSslCpu.prepare()
        AppModel(phone(this), settings, outside, CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate))
    }
}
