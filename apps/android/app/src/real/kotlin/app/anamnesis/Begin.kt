package app.anamnesis

import android.content.Context
import app.anamnesis.data.FileKeeper
import app.anamnesis.data.KeystoreKey
import app.anamnesis.data.Phone

fun phone(context: Context): Phone {
    val base = context.noBackupFilesDir
    return Phone(base.resolve("health"), FileKeeper(base.resolve("key/device"), KeystoreKey), server(context))
}
suspend fun begin(app: AnamnesisApp) = app.model.start()
