package com.alkinum.removent.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.DeleteOutline
import androidx.compose.material.icons.rounded.Devices
import androidx.compose.material.icons.rounded.Visibility
import androidx.compose.material.icons.rounded.VisibilityOff
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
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
import com.alkinum.removent.ui.theme.QuietIconWell
import com.alkinum.removent.ui.theme.QuietSectionHeader
import com.alkinum.removent.ui.theme.QuietSwitchRow
import com.alkinum.removent.ui.theme.TabularStyle

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun HostSecuritySheet(
    hostCtrl: HostControllerDelegate,
    onDismiss: () -> Unit,
) {
    val tokens = LocalQuietTokens.current
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var hostPassInput by remember(hostCtrl.password) { mutableStateOf(hostCtrl.password) }
    var passVisible by remember { mutableStateOf(false) }
    var passwordError by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(hostCtrl.authMode, hostCtrl.deviceName) {
        if (hostCtrl.authMode == "otp") {
            hostCtrl.loadOtpSetup(regenerate = false)
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = tokens.background,
        contentColor = tokens.textPrimary,
        dragHandle = null,
    ) {
        AdaptiveContentColumn(
            modifier = Modifier
                .navigationBarsPadding()
                .imePadding()
                .padding(horizontal = 16.dp, vertical = 12.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp),
            ) {
                Text(
                    text = stringResource(R.string.host_security_title),
                    style = MaterialTheme.typography.titleMedium,
                    color = tokens.textPrimary,
                    modifier = Modifier.weight(1f),
                )
                IconButton(onClick = onDismiss) {
                    Icon(Icons.Rounded.Close, contentDescription = stringResource(R.string.action_close))
                }
            }

            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(16.dp),
            ) {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    QuietSectionHeader(stringResource(R.string.host_auth_mode_label))
                    QuietGroupCard {
                        Column(
                            modifier = Modifier.padding(14.dp),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            EqualSegmentedControl(
                                options = listOf(
                                    "pairing_code" to stringResource(R.string.host_auth_pairing),
                                    "password" to stringResource(R.string.host_auth_password),
                                    "otp" to stringResource(R.string.host_auth_otp),
                                ),
                                selected = hostCtrl.authMode,
                                onSelect = { mode ->
                                    passwordError = null
                                    hostCtrl.saveSecurityPreferences(
                                        mode,
                                        hostCtrl.pairingPolicy,
                                        hostCtrl.password,
                                        hostCtrl.pairedOnly,
                                        hostCtrl.admission,
                                    )
                                },
                            )
                            when (hostCtrl.authMode) {
                                "pairing_code" -> {
                                    Text(
                                        text = stringResource(R.string.host_pairing_policy_label),
                                        style = MaterialTheme.typography.labelLarge,
                                        color = tokens.textSecondary,
                                    )
                                    EqualSegmentedControl(
                                        options = listOf(
                                            "remember_device" to stringResource(R.string.host_pairing_remember),
                                            "every_connection" to stringResource(R.string.host_pairing_every),
                                        ),
                                        selected = hostCtrl.pairingPolicy,
                                        onSelect = { policy ->
                                            hostCtrl.saveSecurityPreferences(
                                                hostCtrl.authMode,
                                                policy,
                                                hostCtrl.password,
                                                hostCtrl.pairedOnly,
                                                hostCtrl.admission,
                                            )
                                        },
                                    )
                                }
                                "password" -> {
                                    OutlinedTextField(
                                        value = hostPassInput,
                                        onValueChange = { hostPassInput = it; passwordError = null },
                                        singleLine = true,
                                        visualTransformation = if (passVisible) VisualTransformation.None else PasswordVisualTransformation(),
                                        trailingIcon = {
                                            IconButton(onClick = { passVisible = !passVisible }) {
                                                Icon(
                                                    if (passVisible) Icons.Rounded.VisibilityOff else Icons.Rounded.Visibility,
                                                    contentDescription = null,
                                                )
                                            }
                                        },
                                        label = { Text(stringResource(R.string.host_password_label)) },
                                        placeholder = { Text(stringResource(R.string.host_password_hint)) },
                                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                                        modifier = Modifier.fillMaxWidth(),
                                    )
                                    val reqMsg = stringResource(R.string.host_password_requirement)
                                    passwordError?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = tokens.danger) }
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                                        modifier = Modifier.fillMaxWidth(),
                                    ) {
                                        Text(
                                            reqMsg,
                                            style = MaterialTheme.typography.bodySmall,
                                            color = tokens.textSecondary,
                                            modifier = Modifier.weight(1f),
                                        )
                                        Button(
                                            onClick = {
                                                if (hostPassInput.isEmpty() || hostPassInput.toByteArray().size > 1024) {
                                                    passwordError = reqMsg
                                                } else {
                                                    hostCtrl.saveSecurityPreferences(
                                                        hostCtrl.authMode,
                                                        hostCtrl.pairingPolicy,
                                                        hostPassInput,
                                                        hostCtrl.pairedOnly,
                                                        hostCtrl.admission,
                                                    )
                                                }
                                            },
                                            shape = RoundedCornerShape(10.dp),
                                        ) {
                                            Text(stringResource(R.string.host_password_apply))
                                        }
                                    }
                                }
                                "otp" -> HostOtpSetupCard(
                                    setup = hostCtrl.otpSetup,
                                    onRegenerate = { hostCtrl.loadOtpSetup(regenerate = true) },
                                )
                            }
                        }
                    }
                }

                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    QuietSectionHeader(stringResource(R.string.host_admission_label))
                    QuietGroupCard {
                        Column(
                            modifier = Modifier.padding(14.dp),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            EqualSegmentedControl(
                                options = listOf(
                                    "AlwaysAsk" to stringResource(R.string.host_admission_ask),
                                    "TrustedAuto" to stringResource(R.string.host_admission_trusted),
                                    "DenyAll" to stringResource(R.string.host_admission_deny),
                                ),
                                selected = hostCtrl.admission,
                                onSelect = { adm ->
                                    hostCtrl.saveSecurityPreferences(
                                        hostCtrl.authMode,
                                        hostCtrl.pairingPolicy,
                                        hostCtrl.password,
                                        hostCtrl.pairedOnly,
                                        adm,
                                    )
                                },
                            )
                        }
                        QuietDivider(insetStart = 14.dp)
                        QuietSwitchRow(
                            title = stringResource(R.string.host_paired_only),
                            subtitle = stringResource(R.string.host_paired_only_desc),
                            checked = hostCtrl.pairedOnly,
                            onCheckedChange = { next ->
                                hostCtrl.saveSecurityPreferences(
                                    hostCtrl.authMode,
                                    hostCtrl.pairingPolicy,
                                    hostCtrl.password,
                                    next,
                                    hostCtrl.admission,
                                )
                            },
                        )
                    }
                }
                Spacer(Modifier.height(8.dp))
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun HostPairedPeersSheet(
    hostCtrl: HostControllerDelegate,
    onDismiss: () -> Unit,
) {
    val tokens = LocalQuietTokens.current
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var peerToDelete by remember { mutableStateOf<PairedPeer?>(null) }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = tokens.background,
        contentColor = tokens.textPrimary,
        dragHandle = null,
    ) {
        AdaptiveContentColumn(
            modifier = Modifier
                .navigationBarsPadding()
                .padding(horizontal = 16.dp, vertical = 12.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp),
            ) {
                Text(
                    text = stringResource(R.string.host_peers_title),
                    style = MaterialTheme.typography.titleMedium,
                    color = tokens.textPrimary,
                    modifier = Modifier.weight(1f),
                )
                IconButton(onClick = onDismiss) {
                    Icon(Icons.Rounded.Close, contentDescription = stringResource(R.string.action_close))
                }
            }

            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                QuietGroupCard {
                    if (hostCtrl.pairedPeers.isEmpty()) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                            modifier = Modifier.padding(16.dp),
                        ) {
                            QuietIconWell(icon = Icons.Rounded.Devices)
                            Text(
                                text = stringResource(R.string.host_peers_empty),
                                style = MaterialTheme.typography.bodyMedium,
                                color = tokens.textSecondary,
                            )
                        }
                    } else {
                        hostCtrl.pairedPeers.forEachIndexed { idx, peer ->
                            if (idx > 0) QuietDivider()
                            Column(modifier = Modifier.fillMaxWidth()) {
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                                    modifier = Modifier.padding(start = 14.dp, end = 6.dp, top = 12.dp, bottom = 4.dp),
                                ) {
                                    QuietIconWell(icon = Icons.Rounded.Devices, tint = tokens.accent)
                                    Column(modifier = Modifier.weight(1f)) {
                                        Text(peer.name, style = MaterialTheme.typography.bodyLarge, color = tokens.textPrimary)
                                        Text(peer.shortFp, style = TabularStyle.copy(fontSize = 12.sp), color = tokens.textSecondary)
                                    }
                                    IconButton(onClick = { peerToDelete = peer }) {
                                        Icon(
                                            Icons.Rounded.DeleteOutline,
                                            contentDescription = stringResource(R.string.host_remove_peer),
                                            tint = tokens.danger,
                                        )
                                    }
                                }
                                QuietSwitchRow(
                                    title = stringResource(R.string.host_peer_automation),
                                    checked = peer.automationAllowed,
                                    onCheckedChange = { allowed -> hostCtrl.setPeerAutomation(peer.fingerprint, allowed) },
                                )
                            }
                        }
                    }
                }
                Spacer(Modifier.height(8.dp))
            }
        }
    }

    peerToDelete?.let { peer ->
        AlertDialog(
            onDismissRequest = { peerToDelete = null },
            title = { Text(stringResource(R.string.host_peer_remove_title)) },
            text = { Text(stringResource(R.string.host_peer_remove_msg, peer.name)) },
            dismissButton = {
                TextButton(onClick = { peerToDelete = null }) {
                    Text(stringResource(R.string.action_cancel))
                }
            },
            confirmButton = {
                Button(
                    onClick = {
                        hostCtrl.removePeer(peer.fingerprint)
                        peerToDelete = null
                    },
                    colors = ButtonDefaults.buttonColors(containerColor = tokens.danger),
                ) {
                    Text(stringResource(R.string.host_remove_peer))
                }
            },
        )
    }
}
