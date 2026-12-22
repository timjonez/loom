package dev.loom.remote.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import dev.loom.remote.data.SessionStatus

/** Status colors, matching the desktop's palettes. */
@Immutable
data class StatusColors(
    val ready: Color,
    val working: Color,
    val idle: Color,
    val needsYou: Color,
    val finished: Color,
    val failed: Color,
) {
    fun of(status: SessionStatus): Color = when (status) {
        SessionStatus.READY -> ready
        SessionStatus.WORKING -> working
        SessionStatus.IDLE -> idle
        SessionStatus.NEEDS_YOU -> needsYou
        SessionStatus.FINISHED -> finished
        SessionStatus.FAILED -> failed
    }
}

private val DarkStatus = StatusColors(
    ready = Color(0xFF2DC8B4),
    working = Color(0xFF4CA3FF),
    idle = Color(0xFFF0CE4E),
    needsYou = Color(0xFFFA8230),
    finished = Color(0xFF38CC8A),
    failed = Color(0xFFF05252),
)

private val LightStatus = StatusColors(
    ready = Color(0xFF0D8476),
    working = Color(0xFF1D6AD6),
    idle = Color(0xFF9A7200),
    needsYou = Color(0xFFC4520A),
    finished = Color(0xFF168252),
    failed = Color(0xFFCE2C2C),
)

val LocalStatusColors = staticCompositionLocalOf { DarkStatus }

private val DarkScheme = darkColorScheme(
    primary = Color(0xFFF57E2E),
    onPrimary = Color(0xFF0D0E12),
    primaryContainer = Color(0xFF3A2414),
    onPrimaryContainer = Color(0xFFFFD9C2),
    secondary = Color(0xFFBAC2D2),
    background = Color(0xFF0D0E12),
    onBackground = Color(0xFFF0F3F8),
    surface = Color(0xFF13151B),
    onSurface = Color(0xFFF0F3F8),
    surfaceVariant = Color(0xFF1E222B),
    onSurfaceVariant = Color(0xFFBAC2D2),
    surfaceContainer = Color(0xFF191C24),
    surfaceContainerHigh = Color(0xFF1E222B),
    surfaceContainerHighest = Color(0xFF21252F),
    surfaceContainerLow = Color(0xFF13151B),
    outline = Color(0xFF2E3340),
    outlineVariant = Color(0xFF232731),
    error = Color(0xFFF05252),
)

private val LightScheme = lightColorScheme(
    primary = Color(0xFFD65D18),
    onPrimary = Color.White,
    primaryContainer = Color(0xFFFFE2D0),
    onPrimaryContainer = Color(0xFF4A1C00),
    secondary = Color(0xFF424A5C),
    background = Color(0xFFF4F6FA),
    onBackground = Color(0xFF171B26),
    surface = Color(0xFFFFFFFF),
    onSurface = Color(0xFF171B26),
    surfaceVariant = Color(0xFFE4E8F1),
    onSurfaceVariant = Color(0xFF424A5C),
    surfaceContainer = Color(0xFFEBEEF5),
    surfaceContainerHigh = Color(0xFFE4E8F1),
    surfaceContainerHighest = Color(0xFFDDE2EC),
    surfaceContainerLow = Color(0xFFF4F6FA),
    outline = Color(0xFFCBD2E0),
    outlineVariant = Color(0xFFDEE3ED),
    error = Color(0xFFCE2C2C),
)

@Composable
fun LoomTheme(dark: Boolean = isSystemInDarkTheme(), content: @Composable () -> Unit) {
    CompositionLocalProvider(LocalStatusColors provides if (dark) DarkStatus else LightStatus) {
        MaterialTheme(colorScheme = if (dark) DarkScheme else LightScheme, content = content)
    }
}
