package com.alkinum.removent.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import com.alkinum.removent.R
import com.alkinum.removent.ui.theme.SelectablePill
import com.alkinum.removent.ui.theme.TabularStyle

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ConnectionSheet(
    editing: Bookmark?,
    onDismiss: () -> Unit,
    onSave: (
        name: String,
        protocol: String,
        host: String,
        port: Int,
        username: String,
        password: String,
        quality: String,
        connect: Boolean,
    ) -> Unit,
) {
    var name by remember(editing) { mutableStateOf(editing?.name ?: "") }
    var protocol by remember(editing) { mutableStateOf(editing?.protocol ?: "removent") }
    var host by remember(editing) { mutableStateOf(editing?.host ?: "") }
    var port by remember(editing) { mutableStateOf((editing?.port ?: 48688).toString()) }
    var username by remember(editing) { mutableStateOf(editing?.username ?: "") }
    var password by remember(editing) { mutableStateOf("") }
    var quality by remember(editing) { mutableStateOf(editing?.videoQuality ?: "standard") }

    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(stringResource(R.string.connections_add), style = MaterialTheme.typography.titleLarge)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                SelectablePill(
                    text = "Removent",
                    selected = protocol == "removent",
                    onClick = {
                        protocol = "removent"
                        if (port == "5900") port = "48688"
                    },
                )
                SelectablePill(
                    text = "VNC",
                    selected = protocol == "vnc",
                    onClick = {
                        protocol = "vnc"
                        if (port == "48688") port = "5900"
                    },
                )
            }
            OutlinedTextField(
                value = name,
                onValueChange = { name = it },
                singleLine = true,
                label = { Text("Name") },
                modifier = Modifier.fillMaxWidth(),
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = host,
                    onValueChange = { host = it },
                    singleLine = true,
                    label = { Text("Host") },
                    modifier = Modifier.weight(2f),
                )
                OutlinedTextField(
                    value = port,
                    onValueChange = { port = it.filter(Char::isDigit).take(5) },
                    singleLine = true,
                    textStyle = TabularStyle,
                    label = { Text("Port") },
                    modifier = Modifier.weight(1f),
                )
            }
            if (protocol == "vnc") {
                OutlinedTextField(
                    value = username,
                    onValueChange = { username = it },
                    singleLine = true,
                    label = { Text("Username") },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            OutlinedTextField(
                value = password,
                onValueChange = { password = it },
                singleLine = true,
                visualTransformation = PasswordVisualTransformation(),
                label = { Text("Password (optional)") },
                modifier = Modifier.fillMaxWidth(),
            )
            if (protocol == "removent") {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    listOf("low" to "720p", "standard" to "1080p", "high" to "2K", "ultra" to "4K").forEach { (id, label) ->
                        SelectablePill(
                            text = label,
                            selected = quality == id,
                            onClick = { quality = id },
                        )
                    }
                }
            }
            Spacer(Modifier.height(4.dp))
            val parsedPort = port.toIntOrNull() ?: if (protocol == "vnc") 5900 else 48688
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.fillMaxWidth()) {
                OutlinedButton(
                    enabled = host.isNotBlank(),
                    onClick = { onSave(name, protocol, host, parsedPort, username, password, quality, false) },
                    modifier = Modifier.weight(1f),
                ) {
                    Text(stringResource(R.string.action_save))
                }
                Button(
                    enabled = host.isNotBlank(),
                    onClick = { onSave(name, protocol, host, parsedPort, username, password, quality, true) },
                    modifier = Modifier.weight(1f),
                ) {
                    Text(stringResource(R.string.action_connect))
                }
            }
            Spacer(Modifier.height(12.dp))
        }
    }
}
