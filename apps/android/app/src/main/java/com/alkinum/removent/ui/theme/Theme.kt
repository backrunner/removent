package com.alkinum.removent.ui.theme

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.unit.sp

enum class AppThemeMode(val key: String) {
    System("system"),
    Dark("dark"),
    Light("light"),
}

@Immutable
data class QuietTokens(
    val isDark: Boolean,
    val background: Color,
    val surface: Color,
    val sidebar: Color,
    val groupBox: Color,
    val overlay: Color,
    val border: Color,
    val textPrimary: Color,
    val textSecondary: Color,
    val accent: Color,
    val primary: Color,
    val success: Color,
    val warning: Color,
    val danger: Color,
    val scrim: Color,
)

val DarkQuietTokens = QuietTokens(
    isDark = true,
    background = Color(0xFF1E1E20),
    surface = Color(0xFF2A2A2C),
    sidebar = Color(0xFF252527),
    groupBox = Color(0xFF2C2C2E),
    overlay = Color(0xF52C2C2E),
    border = Color(0x16FFFFFF),
    textPrimary = Color(0xFFF5F5F7),
    textSecondary = Color(0xFFA8ABB3),
    accent = Color(0xFF82B5FF),
    primary = Color(0xFF306ACE),
    success = Color(0xFF30D158),
    warning = Color(0xFFFF9F0A),
    danger = Color(0xFFFF453A),
    scrim = Color(0x99000000),
)

val LightQuietTokens = QuietTokens(
    isDark = false,
    background = Color(0xFFF5F6F8),
    surface = Color(0xFFF5F5F7),
    sidebar = Color(0xFFEEF0F4),
    groupBox = Color(0xFFFFFFFF),
    overlay = Color(0xF2FFFFFF),
    border = Color(0x14172033),
    textPrimary = Color(0xFF202127),
    textSecondary = Color(0xFF686B74),
    accent = Color(0xFF0865DB),
    primary = Color(0xFF0865DB),
    success = Color(0xFF1F7A38),
    warning = Color(0xFFC93400),
    danger = Color(0xFFD70015),
    scrim = Color(0x40000000),
)

val LocalQuietTokens = staticCompositionLocalOf { DarkQuietTokens }

private val DarkColorScheme = darkColorScheme(
    primary = DarkQuietTokens.primary,
    onPrimary = Color.White,
    primaryContainer = Color(0xFF1F3B6E),
    onPrimaryContainer = DarkQuietTokens.accent,
    secondary = DarkQuietTokens.accent,
    onSecondary = Color(0xFF0B1C3A),
    secondaryContainer = Color(0xFF35373C),
    onSecondaryContainer = DarkQuietTokens.textPrimary,
    tertiary = DarkQuietTokens.accent,
    onTertiary = Color(0xFF0B1C3A),
    background = DarkQuietTokens.background,
    onBackground = DarkQuietTokens.textPrimary,
    surface = DarkQuietTokens.groupBox,
    onSurface = DarkQuietTokens.textPrimary,
    surfaceVariant = DarkQuietTokens.surface,
    onSurfaceVariant = DarkQuietTokens.textSecondary,
    surfaceContainerLowest = DarkQuietTokens.background,
    surfaceContainerLow = DarkQuietTokens.sidebar,
    surfaceContainer = DarkQuietTokens.surface,
    surfaceContainerHigh = DarkQuietTokens.groupBox,
    surfaceContainerHighest = Color(0xFF363639),
    surfaceTint = Color.Transparent,
    outline = DarkQuietTokens.border,
    outlineVariant = DarkQuietTokens.border,
    error = DarkQuietTokens.danger,
    onError = Color.White,
    scrim = DarkQuietTokens.scrim,
)

private val LightColorScheme = lightColorScheme(
    primary = LightQuietTokens.primary,
    onPrimary = Color.White,
    primaryContainer = Color(0xFFD8E6FF),
    onPrimaryContainer = Color(0xFF002766),
    secondary = LightQuietTokens.accent,
    onSecondary = Color.White,
    secondaryContainer = Color(0xFFE5EAF3),
    onSecondaryContainer = LightQuietTokens.textPrimary,
    tertiary = LightQuietTokens.accent,
    onTertiary = Color.White,
    background = LightQuietTokens.background,
    onBackground = LightQuietTokens.textPrimary,
    surface = LightQuietTokens.groupBox,
    onSurface = LightQuietTokens.textPrimary,
    surfaceVariant = LightQuietTokens.surface,
    onSurfaceVariant = LightQuietTokens.textSecondary,
    surfaceContainerLowest = Color.White,
    surfaceContainerLow = LightQuietTokens.sidebar,
    surfaceContainer = LightQuietTokens.surface,
    surfaceContainerHigh = Color(0xFFE8EBF0),
    surfaceContainerHighest = Color(0xFFDFE3EA),
    surfaceTint = Color.Transparent,
    outline = LightQuietTokens.border,
    outlineVariant = LightQuietTokens.border,
    error = LightQuietTokens.danger,
    onError = Color.White,
    scrim = LightQuietTokens.scrim,
)

private val CjkTextStyle = TextStyle(lineBreak = LineBreak.Paragraph)

val QuietTypography = Typography(
    displayLarge = CjkTextStyle.copy(fontSize = 36.sp, fontWeight = FontWeight.SemiBold, lineHeight = 44.sp),
    displayMedium = CjkTextStyle.copy(fontSize = 28.sp, fontWeight = FontWeight.SemiBold, lineHeight = 36.sp),
    displaySmall = CjkTextStyle.copy(fontSize = 24.sp, fontWeight = FontWeight.SemiBold, lineHeight = 32.sp),
    headlineLarge = CjkTextStyle.copy(fontSize = 22.sp, fontWeight = FontWeight.SemiBold, lineHeight = 30.sp),
    headlineMedium = CjkTextStyle.copy(fontSize = 20.sp, fontWeight = FontWeight.SemiBold, lineHeight = 28.sp),
    headlineSmall = CjkTextStyle.copy(fontSize = 18.sp, fontWeight = FontWeight.SemiBold, lineHeight = 25.sp),
    titleLarge = CjkTextStyle.copy(fontSize = 20.sp, fontWeight = FontWeight.SemiBold, lineHeight = 28.sp),
    titleMedium = CjkTextStyle.copy(fontSize = 16.sp, fontWeight = FontWeight.SemiBold, lineHeight = 23.sp),
    titleSmall = CjkTextStyle.copy(fontSize = 14.sp, fontWeight = FontWeight.SemiBold, lineHeight = 20.sp),
    bodyLarge = CjkTextStyle.copy(fontSize = 15.sp, fontWeight = FontWeight.Normal, lineHeight = 22.sp),
    bodyMedium = CjkTextStyle.copy(fontSize = 14.sp, fontWeight = FontWeight.Normal, lineHeight = 20.sp),
    bodySmall = CjkTextStyle.copy(fontSize = 12.sp, fontWeight = FontWeight.Normal, lineHeight = 17.sp),
    labelLarge = CjkTextStyle.copy(fontSize = 14.sp, fontWeight = FontWeight.Medium, lineHeight = 20.sp),
    labelMedium = CjkTextStyle.copy(fontSize = 12.sp, fontWeight = FontWeight.Medium, lineHeight = 16.sp),
    labelSmall = CjkTextStyle.copy(fontSize = 11.sp, fontWeight = FontWeight.Medium, lineHeight = 15.sp),
)

val TabularStyle = TextStyle(
    fontFamily = FontFamily.Monospace,
    fontFeatureSettings = "tnum",
    lineBreak = LineBreak.Simple,
)

@Composable
fun resolveIsDarkTheme(mode: AppThemeMode): Boolean = when (mode) {
    AppThemeMode.Dark -> true
    AppThemeMode.Light -> false
    AppThemeMode.System -> isSystemInDarkTheme()
}

@Composable
fun RemoventTheme(
    themeMode: AppThemeMode = AppThemeMode.Dark,
    content: @Composable () -> Unit,
) {
    val isDark = resolveIsDarkTheme(themeMode)
    val tokens = if (isDark) DarkQuietTokens else LightQuietTokens
    CompositionLocalProvider(LocalQuietTokens provides tokens) {
        MaterialTheme(
            colorScheme = if (isDark) DarkColorScheme else LightColorScheme,
            typography = QuietTypography,
            content = content,
        )
    }
}
