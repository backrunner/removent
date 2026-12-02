package com.alkinum.removent.ui.theme

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

enum class CapsuleTone { Neutral, Accent, Positive, Warning, Danger }

@Composable
fun AdaptiveContentColumn(
    modifier: Modifier = Modifier,
    maxWidth: Dp = 720.dp,
    content: @Composable ColumnScope.() -> Unit,
) {
    Box(
        modifier = modifier.fillMaxWidth(),
        contentAlignment = Alignment.TopCenter,
    ) {
        Column(
            modifier = Modifier
                .widthIn(max = maxWidth)
                .fillMaxWidth(),
            content = content,
        )
    }
}

@Composable
fun QuietSectionHeader(
    title: String,
    modifier: Modifier = Modifier,
    count: Int? = null,
    trailing: (@Composable () -> Unit)? = null,
) {
    val tokens = LocalQuietTokens.current
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 4.dp, vertical = 2.dp),
    ) {
        Text(
            text = title,
            style = MaterialTheme.typography.labelLarge,
            color = tokens.textSecondary,
        )
        if (count != null) {
            Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier
                    .defaultMinSize(minWidth = 22.dp, minHeight = 22.dp)
                    .background(tokens.surface, RoundedCornerShape(6.dp))
                    .border(BorderStroke(1.dp, tokens.border), RoundedCornerShape(6.dp))
                    .padding(horizontal = 6.dp),
            ) {
                Text(
                    text = count.toString(),
                    style = TabularStyle.copy(fontSize = 11.sp, fontWeight = FontWeight.Medium),
                    color = tokens.textSecondary,
                )
            }
        }
        Box(modifier = Modifier.weight(1f))
        trailing?.invoke()
    }
}

@Composable
fun QuietGroupCard(
    modifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit,
) {
    val tokens = LocalQuietTokens.current
    Surface(
        shape = RoundedCornerShape(16.dp),
        color = tokens.groupBox,
        border = BorderStroke(1.dp, tokens.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.fillMaxWidth(),
            content = content,
        )
    }
}

@Composable
fun QuietDivider(insetStart: Dp = 16.dp) {
    val tokens = LocalQuietTokens.current
    HorizontalDivider(
        thickness = 1.dp,
        color = tokens.border,
        modifier = Modifier.padding(start = insetStart),
    )
}

@Composable
fun QuietIconWell(
    icon: ImageVector,
    modifier: Modifier = Modifier,
    tint: Color = LocalQuietTokens.current.textSecondary,
    containerColor: Color = LocalQuietTokens.current.surface,
) {
    val tokens = LocalQuietTokens.current
    Box(
        contentAlignment = Alignment.Center,
        modifier = modifier
            .size(36.dp)
            .background(containerColor, RoundedCornerShape(10.dp))
            .border(BorderStroke(1.dp, tokens.border), RoundedCornerShape(10.dp)),
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(18.dp),
        )
    }
}

@Composable
fun QuietNavRow(
    icon: ImageVector,
    title: String,
    modifier: Modifier = Modifier,
    value: String? = null,
    subtitle: String? = null,
    iconTint: Color = LocalQuietTokens.current.textSecondary,
    iconContainer: Color = LocalQuietTokens.current.surface,
    valueMonospace: Boolean = false,
    trailing: (@Composable () -> Unit)? = null,
    onClick: (() -> Unit)? = null,
) {
    val tokens = LocalQuietTokens.current
    val rowMod = if (onClick != null) modifier.clickable(onClick = onClick) else modifier
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        modifier = rowMod
            .fillMaxWidth()
            .defaultMinSize(minHeight = 56.dp)
            .padding(horizontal = 14.dp, vertical = 10.dp),
    ) {
        QuietIconWell(icon = icon, tint = iconTint, containerColor = iconContainer)
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Text(
                text = title,
                style = MaterialTheme.typography.bodyLarge,
                color = tokens.textPrimary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (subtitle != null) {
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = tokens.textSecondary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        if (value != null) {
            Text(
                text = value,
                style = if (valueMonospace) TabularStyle.copy(fontSize = 13.sp) else MaterialTheme.typography.bodyMedium,
                color = tokens.textSecondary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.widthIn(max = 160.dp),
            )
        }
        if (trailing != null) {
            trailing()
        } else if (onClick != null) {
            Icon(
                imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                contentDescription = null,
                tint = tokens.textSecondary,
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

@Composable
fun QuietSwitchRow(
    title: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    subtitle: String? = null,
    iconTint: Color = LocalQuietTokens.current.textSecondary,
) {
    val tokens = LocalQuietTokens.current
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        modifier = modifier
            .fillMaxWidth()
            .defaultMinSize(minHeight = 56.dp)
            .clickable { onCheckedChange(!checked) }
            .padding(horizontal = 14.dp, vertical = 8.dp),
    ) {
        if (icon != null) {
            QuietIconWell(icon = icon, tint = iconTint)
        }
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Text(
                text = title,
                style = MaterialTheme.typography.bodyLarge,
                color = tokens.textPrimary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (subtitle != null) {
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = tokens.textSecondary,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        Switch(
            checked = checked,
            onCheckedChange = onCheckedChange,
            colors = SwitchDefaults.colors(
                checkedThumbColor = Color.White,
                checkedTrackColor = tokens.primary,
                checkedBorderColor = Color.Transparent,
                uncheckedThumbColor = tokens.textSecondary,
                uncheckedTrackColor = tokens.surface,
                uncheckedBorderColor = tokens.border,
            ),
        )
    }
}

@Composable
fun QuietFilterChip(
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val tokens = LocalQuietTokens.current
    val bg = if (selected) tokens.primary.copy(alpha = if (tokens.isDark) 0.22f else 0.12f) else tokens.surface
    val border = if (selected) tokens.accent.copy(alpha = 0.45f) else tokens.border
    val fg = if (selected) tokens.accent else tokens.textSecondary
    Box(
        contentAlignment = Alignment.Center,
        modifier = modifier
            .defaultMinSize(minHeight = 38.dp)
            .clip(RoundedCornerShape(10.dp))
            .background(bg, RoundedCornerShape(10.dp))
            .border(BorderStroke(1.dp, border), RoundedCornerShape(10.dp))
            .clickable(onClick = onClick)
            .padding(horizontal = 10.dp, vertical = 6.dp),
    ) {
        Text(
            text = label,
            color = fg,
            maxLines = 1,
            softWrap = false,
            overflow = TextOverflow.Ellipsis,
            style = MaterialTheme.typography.labelLarge.copy(
                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
            ),
        )
    }
}

@Composable
fun StatusCapsule(
    text: String,
    tone: CapsuleTone = CapsuleTone.Neutral,
    modifier: Modifier = Modifier,
) {
    val tokens = LocalQuietTokens.current
    val (bg, fg, border) = when (tone) {
        CapsuleTone.Neutral -> Triple(
            tokens.surface,
            tokens.textSecondary,
            tokens.border,
        )
        CapsuleTone.Accent -> Triple(
            tokens.primary.copy(alpha = if (tokens.isDark) 0.22f else 0.10f),
            tokens.accent,
            tokens.accent.copy(alpha = 0.28f),
        )
        CapsuleTone.Positive -> Triple(
            tokens.success.copy(alpha = if (tokens.isDark) 0.18f else 0.12f),
            tokens.success,
            tokens.success.copy(alpha = 0.30f),
        )
        CapsuleTone.Warning -> Triple(
            tokens.warning.copy(alpha = if (tokens.isDark) 0.18f else 0.12f),
            tokens.warning,
            tokens.warning.copy(alpha = 0.32f),
        )
        CapsuleTone.Danger -> Triple(
            tokens.danger.copy(alpha = if (tokens.isDark) 0.20f else 0.12f),
            tokens.danger,
            tokens.danger.copy(alpha = 0.32f),
        )
    }
    Text(
        text = text,
        color = fg,
        maxLines = 1,
        softWrap = false,
        overflow = TextOverflow.Ellipsis,
        style = MaterialTheme.typography.labelMedium,
        modifier = modifier
            .background(bg, CircleShape)
            .border(BorderStroke(1.dp, border), CircleShape)
            .padding(horizontal = 9.dp, vertical = 3.dp),
    )
}

@Composable
fun <T> EqualSegmentedControl(
    options: List<Pair<T, String>>,
    selected: T,
    onSelect: (T) -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
) {
    val tokens = LocalQuietTokens.current
    Row(
        modifier = modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .background(tokens.surface, RoundedCornerShape(10.dp))
            .border(BorderStroke(1.dp, tokens.border), RoundedCornerShape(10.dp))
            .padding(3.dp),
        horizontalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        options.forEach { (value, label) ->
            val active = value == selected
            val bg = if (active) tokens.groupBox else Color.Transparent
            val border = if (active) tokens.border else Color.Transparent
            val fg = when {
                !enabled -> tokens.textSecondary.copy(alpha = 0.55f)
                active -> tokens.textPrimary
                else -> tokens.textSecondary
            }
            Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier
                    .weight(1f)
                    .defaultMinSize(minHeight = 36.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .background(bg, RoundedCornerShape(8.dp))
                    .border(BorderStroke(1.dp, border), RoundedCornerShape(8.dp))
                    .clickable(enabled = enabled) { onSelect(value) }
                    .padding(horizontal = 6.dp, vertical = 6.dp),
            ) {
                Text(
                    text = label,
                    color = fg,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    style = MaterialTheme.typography.labelMedium.copy(
                        fontWeight = if (active) FontWeight.SemiBold else FontWeight.Medium,
                    ),
                )
            }
        }
    }
}

@Composable
fun SessionGlassSurface(
    modifier: Modifier = Modifier,
    shape: Shape = RoundedCornerShape(24.dp),
    content: @Composable () -> Unit,
) {
    Surface(
        shape = shape,
        color = Color(0xC2141416),
        contentColor = Color(0xFFF5F5F7),
        border = BorderStroke(1.dp, Color(0x28FFFFFF)),
        modifier = modifier,
        content = content,
    )
}
