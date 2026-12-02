package com.alkinum.removent.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.VerifiedUser
import androidx.compose.material.icons.rounded.Visibility
import androidx.compose.material.icons.rounded.VisibilityOff
import androidx.compose.material.icons.rounded.WifiOff
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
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
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.alkinum.removent.R
import com.alkinum.removent.ui.theme.DarkQuietTokens
import com.alkinum.removent.ui.theme.QuietGroupCard
import com.alkinum.removent.ui.theme.TabularStyle
import kotlinx.coroutines.delay

@Composable
fun SessionAuthView(model: ControllerViewModel) {
    val tokens = DarkQuietTokens
    var pinInput by remember(model.needsPin, model.authenticationMode) { mutableStateOf("") }
    var usernameInput by remember(model.needsPin, model.authenticationMode) { mutableStateOf("") }
    var rememberCreds by remember(model.needsPin, model.authenticationMode) { mutableStateOf(false) }
    var passwordVisible by remember(model.needsPin, model.authenticationMode) { mutableStateOf(false) }

    val usernameFocus = remember { FocusRequester() }
    val primaryFocus = remember { FocusRequester() }

    LaunchedEffect(model.needsPin, model.authenticationMode) {
        if (model.needsPin) {
            if (model.authenticationMode == "system_account") {
                usernameFocus.requestFocus()
            } else {
                primaryFocus.requestFocus()
            }
        }
    }

    var presentedCert by remember { mutableStateOf<CertificatePromptState?>(null) }
    LaunchedEffect(model.certificatePrompt?.id) {
        val next = model.certificatePrompt
        presentedCert = null
        if (next != null) {
            delay(350L)
            if (model.certificatePrompt?.id == next.id) {
                presentedCert = next
            }
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(tokens.background)
            .systemBarsPadding()
            .imePadding(),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp, vertical = 8.dp),
        ) {
            IconButton(onClick = { model.disconnect(dismiss = true) }) {
                Icon(
                    Icons.Rounded.Close,
                    contentDescription = stringResource(R.string.action_disconnect),
                    tint = tokens.textPrimary,
                )
            }
            Column(modifier = Modifier.weight(1f).padding(horizontal = 8.dp)) {
                Text(model.sessionTitle, style = MaterialTheme.typography.titleMedium, color = tokens.textPrimary, maxLines = 1)
                Text(model.statusText, style = MaterialTheme.typography.bodySmall, color = tokens.textSecondary, maxLines = 1)
            }
        }

        Box(
            contentAlignment = Alignment.Center,
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(24.dp),
        ) {
            Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(16.dp),
                modifier = Modifier.widthIn(max = 420.dp).fillMaxWidth(),
            ) {
                when {
                    model.needsPin -> {
                        Icon(Icons.Rounded.Lock, contentDescription = null, tint = tokens.accent, modifier = Modifier.size(36.dp))
                        Text(
                            text = stringResource(
                                when (model.authenticationMode) {
                                    "system_account" -> R.string.auth_title_system_account
                                    "password" -> R.string.auth_title_password
                                    "otp" -> R.string.auth_title_otp
                                    else -> R.string.auth_title_pairing
                                },
                            ),
                            style = MaterialTheme.typography.titleLarge,
                            color = tokens.textPrimary,
                        )
                        Text(
                            text = model.statusText,
                            style = MaterialTheme.typography.bodyMedium,
                            color = tokens.textSecondary,
                            textAlign = TextAlign.Center,
                        )
                        QuietGroupCard {
                            Column(
                                modifier = Modifier.padding(16.dp),
                                verticalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                when (model.authenticationMode) {
                                    "system_account" -> {
                                        OutlinedTextField(
                                            value = usernameInput,
                                            onValueChange = { usernameInput = it },
                                            singleLine = true,
                                            label = { Text(stringResource(R.string.auth_field_system_username)) },
                                            keyboardOptions = KeyboardOptions(
                                                capitalization = KeyboardCapitalization.None,
                                                autoCorrectEnabled = false,
                                                imeAction = ImeAction.Next,
                                            ),
                                            keyboardActions = KeyboardActions(onNext = { primaryFocus.requestFocus() }),
                                            modifier = Modifier.fillMaxWidth().focusRequester(usernameFocus),
                                        )
                                        OutlinedTextField(
                                            value = pinInput,
                                            onValueChange = { pinInput = it },
                                            singleLine = true,
                                            visualTransformation = if (passwordVisible) VisualTransformation.None else PasswordVisualTransformation(),
                                            trailingIcon = {
                                                IconButton(onClick = { passwordVisible = !passwordVisible }) {
                                                    Icon(if (passwordVisible) Icons.Rounded.VisibilityOff else Icons.Rounded.Visibility, contentDescription = null)
                                                }
                                            },
                                            label = { Text(stringResource(R.string.auth_field_login_password)) },
                                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, imeAction = ImeAction.Done),
                                            modifier = Modifier.fillMaxWidth().focusRequester(primaryFocus),
                                        )
                                    }
                                    "password" -> {
                                        OutlinedTextField(
                                            value = pinInput,
                                            onValueChange = { pinInput = it },
                                            singleLine = true,
                                            visualTransformation = if (passwordVisible) VisualTransformation.None else PasswordVisualTransformation(),
                                            trailingIcon = {
                                                IconButton(onClick = { passwordVisible = !passwordVisible }) {
                                                    Icon(if (passwordVisible) Icons.Rounded.VisibilityOff else Icons.Rounded.Visibility, contentDescription = null)
                                                }
                                            },
                                            label = { Text(stringResource(R.string.auth_field_access_password)) },
                                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, imeAction = ImeAction.Done),
                                            modifier = Modifier.fillMaxWidth().focusRequester(primaryFocus),
                                        )
                                    }
                                    else -> {
                                        val isOtp = model.authenticationMode == "otp"
                                        OutlinedTextField(
                                            value = pinInput,
                                            onValueChange = { pinInput = it.filter { c -> c in '0'..'9' }.take(6) },
                                            singleLine = true,
                                            textStyle = TabularStyle.copy(fontSize = 24.sp, textAlign = TextAlign.Center, color = tokens.textPrimary),
                                            label = { Text(stringResource(if (isOtp) R.string.auth_field_otp else R.string.auth_field_pin)) },
                                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number, imeAction = ImeAction.Done),
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .focusRequester(primaryFocus),
                                        )
                                        if (isOtp) {
                                            Text(
                                                text = stringResource(R.string.auth_otp_autofill_hint),
                                                style = MaterialTheme.typography.bodySmall,
                                                color = tokens.textSecondary,
                                                textAlign = TextAlign.Center,
                                            )
                                        }
                                    }
                                }
                                if (model.authenticationMode == "system_account" || model.authenticationMode == "password") {
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                                        modifier = Modifier.fillMaxWidth(),
                                    ) {
                                        Text(
                                            text = stringResource(R.string.auth_remember_keystore),
                                            style = MaterialTheme.typography.bodyMedium,
                                            color = tokens.textPrimary,
                                            modifier = Modifier.weight(1f),
                                        )
                                        Switch(checked = rememberCreds, onCheckedChange = { rememberCreds = it })
                                    }
                                }
                                val submitEnabled = when (model.authenticationMode) {
                                    "system_account" -> usernameInput.trim().isNotEmpty() && pinInput.isNotEmpty()
                                    "password" -> pinInput.isNotEmpty()
                                    else -> pinInput.length == 6
                                }
                                Button(
                                    enabled = submitEnabled,
                                    onClick = {
                                        if (model.authenticationMode == "system_account") {
                                            model.submitSystemAccount(usernameInput, pinInput, rememberCreds)
                                        } else {
                                            model.submitPin(pinInput, rememberCreds)
                                        }
                                        pinInput = ""
                                        usernameInput = ""
                                        rememberCreds = false
                                    },
                                    shape = RoundedCornerShape(10.dp),
                                    modifier = Modifier.fillMaxWidth().defaultMinSize(minHeight = 48.dp),
                                ) {
                                    Text(stringResource(R.string.action_connect))
                                }
                            }
                        }
                    }
                    model.certificatePrompt != null -> {
                        Icon(Icons.Rounded.VerifiedUser, contentDescription = null, tint = tokens.accent, modifier = Modifier.size(36.dp))
                        Text(model.statusText, style = MaterialTheme.typography.titleMedium, color = tokens.textPrimary, textAlign = TextAlign.Center)
                    }
                    model.isConnecting -> {
                        CircularProgressIndicator(color = tokens.accent)
                        Text(model.statusText, style = MaterialTheme.typography.titleMedium, color = tokens.textPrimary, textAlign = TextAlign.Center)
                    }
                    else -> {
                        Icon(Icons.Rounded.WifiOff, contentDescription = null, tint = tokens.textSecondary, modifier = Modifier.size(36.dp))
                        Text(model.statusText, style = MaterialTheme.typography.titleMedium, color = tokens.textPrimary, textAlign = TextAlign.Center)
                        Button(
                            onClick = { model.retrySession() },
                            shape = RoundedCornerShape(10.dp),
                            modifier = Modifier.fillMaxWidth().defaultMinSize(minHeight = 48.dp),
                        ) {
                            Icon(Icons.Rounded.Refresh, contentDescription = null)
                            Spacer(Modifier.width(8.dp))
                            Text(stringResource(R.string.action_reconnect))
                        }
                    }
                }

                model.errorText?.let { err ->
                    Row(
                        verticalAlignment = Alignment.Top,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(Icons.Rounded.ErrorOutline, contentDescription = null, tint = tokens.danger)
                        SelectionContainer {
                            Text(err, style = MaterialTheme.typography.bodySmall, color = tokens.danger)
                        }
                    }
                }
            }
        }
    }

    presentedCert?.let { prompt ->
        AlertDialog(
            onDismissRequest = { model.confirmCertificate(false, prompt.id) },
            title = {
                Text(stringResource(if (prompt.relay) R.string.trust_relay_title else R.string.trust_computer_title))
            },
            text = {
                Text("${prompt.destination}\n\n${stringResource(R.string.trust_message)}")
            },
            dismissButton = {
                TextButton(onClick = { model.confirmCertificate(false, prompt.id) }) {
                    Text(stringResource(R.string.action_cancel))
                }
            },
            confirmButton = {
                Button(onClick = { model.confirmCertificate(true, prompt.id) }) {
                    Text(stringResource(R.string.trust_action))
                }
            },
        )
    }
}
