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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import com.alkinum.removent.R
import com.alkinum.removent.ui.theme.AdaptiveContentColumn
import com.alkinum.removent.ui.theme.LocalQuietTokens
import com.alkinum.removent.ui.theme.QuietGroupCard
import com.alkinum.removent.ui.theme.TabularStyle

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun WakeOnLanSheet(
    model: ControllerViewModel,
    bookmark: Bookmark?,
    discovered: DiscoveredHost?,
    onDismiss: () -> Unit,
) {
    val tokens = LocalQuietTokens.current
    val initial = bookmark?.wakeOnLan
    var mac by remember { mutableStateOf(initial?.macAddress ?: "") }
    var destination by remember { mutableStateOf(initial?.destination ?: "255.255.255.255") }
    var port by remember { mutableStateOf((initial?.port ?: 9).toString()) }
    var errorText by remember { mutableStateOf<String?>(null) }
    var statusNotice by remember { mutableStateOf<String?>(null) }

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
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(
                    text = stringResource(R.string.wol_title),
                    style = MaterialTheme.typography.titleLarge,
                    color = tokens.textPrimary,
                )
                Text(
                    text = bookmark?.displayTitle ?: discovered?.name.orEmpty(),
                    style = MaterialTheme.typography.bodyMedium,
                    color = tokens.textSecondary,
                )

                QuietGroupCard {
                    Column(
                        modifier = Modifier.padding(14.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        OutlinedTextField(
                            value = mac,
                            onValueChange = { mac = it },
                            singleLine = true,
                            textStyle = TabularStyle,
                            label = { Text(stringResource(R.string.wol_mac)) },
                            placeholder = { Text(stringResource(R.string.wol_mac_hint), style = TabularStyle) },
                            keyboardOptions = KeyboardOptions(
                                capitalization = KeyboardCapitalization.None,
                                autoCorrectEnabled = false,
                            ),
                            modifier = Modifier.fillMaxWidth(),
                        )
                        OutlinedTextField(
                            value = destination,
                            onValueChange = { destination = it },
                            singleLine = true,
                            textStyle = TabularStyle,
                            label = { Text(stringResource(R.string.wol_dest)) },
                            placeholder = { Text(stringResource(R.string.wol_dest_hint), style = TabularStyle) },
                            keyboardOptions = KeyboardOptions(
                                capitalization = KeyboardCapitalization.None,
                                autoCorrectEnabled = false,
                                keyboardType = KeyboardType.Uri,
                            ),
                            modifier = Modifier.fillMaxWidth(),
                        )
                        OutlinedTextField(
                            value = port,
                            onValueChange = { port = it.filter(Char::isDigit).take(5) },
                            singleLine = true,
                            textStyle = TabularStyle,
                            label = { Text(stringResource(R.string.wol_port)) },
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }

                errorText?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = tokens.danger) }
                statusNotice?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = tokens.success) }

                Row(
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    val sentMsg = stringResource(R.string.wol_sent_notice)
                    OutlinedButton(
                        enabled = mac.isNotBlank(),
                        onClick = {
                            errorText = null
                            statusNotice = null
                            model.sendWakeOnLanRaw(mac, destination, port)
                                .onSuccess { statusNotice = sentMsg }
                                .onFailure { errorText = it.message }
                        },
                        shape = RoundedCornerShape(10.dp),
                        modifier = Modifier.weight(1f).defaultMinSize(minHeight = 46.dp),
                    ) {
                        Text(stringResource(R.string.wol_send))
                    }
                    Button(
                        enabled = mac.isNotBlank(),
                        onClick = {
                            errorText = null
                            model.configureWakeOnLan(bookmark?.id, discovered, mac, destination, port)
                                .onSuccess { onDismiss() }
                                .onFailure { errorText = it.message }
                        },
                        shape = RoundedCornerShape(10.dp),
                        modifier = Modifier.weight(1f).defaultMinSize(minHeight = 46.dp),
                    ) {
                        Text(stringResource(R.string.action_save))
                    }
                }

                if (bookmark != null && initial != null) {
                    TextButton(
                        onClick = {
                            model.configureWakeOnLan(bookmark.id, null, "", "", "")
                                .onSuccess { onDismiss() }
                                .onFailure { errorText = it.message }
                        },
                        colors = ButtonDefaults.textButtonColors(contentColor = tokens.danger),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(stringResource(R.string.wol_clear))
                    }
                }
                Spacer(Modifier.height(12.dp))
            }
        }
    }
}
