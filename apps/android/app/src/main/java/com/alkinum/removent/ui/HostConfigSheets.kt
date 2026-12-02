package com.alkinum.removent.ui

import android.content.ClipData
import android.content.ClipboardManager
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Visibility
import androidx.compose.material.icons.rounded.VisibilityOff
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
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
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.alkinum.removent.R
import com.alkinum.removent.ui.theme.AdaptiveContentColumn
import com.alkinum.removent.ui.theme.EqualSegmentedControl
import com.alkinum.removent.ui.theme.LocalQuietTokens
import com.alkinum.removent.ui.theme.QuietDivider
import com.alkinum.removent.ui.theme.QuietGroupCard
import com.alkinum.removent.ui.theme.TabularStyle

@Composable
fun HostOtpSetupCard(
    setup: HostOtpSetup,
    onRegenerate: () -> Unit,
) {
    val tokens = LocalQuietTokens.current
    val context = LocalContext.current
    var showQr by remember { mutableStateOf(false) }
    var showSecret by remember { mutableStateOf(false) }

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(tokens.surface, RoundedCornerShape(10.dp))
            .border(BorderStroke(1.dp, tokens.border), RoundedCornerShape(10.dp))
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Text(stringResource(R.string.host_otp_card_title), style = MaterialTheme.typography.titleSmall, color = tokens.textPrimary)

        setup.error?.let { err ->
            Text(err, style = MaterialTheme.typography.bodySmall, color = tokens.danger)
        }

        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(stringResource(R.string.host_otp_scan_title), style = MaterialTheme.typography.bodyMedium, color = tokens.textPrimary)
                Text(stringResource(R.string.host_otp_scan_desc), style = MaterialTheme.typography.bodySmall, color = tokens.textSecondary)
            }
            OutlinedButton(
                enabled = setup.qrWidth > 0 && setup.qrModules.isNotEmpty(),
                onClick = { showQr = !showQr },
                shape = RoundedCornerShape(8.dp),
                modifier = Modifier.width(116.dp),
            ) {
                Text(stringResource(if (showQr) R.string.host_otp_hide_qr else R.string.host_otp_show_qr))
            }
        }

        if (showQr && setup.qrWidth > 0 && setup.qrModules.length >= setup.qrWidth * setup.qrWidth) {
            Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp),
            ) {
                QrMatrixCanvas(
                    width = setup.qrWidth,
                    modules = setup.qrModules,
                    modifier = Modifier.size(196.dp),
                )
            }
        }

        QuietDivider(insetStart = 0.dp)

        Text(stringResource(R.string.host_otp_manual_title), style = MaterialTheme.typography.bodyMedium, color = tokens.textPrimary)
        Text(stringResource(R.string.host_otp_manual_desc), style = MaterialTheme.typography.bodySmall, color = tokens.textSecondary)

        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier
                .fillMaxWidth()
                .background(tokens.groupBox, RoundedCornerShape(8.dp))
                .border(BorderStroke(1.dp, tokens.border), RoundedCornerShape(8.dp))
                .padding(start = 12.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
        ) {
            val shownSecret = if (setup.secret.isBlank()) {
                "—"
            } else if (showSecret) {
                setup.secret
            } else {
                "*".repeat(minOf(16, setup.secret.length))
            }
            Text(
                text = shownSecret,
                style = TabularStyle.copy(fontSize = 13.sp),
                color = tokens.textPrimary,
                modifier = Modifier.weight(1f),
            )
            IconButton(onClick = { showSecret = !showSecret }, modifier = Modifier.size(40.dp)) {
                Icon(
                    if (showSecret) Icons.Rounded.VisibilityOff else Icons.Rounded.Visibility,
                    contentDescription = stringResource(if (showSecret) R.string.action_hide else R.string.action_show),
                    tint = tokens.textSecondary,
                )
            }
            IconButton(
                enabled = setup.secret.isNotBlank(),
                onClick = {
                    context.getSystemService(ClipboardManager::class.java)
                        ?.setPrimaryClip(ClipData.newPlainText("Removent OTP", setup.secret))
                },
                modifier = Modifier.size(40.dp),
            ) {
                Icon(Icons.Rounded.ContentCopy, contentDescription = stringResource(R.string.action_copy), tint = tokens.textSecondary)
            }
            IconButton(onClick = onRegenerate, modifier = Modifier.size(40.dp)) {
                Icon(Icons.Rounded.Refresh, contentDescription = stringResource(R.string.host_otp_regenerate), tint = tokens.textSecondary)
            }
        }
    }
}

@Composable
private fun QrMatrixCanvas(
    width: Int,
    modules: String,
    modifier: Modifier = Modifier,
) {
    Canvas(modifier = modifier.background(Color.White, RoundedCornerShape(8.dp))) {
        val quietZone = 4
        val totalModules = width + quietZone * 2
        val cell = kotlin.math.floor(minOf(size.width, size.height) / totalModules.toFloat()).coerceAtLeast(1f)
        val totalPx = cell * totalModules
        val offsetX = (size.width - totalPx) / 2f
        val offsetY = (size.height - totalPx) / 2f
        drawRect(color = Color.White, size = size)
        for (y in 0 until width) {
            val rowOffset = y * width
            for (x in 0 until width) {
                if (modules[rowOffset + x] == '1') {
                    drawRect(
                        color = Color.Black,
                        topLeft = Offset(offsetX + (x + quietZone) * cell, offsetY + (y + quietZone) * cell),
                        size = Size(cell, cell),
                    )
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HostRelaySheet(
    host: HostControllerDelegate,
    onDismiss: () -> Unit,
) {
    val tokens = LocalQuietTokens.current
    val current = host.relayConfig
    var enabled by remember { mutableStateOf(current.enabled) }
    var server by remember { mutableStateOf(current.server) }
    var transport by remember { mutableStateOf(current.transport) }
    var room by remember { mutableStateOf(current.room) }
    var replaceToken by remember { mutableStateOf(!current.hasToken) }
    var token by remember { mutableStateOf("") }
    var tokenVisible by remember { mutableStateOf(false) }
    var serverName by remember { mutableStateOf(current.serverName) }
    var verifyCert by remember { mutableStateOf(!current.acceptInvalidCertificate) }
    var errorText by remember { mutableStateOf<String?>(null) }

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
            Column(
                modifier = Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(stringResource(R.string.host_relay_title), style = MaterialTheme.typography.titleLarge, color = tokens.textPrimary)

                QuietGroupCard {
                    Column(
                        modifier = Modifier.padding(14.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        SwitchRow(
                            title = stringResource(R.string.host_relay_enable),
                            checked = enabled,
                            onCheckedChange = { enabled = it },
                        )
                        if (enabled) {
                            OutlinedTextField(
                                value = server,
                                onValueChange = { server = it; errorText = null },
                                singleLine = true,
                                label = { Text(stringResource(R.string.form_relay_address)) },
                                placeholder = { Text(stringResource(R.string.form_relay_address_hint)) },
                                keyboardOptions = KeyboardOptions(
                                    capitalization = KeyboardCapitalization.None,
                                    autoCorrectEnabled = false,
                                    keyboardType = KeyboardType.Uri,
                                ),
                                modifier = Modifier.fillMaxWidth(),
                            )
                            EqualSegmentedControl(
                                options = listOf(
                                    "websocket" to stringResource(R.string.form_relay_ws),
                                    "quic" to stringResource(R.string.form_relay_quic),
                                ),
                                selected = transport,
                                onSelect = { transport = it },
                            )
                            OutlinedTextField(
                                value = room,
                                onValueChange = { room = it; errorText = null },
                                singleLine = true,
                                label = { Text(stringResource(R.string.host_relay_room)) },
                                placeholder = { Text(stringResource(R.string.host_relay_room_hint)) },
                                keyboardOptions = KeyboardOptions(
                                    capitalization = KeyboardCapitalization.None,
                                    autoCorrectEnabled = false,
                                ),
                                modifier = Modifier.fillMaxWidth(),
                            )
                            if (current.hasToken) {
                                SwitchRow(
                                    title = stringResource(R.string.host_relay_replace_token),
                                    checked = replaceToken,
                                    onCheckedChange = { replaceToken = it },
                                )
                            }
                            if (replaceToken) {
                                OutlinedTextField(
                                    value = token,
                                    onValueChange = { token = it },
                                    singleLine = true,
                                    visualTransformation = if (tokenVisible) VisualTransformation.None else PasswordVisualTransformation(),
                                    trailingIcon = {
                                        IconButton(onClick = { tokenVisible = !tokenVisible }) {
                                            Icon(if (tokenVisible) Icons.Rounded.VisibilityOff else Icons.Rounded.Visibility, contentDescription = null)
                                        }
                                    },
                                    label = { Text(stringResource(R.string.host_relay_token)) },
                                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                                    modifier = Modifier.fillMaxWidth(),
                                )
                            }
                            OutlinedTextField(
                                value = serverName,
                                onValueChange = { serverName = it },
                                singleLine = true,
                                label = { Text(stringResource(R.string.form_relay_sni)) },
                                placeholder = { Text(stringResource(R.string.form_relay_sni_hint)) },
                                keyboardOptions = KeyboardOptions(
                                    capitalization = KeyboardCapitalization.None,
                                    autoCorrectEnabled = false,
                                    keyboardType = KeyboardType.Uri,
                                ),
                                modifier = Modifier.fillMaxWidth(),
                            )
                            SwitchRow(
                                title = stringResource(R.string.form_relay_verify_cert),
                                checked = verifyCert,
                                onCheckedChange = { verifyCert = it },
                            )
                        }
                    }
                }

                errorText?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = tokens.danger) }

                Button(
                    onClick = {
                        val err = host.saveRelayConfig(
                            enabled = enabled,
                            server = server,
                            transport = transport,
                            room = room,
                            token = token,
                            replaceToken = replaceToken,
                            serverName = serverName,
                            acceptInvalidCertificate = !verifyCert,
                        )
                        if (err == null) onDismiss() else errorText = err
                    },
                    shape = RoundedCornerShape(10.dp),
                    modifier = Modifier.fillMaxWidth().defaultMinSize(minHeight = 48.dp),
                ) {
                    Text(stringResource(R.string.action_save))
                }
                Spacer(Modifier.height(12.dp))
            }
        }
    }
}
