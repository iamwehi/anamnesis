package app.anamnesis

import android.app.Activity
import android.content.Context
import app.anamnesis.data.Phone
import app.anamnesis.data.Problem
import app.anamnesis.system.Passkeys
import uniffi.hl_mobile.KeeperException
import uniffi.hl_mobile.SecretKeeper

/** The key in memory: every start begins anew. */
class MemoryKeeper : SecretKeeper {
    private var secret: ByteArray? = null
    override fun load() = synchronized(this) { secret }
    override fun save(secret: ByteArray): Unit = synchronized(this) { if (this.secret != null) throw KeeperException.Unavailable(); this.secret = secret }
    override fun delete(): Unit = synchronized(this) { secret = null }
}

/** Invented people in the real core, without a server or the permission to use the internet. */
fun phone(context: Context): Phone {
    val folder = context.noBackupFilesDir.resolve("demo")
    folder.deleteRecursively()
    return Phone(folder, MemoryKeeper(), "https://demo.invalid", ::writtenChat)
}
fun passkeys(@Suppress("UNUSED_PARAMETER") context: Context) = object : Passkeys {
    private fun no(): Nothing = throw Problem("Not in the demo", "Choose “Only on this phone for now”.")
    override suspend fun create(activity: Activity, options: String) = no()
    override suspend fun get(activity: Activity, options: String) = no()
}
suspend fun begin(app: AnamnesisApp) {
    app.model.start()
    if (app.model.phase == AppModel.Phase.Welcome) app.model.begin { place -> place.create().also(Sample::write) }
}
