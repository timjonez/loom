package dev.loom.remote.ui.components

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.Check
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.loom.remote.data.Profiles
import dev.loom.remote.data.address

/** The current computer's name; tap it to switch to another paired computer or add one. */
@Composable
fun ComputerSwitcher(profiles: Profiles, onSwitch: (deviceId: String) -> Unit, onAdd: () -> Unit) {
    var open by remember { mutableStateOf(false) }
    val current = profiles.current
    Box {
        Row(
            Modifier
                .clip(RoundedCornerShape(8.dp))
                .clickable(onClickLabel = "Switch computer", role = Role.DropdownList) { open = true }
                .padding(start = 4.dp, end = 2.dp, top = 4.dp, bottom = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                current?.serverName ?: "Loom",
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f, fill = false),
            )
            Icon(Icons.Default.ArrowDropDown, contentDescription = null)
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            profiles.computers.forEach { c ->
                val isCurrent = c.deviceId == current?.deviceId
                DropdownMenuItem(
                    text = {
                        Column {
                            Text(c.serverName, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            Text(
                                c.address,
                                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    },
                    leadingIcon = {
                        if (isCurrent) Icon(Icons.Default.Check, contentDescription = "Current") else Spacer(Modifier.size(24.dp))
                    },
                    onClick = {
                        open = false
                        if (!isCurrent) onSwitch(c.deviceId)
                    },
                )
            }
            HorizontalDivider()
            DropdownMenuItem(
                text = { Text("Add a computer") },
                leadingIcon = { Icon(Icons.Default.Add, contentDescription = null) },
                onClick = {
                    open = false
                    onAdd()
                },
            )
        }
    }
}
