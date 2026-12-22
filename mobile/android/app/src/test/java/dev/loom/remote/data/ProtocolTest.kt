package dev.loom.remote.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Samples shaped like what crates/loom-remote sends. */
class ProtocolTest {
    @Test
    fun decodesSessionEvents() {
        val json = """
            {"session":{"id":"s1","workstream_id":"w1","host_id":"local","title":"api","status":"needs_you",
              "cwd":"/src","worktree_path":null,"attached":true,"persistent":false,"muted":false,
              "created_at":1700000000,"updated_at":1700000100},
             "previous_status":"working","workstream_title":"Billing","workstream_muted":true}
        """.trimIndent()
        val ev = LoomJson.decodeFromString(SessionEvent.serializer(), json)
        assertEquals(SessionStatus.NEEDS_YOU, ev.session.status)
        assertEquals(SessionStatus.WORKING, ev.previousStatus)
        assertNull(ev.session.worktreePath)
        assertEquals("Billing", ev.workstreamTitle)
        assertTrue(ev.workstreamMuted)
    }

    @Test
    fun toleratesUnknownFieldsAndStatuses() {
        val json = """{"id":"s1","workstream_id":"w1","title":"x","status":"some_new_status","future":1}"""
        val s = LoomJson.decodeFromString(SessionView.serializer(), json)
        assertEquals(SessionStatus.READY, s.status)
    }

    @Test
    fun decodesQuestions() {
        val json = """
            {"question":{"id":"q1","session_id":"s1","workstream_id":"w1","prompt":"Ship it?",
              "options":[{"id":"yes","label":"Yes","recommended":true},{"id":"no","label":"No","description":"Wait"}],
              "multi_select":false,"allow_custom":true,"status":"pending","created_at":1},
             "session_title":"api","workstream_title":"Billing"}
        """.trimIndent()
        val ev = LoomJson.decodeFromString(QuestionEvent.serializer(), json)
        assertEquals(2, ev.question.options.size)
        assertTrue(ev.question.options[0].recommended)
        assertEquals("Wait", ev.question.options[1].description)
        assertEquals(QuestionStatus.PENDING, ev.question.status)
    }

    @Test
    fun decodesTerminalFramesWithFlattenedLines() {
        val json = """
            {"session_id":"s1","full":true,"cols":80,"rows":2,"fg":14211288,"bg":1579032,
             "cursor":{"row":1,"col":3,"visible":true},
             "lines":[{"row":0,"spans":[{"text":"hi"},{"text":"!","fg":16711680,"style":9}]},{"row":1,"spans":[]}]}
        """.trimIndent()
        val f = LoomJson.decodeFromString(TerminalFrame.serializer(), json)
        assertTrue(f.full)
        assertEquals(80, f.cols)
        assertEquals(0xD8D8D8, f.fg)
        assertEquals(2, f.lines.size)
        val bang = f.lines[0].spans[1]
        assertEquals(0xFF0000, bang.fg)
        assertNull(bang.bg)
        assertTrue(bang.style and SpanStyle.BOLD != 0)
        assertTrue(bang.style and SpanStyle.INVERSE != 0)
        assertFalse(bang.style and SpanStyle.ITALIC != 0)
    }

    @Test
    fun welcomeFromHelloHasNoToken() {
        val w = LoomJson.decodeFromString(
            Welcome.serializer(),
            """{"protocol":1,"device_id":"d1","server_name":"laptop","loom_version":"0.2.1"}""",
        )
        assertNull(w.token)
        assertEquals("laptop", w.serverName)
    }

    @Test
    fun runningStatuses() {
        assertTrue(SessionStatus.WORKING.isRunning)
        assertTrue(SessionStatus.IDLE.isRunning)
        assertTrue(SessionStatus.NEEDS_YOU.isRunning)
        assertFalse(SessionStatus.READY.isRunning)
        assertFalse(SessionStatus.FINISHED.isRunning)
    }
}
