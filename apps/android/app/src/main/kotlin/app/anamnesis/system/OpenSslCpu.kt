package app.anamnesis.system

import android.system.ErrnoException
import android.system.Os
import java.io.File
import java.io.IOException

/**
 * OpenSSL 4.1, inside the core, takes `sve2` as proof that every SVE instruction works. Emulators on newer Macs report
 * `sve2` without `sve`, and the app is killed while the library loads. On such a CPU, and only there, this tells
 * OpenSSL what it may use. Remove it when OpenSSL checks for `sve` as well.
 */
object OpenSslCpu {
    /** Values from OpenSSL's `arm_arch.h`, by the names in `/proc/cpuinfo`. Nothing for SVE is listed on purpose. */
    private val bits = mapOf(
        "asimd" to (1 shl 0), "aes" to (1 shl 2), "sha1" to (1 shl 3), "sha2" to (1 shl 4), "pmull" to (1 shl 5), "sha512" to (1 shl 6),
    )

    /** Call this before the core is loaded: OpenSSL reads the variable once, while loading. */
    fun prepare() {
        try {
            override(File("/proc/cpuinfo").readText())?.let { Os.setenv("OPENSSL_armcap", it, true) }
        } catch (_: IOException) {
            // Without the list there is nothing to correct.
        } catch (_: ErrnoException) {
        }
    }

    /** The value to set, or null to leave OpenSSL alone. */
    fun override(cpuInfo: String): String? {
        val cores = cpuInfo.lines().filter { it.startsWith("Features") }.map { it.substringAfter(':').trim().split(' ').toSet() }
        if (cores.none { "sve2" in it && "sve" !in it }) return null
        val everywhere = cores.reduce { all, core -> all intersect core }
        return "0x%x".format(bits.filterKeys { it in everywhere }.values.sum())
    }
}
