package app.anamnesis

import android.app.Application
import app.anamnesis.data.AppSettings
import app.anamnesis.data.Passkeys

@Suppress("UNUSED_PARAMETER")
fun passkeysFor(app: Application, settings: AppSettings): Passkeys = CredentialManagerPasskeys(app)
