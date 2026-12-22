package dev.loom.remote.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class TerminalBufferTest {
    private fun frame(full: Boolean, cols: Int = 10, rows: Int = 3, vararg lines: Pair<Int, String>) = TerminalFrame(
        sessionId = "s1",
        full = full,
        cols = cols,
        rows = rows,
        fg = 0xFFFFFF,
        bg = 0,
        cursor = ScreenCursor(0, 0, true),
        lines = lines.map { (row, text) -> FrameLine(row, listOf(ScreenSpan(text))) },
    )

    @Test
    fun ignoresPartialFramesBeforeAFullOne() {
        val buf = TerminalBuffer()
        assertFalse(buf.apply(frame(false, 10, 3, 0 to "x")))
        assertEquals(0, buf.screen().rows)
    }

    @Test
    fun appliesFullThenPartialFrames() {
        val buf = TerminalBuffer()
        assertTrue(buf.apply(frame(true, 10, 3, 0 to "one", 1 to "two", 2 to "")))
        assertTrue(buf.apply(frame(false, 10, 3, 1 to "TWO")))
        val s = buf.screen()
        assertEquals("one", s.lineText(0))
        assertEquals("TWO", s.lineText(1))
        assertEquals("one\nTWO", s.text())
    }

    @Test
    fun aResizeNeedsAFullFrame() {
        val buf = TerminalBuffer()
        buf.apply(frame(true, 10, 3, 0 to "a"))
        assertFalse(buf.apply(frame(false, 20, 3, 0 to "b")))
        assertTrue(buf.apply(frame(true, 20, 4, 3 to "c")))
        val s = buf.screen()
        assertEquals(20, s.cols)
        assertEquals(4, s.rows)
        assertEquals("", s.lineText(0))
        assertEquals("c", s.lineText(3))
    }

    @Test
    fun ignoresRowsOutOfRange() {
        val buf = TerminalBuffer()
        assertTrue(buf.apply(frame(true, 10, 2, 0 to "a", 5 to "zzz")))
        assertEquals(2, buf.screen().lines.size)
    }

    @Test
    fun versionChangesOnEveryUpdate() {
        val buf = TerminalBuffer()
        val v0 = buf.screen().version
        buf.apply(frame(true, 10, 1, 0 to "a"))
        val v1 = buf.screen().version
        buf.apply(frame(false, 10, 1, 0 to "b"))
        assertTrue(v1 > v0)
        assertTrue(buf.screen().version > v1)
        buf.reset()
        assertEquals(0, buf.screen().rows)
    }
}
