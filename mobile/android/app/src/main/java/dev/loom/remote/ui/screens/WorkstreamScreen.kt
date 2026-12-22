package dev.loom.remote.ui.screens

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.NotificationsOff
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.loom.remote.container
import dev.loom.remote.data.RemoteException
import dev.loom.remote.data.SessionView
import dev.loom.remote.data.WorkstreamView
import dev.loom.remote.ui.components.CenteredColumn
import dev.loom.remote.ui.components.ConfirmDialog
import dev.loom.remote.ui.components.EmptyState
import dev.loom.remote.ui.components.StatusPill
import dev.loom.remote.ui.components.rememberActionRunner

/** What a new session runs; an empty command opens the login shell. */
private val CommandPresets = listOf(
    "Shell" to emptyList(),
    "claude" to listOf("claude"),
    "opencode" to listOf("opencode"),
    "agy" to listOf("agy"),
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun WorkstreamScreen(
    workstreamId: String,
    snackbar: SnackbarHostState,
    onBack: () -> Unit,
    onOpenSession: (String) -> Unit,
) {
    val repo = LocalContext.current.container.repository
    val workstreams by repo.workstreams.collectAsStateWithLifecycle()
    val allSessions by repo.sessions.collectAsStateWithLifecycle()
    var fetched by rememberSaveable { mutableStateOf<String?>(null) }
    var fallback by androidx.compose.runtime.remember { mutableStateOf<WorkstreamView?>(null) }
    val workstream = workstreams.firstOrNull { it.id == workstreamId } ?: fallback
    val sessions = allSessions.filter { it.workstreamId == workstreamId }.sortedBy { it.createdAt }
    val actions = rememberActionRunner(snackbar)
    var menu by rememberSaveable { mutableStateOf(false) }
    var confirmArchive by rememberSaveable { mutableStateOf(false) }
    var creating by rememberSaveable { mutableStateOf(false) }

    LaunchedEffect(workstreamId) {
        if (workstreams.none { it.id == workstreamId } && fetched != workstreamId) {
            try {
                fallback = repo.workstream(workstreamId).workstream
            } catch (e: RemoteException) {
                snackbar.showSnackbar(e.message ?: "Couldn't load the workstream")
            }
            fetched = workstreamId
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(workstream?.title ?: "Workstream", maxLines = 1, overflow = TextOverflow.Ellipsis) },
                navigationIcon = {
                    IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back") }
                },
                actions = {
                    if (workstream != null) {
                        IconButton(onClick = { menu = true }) { Icon(Icons.Default.MoreVert, contentDescription = "More") }
                        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                            DropdownMenuItem(
                                text = { Text(if (workstream.muted) "Unmute notifications" else "Mute notifications") },
                                onClick = {
                                    menu = false
                                    actions.run { repo.setWorkstreamMuted(workstream.id, !workstream.muted) }
                                },
                            )
                            DropdownMenuItem(
                                text = { Text("Archive…") },
                                onClick = {
                                    menu = false
                                    confirmArchive = true
                                },
                            )
                        }
                    }
                },
            )
        },
        floatingActionButton = {
            ExtendedFloatingActionButton(
                onClick = { creating = true },
                icon = { Icon(Icons.Default.Add, contentDescription = null) },
                text = { Text("New session") },
            )
        },
    ) { padding ->
        CenteredColumn(Modifier.padding(padding)) {
            LazyColumn(
                Modifier.fillMaxSize(),
                contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 96.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (workstream != null) {
                    item { WorkstreamHeader(workstream) }
                }
                if (sessions.isEmpty()) {
                    item {
                        EmptyState(
                            title = "No sessions yet",
                            body = "Start one to run a shell or an agent in ${workstream?.defaultCwd ?: "this workstream"}.",
                        )
                    }
                }
                items(sessions, key = { it.id }) { s -> SessionRow(s, onClick = { onOpenSession(s.id) }) }
            }
        }
    }

    if (confirmArchive && workstream != null) {
        ConfirmDialog(
            title = "Archive ${workstream.title}?",
            body = "Its sessions stop and clean worktrees are removed. Worktrees with uncommitted or unpushed work are kept.",
            confirm = "Archive",
            onConfirm = {
                confirmArchive = false
                actions.run(success = "Archived") {
                    repo.archiveWorkstream(workstream.id)
                    onBack()
                }
            },
            onDismiss = { confirmArchive = false },
        )
    }

    if (creating) {
        NewSessionDialog(
            busy = actions.busy,
            onCreate = { title, command, worktree ->
                actions.run {
                    val s = repo.createSession(workstreamId, title, command, worktree)
                    creating = false
                    onOpenSession(s.id)
                }
            },
            onDismiss = { creating = false },
        )
    }
}

@Composable
private fun WorkstreamHeader(w: WorkstreamView) {
    Column(Modifier.fillMaxWidth().padding(vertical = 4.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                w.defaultCwd,
                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.weight(1f),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (w.muted) {
                Icon(Icons.Default.NotificationsOff, contentDescription = "Muted", tint = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        if (w.details.isNotBlank()) {
            Spacer(Modifier.height(6.dp))
            Text(w.details, style = MaterialTheme.typography.bodyMedium)
        }
        Spacer(Modifier.height(8.dp))
    }
}

@Composable
private fun SessionRow(s: SessionView, onClick: () -> Unit) {
    Card(
        onClick = onClick,
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainer),
    ) {
        Row(Modifier.padding(14.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(s.title, style = MaterialTheme.typography.titleSmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(
                    s.worktreePath ?: s.cwd,
                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (s.muted) {
                Icon(
                    Icons.Default.NotificationsOff,
                    contentDescription = "Muted",
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(end = 6.dp),
                )
            }
            StatusPill(s.status)
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun NewSessionDialog(
    busy: Boolean,
    onCreate: (String?, List<String>, Boolean) -> Unit,
    onDismiss: () -> Unit,
) {
    var title by rememberSaveable { mutableStateOf("") }
    var preset by rememberSaveable { mutableStateOf(0) }
    var worktree by rememberSaveable { mutableStateOf(false) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("New session") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedTextField(
                    title,
                    { title = it },
                    label = { Text("Title (optional)") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                Text("Run", style = MaterialTheme.typography.labelLarge)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    CommandPresets.forEachIndexed { i, (label, _) ->
                        FilterChip(selected = preset == i, onClick = { preset = i }, label = { Text(label) })
                    }
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Checkbox(checked = worktree, onCheckedChange = { worktree = it })
                    Text("In its own git worktree")
                }
            }
        },
        confirmButton = {
            Button(
                onClick = { onCreate(title.trim().ifBlank { null }, CommandPresets[preset].second, worktree) },
                enabled = !busy,
            ) { Text("Start") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}
