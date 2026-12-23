package app.anamnesis.quick

import uniffi.anamnesis_ffi.SecureStore
import uniffi.anamnesis_ffi.SecureStoreException

/**
 * Small sealed files for what works outside the app: the widgets' snapshot, waiting taps and calendar links. It has its
 * own key, apart from the core's secrets. All of it can be made again, so trouble here only means "nothing there".
 */
class Box(private val store: SecureStore, private val wipe: () -> Unit = {}) {
    @Synchronized
    fun read(name: String): String? = try {
        store.get(name)?.decodeToString()
    } catch (_: SecureStoreException) {
        null
    }

    @Synchronized
    fun write(name: String, text: String) {
        try {
            store.set(name, text.encodeToByteArray())
        } catch (_: SecureStoreException) {
            // The key may be gone for good. Start again with a new one.
            wipe()
            try { store.set(name, text.encodeToByteArray()) } catch (_: SecureStoreException) {}
        }
    }

    @Synchronized
    fun remove(name: String) {
        try { store.remove(name) } catch (_: SecureStoreException) { wipe() }
    }

    @Synchronized
    fun clear() = wipe()
}
