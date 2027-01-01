package dev.loom.remote.ui.screens

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.loom.remote.data.LoomRepository
import dev.loom.remote.data.PhoneSizing
import dev.loom.remote.data.PrefsStore
import dev.loom.remote.data.RemoteException
import dev.loom.remote.data.ScrollbackState
import dev.loom.remote.data.TerminalBuffer
import dev.loom.remote.data.TerminalScreen
import dev.loom.remote.data.TerminalUpdate
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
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

/** Waits this long for the viewport to settle (keyboard animations) before resizing. */
private const val RESIZE_SETTLE_MS = 250L
private const val SCROLLBACK_PAGE = 200
private const val SCROLLBACK_REFRESH_DEBOUNCE_MS = 350L

/** Follows one session's live screen, sizes it for the phone, and sends what the user types. */
class SessionViewModel(
    private val repo: LoomRepository,
    private val prefs: PrefsStore,
    val sessionId: String,
) : ViewModel() {
    private val buffer = TerminalBuffer()
    private val _screen = MutableStateFlow(buffer.screen())
    val screen: StateFlow<TerminalScreen> = _screen.asStateFlow()

    private val _scrollback = MutableStateFlow(ScrollbackState())
    val scrollback: StateFlow<ScrollbackState> = _scrollback.asStateFlow()

    private val _availability = MutableStateFlow<TerminalAvailability>(TerminalAvailability.Loading)
    val availability: StateFlow<TerminalAvailability> = _availability.asStateFlow()

    private val _messages = MutableSharedFlow<String>(extraBufferCapacity = 4)
    val messages: SharedFlow<String> = _messages.asSharedFlow()

    private val _busy = MutableStateFlow(false)
    val busy: StateFlow<Boolean> = _busy.asStateFlow()

    private val sizing = PhoneSizing(prefs.fitToPhone)
    private val _fitToPhone = MutableStateFlow(sizing.enabled)
    /** The terminal is sized for this phone rather than the desktop. */
    val fitToPhone: StateFlow<Boolean> = _fitToPhone.asStateFlow()

    private var following: Job? = null
    private var resizing: Job? = null
    private var scrollbackRefresh: Job? = null
    private var scrollbackMore: Job? = null
    private var lastFetchedHistoryLines = 0
    private var scrollbackSupported = true
    private var atBottom = true

    init {
        follow()
    }

    /** (Re)subscribes to the screen, such as after the session is started. */
    fun follow() {
        following?.cancel()
        scrollbackRefresh?.cancel()
        scrollbackMore?.cancel()
        sizing.onUnsubscribed()
        buffer.reset()
        _screen.value = buffer.screen()
        _scrollback.value = ScrollbackState()
        lastFetchedHistoryLines = 0
        scrollbackSupported = true
        atBottom = true
        _availability.value = TerminalAvailability.Loading
        following = viewModelScope.launch {
            repo.terminalFrames(sessionId).collect { update ->
                when (update) {
                    // Every subscribe starts with a full frame, which resets the buffer.
                    TerminalUpdate.Subscribed -> {
                        _availability.value = TerminalAvailability.Live
                        sizing.onSubscribed()?.let(::resize)
                    }
                    is TerminalUpdate.Frame -> if (buffer.apply(update.frame)) {
                        _screen.value = buffer.screen()
                        _availability.value = TerminalAvailability.Live
                        if (sizing.onFrame(update.frame.remoteSized)) {
                            _fitToPhone.value = false
                            _messages.tryEmit("Loom on your computer took this terminal back. Tap the phone button to size it for the phone again.")
                        }
                        onHistoryUpdate(update.frame.historyLines, update.frame.full)
                    }
                    TerminalUpdate.Closed -> {
                        sizing.onUnsubscribed()
                        _availability.value = TerminalAvailability.NotRunning("The terminal ended.")
                    }
                    is TerminalUpdate.Unavailable -> {
                        sizing.onUnsubscribed()
                        _availability.value = TerminalAvailability.NotRunning(
                            if (update.reason.contains("no live terminal")) "This session isn't running." else update.reason,
                        )
                    }
                }
            }
        }
    }

    private fun onHistoryUpdate(historyLines: Int, full: Boolean) {
        if (historyLines <= 0) {
            if (_scrollback.value.lines.isNotEmpty() || _scrollback.value.total > 0) {
                scrollbackRefresh?.cancel()
                scrollbackMore?.cancel()
                _scrollback.value = ScrollbackState()
                lastFetchedHistoryLines = 0
            }
            return
        }
        if (!scrollbackSupported) return
        if (_scrollback.value.lines.isEmpty()) {
            refreshRecentScrollback(debounce = false)
        } else if (atBottom && (historyLines != lastFetchedHistoryLines || full)) {
            refreshRecentScrollback(debounce = true)
        }
    }

    private fun refreshRecentScrollback(debounce: Boolean) {
        scrollbackRefresh?.cancel()
        scrollbackRefresh = viewModelScope.launch {
            if (debounce) delay(SCROLLBACK_REFRESH_DEBOUNCE_MS)
            try {
                val slice = repo.scrollback(sessionId, offset = 0, limit = SCROLLBACK_PAGE)
                lastFetchedHistoryLines = slice.total
                _scrollback.value = _scrollback.value.replacedRecent(slice)
            } catch (e: RemoteException) {
                if (e.message?.contains("unknown method", ignoreCase = true) == true) {
                    scrollbackSupported = false
                }
            }
        }
    }

    /** Called by the view when the user leaves or returns to the live bottom. */
    fun onScrollPositionChanged(atBottom: Boolean) {
        this.atBottom = atBottom
        if (!atBottom && scrollbackSupported && _scrollback.value.lines.size <= SCROLLBACK_PAGE) {
            val history = _screen.value.historyLines
            if (history > 0 && history != lastFetchedHistoryLines) {
                refreshRecentScrollback(debounce = false)
            }
        }
    }

    /** Fetches the next older page of scrollback lines and prepends them. */
    fun loadMoreScrollback() {
        val current = _scrollback.value
        if (!scrollbackSupported || current.loading || !current.hasMore) return
        _scrollback.value = current.copy(loading = true)
        scrollbackMore?.cancel()
        scrollbackMore = viewModelScope.launch {
            try {
                val slice = repo.scrollback(sessionId, offset = current.lines.size, limit = SCROLLBACK_PAGE)
                _scrollback.value = _scrollback.value.prepended(slice)
            } catch (e: RemoteException) {
                _scrollback.value = _scrollback.value.copy(loading = false)
                if (e.message?.contains("unknown method", ignoreCase = true) == true) {
                    scrollbackSupported = false
                }
            }
        }
    }

    /** Forwards a scroll gesture (positive = up, negative = down) to mouse/alt-scroll apps. */
    fun remoteScroll(lines: Int) {
        if (lines == 0) return
        viewModelScope.launch {
            runCatching { repo.scrollTerminal(sessionId, lines) }
        }
    }

    /** The cells that fit the terminal area at a readable size; reported by the view. */
    fun viewport(cols: Int, rows: Int) {
        sizing.onViewport(cols, rows)?.let(::resize)
    }

    private fun resize(size: Pair<Int, Int>) {
        resizing?.cancel()
        resizing = viewModelScope.launch {
            delay(RESIZE_SETTLE_MS)
            try {
                repo.resizeTerminal(sessionId, size.first, size.second)
                sizing.onSent(size)
            } catch (_: RemoteException) {
                // Not running or not connected; the next subscribe asks again.
            }
        }
    }

    fun setFitToPhone(on: Boolean) {
        prefs.fitToPhone = on
        _fitToPhone.value = on
        if (on) {
            sizing.enable()?.let(::resize)
        } else {
            resizing?.cancel()
            if (sizing.disable()) {
                viewModelScope.launch { runCatching { repo.releaseTerminal(sessionId) } }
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
