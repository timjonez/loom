package dev.loom.remote.ui.components

import android.view.HapticFeedbackConstants
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardReturn
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.KeyboardArrowLeft
import androidx.compose.material.icons.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.disabled
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.loom.remote.data.Keys
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** A key a phone keyboard lacks, shown as [label] text or an [icon]. */
data class TerminalKey(
    val data: String,
    val description: String,
    val label: String? = null,
    val icon: ImageVector? = null,
    /** A modifier printed small above [label], as on a keyboard: "ctrl", "shift". */
    val caption: String? = null,
    /** Keeps sending while held, like a hardware arrow key. */
    val repeats: Boolean = false,
    /** Drawn in the accent color, for Enter. */
    val accent: Boolean = false,
)

private val Esc = TerminalKey(Keys.ESC, "Escape", label = "Esc")
private val CtrlC = TerminalKey(Keys.CTRL_C, "Control C", label = "C", caption = "ctrl")
private val Tab = TerminalKey(Keys.TAB, "Tab", label = "Tab")
private val ShiftTab = TerminalKey(Keys.SHIFT_TAB, "Shift Tab", label = "Tab", caption = "shift")
private val Enter = TerminalKey(Keys.ENTER, "Enter", icon = Icons.AutoMirrored.Filled.KeyboardReturn, accent = true)
private val Up = TerminalKey(Keys.UP, "Up arrow", icon = Icons.Default.KeyboardArrowUp, repeats = true)
private val Down = TerminalKey(Keys.DOWN, "Down arrow", icon = Icons.Default.KeyboardArrowDown, repeats = true)
private val Left = TerminalKey(Keys.LEFT, "Left arrow", icon = Icons.Default.KeyboardArrowLeft, repeats = true)
private val Right = TerminalKey(Keys.RIGHT, "Right arrow", icon = Icons.Default.KeyboardArrowRight, repeats = true)
private fun digit(n: Int) = TerminalKey("$n", "$n", label = "$n")

/**
 * Two blocks of keys: control keys and permission-prompt answers on the
 * left, an arrow cluster with Enter on the right.
 */
val KeyRows: List<Pair<List<TerminalKey>, List<TerminalKey>>> = listOf(
    listOf(Esc, CtrlC, Tab) to listOf(ShiftTab, Up, Enter),
    listOf(digit(1), digit(2), digit(3)) to listOf(Left, Down, Right),
)

private val KeyHeight = 42.dp
private val KeyGap = 5.dp
private val BlockGap = 14.dp
private const val REPEAT_DELAY_MS = 400L
private const val REPEAT_INTERVAL_MS = 60L

/** Keys phones don't have, laid out like a keyboard's accessory row. */
@Composable
fun KeyBar(enabled: Boolean, onKey: (String) -> Unit, modifier: Modifier = Modifier) {
    Surface(modifier.fillMaxWidth(), color = MaterialTheme.colorScheme.surfaceContainerLow) {
        Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.TopCenter) {
            Column(
                Modifier
                    .widthIn(max = 560.dp)
                    .fillMaxWidth()
                    .padding(horizontal = 8.dp, vertical = 6.dp)
                    .alpha(if (enabled) 1f else 0.38f),
                verticalArrangement = Arrangement.spacedBy(KeyGap),
            ) {
                KeyRows.forEach { (left, right) ->
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(BlockGap)) {
                        KeyBlock(left, enabled, onKey)
                        KeyBlock(right, enabled, onKey)
                    }
                }
            }
        }
    }
}

@Composable
private fun RowScope.KeyBlock(keys: List<TerminalKey>, enabled: Boolean, onKey: (String) -> Unit) {
    Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(KeyGap)) {
        keys.forEach { key -> KeyCap(key, enabled, onKey, Modifier.weight(1f)) }
    }
}

@Composable
private fun KeyCap(key: TerminalKey, enabled: Boolean, onKey: (String) -> Unit, modifier: Modifier = Modifier) {
    val view = LocalView.current
    val scope = rememberCoroutineScope()
    val send by rememberUpdatedState(onKey)
    var pressed by remember { mutableStateOf(false) }
    val press = {
        view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
        send(key.data)
    }
    val colors = MaterialTheme.colorScheme

    Surface(
        modifier = modifier
            .height(KeyHeight)
            .semantics {
                role = Role.Button
                contentDescription = key.description
                if (enabled) onClick { press(); true } else disabled()
            }
            .pointerInput(enabled, key) {
                if (!enabled) return@pointerInput
                awaitEachGesture {
                    awaitFirstDown().consume()
                    pressed = true
                    press()
                    val repeat = if (key.repeats) {
                        scope.launch {
                            delay(REPEAT_DELAY_MS)
                            while (true) {
                                send(key.data)
                                delay(REPEAT_INTERVAL_MS)
                            }
                        }
                    } else {
                        null
                    }
                    waitForUpOrCancellation()
                    repeat?.cancel()
                    pressed = false
                }
            },
        shape = RoundedCornerShape(8.dp),
        color = when {
            pressed -> colors.primary.copy(alpha = 0.28f)
            key.accent -> colors.primaryContainer
            else -> colors.surfaceContainerHighest
        },
        contentColor = when {
            pressed -> colors.primary
            key.accent -> colors.onPrimaryContainer
            else -> colors.onSurface
        },
        border = BorderStroke(1.dp, if (pressed) colors.primary.copy(alpha = 0.5f) else colors.outlineVariant),
        shadowElevation = if (pressed) 0.dp else 1.dp,
    ) {
        Box(contentAlignment = Alignment.Center) {
            when {
                key.icon != null -> Icon(key.icon, contentDescription = null, modifier = Modifier.size(22.dp))
                key.label != null -> Column(horizontalAlignment = Alignment.CenterHorizontally) {
                    if (key.caption != null) {
                        Text(
                            key.caption,
                            fontSize = 9.sp,
                            lineHeight = 10.sp,
                            color = LocalContentColor.current.copy(alpha = 0.6f),
                        )
                    }
                    Text(key.label, fontWeight = FontWeight.Medium, fontSize = 15.sp, lineHeight = 17.sp)
                }
            }
        }
    }
}
