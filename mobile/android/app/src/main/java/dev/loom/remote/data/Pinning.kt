package dev.loom.remote.data

import okhttp3.OkHttpClient
import java.security.MessageDigest
import java.security.SecureRandom
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.util.concurrent.TimeUnit
import javax.net.ssl.SSLContext
import javax.net.ssl.X509TrustManager

fun sha256Hex(bytes: ByteArray): String =
    MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }

/** `ab12cd34…9f8e7d6c`, as Loom's Settings shows it. */
fun shortFingerprint(fp: String): String =
    if (fp.length > 16) "${fp.take(8)}…${fp.takeLast(8)}" else fp

class CertificateMismatchException(val seen: String) :
    CertificateException("Loom's certificate doesn't match the one it was paired with")

/**
 * Trusts exactly one certificate, by the SHA-256 of its DER encoding. Loom's
 * certificate is self-signed, so there's no CA to check; the fingerprint comes
 * from the pairing QR code.
 *
 * With [expected] null it accepts any certificate and records it in [seen],
 * for typed-in pairing where the user confirms the fingerprint themselves.
 */
class PinnedTrustManager(private val expected: String?) : X509TrustManager {
    @Volatile
    var seen: String? = null
        private set

    override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?) {
        val leaf = chain?.firstOrNull() ?: throw CertificateException("Loom sent no certificate")
        val fp = sha256Hex(leaf.encoded)
        seen = fp
        if (expected != null &&
            !MessageDigest.isEqual(fp.toByteArray(), expected.lowercase().toByteArray())
        ) {
            throw CertificateMismatchException(fp)
        }
    }

    override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?) {
        throw CertificateException("client certificates aren't used")
    }

    override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
}

fun pinnedHttpClient(trust: PinnedTrustManager): OkHttpClient {
    val ctx = SSLContext.getInstance("TLS")
    ctx.init(null, arrayOf(trust), SecureRandom())
    return OkHttpClient.Builder()
        .sslSocketFactory(ctx.socketFactory, trust)
        // The certificate is pinned, so its name doesn't matter.
        .hostnameVerifier { _, _ -> true }
        .connectTimeout(10, TimeUnit.SECONDS)
        .readTimeout(0, TimeUnit.SECONDS)
        .pingInterval(25, TimeUnit.SECONDS)
        .build()
}
