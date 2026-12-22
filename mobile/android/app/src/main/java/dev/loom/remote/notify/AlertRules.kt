package dev.loom.remote.notify

import dev.loom.remote.data.NotificationPrefs
import dev.loom.remote.data.QuestionEvent
import dev.loom.remote.data.SessionEvent
import dev.loom.remote.data.SessionStatus

enum class AlertKind { NEEDS_YOU, IDLE, FINISHED, FAILED, QUESTION }

/** Decides which pushed events become phone notifications. Mirrors the desktop's rules. */
object AlertRules {
    /**
     * [viewingSessionId] is the session open on screen while the app is in the
     * foreground; it never alerts.
     */
    fun forSession(ev: SessionEvent, prefs: NotificationPrefs, viewingSessionId: String?): AlertKind? {
        val s = ev.session
        val prev = ev.previousStatus ?: return null
        if (prev == s.status) return null
        if (s.muted || ev.workstreamMuted) return null
        if (viewingSessionId == s.id) return null
        return when (s.status) {
            SessionStatus.NEEDS_YOU -> AlertKind.NEEDS_YOU.takeIf { prefs.needsYou }
            SessionStatus.IDLE -> AlertKind.IDLE.takeIf { prefs.idle && prev == SessionStatus.WORKING }
            SessionStatus.FINISHED -> AlertKind.FINISHED.takeIf { prefs.ended && prev.isRunning }
            SessionStatus.FAILED -> AlertKind.FAILED.takeIf { prefs.ended && prev.isRunning }
            SessionStatus.READY, SessionStatus.WORKING -> null
        }
    }

    fun forQuestion(ev: QuestionEvent, prefs: NotificationPrefs): AlertKind? =
        AlertKind.QUESTION.takeIf { prefs.questions }

    fun title(kind: AlertKind, sessionTitle: String): String = when (kind) {
        AlertKind.NEEDS_YOU -> "$sessionTitle needs you"
        AlertKind.IDLE -> "$sessionTitle is ready"
        AlertKind.FINISHED -> "$sessionTitle finished"
        AlertKind.FAILED -> "$sessionTitle failed"
        AlertKind.QUESTION -> "Question from $sessionTitle"
    }
}
