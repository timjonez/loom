package dev.loom.remote.ui.components

import org.junit.Assert.assertEquals
import org.junit.Test

class CellsThatFitTest {
    @Test
    fun countsWholeCells() {
        // 0.6 of the font size per cell: 10px font gives 6px cells and 11.8px lines.
        assertEquals(50 to 20, cellsThatFit(widthPx = 300f, heightPx = 240f, fontPx = 10f, cellPerFontPx = 0.6f))
        assertEquals(49 to 20, cellsThatFit(widthPx = 299f, heightPx = 240f, fontPx = 10f, cellPerFontPx = 0.6f))
    }

    @Test
    fun nothingFitsAnEmptyArea() {
        assertEquals(0 to 0, cellsThatFit(0f, 240f, 10f, 0.6f))
        assertEquals(0 to 0, cellsThatFit(300f, 240f, 10f, 0f))
    }
}
