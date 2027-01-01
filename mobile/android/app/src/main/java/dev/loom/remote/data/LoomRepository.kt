package dev.loom.remote.data

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.flow.filterIsInstance
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put

/** Control-key sequences for the session key bar. */
object Keys {
    const val ESC = "\u001b"
    const val TAB = "\t"
    const val ENTER = "\r"
    const val CTRL_C = "\u0003"
    const val CTRL_D = "\u0004"
    const val UP = "\u001b[A"
    const val DOWN = "\u001b[B"
    const val RIGHT = "\u001b[C"
    const val LEFT = "\u001b[D"
    const val SHIFT_TAB = "\u001b[Z"
}

/**
 * What the screens read and do. Keeps the lists the Board and Inbox show up
 * to date from Loom's pushed events.
 */
class LoomRepository(
    private val client: LoomClient,
    private val scope: CoroutineScope,
) {
    private val _workstreams = MutableStateFlow<List<WorkstreamView>>(emptyList())
    val workstreams: StateFlow<List<WorkstreamView>> = _workstreams.asStateFlow()

    private val _sessions = MutableStateFlow<List<SessionView>>(emptyList())
    val sessions: StateFlow<List<SessionView>> = _sessions.asStateFlow()

    private val _questions = MutableStateFlow<List<Question>>(emptyList())
    val questions: StateFlow<List<Question>> = _questions.asStateFlow()

    private val _refreshing = MutableStateFlow(false)
    val refreshing: StateFlow<Boolean> = _refreshing.asStateFlow()

    private val _loaded = MutableStateFlow(false)
    /** True once the first refresh after connecting finished. */
    val loaded: StateFlow<Boolean> = _loaded.asStateFlow()

    val state: StateFlow<ConnectionState> get() = client.state

    private val refreshLock = Mutex()
    private var pendingRefresh: Job? = null

    init {
        scope.launch {
            client.state.collect { if (it is ConnectionState.Connected) refreshQuietly() }
        }
        scope.launch {
            client.events.collect { ev ->
                when (ev.name) {
                    Events.SESSION_UPDATED -> runCatching {
                        LoomJson.decodeFromJsonElement<SessionEvent>(ev.data)
                    }.getOrNull()?.let { upsertSession(it.session) }
                    Events.STATE_CHANGED, Events.QUESTION_CREATED -> debounceRefresh()
                }
            }
        }
    }

    private fun upsertSession(s: SessionView) {
        val list = _sessions.value
        val i = list.indexOfFirst { it.id == s.id }
        _sessions.value = if (i >= 0) list.toMutableList().also { it[i] = s } else list + s
    }

    private fun debounceRefresh() {
        pendingRefresh?.cancel()
        pendingRefresh = scope.launch {
            delay(150)
            refreshQuietly()
        }
    }

    private suspend fun refreshQuietly() = runCatching { refresh() }

    /** Re-reads workstreams, sessions and pending questions. */
    suspend fun refresh() = refreshLock.withLock {
        _refreshing.value = true
        try {
            _workstreams.value = client.call("workstream.list")
            _sessions.value = client.call("session.list")
            _questions.value = client.call(
                "question.list",
                buildJsonObject { put("status", "pending") },
            )
            _loaded.value = true
        } finally {
            _refreshing.value = false
        }
    }

    fun clear() {
        _workstreams.value = emptyList()
        _sessions.value = emptyList()
        _questions.value = emptyList()
        _loaded.value = false
    }

    /** Drops what was shown for the previous computer, and reloads if already connected to the new one. */
    fun reset() {
        pendingRefresh?.cancel()
        clear()
        if (client.state.value is ConnectionState.Connected) scope.launch { refreshQuietly() }
    }

    suspend fun workstream(id: String): WorkstreamDetail =
        client.call("workstream.get", buildJsonObject { put("workstream_id", id) })

    suspend fun createWorkstream(title: String, cwd: String): WorkstreamView =
        client.call<WorkstreamView>("workstream.create", buildJsonObject {
            put("title", title)
            put("cwd", cwd)
        }).also { refreshQuietly() }

    suspend fun setWorkstreamMuted(id: String, muted: Boolean): WorkstreamView =
        client.call<WorkstreamView>("workstream.update", buildJsonObject {
            put("workstream_id", id)
            put("muted", muted)
        }).also { refreshQuietly() }

    suspend fun archiveWorkstream(id: String) {
        client.callRaw("workstream.archive", buildJsonObject { put("workstream_id", id) })
        refreshQuietly()
    }

    suspend fun createSession(
        workstreamId: String,
        title: String?,
        command: List<String>,
        useWorktree: Boolean,
    ): SessionView = client.call<SessionView>("session.create", buildJsonObject {
        put("workstream_id", workstreamId)
        if (!title.isNullOrBlank()) put("title", title)
        put("use_worktree", useWorktree)
        put("command", buildJsonArray { command.forEach { add(kotlinx.serialization.json.JsonPrimitive(it)) } })
    }).also { upsertSession(it) }

    suspend fun launchSession(id: String): SessionView =
        client.call<SessionView>("session.launch", sessionParams(id)).also { upsertSession(it) }

    suspend fun stopSession(id: String): SessionView =
        client.call<SessionView>("session.stop", sessionParams(id)).also { upsertSession(it) }

    suspend fun renameSession(id: String, title: String): SessionView =
        client.call<SessionView>("session.update", buildJsonObject {
            put("session_id", id)
            put("title", title)
        }).also { upsertSession(it) }

    suspend fun setSessionMuted(id: String, muted: Boolean): SessionView =
        client.call<SessionView>("session.update", buildJsonObject {
            put("session_id", id)
            put("muted", muted)
        }).also { upsertSession(it) }

    /** Types [text] into the session, pressing Enter after it when [enter]. */
    suspend fun send(id: String, text: String, enter: Boolean = true) {
        client.callRaw("session.send", buildJsonObject {
            put("session_id", id)
            put("data", text)
            put("enter", enter)
        })
    }

    /** Sends raw keys such as [Keys.ESC]. */
    suspend fun input(id: String, data: String) {
        client.callRaw("session.input", buildJsonObject {
            put("session_id", id)
            put("data", data)
        })
    }

    suspend fun answer(questionId: String, selectedIds: List<String>, customText: String?): Question =
        client.call<Question>("question.answer", buildJsonObject {
            put("question_id", questionId)
            put("selected_ids", buildJsonArray { selectedIds.forEach { add(kotlinx.serialization.json.JsonPrimitive(it)) } })
            if (!customText.isNullOrBlank()) put("custom_text", customText)
        }).also { done -> _questions.value = _questions.value.filterNot { it.id == done.id } }

    suspend fun dismiss(questionId: String): Question =
        client.call<Question>("question.dismiss", buildJsonObject { put("question_id", questionId) })
            .also { done -> _questions.value = _questions.value.filterNot { it.id == done.id } }

    /**
     * Sizes the session's terminal for this phone until [releaseTerminal],
     * unsubscribing, or someone typing in it on the desktop. Returns the size
     * Loom used, which it clamps.
     */
    suspend fun resizeTerminal(id: String, cols: Int, rows: Int): Pair<Int, Int> {
        val res = client.callRaw("terminal.resize", buildJsonObject {
            put("session_id", id)
            put("cols", cols)
            put("rows", rows)
        }).jsonObject
        return (res["cols"]?.jsonPrimitive?.int ?: cols) to (res["rows"]?.jsonPrimitive?.int ?: rows)
    }

    /** Gives the terminal's size back to the desktop. */
    suspend fun releaseTerminal(id: String) {
        client.callRaw("terminal.release", sessionParams(id))
    }

    /** Fetches a page of scrollback history lines above the visible screen (oldest first). */
    suspend fun scrollback(id: String, offset: Int = 0, limit: Int = 200): ScrollbackSlice =
        client.call("terminal.scrollback", buildJsonObject {
            put("session_id", id)
            put("offset", offset)
            put("limit", limit)
        })

    /** Forwards a scroll gesture (positive = up, negative = down) to a mouse/alt-scroll program. */
    suspend fun scrollTerminal(id: String, lines: Int) {
        if (lines == 0) return
        client.callRaw("terminal.scroll", buildJsonObject {
            put("session_id", id)
            put("lines", lines)
        })
    }

    /**
     * The session's screen as frames. Subscribes while collected, and again
     * after every reconnect; the first frame after each subscribe is full.
     */
    fun terminalFrames(sessionId: String): Flow<TerminalUpdate> = callbackFlow {
        val events = launch {
            client.events.collect { ev ->
                when (ev.name) {
                    Events.TERMINAL_FRAME -> runCatching {
                        LoomJson.decodeFromJsonElement<TerminalFrame>(ev.data)
                    }.getOrNull()?.takeIf { it.sessionId == sessionId }?.let { trySend(TerminalUpdate.Frame(it)) }
                    Events.TERMINAL_CLOSED -> runCatching {
                        LoomJson.decodeFromJsonElement<TerminalClosed>(ev.data)
                    }.getOrNull()?.takeIf { it.sessionId == sessionId }?.let { trySend(TerminalUpdate.Closed) }
                }
            }
        }
        val subscriber = launch {
            client.state.filterIsInstance<ConnectionState.Connected>().collect {
                try {
                    client.callRaw("terminal.subscribe", sessionParams(sessionId))
                    trySend(TerminalUpdate.Subscribed)
                } catch (e: RemoteException) {
                    trySend(TerminalUpdate.Unavailable(e.message ?: "No terminal"))
                }
            }
        }
        awaitClose {
            events.cancel()
            subscriber.cancel()
            scope.launch {
                runCatching { client.callRaw("terminal.unsubscribe", sessionParams(sessionId)) }
            }
        }
    }

    private fun sessionParams(id: String): JsonObject = buildJsonObject { put("session_id", id) }
}

sealed interface TerminalUpdate {
    data object Subscribed : TerminalUpdate
    data class Frame(val frame: TerminalFrame) : TerminalUpdate
    data object Closed : TerminalUpdate
    data class Unavailable(val reason: String) : TerminalUpdate
}
