package dev.loom.remote.notify

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import dev.loom.remote.MainActivity
import dev.loom.remote.R

object Notifications {
    const val CHANNEL_SERVICE = "connection"
    const val CHANNEL_NEEDS_YOU = "needs_you"
    const val CHANNEL_UPDATES = "updates"
    const val CHANNEL_QUESTIONS = "questions"
    const val SERVICE_ID = 1

    const val EXTRA_SESSION_ID = "dev.loom.remote.SESSION_ID"
    const val EXTRA_OPEN_INBOX = "dev.loom.remote.OPEN_INBOX"

    fun createChannels(context: Context) {
        val nm = context.getSystemService(NotificationManager::class.java)
        nm.createNotificationChannels(
            listOf(
                NotificationChannel(CHANNEL_NEEDS_YOU, "Needs you", NotificationManager.IMPORTANCE_HIGH)
                    .apply { description = "A session is waiting on a permission prompt or error" },
                NotificationChannel(CHANNEL_QUESTIONS, "Agent questions", NotificationManager.IMPORTANCE_HIGH)
                    .apply { description = "An agent asked you something in the Inbox" },
                NotificationChannel(CHANNEL_UPDATES, "Session updates", NotificationManager.IMPORTANCE_DEFAULT)
                    .apply { description = "A session is ready for its next prompt, or its terminal ended" },
                NotificationChannel(CHANNEL_SERVICE, "Connection to Loom", NotificationManager.IMPORTANCE_MIN)
                    .apply {
                        description = "Shown while the app stays connected for alerts"
                        setShowBadge(false)
                    },
            ),
        )
    }

    fun canPost(context: Context): Boolean =
        Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) ==
            PackageManager.PERMISSION_GRANTED

    private fun openIntent(context: Context, sessionId: String?, inbox: Boolean, requestCode: Int): PendingIntent {
        val intent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            sessionId?.let { putExtra(EXTRA_SESSION_ID, it) }
            if (inbox) putExtra(EXTRA_OPEN_INBOX, true)
        }
        return PendingIntent.getActivity(
            context,
            requestCode,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }

    fun serviceNotification(context: Context, text: String) =
        NotificationCompat.Builder(context, CHANNEL_SERVICE)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle("Loom Remote")
            .setContentText(text)
            .setOngoing(true)
            .setSilent(true)
            .setPriority(NotificationCompat.PRIORITY_MIN)
            .setContentIntent(openIntent(context, null, false, 0))
            .build()

    /** Clears every alert, leaving the background connection's notification. */
    fun cancelAlerts(context: Context) {
        val nm = context.getSystemService(NotificationManager::class.java)
        nm.activeNotifications.filter { it.id != SERVICE_ID }.forEach { nm.cancel(it.tag, it.id) }
    }

    fun postAlert(
        context: Context,
        kind: AlertKind,
        sessionId: String,
        sessionTitle: String,
        body: String,
    ) {
        if (!canPost(context)) return
        val channel = when (kind) {
            AlertKind.NEEDS_YOU -> CHANNEL_NEEDS_YOU
            AlertKind.QUESTION -> CHANNEL_QUESTIONS
            else -> CHANNEL_UPDATES
        }
        val id = (sessionId + kind.name).hashCode()
        val n = NotificationCompat.Builder(context, channel)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(AlertRules.title(kind, sessionTitle.ifBlank { "A session" }))
            .setContentText(body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .setAutoCancel(true)
            .setCategory(if (kind == AlertKind.QUESTION) NotificationCompat.CATEGORY_MESSAGE else NotificationCompat.CATEGORY_STATUS)
            .setContentIntent(openIntent(context, sessionId, kind == AlertKind.QUESTION, id))
            .build()
        try {
            NotificationManagerCompat.from(context).notify(id, n)
        } catch (_: SecurityException) {
            // Permission was revoked between the check and the post.
        }
    }
}
