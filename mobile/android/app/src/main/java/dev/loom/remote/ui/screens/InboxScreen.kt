package dev.loom.remote.ui.screens

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.loom.remote.container
import dev.loom.remote.data.Question
import dev.loom.remote.data.SessionStatus
import dev.loom.remote.data.SessionView
import dev.loom.remote.ui.LocalStatusColors
import dev.loom.remote.ui.components.CenteredColumn
import dev.loom.remote.ui.components.EmptyState
import dev.loom.remote.ui.components.StatusPill
import dev.loom.remote.ui.components.rememberActionRunner

/** Agent questions, and sessions waiting on a prompt with no question attached. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun InboxScreen(snackbar: SnackbarHostState, onOpenSession: (String) -> Unit) {
    val repo = LocalContext.current.container.repository
    val questions by repo.questions.collectAsStateWithLifecycle()
    val sessions by repo.sessions.collectAsStateWithLifecycle()
    val workstreams by repo.workstreams.collectAsStateWithLifecycle()
    val refreshing by repo.refreshing.collectAsStateWithLifecycle()
    val actions = rememberActionRunner(snackbar)

    val asking = questions.map { it.sessionId }.toSet()
    val waiting = sessions.filter { it.status == SessionStatus.NEEDS_YOU && it.id !in asking }
    val sessionTitle = { id: String -> sessions.firstOrNull { it.id == id }?.title ?: "Session" }
    val workstreamTitle = { id: String -> workstreams.firstOrNull { it.id == id }?.title.orEmpty() }

    CenteredColumn {
        PullToRefreshBox(
            isRefreshing = refreshing,
            onRefresh = { actions.run { repo.refresh() } },
            modifier = Modifier.fillMaxSize(),
        ) {
            LazyColumn(
                Modifier.fillMaxSize(),
                contentPadding = PaddingValues(16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                if (questions.isEmpty() && waiting.isEmpty()) {
                    item {
                        EmptyState(
                            title = "Nothing needs you",
                            body = "Questions agents ask with `loom ask` or the ask_user tool land here, along with sessions waiting on you.",
                        )
                    }
                }
                items(questions, key = { it.id }) { q ->
                    QuestionCard(
                        question = q,
                        source = listOf(workstreamTitle(q.workstreamId), sessionTitle(q.sessionId)).filter { it.isNotBlank() }.joinToString(" · "),
                        busy = actions.busy,
                        onAnswer = { ids, text -> actions.run("Answered") { repo.answer(q.id, ids, text) } },
                        onDismiss = { actions.run { repo.dismiss(q.id) } },
                        onOpenSession = { onOpenSession(q.sessionId) },
                    )
                }
                items(waiting, key = { it.id }) { s ->
                    WaitingCard(s, workstreamTitle(s.workstreamId), onOpen = { onOpenSession(s.id) })
                }
            }
        }
    }
}

@Composable
private fun QuestionCard(
    question: Question,
    source: String,
    busy: Boolean,
    onAnswer: (List<String>, String?) -> Unit,
    onDismiss: () -> Unit,
    onOpenSession: () -> Unit,
) {
    var selected by rememberSaveable(question.id) { mutableStateOf(listOf<String>()) }
    var custom by rememberSaveable(question.id) { mutableStateOf("") }
    var showContext by rememberSaveable(question.id) { mutableStateOf(false) }
    val colors = LocalStatusColors.current

    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainer),
        border = androidx.compose.foundation.BorderStroke(1.dp, colors.needsYou.copy(alpha = 0.6f)),
    ) {
        Column(Modifier.padding(16.dp)) {
            if (source.isNotBlank()) {
                Text(source, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                Spacer(Modifier.height(4.dp))
            }
            Text(question.prompt, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
            if (question.context.isNotBlank()) {
                TextButton(onClick = { showContext = !showContext }, contentPadding = PaddingValues(0.dp)) {
                    Text(if (showContext) "Hide details" else "Show details")
                }
                if (showContext) {
                    Surface(shape = RoundedCornerShape(8.dp), color = MaterialTheme.colorScheme.surfaceVariant) {
                        Text(question.context, Modifier.padding(10.dp), style = MaterialTheme.typography.bodySmall)
                    }
                    Spacer(Modifier.height(8.dp))
                }
            }
            Spacer(Modifier.height(8.dp))
            question.options.forEach { opt ->
                val isSelected = opt.id in selected
                val toggle = {
                    selected = when {
                        question.multiSelect && isSelected -> selected - opt.id
                        question.multiSelect -> selected + opt.id
                        else -> listOf(opt.id)
                    }
                }
                Row(
                    Modifier
                        .fillMaxWidth()
                        .then(
                            if (question.multiSelect) {
                                Modifier.toggleable(isSelected, role = Role.Checkbox, onValueChange = { toggle() })
                            } else {
                                Modifier.selectable(isSelected, role = Role.RadioButton, onClick = toggle)
                            },
                        )
                        .padding(vertical = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (question.multiSelect) Checkbox(isSelected, onCheckedChange = null) else RadioButton(isSelected, onClick = null)
                    Column(Modifier.padding(start = 10.dp).weight(1f)) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Text(opt.label, style = MaterialTheme.typography.bodyLarge)
                            if (opt.recommended) {
                                Surface(
                                    shape = RoundedCornerShape(8.dp),
                                    color = MaterialTheme.colorScheme.primaryContainer,
                                    modifier = Modifier.padding(start = 8.dp),
                                ) {
                                    Text(
                                        "Recommended",
                                        Modifier.padding(horizontal = 6.dp, vertical = 1.dp),
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.onPrimaryContainer,
                                    )
                                }
                            }
                        }
                        if (opt.description.isNotBlank()) {
                            Text(opt.description, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                }
            }
            if (question.allowCustom) {
                Spacer(Modifier.height(6.dp))
                OutlinedTextField(
                    value = custom,
                    onValueChange = { custom = it },
                    label = { Text(if (question.options.isEmpty()) "Your answer" else "Or write your own") },
                    modifier = Modifier.fillMaxWidth(),
                    maxLines = 5,
                )
            }
            Spacer(Modifier.height(12.dp))
            Row(verticalAlignment = Alignment.CenterVertically) {
                TextButton(onClick = onOpenSession) { Text("Open session") }
                Spacer(Modifier.weight(1f))
                TextButton(onClick = onDismiss, enabled = !busy) { Text("Dismiss") }
                Button(
                    onClick = { onAnswer(selected, custom.trim().ifBlank { null }) },
                    enabled = !busy && (selected.isNotEmpty() || custom.isNotBlank()),
                ) { Text("Answer") }
            }
        }
    }
}

@Composable
private fun WaitingCard(s: SessionView, workstream: String, onOpen: () -> Unit) {
    Card(
        onClick = onOpen,
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainer),
    ) {
        Row(Modifier.padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                if (workstream.isNotBlank()) {
                    Text(workstream, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                Text(s.title, style = MaterialTheme.typography.titleMedium)
                Text(
                    "Waiting on a permission prompt or error. Open it to respond.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            StatusPill(s.status)
        }
    }
}
