package app.anamnesis

import android.content.Context
import app.anamnesis.system.CredentialManagerPasskeys
import app.anamnesis.system.Passkeys

fun passkeys(context: Context): Passkeys = CredentialManagerPasskeys(context)
@Suppress("UNUSED_PARAMETER")
fun server(context: Context): String = BuildConfig.DEFAULT_SERVER
