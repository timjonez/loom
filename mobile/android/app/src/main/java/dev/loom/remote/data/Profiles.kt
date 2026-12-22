package dev.loom.remote.data

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/**
 * The computers this phone is paired with, and the one it's connected to.
 * Computers are keyed by [ServerConfig.deviceId], which is unique per pairing.
 */
@Serializable
data class Profiles(
    val computers: List<ServerConfig> = emptyList(),
    @SerialName("current_id") val currentId: String? = null,
) {
    val current: ServerConfig?
        get() = computers.firstOrNull { it.deviceId == currentId } ?: computers.firstOrNull()

    /** Adds a freshly paired computer and makes it current. Re-pairing a computer replaces it in place. */
    fun added(config: ServerConfig): Profiles {
        val at = computers.indexOfFirst { it.sameComputerAs(config) }
        val rest = computers.filterNot { it.sameComputerAs(config) }
        val list = if (at < 0) rest + config else rest.toMutableList().apply { add(at.coerceAtMost(size), config) }
        return Profiles(list, config.deviceId)
    }

    fun switchedTo(deviceId: String): Profiles =
        if (computers.any { it.deviceId == deviceId }) copy(currentId = deviceId) else this

    /** Forgets a computer. If it was current, the first remaining one becomes current. */
    fun removed(deviceId: String): Profiles {
        val rest = computers.filterNot { it.deviceId == deviceId }
        val wasCurrent = current?.deviceId == deviceId
        return Profiles(rest, if (wasCurrent) rest.firstOrNull()?.deviceId else currentId)
    }

    companion object {
        /** Reads saved profiles, including the single pairing that versions before profiles saved. */
        fun decode(json: String): Profiles? =
            runCatching { LoomJson.decodeFromString(ServerConfig.serializer(), json) }.getOrNull()
                ?.let { Profiles(listOf(it), it.deviceId) }
                ?: runCatching { LoomJson.decodeFromString(serializer(), json) }.getOrNull()

        fun encode(profiles: Profiles): String = LoomJson.encodeToString(serializer(), profiles)
    }
}

/** host:port, with IPv6 hosts bracketed. */
val ServerConfig.address: String get() = Endpoint(host, port, null).authority

/** Same certificate, or same address: either way it's the same Loom, paired again. */
fun ServerConfig.sameComputerAs(other: ServerConfig): Boolean =
    fingerprint.equals(other.fingerprint, ignoreCase = true) ||
        (host.equals(other.host, ignoreCase = true) && port == other.port)
