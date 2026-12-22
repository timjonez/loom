package dev.loom.remote

import android.Manifest
import android.content.Intent
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Dashboard
import androidx.compose.material.icons.filled.Inbox
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.navigation.NavGraph.Companion.findStartDestination
import androidx.navigation.NavHostController
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.currentBackStackEntryAsState
import androidx.navigation.compose.rememberNavController
import dev.loom.remote.data.SessionStatus
import dev.loom.remote.notify.Notifications
import dev.loom.remote.ui.LoomTheme
import dev.loom.remote.ui.components.ComputerSwitcher
import dev.loom.remote.ui.components.ConnectionBanner
import dev.loom.remote.ui.screens.BoardScreen
import dev.loom.remote.ui.screens.InboxScreen
import dev.loom.remote.ui.screens.PairScreen
import dev.loom.remote.ui.screens.SessionScreen
import dev.loom.remote.ui.screens.SettingsScreen
import dev.loom.remote.ui.screens.WorkstreamScreen
import kotlinx.coroutines.flow.MutableStateFlow

/** Where a notification tap should land. */
sealed interface DeepLink {
    data class Session(val id: String) : DeepLink
    data object Inbox : DeepLink
}

fun deepLinkOf(intent: Intent?): DeepLink? {
    if (intent == null) return null
    if (intent.getBooleanExtra(Notifications.EXTRA_OPEN_INBOX, false)) return DeepLink.Inbox
    return intent.getStringExtra(Notifications.EXTRA_SESSION_ID)?.let { DeepLink.Session(it) }
}

class MainActivity : ComponentActivity() {
    private val deepLink = MutableStateFlow<DeepLink?>(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        if (savedInstanceState == null) deepLink.value = deepLinkOf(intent)
        setContent {
            LoomTheme {
                Surface(Modifier.fillMaxSize()) {
                    val server by container.servers.server.collectAsStateWithLifecycle()
                    val adding by container.addingComputer.collectAsStateWithLifecycle()
                    if (server == null || adding) {
                        PairScreen(onCancel = if (server != null) container::cancelAddComputer else null)
                    } else {
                        AskForNotifications()
                        MainShell(deepLink)
                    }
                }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        deepLinkOf(intent)?.let { deepLink.value = it }
    }
}

/** Asks once for notification permission after pairing, on Android 13 and later. */
@Composable
private fun AskForNotifications() {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
    val context = androidx.compose.ui.platform.LocalContext.current
    val prefs = context.container.prefs
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {}
    LaunchedEffect(Unit) {
        if (!prefs.askedNotificationPermission && !Notifications.canPost(context)) {
            prefs.askedNotificationPermission = true
            launcher.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
    }
}

private object Routes {
    const val BOARD = "board"
    const val INBOX = "inbox"
    const val SETTINGS = "settings"
    const val WORKSTREAM = "workstream/{id}"
    const val SESSION = "session/{id}"
    fun workstream(id: String) = "workstream/$id"
    fun session(id: String) = "session/$id"
}

private data class Tab(val route: String, val label: String, val icon: ImageVector)

private val Tabs = listOf(
    Tab(Routes.BOARD, "Board", Icons.Default.Dashboard),
    Tab(Routes.INBOX, "Inbox", Icons.Default.Inbox),
    Tab(Routes.SETTINGS, "Settings", Icons.Default.Settings),
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun MainShell(deepLink: MutableStateFlow<DeepLink?>) {
    val container = androidx.compose.ui.platform.LocalContext.current.container
    val nav = rememberNavController()
    val snackbar = remember { SnackbarHostState() }
    val state by container.client.state.collectAsStateWithLifecycle()
    val questions by container.repository.questions.collectAsStateWithLifecycle()
    val sessions by container.repository.sessions.collectAsStateWithLifecycle()
    val profiles by container.servers.profiles.collectAsStateWithLifecycle()
    val entry by nav.currentBackStackEntryAsState()
    val route = entry?.destination?.route
    val tab = Tabs.firstOrNull { it.route == route }
    val inboxCount = questions.size +
        sessions.count { s -> s.status == SessionStatus.NEEDS_YOU && questions.none { it.sessionId == s.id } }

    val link by deepLink.collectAsStateWithLifecycle()
    LaunchedEffect(link) {
        when (val l = link) {
            is DeepLink.Session -> nav.navigate(Routes.session(l.id)) { launchSingleTop = true }
            DeepLink.Inbox -> nav.selectTab(Routes.INBOX)
            null -> {}
        }
        deepLink.value = null
    }

    Scaffold(
        snackbarHost = { SnackbarHost(snackbar) },
        topBar = {
            if (tab != null) {
                Column {
                    TopAppBar(
                        title = {
                            if (tab.route == Routes.BOARD) {
                                ComputerSwitcher(profiles, onSwitch = container::switchTo, onAdd = container::addComputer)
                            } else {
                                Text(tab.label)
                            }
                        },
                    )
                    ConnectionBanner(state, onRetry = { container.client.reconnectNow() })
                }
            }
        },
        bottomBar = {
            if (tab != null) {
                NavigationBar {
                    Tabs.forEach { t ->
                        NavigationBarItem(
                            selected = t.route == route,
                            onClick = { nav.selectTab(t.route) },
                            icon = {
                                if (t.route == Routes.INBOX && inboxCount > 0) {
                                    BadgedBox(badge = { Badge { Text("$inboxCount") } }) { Icon(t.icon, contentDescription = null) }
                                } else {
                                    Icon(t.icon, contentDescription = null)
                                }
                            },
                            label = { Text(t.label) },
                        )
                    }
                }
            }
        },
    ) { padding ->
        NavHost(nav, startDestination = Routes.BOARD, modifier = Modifier.padding(if (tab != null) padding else androidx.compose.foundation.layout.PaddingValues())) {
            composable(Routes.BOARD) {
                BoardScreen(snackbar, onOpenWorkstream = { nav.navigate(Routes.workstream(it)) })
            }
            composable(Routes.INBOX) {
                InboxScreen(snackbar, onOpenSession = { nav.navigate(Routes.session(it)) })
            }
            composable(Routes.SETTINGS) { SettingsScreen() }
            composable(Routes.WORKSTREAM) { e ->
                val id = e.arguments?.getString("id").orEmpty()
                WorkstreamScreen(
                    workstreamId = id,
                    snackbar = snackbar,
                    onBack = { nav.popBackStack() },
                    onOpenSession = { nav.navigate(Routes.session(it)) },
                )
            }
            composable(Routes.SESSION) { e ->
                SessionScreen(e.arguments?.getString("id").orEmpty(), onBack = { nav.popBackStack() })
            }
        }
    }
}

private fun NavHostController.selectTab(route: String) {
    navigate(route) {
        popUpTo(graph.findStartDestination().id) { saveState = true }
        launchSingleTop = true
        restoreState = true
    }
}
