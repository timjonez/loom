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
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.NotificationsOff
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.loom.remote.container
import dev.loom.remote.data.ConnectionState
import dev.loom.remote.data.Question
import dev.loom.remote.data.SessionStatus
import dev.loom.remote.data.SessionView
import dev.loom.remote.data.WorkstreamView
import dev.loom.remote.ui.LocalStatusColors
import dev.loom.remote.ui.components.CenteredColumn
import dev.loom.remote.ui.components.CountChip
import dev.loom.remote.ui.components.EmptyState
import dev.loom.remote.ui.components.rememberActionRunner

/** Cards for active workstreams, the ones that need you first. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun BoardScreen(snackbar: SnackbarHostState, onOpenWorkstream: (String) -> Unit) {
    val container = LocalContext.current.container
    val repo = container.repository
    val state by repo.state.collectAsStateWithLifecycle()
    val workstreams by repo.workstreams.collectAsStateWithLifecycle()
    val sessions by repo.sessions.collectAsStateWithLifecycle()
    val questions by repo.questions.collectAsStateWithLifecycle()
    val refreshing by repo.refreshing.collectAsStateWithLifecycle()
    val loaded by repo.loaded.collectAsStateWithLifecycle()
    val actions = rememberActionRunner(snackbar)
    var creating by rememberSaveable { mutableStateOf(false) }

    val byWorkstream = sessions.groupBy { it.workstreamId }
    val questionsByWorkstream = questions.groupBy { it.workstreamId }
    val sorted = workstreams.sortedWith(
        compareByDescending<WorkstreamView> { w ->
            (questionsByWorkstream[w.id]?.size ?: 0) +
                (byWorkstream[w.id]?.count { it.status == SessionStatus.NEEDS_YOU } ?: 0)
        }.thenByDescending { it.updatedAt },
    )

    CenteredColumn {
        PullToRefreshBox(
            isRefreshing = refreshing && loaded,
            onRefresh = { actions.run { repo.refresh() } },
            modifier = Modifier.fillMaxSize(),
        ) {
            when {
                !loaded && state is ConnectionState.Failed -> LazyColumn(Modifier.fillMaxSize()) {
                    item {
                        EmptyState(
                            title = "Can't connect to Loom",
                            body = (state as ConnectionState.Failed).reason,
                            action = { Button(onClick = { container.addComputer() }) { Text("Pair again") } },
                        )
                    }
                }
                !loaded -> Column(Modifier.fillMaxSize(), verticalArrangement = Arrangement.Center, horizontalAlignment = Alignment.CenterHorizontally) {
                    CircularProgressIndicator()
                }
                sorted.isEmpty() -> LazyColumn(Modifier.fillMaxSize()) {
                    item {
                        EmptyState(
                            title = "No active workstreams",
                            body = "Start one here or in Loom on your computer. Its sessions show up here as they run.",
                            action = { Button(onClick = { creating = true }) { Text("New workstream") } },
                        )
                    }
                }
                else -> LazyColumn(
                    Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 96.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    items(sorted, key = { it.id }) { w ->
                        WorkstreamCard(
                            workstream = w,
                            sessions = byWorkstream[w.id].orEmpty(),
                            questions = questionsByWorkstream[w.id].orEmpty(),
                            onClick = { onOpenWorkstream(w.id) },
                        )
                    }
                }
            }
            FloatingActionButton(
                onClick = { creating = true },
                modifier = Modifier.align(Alignment.BottomEnd).padding(16.dp),
            ) { Icon(Icons.Default.Add, contentDescription = "New workstream") }
        }
    }

    if (creating) {
        val defaultCwd = workstreams.maxByOrNull { it.updatedAt }?.defaultCwd.orEmpty()
        NewWorkstreamDialog(
            defaultCwd = defaultCwd,
            busy = actions.busy,
            onCreate = { title, cwd ->
                actions.run {
                    val w = repo.createWorkstream(title, cwd)
                    creating = false
                    onOpenWorkstream(w.id)
                }
            },
            onDismiss = { creating = false },
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun WorkstreamCard(
    workstream: WorkstreamView,
    sessions: List<SessionView>,
    questions: List<Question>,
    onClick: () -> Unit,
) {
    val needsYou = questions.size + sessions.count { it.status == SessionStatus.NEEDS_YOU }
    val colors = LocalStatusColors.current
    Card(
        onClick = onClick,
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainer),
        border = if (needsYou > 0) androidx.compose.foundation.BorderStroke(1.dp, colors.needsYou) else null,
    ) {
        Column(Modifier.padding(14.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    workstream.title,
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (workstream.muted) {
                    Icon(
                        Icons.Default.NotificationsOff,
                        contentDescription = "Muted",
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(start = 6.dp),
                    )
                }
            }
            if (workstream.details.isNotBlank()) {
                Text(
                    workstream.details,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Spacer(Modifier.height(8.dp))
            if (needsYou > 0) {
                Text(
                    if (needsYou == 1) "1 thing needs you" else "$needsYou things need you",
                    style = MaterialTheme.typography.labelLarge,
                    color = colors.needsYou,
                    fontWeight = FontWeight.SemiBold,
                )
                Spacer(Modifier.height(6.dp))
            }
            if (sessions.isEmpty()) {
                Text("No sessions", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            } else {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    for (status in SessionStatus.entries) {
                        CountChip(sessions.count { it.status == status }, status)
                    }
                }
            }
        }
    }
}

@Composable
private fun NewWorkstreamDialog(
    defaultCwd: String,
    busy: Boolean,
    onCreate: (String, String) -> Unit,
    onDismiss: () -> Unit,
) {
    var title by rememberSaveable { mutableStateOf("") }
    var cwd by rememberSaveable { mutableStateOf(defaultCwd) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("New workstream") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedTextField(title, { title = it }, label = { Text("Title") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                OutlinedTextField(
                    cwd,
                    { cwd = it },
                    label = { Text("Directory on the computer") },
                    placeholder = { Text("/home/you/project") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        },
        confirmButton = {
            Button(onClick = { onCreate(title.trim(), cwd.trim()) }, enabled = !busy && title.isNotBlank() && cwd.isNotBlank()) {
                Text("Create")
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}
