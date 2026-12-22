package dev.loom.remote.ui.components

import androidx.compose.ui.text.font.FontFamily
import org.junit.Assert.assertEquals
import org.junit.Test

class CodeTextTest {
    @Test
    fun dropsBackticksAndSetsCodeInMonospace() {
        val text = codeText("run `loom remote pair` now")
        assertEquals("run loom remote pair now", text.text)
        val mono = text.spanStyles.single()
        assertEquals(FontFamily.Monospace, mono.item.fontFamily)
        assertEquals("loom remote pair", text.text.substring(mono.start, mono.end))
    }

    @Test
    fun plainTextIsUnchanged() {
        val text = codeText("nothing to see")
        assertEquals("nothing to see", text.text)
        assertEquals(0, text.spanStyles.size)
    }
}
