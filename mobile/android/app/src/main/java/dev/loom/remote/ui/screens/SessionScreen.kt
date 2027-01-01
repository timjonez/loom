package dev.loom.remote.ui.screens

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.DesktopWindows
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.LockOpen
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Smartphone
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconToggleButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import android.content.ClipData
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import dev.loom.remote.container
import dev.loom.remote.ui.components.ConfirmDialog
import dev.loom.remote.ui.components.EmptyState
import dev.loom.remote.ui.components.KeyBar
import dev.loom.remote.ui.components.StatusPill
import dev.loom.remote.ui.components.TerminalView
import kotlinx.coroutines.launch

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SessionScreen(sessionId: String, onBack: () -> Unit) {
    val container = LocalContext.current.container
    val vm: SessionViewModel = viewModel(key = sessionId) {
        SessionViewModel(container.repository, container.prefs, sessionId)
    }
    val sessions by container.repository.sessions.collectAsStateWithLifecycle()
    val session = sessions.firstOrNull { it.id == sessionId }
    val screen by vm.screen.collectAsStateWithLifecycle()
    val scrollback by vm.scrollback.collectAsStateWithLifecycle()
    val availability by vm.availability.collectAsStateWithLifecycle()
    val busy by vm.busy.collectAsStateWithLifecycle()
    val fitToPhone by vm.fitToPhone.collectAsStateWithLifecycle()
    val snackbar = remember { SnackbarHostState() }
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()

    var locked by rememberSaveable { mutableStateOf(false) }
    var draft by rememberSaveable { mutableStateOf("") }
    var menu by remember { mutableStateOf(false) }
    var confirmStop by remember { mutableStateOf(false) }
    var renaming by remember { mutableStateOf(false) }
    var scrollToBottomSignal by remember { mutableLongStateOf(0L) }

    DisposableEffect(sessionId) {
        container.viewingSessionId.value = sessionId
        onDispose {
            if (container.viewingSessionId.value == sessionId) container.viewingSessionId.value = null
        }
    }
    LaunchedEffect(vm) { vm.messages.collect { snackbar.showSnackbar(it) } }

    Scaffold(
        snackbarHost = { SnackbarHost(snackbar) },
        topBar = {
            TopAppBar(
                title = {
                    Column {
                        Text(session?.title ?: "Session", maxLines = 1, overflow = TextOverflow.Ellipsis)
                        session?.let { StatusPill(it.status) }
                    }
                },
                navigationIcon = {
                    IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back") }
                },
                actions = {
                    IconToggleButton(checked = fitToPhone, onCheckedChange = vm::setFitToPhone) {
                        Icon(
                            if (fitToPhone) Icons.Default.Smartphone else Icons.Default.DesktopWindows,
                            contentDescription = if (fitToPhone) {
                                "Sized for this phone. Tap to use the computer's size."
                            } else {
                                "Computer's size. Tap to size it for this phone."
                            },
                        )
                    }
                    IconButton(onClick = { locked = !locked }) {
                        Icon(
                            if (locked) Icons.Default.Lock else Icons.Default.LockOpen,
                            contentDescription = if (locked) "Unlock typing" else "Lock typing (view only)",
                        )
                    }
                    IconButton(onClick = { menu = true }) { Icon(Icons.Default.MoreVert, contentDescription = "More") }
                    DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                        DropdownMenuItem(text = { Text("Copy screen") }, onClick = {
                            menu = false
                            val text = screen.text()
                            scope.launch { clipboard.setClipEntry(ClipEntry(ClipData.newPlainText("Terminal", text))) }
                        })
                        DropdownMenuItem(text = { Text("Rename…") }, onClick = {
                            menu = false
                            renaming = true
                        })
                        session?.let { s ->
                            DropdownMenuItem(
                                text = { Text(if (s.muted) "Unmute notifications" else "Mute notifications") },
                                onClick = {
                                    menu = false
                                    vm.setMuted(!s.muted)
                                },
                            )
                        }
                        if (session?.status?.isRunning == true) {
                            DropdownMenuItem(text = { Text("Stop session…") }, onClick = {
                                menu = false
                                confirmStop = true
                            })
                        }
                    }
                },
            )
        },
    ) { padding ->
        Column(
            Modifier
                .padding(padding)
                .fillMaxSize()
                .imePadding(),
        ) {
            when (val a = availability) {
                TerminalAvailability.Loading -> Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator()
                }
                is TerminalAvailability.NotRunning -> Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                    EmptyState(
                        title = a.reason,
                        body = "Start it to open a terminal in ${session?.worktreePath ?: session?.cwd ?: "its directory"}. Loom resumes the agent that last ran here when it knows which one.",
                        action = { Button(onClick = { vm.start() }, enabled = !busy) { Text("Start session") } },
                    )
                }
                TerminalAvailability.Live -> TerminalView(
                    screen = screen,
                    scrollback = scrollback,
                    onViewport = vm::viewport,
                    onLoadMoreScrollback = vm::loadMoreScrollback,
                    onScrollPositionChanged = vm::onScrollPositionChanged,
                    onRemoteScroll = vm::remoteScroll,
                    scrollToBottomSignal = scrollToBottomSignal,
                    modifier = Modifier.weight(1f).fillMaxWidth(),
                )
            }
            HorizontalDivider()
            val live = availability == TerminalAvailability.Live
            KeyBar(enabled = live && !locked, onKey = {
                scrollToBottomSignal += 1
                vm.key(it)
            })
            Row(
                Modifier
                    .fillMaxWidth()
                    .navigationBarsPadding()
                    .padding(start = 12.dp, end = 4.dp, bottom = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                val canSend = live && !locked && draft.isNotEmpty()
                OutlinedTextField(
                    value = draft,
                    onValueChange = { draft = it },
                    modifier = Modifier.weight(1f),
                    enabled = live && !locked,
                    placeholder = { Text(if (locked) "Typing is locked" else "Type a prompt or command") },
                    maxLines = 4,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                    keyboardActions = KeyboardActions(onSend = {
                        if (canSend) {
                            scrollToBottomSignal += 1
                            vm.send(draft)
                            draft = ""
                        }
                    }),
                )
                IconButton(
                    onClick = {
                        scrollToBottomSignal += 1
                        vm.send(draft)
                        draft = ""
                    },
                    enabled = canSend,
                ) {
                    Icon(
                        Icons.AutoMirrored.Filled.Send,
                        contentDescription = "Send with Enter",
                        tint = if (canSend) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
    }

    if (confirmStop) {
        ConfirmDialog(
            title = "Stop this session?",
            body = "Its terminal and whatever runs in it are ended. You can start it again later.",
            confirm = "Stop",
            onConfirm = {
                confirmStop = false
                vm.stop()
            },
            onDismiss = { confirmStop = false },
        )
    }

    if (renaming) {
        var title by remember { mutableStateOf(session?.title.orEmpty()) }
        AlertDialog(
            onDismissRequest = { renaming = false },
            title = { Text("Rename session") },
            text = { OutlinedTextField(title, { title = it }, singleLine = true, modifier = Modifier.fillMaxWidth()) },
            confirmButton = {
                Button(onClick = {
                    renaming = false
                    vm.rename(title.trim())
                }, enabled = title.isNotBlank()) { Text("Rename") }
            },
            dismissButton = { TextButton(onClick = { renaming = false }) { Text("Cancel") } },
        )
    }
}
