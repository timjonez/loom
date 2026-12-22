package dev.loom.remote.data

import okhttp3.tls.HeldCertificate
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test
import java.security.cert.CertificateException

class PinningTest {
    private val cert = HeldCertificate.Builder().commonName("loom").build().certificate
    private val fp = sha256Hex(cert.encoded)

    @Test
    fun trustsThePinnedCertificate() {
        val tm = PinnedTrustManager(fp)
        tm.checkServerTrusted(arrayOf(cert), "ECDHE_ECDSA")
        assertEquals(fp, tm.seen)
    }

    @Test
    fun pinIsCaseInsensitive() {
        PinnedTrustManager(fp.uppercase()).checkServerTrusted(arrayOf(cert), "ECDHE_ECDSA")
    }

    @Test
    fun rejectsAnyOtherCertificate() {
        val tm = PinnedTrustManager("00".repeat(32))
        val e = assertThrows(CertificateMismatchException::class.java) {
            tm.checkServerTrusted(arrayOf(cert), "ECDHE_ECDSA")
        }
        assertEquals(fp, e.seen)
    }

    @Test
    fun rejectsAnEmptyChain() {
        assertThrows(CertificateException::class.java) {
            PinnedTrustManager(fp).checkServerTrusted(emptyArray(), "ECDHE_ECDSA")
        }
    }

    @Test
    fun withoutAPinItRecordsWhatItSaw() {
        val tm = PinnedTrustManager(null)
        tm.checkServerTrusted(arrayOf(cert), "ECDHE_ECDSA")
        assertEquals(fp, tm.seen)
    }

    @Test
    fun shortensFingerprintsLikeTheDesktop() {
        assertEquals("abababab…cdcdcdcd", shortFingerprint("ab".repeat(16) + "cd".repeat(16)))
    }
}
