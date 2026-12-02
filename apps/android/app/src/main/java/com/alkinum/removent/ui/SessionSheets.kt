package com.alkinum.removent.ui

import android.content.ClipData
import android.content.ClipboardManager
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.automirrored.rounded.VolumeOff
import androidx.compose.material.icons.automirrored.rounded.VolumeUp
import androidx.compose.material.icons.rounded.ContentPaste
import androidx.compose.material.icons.rounded.FitScreen
import androidx.compose.material.icons.rounded.Gesture
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Speed
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import com.alkinum.removent.R
import com.alkinum.removent.ui.theme.AdaptiveContentColumn
import com.alkinum.removent.ui.theme.EqualSegmentedControl
import com.alkinum.removent.ui.theme.LocalQuietTokens
import com.alkinum.removent.ui.theme.QuietDivider
import com.alkinum.removent.ui.theme.QuietGroupCard
import com.alkinum.removent.ui.theme.QuietSectionHeader

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SessionActionsSheet(
    model: ControllerViewModel,
    touchMode: TouchMode,
    statsVisible: Boolean,
    onFitToScreen: () -> Unit,
    onToggleStats: () -> Unit,
    onOpenGestures: () -> Unit,
    onOpenClipboard: () -> Unit,
    onDismiss: () -> Unit,
) {
    val tokens = LocalQuietTokens.current
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = tokens.background,
    ) {
        AdaptiveContentColumn(
            modifier = Modifier
                .navigationBarsPadding()
                .padding(horizontal = 16.dp),
        ) {
            Column(
                modifier = Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                Text(stringResource(R.string.session_actions), style = MaterialTheme.typography.titleLarge, color = tokens.textPrimary)

                QuietSectionHeader(stringResource(R.string.session_section_control))
                QuietGroupCard {
                    Column(
                        modifier = Modifier.padding(14.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        val modes = if (model.isMobileHost) {
                            listOf(
                                TouchMode.TouchScreen to stringResource(R.string.mode_touch_screen),
                                TouchMode.Direct to stringResource(R.string.mode_direct),
                                TouchMode.Trackpad to stringResource(R.string.mode_trackpad),
                            )
                        } else {
                            listOf(
                                TouchMode.Direct to stringResource(R.string.mode_direct),
                                TouchMode.Trackpad to stringResource(R.string.mode_trackpad),
                            )
                        }
                        EqualSegmentedControl(
                            options = modes,
                            selected = touchMode,
                            onSelect = { model.updateSessionTouchMode(it) },
                        )
                    }
                    QuietDivider()
                    ActionRow(
                        icon = Icons.Rounded.Gesture,
                        title = stringResource(R.string.session_touch_gestures),
                        trailingChevron = true,
                        onClick = onOpenGestures,
                    )
                }

                QuietSectionHeader(stringResource(R.string.session_section_display))
                QuietGroupCard {
                    ActionRow(
                        icon = Icons.Rounded.FitScreen,
                        title = stringResource(R.string.session_fit_to_screen),
                        onClick = { onFitToScreen(); onDismiss() },
                    )
                    QuietDivider()
                    ActionRow(
                        icon = Icons.Rounded.Speed,
                        title = stringResource(
                            if (statsVisible) R.string.session_hide_performance else R.string.session_performance,
                        ),
                        onClick = { onToggleStats(); onDismiss() },
                    )
                    if (model.canRefresh) {
                        QuietDivider()
                        ActionRow(
                            icon = Icons.Rounded.Refresh,
                            title = stringResource(R.string.session_refresh_picture),
                            onClick = { model.requestKeyframe(); onDismiss() },
                        )
                    }
                }

                if (model.remoteAudio || model.remoteClipboard) {
                    QuietGroupCard {
                        if (model.remoteAudio) {
                            ActionRow(
                                icon = if (model.muted) Icons.AutoMirrored.Rounded.VolumeUp else Icons.AutoMirrored.Rounded.VolumeOff,
                                title = stringResource(
                                    if (model.muted) R.string.session_unmute_audio else R.string.session_mute_audio,
                                ),
                                onClick = { model.toggleMute(); onDismiss() },
                            )
                        }
                        if (model.remoteAudio && model.remoteClipboard) {
                            QuietDivider()
                        }
                        if (model.remoteClipboard) {
                            ActionRow(
                                icon = Icons.Rounded.ContentPaste,
                                title = stringResource(R.string.session_clipboard),
                                trailingChevron = true,
                                onClick = onOpenClipboard,
                            )
                        }
                    }
                }
                Spacer(Modifier.height(14.dp))
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ClipboardSheet(
    model: ControllerViewModel,
    onDismiss: () -> Unit,
) {
    val tokens = LocalQuietTokens.current
    val context = LocalContext.current
    var text by remember { mutableStateOf("") }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = tokens.background,
    ) {
        AdaptiveContentColumn(
            modifier = Modifier
                .navigationBarsPadding()
                .imePadding()
                .padding(horizontal = 16.dp),
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(stringResource(R.string.session_clipboard), style = MaterialTheme.typography.titleLarge, color = tokens.textPrimary)

                QuietSectionHeader(stringResource(R.string.clipboard_send_section))
                QuietGroupCard {
                    Column(
                        modifier = Modifier.padding(14.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        OutlinedTextField(
                            value = text,
                            onValueChange = { text = it },
                            minLines = 4,
                            maxLines = 8,
                            label = { Text(stringResource(R.string.clipboard_text_label)) },
                            modifier = Modifier.fillMaxWidth(),
                        )
                        Row(horizontalArrangement = Arrangement.spacedBy(10.dp), modifier = Modifier.fillMaxWidth()) {
                            OutlinedButton(
                                onClick = {
                                    val cm = context.getSystemService(ClipboardManager::class.java)
                                    val clip = cm?.primaryClip
                                    if (clip != null && clip.itemCount > 0) {
                                        text = clip.getItemAt(0).coerceToText(context)?.toString().orEmpty()
                                    }
                                },
                                shape = RoundedCornerShape(10.dp),
                                modifier = Modifier.weight(1f),
                            ) {
                                Text(stringResource(R.string.clipboard_paste_local))
                            }
                            Button(
                                enabled = text.isNotEmpty(),
                                onClick = { if (model.sendClipboard(text)) onDismiss() },
                                shape = RoundedCornerShape(10.dp),
                                modifier = Modifier.weight(1f),
                            ) {
                                Text(stringResource(R.string.clipboard_send_text))
                            }
                        }
                    }
                }

                QuietGroupCard {
                    ActionRow(
                        icon = Icons.Rounded.ContentPaste,
                        title = stringResource(R.string.clipboard_copy_remote),
                        onClick = { if (model.copyRemoteClipboard()) onDismiss() },
                    )
                }

                model.errorText?.let { err ->
                    Text(err, style = MaterialTheme.typography.bodySmall, color = tokens.danger)
                }
                Spacer(Modifier.height(14.dp))
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TouchGesturesSheet(
    touchMode: TouchMode,
    onDismiss: () -> Unit,
) {
    val tokens = LocalQuietTokens.current
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = tokens.background,
    ) {
        AdaptiveContentColumn(
            modifier = Modifier
                .navigationBarsPadding()
                .padding(horizontal = 16.dp),
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(stringResource(R.string.session_touch_gestures), style = MaterialTheme.typography.titleLarge, color = tokens.textPrimary)
                QuietGroupCard {
                    if (touchMode == TouchMode.TouchScreen) {
                        Text(
                            text = stringResource(R.string.gesture_touch_screen_desc),
                            style = MaterialTheme.typography.bodyMedium,
                            color = tokens.textPrimary,
                            modifier = Modifier.padding(16.dp),
                        )
                    } else {
                        val rows = buildList {
                            if (touchMode == TouchMode.Trackpad) {
                                add(stringResource(R.string.gesture_move_pointer) to stringResource(R.string.gesture_move_pointer_desc))
                            }
                            add(stringResource(R.string.gesture_click) to stringResource(R.string.gesture_click_desc))
                            add(stringResource(R.string.gesture_right_click) to stringResource(R.string.gesture_right_click_desc))
                            add(stringResource(R.string.gesture_drag) to stringResource(R.string.gesture_drag_desc))
                            add(stringResource(R.string.gesture_scroll) to stringResource(R.string.gesture_scroll_desc))
                            add(stringResource(R.string.gesture_zoom) to stringResource(R.string.gesture_zoom_desc))
                            add(
                                stringResource(R.string.gesture_pan) to stringResource(
                                    if (touchMode == TouchMode.Direct) R.string.gesture_pan_direct_desc
                                    else R.string.gesture_pan_trackpad_desc,
                                ),
                            )
                        }
                        rows.forEachIndexed { idx, (label, value) ->
                            if (idx > 0) QuietDivider(insetStart = 16.dp)
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
                            ) {
                                Text(label, style = MaterialTheme.typography.bodyLarge, color = tokens.textPrimary, modifier = Modifier.weight(1f))
                                Text(value, style = MaterialTheme.typography.bodyMedium, color = tokens.textSecondary)
                            }
                        }
                    }
                }
                Spacer(Modifier.height(14.dp))
            }
        }
    }
}

@Composable
private fun ActionRow(
    icon: ImageVector,
    title: String,
    trailingChevron: Boolean = false,
    onClick: () -> Unit,
) {
    val tokens = LocalQuietTokens.current
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .defaultMinSize(minHeight = 52.dp)
            .clickable(onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 12.dp),
    ) {
        Icon(icon, contentDescription = null, tint = tokens.accent)
        Spacer(Modifier.width(14.dp))
        Text(title, style = MaterialTheme.typography.bodyLarge, color = tokens.textPrimary, modifier = Modifier.weight(1f))
        if (trailingChevron) {
            Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = tokens.textSecondary)
        }
    }
}
