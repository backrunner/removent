package com.alkinum.removent.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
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
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.DesktopWindows
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.PowerSettingsNew
import androidx.compose.material.icons.rounded.QrCode2
import androidx.compose.material.icons.rounded.Wifi
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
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
import com.alkinum.removent.ui.theme.QuietSectionHeader
import com.alkinum.removent.ui.theme.StatusCapsule
import com.alkinum.removent.ui.theme.TabularStyle

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ConnectionsScreen(
    model: ControllerViewModel,
    onAddConnection: () -> Unit,
    onQuickPair: () -> Unit,
    onEditBookmark: (Bookmark) -> Unit,
    onOpenDiscovered: (DiscoveredHost) -> Unit,
    onConfigureWakeBookmark: (Bookmark) -> Unit,
    onConfigureWakeDiscovered: (DiscoveredHost) -> Unit,
) {
    val tokens = LocalQuietTokens.current
    val nearby = model.visibleNearby
    var confirmDelete by remember { mutableStateOf<Bookmark?>(null) }
    var wakeFeedback by remember { mutableStateOf<String?>(null) }

    Scaffold(
        containerColor = tokens.background,
        topBar = {
            TopAppBar(
                colors = TopAppBarDefaults.topAppBarColors(
                    containerColor = tokens.background,
                    titleContentColor = tokens.textPrimary,
                ),
                title = {
                    Text(
                        text = stringResource(R.string.app_name),
                        style = MaterialTheme.typography.titleLarge,
                    )
                },
                actions = {
                    IconButton(onClick = onQuickPair) {
                        Icon(
                            Icons.Rounded.QrCode2,
                            contentDescription = stringResource(R.string.connections_quick_pair),
                        )
                    }
                    IconButton(onClick = onAddConnection) {
                        Icon(
                            Icons.Rounded.Add,
                            contentDescription = stringResource(R.string.connections_add),
                        )
                    }
                },
            )
        },
    ) { padding ->
        LazyColumn(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            val activeError = model.errorText?.takeIf { !model.presentingSession }
            val activeNotice = wakeFeedback
            if (activeError != null || activeNotice != null) {
                item {
                    AdaptiveContentColumn {
                        QuietGroupCard {
                            Column(
                                modifier = Modifier.padding(14.dp),
                                verticalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                if (activeError != null) {
                                    Row(
                                        verticalAlignment = Alignment.Top,
                                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                                    ) {
                                        Icon(
                                            Icons.Rounded.ErrorOutline,
                                            contentDescription = null,
                                            tint = tokens.danger,
                                            modifier = Modifier.padding(top = 2.dp),
                                        )
                                        SelectionContainer(modifier = Modifier.weight(1f)) {
                                            Text(
                                                text = activeError,
                                                style = MaterialTheme.typography.bodyMedium,
                                                color = tokens.danger,
                                            )
                                        }
                                        TextButton(onClick = { model.errorText = null }) {
                                            Text(stringResource(R.string.action_dismiss))
                                        }
                                    }
                                }
                                if (activeNotice != null) {
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                                    ) {
                                        Icon(Icons.Rounded.PowerSettingsNew, contentDescription = null, tint = tokens.accent)
                                        Text(
                                            text = activeNotice,
                                            style = MaterialTheme.typography.bodyMedium,
                                            color = tokens.textPrimary,
                                            modifier = Modifier.weight(1f),
                                        )
                                        TextButton(onClick = { wakeFeedback = null }) {
                                            Text(stringResource(R.string.action_dismiss))
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if (model.bookmarks.isEmpty()) {
                item {
                    AdaptiveContentColumn {
                        WelcomeCard(onAddConnection = onAddConnection, onQuickPair = onQuickPair)
                    }
                }
            } else {
                item {
                    AdaptiveContentColumn {
                        QuietSectionHeader(
                            title = stringResource(R.string.connections_saved),
                            count = model.bookmarks.size,
                        )
                        Spacer(Modifier.height(6.dp))
                        QuietGroupCard {
                            model.bookmarks.forEachIndexed { idx, bm ->
                                if (idx > 0) QuietDivider(insetStart = 62.dp)
                                SavedConnectionRow(
                                    bookmark = bm,
                                    onConnect = {
                                        if (bm.credentialsReviewRequired) onEditBookmark(bm)
                                        else model.connectSaved(bm.id, bm.displayTitle)
                                    },
                                    onEdit = { onEditBookmark(bm) },
                                    onSendWake = {
                                        val sentText = model.getApplication<android.app.Application>()
                                            .getString(R.string.wol_sent_notice)
                                        model.sendWakeOnLan(bm)
                                            .onSuccess { wakeFeedback = sentText }
                                            .onFailure { model.errorText = it.message }
                                    },
                                    onConfigureWake = { onConfigureWakeBookmark(bm) },
                                    onDelete = { confirmDelete = bm },
                                )
                            }
                        }
                    }
                }
            }

            item {
                AdaptiveContentColumn {
                    QuietSectionHeader(
                        title = stringResource(R.string.connections_nearby),
                        count = nearby.size,
                    )
                    Spacer(Modifier.height(6.dp))
                    QuietGroupCard {
                        if (nearby.isNotEmpty()) {
                            nearby.forEachIndexed { idx, device ->
                                if (idx > 0) QuietDivider(insetStart = 62.dp)
                                NearbyDeviceRow(
                                    device = device,
                                    onClick = { onOpenDiscovered(device) },
                                    onConfigureWake = { onConfigureWakeDiscovered(device) },
                                )
                            }
                        } else {
                            val discoveryDisabled = !model.discoverRemovent && !model.discoverVnc && !model.discoverRdp
                            NearbyEmptyState(
                                discoveryDisabled = discoveryDisabled,
                                onEnableDiscovery = { model.enableAllDiscovery() },
                            )
                        }
                    }
                }
            }
        }
    }

    confirmDelete?.let { bm ->
        AlertDialog(
            onDismissRequest = { confirmDelete = null },
            title = { Text(stringResource(R.string.connections_delete_title)) },
            text = { Text(stringResource(R.string.connections_delete_msg, bm.displayTitle)) },
            dismissButton = {
                TextButton(onClick = { confirmDelete = null }) {
                    Text(stringResource(R.string.action_cancel))
                }
            },
            confirmButton = {
                Button(
                    onClick = {
                        model.deleteBookmark(bm.id)
                        confirmDelete = null
                    },
                    colors = ButtonDefaults.buttonColors(containerColor = tokens.danger),
                ) {
                    Text(stringResource(R.string.action_delete))
                }
            },
        )
    }
}

@Composable
private fun WelcomeCard(
    onAddConnection: () -> Unit,
    onQuickPair: () -> Unit,
) {
    val tokens = LocalQuietTokens.current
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
                    icon = Icons.Rounded.DesktopWindows,
                    tint = tokens.accent,
                    containerColor = tokens.primary.copy(alpha = if (tokens.isDark) 0.20f else 0.10f),
                )
                Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        text = stringResource(R.string.connections_welcome_title),
                        style = MaterialTheme.typography.titleMedium,
                        color = tokens.textPrimary,
                    )
                    Text(
                        text = stringResource(R.string.connections_welcome_subtitle),
                        style = MaterialTheme.typography.bodySmall,
                        color = tokens.textSecondary,
                    )
                }
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                FilledTonalButton(
                    onClick = onQuickPair,
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.filledTonalButtonColors(
                        containerColor = tokens.surface,
                        contentColor = tokens.textPrimary,
                    ),
                    modifier = Modifier.weight(1f).defaultMinSize(minHeight = 44.dp),
                ) {
                    Text(stringResource(R.string.connections_quick_pair))
                }
                Button(
                    onClick = onAddConnection,
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier.weight(1f).defaultMinSize(minHeight = 44.dp),
                ) {
                    Text(stringResource(R.string.connections_add))
                }
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun SavedConnectionRow(
    bookmark: Bookmark,
    onConnect: () -> Unit,
    onEdit: () -> Unit,
    onSendWake: () -> Unit,
    onConfigureWake: () -> Unit,
    onDelete: () -> Unit,
) {
    val tokens = LocalQuietTokens.current
    var menuExpanded by remember { mutableStateOf(false) }

    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .defaultMinSize(minHeight = 60.dp)
            .combinedClickable(
                onClick = onConnect,
                onLongClick = { menuExpanded = true },
            )
            .padding(start = 14.dp, end = 6.dp, top = 10.dp, bottom = 10.dp),
    ) {
        QuietIconWell(icon = Icons.Rounded.DesktopWindows)
        Spacer(Modifier.width(12.dp))
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = bookmark.displayTitle,
                style = MaterialTheme.typography.bodyLarge,
                color = tokens.textPrimary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                StatusCapsule(bookmark.protocol.title, CapsuleTone.Neutral)
                if (bookmark.relay != null) {
                    StatusCapsule(stringResource(R.string.form_section_relay), CapsuleTone.Accent)
                }
                Text(
                    text = bookmark.detailText,
                    style = TabularStyle.copy(fontSize = 13.sp),
                    color = tokens.textSecondary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        Box {
            IconButton(onClick = { menuExpanded = true }) {
                Icon(
                    Icons.Rounded.MoreVert,
                    contentDescription = stringResource(R.string.action_more),
                    tint = tokens.textSecondary,
                )
            }
            DropdownMenu(
                expanded = menuExpanded,
                onDismissRequest = { menuExpanded = false },
            ) {
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.action_edit)) },
                    onClick = { menuExpanded = false; onEdit() },
                )
                if (bookmark.wakeOnLan != null) {
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.wol_send)) },
                        onClick = { menuExpanded = false; onSendWake() },
                    )
                }
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.wol_configure)) },
                    onClick = { menuExpanded = false; onConfigureWake() },
                )
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.action_delete), color = tokens.danger) },
                    onClick = { menuExpanded = false; onDelete() },
                )
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun NearbyDeviceRow(
    device: DiscoveredHost,
    onClick: () -> Unit,
    onConfigureWake: () -> Unit,
) {
    val tokens = LocalQuietTokens.current
    var menuExpanded by remember { mutableStateOf(false) }

    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .defaultMinSize(minHeight = 60.dp)
            .combinedClickable(onClick = onClick, onLongClick = { menuExpanded = true })
            .padding(start = 14.dp, end = 6.dp, top = 10.dp, bottom = 10.dp),
    ) {
        QuietIconWell(
            icon = Icons.Rounded.DesktopWindows,
            tint = tokens.accent,
            containerColor = tokens.primary.copy(alpha = if (tokens.isDark) 0.18f else 0.10f),
        )
        Spacer(Modifier.width(12.dp))
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = device.name,
                style = MaterialTheme.typography.bodyLarge,
                color = tokens.textPrimary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                StatusCapsule(device.protocol.title, CapsuleTone.Accent)
                Text(
                    text = "${device.host}:${device.port}",
                    style = TabularStyle.copy(fontSize = 13.sp),
                    color = tokens.textSecondary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        Box {
            IconButton(onClick = { menuExpanded = true }) {
                Icon(
                    Icons.Rounded.MoreVert,
                    contentDescription = stringResource(R.string.action_more),
                    tint = tokens.textSecondary,
                )
            }
            DropdownMenu(
                expanded = menuExpanded,
                onDismissRequest = { menuExpanded = false },
            ) {
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.wol_configure)) },
                    onClick = { menuExpanded = false; onConfigureWake() },
                )
            }
        }
    }
}

@Composable
private fun NearbyEmptyState(
    discoveryDisabled: Boolean,
    onEnableDiscovery: () -> Unit,
) {
    val tokens = LocalQuietTokens.current
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 14.dp, vertical = 14.dp),
    ) {
        QuietIconWell(icon = Icons.Rounded.Wifi)
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                text = stringResource(R.string.connections_empty_nearby),
                style = MaterialTheme.typography.bodyLarge,
                color = tokens.textPrimary,
            )
            Text(
                text = stringResource(
                    if (discoveryDisabled) R.string.connections_discovery_disabled_hint
                    else R.string.connections_empty_nearby_hint,
                ),
                style = MaterialTheme.typography.bodySmall,
                color = tokens.textSecondary,
            )
        }
        if (discoveryDisabled) {
            FilledTonalButton(
                onClick = onEnableDiscovery,
                shape = RoundedCornerShape(10.dp),
                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 0.dp),
                colors = ButtonDefaults.filledTonalButtonColors(
                    containerColor = tokens.primary.copy(alpha = if (tokens.isDark) 0.22f else 0.12f),
                    contentColor = tokens.accent,
                ),
                modifier = Modifier.height(34.dp),
            ) {
                Text(stringResource(R.string.connections_enable_discovery), style = MaterialTheme.typography.labelLarge)
            }
        }
    }
}
