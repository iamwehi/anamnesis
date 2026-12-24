package app.anamnesis

import uniffi.anamnesis_ffi.SecureStoreException
import org.junit.Assert.assertThrows
import javax.crypto.SecretKey
import javax.crypto.KeyGenerator
import java.nio.file.Files
import java.io.File
import android.app.Application
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import app.anamnesis.data.AppSettings
import app.anamnesis.security.KeystoreSecureStore
import app.anamnesis.security.LockState
import java.security.KeyStoreException
import java.security.ProviderException
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.anamnesis_core.*

@RunWith(AndroidJUnit4::class)
class StoreAndLockTest {
    private val app: Application = ApplicationProvider.getApplicationContext()
    private val settings = AppSettings(app)

    private val sealKey: SecretKey = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
    private fun emptyDir(): File = Files.createTempDirectory("store").toFile()
    private fun fails(what: () -> Unit) { assertThrows(SecureStoreException::class.java, what) }

    @Test fun `secrets are sealed and bound to their name`() {
        val dir = emptyDir()
        val store = KeystoreSecureStore(dir) { sealKey }
        assertNull("never set", store.get("a"))
        store.set("a", "secret".toByteArray())
        store.set("b", ByteArray(0))
        assertArrayEquals("secret".toByteArray(), KeystoreSecureStore(dir) { sealKey }.get("a"))
        assertArrayEquals(ByteArray(0), store.get("b"))
        val files = dir.listFiles()!!.sortedByDescending { it.length() }
        assertFalse(String(files[0].readBytes(), Charsets.ISO_8859_1).contains("secret"))
        files[0].copyTo(files[1], overwrite = true)
        fails { store.get("b") } // moved to another name
        files[0].writeBytes(files[0].readBytes().also { it[it.lastIndex] = (it.last() + 1).toByte() })
        fails { store.get("a") } // changed
        store.remove("b")
        store.remove("b")
        assertNull("removed", store.get("b"))
        assertEquals(1, dir.listFiles()!!.size)
    }

    @Test fun `a second account keeps its secrets apart from the first`() {
        val store = KeystoreSecureStore(emptyDir()) { sealKey }
        store.set("member", "first".toByteArray())
        store.set("second.member", "second".toByteArray())
        assertArrayEquals("first".toByteArray(), store.get("member"))
        assertArrayEquals("second".toByteArray(), store.get("second.member"))
        store.remove("member")
        assertNull(store.get("member"))
        assertArrayEquals("second".toByteArray(), store.get("second.member"))
    }

    @Test fun `trouble with the keystore is an error, never an absent value`() {
        val dir = emptyDir()
        KeystoreSecureStore(dir) { sealKey }.set("a", "secret".toByteArray())
        listOf(ProviderException("busy"), KeyStoreException("locked")).forEach { trouble ->
            val store = KeystoreSecureStore(dir) { throw trouble }
            fails { store.get("a") }
            fails { store.set("a", "other".toByteArray()) }
            assertNull("a value never set is still absent", store.get("z"))
        }
        assertArrayEquals("nothing was overwritten", "secret".toByteArray(), KeystoreSecureStore(dir) { sealKey }.get("a"))
    }

    @Test fun `a new key is made only for the very first value`() {
        val asked = mutableListOf<Boolean>()
        val store = KeystoreSecureStore(emptyDir()) { mayCreate -> asked += mayCreate; sealKey }
        store.set("a", byteArrayOf(1))
        store.set("b", byteArrayOf(2))
        store.get("a")
        assertEquals(listOf(true, false, false), asked)
    }

    @Test fun `the app locks after a minute away, not before`() {
        settings.setAppLock(true)
        var clock = 0L
        val state = LockState(settings) { clock }
        assertTrue("locked when started", state.locked.value)
        state.opened()
        state.left(); clock += LockState.GRACE_MS; state.returned()
        assertFalse(state.locked.value)
        state.left(); clock += LockState.GRACE_MS + 1; state.returned()
        assertTrue(state.locked.value)
    }
}
