package com.alkinum.removent.ui.theme

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

object QuietColors {
    val LightBg = Color(0xFFFAFAFA)
    val LightSurface = Color(0xFFFFFFFF)
    val LightSurfaceAlt = Color(0xFFF3F4F6)
    val LightText = Color(0xFF111827)
    val LightMuted = Color(0xFF6B7280)
    val LightBorder = Color(0xFFE5E7EB)
    val LightAccent = Color(0xFF2563EB)

    val DarkBg = Color(0xFF0B0C0E)
    val DarkSurface = Color(0xFF121418)
    val DarkSurfaceAlt = Color(0xFF181B21)
    val DarkText = Color(0xFFF3F4F6)
    val DarkMuted = Color(0xFF9CA3AF)
    val DarkBorder = Color(0x14FFFFFF)
    val DarkAccent = Color(0xFF3B82F6)

    val Green = Color(0xFF10B981)
    val Amber = Color(0xFFF59E0B)
    val Red = Color(0xFFEF4444)
}

private val LightColors = lightColorScheme(
    primary = QuietColors.LightAccent,
    onPrimary = Color.White,
    background = QuietColors.LightBg,
    onBackground = QuietColors.LightText,
    surface = QuietColors.LightSurface,
    onSurface = QuietColors.LightText,
    surfaceVariant = QuietColors.LightSurfaceAlt,
    onSurfaceVariant = QuietColors.LightMuted,
    outline = QuietColors.LightBorder,
    error = QuietColors.Red,
)

private val DarkColors = darkColorScheme(
    primary = QuietColors.DarkAccent,
    onPrimary = Color.White,
    background = QuietColors.DarkBg,
    onBackground = QuietColors.DarkText,
    surface = QuietColors.DarkSurface,
    onSurface = QuietColors.DarkText,
    surfaceVariant = QuietColors.DarkSurfaceAlt,
    onSurfaceVariant = QuietColors.DarkMuted,
    outline = QuietColors.DarkBorder,
    error = QuietColors.Red,
)

private val CjkTextStyle = TextStyle(lineBreak = LineBreak.Paragraph)

val QuietTypography = Typography(
    titleLarge = CjkTextStyle.copy(fontSize = 20.sp, fontWeight = FontWeight.SemiBold, lineHeight = 28.sp),
    titleMedium = CjkTextStyle.copy(fontSize = 16.sp, fontWeight = FontWeight.SemiBold, lineHeight = 22.sp),
    bodyLarge = CjkTextStyle.copy(fontSize = 15.sp, fontWeight = FontWeight.Normal, lineHeight = 22.sp),
    bodyMedium = CjkTextStyle.copy(fontSize = 14.sp, fontWeight = FontWeight.Normal, lineHeight = 20.sp),
    labelMedium = CjkTextStyle.copy(fontSize = 12.sp, fontWeight = FontWeight.Medium, lineHeight = 16.sp),
)

val TabularStyle = TextStyle(
    fontFamily = FontFamily.Monospace,
    fontFeatureSettings = "tnum",
    lineBreak = LineBreak.Simple,
)

enum class CapsuleTone { Neutral, Accent, Positive, Warning, Danger }

@Composable
fun StatusCapsule(
    text: String,
    tone: CapsuleTone = CapsuleTone.Neutral,
    modifier: Modifier = Modifier,
) {
    val isDark = isSystemInDarkTheme()
    val (bg, fg, border) = when (tone) {
        CapsuleTone.Neutral -> Triple(
            MaterialTheme.colorScheme.surfaceVariant,
            MaterialTheme.colorScheme.onSurfaceVariant,
            MaterialTheme.colorScheme.outline,
        )
        CapsuleTone.Accent -> Triple(
            MaterialTheme.colorScheme.primary.copy(alpha = 0.14f),
            MaterialTheme.colorScheme.primary,
            MaterialTheme.colorScheme.primary.copy(alpha = 0.28f),
        )
        CapsuleTone.Positive -> Triple(
            QuietColors.Green.copy(alpha = if (isDark) 0.18f else 0.12f),
            if (isDark) Color(0xFF34D399) else Color(0xFF047857),
            QuietColors.Green.copy(alpha = 0.30f),
        )
        CapsuleTone.Warning -> Triple(
            QuietColors.Amber.copy(alpha = if (isDark) 0.18f else 0.14f),
            if (isDark) Color(0xFFFBBF24) else Color(0xFFB45309),
            QuietColors.Amber.copy(alpha = 0.32f),
        )
        CapsuleTone.Danger -> Triple(
            QuietColors.Red.copy(alpha = if (isDark) 0.20f else 0.12f),
            if (isDark) Color(0xFFF87171) else Color(0xFFB91C1C),
            QuietColors.Red.copy(alpha = 0.32f),
        )
    }
    Text(
        text = text,
        color = fg,
        style = MaterialTheme.typography.labelMedium,
        modifier = modifier
            .background(bg, CircleShape)
            .border(BorderStroke(1.dp, border), CircleShape)
            .padding(horizontal = 10.dp, vertical = 4.dp),
    )
}

@Composable
fun SelectablePill(
    text: String,
    selected: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val bg = if (selected) MaterialTheme.colorScheme.primary.copy(alpha = 0.14f) else MaterialTheme.colorScheme.surfaceVariant
    val fg = if (selected) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant
    val border = if (selected) MaterialTheme.colorScheme.primary.copy(alpha = 0.35f) else MaterialTheme.colorScheme.outline
    Surface(
        onClick = onClick,
        shape = CircleShape,
        color = bg,
        border = BorderStroke(1.dp, border),
        modifier = modifier,
    ) {
        Text(
            text = text,
            color = fg,
            style = MaterialTheme.typography.labelMedium,
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
        )
    }
}

@Composable
fun RemoventTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    content: @Composable () -> Unit,
) {
    MaterialTheme(
        colorScheme = if (darkTheme) DarkColors else LightColors,
        typography = QuietTypography,
        content = content,
    )
}
