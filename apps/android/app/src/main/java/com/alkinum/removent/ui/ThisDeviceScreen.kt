package com.alkinum.removent.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.CloudQueue
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.Devices
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.QrCode2
import androidx.compose.material.icons.rounded.Share
import androidx.compose.material.icons.rounded.Shield
import androidx.compose.material.icons.rounded.Smartphone
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.alkinum.removent.R
import com.alkinum.removent.ui.theme.AdaptiveContentColumn
import com.alkinum.removent.ui.theme.CapsuleTone
import com.alkinum.removent.ui.theme.LocalQuietTokens
import com.alkinum.removent.ui.theme.QuietDivider
import com.alkinum.removent.ui.theme.QuietGroupCard
import com.alkinum.removent.ui.theme.QuietIconWell
import com.alkinum.removent.ui.theme.QuietNavRow
import com.alkinum.removent.ui.theme.QuietSectionHeader
import com.alkinum.removent.ui.theme.StatusCapsule
import com.alkinum.removent.ui.theme.TabularStyle
import kotlinx.coroutines.delay
import java.util.Locale

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ThisDeviceScreen(
    model: ControllerViewModel,
    onRequestShare: () -> Unit,
    onOpenAccessibilitySettings: () -> Unit,
    onOpenImeSettings: () -> Unit,
    onRequestShizuku: () -> Unit,
) {
    val tokens = LocalQuietTokens.current
    val context = LocalContext.current
    val hostCtrl = model.host
    val status = hostCtrl.status
    val inv = hostCtrl.invitation
    var showSecuritySheet by remember { mutableStateOf(false) }
    var showRelaySheet by remember { mutableStateOf(false) }
    var showPeersSheet by remember { mutableStateOf(false) }
    var copiedId by remember { mutableStateOf(false) }

    LaunchedEffect(copiedId) {
        if (copiedId) {
            delay(1500L)
            copiedId = false
        }
    }

    Scaffold(
        containerColor = tokens.background,
        topBar = {
            TopAppBar(
                colors = TopAppBarDefaults.topAppBarColors(
                    containerColor = tokens.background,
                    titleContentColor = tokens.textPrimary,
                ),
                title = {
                    Text(stringResource(R.string.tab_this_device), style = MaterialTheme.typography.titleLarge)
                },
            )
        },
    ) { padding ->
        LazyColumn(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(18.dp),
        ) {
            hostCtrl.hostErrorText?.let { err ->
                item {
                    AdaptiveContentColumn {
                        QuietGroupCard {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(10.dp),
                                modifier = Modifier.padding(14.dp),
                            ) {
                                Icon(Icons.Rounded.ErrorOutline, contentDescription = null, tint = tokens.danger)
                                Text(err, style = MaterialTheme.typography.bodyMedium, color = tokens.danger, modifier = Modifier.weight(1f))
                                TextButton(onClick = { hostCtrl.hostErrorText = null }) {
                                    Text(stringResource(R.string.action_dismiss))
                                }
                            }
                        }
                    }
                }
            }

            item {
                AdaptiveContentColumn {
                    QuietGroupCard {
                        Column(
                            modifier = Modifier.padding(16.dp),
                            verticalArrangement = Arrangement.spacedBy(14.dp),
                        ) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                QuietIconWell(
                                    icon = Icons.Rounded.Smartphone,
                                    tint = if (status.running) tokens.accent else tokens.textSecondary,
                                    containerColor = if (status.running) {
                                        tokens.primary.copy(alpha = if (tokens.isDark) 0.22f else 0.12f)
                                    } else {
                                        tokens.surface
                                    },
                                )
                                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                    Text(
                                        text = hostCtrl.deviceName,
                                        style = MaterialTheme.typography.titleMedium,
                                        color = tokens.textPrimary,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                    if (status.deviceId.isNotEmpty()) {
                                        Row(
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                                            modifier = Modifier.clickable {
                                                val fp = status.deviceFingerprint.ifBlank { status.deviceId }
                                                context.getSystemService(ClipboardManager::class.java)
                                                    ?.setPrimaryClip(ClipData.newPlainText("Removent ID", fp))
                                                copiedId = true
                                            },
                                        ) {
                                            Text(
                                                text = status.deviceId,
                                                style = TabularStyle.copy(fontSize = 12.sp),
                                                color = tokens.textSecondary,
                                            )
                                            Icon(
                                                imageVector = if (copiedId) Icons.Rounded.Check else Icons.Rounded.ContentCopy,
                                                contentDescription = stringResource(R.string.action_copy),
                                                tint = if (copiedId) tokens.success else tokens.textSecondary,
                                                modifier = Modifier.size(13.dp),
                                            )
                                        }
                                    }
                                }
                                when {
                                    status.activePeerName != null -> StatusCapsule(stringResource(R.string.host_status_connected), CapsuleTone.Accent)
                                    status.running -> StatusCapsule(stringResource(R.string.host_status_sharing), CapsuleTone.Positive)
                                    else -> StatusCapsule(stringResource(R.string.host_status_stopped), CapsuleTone.Neutral)
                                }
                            }
                            if (status.running && hostCtrl.relayConfig.enabled) {
                                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                    when {
                                        status.relayError != null -> StatusCapsule(status.relayError, CapsuleTone.Danger)
                                        status.relayConnected -> StatusCapsule(stringResource(R.string.host_relay_connected), CapsuleTone.Positive)
                                        else -> StatusCapsule(stringResource(R.string.host_relay_connecting), CapsuleTone.Warning)
                                    }
                                }
                            }
                            if (status.running) {
                                OutlinedButton(
                                    onClick = { hostCtrl.stopService() },
                                    shape = RoundedCornerShape(12.dp),
                                    colors = ButtonDefaults.outlinedButtonColors(contentColor = tokens.danger),
                                    modifier = Modifier.fillMaxWidth().defaultMinSize(minHeight = 46.dp),
                                ) {
                                    Icon(Icons.Rounded.Stop, contentDescription = null)
                                    Spacer(Modifier.width(8.dp))
                                    Text(stringResource(R.string.host_stop_sharing))
                                }
                            } else {
                                Button(
                                    onClick = onRequestShare,
                                    shape = RoundedCornerShape(12.dp),
                                    modifier = Modifier.fillMaxWidth().defaultMinSize(minHeight = 46.dp),
                                ) {
                                    Icon(Icons.Rounded.PlayArrow, contentDescription = null)
                                    Spacer(Modifier.width(8.dp))
                                    Text(stringResource(R.string.host_start_sharing))
                                }
                            }
                        }
                    }
                }
            }

            if (status.activePeerName != null) {
                item {
                    AdaptiveContentColumn {
                        QuietSectionHeader(stringResource(R.string.host_active_controller))
                        Spacer(Modifier.height(6.dp))
                        QuietGroupCard {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                                modifier = Modifier.padding(14.dp),
                            ) {
                                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                    Text(status.activePeerName, style = MaterialTheme.typography.titleMedium, color = tokens.textPrimary)
                                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                                        status.codec?.let { StatusCapsule(it, CapsuleTone.Accent) }
                                        status.activePeerFp16?.let {
                                            Text(it, style = TabularStyle.copy(fontSize = 12.sp), color = tokens.textSecondary)
                                        }
                                    }
                                }
                                Button(
                                    onClick = { hostCtrl.kickController() },
                                    colors = ButtonDefaults.buttonColors(containerColor = tokens.danger),
                                    shape = RoundedCornerShape(10.dp),
                                ) {
                                    Text(stringResource(R.string.host_disconnect_controller))
                                }
                            }
                        }
                    }
                }
            }

            status.pairingPin?.let { pin ->
                item {
                    AdaptiveContentColumn {
                        QuietGroupCard {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                modifier = Modifier.padding(16.dp),
                            ) {
                                Text(
                                    text = stringResource(R.string.host_pairing_pin_title),
                                    style = MaterialTheme.typography.bodyLarge,
                                    color = tokens.textSecondary,
                                    modifier = Modifier.weight(1f),
                                )
                                Text(
                                    text = PairingCodeHelper.formatPin(pin),
                                    style = TabularStyle.copy(fontSize = 24.sp),
                                    color = tokens.accent,
                                )
                            }
                        }
                    }
                }
            }

            if (hostCtrl.authMode == "pairing_code") {
                item {
                    AdaptiveContentColumn {
                        QuietGroupCard {
                            if (!inv.active) {
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .defaultMinSize(minHeight = 62.dp)
                                        .padding(horizontal = 14.dp, vertical = 10.dp),
                                ) {
                                    QuietIconWell(icon = Icons.Rounded.QrCode2, tint = tokens.accent)
                                    Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                        Text(
                                            text = stringResource(R.string.host_invitation_title),
                                            style = MaterialTheme.typography.bodyLarge,
                                            color = tokens.textPrimary,
                                        )
                                        Text(
                                            text = stringResource(R.string.host_invitation_desc),
                                            style = MaterialTheme.typography.bodySmall,
                                            color = tokens.textSecondary,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    }
                                    FilledTonalButton(
                                        onClick = { hostCtrl.generateInvitation() },
                                        shape = RoundedCornerShape(10.dp),
                                        contentPadding = PaddingValues(horizontal = 14.dp, vertical = 0.dp),
                                        colors = ButtonDefaults.filledTonalButtonColors(
                                            containerColor = tokens.primary.copy(alpha = if (tokens.isDark) 0.22f else 0.12f),
                                            contentColor = tokens.accent,
                                        ),
                                        modifier = Modifier.height(34.dp),
                                    ) {
                                        Text(stringResource(R.string.host_invitation_generate), style = MaterialTheme.typography.labelLarge)
                                    }
                                }
                            } else {
                                val formatted = PairingCodeHelper.formatInvitation(inv.code)
                                val timeLabel = String.format(Locale.US, "%02d:%02d", inv.remainingSecs / 60L, inv.remainingSecs % 60L)
                                Column(
                                    modifier = Modifier.padding(14.dp),
                                    verticalArrangement = Arrangement.spacedBy(10.dp),
                                ) {
                                    Row(verticalAlignment = Alignment.CenterVertically) {
                                        Text(
                                            text = formatted,
                                            style = TabularStyle.copy(fontSize = 22.sp),
                                            color = tokens.accent,
                                            modifier = Modifier.weight(1f),
                                        )
                                        StatusCapsule(timeLabel, CapsuleTone.Accent)
                                    }
                                    LinearProgressIndicator(
                                        progress = { (inv.remainingSecs.toFloat() / 300f).coerceIn(0f, 1f) },
                                        modifier = Modifier.fillMaxWidth(),
                                    )
                                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                                        IconButton(
                                            onClick = {
                                                context.getSystemService(ClipboardManager::class.java)
                                                    ?.setPrimaryClip(ClipData.newPlainText("Removent Code", formatted))
                                            },
                                        ) {
                                            Icon(Icons.Rounded.ContentCopy, contentDescription = stringResource(R.string.action_copy))
                                        }
                                        val shareText = stringResource(R.string.host_invitation_share_text, hostCtrl.deviceName, formatted)
                                        IconButton(
                                            onClick = {
                                                val send = Intent(Intent.ACTION_SEND).apply {
                                                    type = "text/plain"
                                                    putExtra(Intent.EXTRA_TEXT, shareText)
                                                }
                                                context.startActivity(Intent.createChooser(send, null))
                                            },
                                        ) {
                                            Icon(Icons.Rounded.Share, contentDescription = stringResource(R.string.action_share))
                                        }
                                        Spacer(Modifier.weight(1f))
                                        TextButton(onClick = { hostCtrl.revokeInvitation() }) {
                                            Text(stringResource(R.string.host_invitation_revoke), color = tokens.danger)
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            item {
                ThisDevicePermissionsSection(
                    hostCtrl = hostCtrl,
                    captureActive = status.running,
                    onOpenAccessibilitySettings = onOpenAccessibilitySettings,
                    onOpenImeSettings = onOpenImeSettings,
                    onRequestShizuku = onRequestShizuku,
                )
            }

            item {
                AdaptiveContentColumn {
                    QuietSectionHeader(stringResource(R.string.host_access_section_title))
                    Spacer(Modifier.height(6.dp))
                    val authSummary = when (hostCtrl.authMode) {
                        "password" -> stringResource(R.string.host_auth_password)
                        "otp" -> stringResource(R.string.host_auth_otp)
                        else -> stringResource(R.string.host_auth_pairing)
                    }
                    val relaySummary = if (hostCtrl.relayConfig.enabled) {
                        hostCtrl.relayConfig.room.ifBlank { hostCtrl.relayConfig.server }
                    } else {
                        stringResource(R.string.host_status_stopped)
                    }
                    QuietGroupCard {
                        QuietNavRow(
                            icon = Icons.Rounded.Shield,
                            title = stringResource(R.string.host_security_title),
                            value = authSummary,
                            onClick = { showSecuritySheet = true },
                        )
                        QuietDivider(insetStart = 62.dp)
                        QuietNavRow(
                            icon = Icons.Rounded.CloudQueue,
                            title = stringResource(R.string.host_relay_title),
                            value = relaySummary,
                            onClick = { showRelaySheet = true },
                        )
                        QuietDivider(insetStart = 62.dp)
                        QuietNavRow(
                            icon = Icons.Rounded.Devices,
                            title = stringResource(R.string.host_peers_title),
                            value = hostCtrl.pairedPeers.size.toString(),
                            valueMonospace = true,
                            onClick = { showPeersSheet = true },
                        )
                    }
                }
            }
        }
    }

    if (showSecuritySheet) {
        HostSecuritySheet(hostCtrl = hostCtrl, onDismiss = { showSecuritySheet = false })
    }
    if (showRelaySheet) {
        HostRelaySheet(host = hostCtrl, onDismiss = { showRelaySheet = false })
    }
    if (showPeersSheet) {
        HostPairedPeersSheet(hostCtrl = hostCtrl, onDismiss = { showPeersSheet = false })
    }
}
