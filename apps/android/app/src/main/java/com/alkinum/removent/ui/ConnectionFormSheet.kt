package com.alkinum.removent.ui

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
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.Visibility
import androidx.compose.material.icons.rounded.VisibilityOff
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import com.alkinum.removent.R
import com.alkinum.removent.ui.theme.AdaptiveContentColumn
import com.alkinum.removent.ui.theme.EqualSegmentedControl
import com.alkinum.removent.ui.theme.LocalQuietTokens
import com.alkinum.removent.ui.theme.QuietDivider
import com.alkinum.removent.ui.theme.QuietGroupCard
import com.alkinum.removent.ui.theme.QuietSectionHeader
import com.alkinum.removent.ui.theme.TabularStyle
import kotlinx.coroutines.launch

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ConnectionFormSheet(
    model: ControllerViewModel,
    initialDraft: ConnectionDraft,
    onDismiss: () -> Unit,
) {
    val tokens = LocalQuietTokens.current
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val scope = rememberCoroutineScope()
    var draft by remember(initialDraft) { mutableStateOf(initialDraft) }
    var nativeCreds by remember(initialDraft) { mutableStateOf<List<NativeCredentialItem>>(emptyList()) }
    var passwordVisible by remember { mutableStateOf(false) }
    var formError by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    val hostFocusRequester = remember { FocusRequester() }

    LaunchedEffect(initialDraft) {
        if (initialDraft.initialPairingFocus) {
            hostFocusRequester.requestFocus()
        }
        if (initialDraft.bookmarkId != null && initialDraft.protocol == ConnectionProtocol.Removent) {
            model.loadNativeCredentials(initialDraft)
                .onSuccess { nativeCreds = it }
                .onFailure { formError = it.message }
        }
    }

    val hasHost = draft.host.isNotBlank()
    val canSave = hasHost && !busy && !draft.isPairingCode

    fun submit(connect: Boolean) {
        scope.launch {
            busy = true
            formError = null
            if (nativeCreds.isNotEmpty()) {
                val credResult = model.saveNativeCredentials(draft, initialDraft, nativeCreds)
                if (credResult.isFailure) {
                    formError = credResult.exceptionOrNull()?.message
                    busy = false
                    return@launch
                }
            }
            val result = if (connect) model.connectDraft(draft) else model.saveDraft(draft).map {}
            busy = false
            result.onSuccess { onDismiss() }.onFailure { formError = it.message }
        }
    }

    ModalBottomSheet(
        onDismissRequest = { if (!busy) onDismiss() },
        sheetState = sheetState,
        containerColor = tokens.background,
        dragHandle = null,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .imePadding(),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 8.dp, vertical = 10.dp),
            ) {
                IconButton(enabled = !busy, onClick = onDismiss) {
                    Icon(Icons.Rounded.Close, contentDescription = stringResource(R.string.action_cancel))
                }
                Text(
                    text = stringResource(
                        when {
                            initialDraft.initialPairingFocus -> R.string.connections_quick_pair
                            draft.bookmarkId != null -> R.string.connections_edit
                            else -> R.string.connections_add
                        },
                    ),
                    style = MaterialTheme.typography.titleLarge,
                    color = tokens.textPrimary,
                    modifier = Modifier.weight(1f),
                )
                IconButton(enabled = canSave, onClick = { submit(connect = false) }) {
                    Icon(Icons.Rounded.Check, contentDescription = stringResource(R.string.action_save))
                }
            }

            Column(
                modifier = Modifier
                    .weight(1f, fill = false)
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 16.dp),
                verticalArrangement = Arrangement.spacedBy(16.dp),
            ) {
                AdaptiveContentColumn {
                    QuietSectionHeader(stringResource(R.string.form_section_computer))
                    Spacer(Modifier.height(6.dp))
                    QuietGroupCard {
                        Column(
                            modifier = Modifier.padding(14.dp),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            EqualSegmentedControl(
                                options = ConnectionProtocol.entries.map { it to it.title },
                                selected = draft.protocol,
                                enabled = draft.bookmarkId == null,
                                onSelect = { next ->
                                    if (next != draft.protocol) {
                                        draft = draft.copy(
                                            protocol = next,
                                            port = next.defaultPort.toString(),
                                            useRelay = false,
                                            relayEndpoint = "",
                                            relayServerName = "",
                                            verifyRelayCertificate = true,
                                            username = "",
                                            password = "",
                                            domain = "",
                                            acceptInvalidCert = false,
                                        )
                                    }
                                },
                            )
                            OutlinedTextField(
                                value = draft.name,
                                onValueChange = { draft = draft.copy(name = it) },
                                singleLine = true,
                                label = { Text(stringResource(R.string.form_name)) },
                                placeholder = { Text(stringResource(R.string.form_optional)) },
                                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next),
                                modifier = Modifier.fillMaxWidth(),
                            )
                            OutlinedTextField(
                                value = draft.host,
                                onValueChange = { draft = draft.copy(host = it) },
                                singleLine = true,
                                label = {
                                    Text(
                                        stringResource(
                                            when {
                                                draft.useRelay -> R.string.form_room_or_code
                                                draft.protocol == ConnectionProtocol.Removent -> R.string.form_address_or_code
                                                else -> R.string.form_address
                                            },
                                        ),
                                    )
                                },
                                placeholder = {
                                    Text(
                                        stringResource(
                                            when {
                                                draft.useRelay -> R.string.form_hint_room_or_code
                                                draft.protocol == ConnectionProtocol.Removent -> R.string.form_hint_ip_host_or_code
                                                else -> R.string.form_hint_ip_or_host
                                            },
                                        ),
                                    )
                                },
                                keyboardOptions = KeyboardOptions(
                                    capitalization = KeyboardCapitalization.None,
                                    autoCorrectEnabled = false,
                                    keyboardType = KeyboardType.Uri,
                                    imeAction = ImeAction.Next,
                                ),
                                modifier = Modifier.fillMaxWidth().focusRequester(hostFocusRequester),
                            )
                            if (!draft.useRelay && !draft.isPairingCode) {
                                OutlinedTextField(
                                    value = draft.port,
                                    onValueChange = { draft = draft.copy(port = it.filter(Char::isDigit).take(5)) },
                                    singleLine = true,
                                    textStyle = TabularStyle,
                                    label = { Text(stringResource(R.string.form_port)) },
                                    keyboardOptions = KeyboardOptions(
                                        keyboardType = KeyboardType.Number,
                                        imeAction = ImeAction.Next,
                                    ),
                                    modifier = Modifier.fillMaxWidth(),
                                )
                            }
                        }
                    }
                }

                if (draft.protocol == ConnectionProtocol.Removent) {
                    AdaptiveContentColumn {
                        QuietSectionHeader(stringResource(R.string.form_quality_ceiling))
                        Spacer(Modifier.height(6.dp))
                        QuietGroupCard {
                            Column(modifier = Modifier.padding(14.dp)) {
                                EqualSegmentedControl(
                                    options = listOf(
                                        VideoQuality.Low to stringResource(R.string.quality_low),
                                        VideoQuality.Standard to stringResource(R.string.quality_standard),
                                        VideoQuality.High to stringResource(R.string.quality_high),
                                        VideoQuality.Ultra to stringResource(R.string.quality_ultra),
                                    ),
                                    selected = draft.videoQuality,
                                    onSelect = { draft = draft.copy(videoQuality = it) },
                                )
                            }
                        }
                    }

                    AdaptiveContentColumn {
                        QuietSectionHeader(stringResource(R.string.form_section_relay))
                        Spacer(Modifier.height(6.dp))
                        QuietGroupCard {
                            Column(
                                modifier = Modifier.padding(14.dp),
                                verticalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                SwitchRow(
                                    title = stringResource(R.string.form_use_relay),
                                    checked = draft.useRelay,
                                    onCheckedChange = { draft = draft.copy(useRelay = it) },
                                )
                                if (draft.useRelay) {
                                    OutlinedTextField(
                                        value = draft.relayEndpoint,
                                        onValueChange = { draft = draft.copy(relayEndpoint = it) },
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
                                        selected = draft.relayTransport,
                                        onSelect = { draft = draft.copy(relayTransport = it) },
                                    )
                                    OutlinedTextField(
                                        value = draft.relayServerName,
                                        onValueChange = { draft = draft.copy(relayServerName = it) },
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
                                        checked = draft.verifyRelayCertificate,
                                        onCheckedChange = { draft = draft.copy(verifyRelayCertificate = it) },
                                    )
                                    if (!draft.verifyRelayCertificate) {
                                        Text(
                                            text = stringResource(R.string.form_relay_unverified_note),
                                            style = MaterialTheme.typography.bodySmall,
                                            color = tokens.warning,
                                        )
                                    }
                                }
                            }
                        }
                    }
                }

                if (draft.protocol != ConnectionProtocol.Removent || draft.useRelay) {
                    AdaptiveContentColumn {
                        QuietSectionHeader(stringResource(R.string.form_section_auth))
                        Spacer(Modifier.height(6.dp))
                        QuietGroupCard {
                            Column(
                                modifier = Modifier.padding(14.dp),
                                verticalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                if (draft.protocol != ConnectionProtocol.Removent) {
                                    OutlinedTextField(
                                        value = draft.username,
                                        onValueChange = { draft = draft.copy(username = it) },
                                        singleLine = true,
                                        label = { Text(stringResource(R.string.form_username)) },
                                        placeholder = if (draft.protocol == ConnectionProtocol.Vnc) {
                                            { Text(stringResource(R.string.form_username_vnc_hint)) }
                                        } else {
                                            null
                                        },
                                        keyboardOptions = KeyboardOptions(
                                            capitalization = KeyboardCapitalization.None,
                                            autoCorrectEnabled = false,
                                        ),
                                        modifier = Modifier.fillMaxWidth(),
                                    )
                                }
                                if (draft.hasSavedPassword) {
                                    SwitchRow(
                                        title = stringResource(R.string.form_change_saved_password),
                                        checked = draft.replaceSavedPassword,
                                        onCheckedChange = { draft = draft.copy(replaceSavedPassword = it) },
                                    )
                                }
                                if (!draft.hasSavedPassword || draft.replaceSavedPassword) {
                                    OutlinedTextField(
                                        value = draft.password,
                                        onValueChange = { draft = draft.copy(password = it) },
                                        singleLine = true,
                                        visualTransformation = if (passwordVisible) VisualTransformation.None else PasswordVisualTransformation(),
                                        trailingIcon = {
                                            IconButton(onClick = { passwordVisible = !passwordVisible }) {
                                                Icon(
                                                    if (passwordVisible) Icons.Rounded.VisibilityOff else Icons.Rounded.Visibility,
                                                    contentDescription = stringResource(
                                                        if (passwordVisible) R.string.action_hide else R.string.action_show,
                                                    ),
                                                )
                                            }
                                        },
                                        label = {
                                            Text(
                                                stringResource(
                                                    if (draft.useRelay) R.string.form_relay_password else R.string.form_password,
                                                ),
                                            )
                                        },
                                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                                        modifier = Modifier.fillMaxWidth(),
                                    )
                                }
                                if (draft.protocol == ConnectionProtocol.Rdp) {
                                    OutlinedTextField(
                                        value = draft.domain,
                                        onValueChange = { draft = draft.copy(domain = it) },
                                        singleLine = true,
                                        label = { Text(stringResource(R.string.form_domain)) },
                                        placeholder = { Text(stringResource(R.string.form_optional)) },
                                        keyboardOptions = KeyboardOptions(
                                            capitalization = KeyboardCapitalization.None,
                                            autoCorrectEnabled = false,
                                        ),
                                        modifier = Modifier.fillMaxWidth(),
                                    )
                                    SwitchRow(
                                        title = stringResource(R.string.form_allow_untrusted_cert),
                                        checked = draft.acceptInvalidCert,
                                        onCheckedChange = { draft = draft.copy(acceptInvalidCert = it) },
                                    )
                                }
                                Text(
                                    text = stringResource(
                                        when {
                                            draft.hasSavedPassword && !draft.replaceSavedPassword -> R.string.form_saved_password_kept_note
                                            draft.useRelay -> R.string.form_relay_token_note
                                            else -> R.string.form_keystore_saved_note
                                        },
                                    ),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = tokens.textSecondary,
                                )
                            }
                        }
                    }
                }

                nativeCreds.forEachIndexed { idx, cred ->
                    AdaptiveContentColumn {
                        QuietSectionHeader(
                            stringResource(
                                if (cred.mode == "system_account") R.string.auth_title_system_account
                                else R.string.auth_title_password,
                            ),
                        )
                        Spacer(Modifier.height(6.dp))
                        QuietGroupCard {
                            Column(
                                modifier = Modifier.padding(14.dp),
                                verticalArrangement = Arrangement.spacedBy(10.dp),
                            ) {
                                SwitchRow(
                                    title = stringResource(R.string.form_native_store_keystore),
                                    checked = cred.remember,
                                    onCheckedChange = { next ->
                                        nativeCreds = nativeCreds.toMutableList().also { it[idx] = cred.copy(remember = next) }
                                    },
                                )
                                if (cred.remember) {
                                    if (cred.mode == "system_account") {
                                        OutlinedTextField(
                                            value = cred.username,
                                            onValueChange = { next ->
                                                nativeCreds = nativeCreds.toMutableList().also { it[idx] = cred.copy(username = next) }
                                            },
                                            singleLine = true,
                                            label = { Text(stringResource(R.string.auth_field_system_username)) },
                                            modifier = Modifier.fillMaxWidth(),
                                        )
                                    }
                                    OutlinedTextField(
                                        value = cred.password,
                                        onValueChange = { next ->
                                            nativeCreds = nativeCreds.toMutableList().also { it[idx] = cred.copy(password = next) }
                                        },
                                        singleLine = true,
                                        visualTransformation = PasswordVisualTransformation(),
                                        label = {
                                            Text(
                                                stringResource(
                                                    if (cred.mode == "system_account") R.string.auth_field_login_password
                                                    else R.string.auth_field_access_password,
                                                ),
                                            )
                                        },
                                        modifier = Modifier.fillMaxWidth(),
                                    )
                                }
                                Text(
                                    text = stringResource(R.string.form_native_changes_note),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = tokens.textSecondary,
                                )
                            }
                        }
                    }
                }

                if (draft.bookmarkId == null) {
                    AdaptiveContentColumn {
                        QuietGroupCard {
                            Column(modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp)) {
                                if (draft.isPairingCode) {
                                    SwitchRow(
                                        title = stringResource(R.string.form_remember_computer),
                                        checked = draft.rememberAfterPairing,
                                        onCheckedChange = { draft = draft.copy(rememberAfterPairing = it) },
                                    )
                                } else {
                                    SwitchRow(
                                        title = stringResource(R.string.form_save_connection),
                                        checked = draft.saveConnection,
                                        onCheckedChange = { draft = draft.copy(saveConnection = it) },
                                    )
                                }
                            }
                        }
                    }
                }
                Spacer(Modifier.height(8.dp))
            }

            QuietDivider(insetStart = 0.dp)
            Surface(color = tokens.groupBox) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 16.dp, vertical = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    formError?.let { err ->
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Icon(Icons.Rounded.ErrorOutline, contentDescription = null, tint = tokens.danger)
                            Text(err, style = MaterialTheme.typography.bodySmall, color = tokens.danger)
                        }
                    }
                    Button(
                        enabled = hasHost && !busy,
                        onClick = { submit(connect = true) },
                        shape = RoundedCornerShape(10.dp),
                        modifier = Modifier.fillMaxWidth().defaultMinSize(minHeight = 48.dp),
                    ) {
                        Text(stringResource(R.string.action_connect))
                    }
                }
            }
        }
    }
}

@Composable
fun SwitchRow(
    title: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
    subtitle: String? = null,
) {
    val tokens = LocalQuietTokens.current
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        modifier = Modifier
            .fillMaxWidth()
            .defaultMinSize(minHeight = 48.dp),
    ) {
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = MaterialTheme.typography.bodyLarge, color = tokens.textPrimary)
            if (subtitle != null) {
                Text(subtitle, style = MaterialTheme.typography.bodySmall, color = tokens.textSecondary)
            }
        }
        Switch(
            checked = checked,
            onCheckedChange = onCheckedChange,
            colors = androidx.compose.material3.SwitchDefaults.colors(
                checkedThumbColor = androidx.compose.ui.graphics.Color.White,
                checkedTrackColor = tokens.primary,
                checkedBorderColor = androidx.compose.ui.graphics.Color.Transparent,
                uncheckedThumbColor = tokens.textSecondary,
                uncheckedTrackColor = tokens.surface,
                uncheckedBorderColor = tokens.border,
            ),
        )
    }
}
