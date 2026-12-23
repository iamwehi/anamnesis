package app.anamnesis.security

import android.content.Context
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import android.util.AtomicFile
import java.io.File
import java.security.GeneralSecurityException
import java.security.KeyStore
import java.security.KeyStoreException
import java.security.MessageDigest
import java.security.ProviderException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import java.io.IOException
import uniffi.anamnesis_ffi.SecureStore
import uniffi.anamnesis_ffi.SecureStoreException

/**
 * Small secrets for the core, each in its own AES-GCM sealed file. The key never leaves Android Keystore.
 * The value's name is bound to it, so files cannot be swapped.
 */
class KeystoreSecureStore(private val dir: File, private val key: (mayCreate: Boolean) -> SecretKey) : SecureStore {

    override fun get(name: String): ByteArray? = synchronized(this) {
        val file = file(name)
        // Only a missing file means "never set". Everything else may work again later.
        if (!file.baseFile.exists() && !File(file.baseFile.path + ".new").exists()) return null
        orFail {
            val sealed = file.readFully()
            if (sealed.size <= IV_BYTES) throw IOException()
            Cipher.getInstance(ALGORITHM).run {
                init(Cipher.DECRYPT_MODE, key(false), GCMParameterSpec(TAG_BITS, sealed, 0, IV_BYTES))
                updateAAD(name.toByteArray())
                doFinal(sealed, IV_BYTES, sealed.size - IV_BYTES)
            }
        }
    }

    override fun set(name: String, value: ByteArray): Unit = synchronized(this) {
        orFail {
            // A new key is made only for the first value: replacing one would lose what it sealed.
            val first = dir.list().isNullOrEmpty()
            val cipher = Cipher.getInstance(ALGORITHM).apply {
                init(Cipher.ENCRYPT_MODE, key(first)) // Keystore picks a fresh random IV.
                updateAAD(name.toByteArray())
            }
            val sealed = cipher.iv + cipher.doFinal(value)
            if (!dir.isDirectory && !dir.mkdirs()) throw IOException()
            val file = file(name)
            val out = file.startWrite()
            try {
                out.write(sealed)
                file.finishWrite(out)
            } catch (e: IOException) {
                file.failWrite(out)
                throw e
            }
        }
    }

    override fun remove(name: String): Unit = synchronized(this) {
        val file = file(name)
        file.delete()
        if (file.baseFile.exists()) throw SecureStoreException.Failed()
    }

    private inline fun <T> orFail(action: () -> T): T = try {
        action()
    } catch (_: IOException) {
        throw SecureStoreException.Failed()
    } catch (_: GeneralSecurityException) {
        throw SecureStoreException.Failed()
    } catch (_: ProviderException) {
        // How Keystore reports trouble in its own service or chip.
        throw SecureStoreException.Failed()
    }

    private fun file(name: String): AtomicFile {
        val hash = MessageDigest.getInstance("SHA-256").digest(name.toByteArray())
        return AtomicFile(File(dir, hash.joinToString("") { "%02x".format(it) }))
    }

    companion object {
        private const val ALGORITHM = "AES/GCM/NoPadding"
        private const val PROVIDER = "AndroidKeyStore"
        private const val ALIAS = "anamnesis.secure-store.v1"
        private const val IV_BYTES = 12
        private const val TAG_BITS = 128

        fun open(context: Context): KeystoreSecureStore = open(File(context.noBackupFilesDir, "secure"), ALIAS, chip = true)

        /** Another set of files under its own key. `chip`: in the separate security chip, which is slow for more than a few bytes. */
        fun open(dir: File, alias: String, chip: Boolean = false): KeystoreSecureStore {
            var known: SecretKey? = null
            return KeystoreSecureStore(dir) { mayCreate ->
                known ?: (loadKey(alias) ?: if (mayCreate) createKey(alias, chip) else throw KeyStoreException()).also { known = it }
            }
        }

        private fun loadKey(alias: String): SecretKey? =
            KeyStore.getInstance(PROVIDER).apply { load(null) }.getKey(alias, null) as? SecretKey

        private fun createKey(alias: String, chip: Boolean): SecretKey = try {
            generate(alias, strongBox = chip)
        } catch (_: StrongBoxUnavailableException) {
            generate(alias, strongBox = false)
        }

        private fun generate(alias: String, strongBox: Boolean): SecretKey {
            val spec = KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .setIsStrongBoxBacked(strongBox)
                .build()
            return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER).apply { init(spec) }.generateKey()
        }
    }
}
