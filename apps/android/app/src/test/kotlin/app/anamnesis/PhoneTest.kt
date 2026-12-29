package app.anamnesis

import android.app.Application
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.anamnesis.data.AppSettings
import app.anamnesis.data.FileKeeper
import app.anamnesis.data.WrappingKey
import app.anamnesis.data.pruned
import app.anamnesis.system.LockState
import java.io.File
import java.nio.file.Files
import java.security.KeyStoreException
import java.security.ProviderException
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import kotlinx.serialization.json.Json
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.hl_mobile.KeeperException

/** A key in memory in place of the Android Keystore. */
class PlainKey : WrappingKey {
    var key: SecretKey? = null
    var trouble: Exception? = null
    override fun load() = trouble?.let { throw it } ?: key ?: throw KeyStoreException()
    override fun create(): SecretKey = trouble?.let { throw it } ?: KeyGenerator.getInstance("AES").apply { init(256) }.generateKey().also { key = it }
    override fun delete() { key = null }
}

@RunWith(AndroidJUnit4::class)
class PhoneTest {
    private val file = File(Files.createTempDirectory("key").toFile(), "sub/device")
    private val key = PlainKey()
    private val keeper = FileKeeper(file, key)
    private val secret = ByteArray(64) { it.toByte() }
    private fun fails(what: () -> Unit) { assertThrows(KeeperException.Unavailable::class.java, what) }

    @Test fun `the secret is wrapped and never replaced`() {
        assertNull("never set", keeper.load())
        keeper.save(secret)
        assertArrayEquals(secret, FileKeeper(file, key).load())
        assertFalse(String(file.readBytes(), Charsets.ISO_8859_1).contains(String(secret, 0, 16, Charsets.ISO_8859_1)))
        fails { keeper.save(ByteArray(64)) }
        assertArrayEquals(secret, keeper.load())
        keeper.delete()
        keeper.delete()
        assertNull(keeper.load())
        assertNull("the wrapping key goes too", key.key)
        keeper.save(secret)
    }

    @Test fun `trouble is an error, never an absent secret`() {
        keeper.save(secret)
        for (trouble in listOf(ProviderException("busy"), KeyStoreException("locked"))) {
            key.trouble = trouble
            fails { keeper.load() }
        }
        key.trouble = null
        file.writeBytes(file.readBytes().also { it[it.lastIndex] = (it.last() + 1).toByte() })
        fails { keeper.load() }
        file.writeBytes(ByteArray(0))
        fails { keeper.load() }
    }

    @Test fun `the app locks after a minute away, not before`() {
        val settings = AppSettings(ApplicationProvider.getApplicationContext<Application>())
        assertTrue("on by default", settings.appLock.value)
        var clock = 0L
        val state = LockState(settings) { clock }
        assertTrue("locked when started", state.locked.value)
        state.opened()
        state.left(); clock += LockState.GRACE_MS; state.returned()
        assertFalse(state.locked.value)
        state.left(); clock += LockState.GRACE_MS + 1; state.returned()
        assertTrue(state.locked.value)
    }

    @Test fun `lines that were never filled in are left out`() {
        val data = Json.parseToJsonElement("""{"a":{},"b":["",{"x":null}],"c":"1","n":2}""")
        assertEquals(Json.parseToJsonElement("""{"b":[],"c":"1","n":2}"""), data.pruned())
    }
}
