package dev.loom.remote.data

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import okhttp3.tls.HandshakeCertificates
import okhttp3.tls.HeldCertificate
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Before
import org.junit.Test
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger

/** Speaks enough of Loom's gateway protocol for the client to talk to. */
private class FakeLoom : WebSocketListener() {
    val sockets = CopyOnWriteArrayList<WebSocket>()
    val methods = CopyOnWriteArrayList<String>()
    val connections = AtomicInteger(0)

    override fun onOpen(webSocket: WebSocket, response: Response) {
        connections.incrementAndGet()
        sockets += webSocket
    }

    override fun onMessage(webSocket: WebSocket, text: String) {
        val req = LoomJson.parseToJsonElement(text).jsonObject
        val id = req["id"]!!.jsonPrimitive.int
        val method = req["method"]!!.jsonPrimitive.content
        val params = req["params"]?.jsonObject ?: JsonObject(emptyMap())
        methods += method
        fun ok(result: kotlinx.serialization.json.JsonElement) =
            webSocket.send(buildJsonObject { put("id", id); put("ok", true); put("result", result) }.toString())
        fun err(msg: String) =
            webSocket.send(buildJsonObject { put("id", id); put("ok", false); put("error", msg) }.toString())
        fun welcome(token: String?) = buildJsonObject {
            put("protocol", 1)
            put("device_id", "dev-1")
            put("server_name", "laptop")
            put("loom_version", "0.2.1")
            if (token != null) put("token", token)
        }
        when (method) {
            "hello" -> if (params["token"]?.jsonPrimitive?.content == "good") ok(welcome(null)) else {
                err("unknown device token")
                webSocket.close(1008, "unauthorized")
            }
            "pair" -> if (params["code"]?.jsonPrimitive?.content == "ABCD2345") ok(welcome("good")) else err("invalid pairing code")
            "session.list" -> {
                webSocket.send("""{"event":"state.changed","data":{}}""")
                ok(JsonArray(emptyList()))
            }
            else -> err("unknown method $method")
        }
    }

    override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
        webSocket.close(1000, null)
    }
}

private val PlainConnector = Connector { endpoint, _, listener ->
    OkHttpClient().newWebSocket(Request.Builder().url("ws://${endpoint.authority}/").build(), listener)
}

class LoomClientTest {
    private lateinit var server: MockWebServer
    private val fake = FakeLoom()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    @Before
    fun setUp() {
        server = MockWebServer()
        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest) = MockResponse().withWebSocketUpgrade(fake)
        }
    }

    @After
    fun tearDown() {
        scope.cancel()
        server.shutdown()
    }

    private fun config(token: String = "good", fingerprint: String = "00".repeat(32)) = ServerConfig(
        host = server.hostName,
        port = server.port,
        fingerprint = fingerprint,
        token = token,
        deviceId = "dev-1",
        serverName = "laptop",
    )

    private fun <T> await(block: suspend () -> T): T = runBlocking { withTimeout(10_000) { block() } }

    @Test
    fun signsInCallsAndReceivesEvents() {
        server.start()
        val client = LoomClient(scope, PlainConnector)
        client.connect(config())
        val connected = await { client.state.first { it is ConnectionState.Connected } } as ConnectionState.Connected
        assertEquals("laptop", connected.welcome.serverName)
        assertNull(connected.welcome.token)

        val event = scope.async { client.events.first() }
        val sessions: List<SessionView> = await { client.call("session.list") }
        assertTrue(sessions.isEmpty())
        assertEquals("state.changed", await { event.await() }.name)
        assertEquals(listOf("hello", "session.list"), fake.methods.toList())
        client.disconnect()
    }

    @Test
    fun errorsFromLoomBecomeRemoteExceptions() {
        server.start()
        val client = LoomClient(scope, PlainConnector)
        client.connect(config())
        await { client.state.first { it is ConnectionState.Connected } }
        try {
            await { client.callRaw("nope") }
            fail("expected an error")
        } catch (e: RemoteException) {
            assertEquals("unknown method nope", e.message)
        }
        client.disconnect()
    }

    @Test
    fun aRejectedTokenStopsWithoutRetrying() {
        server.start()
        val client = LoomClient(scope, PlainConnector, backoffBaseMs = 10)
        client.connect(config(token = "revoked"))
        val failed = await { client.state.first { it is ConnectionState.Failed } } as ConnectionState.Failed
        assertEquals("unknown device token", failed.reason)
        Thread.sleep(300)
        assertEquals(1, fake.connections.get())
        assertTrue(client.state.value is ConnectionState.Failed)
    }

    @Test
    fun reconnectsAfterTheConnectionDrops() {
        server.start()
        val client = LoomClient(scope, PlainConnector, backoffBaseMs = 10)
        client.connect(config())
        await { client.state.first { it is ConnectionState.Connected } }
        fake.sockets.first().close(1001, "restarting")
        await { client.state.first { it is ConnectionState.Reconnecting } }
        await { client.state.first { it is ConnectionState.Connected } }
        assertEquals(2, fake.connections.get())
        client.disconnect()
        assertEquals(ConnectionState.Idle, client.state.value)
    }

    @Test
    fun callsFailFastWhenDisconnected() {
        val client = LoomClient(scope, PlainConnector)
        try {
            await { client.callRaw("session.list") }
            fail("expected an error")
        } catch (e: RemoteException) {
            assertEquals("Not connected to Loom", e.message)
        }
    }

    @Test
    fun pairingReturnsTheConfigToSave() {
        server.start()
        val client = LoomClient(scope, PlainConnector)
        val cfg = await {
            client.pair(Endpoint(server.hostName, server.port, "ab".repeat(32)), "abcd-2345", "Pixel")
        }
        assertEquals("good", cfg.token)
        assertEquals("dev-1", cfg.deviceId)
        assertEquals("ab".repeat(32), cfg.fingerprint)
        assertTrue(client.state.value is ConnectionState.Connected)
        client.disconnect()
    }

    @Test
    fun aWrongPairingCodeIsReported() {
        server.start()
        val client = LoomClient(scope, PlainConnector)
        try {
            await { client.pair(Endpoint(server.hostName, server.port, "ab".repeat(32)), "ZZZZ9999", "Pixel") }
            fail("expected an error")
        } catch (e: RemoteException) {
            assertEquals("invalid pairing code", e.message)
        }
        assertEquals(ConnectionState.Idle, client.state.value)
    }

    private fun startTls(): HeldCertificate {
        val held = HeldCertificate.Builder().commonName("loom").build()
        server.useHttps(HandshakeCertificates.Builder().heldCertificate(held).build().sslSocketFactory(), false)
        server.start()
        return held
    }

    @Test
    fun tlsConnectsWhenTheFingerprintMatches() {
        val held = startTls()
        val client = LoomClient(scope)
        client.connect(config(fingerprint = sha256Hex(held.certificate.encoded)))
        await { client.state.first { it is ConnectionState.Connected } }
        client.disconnect()
    }

    @Test
    fun tlsRefusesAChangedCertificate() {
        startTls()
        val client = LoomClient(scope, backoffBaseMs = 10)
        client.connect(config(fingerprint = "00".repeat(32)))
        val failed = await { client.state.first { it is ConnectionState.Failed } } as ConnectionState.Failed
        assertTrue(failed.reason, failed.reason.contains("certificate changed"))
        assertEquals(0, fake.connections.get())
    }

    @Test
    fun probeReportsTheServersFingerprint() {
        val held = startTls()
        val client = LoomClient(scope)
        val fp = await { client.probeFingerprint(server.hostName, server.port) }
        assertEquals(sha256Hex(held.certificate.encoded), fp)
        assertEquals(ConnectionState.Idle, client.state.value)
        assertFalse(fake.methods.contains("hello"))
    }
}
