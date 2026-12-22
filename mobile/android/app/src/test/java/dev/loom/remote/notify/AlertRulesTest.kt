package dev.loom.remote.notify

import dev.loom.remote.data.NotificationPrefs
import dev.loom.remote.data.Question
import dev.loom.remote.data.QuestionEvent
import dev.loom.remote.data.SessionEvent
import dev.loom.remote.data.SessionStatus
import dev.loom.remote.data.SessionView
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class AlertRulesTest {
    private val prefs = NotificationPrefs()

    private fun ev(
        prev: SessionStatus?,
        now: SessionStatus,
        muted: Boolean = false,
        workstreamMuted: Boolean = false,
    ) = SessionEvent(
        session = SessionView(id = "s1", workstreamId = "w1", title = "api", status = now, muted = muted),
        previousStatus = prev,
        workstreamTitle = "Billing",
        workstreamMuted = workstreamMuted,
    )

    @Test
    fun needsYouAlerts() {
        assertEquals(AlertKind.NEEDS_YOU, AlertRules.forSession(ev(SessionStatus.WORKING, SessionStatus.NEEDS_YOU), prefs, null))
    }

    @Test
    fun idleAlertsOnlyAfterWorking() {
        assertEquals(AlertKind.IDLE, AlertRules.forSession(ev(SessionStatus.WORKING, SessionStatus.IDLE), prefs, null))
        assertNull(AlertRules.forSession(ev(SessionStatus.NEEDS_YOU, SessionStatus.IDLE), prefs, null))
        assertNull(AlertRules.forSession(ev(SessionStatus.READY, SessionStatus.IDLE), prefs, null))
    }

    @Test
    fun endingAlertsOnlyFromARunningSession() {
        assertEquals(AlertKind.FINISHED, AlertRules.forSession(ev(SessionStatus.IDLE, SessionStatus.FINISHED), prefs, null))
        assertEquals(AlertKind.FAILED, AlertRules.forSession(ev(SessionStatus.WORKING, SessionStatus.FAILED), prefs, null))
        assertNull(AlertRules.forSession(ev(SessionStatus.READY, SessionStatus.FAILED), prefs, null))
    }

    @Test
    fun quietCases() {
        assertNull(AlertRules.forSession(ev(null, SessionStatus.NEEDS_YOU), prefs, null))
        assertNull(AlertRules.forSession(ev(SessionStatus.NEEDS_YOU, SessionStatus.NEEDS_YOU), prefs, null))
        assertNull(AlertRules.forSession(ev(SessionStatus.READY, SessionStatus.WORKING), prefs, null))
        assertNull(AlertRules.forSession(ev(SessionStatus.WORKING, SessionStatus.NEEDS_YOU, muted = true), prefs, null))
        assertNull(AlertRules.forSession(ev(SessionStatus.WORKING, SessionStatus.NEEDS_YOU, workstreamMuted = true), prefs, null))
        assertNull(AlertRules.forSession(ev(SessionStatus.WORKING, SessionStatus.NEEDS_YOU), prefs, viewingSessionId = "s1"))
    }

    @Test
    fun respectsPrefs() {
        val off = NotificationPrefs(needsYou = false, idle = false, ended = false, questions = false)
        assertNull(AlertRules.forSession(ev(SessionStatus.WORKING, SessionStatus.NEEDS_YOU), off, null))
        assertNull(AlertRules.forSession(ev(SessionStatus.WORKING, SessionStatus.IDLE), off, null))
        assertNull(AlertRules.forSession(ev(SessionStatus.WORKING, SessionStatus.FINISHED), off, null))
        val q = QuestionEvent(Question(id = "q", sessionId = "s1", workstreamId = "w1", prompt = "?"), "api", "Billing")
        assertNull(AlertRules.forQuestion(q, off))
        assertEquals(AlertKind.QUESTION, AlertRules.forQuestion(q, prefs))
    }

    @Test
    fun titles() {
        assertEquals("api needs you", AlertRules.title(AlertKind.NEEDS_YOU, "api"))
        assertEquals("Question from api", AlertRules.title(AlertKind.QUESTION, "api"))
    }
}
