package dev.loom.remote.data

import java.net.URLDecoder

/**
 * What the desktop's pairing QR code carries:
 * `loom://pair?h=<host>&p=<port>&fp=<sha256>&c=<code>&n=<name>`.
 */
data class PairingLink(
    val host: String,
    val port: Int,
    val fingerprint: String,
    val code: String,
    val name: String,
) {
    companion object {
        private val HEX64 = Regex("^[0-9a-f]{64}$")

        /** Returns null for anything that isn't a complete Loom pairing link. */
        fun parse(raw: String): PairingLink? {
            val text = raw.trim()
            if (!text.startsWith("loom://pair?")) return null
            val params = text.removePrefix("loom://pair?")
                .split('&')
                .mapNotNull { part ->
                    val eq = part.indexOf('=')
                    if (eq <= 0) null else part.substring(0, eq) to decode(part.substring(eq + 1))
                }
                .toMap()
            val host = params["h"]?.takeIf { it.isNotBlank() } ?: return null
            val port = params["p"]?.toIntOrNull()?.takeIf { it in 1..65535 } ?: return null
            val fp = params["fp"]?.lowercase()?.takeIf { HEX64.matches(it) } ?: return null
            val code = params["c"]?.let(::normalizeCode)?.takeIf { it.length == 8 } ?: return null
            return PairingLink(host, port, fp, code, params["n"].orEmpty().ifBlank { host })
        }

        /** Upper-cases and drops dashes and spaces, as the desktop does. */
        fun normalizeCode(code: String): String =
            code.filter { it.isLetterOrDigit() }.uppercase()

        /** Splits `host:port`, `[v6]:port` or a bare host (default port). */
        fun parseAddress(raw: String, defaultPort: Int = 7520): Pair<String, Int>? {
            val text = raw.trim()
            if (text.isEmpty()) return null
            if (text.startsWith("[")) {
                val end = text.indexOf(']')
                if (end < 0) return null
                val host = text.substring(1, end)
                val rest = text.substring(end + 1)
                val port = if (rest.startsWith(":")) rest.drop(1).toIntOrNull() else defaultPort
                return port?.takeIf { it in 1..65535 }?.let { host to it }
            }
            val colon = text.lastIndexOf(':')
            if (colon < 0) return text to defaultPort
            if (text.count { it == ':' } > 1) return text to defaultPort
            val port = text.substring(colon + 1).toIntOrNull()?.takeIf { it in 1..65535 } ?: return null
            val host = text.substring(0, colon).takeIf { it.isNotBlank() } ?: return null
            return host to port
        }

        private fun decode(s: String): String = URLDecoder.decode(s, "UTF-8")
    }
}
