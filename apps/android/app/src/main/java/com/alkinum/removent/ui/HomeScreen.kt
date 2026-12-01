package com.alkinum.removent.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Delete
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.alkinum.removent.R
import com.alkinum.removent.ui.theme.CapsuleTone
import com.alkinum.removent.ui.theme.SelectablePill
import com.alkinum.removent.ui.theme.StatusCapsule
import com.alkinum.removent.ui.theme.TabularStyle

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HomeScreen(
    model: ControllerViewModel,
    onAddConnection: () -> Unit,
    onEditBookmark: (Bookmark) -> Unit,
    onOpenSettings: () -> Unit,
    onRequestShare: () -> Unit,
    onOpenAccessibilitySettings: () -> Unit,
    onOpenImeSettings: () -> Unit,
    onRequestShizuku: () -> Unit,
) {
    var pairingCode by remember { mutableStateOf("") }

    Scaffold(
        containerColor = MaterialTheme.colorScheme.background,
        topBar = {
            TopAppBar(
                colors = TopAppBarDefaults.topAppBarColors(
                    containerColor = MaterialTheme.colorScheme.background,
                ),
                title = {
                    Text(
                        text = stringResource(R.string.app_name),
                        style = MaterialTheme.typography.titleLarge,
                    )
                },
                actions = {
                    if (model.activeTab == 0) {
                        IconButton(onClick = onAddConnection) {
                            Icon(Icons.Rounded.Add, contentDescription = stringResource(R.string.connections_add))
                        }
                    }
                    IconButton(onClick = onOpenSettings) {
                        Icon(Icons.Rounded.Settings, contentDescription = stringResource(R.string.action_settings))
                    }
                },
            )
        },
    ) { padding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .padding(horizontal = 16.dp),
        ) {
            Row(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.padding(bottom = 12.dp),
            ) {
                SelectablePill(
                    text = stringResource(R.string.tab_connections),
                    selected = model.activeTab == 0,
                    onClick = { model.activeTab = 0 },
                )
                SelectablePill(
                    text = stringResource(R.string.tab_this_device),
                    selected = model.activeTab == 1,
                    onClick = {
                        model.refreshPermissions()
                        model.refreshHostState()
                        model.activeTab = 1
                    },
                )
            }

            if (model.activeTab == 0) {
                ConnectionsTab(
                    model = model,
                    pairingCode = pairingCode,
                    onPairingCodeChange = { pairingCode = it },
                    onEditBookmark = onEditBookmark,
                )
            } else {
                ThisDeviceTab(
                    model = model,
                    onRequestShare = onRequestShare,
                    onOpenAccessibilitySettings = onOpenAccessibilitySettings,
                    onOpenImeSettings = onOpenImeSettings,
                    onRequestShizuku = onRequestShizuku,
                )
            }
        }
    }
}

@Composable
private fun ConnectionsTab(
    model: ControllerViewModel,
    pairingCode: String,
    onPairingCodeChange: (String) -> Unit,
    onEditBookmark: (Bookmark) -> Unit,
) {
    LazyColumn(
        verticalArrangement = Arrangement.spacedBy(12.dp),
        contentPadding = PaddingValues(bottom = 24.dp),
    ) {
        item {
            QuietCard {
                Text(
                    text = stringResource(R.string.connections_pair_code),
                    style = MaterialTheme.typography.titleMedium,
                )
                Spacer(Modifier.height(8.dp))
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    OutlinedTextField(
                        value = pairingCode,
                        onValueChange = onPairingCodeChange,
                        singleLine = true,
                        placeholder = { Text("123456-654321", style = TabularStyle) },
                        textStyle = TabularStyle,
                        modifier = Modifier.weight(1f),
                    )
                    Button(
                        enabled = pairingCode.trim().length >= 6,
                        onClick = {
                            model.connectPairingOrDirect(pairingCode.trim(), 0, "removent", pairingCode.trim())
                        },
                    ) {
                        Text(stringResource(R.string.action_connect))
                    }
                }
            }
        }

        if (model.discoveredHosts.isNotEmpty()) {
            item {
                Text(
                    text = stringResource(R.string.connections_nearby),
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            items(model.discoveredHosts, key = { it.serviceName }) { item ->
                QuietCard {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(item.name, style = MaterialTheme.typography.titleMedium)
                            Spacer(Modifier.height(4.dp))
                            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                StatusCapsule("Removent", CapsuleTone.Accent)
                                Text(
                                    "${item.host}:${item.port}",
                                    style = TabularStyle.copy(fontSize = 13.sp),
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                        Button(onClick = { model.connectPairingOrDirect(item.host, item.port, "removent", item.name) }) {
                            Text(stringResource(R.string.action_connect))
                        }
                    }
                }
            }
        }

        item {
            Text(
                text = stringResource(R.string.connections_saved),
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (model.bookmarks.isEmpty()) {
            item {
                QuietCard {
                    Text(
                        text = stringResource(R.string.connections_empty),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        } else {
            items(model.bookmarks, key = { it.id }) { bm ->
                QuietCard {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(bm.name, style = MaterialTheme.typography.titleMedium)
                            Spacer(Modifier.height(4.dp))
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                StatusCapsule(bm.protocol.uppercase(), CapsuleTone.Neutral)
                                Text(
                                    "${bm.host}:${bm.port}",
                                    style = TabularStyle.copy(fontSize = 13.sp),
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                        IconButton(onClick = { onEditBookmark(bm) }) {
                            Icon(Icons.Rounded.Settings, contentDescription = stringResource(R.string.action_settings))
                        }
                        IconButton(onClick = { model.deleteBookmark(bm.id) }) {
                            Icon(Icons.Rounded.Delete, contentDescription = stringResource(R.string.host_remove_peer))
                        }
                        Button(onClick = { model.connectSaved(bm.id, bm.name) }) {
                            Text(stringResource(R.string.action_connect))
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ThisDeviceTab(
    model: ControllerViewModel,
    onRequestShare: () -> Unit,
    onOpenAccessibilitySettings: () -> Unit,
    onOpenImeSettings: () -> Unit,
    onRequestShizuku: () -> Unit,
) {
    val host = model.hostStatus
    LazyColumn(
        verticalArrangement = Arrangement.spacedBy(12.dp),
        contentPadding = PaddingValues(bottom = 24.dp),
    ) {
        item {
            QuietCard {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(model.deviceName, style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
                    when {
                        host.activePeerName != null -> StatusCapsule(stringResource(R.string.host_status_connected), CapsuleTone.Accent)
                        host.running -> StatusCapsule(stringResource(R.string.host_status_sharing), CapsuleTone.Positive)
                        else -> StatusCapsule(stringResource(R.string.host_status_stopped), CapsuleTone.Neutral)
                    }
                }
                if (host.deviceId.isNotEmpty()) {
                    Spacer(Modifier.height(6.dp))
                    Text(
                        text = host.deviceId,
                        style = TabularStyle.copy(fontSize = 13.sp),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Spacer(Modifier.height(12.dp))
                if (host.running) {
                    OutlinedButton(
                        onClick = { model.stopHostService() },
                        colors = ButtonDefaults.outlinedButtonColors(contentColor = MaterialTheme.colorScheme.error),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Icon(Icons.Rounded.Stop, contentDescription = null)
                        Spacer(Modifier.padding(4.dp))
                        Text(stringResource(R.string.host_stop_sharing))
                    }
                } else {
                    Button(
                        onClick = onRequestShare,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Icon(Icons.Rounded.PlayArrow, contentDescription = null)
                        Spacer(Modifier.padding(4.dp))
                        Text(stringResource(R.string.host_start_sharing))
                    }
                }
            }
        }

        if (host.pairingPin != null) {
            item {
                QuietCard {
                    Text(stringResource(R.string.host_pairing_pin_title), style = MaterialTheme.typography.labelMedium)
                    Spacer(Modifier.height(6.dp))
                    Text(
                        text = host.pairingPin,
                        style = TabularStyle.copy(fontSize = 28.sp),
                        color = MaterialTheme.colorScheme.primary,
                    )
                }
            }
        }

        if (host.activePeerName != null) {
            item {
                QuietCard {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(host.activePeerName, style = MaterialTheme.typography.titleMedium)
                            Spacer(Modifier.height(4.dp))
                            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                host.codec?.let { StatusCapsule(it, CapsuleTone.Accent) }
                                host.activePeerFp16?.let {
                                    Text(it, style = TabularStyle.copy(fontSize = 12.sp), color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                            }
                        }
                        Button(
                            onClick = { model.kickHostController() },
                            colors = ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error),
                        ) {
                            Text(stringResource(R.string.host_disconnect_controller))
                        }
                    }
                }
            }
        }

        item {
            QuietCard {
                PermissionRow(
                    label = stringResource(R.string.host_perm_accessibility),
                    granted = model.accessibilityGranted,
                    optional = false,
                    onClick = onOpenAccessibilitySettings,
                )
                Spacer(Modifier.height(8.dp))
                PermissionRow(
                    label = stringResource(R.string.host_perm_ime),
                    granted = model.imeEnabled,
                    optional = true,
                    onClick = onOpenImeSettings,
                )
                if (model.shizukuInstalled) {
                    Spacer(Modifier.height(8.dp))
                    PermissionRow(
                        label = stringResource(R.string.host_perm_shizuku),
                        granted = model.shizukuAuthorized,
                        optional = true,
                        onClick = onRequestShizuku,
                    )
                }
            }
        }

        item {
            Text(
                text = stringResource(R.string.host_peers_title),
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (model.pairedPeers.isEmpty()) {
            item {
                QuietCard {
                    Text(
                        text = stringResource(R.string.host_peers_empty),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        } else {
            items(model.pairedPeers, key = { it.fingerprint }) { peer ->
                QuietCard {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(peer.name, style = MaterialTheme.typography.titleMedium)
                            Spacer(Modifier.height(2.dp))
                            Text(peer.shortFp, style = TabularStyle.copy(fontSize = 12.sp), color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        IconButton(onClick = { model.removePeer(peer.fingerprint) }) {
                            Icon(Icons.Rounded.Delete, contentDescription = stringResource(R.string.host_remove_peer))
                        }
                    }
                    Spacer(Modifier.height(6.dp))
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            text = stringResource(R.string.host_peer_automation),
                            style = MaterialTheme.typography.bodyMedium,
                            modifier = Modifier.weight(1f),
                        )
                        Switch(
                            checked = peer.automationAllowed,
                            onCheckedChange = { allowed -> model.setPeerAutomation(peer.fingerprint, allowed) },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun PermissionRow(
    label: String,
    granted: Boolean,
    optional: Boolean,
    onClick: () -> Unit,
) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(label, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
        if (granted) {
            StatusCapsule(stringResource(R.string.host_perm_granted), CapsuleTone.Positive)
        } else {
            OutlinedButton(onClick = onClick) {
                Text(
                    if (optional) stringResource(R.string.host_perm_optional)
                    else stringResource(R.string.host_perm_needed),
                )
            }
        }
    }
}

@Composable
fun QuietCard(
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit,
) {
    Surface(
        shape = RoundedCornerShape(14.dp),
        color = MaterialTheme.colorScheme.surface,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outline),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(14.dp)) {
            content()
        }
    }
}
