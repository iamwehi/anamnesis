package app.anamnesis

import android.app.Application
import androidx.test.core.app.ApplicationProvider
import app.anamnesis.data.AppSettings
import app.anamnesis.data.CardStore
import app.anamnesis.data.Phone
import app.anamnesis.system.Outside
import java.nio.file.Files
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.runBlocking
import uniffi.hl_mobile.Conversation
import uniffi.hl_mobile.Health
import uniffi.hl_mobile.KeeperException
import uniffi.hl_mobile.SecretKeeper

class TestKeeper : SecretKeeper {
    private var secret: ByteArray? = null
    var fails = false
    override fun load() = secret
    override fun save(secret: ByteArray) { if (this.secret != null) throw KeeperException.Unavailable(); this.secret = secret }
    override fun delete() { if (fails) throw KeeperException.Unavailable(); secret = null }
}

/** The app with the real core in an empty folder. */
class TestApp(
    val app: Application = ApplicationProvider.getApplicationContext(),
    work: CoroutineDispatcher = Dispatchers.Unconfined,
    chat: (Health, String, Boolean) -> Conversation = ::writtenChat,
) {
    val settings = AppSettings(app)
    val cards = CardStore(Files.createTempDirectory("card").toFile())
    val outside = Outside(app, cards, settings)
    val keeper = TestKeeper()
    val phone = Phone(Files.createTempDirectory("core").toFile().resolve("health"), keeper, "https://test.invalid", chat)
    val model = AppModel(phone, settings, outside, CoroutineScope(SupervisorJob() + Dispatchers.Unconfined), work)

    fun start(filled: Boolean = true) = apply {
        runBlocking { model.start(); if (filled) model.begin { place -> place.create().also(Sample::write) } }
    }
}
