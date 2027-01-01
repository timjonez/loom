package dev.loom.remote.data

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

/** Remote Control protocol version this app speaks; see docs/remote-protocol.md. */
const val PROTOCOL_VERSION = 1

val LoomJson = Json {
    ignoreUnknownKeys = true
    explicitNulls = false
    coerceInputValues = true
}

@Serializable
enum class SessionStatus(val label: String) {
    @SerialName("ready") READY("Ready"),
    @SerialName("working") WORKING("Working"),
    @SerialName("idle") IDLE("Idle"),
    @SerialName("needs_you") NEEDS_YOU("Needs you"),
    @SerialName("finished") FINISHED("Finished"),
    @SerialName("failed") FAILED("Failed");

    /** The terminal's program is alive: working, idle or waiting on the user. */
    val isRunning: Boolean get() = this == WORKING || this == IDLE || this == NEEDS_YOU
}

@Serializable
enum class WorkstreamStatus {
    @SerialName("active") ACTIVE,
    @SerialName("archived") ARCHIVED,
}

@Serializable
data class WorkstreamView(
    val id: String,
    val title: String,
    @SerialName("ticket_id") val ticketId: String? = null,
    @SerialName("default_host_id") val defaultHostId: String = "local",
    @SerialName("default_cwd") val defaultCwd: String = "",
    val status: WorkstreamStatus = WorkstreamStatus.ACTIVE,
    val muted: Boolean = false,
    val details: String = "",
    @SerialName("session_count") val sessionCount: Int = 0,
    @SerialName("created_at") val createdAt: Long = 0,
    @SerialName("updated_at") val updatedAt: Long = 0,
)

@Serializable
data class SessionView(
    val id: String,
    @SerialName("workstream_id") val workstreamId: String,
    @SerialName("host_id") val hostId: String = "local",
    val title: String,
    val status: SessionStatus = SessionStatus.READY,
    val cwd: String = "",
    @SerialName("worktree_path") val worktreePath: String? = null,
    val attached: Boolean = false,
    val persistent: Boolean = false,
    val muted: Boolean = false,
    @SerialName("created_at") val createdAt: Long = 0,
    @SerialName("updated_at") val updatedAt: Long = 0,
)

@Serializable
data class WorkstreamDetail(
    val workstream: WorkstreamView,
    val sessions: List<SessionView> = emptyList(),
)

@Serializable
enum class QuestionStatus {
    @SerialName("pending") PENDING,
    @SerialName("answered") ANSWERED,
    @SerialName("dismissed") DISMISSED,
    @SerialName("expired") EXPIRED,
}

@Serializable
data class QuestionOption(
    val id: String,
    val label: String,
    val description: String = "",
    val recommended: Boolean = false,
)

@Serializable
data class QuestionAnswer(
    @SerialName("selected_ids") val selectedIds: List<String> = emptyList(),
    @SerialName("selected_labels") val selectedLabels: List<String> = emptyList(),
    @SerialName("custom_text") val customText: String? = null,
)

@Serializable
data class Question(
    val id: String,
    @SerialName("session_id") val sessionId: String,
    @SerialName("workstream_id") val workstreamId: String,
    val prompt: String,
    val context: String = "",
    val options: List<QuestionOption> = emptyList(),
    @SerialName("multi_select") val multiSelect: Boolean = false,
    @SerialName("allow_custom") val allowCustom: Boolean = true,
    val status: QuestionStatus = QuestionStatus.PENDING,
    val answer: QuestionAnswer? = null,
    @SerialName("created_at") val createdAt: Long = 0,
    @SerialName("answered_at") val answeredAt: Long? = null,
)

/** The reply to `hello` and `pair`. Only `pair` includes the [token]. */
@Serializable
data class Welcome(
    val protocol: Int,
    @SerialName("device_id") val deviceId: String,
    @SerialName("server_name") val serverName: String,
    @SerialName("loom_version") val loomVersion: String = "",
    val token: String? = null,
)

@Serializable
data class SessionEvent(
    val session: SessionView,
    @SerialName("previous_status") val previousStatus: SessionStatus? = null,
    @SerialName("workstream_title") val workstreamTitle: String = "",
    @SerialName("workstream_muted") val workstreamMuted: Boolean = false,
)

@Serializable
data class QuestionEvent(
    val question: Question,
    @SerialName("session_title") val sessionTitle: String = "",
    @SerialName("workstream_title") val workstreamTitle: String = "",
)

object SpanStyle {
    const val BOLD = 1
    const val ITALIC = 1 shl 1
    const val UNDERLINE = 1 shl 2
    const val INVERSE = 1 shl 3
    const val DIM = 1 shl 4
    const val STRIKEOUT = 1 shl 5
}

/** A run of terminal cells with one style; colors are 0xRRGGBB, or null for the default. */
@Serializable
data class ScreenSpan(
    val text: String,
    val fg: Int? = null,
    val bg: Int? = null,
    val style: Int = 0,
)

@Serializable
data class ScreenCursor(val row: Int, val col: Int, val visible: Boolean = true)

@Serializable
data class ScreenLine(val spans: List<ScreenSpan> = emptyList())

@Serializable
data class FrameLine(val row: Int, val spans: List<ScreenSpan> = emptyList())

@Serializable
data class TerminalFrame(
    @SerialName("session_id") val sessionId: String,
    val full: Boolean,
    val cols: Int,
    val rows: Int,
    val fg: Int,
    val bg: Int,
    val cursor: ScreenCursor,
    val lines: List<FrameLine> = emptyList(),
    /** A phone holds the terminal's size; false once the desktop takes it back. */
    @SerialName("remote_sized") val remoteSized: Boolean = false,
    /** Scrollback history lines available above the visible screen (0 in alt screen). */
    @SerialName("history_lines") val historyLines: Int = 0,
    /** True when the running program handles scroll events itself (mouse or alternate scroll). */
    @SerialName("mouse_scroll") val mouseScroll: Boolean = false,
)

@Serializable
data class ScrollbackSlice(
    val total: Int = 0,
    val offset: Int = 0,
    val lines: List<ScreenLine> = emptyList(),
)

@Serializable
data class TerminalClosed(@SerialName("session_id") val sessionId: String)

@Serializable
data class SessionReadResult(
    @SerialName("session_id") val sessionId: String,
    val status: SessionStatus,
    val attached: Boolean,
    val text: String,
)

object Events {
    const val SESSION_UPDATED = "session.updated"
    const val QUESTION_CREATED = "question.created"
    const val STATE_CHANGED = "state.changed"
    const val TERMINAL_FRAME = "terminal.frame"
    const val TERMINAL_CLOSED = "terminal.closed"
}
