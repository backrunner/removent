package com.alkinum.removent.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Home
import androidx.compose.material.icons.rounded.Keyboard
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.Notifications
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.ViewAgenda
import androidx.compose.material.icons.rounded.VolumeOff
import androidx.compose.material.icons.rounded.VolumeUp
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.alkinum.removent.R
import com.alkinum.removent.ui.theme.CapsuleTone
import com.alkinum.removent.ui.theme.QuietColors
import com.alkinum.removent.ui.theme.SelectablePill
import com.alkinum.removent.ui.theme.StatusCapsule
import com.alkinum.removent.ui.theme.TabularStyle

@Composable
fun SessionScreen(model: ControllerViewModel) {
    var keyboardVisible by remember { mutableStateOf(false) }
    var modifiers by remember { mutableIntStateOf(0) }
    val touchMode = model.effectiveTouchMode

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(Color.Black),
    ) {
        RemoteCanvas(
            model = model,
            touchMode = touchMode,
            modifier = Modifier.fillMaxSize(),
        )

        RemoteKeyboardBridge(
            visible = keyboardVisible,
            modifiers = modifiers,
            model = model,
        )

        if (!model.ready) {
            ConnectionOverlay(model = model)
        } else {
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .systemBarsPadding()
                    .imePadding()
                    .padding(12.dp),
                verticalArrangement = Arrangement.SpaceBetween,
            ) {
                TopSessionBar(model = model, touchMode = touchMode)
                Column(
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    if (model.isMobileHost) {
                        MobileHostControlBar(model = model)
                    }
                    BottomKeyBar(
                        keyboardVisible = keyboardVisible,
                        modifiers = modifiers,
                        onToggleKeyboard = { keyboardVisible = !keyboardVisible },
                        onToggleModifier = { bit -> modifiers = modifiers xor bit },
                        onKey = { code -> model.sendKey(code, modifiers, true); model.sendKey(code, 0, false) },
                    )
                }
            }
        }

        model.certificatePrompt?.let { prompt ->
            AlertDialog(
                onDismissRequest = { model.confirmCertificate(false) },
                title = { Text(if (prompt.relay) "Trust relay" else "Trust device") },
                text = { Text(prompt.destination) },
                confirmButton = {
                    Button(onClick = { model.confirmCertificate(true) }) {
                        Text(stringResource(R.string.action_allow))
                    }
                },
                dismissButton = {
                    TextButton(onClick = { model.confirmCertificate(false) }) {
                        Text(stringResource(R.string.action_cancel))
                    }
                },
            )
        }
    }
}

@Composable
private fun ConnectionOverlay(model: ControllerViewModel) {
    var pinInput by remember { mutableStateOf("") }
    var rememberCreds by remember { mutableStateOf(false) }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(Color.Black.copy(alpha = 0.84f))
            .padding(24.dp),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            shape = RoundedCornerShape(18.dp),
            color = QuietColors.DarkSurface,
            border = BorderStroke(1.dp, QuietColors.DarkBorder),
            modifier = Modifier.widthIn(max = 420.dp).fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier.padding(20.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Text(model.sessionTitle, style = MaterialTheme.typography.titleLarge, color = QuietColors.DarkText)
                when {
                    model.needsPin -> {
                        Text(
                            text = if (model.authenticationMode == "password") "Password required" else "Enter pairing PIN",
                            color = QuietColors.DarkMuted,
                        )
                        OutlinedTextField(
                            value = pinInput,
                            onValueChange = { pinInput = it },
                            singleLine = true,
                            visualTransformation = if (model.authenticationMode == "password") PasswordVisualTransformation() else androidx.compose.ui.text.input.VisualTransformation.None,
                            textStyle = TabularStyle.copy(color = QuietColors.DarkText, fontSize = 20.sp),
                            modifier = Modifier.fillMaxWidth(),
                        )
                        Button(
                            enabled = pinInput.isNotBlank(),
                            onClick = { model.submitPin(pinInput, rememberCreds); pinInput = "" },
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text(stringResource(R.string.action_connect))
                        }
                    }
                    model.isConnecting || model.recovering -> {
                        CircularProgressIndicator()
                        Text(model.statusText, color = QuietColors.DarkMuted)
                    }
                    else -> {
                        Text(model.statusText, color = QuietColors.DarkText)
                        model.errorText?.let { Text(it, color = QuietColors.Red) }
                        Button(onClick = { model.retrySession() }, modifier = Modifier.fillMaxWidth()) {
                            Text("Retry")
                        }
                    }
                }
                TextButton(onClick = { model.disconnect(dismiss = true) }) {
                    Text(stringResource(R.string.action_disconnect), color = QuietColors.DarkMuted)
                }
            }
        }
    }
}

@Composable
private fun TopSessionBar(model: ControllerViewModel, touchMode: TouchMode) {
    Surface(
        shape = CircleShape,
        color = Color.Black.copy(alpha = 0.72f),
        border = BorderStroke(1.dp, QuietColors.DarkBorder),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
        ) {
            IconButton(onClick = { model.disconnect(dismiss = true) }) {
                Icon(Icons.Rounded.Close, contentDescription = stringResource(R.string.action_disconnect), tint = Color.White)
            }
            Text(model.sessionTitle, color = Color.White, style = MaterialTheme.typography.bodyMedium)
            if (model.codec.isNotEmpty()) {
                StatusCapsule(model.codec, CapsuleTone.Accent)
            }
            if (model.frameWidth > 0) {
                Text(
                    "${model.frameWidth}x${model.frameHeight}",
                    style = TabularStyle.copy(color = QuietColors.DarkMuted, fontSize = 12.sp),
                )
            }
            Spacer(Modifier.weight(1f, fill = false))
            val modes = if (model.isMobileHost) TouchMode.entries else listOf(TouchMode.Direct, TouchMode.Trackpad)
            modes.forEach { m ->
                val label = when (m) {
                    TouchMode.TouchScreen -> stringResource(R.string.mode_touch_screen)
                    TouchMode.Direct -> stringResource(R.string.mode_direct)
                    TouchMode.Trackpad -> stringResource(R.string.mode_trackpad)
                }
                SelectablePill(text = label, selected = touchMode == m, onClick = { model.updateSessionTouchMode(m) })
            }
            if (model.canRefresh) {
                IconButton(onClick = { model.requestKeyframe() }) {
                    Icon(Icons.Rounded.Refresh, contentDescription = "Refresh", tint = Color.White)
                }
            }
            if (model.remoteAudio) {
                IconButton(onClick = { model.toggleMute() }) {
                    Icon(
                        if (model.muted) Icons.Rounded.VolumeOff else Icons.Rounded.VolumeUp,
                        contentDescription = "Audio",
                        tint = Color.White,
                    )
                }
            }
        }
    }
}

@Composable
private fun MobileHostControlBar(model: ControllerViewModel) {
    Surface(
        shape = CircleShape,
        color = Color.Black.copy(alpha = 0.72f),
        border = BorderStroke(1.dp, QuietColors.DarkBorder),
    ) {
        Row(
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 10.dp, vertical = 4.dp),
        ) {
            listOf(
                Triple(MobileSystemAction.Back, Icons.Rounded.ArrowBack, stringResource(R.string.mobile_action_back)),
                Triple(MobileSystemAction.Home, Icons.Rounded.Home, stringResource(R.string.mobile_action_home)),
                Triple(MobileSystemAction.Recents, Icons.Rounded.ViewAgenda, stringResource(R.string.mobile_action_recents)),
                Triple(MobileSystemAction.Notifications, Icons.Rounded.Notifications, stringResource(R.string.mobile_action_notifications)),
                Triple(MobileSystemAction.Lock, Icons.Rounded.Lock, stringResource(R.string.mobile_action_lock)),
            ).forEach { (action, icon, label) ->
                TextButton(onClick = { model.sendSystemAction(action) }) {
                    Icon(icon, contentDescription = label, tint = Color.White)
                    Spacer(Modifier.padding(2.dp))
                    Text(label, color = Color.White)
                }
            }
        }
    }
}

@Composable
private fun BottomKeyBar(
    keyboardVisible: Boolean,
    modifiers: Int,
    onToggleKeyboard: () -> Unit,
    onToggleModifier: (Int) -> Unit,
    onKey: (Int) -> Unit,
) {
    Surface(
        shape = CircleShape,
        color = Color.Black.copy(alpha = 0.72f),
        border = BorderStroke(1.dp, QuietColors.DarkBorder),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            modifier = Modifier
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 8.dp, vertical = 4.dp),
        ) {
            IconButton(onClick = onToggleKeyboard) {
                Icon(
                    Icons.Rounded.Keyboard,
                    contentDescription = "Keyboard",
                    tint = if (keyboardVisible) QuietColors.DarkAccent else Color.White,
                )
            }
            listOf("⌘" to 16, "Ctrl" to 4, "⌥" to 8, "⇧" to 2).forEach { (label, bit) ->
                SelectablePill(text = label, selected = (modifiers and bit) != 0, onClick = { onToggleModifier(bit) })
            }
            listOf("Esc" to 53, "Tab" to 48, "↵" to 36, "←" to 123, "↑" to 126, "↓" to 125, "→" to 124).forEach { (label, code) ->
                TextButton(onClick = { onKey(code) }) {
                    Text(label, color = Color.White)
                }
            }
        }
    }
}
