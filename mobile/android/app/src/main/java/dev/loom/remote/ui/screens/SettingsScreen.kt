package dev.loom.remote.ui.screens

import android.content.Intent
import android.provider.Settings
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.loom.remote.container
import dev.loom.remote.data.ConnectionState
import dev.loom.remote.data.NotificationPrefs
import dev.loom.remote.data.shortFingerprint
import dev.loom.remote.notify.Notifications
import dev.loom.remote.ui.components.CenteredColumn
import dev.loom.remote.ui.components.ConfirmDialog

@Composable
fun SettingsScreen() {
    val context = LocalContext.current
    val container = context.container
    val server by container.servers.server.collectAsStateWithLifecycle()
    val state by container.client.state.collectAsStateWithLifecycle()
    val prefs by container.prefs.notifications.collectAsStateWithLifecycle()
    var confirmUnpair by rememberSaveable { mutableStateOf(false) }
    val canNotify = Notifications.canPost(context)

    CenteredColumn {
        Column(
            Modifier
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            SettingsCard("Loom") {
                val s = server
                if (s != null) {
                    InfoRow("Computer", s.serverName)
                    InfoRow("Address", if (s.host.contains(':')) "[${s.host}]:${s.port}" else "${s.host}:${s.port}", mono = true)
                    InfoRow("Certificate", shortFingerprint(s.fingerprint), mono = true)
                    InfoRow(
                        "Status",
                        when (val st = state) {
                            is ConnectionState.Connected -> "Connected · Loom ${st.welcome.loomVersion}"
                            is ConnectionState.Reconnecting -> "Reconnecting"
                            is ConnectionState.Failed -> st.reason
                            ConnectionState.Connecting -> "Connecting"
                            ConnectionState.Idle -> "Not connected"
                        },
                    )
                }
                Spacer(Modifier.height(8.dp))
                OutlinedButton(onClick = { confirmUnpair = true }) { Text("Unpair this phone") }
            }

            SettingsCard("Notifications") {
                if (!canNotify) {
                    Text(
                        "Notifications are off for Loom Remote in Android settings.",
                        color = MaterialTheme.colorScheme.error,
                        style = MaterialTheme.typography.bodyMedium,
                    )
                    TextButton(onClick = {
                        context.startActivity(
                            Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                                .putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName),
                        )
                    }) { Text("Open notification settings") }
                }
                Toggle(
                    "Stay connected in the background",
                    "Keeps a connection open, with a quiet persistent notification, so alerts arrive when the app is closed.",
                    prefs.background,
                ) { v -> container.prefs.update { it.copy(background = v) } }
                Toggle("A session needs you", "Permission prompts and errors", prefs.needsYou) { v ->
                    container.prefs.update { it.copy(needsYou = v) }
                }
                Toggle("An agent asks a question", null, prefs.questions) { v ->
                    container.prefs.update { it.copy(questions = v) }
                }
                Toggle("A session is ready for its next prompt", null, prefs.idle) { v ->
                    container.prefs.update { it.copy(idle = v) }
                }
                Toggle("A session's terminal ends", null, prefs.ended) { v ->
                    container.prefs.update { it.copy(ended = v) }
                }
                Text(
                    "Muted sessions and workstreams in Loom never notify.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }

    if (confirmUnpair) {
        ConfirmDialog(
            title = "Unpair this phone?",
            body = "It forgets this Loom. To also revoke its access, remove it under Remote Control in Loom's Settings.",
            confirm = "Unpair",
            onConfirm = {
                confirmUnpair = false
                container.unpair()
            },
            onDismiss = { confirmUnpair = false },
        )
    }
}

@Composable
private fun SettingsCard(title: String, content: @Composable () -> Unit) {
    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainer),
    ) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(title, style = MaterialTheme.typography.titleMedium)
            content()
        }
    }
}

@Composable
private fun InfoRow(label: String, value: String, mono: Boolean = false) {
    Row(Modifier.fillMaxWidth()) {
        Text(label, Modifier.weight(0.35f), color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
        Text(
            value,
            Modifier.weight(0.65f),
            style = MaterialTheme.typography.bodyMedium.copy(fontFamily = if (mono) FontFamily.Monospace else FontFamily.Default),
        )
    }
}

@Composable
private fun Toggle(title: String, subtitle: String?, checked: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .toggleable(checked, role = Role.Switch, onValueChange = onChange)
            .padding(vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f).padding(end = 12.dp)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            if (subtitle != null) {
                Text(subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        Switch(checked = checked, onCheckedChange = null)
    }
}

@Suppress("unused")
private fun NotificationPrefs.anyOn() = needsYou || idle || ended || questions
