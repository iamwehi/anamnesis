package app.anamnesis

import app.anamnesis.system.OpenSslCpu

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class OpenSslCpuTest {
    private fun cpu(vararg cores: String) = cores.withIndex().joinToString("\n\n") { (i, features) -> "processor\t: $i\nBogoMIPS\t: 48.00\nFeatures\t: $features\nCPU implementer\t: 0x61" }

    @Test fun `sve2 without sve gets only what the cpu reports`() {
        assertEquals("0x7d", OpenSslCpu.override(cpu("fp asimd evtstrm aes pmull sha1 sha2 crc32 atomics sha3 sha512 sve2 sveaes")))
        assertEquals("0x5", OpenSslCpu.override(cpu("fp asimd aes sve2")))
        assertEquals("0x0", OpenSslCpu.override(cpu("fp sve2")))
    }

    @Test fun `other devices are left alone`() {
        assertNull(OpenSslCpu.override(cpu("fp asimd aes pmull sha1 sha2 sha512 sve sve2")))
        assertNull(OpenSslCpu.override(cpu("fp asimd aes pmull sha1 sha2")))
        assertNull(OpenSslCpu.override("processor\t: 0\nflags\t\t: fpu sse sse2 avx2"))
        assertNull(OpenSslCpu.override(""))
    }

    @Test fun `a feature that one core lacks is not used`() {
        assertEquals("0x5", OpenSslCpu.override(cpu("asimd aes sha512 sve2", "asimd aes sve2")))
    }

    @Test fun `names match whole words`() {
        assertNull(OpenSslCpu.override(cpu("asimd aes sve2p1")))
        assertEquals("0x1", OpenSslCpu.override(cpu("asimd sveaes sve2")))
    }
}
