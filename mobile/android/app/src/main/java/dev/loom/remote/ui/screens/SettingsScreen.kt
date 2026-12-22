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
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.RadioButton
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
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.loom.remote.container
import dev.loom.remote.data.ConnectionState
import dev.loom.remote.data.NotificationPrefs
import dev.loom.remote.data.address
import dev.loom.remote.data.shortFingerprint
import dev.loom.remote.notify.Notifications
import dev.loom.remote.ui.components.CenteredColumn
import dev.loom.remote.ui.components.ConfirmDialog

@Composable
fun SettingsScreen() {
    val context = LocalContext.current
    val container = context.container
    val profiles by container.servers.profiles.collectAsStateWithLifecycle()
    val state by container.client.state.collectAsStateWithLifecycle()
    val prefs by container.prefs.notifications.collectAsStateWithLifecycle()
    var confirmRemove by rememberSaveable { mutableStateOf<String?>(null) }
    val canNotify = Notifications.canPost(context)

    CenteredColumn {
        Column(
            Modifier
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            SettingsCard("Computers") {
                val current = profiles.current
                profiles.computers.forEach { c ->
                    val isCurrent = c.deviceId == current?.deviceId
                    ComputerRow(c.serverName, c.address, isCurrent) { container.switchTo(c.deviceId) }
                    if (isCurrent) {
                        Column(Modifier.padding(start = 40.dp, bottom = 8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            InfoRow("Certificate", shortFingerprint(c.fingerprint), mono = true)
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
                            TextButton(
                                onClick = { confirmRemove = c.deviceId },
                                contentPadding = PaddingValues(0.dp),
                                colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error),
                            ) { Text("Remove this computer") }
                        }
                    }
                }
                Spacer(Modifier.height(4.dp))
                OutlinedButton(onClick = container::addComputer) {
                    Icon(Icons.Default.Add, contentDescription = null, Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text("Add a computer")
                }
                Text(
                    "The app connects to one computer at a time, and only it sends notifications.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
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

    val removing = profiles.computers.firstOrNull { it.deviceId == confirmRemove }
    if (removing != null) {
        val next = profiles.removed(removing.deviceId).current
        ConfirmDialog(
            title = "Remove ${removing.serverName}?",
            body = buildString {
                append("This phone forgets it. To also revoke the phone's access, remove it under Remote Control in Loom's Settings on that computer.")
                if (next != null) append(" The app switches to ${next.serverName}.")
            },
            confirm = "Remove",
            onConfirm = {
                confirmRemove = null
                container.removeComputer(removing.deviceId)
            },
            onDismiss = { confirmRemove = null },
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

/** One paired computer; tapping a computer that isn't current switches to it. */
@Composable
private fun ComputerRow(name: String, address: String, current: Boolean, onSelect: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .selectable(selected = current, enabled = !current, role = Role.RadioButton, onClick = onSelect)
            .padding(vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        RadioButton(selected = current, onClick = null)
        Spacer(Modifier.width(16.dp))
        Column(Modifier.weight(1f)) {
            Text(name, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(
                address,
                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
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
