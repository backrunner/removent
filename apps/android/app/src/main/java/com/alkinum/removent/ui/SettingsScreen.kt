package com.alkinum.removent.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.HelpOutline
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.automirrored.rounded.VolumeUp
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.ContentPaste
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Fingerprint
import androidx.compose.material.icons.rounded.Policy
import androidx.compose.material.icons.rounded.Smartphone
import androidx.compose.material.icons.rounded.TouchApp
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.alkinum.removent.BuildConfig
import com.alkinum.removent.R
import com.alkinum.removent.ui.theme.AdaptiveContentColumn
import com.alkinum.removent.ui.theme.AppThemeMode
import com.alkinum.removent.ui.theme.DarkQuietTokens
import com.alkinum.removent.ui.theme.EqualSegmentedControl
import com.alkinum.removent.ui.theme.LightQuietTokens
import com.alkinum.removent.ui.theme.LocalQuietTokens
import com.alkinum.removent.ui.theme.QuietDivider
import com.alkinum.removent.ui.theme.QuietFilterChip
import com.alkinum.removent.ui.theme.QuietGroupCard
import com.alkinum.removent.ui.theme.QuietIconWell
import com.alkinum.removent.ui.theme.QuietNavRow
import com.alkinum.removent.ui.theme.QuietSectionHeader
import com.alkinum.removent.ui.theme.QuietSwitchRow
import com.alkinum.removent.ui.theme.TabularStyle
import kotlinx.coroutines.delay

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsScreen(model: ControllerViewModel) {
    val tokens = LocalQuietTokens.current
    val context = LocalContext.current
    var showRenameDialog by remember { mutableStateOf(false) }
    var renameDraft by remember { mutableStateOf("") }
    var copiedFingerprint by remember { mutableStateOf(false) }
    var showLicenses by remember { mutableStateOf(false) }

    LaunchedEffect(copiedFingerprint) {
        if (copiedFingerprint) {
            delay(1500L)
            copiedFingerprint = false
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
                    Text(stringResource(R.string.tab_settings), style = MaterialTheme.typography.titleLarge)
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
            item {
                AdaptiveContentColumn {
                    QuietSectionHeader(stringResource(R.string.settings_identity_title))
                    Spacer(Modifier.height(6.dp))
                    val fp = model.localFingerprint.ifBlank { model.host.status.deviceFingerprint }
                    QuietGroupCard {
                        QuietNavRow(
                            icon = Icons.Rounded.Smartphone,
                            title = stringResource(R.string.settings_device_name),
                            value = model.host.deviceName,
                            onClick = {
                                renameDraft = model.host.deviceName
                                showRenameDialog = true
                            },
                        )
                        QuietDivider(insetStart = 62.dp)
                        QuietNavRow(
                            icon = Icons.Rounded.Fingerprint,
                            title = stringResource(R.string.host_fingerprint_label),
                            value = formatShortFingerprint(fp),
                            valueMonospace = true,
                            trailing = {
                                if (fp.isNotBlank()) {
                                    Icon(
                                        imageVector = if (copiedFingerprint) Icons.Rounded.Check else Icons.Rounded.ContentCopy,
                                        contentDescription = stringResource(R.string.action_copy),
                                        tint = if (copiedFingerprint) tokens.success else tokens.textSecondary,
                                        modifier = Modifier.size(18.dp),
                                    )
                                }
                            },
                            onClick = if (fp.isNotBlank()) {
                                {
                                    context.getSystemService(ClipboardManager::class.java)
                                        ?.setPrimaryClip(ClipData.newPlainText("Removent Fingerprint", fp))
                                    copiedFingerprint = true
                                }
                            } else {
                                null
                            },
                        )
                    }
                }
            }

            item {
                AdaptiveContentColumn {
                    QuietSectionHeader(stringResource(R.string.settings_appearance_title))
                    Spacer(Modifier.height(6.dp))
                    QuietGroupCard {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(12.dp),
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            ThemeTile(
                                mode = AppThemeMode.System,
                                label = stringResource(R.string.theme_system),
                                selected = model.themeMode == AppThemeMode.System,
                                onClick = { model.setThemePreference(AppThemeMode.System) },
                                modifier = Modifier.weight(1f),
                            )
                            ThemeTile(
                                mode = AppThemeMode.Dark,
                                label = stringResource(R.string.theme_dark),
                                selected = model.themeMode == AppThemeMode.Dark,
                                onClick = { model.setThemePreference(AppThemeMode.Dark) },
                                modifier = Modifier.weight(1f),
                            )
                            ThemeTile(
                                mode = AppThemeMode.Light,
                                label = stringResource(R.string.theme_light),
                                selected = model.themeMode == AppThemeMode.Light,
                                onClick = { model.setThemePreference(AppThemeMode.Light) },
                                modifier = Modifier.weight(1f),
                            )
                        }
                    }
                }
            }

            item {
                AdaptiveContentColumn {
                    QuietSectionHeader(stringResource(R.string.settings_session_title))
                    Spacer(Modifier.height(6.dp))
                    QuietGroupCard {
                        Column(
                            modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
                            verticalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                QuietIconWell(icon = Icons.Rounded.TouchApp)
                                Text(
                                    text = stringResource(R.string.settings_input_mode),
                                    style = MaterialTheme.typography.bodyLarge,
                                    color = tokens.textPrimary,
                                )
                            }
                            EqualSegmentedControl(
                                options = listOf(
                                    TouchMode.Direct to stringResource(R.string.mode_direct),
                                    TouchMode.Trackpad to stringResource(R.string.mode_trackpad),
                                ),
                                selected = model.preferredTouchMode,
                                onSelect = { mode ->
                                    model.saveControllerPreferences(mode, model.audioEnabled, model.clipboardEnabled)
                                },
                            )
                        }
                        QuietDivider(insetStart = 62.dp)
                        QuietSwitchRow(
                            icon = Icons.AutoMirrored.Rounded.VolumeUp,
                            title = stringResource(R.string.settings_remote_audio),
                            checked = model.audioEnabled,
                            onCheckedChange = { audio ->
                                model.saveControllerPreferences(model.preferredTouchMode, audio, model.clipboardEnabled)
                            },
                        )
                        QuietDivider(insetStart = 62.dp)
                        QuietSwitchRow(
                            icon = Icons.Rounded.ContentPaste,
                            title = stringResource(R.string.settings_text_clipboard),
                            checked = model.clipboardEnabled,
                            onCheckedChange = { clip ->
                                model.saveControllerPreferences(model.preferredTouchMode, model.audioEnabled, clip)
                            },
                        )
                    }
                }
            }

            item {
                AdaptiveContentColumn {
                    QuietSectionHeader(stringResource(R.string.settings_discovery_title))
                    Spacer(Modifier.height(6.dp))
                    QuietGroupCard {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(12.dp),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            QuietFilterChip(
                                label = "Removent",
                                selected = model.discoverRemovent,
                                onClick = {
                                    model.setDiscoveryPreferences(!model.discoverRemovent, model.discoverVnc, model.discoverRdp)
                                },
                                modifier = Modifier.weight(1f),
                            )
                            QuietFilterChip(
                                label = "VNC",
                                selected = model.discoverVnc,
                                onClick = {
                                    model.setDiscoveryPreferences(model.discoverRemovent, !model.discoverVnc, model.discoverRdp)
                                },
                                modifier = Modifier.weight(1f),
                            )
                            QuietFilterChip(
                                label = "RDP",
                                selected = model.discoverRdp,
                                onClick = {
                                    model.setDiscoveryPreferences(model.discoverRemovent, model.discoverVnc, !model.discoverRdp)
                                },
                                modifier = Modifier.weight(1f),
                            )
                        }
                    }
                }
            }

            item {
                AdaptiveContentColumn {
                    QuietSectionHeader(stringResource(R.string.settings_about_title))
                    Spacer(Modifier.height(6.dp))
                    val privacyUrl = stringResource(R.string.settings_privacy_url)
                    val supportUrl = stringResource(R.string.settings_support_url)
                    QuietGroupCard {
                        QuietNavRow(
                            icon = Icons.Rounded.Policy,
                            title = stringResource(R.string.settings_privacy_policy),
                            trailing = {
                                Icon(
                                    Icons.AutoMirrored.Rounded.OpenInNew,
                                    contentDescription = null,
                                    tint = tokens.textSecondary,
                                    modifier = Modifier.size(18.dp),
                                )
                            },
                            onClick = { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(privacyUrl))) },
                        )
                        QuietDivider(insetStart = 62.dp)
                        QuietNavRow(
                            icon = Icons.AutoMirrored.Rounded.HelpOutline,
                            title = stringResource(R.string.settings_support),
                            trailing = {
                                Icon(
                                    Icons.AutoMirrored.Rounded.OpenInNew,
                                    contentDescription = null,
                                    tint = tokens.textSecondary,
                                    modifier = Modifier.size(18.dp),
                                )
                            },
                            onClick = { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(supportUrl))) },
                        )
                        QuietDivider(insetStart = 62.dp)
                        QuietNavRow(
                            icon = Icons.Rounded.Description,
                            title = stringResource(R.string.settings_licenses),
                            onClick = { showLicenses = true },
                        )
                    }
                    Spacer(Modifier.height(14.dp))
                    Text(
                        text = stringResource(R.string.settings_version_footer, BuildConfig.VERSION_NAME),
                        style = TabularStyle.copy(fontSize = 12.sp),
                        color = tokens.textSecondary,
                        textAlign = TextAlign.Center,
                        modifier = Modifier.fillMaxWidth().padding(bottom = 12.dp),
                    )
                }
            }
        }
    }

    if (showRenameDialog) {
        AlertDialog(
            onDismissRequest = { showRenameDialog = false },
            title = { Text(stringResource(R.string.settings_device_name)) },
            text = {
                OutlinedTextField(
                    value = renameDraft,
                    onValueChange = { renameDraft = it },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
            },
            dismissButton = {
                TextButton(onClick = { showRenameDialog = false }) {
                    Text(stringResource(R.string.action_cancel))
                }
            },
            confirmButton = {
                Button(
                    enabled = renameDraft.isNotBlank(),
                    onClick = {
                        model.host.updateDeviceName(renameDraft)
                        showRenameDialog = false
                    },
                ) {
                    Text(stringResource(R.string.action_save))
                }
            },
        )
    }

    if (showLicenses) {
        LicensesSheet(onDismiss = { showLicenses = false })
    }
}

@Composable
private fun ThemeTile(
    mode: AppThemeMode,
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val tokens = LocalQuietTokens.current
    val borderColor = if (selected) tokens.accent else tokens.border
    val labelColor = if (selected) tokens.textPrimary else tokens.textSecondary
    val tileBg = if (selected) tokens.primary.copy(alpha = if (tokens.isDark) 0.14f else 0.07f) else tokens.surface
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(8.dp),
        modifier = modifier
            .clip(RoundedCornerShape(12.dp))
            .background(tileBg, RoundedCornerShape(12.dp))
            .border(BorderStroke(1.5.dp, borderColor), RoundedCornerShape(12.dp))
            .clickable(onClick = onClick)
            .padding(8.dp),
    ) {
        ThemeSwatchGraphic(mode = mode)
        Text(
            text = label,
            style = MaterialTheme.typography.labelMedium.copy(
                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
            ),
            color = labelColor,
            maxLines = 1,
        )
    }
}

@Composable
private fun ThemeSwatchGraphic(mode: AppThemeMode) {
    val shape = RoundedCornerShape(8.dp)
    val tokens = LocalQuietTokens.current
    when (mode) {
        AppThemeMode.System -> {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(42.dp)
                    .clip(shape)
                    .border(BorderStroke(1.dp, tokens.border), shape),
            ) {
                MiniSwatchHalf(
                    bg = DarkQuietTokens.background,
                    card = DarkQuietTokens.groupBox,
                    accent = DarkQuietTokens.primary,
                    modifier = Modifier.weight(1f).fillMaxHeight(),
                )
                MiniSwatchHalf(
                    bg = LightQuietTokens.background,
                    card = LightQuietTokens.groupBox,
                    accent = LightQuietTokens.primary,
                    modifier = Modifier.weight(1f).fillMaxHeight(),
                )
            }
        }
        AppThemeMode.Dark -> MiniSwatchFull(
            bg = DarkQuietTokens.background,
            card = DarkQuietTokens.groupBox,
            accent = DarkQuietTokens.primary,
            border = DarkQuietTokens.border,
        )
        AppThemeMode.Light -> MiniSwatchFull(
            bg = LightQuietTokens.background,
            card = LightQuietTokens.groupBox,
            accent = LightQuietTokens.primary,
            border = LightQuietTokens.border,
        )
    }
}

@Composable
private fun MiniSwatchHalf(
    bg: Color,
    card: Color,
    accent: Color,
    modifier: Modifier = Modifier,
) {
    Column(
        modifier = modifier.background(bg).padding(6.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Box(modifier = Modifier.size(width = 16.dp, height = 5.dp).background(accent, CircleShape))
        Box(modifier = Modifier.fillMaxWidth().height(16.dp).background(card, RoundedCornerShape(4.dp)))
    }
}

@Composable
private fun MiniSwatchFull(
    bg: Color,
    card: Color,
    accent: Color,
    border: Color,
) {
    val shape = RoundedCornerShape(8.dp)
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .height(42.dp)
            .clip(shape)
            .background(bg, shape)
            .border(BorderStroke(1.dp, border), shape)
            .padding(6.dp),
        verticalArrangement = Arrangement.spacedBy(5.dp),
    ) {
        Row(
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(modifier = Modifier.size(6.dp).background(accent, CircleShape))
            Box(modifier = Modifier.width(22.dp).height(4.dp).background(card, CircleShape))
        }
        Box(modifier = Modifier.fillMaxWidth().height(16.dp).background(card, RoundedCornerShape(4.dp)))
    }
}

private fun formatShortFingerprint(fp: String): String {
    val clean = fp.trim()
    if (clean.isEmpty()) return "—"
    if (clean.length <= 16) return clean
    return "${clean.take(8)}…${clean.takeLast(6)}"
}
