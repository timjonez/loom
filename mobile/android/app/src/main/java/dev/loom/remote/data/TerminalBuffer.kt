package dev.loom.remote.data

/** An immutable copy of a session's screen, for drawing. */
data class TerminalScreen(
    val cols: Int,
    val rows: Int,
    val fg: Int,
    val bg: Int,
    val cursor: ScreenCursor,
    val lines: List<List<ScreenSpan>>,
    /** Bumped on every change, so the UI can tell screens apart cheaply. */
    val version: Long,
    /** A phone holds the terminal's size. */
    val remoteSized: Boolean = false,
) {
    fun lineText(row: Int): String = lines.getOrNull(row)?.joinToString("") { it.text }.orEmpty()

    /** Rows down to the last one with text, for copying. */
    fun text(): String {
        val last = (rows - 1 downTo 0).firstOrNull { lineText(it).isNotBlank() } ?: return ""
        return (0..last).joinToString("\n") { lineText(it).trimEnd() }
    }

    companion object {
        val EMPTY = TerminalScreen(0, 0, 0xD8D8D8, 0x181818, ScreenCursor(0, 0, false), emptyList(), 0)
    }
}

/**
 * Rebuilds a session's screen from `terminal.frame` events: a full frame
 * replaces everything, later ones replace only the rows they carry.
 */
class TerminalBuffer {
    private var cols = 0
    private var rows = 0
    private var fg = TerminalScreen.EMPTY.fg
    private var bg = TerminalScreen.EMPTY.bg
    private var cursor = ScreenCursor(0, 0, false)
    private var lines: MutableList<List<ScreenSpan>> = mutableListOf()
    private var version = 0L
    private var started = false
    private var remoteSized = false

    /** False when a partial frame arrives before any full one; resubscribe. */
    fun apply(frame: TerminalFrame): Boolean {
        if (!frame.full && !started) return false
        if (frame.full || frame.cols != cols || frame.rows != rows) {
            if (!frame.full) return false
            cols = frame.cols
            rows = frame.rows
            lines = MutableList(rows) { emptyList() }
            started = true
        }
        fg = frame.fg
        bg = frame.bg
        cursor = frame.cursor
        remoteSized = frame.remoteSized
        for (line in frame.lines) {
            if (line.row in 0 until rows) lines[line.row] = line.spans
        }
        version += 1
        return true
    }

    fun reset() {
        started = false
        cols = 0
        rows = 0
        lines = mutableListOf()
        version += 1
    }

    fun screen(): TerminalScreen =
        if (!started) TerminalScreen.EMPTY.copy(version = version)
        else TerminalScreen(cols, rows, fg, bg, cursor, lines.toList(), version, remoteSized)
}
