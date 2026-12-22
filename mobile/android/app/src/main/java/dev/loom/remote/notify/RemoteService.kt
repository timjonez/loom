package dev.loom.remote.notify

import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import androidx.core.app.ServiceCompat
import androidx.lifecycle.LifecycleService
import androidx.lifecycle.lifecycleScope
import dev.loom.remote.container
import dev.loom.remote.data.ConnectionState
import kotlinx.coroutines.launch

/**
 * Keeps the connection to Loom open while the app is in the background, so
 * "needs you" and question alerts arrive. Loom is reached over a private
 * network, so there's no push service to lean on.
 */
class RemoteService : LifecycleService() {
    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        super.onStartCommand(intent, flags, startId)
        val type = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
        } else {
            0
        }
        ServiceCompat.startForeground(
            this,
            Notifications.SERVICE_ID,
            Notifications.serviceNotification(this, "Connecting…"),
            type,
        )
        if (!started) {
            started = true
            lifecycleScope.launch {
                container.client.state.collect { st ->
                    val name = container.servers.server.value?.serverName ?: "Loom"
                    val text = when (st) {
                        is ConnectionState.Connected -> "Connected to ${st.welcome.serverName}"
                        is ConnectionState.Reconnecting -> "Reconnecting to $name…"
                        is ConnectionState.Failed -> st.reason
                        ConnectionState.Connecting -> "Connecting to $name…"
                        ConnectionState.Idle -> "Not connected"
                    }
                    getSystemService(NotificationManager::class.java)
                        .notify(Notifications.SERVICE_ID, Notifications.serviceNotification(this@RemoteService, text))
                }
            }
        }
        return START_STICKY
    }

    private var started = false

    companion object {
        fun start(context: Context) {
            try {
                context.startForegroundService(Intent(context, RemoteService::class.java))
            } catch (_: Exception) {
                // Not allowed from the background; the app starts it next time it's opened.
            }
        }

        fun stop(context: Context) {
            context.stopService(Intent(context, RemoteService::class.java))
        }
    }
}
