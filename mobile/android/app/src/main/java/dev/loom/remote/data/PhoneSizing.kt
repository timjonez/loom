package dev.loom.remote.data

/**
 * Decides when to ask Loom to size a session's terminal for this phone, and
 * notices when the desktop takes the size back by typing in the terminal.
 */
class PhoneSizing(enabled: Boolean) {
    var enabled: Boolean = enabled
        private set

    /** The cells that fit the phone's terminal area at a readable size. */
    var viewport: Pair<Int, Int>? = null
        private set

    private var subscribed = false
    private var sent: Pair<Int, Int>? = null

    /** Loom has reported the terminal held at a phone's size since [sent]. */
    private var held = false

    private fun wanted(): Pair<Int, Int>? =
        viewport?.takeIf { enabled && subscribed && it != sent }

    /** The size to ask for now, or null. */
    fun onViewport(cols: Int, rows: Int): Pair<Int, Int>? {
        if (cols <= 0 || rows <= 0) return null
        viewport = cols to rows
        return wanted()
    }

    /** After every (re)subscribe Loom has forgotten this phone's size. */
    fun onSubscribed(): Pair<Int, Int>? {
        subscribed = true
        sent = null
        held = false
        return wanted()
    }

    fun onUnsubscribed() {
        subscribed = false
        sent = null
        held = false
    }

    fun onSent(size: Pair<Int, Int>) {
        sent = size
    }

    /**
     * Returns true when the desktop took the size back: the terminal was held
     * at a phone's size and isn't anymore. Sizing turns off until [enable].
     */
    fun onFrame(remoteSized: Boolean): Boolean {
        if (!enabled || sent == null) return false
        if (remoteSized) {
            held = true
            return false
        }
        if (!held) return false
        enabled = false
        sent = null
        held = false
        return true
    }

    /** Turns sizing on; returns the size to ask for now, or null. */
    fun enable(): Pair<Int, Int>? {
        enabled = true
        sent = null
        held = false
        return wanted()
    }

    /** Turns sizing off; returns true when Loom should be told to release it. */
    fun disable(): Boolean {
        val hadSize = enabled && sent != null
        enabled = false
        sent = null
        held = false
        return hadSize
    }
}
