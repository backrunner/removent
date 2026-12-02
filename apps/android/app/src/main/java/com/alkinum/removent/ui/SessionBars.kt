package com.alkinum.removent.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.VolumeDown
import androidx.compose.material.icons.automirrored.rounded.VolumeUp
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.Home
import androidx.compose.material.icons.rounded.Keyboard
import androidx.compose.material.icons.rounded.KeyboardHide
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.Notifications
import androidx.compose.material.icons.rounded.ScreenRotation
import androidx.compose.material.icons.rounded.Tune
import androidx.compose.material.icons.rounded.ViewAgenda
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.VerticalDivider
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.alkinum.removent.R
import com.alkinum.removent.ui.theme.CapsuleTone
import com.alkinum.removent.ui.theme.DarkQuietTokens
import com.alkinum.removent.ui.theme.SessionGlassSurface
import com.alkinum.removent.ui.theme.StatusCapsule
import com.alkinum.removent.ui.theme.TabularStyle

@Composable
internal fun SessionTopHeader(
    title: String,
    status: String,
    onDisconnect: () -> Unit,
    onOpenActions: () -> Unit,
) {
    SessionGlassSurface(modifier = Modifier.widthIn(max = 780.dp)) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.padding(horizontal = 6.dp, vertical = 4.dp),
        ) {
            IconButton(onClick = onDisconnect, modifier = Modifier.size(44.dp)) {
                Icon(Icons.Rounded.Close, contentDescription = stringResource(R.string.action_disconnect), tint = Color.White)
            }
            Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                modifier = Modifier.weight(1f).padding(horizontal = 8.dp),
            ) {
                Text(title, style = MaterialTheme.typography.titleSmall, color = Color.White, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(status, style = MaterialTheme.typography.labelSmall, color = DarkQuietTokens.textSecondary, maxLines = 1)
            }
            IconButton(onClick = onOpenActions, modifier = Modifier.size(44.dp)) {
                Icon(Icons.Rounded.MoreHoriz, contentDescription = stringResource(R.string.session_actions), tint = Color.White)
            }
        }
    }
}

@Composable
internal fun SessionStatusCard(
    model: ControllerViewModel,
    statsVisible: Boolean,
    modifier: Modifier = Modifier,
) {
    SessionGlassSurface(shape = RoundedCornerShape(16.dp), modifier = modifier) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            if (statsVisible) {
                Text(
                    text = "${model.frameWidth} × ${model.frameHeight}",
                    style = TabularStyle.copy(fontSize = 12.sp),
                    color = Color.White,
                )
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        text = stringResource(R.string.session_fps_unit, model.fps),
                        style = TabularStyle.copy(fontSize = 12.sp),
                        color = Color.White,
                    )
                    if (model.codec.isNotEmpty()) {
                        StatusCapsule(model.codec, CapsuleTone.Accent)
                    }
                }
                Text(
                    text = stringResource(R.string.session_frames_unit, model.receivedFrames),
                    style = TabularStyle.copy(fontSize = 12.sp),
                    color = DarkQuietTokens.textSecondary,
                )
            }
            model.errorText?.let { err ->
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Icon(Icons.Rounded.ErrorOutline, contentDescription = null, tint = DarkQuietTokens.danger, modifier = Modifier.size(16.dp))
                    Text(err, style = MaterialTheme.typography.bodySmall, color = Color.White, modifier = Modifier.widthIn(max = 260.dp))
                    IconButton(onClick = { model.errorText = null }, modifier = Modifier.size(28.dp)) {
                        Icon(Icons.Rounded.Close, contentDescription = stringResource(R.string.action_dismiss), tint = Color.White, modifier = Modifier.size(16.dp))
                    }
                }
            }
        }
    }
}

@Composable
internal fun MobileHostControlBar(model: ControllerViewModel, onAction: () -> Unit) {
    val actions: List<Triple<MobileSystemAction, ImageVector, Int>> = listOf(
        Triple(MobileSystemAction.Back, Icons.AutoMirrored.Rounded.ArrowBack, R.string.mobile_action_back),
        Triple(MobileSystemAction.Home, Icons.Rounded.Home, R.string.mobile_action_home),
        Triple(MobileSystemAction.Recents, Icons.Rounded.ViewAgenda, R.string.mobile_action_recents),
        Triple(MobileSystemAction.Notifications, Icons.Rounded.Notifications, R.string.mobile_action_notifications),
        Triple(MobileSystemAction.QuickSettings, Icons.Rounded.Tune, R.string.mobile_action_quick_settings),
        Triple(MobileSystemAction.Lock, Icons.Rounded.Lock, R.string.mobile_action_lock),
        Triple(MobileSystemAction.VolumeDown, Icons.AutoMirrored.Rounded.VolumeDown, R.string.mobile_action_vol_down),
        Triple(MobileSystemAction.VolumeUp, Icons.AutoMirrored.Rounded.VolumeUp, R.string.mobile_action_vol_up),
        Triple(MobileSystemAction.RotateScreen, Icons.Rounded.ScreenRotation, R.string.mobile_action_rotate),
    )
    SessionGlassSurface(modifier = Modifier.widthIn(max = 780.dp)) {
        Row(
            horizontalArrangement = Arrangement.spacedBy(2.dp),
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 8.dp, vertical = 4.dp),
        ) {
            actions.forEach { (action, icon, labelRes) ->
                TextButton(
                    onClick = { model.sendSystemAction(action); onAction() },
                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 6.dp),
                    modifier = Modifier.defaultMinSize(minWidth = 44.dp, minHeight = 40.dp),
                ) {
                    Icon(icon, contentDescription = null, tint = Color.White, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(4.dp))
                    Text(stringResource(labelRes), style = MaterialTheme.typography.labelMedium, color = Color.White)
                }
            }
        }
    }
}

@Composable
internal fun FunctionKeyStrip(onKey: (Int) -> Unit) {
    val fnKeys = listOf(
        "F1" to 122, "F2" to 120, "F3" to 99, "F4" to 118,
        "F5" to 96, "F6" to 97, "F7" to 98, "F8" to 100,
        "F9" to 101, "F10" to 109, "F11" to 103, "F12" to 111,
    )
    SessionGlassSurface(modifier = Modifier.widthIn(max = 780.dp)) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(2.dp),
            modifier = Modifier
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 8.dp, vertical = 4.dp),
        ) {
            fnKeys.forEach { (label, code) ->
                TextButton(
                    onClick = { onKey(code) },
                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp),
                    modifier = Modifier.defaultMinSize(minWidth = 44.dp, minHeight = 40.dp),
                ) {
                    Text(label, style = MaterialTheme.typography.labelMedium, color = Color.White)
                }
            }
        }
    }
}

@Composable
internal fun BottomKeyBar(
    keyboardVisible: Boolean,
    fnKeysVisible: Boolean,
    modifiers: Int,
    showActionsInBar: Boolean,
    onToggleKeyboard: () -> Unit,
    onToggleFnKeys: () -> Unit,
    onToggleModifier: (Int) -> Unit,
    onKey: (Int) -> Unit,
    onOpenActions: () -> Unit,
) {
    SessionGlassSurface(modifier = Modifier.widthIn(max = 780.dp)) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            modifier = Modifier.padding(horizontal = 6.dp, vertical = 4.dp),
        ) {
            IconButton(onClick = onToggleKeyboard, modifier = Modifier.size(44.dp)) {
                Icon(
                    if (keyboardVisible) Icons.Rounded.KeyboardHide else Icons.Rounded.Keyboard,
                    contentDescription = stringResource(R.string.session_keyboard),
                    tint = if (keyboardVisible) DarkQuietTokens.accent else Color.White,
                )
            }
            VerticalDivider(modifier = Modifier.height(22.dp), color = Color(0x33FFFFFF))
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(2.dp),
                modifier = Modifier
                    .weight(1f, fill = false)
                    .horizontalScroll(rememberScrollState()),
            ) {
                listOf("⌘" to 16, "Ctrl" to 4, "⌥" to 8, "⇧" to 2).forEach { (label, bit) ->
                    ModifierKeyButton(
                        label = label,
                        selected = (modifiers and bit) != 0,
                        onClick = { onToggleModifier(bit) },
                    )
                }
                ModifierKeyButton(
                    label = stringResource(R.string.session_fn_keys),
                    selected = fnKeysVisible,
                    onClick = onToggleFnKeys,
                )
                listOf(
                    "Esc" to 53, "Tab" to 48, "↵" to 36,
                    "←" to 123, "↑" to 126, "↓" to 125, "→" to 124,
                    "Del" to 117, "Home" to 115, "End" to 119, "PgUp" to 116, "PgDn" to 121,
                ).forEach { (label, code) ->
                    TextButton(
                        onClick = { onKey(code) },
                        contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp),
                        modifier = Modifier.defaultMinSize(minWidth = 44.dp, minHeight = 44.dp),
                    ) {
                        Text(label, style = MaterialTheme.typography.labelLarge, color = Color.White)
                    }
                }
            }
            if (showActionsInBar) {
                IconButton(onClick = onOpenActions, modifier = Modifier.size(44.dp)) {
                    Icon(Icons.Rounded.MoreHoriz, contentDescription = stringResource(R.string.session_actions), tint = Color.White)
                }
            }
        }
    }
}

@Composable
private fun ModifierKeyButton(
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
) {
    Box(
        contentAlignment = Alignment.Center,
        modifier = Modifier
            .defaultMinSize(minWidth = 44.dp, minHeight = 44.dp)
            .clip(RoundedCornerShape(12.dp))
            .background(if (selected) DarkQuietTokens.accent.copy(alpha = 0.24f) else Color.Transparent)
            .clickable(onClick = onClick)
            .padding(horizontal = 10.dp),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelLarge.copy(
                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
            ),
            color = if (selected) DarkQuietTokens.accent else Color.White,
        )
        if (selected) {
            Box(
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .padding(bottom = 4.dp)
                    .size(4.dp)
                    .background(DarkQuietTokens.accent, CircleShape),
            )
        }
    }
}
