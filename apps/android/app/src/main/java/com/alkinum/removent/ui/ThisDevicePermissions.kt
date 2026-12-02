package com.alkinum.removent.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ScreenShare
import androidx.compose.material.icons.rounded.Keyboard
import androidx.compose.material.icons.rounded.Terminal
import androidx.compose.material.icons.rounded.TouchApp
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.alkinum.removent.R
import com.alkinum.removent.host.RemoventImeService
import com.alkinum.removent.ui.theme.AdaptiveContentColumn
import com.alkinum.removent.ui.theme.CapsuleTone
import com.alkinum.removent.ui.theme.LocalQuietTokens
import com.alkinum.removent.ui.theme.QuietDivider
import com.alkinum.removent.ui.theme.QuietGroupCard
import com.alkinum.removent.ui.theme.QuietIconWell
import com.alkinum.removent.ui.theme.QuietSectionHeader
import com.alkinum.removent.ui.theme.StatusCapsule

@Composable
internal fun ThisDevicePermissionsSection(
    hostCtrl: HostControllerDelegate,
    captureActive: Boolean,
    onOpenAccessibilitySettings: () -> Unit,
    onOpenImeSettings: () -> Unit,
    onRequestShizuku: () -> Unit,
) {
    val context = LocalContext.current
    AdaptiveContentColumn {
        QuietSectionHeader(stringResource(R.string.host_perms_title))
        Spacer(Modifier.height(6.dp))
        QuietGroupCard {
            PermissionItemRow(
                icon = Icons.AutoMirrored.Rounded.ScreenShare,
                iconActive = captureActive,
                title = stringResource(R.string.host_perm_capture),
                subtitle = stringResource(R.string.host_perm_capture_desc),
                statusText = stringResource(
                    if (captureActive) R.string.host_perm_granted else R.string.host_perm_capture_prompt,
                ),
                statusTone = if (captureActive) CapsuleTone.Positive else CapsuleTone.Neutral,
            )
            QuietDivider(insetStart = 62.dp)
            PermissionItemRow(
                icon = Icons.Rounded.TouchApp,
                iconActive = hostCtrl.accessibilityGranted,
                title = stringResource(R.string.host_perm_accessibility),
                subtitle = stringResource(R.string.host_perm_accessibility_desc),
                statusText = if (hostCtrl.accessibilityGranted) stringResource(R.string.host_perm_granted) else null,
                statusTone = CapsuleTone.Positive,
                actionLabel = if (!hostCtrl.accessibilityGranted) stringResource(R.string.host_perm_needed) else null,
                onAction = onOpenAccessibilitySettings,
            )
            QuietDivider(insetStart = 62.dp)
            PermissionItemRow(
                icon = Icons.Rounded.Keyboard,
                iconActive = hostCtrl.imeSelected,
                title = stringResource(R.string.host_perm_ime),
                subtitle = stringResource(R.string.host_perm_ime_desc),
                statusText = when {
                    hostCtrl.imeSelected -> stringResource(R.string.host_perm_ime_active)
                    hostCtrl.imeEnabled -> stringResource(R.string.host_perm_granted)
                    else -> null
                },
                statusTone = if (hostCtrl.imeSelected) CapsuleTone.Positive else CapsuleTone.Neutral,
                actionLabel = when {
                    !hostCtrl.imeEnabled -> stringResource(R.string.host_perm_needed)
                    !hostCtrl.imeSelected -> stringResource(R.string.host_perm_ime_switch)
                    else -> null
                },
                onAction = {
                    if (!hostCtrl.imeEnabled) onOpenImeSettings()
                    else RemoventImeService.showInputMethodPicker(context)
                },
            )
            if (hostCtrl.shizukuInstalled) {
                QuietDivider(insetStart = 62.dp)
                PermissionItemRow(
                    icon = Icons.Rounded.Terminal,
                    iconActive = hostCtrl.shizukuAuthorized,
                    title = stringResource(R.string.host_perm_shizuku),
                    subtitle = stringResource(R.string.host_perm_shizuku_desc),
                    statusText = if (hostCtrl.shizukuAuthorized) stringResource(R.string.host_perm_granted) else null,
                    statusTone = CapsuleTone.Positive,
                    actionLabel = if (!hostCtrl.shizukuAuthorized) stringResource(R.string.host_perm_authorize) else null,
                    onAction = onRequestShizuku,
                )
            }
        }
    }
}

@Composable
private fun PermissionItemRow(
    icon: ImageVector,
    iconActive: Boolean,
    title: String,
    subtitle: String,
    statusText: String? = null,
    statusTone: CapsuleTone = CapsuleTone.Neutral,
    actionLabel: String? = null,
    onAction: (() -> Unit)? = null,
) {
    val tokens = LocalQuietTokens.current
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        modifier = Modifier
            .fillMaxWidth()
            .defaultMinSize(minHeight = 58.dp)
            .padding(horizontal = 14.dp, vertical = 10.dp),
    ) {
        QuietIconWell(
            icon = icon,
            tint = if (iconActive) tokens.success else tokens.textSecondary,
            containerColor = if (iconActive) tokens.success.copy(alpha = if (tokens.isDark) 0.14f else 0.10f) else tokens.surface,
        )
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                text = title,
                style = MaterialTheme.typography.bodyLarge,
                color = tokens.textPrimary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = subtitle,
                style = MaterialTheme.typography.bodySmall,
                color = tokens.textSecondary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (actionLabel != null && onAction != null) {
            FilledTonalButton(
                onClick = onAction,
                shape = RoundedCornerShape(10.dp),
                contentPadding = PaddingValues(horizontal = 14.dp, vertical = 0.dp),
                colors = ButtonDefaults.filledTonalButtonColors(
                    containerColor = tokens.primary.copy(alpha = if (tokens.isDark) 0.22f else 0.12f),
                    contentColor = tokens.accent,
                ),
                modifier = Modifier.height(34.dp),
            ) {
                Text(actionLabel, style = MaterialTheme.typography.labelLarge)
            }
        } else if (statusText != null) {
            StatusCapsule(statusText, statusTone)
        }
    }
}
