package dev.loom.remote.ui.components

import androidx.compose.foundation.Canvas
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import kotlin.math.sqrt

/** Loom's woven mark, drawn like the desktop's (assets/logo/loom-mark.svg). */
@Composable
fun LoomMark(modifier: Modifier = Modifier) {
    val warp = MaterialTheme.colorScheme.onBackground
    val weft = MaterialTheme.colorScheme.primary
    Canvas(modifier.semantics { contentDescription = "Loom" }) {
        drawMark(warp, weft)
    }
}

private fun DrawScope.drawMark(warp: Color, weft: Color) {
    val c = center
    val s = size.minDimension / 22f
    val k = 1f / sqrt(2f)
    val xDir = Offset(k, k)
    val yDir = Offset(-k, k)
    fun pt(lx: Float, ly: Float) = c + xDir * (lx * s) + yDir * (ly * s)

    val off = 2.65f
    val half = 8.15f
    val gap = 2.25f
    val w = 2.85f * s

    fun bar(a: Offset, b: Offset, color: Color, capA: Boolean, capB: Boolean) {
        drawLine(color, a, b, strokeWidth = w, cap = StrokeCap.Butt)
        if (capA) drawCircle(color, w / 2f, a)
        if (capB) drawCircle(color, w / 2f, b)
    }

    // Warp strands (/) over and under the wefts, as in the desktop mark.
    bar(pt(-off, -half), pt(-off, off - gap), warp, true, false)
    bar(pt(-off, off + gap), pt(-off, half), warp, false, true)
    bar(pt(off, -half), pt(off, -off - gap), warp, true, false)
    bar(pt(off, -off + gap), pt(off, half), warp, false, true)
    // Weft strands (\).
    bar(pt(-half, -off), pt(-off - gap, -off), weft, true, false)
    bar(pt(-off + gap, -off), pt(half, -off), weft, false, true)
    bar(pt(-half, off), pt(off - gap, off), weft, true, false)
    bar(pt(off + gap, off), pt(half, off), weft, false, true)
}
