package app.anamnesis.data

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import android.util.AtomicFile
import java.io.File
import java.io.IOException
import java.security.GeneralSecurityException
import java.security.KeyStore
import java.security.KeyStoreException
import java.security.ProviderException
import java.time.ZoneId
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import uniffi.hl_mobile.Conversation
import uniffi.hl_mobile.Health
import uniffi.hl_mobile.KeeperException
import uniffi.hl_mobile.Place
import uniffi.hl_mobile.SecretKeeper

/** Where the key that wraps the file comes from: the Android Keystore, or a plain key in tests. */
interface WrappingKey {
    fun load(): SecretKey
    /** Replaces an older one, which opens nothing any more. */
    fun create(): SecretKey
    fun delete()
}

/** The 64 bytes that open everything, in one file wrapped by a key that never leaves the Android Keystore. */
class FileKeeper(private val file: File, private val key: WrappingKey) : SecretKeeper {
    private val atomic = AtomicFile(file)
    private fun exists() = file.exists() || File(file.path + ".new").exists() || File(file.path + ".bak").exists()

    // Only a missing file means "none". Taking trouble with the Keystore for it would make a healthy record look lost.
    override fun load(): ByteArray? = synchronized(this) {
        if (!exists()) return null
        orFail {
            val sealed = atomic.readFully()
            if (sealed.size <= IV) throw IOException()
            Cipher.getInstance(ALGORITHM).run {
                init(Cipher.DECRYPT_MODE, key.load(), GCMParameterSpec(128, sealed, 0, IV))
                updateAAD(NAME)
                doFinal(sealed, IV, sealed.size - IV)
            }
        }
    }

    override fun save(secret: ByteArray): Unit = synchronized(this) {
        orFail {
            if (exists()) throw IOException()
            val cipher = Cipher.getInstance(ALGORITHM).apply { init(Cipher.ENCRYPT_MODE, key.create()); updateAAD(NAME) }
            val sealed = cipher.iv + cipher.doFinal(secret)
            file.parentFile?.mkdirs()
            val out = atomic.startWrite()
            try {
                out.write(sealed)
                atomic.finishWrite(out)
            } catch (e: IOException) {
                atomic.failWrite(out)
                throw e
            }
        }
    }

    override fun delete(): Unit = synchronized(this) {
        orFail {
            atomic.delete()
            if (exists()) throw IOException()
            key.delete()
        }
    }

    private inline fun <T> orFail(work: () -> T): T = try {
        work()
    } catch (_: IOException) {
        throw KeeperException.Unavailable()
    } catch (_: GeneralSecurityException) {
        throw KeeperException.Unavailable()
    } catch (_: ProviderException) { // How the Keystore reports trouble in its own service or chip.
        throw KeeperException.Unavailable()
    }

    private companion object {
        const val ALGORITHM = "AES/GCM/NoPadding"
        const val IV = 12
        val NAME = "health.vault".toByteArray()
    }
}

object KeystoreKey : WrappingKey {
    private const val PROVIDER = "AndroidKeyStore"
    private const val ALIAS = "health.vault"
    private fun store() = KeyStore.getInstance(PROVIDER).apply { load(null) }

    override fun load() = store().getKey(ALIAS, null) as? SecretKey ?: throw KeyStoreException()
    override fun delete() = store().deleteEntry(ALIAS)
    override fun create(): SecretKey = try { make(chip = true) } catch (_: StrongBoxUnavailableException) { make(chip = false) }

    private fun make(chip: Boolean): SecretKey {
        val spec = KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256).setIsStrongBoxBacked(chip).build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER).apply { init(spec) }.generateKey()
    }
}

/** Where the record of this phone is. [folder] is never part of a system backup. */
class Phone(private val folder: File, private val keeper: SecretKeeper, val server: String, private val chat: (Health, String, Boolean) -> Conversation = { health, person, _ -> health.openChat(person) }) {
    /** Only the demo and the tests have another one, whose answers are written down. They depend on whether it begins with a [document]. */
    fun openChat(health: Health, person: String, document: Boolean = false) = chat(health, person, document)

    /** Blocks, like every call into the core. */
    fun place(): Place {
        if (!folder.exists()) {
            // Without its database an old key is useless.
            keeper.delete()
            if (!folder.mkdirs()) throw IOException()
        }
        return Place(folder.path, server.trimEnd('/'), ZoneId.systemDefault().id, keeper)
    }

    /** For a new record. A key that is left from a creation that did not finish would be in its way for good. */
    fun emptyPlace(): Place = place().also { if (!it.hasRecord()) keeper.delete() }

    /** Removes everything from this phone. What was not sent is lost. */
    fun erase() {
        if (folder.exists() && !folder.deleteRecursively()) throw IOException()
        keeper.delete()
    }
}
