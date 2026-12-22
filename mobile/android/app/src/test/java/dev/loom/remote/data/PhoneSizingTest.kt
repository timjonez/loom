package dev.loom.remote.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PhoneSizingTest {
    @Test
    fun asksOnlyOnceSubscribedAndTheViewportIsKnown() {
        val s = PhoneSizing(enabled = true)
        assertNull(s.onViewport(50, 20))
        assertEquals(50 to 20, s.onSubscribed())
    }

    @Test
    fun asksAgainOnlyWhenTheViewportChanges() {
        val s = PhoneSizing(enabled = true)
        s.onSubscribed()
        val first = s.onViewport(50, 20)!!
        s.onSent(first)
        assertNull(s.onViewport(50, 20))
        assertEquals(50 to 14, s.onViewport(50, 14))
    }

    @Test
    fun asksAgainAfterEveryResubscribe() {
        val s = PhoneSizing(enabled = true)
        s.onSubscribed()
        s.onSent(s.onViewport(50, 20)!!)
        s.onUnsubscribed()
        assertNull(s.onViewport(50, 20))
        assertEquals(50 to 20, s.onSubscribed())
    }

    @Test
    fun noticesTheDesktopTakingTheSizeBack() {
        val s = PhoneSizing(enabled = true)
        s.onSubscribed()
        s.onSent(s.onViewport(50, 20)!!)
        assertFalse("frames from before the resize don't count", s.onFrame(remoteSized = false))
        assertFalse(s.onFrame(remoteSized = true))
        assertTrue(s.onFrame(remoteSized = false))
        assertFalse(s.enabled)
        assertNull(s.onViewport(50, 18))
    }

    @Test
    fun turningItOffReleasesOnlyWhatWasAskedFor() {
        val s = PhoneSizing(enabled = true)
        assertFalse("nothing was asked for yet", s.disable())
        s.enable()
        s.onSubscribed()
        s.onSent(s.onViewport(50, 20)!!)
        assertTrue(s.disable())
        assertFalse(s.onFrame(remoteSized = false))
    }

    @Test
    fun turningItOnAsksForTheCurrentViewport() {
        val s = PhoneSizing(enabled = false)
        s.onSubscribed()
        assertNull(s.onViewport(50, 20))
        assertEquals(50 to 20, s.enable())
    }
}
