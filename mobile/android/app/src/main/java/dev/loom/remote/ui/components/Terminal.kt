package dev.loom.remote.ui.components

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle as ComposeSpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.loom.remote.data.Keys
import dev.loom.remote.data.ScreenSpan
import dev.loom.remote.data.SpanStyle
import dev.loom.remote.data.TerminalScreen

private fun rgb(c: Int): Color = Color(0xFF000000.toInt() or c)

/** One row as styled text, with the cursor cell inverted when it's on this row. */
fun rowText(spans: List<ScreenSpan>, defaultFg: Int, defaultBg: Int, cursorCol: Int?): AnnotatedString =
    buildAnnotatedString {
        var col = 0
        for (span in spans) {
            val inverse = span.style and SpanStyle.INVERSE != 0
            var fg = rgb(span.fg ?: defaultFg)
            var bg = span.bg?.let(::rgb)
            if (inverse) {
                val newBg = fg
                fg = bg ?: rgb(defaultBg)
                bg = newBg
            }
            if (span.style and SpanStyle.DIM != 0) fg = fg.copy(alpha = 0.6f)
            val decorations = buildList {
                if (span.style and SpanStyle.UNDERLINE != 0) add(TextDecoration.Underline)
                if (span.style and SpanStyle.STRIKEOUT != 0) add(TextDecoration.LineThrough)
            }
            val style = ComposeSpanStyle(
                color = fg,
                background = bg ?: Color.Unspecified,
                fontWeight = if (span.style and SpanStyle.BOLD != 0) FontWeight.Bold else null,
                fontStyle = if (span.style and SpanStyle.ITALIC != 0) FontStyle.Italic else null,
                textDecoration = if (decorations.isEmpty()) null else TextDecoration.combine(decorations),
            )
            pushStyle(style)
            append(span.text)
            pop()
            col += span.text.length
        }
        if (cursorCol != null) {
            if (cursorCol >= col) append(" ".repeat(cursorCol - col + 1))
            addStyle(
                ComposeSpanStyle(color = rgb(defaultBg), background = rgb(defaultFg)),
                cursorCol,
                cursorCol + 1,
            )
        }
    }

/**
 * Draws a session's screen. With [fitWidth] the font shrinks so every column
 * fits the phone's width; otherwise it's readable size and scrolls sideways.
 */
@Composable
fun TerminalView(screen: TerminalScreen, fitWidth: Boolean, modifier: Modifier = Modifier) {
    val bg = rgb(screen.bg)
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    // Width of one monospace cell per sp of font size.
    val cellPerSp = remember(measurer, density) {
        val w = measurer.measure("MMMMMMMMMM", TextStyle(fontFamily = FontFamily.Monospace, fontSize = 100.sp)).size.width
        with(density) { (w / 10f) / 100.sp.toPx() }
    }
    BoxWithConstraints(modifier.background(bg)) {
        val availablePx = with(density) { (maxWidth - 8.dp).toPx() }
        val fontSp = if (fitWidth && screen.cols > 0) {
            val fit = availablePx / (screen.cols * cellPerSp * with(density) { 1.sp.toPx() })
            fit.coerceIn(4f, 14f)
        } else {
            12.5f
        }
        val textStyle = TextStyle(
            fontFamily = FontFamily.Monospace,
            fontSize = fontSp.sp,
            lineHeight = (fontSp * 1.18f).sp,
            color = rgb(screen.fg),
        )
        val vertical = rememberScrollState()
        LaunchedEffect(screen.version) {
            // Follow new output, as a terminal does.
            vertical.scrollTo(vertical.maxValue)
        }
        val horizontal = rememberScrollState()
        Column(
            Modifier
                .fillMaxSize()
                .verticalScroll(vertical)
                .then(if (fitWidth) Modifier else Modifier.horizontalScroll(horizontal))
                .padding(4.dp)
                .semantics { contentDescription = "Terminal screen" },
        ) {
            screen.lines.forEachIndexed { row, spans ->
                val cursorCol = screen.cursor.col.takeIf { screen.cursor.visible && screen.cursor.row == row }
                val text = remember(spans, cursorCol, screen.fg, screen.bg) {
                    rowText(spans, screen.fg, screen.bg, cursorCol)
                }
                BasicText(text, style = textStyle, softWrap = false, maxLines = 1)
            }
        }
    }
}

data class KeyButton(val label: String, val data: String, val description: String)

val SessionKeys = listOf(
    KeyButton("Esc", Keys.ESC, "Escape"),
    KeyButton("Tab", Keys.TAB, "Tab"),
    KeyButton("⇧Tab", Keys.SHIFT_TAB, "Shift Tab"),
    KeyButton("↑", Keys.UP, "Up arrow"),
    KeyButton("↓", Keys.DOWN, "Down arrow"),
    KeyButton("←", Keys.LEFT, "Left arrow"),
    KeyButton("→", Keys.RIGHT, "Right arrow"),
    KeyButton("⏎", Keys.ENTER, "Enter"),
    KeyButton("^C", Keys.CTRL_C, "Control C"),
    KeyButton("^D", Keys.CTRL_D, "Control D"),
    KeyButton("1", "1", "1"),
    KeyButton("2", "2", "2"),
    KeyButton("3", "3", "3"),
    KeyButton("y", "y", "y"),
    KeyButton("n", "n", "n"),
)

/** Keys phones don't have: Esc, arrows, Ctrl+C, and quick answers to permission prompts. */
@Composable
fun KeyBar(enabled: Boolean, onKey: (String) -> Unit, modifier: Modifier = Modifier) {
    Row(
        modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = 8.dp, vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        SessionKeys.forEach { key ->
            FilledTonalButton(
                onClick = { onKey(key.data) },
                enabled = enabled,
                modifier = Modifier
                    .heightIn(min = 40.dp)
                    .semantics { contentDescription = key.description },
                contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 12.dp),
            ) { Text(key.label) }
        }
    }
}
