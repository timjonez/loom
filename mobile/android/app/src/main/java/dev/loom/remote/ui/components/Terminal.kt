package dev.loom.remote.ui.components

import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicText
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material3.Icon
import androidx.compose.material3.SmallFloatingActionButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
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
import dev.loom.remote.data.ScreenSpan
import dev.loom.remote.data.ScrollbackState
import dev.loom.remote.data.SpanStyle
import dev.loom.remote.data.TerminalScreen
import kotlin.math.abs
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.launch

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

/** Text size the phone sizes terminals for, and the zoom ceiling. */
const val READABLE_SP = 12.5f
private const val MAX_SP = 24f
private const val MIN_SP = 3f
private const val LINE_HEIGHT = 1.18f
private const val LOAD_MORE_THRESHOLD = 30

/**
 * The columns and rows that fit [widthPx] x [heightPx] at [fontPx], where one
 * monospace cell is [cellPerFontPx] times the font size wide.
 */
fun cellsThatFit(widthPx: Float, heightPx: Float, fontPx: Float, cellPerFontPx: Float): Pair<Int, Int> {
    if (widthPx <= 0f || heightPx <= 0f || fontPx <= 0f || cellPerFontPx <= 0f) return 0 to 0
    val cols = (widthPx / (fontPx * cellPerFontPx)).toInt()
    val rows = (heightPx / (fontPx * LINE_HEIGHT)).toInt()
    return cols to rows
}

/**
 * Draws a session's screen and scrollback history fit to the width, and reports
 * through [onViewport] how many cells would fit at a readable size so the
 * terminal can be sized for the phone. Scroll up to read scrollback (or to send
 * wheel events to mouse/alt-screen programs); pinch or double-tap to zoom in.
 */
@Composable
fun TerminalView(
    screen: TerminalScreen,
    scrollback: ScrollbackState,
    onViewport: (cols: Int, rows: Int) -> Unit,
    onLoadMoreScrollback: () -> Unit,
    onScrollPositionChanged: (atBottom: Boolean) -> Unit,
    onRemoteScroll: (lines: Int) -> Unit,
    scrollToBottomSignal: Long = 0L,
    modifier: Modifier = Modifier,
) {
    val bg = rgb(screen.bg)
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val scope = rememberCoroutineScope()
    // Width of one monospace cell, as a fraction of the font size.
    val cellPerFontPx = remember(measurer, density) {
        val style = TextStyle(fontFamily = FontFamily.Monospace, fontSize = 100.sp)
        val w = measurer.measure("MMMMMMMMMM", style).size.width
        with(density) { (w / 10f) / 100.sp.toPx() }
    }
    val report by rememberUpdatedState(onViewport)
    val loadMore by rememberUpdatedState(onLoadMoreScrollback)
    val reportScrollPosition by rememberUpdatedState(onScrollPositionChanged)
    val sendRemoteScroll by rememberUpdatedState(onRemoteScroll)

    BoxWithConstraints(modifier.background(bg)) {
        val padding = 4.dp
        val widthPx = with(density) { (maxWidth - padding * 2).toPx() }
        val heightPx = with(density) { (maxHeight - padding * 2).toPx() }
        val spPx = with(density) { 1.sp.toPx() }

        val (fitCols, fitRows) = cellsThatFit(widthPx, heightPx, READABLE_SP * spPx, cellPerFontPx)
        LaunchedEffect(fitCols, fitRows) { report(fitCols, fitRows) }

        val fitSp = if (screen.cols > 0) {
            (widthPx / (screen.cols * cellPerFontPx * spPx)).coerceIn(MIN_SP, MAX_SP)
        } else {
            READABLE_SP
        }
        val maxZoom = (MAX_SP / fitSp).coerceAtLeast(1f)
        // A new size starts back at fit-to-width.
        var zoom by remember(screen.cols) { mutableFloatStateOf(1f) }
        val fontSp = fitSp * zoom.coerceIn(1f, maxZoom)
        val textStyle = TextStyle(
            fontFamily = FontFamily.Monospace,
            fontSize = fontSp.sp,
            lineHeight = (fontSp * LINE_HEIGHT).sp,
            color = rgb(screen.fg),
        )

        val listState = rememberLazyListState()
        val horizontal = rememberScrollState()
        val cellPx = fontSp * spPx * cellPerFontPx
        val linePx = fontSp * LINE_HEIGHT * spPx
        val contentWidthDp = maxOf(
            maxWidth,
            with(density) { (screen.cols * cellPx).toDp() + padding * 2 },
        )

        val historyCount = scrollback.lines.size
        val totalLines = historyCount + screen.lines.size
        var followingBottom by remember { mutableStateOf(true) }
        val latestMouseScroll by rememberUpdatedState(screen.mouseScroll)
        val latestLinePx by rememberUpdatedState(linePx)

        // Notify the ViewModel when the user leaves or returns to the live bottom.
        LaunchedEffect(followingBottom) { reportScrollPosition(followingBottom) }

        // Keep the live bottom in view while following, without fighting manual scrolls.
        LaunchedEffect(screen.version, historyCount, fontSp, followingBottom) {
            if (!followingBottom || totalLines == 0) return@LaunchedEffect
            listState.scrollToItem(totalLines - 1)
        }

        // Only follow horizontal cursor motion when following and the cursor column changes.
        LaunchedEffect(screen.cursor.col, screen.cursor.visible, fontSp) {
            if (!followingBottom || !screen.cursor.visible) return@LaunchedEffect
            val x = screen.cursor.col * cellPx
            if (x < horizontal.value || x + cellPx > horizontal.value + widthPx) {
                horizontal.scrollTo((x - widthPx / 2).toInt().coerceAtLeast(0))
            }
        }

        // Jump back to bottom when the user sends input or presses a key.
        LaunchedEffect(scrollToBottomSignal) {
            if (scrollToBottomSignal > 0L && totalLines > 0) {
                followingBottom = true
                listState.scrollToItem(totalLines - 1)
            }
        }

        // Preserve exact visual position when older scrollback lines are prepended.
        LaunchedEffect(scrollback.prependedGeneration) {
            if (scrollback.prependedGeneration > 0L && scrollback.lastPrependedCount > 0) {
                listState.scrollToItem(
                    listState.firstVisibleItemIndex + scrollback.lastPrependedCount,
                    listState.firstVisibleItemScrollOffset,
                )
            }
        }

        // Re-engage auto-follow once a user fling settles at the bottom.
        LaunchedEffect(listState) {
            snapshotFlow { listState.isScrollInProgress to listState.canScrollForward }
                .distinctUntilChanged()
                .collect { (inProgress, canForward) ->
                    if (!inProgress && !canForward) {
                        followingBottom = true
                    }
                }
        }

        // Load older scrollback pages as the user approaches the top of loaded history.
        LaunchedEffect(listState, scrollback.hasMore, scrollback.loading) {
            snapshotFlow { listState.firstVisibleItemIndex }
                .distinctUntilChanged()
                .collect { firstVisible ->
                    if (!followingBottom && firstVisible < LOAD_MORE_THRESHOLD && scrollback.hasMore && !scrollback.loading) {
                        loadMore()
                    }
                }
        }

        val nestedScrollConnection = remember(listState) {
            var remoteScrollAccum = 0f
            object : NestedScrollConnection {
                override fun onPreScroll(available: Offset, source: NestedScrollSource): Offset {
                    if (source == NestedScrollSource.UserInput) {
                        if (available.y > 0f && listState.canScrollBackward) {
                            // User is dragging down to scroll up into older lines.
                            followingBottom = false
                        } else if (available.y < 0f && !listState.canScrollForward) {
                            followingBottom = true
                        }
                    }
                    return Offset.Zero
                }

                override fun onPostScroll(
                    consumed: Offset,
                    available: Offset,
                    source: NestedScrollSource,
                ): Offset {
                    if (source == NestedScrollSource.UserInput && latestMouseScroll && available.y != 0f) {
                        remoteScrollAccum += available.y
                        val step = (latestLinePx * 1.25f).coerceAtLeast(16f)
                        if (abs(remoteScrollAccum) >= step) {
                            val lines = (remoteScrollAccum / step).toInt()
                            remoteScrollAccum -= lines * step
                            sendRemoteScroll(lines)
                        }
                        return Offset(0f, available.y)
                    }
                    return Offset.Zero
                }
            }
        }

        val showJumpToBottom by remember {
            derivedStateOf { !followingBottom && listState.canScrollForward }
        }

        val zoomRange by rememberUpdatedState(1f..maxZoom)
        val doubleTapZoom = (READABLE_SP / fitSp).coerceAtLeast(1.8f).coerceAtMost(maxZoom)

        Box(
            Modifier
                .fillMaxSize()
                // Pinches are taken before the scroll containers see them.
                .pointerInput(Unit) {
                    awaitEachGesture {
                        awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                        do {
                            val event = awaitPointerEvent(PointerEventPass.Initial)
                            if (event.changes.count { it.pressed } >= 2) {
                                val change = event.calculateZoom()
                                if (change != 1f) {
                                    zoom = (zoom * change).coerceIn(zoomRange.start, zoomRange.endInclusive)
                                    event.changes.forEach { it.consume() }
                                }
                            }
                        } while (event.changes.any { it.pressed })
                    }
                }
                .pointerInput(doubleTapZoom) {
                    detectTapGestures(onDoubleTap = { zoom = if (zoom > 1.05f) 1f else doubleTapZoom })
                }
                .nestedScroll(nestedScrollConnection)
                .semantics { contentDescription = "Terminal screen. Scroll up for history, pinch or double-tap to zoom." },
        ) {
            Box(
                Modifier
                    .fillMaxSize()
                    .horizontalScroll(horizontal),
            ) {
                LazyColumn(
                    state = listState,
                    modifier = Modifier
                        .width(contentWidthDp)
                        .fillMaxHeight(),
                    contentPadding = PaddingValues(padding),
                ) {
                    items(count = totalLines) { index ->
                        val spans: List<ScreenSpan>
                        val cursorCol: Int?
                        if (index < historyCount) {
                            spans = scrollback.lines[index]
                            cursorCol = null
                        } else {
                            val row = index - historyCount
                            spans = screen.lines[row]
                            cursorCol = screen.cursor.col.takeIf { screen.cursor.visible && screen.cursor.row == row }
                        }
                        val text = remember(spans, cursorCol, screen.fg, screen.bg) {
                            rowText(spans, screen.fg, screen.bg, cursorCol)
                        }
                        BasicText(text, style = textStyle, softWrap = false, maxLines = 1)
                    }
                }
            }

            if (showJumpToBottom) {
                SmallFloatingActionButton(
                    onClick = {
                        followingBottom = true
                        if (totalLines > 0) {
                            scope.launch { listState.scrollToItem(totalLines - 1) }
                        }
                    },
                    modifier = Modifier
                        .align(Alignment.BottomEnd)
                        .padding(12.dp),
                ) {
                    Icon(Icons.Default.KeyboardArrowDown, contentDescription = "Jump to bottom")
                }
            }
        }
    }
}
