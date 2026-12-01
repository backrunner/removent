package com.alkinum.removent.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import com.alkinum.removent.R
import com.alkinum.removent.ui.theme.SelectablePill

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsSheet(
    model: ControllerViewModel,
    onDismiss: () -> Unit,
) {
    var audio by remember { mutableStateOf(model.audioEnabled) }
    var clipboard by remember { mutableStateOf(model.clipboardEnabled) }
    var touchMode by remember { mutableStateOf(model.preferredTouchMode) }
    var deviceName by remember { mutableStateOf(model.deviceName) }
    var authMode by remember { mutableStateOf(model.hostAuthMode) }
    var password by remember { mutableStateOf(model.hostPassword) }
    var pairedOnly by remember { mutableStateOf(model.hostPairedOnly) }
    var admission by remember { mutableStateOf(model.hostAdmission) }

    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(stringResource(R.string.action_settings), style = MaterialTheme.typography.titleLarge)

            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                SelectablePill(
                    text = stringResource(R.string.mode_direct),
                    selected = touchMode == TouchMode.Direct,
                    onClick = { touchMode = TouchMode.Direct },
                )
                SelectablePill(
                    text = stringResource(R.string.mode_trackpad),
                    selected = touchMode == TouchMode.Trackpad,
                    onClick = { touchMode = TouchMode.Trackpad },
                )
            }

            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("Remote audio", modifier = Modifier.weight(1f))
                Switch(checked = audio, onCheckedChange = { audio = it })
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("Clipboard sync", modifier = Modifier.weight(1f))
                Switch(checked = clipboard, onCheckedChange = { clipboard = it })
            }

            OutlinedTextField(
                value = deviceName,
                onValueChange = { deviceName = it },
                singleLine = true,
                label = { Text("Device name") },
                modifier = Modifier.fillMaxWidth(),
            )

            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                SelectablePill(
                    text = stringResource(R.string.connections_pair_code),
                    selected = authMode == "pairing_code",
                    onClick = { authMode = "pairing_code" },
                )
                SelectablePill(
                    text = "Password",
                    selected = authMode == "password",
                    onClick = { authMode = "password" },
                )
            }
            if (authMode == "password") {
                OutlinedTextField(
                    value = password,
                    onValueChange = { password = it },
                    singleLine = true,
                    visualTransformation = PasswordVisualTransformation(),
                    label = { Text("Host password") },
                    modifier = Modifier.fillMaxWidth(),
                )
            }

            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("Paired controllers only", modifier = Modifier.weight(1f))
                Switch(checked = pairedOnly, onCheckedChange = { pairedOnly = it })
            }

            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                SelectablePill(
                    text = "Ask every session",
                    selected = admission == "AlwaysAsk",
                    onClick = { admission = "AlwaysAsk" },
                )
                SelectablePill(
                    text = "Trusted auto",
                    selected = admission == "TrustedAuto",
                    onClick = { admission = "TrustedAuto" },
                )
            }

            Button(
                onClick = {
                    model.updateSessionTouchMode(touchMode)
                    model.saveControllerPreferences(audio, clipboard)
                    model.saveHostPreferences(deviceName, authMode, password, pairedOnly, admission)
                    onDismiss()
                },
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(stringResource(R.string.action_save))
            }
            Spacer(Modifier.height(12.dp))
        }
    }
}
