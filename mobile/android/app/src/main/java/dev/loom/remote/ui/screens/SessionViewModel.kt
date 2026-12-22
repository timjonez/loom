package dev.loom.remote.ui.screens

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.loom.remote.data.LoomRepository
import dev.loom.remote.data.RemoteException
import dev.loom.remote.data.TerminalBuffer
import dev.loom.remote.data.TerminalScreen
import dev.loom.remote.data.TerminalUpdate
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

sealed interface TerminalAvailability {
    data object Loading : TerminalAvailability
    data object Live : TerminalAvailability
    data class NotRunning(val reason: String) : TerminalAvailability
}

/** Follows one session's live screen and sends what the user types. */
class SessionViewModel(
    private val repo: LoomRepository,
    val sessionId: String,
) : ViewModel() {
    private val buffer = TerminalBuffer()
    private val _screen = MutableStateFlow(buffer.screen())
    val screen: StateFlow<TerminalScreen> = _screen.asStateFlow()

    private val _availability = MutableStateFlow<TerminalAvailability>(TerminalAvailability.Loading)
    val availability: StateFlow<TerminalAvailability> = _availability.asStateFlow()

    private val _messages = MutableSharedFlow<String>(extraBufferCapacity = 4)
    val messages: SharedFlow<String> = _messages.asSharedFlow()

    private val _busy = MutableStateFlow(false)
    val busy: StateFlow<Boolean> = _busy.asStateFlow()

    private var following: Job? = null

    init {
        follow()
    }

    /** (Re)subscribes to the screen, such as after the session is started. */
    fun follow() {
        following?.cancel()
        buffer.reset()
        _screen.value = buffer.screen()
        _availability.value = TerminalAvailability.Loading
        following = viewModelScope.launch {
            repo.terminalFrames(sessionId).collect { update ->
                when (update) {
                    // Every subscribe starts with a full frame, which resets the buffer.
                    TerminalUpdate.Subscribed -> _availability.value = TerminalAvailability.Live
                    is TerminalUpdate.Frame -> if (buffer.apply(update.frame)) {
                        _screen.value = buffer.screen()
                        _availability.value = TerminalAvailability.Live
                    }
                    TerminalUpdate.Closed -> _availability.value = TerminalAvailability.NotRunning("The terminal ended.")
                    is TerminalUpdate.Unavailable -> _availability.value = TerminalAvailability.NotRunning(
                        if (update.reason.contains("no live terminal")) "This session isn't running." else update.reason,
                    )
                }
            }
        }
    }

    private fun act(block: suspend () -> Unit) {
        viewModelScope.launch {
            _busy.value = true
            try {
                block()
            } catch (e: RemoteException) {
                _messages.tryEmit(e.message ?: "Something went wrong")
            } finally {
                _busy.value = false
            }
        }
    }

    /** Types [text] and presses Enter. */
    fun send(text: String) = act { repo.send(sessionId, text, enter = true) }

    fun key(data: String) {
        viewModelScope.launch {
            try {
                repo.input(sessionId, data)
            } catch (e: RemoteException) {
                _messages.tryEmit(e.message ?: "Couldn't send the key")
            }
        }
    }

    fun start() = act {
        repo.launchSession(sessionId)
        follow()
    }

    fun stop() = act { repo.stopSession(sessionId) }

    fun rename(title: String) = act { repo.renameSession(sessionId, title) }

    fun setMuted(muted: Boolean) = act { repo.setSessionMuted(sessionId, muted) }
}
