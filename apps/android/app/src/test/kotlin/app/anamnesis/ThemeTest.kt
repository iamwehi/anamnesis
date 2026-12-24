package app.anamnesis

import androidx.compose.material3.ColorScheme
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import app.anamnesis.ui.kit.Dark
import app.anamnesis.ui.kit.Light
import org.junit.Assert.assertTrue
import org.junit.Test

/** The app's own colours. Text needs 4.5 to 1, lines and icons 3 to 1 (WCAG AA). */
class ThemeTest {
    private fun contrast(a: Color, b: Color) = (maxOf(a.luminance(), b.luminance()) + 0.05f) / (minOf(a.luminance(), b.luminance()) + 0.05f)

    private fun check(name: String, c: ColorScheme) {
        val fills = listOf(c.surface, c.surfaceContainerLow, c.surfaceContainer, c.surfaceContainerHigh, c.surfaceContainerHighest)
        val text = listOf(
            c.onPrimary to c.primary, c.onPrimaryContainer to c.primaryContainer, c.onSecondary to c.secondary, c.onSecondaryContainer to c.secondaryContainer,
            c.onTertiary to c.tertiary, c.onTertiaryContainer to c.tertiaryContainer, c.onError to c.error, c.onErrorContainer to c.errorContainer,
        ) + fills.flatMap { listOf(c.onSurface to it, c.onSurfaceVariant to it, c.primary to it) }
        for ((front, back) in text) assertTrue("$name: $front on $back is ${contrast(front, back)}", contrast(front, back) >= 4.5f)
        // The chart: its line, and the marks for medicine changes.
        for (line in listOf(c.primary, c.tertiary, c.outline)) assertTrue("$name: line $line", contrast(line, c.surfaceContainer) >= 3f)
    }

    @Test fun `light colours can be read`() = check("light", Light)
    @Test fun `dark colours can be read`() = check("dark", Dark)
}
