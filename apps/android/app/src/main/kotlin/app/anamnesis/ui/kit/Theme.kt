package app.anamnesis.ui.kit

import android.os.Build
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext

// Used only below Android 12, where the system has no palette of its own.
internal val Light = lightColorScheme(
    primary = Color(0xFF006A62), onPrimary = Color.White, primaryContainer = Color(0xFF9DF2E6), onPrimaryContainer = Color(0xFF00504A),
    secondary = Color(0xFF4A635F), onSecondary = Color.White, secondaryContainer = Color(0xFFCCE8E3), onSecondaryContainer = Color(0xFF334B48),
    tertiary = Color(0xFF47617A), onTertiary = Color.White, tertiaryContainer = Color(0xFFCEE5FF), onTertiaryContainer = Color(0xFF2F4961),
    background = Color(0xFFF4FBF8), onBackground = Color(0xFF161D1C), surface = Color(0xFFF4FBF8), onSurface = Color(0xFF161D1C),
    surfaceVariant = Color(0xFFDAE5E2), onSurfaceVariant = Color(0xFF3F4947), outline = Color(0xFF6F7977), outlineVariant = Color(0xFFBEC9C6),
    surfaceContainerLowest = Color.White, surfaceContainerLow = Color(0xFFEFF5F3), surfaceContainer = Color(0xFFE9EFED),
    surfaceContainerHigh = Color(0xFFE3EAE7), surfaceContainerHighest = Color(0xFFDDE4E1),
)
internal val Dark = darkColorScheme(
    primary = Color(0xFF81D5CA), onPrimary = Color(0xFF003732), primaryContainer = Color(0xFF00504A), onPrimaryContainer = Color(0xFF9DF2E6),
    secondary = Color(0xFFB1CCC7), onSecondary = Color(0xFF1C3531), secondaryContainer = Color(0xFF334B48), onSecondaryContainer = Color(0xFFCCE8E3),
    tertiary = Color(0xFFAFC9E7), onTertiary = Color(0xFF17324A), tertiaryContainer = Color(0xFF2F4961), onTertiaryContainer = Color(0xFFCEE5FF),
    background = Color(0xFF0E1513), onBackground = Color(0xFFDDE4E1), surface = Color(0xFF0E1513), onSurface = Color(0xFFDDE4E1),
    surfaceVariant = Color(0xFF3F4947), onSurfaceVariant = Color(0xFFBEC9C6), outline = Color(0xFF899390), outlineVariant = Color(0xFF3F4947),
    surfaceContainerLowest = Color(0xFF090F0E), surfaceContainerLow = Color(0xFF161D1C), surfaceContainer = Color(0xFF1A2120),
    surfaceContainerHigh = Color(0xFF252B2A), surfaceContainerHighest = Color(0xFF303635),
)

@Composable
fun AnamnesisTheme(content: @Composable () -> Unit) {
    val dark = isSystemInDarkTheme()
    val colors = when {
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.S -> LocalContext.current.let { if (dark) dynamicDarkColorScheme(it) else dynamicLightColorScheme(it) }
        dark -> Dark
        else -> Light
    }
    MaterialTheme(colorScheme = colors, content = content)
}
