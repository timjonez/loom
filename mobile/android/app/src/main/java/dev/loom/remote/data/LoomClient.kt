package dev.loom.remote.data

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.Serializable
import kotlinx.serialization.SerialName
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import javax.net.ssl.SSLException

/** A paired Loom desktop, as saved on the phone. */
@Serializable
data class ServerConfig(
    val host: String,
    val port: Int,
    val fingerprint: String,
    val token: String,
    @SerialName("device_id") val deviceId: String,
    @SerialName("server_name") val serverName: String,
)

data class Endpoint(val host: String, val port: Int, val fingerprint: String?) {
    val authority: String get() = if (host.contains(':')) "[$host]:$port" else "$host:$port"
}

sealed interface ConnectionState {
    data object Idle : ConnectionState
    data object Connecting : ConnectionState
    data class Connected(val welcome: Welcome) : ConnectionState
    data class Reconnecting(val reason: String, val attempt: Int) : ConnectionState

    /** Needs the user: the phone was removed in Loom, or the certificate changed. */
    data class Failed(val reason: String) : ConnectionState
}

class RemoteException(message: String) : Exception(message)

data class RemoteEvent(val name: String, val data: JsonElement)

/** Opens a WebSocket to Loom; swapped for a plain one in tests. */
fun interface Connector {
    fun open(endpoint: Endpoint, trust: PinnedTrustManager, listener: WebSocketListener): WebSocket
}

val TlsConnector = Connector { endpoint, trust, listener ->
    pinnedHttpClient(trust).newWebSocket(
        Request.Builder().url("wss://${endpoint.authority}/").build(),
        listener,
    )
}

private val EMPTY = JsonObject(emptyMap())
private const val CALL_TIMEOUT_MS = 30_000L
private const val CONNECT_TIMEOUT_MS = 15_000L
private const val MAX_BACKOFF_MS = 30_000L

/**
 * One connection to a Loom desktop. Signs in with the saved token, matches
 * responses to requests, publishes pushed events, and reconnects with backoff
 * until [disconnect] or a failure that needs the user.
 */
class LoomClient(
    private val scope: CoroutineScope,
    private val connector: Connector = TlsConnector,
    private val backoffBaseMs: Long = 1_000L,
) {
    private val _state = MutableStateFlow<ConnectionState>(ConnectionState.Idle)
    val state: StateFlow<ConnectionState> = _state.asStateFlow()

    private val _events = MutableSharedFlow<RemoteEvent>(
        extraBufferCapacity = 1024,
        onBufferOverflow = BufferOverflow.DROP_OLDEST,
    )
    val events: SharedFlow<RemoteEvent> = _events.asSharedFlow()

    private val ids = AtomicLong(0)
    private val generation = AtomicInteger(0)
    private val pending = ConcurrentHashMap<Long, CompletableDeferred<JsonElement>>()

    @Volatile private var socket: WebSocket? = null
    @Volatile private var desired: ServerConfig? = null
    @Volatile private var attempt = 0
    private var reconnectJob: Job? = null

    val server: ServerConfig? get() = desired

    /** Connects to [config] and stays connected until [disconnect]. */
    fun connect(config: ServerConfig) {
        if (desired == config && (_state.value is ConnectionState.Connected || _state.value is ConnectionState.Connecting)) {
            return
        }
        desired = config
        attempt = 0
        open(config)
    }

    /** Skips the backoff wait, for a Retry button or when the network comes back. */
    fun reconnectNow() {
        val cfg = desired ?: return
        if (_state.value is ConnectionState.Connected) return
        attempt = 0
        open(cfg)
    }

    fun disconnect() {
        desired = null
        reconnectJob?.cancel()
        closeSocket()
        _state.value = ConnectionState.Idle
    }

    private fun closeSocket() {
        generation.incrementAndGet()
        socket?.close(1000, null)
        socket = null
        failPending("Disconnected")
    }

    private fun failPending(reason: String) {
        val all = pending.values.toList()
        pending.clear()
        all.forEach { it.completeExceptionally(RemoteException(reason)) }
    }

    private fun open(config: ServerConfig) {
        reconnectJob?.cancel()
        closeSocket()
        val gen = generation.get()
        if (attempt == 0) _state.value = ConnectionState.Connecting
        val endpoint = Endpoint(config.host, config.port, config.fingerprint)
        socket = connector.open(endpoint, PinnedTrustManager(config.fingerprint), Listener(gen) {
            scope.launch { signIn(gen, config) }
        })
    }

    private suspend fun signIn(gen: Int, config: ServerConfig) {
        try {
            val res = rawCall("hello", buildJsonObject {
                put("token", config.token)
                put("protocol", PROTOCOL_VERSION)
            })
            if (gen != generation.get()) return
            attempt = 0
            _state.value = ConnectionState.Connected(LoomJson.decodeFromJsonElement(Welcome.serializer(), res))
        } catch (e: RemoteException) {
            if (gen != generation.get()) return
            if (socket == null) return // the connection dropped; the listener reconnects
            desired = null
            closeSocket()
            _state.value = ConnectionState.Failed(e.message ?: "Loom turned this phone away")
        }
    }

    private fun scheduleReconnect(reason: String) {
        val cfg = desired ?: return
        attempt += 1
        val wait = (backoffBaseMs shl (attempt - 1).coerceAtMost(5)).coerceAtMost(MAX_BACKOFF_MS)
        _state.value = ConnectionState.Reconnecting(reason, attempt)
        reconnectJob?.cancel()
        reconnectJob = scope.launch {
            delay(wait)
            if (desired == cfg) open(cfg)
        }
    }

    private fun handleText(text: String) {
        val obj = try {
            LoomJson.parseToJsonElement(text).jsonObject
        } catch (_: Exception) {
            return
        }
        val event = obj["event"]?.jsonPrimitive?.contentOrNull
        if (event != null) {
            _events.tryEmit(RemoteEvent(event, obj["data"] ?: JsonNull))
            return
        }
        val id = obj["id"]?.jsonPrimitive?.longOrNull ?: return
        val waiter = pending.remove(id) ?: return
        if (obj["ok"]?.jsonPrimitive?.booleanOrNull == true) {
            waiter.complete(obj["result"] ?: JsonNull)
        } else {
            val msg = obj["error"]?.jsonPrimitive?.contentOrNull ?: "Loom returned an error"
            waiter.completeExceptionally(RemoteException(msg))
        }
    }

    private inner class Listener(
        private val gen: Int,
        private val onFailed: ((Throwable) -> Unit)? = null,
        private val onOpened: () -> Unit,
    ) : WebSocketListener() {
        private fun current() = gen == generation.get()

        override fun onOpen(webSocket: WebSocket, response: Response) {
            if (current()) onOpened()
        }

        override fun onMessage(webSocket: WebSocket, text: String) {
            if (current()) handleText(text)
        }

        override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
            webSocket.close(1000, null)
        }

        override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
            if (!current()) return
            lost(RemoteException("Loom closed the connection"))
        }

        override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
            if (!current()) return
            lost(t)
        }

        private fun lost(t: Throwable) {
            socket = null
            failPending("Connection to Loom lost")
            onFailed?.invoke(t)
            val mismatch = generateSequence(t) { it.cause }.filterIsInstance<CertificateMismatchException>().firstOrNull()
            when {
                mismatch != null -> {
                    desired = null
                    _state.value = ConnectionState.Failed(
                        "Loom's certificate changed (now ${shortFingerprint(mismatch.seen)}). Pair again if you reset Remote Control on the desktop.",
                    )
                }
                desired != null -> scheduleReconnect(describe(t))
                _state.value is ConnectionState.Connected -> _state.value = ConnectionState.Idle
            }
        }
    }

    /** Waits for a connection, then runs [method]. Throws [RemoteException]. */
    suspend fun callRaw(method: String, params: JsonObject = EMPTY): JsonElement {
        try {
            withTimeout(CONNECT_TIMEOUT_MS) { _state.first { it is ConnectionState.Connected || it is ConnectionState.Failed || it is ConnectionState.Idle } }
        } catch (_: TimeoutCancellationException) {
            throw RemoteException("Can't reach Loom right now")
        }
        if (_state.value !is ConnectionState.Connected) throw RemoteException("Not connected to Loom")
        return rawCall(method, params)
    }

    suspend inline fun <reified T> call(method: String, params: JsonObject = JsonObject(emptyMap())): T =
        LoomJson.decodeFromJsonElement(kotlinx.serialization.serializer<T>(), callRaw(method, params))

    private suspend fun rawCall(method: String, params: JsonObject): JsonElement {
        val ws = socket ?: throw RemoteException("Not connected to Loom")
        val id = ids.incrementAndGet()
        val waiter = CompletableDeferred<JsonElement>()
        pending[id] = waiter
        val req = buildJsonObject {
            put("id", id)
            put("method", method)
            put("params", params)
        }
        if (!ws.send(req.toString())) {
            pending.remove(id)
            throw RemoteException("Not connected to Loom")
        }
        try {
            return withTimeout(CALL_TIMEOUT_MS) { waiter.await() }
        } catch (_: TimeoutCancellationException) {
            throw RemoteException("Loom didn't answer in time")
        } finally {
            pending.remove(id)
        }
    }

    private suspend fun openOnce(endpoint: Endpoint, trust: PinnedTrustManager) {
        reconnectJob?.cancel()
        desired = null
        closeSocket()
        val gen = generation.get()
        val opened = CompletableDeferred<Unit>()
        _state.value = ConnectionState.Connecting
        socket = connector.open(
            endpoint,
            trust,
            Listener(gen, onFailed = { opened.completeExceptionally(it) }) { opened.complete(Unit) },
        )
        try {
            withTimeout(CONNECT_TIMEOUT_MS) { opened.await() }
        } catch (e: TimeoutCancellationException) {
            closeSocket()
            _state.value = ConnectionState.Idle
            throw RemoteException("Couldn't reach ${endpoint.authority}. Is the phone on the same tailnet or network?")
        } catch (e: RemoteException) {
            throw e
        } catch (e: Exception) {
            _state.value = ConnectionState.Idle
            throw RemoteException(describe(e))
        }
    }

    /**
     * For typed-in pairing: connects once without pinning and returns the
     * certificate fingerprint, for the user to compare with Loom's Settings.
     */
    suspend fun probeFingerprint(host: String, port: Int): String {
        val trust = PinnedTrustManager(null)
        openOnce(Endpoint(host, port, null), trust)
        val fp = trust.seen
        disconnect()
        return fp ?: throw RemoteException("Loom sent no certificate")
    }

    /** Redeems a pairing code and stays connected. Returns what to save. */
    suspend fun pair(endpoint: Endpoint, code: String, deviceName: String): ServerConfig {
        val fingerprint = endpoint.fingerprint ?: throw RemoteException("Missing certificate fingerprint")
        openOnce(endpoint, PinnedTrustManager(fingerprint))
        val welcome = try {
            LoomJson.decodeFromJsonElement(
                Welcome.serializer(),
                rawCall("pair", buildJsonObject {
                    put("code", PairingLink.normalizeCode(code))
                    put("device_name", deviceName)
                }),
            )
        } catch (e: RemoteException) {
            disconnect()
            throw e
        }
        val token = welcome.token ?: run {
            disconnect()
            throw RemoteException("Loom didn't send a device token")
        }
        val cfg = ServerConfig(
            host = endpoint.host,
            port = endpoint.port,
            fingerprint = fingerprint,
            token = token,
            deviceId = welcome.deviceId,
            serverName = welcome.serverName,
        )
        desired = cfg
        attempt = 0
        _state.value = ConnectionState.Connected(welcome.copy(token = null))
        return cfg
    }

    private fun describe(t: Throwable): String = when {
        t is RemoteException -> t.message ?: "Connection lost"
        generateSequence(t) { it.cause }.any { it is CertificateMismatchException } ->
            "This Loom's certificate doesn't match the pairing code. Make a new code in Loom's Settings."
        t is SSLException -> "Secure connection failed: ${t.message}"
        t is java.net.ConnectException -> "Loom isn't reachable (is Remote Control on?)"
        t is java.net.UnknownHostException -> "Unknown host"
        t is java.net.SocketTimeoutException -> "Timed out reaching Loom"
        else -> t.message ?: t.javaClass.simpleName
    }
}
