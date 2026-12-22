package dev.loom.remote

import android.app.Application
import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.os.Build
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import dev.loom.remote.data.Events
import dev.loom.remote.data.LoomClient
import dev.loom.remote.data.LoomJson
import dev.loom.remote.data.LoomRepository
import dev.loom.remote.data.PrefsStore
import dev.loom.remote.data.QuestionEvent
import dev.loom.remote.data.ServerConfig
import dev.loom.remote.data.ServerStore
import dev.loom.remote.data.SessionEvent
import dev.loom.remote.notify.AlertRules
import dev.loom.remote.notify.Notifications
import dev.loom.remote.notify.RemoteService
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch
import kotlinx.serialization.json.decodeFromJsonElement

class LoomApplication : Application() {
    lateinit var container: AppContainer
        private set

    override fun onCreate() {
        super.onCreate()
        Notifications.createChannels(this)
        container = AppContainer(this)
        container.start()
    }
}

val Context.container: AppContainer get() = (applicationContext as LoomApplication).container

/**
 * Everything the app shares: the connection, the stores, and the rules that
 * decide when to stay connected and what to notify about.
 */
class AppContainer(private val app: Application) {
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    val servers = ServerStore(app)
    val prefs = PrefsStore(app)
    val client = LoomClient(scope)
    val repository = LoomRepository(client, scope)

    /** The session open on screen, so it doesn't notify about itself. */
    val viewingSessionId = MutableStateFlow<String?>(null)
    private val foreground = MutableStateFlow(false)

    fun start() {
        ProcessLifecycleOwner.get().lifecycle.addObserver(object : DefaultLifecycleObserver {
            override fun onStart(owner: LifecycleOwner) {
                foreground.value = true
            }

            override fun onStop(owner: LifecycleOwner) {
                foreground.value = false
            }
        })

        // Stay connected while paired and either on screen or alerting in the background.
        scope.launch {
            combine(servers.server, prefs.notifications, foreground) { server, p, fg ->
                Triple(server, p.background, fg)
            }.collect { (server, background, fg) ->
                when {
                    server == null -> {
                        client.disconnect()
                        repository.clear()
                        RemoteService.stop(app)
                    }
                    background -> {
                        client.connect(server)
                        if (fg) RemoteService.start(app)
                    }
                    fg -> {
                        RemoteService.stop(app)
                        client.connect(server)
                    }
                    else -> client.disconnect()
                }
            }
        }

        scope.launch {
            client.events.collect { ev ->
                val p = prefs.notifications.value
                when (ev.name) {
                    Events.SESSION_UPDATED -> {
                        val e = runCatching { LoomJson.decodeFromJsonElement<SessionEvent>(ev.data) }.getOrNull()
                            ?: return@collect
                        val viewing = viewingSessionId.value.takeIf { foreground.value }
                        AlertRules.forSession(e, p, viewing)?.let { kind ->
                            Notifications.postAlert(app, kind, e.session.id, e.session.title, e.workstreamTitle)
                        }
                    }
                    Events.QUESTION_CREATED -> {
                        val e = runCatching { LoomJson.decodeFromJsonElement<QuestionEvent>(ev.data) }.getOrNull()
                            ?: return@collect
                        AlertRules.forQuestion(e, p)?.let { kind ->
                            Notifications.postAlert(app, kind, e.question.sessionId, e.sessionTitle, e.question.prompt)
                        }
                    }
                }
            }
        }

        val cm = app.getSystemService(ConnectivityManager::class.java)
        cm.registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) {
                client.reconnectNow()
            }
        })
    }

    /** Saves a freshly paired Loom; the connection from pairing stays open. */
    fun onPaired(config: ServerConfig) {
        servers.save(config)
    }

    fun unpair() {
        servers.clear()
    }

    val supportsPostNotifications: Boolean get() = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU
}
