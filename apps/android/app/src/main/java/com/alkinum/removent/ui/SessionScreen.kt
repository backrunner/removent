package com.alkinum.removent.ui

import android.view.accessibility.AccessibilityManager
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.displayCutoutPadding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.Sync
import androidx.compose.material.icons.rounded.WifiOff
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import com.alkinum.removent.R
import com.alkinum.removent.ui.theme.DarkQuietTokens
import com.alkinum.removent.ui.theme.SessionGlassSurface
import kotlinx.coroutines.delay

private enum class SessionPendingSheet { None, Clipboard, Gestures }

@Composable
fun SessionScreen(model: ControllerViewModel) {
    val context = LocalContext.current
    val density = LocalDensity.current
    val touchMode = model.effectiveTouchMode

    var keyboardVisible by remember { mutableStateOf(false) }
    var fnKeysVisible by remember { mutableStateOf(false) }
    var modifiers by remember { mutableIntStateOf(0) }
    var fitRequest by remember { mutableIntStateOf(0) }
    var statsVisible by remember { mutableStateOf(false) }
    var actionsOpen by remember { mutableStateOf(false) }
    var clipboardOpen by remember { mutableStateOf(false) }
    var gesturesOpen by remember { mutableStateOf(false) }
    var pendingSheet by remember { mutableStateOf(SessionPendingSheet.None) }
    var controlsVisible by remember { mutableStateOf(true) }
    var activityTick by remember { mutableIntStateOf(0) }
    var showDisconnectConfirm by remember { mutableStateOf(false) }

    val accessibilityMgr = remember { context.getSystemService(AccessibilityManager::class.java) }
    val touchExploration = accessibilityMgr?.isTouchExplorationEnabled == true
    val anySheetOpen = actionsOpen || clipboardOpen || gesturesOpen || showDisconnectConfirm
    val imeBottomPx = WindowInsets.ime.getBottom(density).toFloat()

    fun revealControls() {
        controlsVisible = true
        activityTick++
    }

    LaunchedEffect(model.ready) {
        if (!model.ready) {
            keyboardVisible = false
            fnKeysVisible = false
            modifiers = 0
            actionsOpen = false
            clipboardOpen = false
            gesturesOpen = false
            pendingSheet = SessionPendingSheet.None
            showDisconnectConfirm = false
        }
        revealControls()
    }

    LaunchedEffect(model.ready, activityTick, keyboardVisible, anySheetOpen, touchExploration) {
        if (model.ready && !keyboardVisible && !anySheetOpen && !touchExploration) {
            delay(4000L)
            controlsVisible = false
        }
    }

    BackHandler {
        when {
            !model.ready -> model.disconnect(dismiss = true)
            keyboardVisible -> keyboardVisible = false
            !controlsVisible -> revealControls()
            else -> showDisconnectConfirm = true
        }
    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(Color.Black),
    ) {
        RemoteCanvas(
            model = model,
            touchMode = touchMode,
            fitRequest = fitRequest,
            keyboardVisible = keyboardVisible,
            imeBottomInsetPx = imeBottomPx + with(density) { 80.dp.toPx() },
            onUserActivity = { if (controlsVisible) activityTick++ },
            modifier = Modifier.fillMaxSize(),
        )

        RemoteKeyboardBridge(
            visible = keyboardVisible && model.ready && !anySheetOpen,
            modifiers = modifiers,
            model = model,
        )

        if (!model.ready && !model.networkOverlay) {
            SessionAuthView(model = model)
        } else if (model.ready) {
            if (statsVisible || model.errorText != null) {
                SessionStatusCard(
                    model = model,
                    statsVisible = statsVisible,
                    modifier = Modifier
                        .align(Alignment.TopStart)
                        .statusBarsPadding()
                        .displayCutoutPadding()
                        .padding(start = 14.dp, top = 74.dp, end = 14.dp),
                )
            }

            AnimatedVisibility(
                visible = controlsVisible,
                enter = fadeIn(),
                exit = fadeOut(),
                modifier = Modifier.fillMaxSize(),
            ) {
                Column(
                    verticalArrangement = Arrangement.SpaceBetween,
                    horizontalAlignment = Alignment.CenterHorizontally,
                    modifier = Modifier
                        .fillMaxSize()
                        .statusBarsPadding()
                        .navigationBarsPadding()
                        .displayCutoutPadding()
                        .imePadding()
                        .padding(horizontal = 12.dp, vertical = 10.dp),
                ) {
                    if (!keyboardVisible) {
                        SessionTopHeader(
                            title = model.sessionTitle,
                            status = model.statusText,
                            onDisconnect = { model.disconnect(dismiss = true) },
                            onOpenActions = { actionsOpen = true },
                        )
                    } else {
                        Spacer(Modifier.height(1.dp))
                    }

                    Column(
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        if (model.isMobileHost && !keyboardVisible) {
                            MobileHostControlBar(model = model, onAction = ::revealControls)
                        }
                        if (fnKeysVisible) {
                            FunctionKeyStrip(
                                onKey = { code -> model.sendKey(code, modifiers, true); model.sendKey(code, 0, false); revealControls() },
                            )
                        }
                        BottomKeyBar(
                            keyboardVisible = keyboardVisible,
                            fnKeysVisible = fnKeysVisible,
                            modifiers = modifiers,
                            showActionsInBar = keyboardVisible,
                            onToggleKeyboard = { keyboardVisible = !keyboardVisible; revealControls() },
                            onToggleFnKeys = { fnKeysVisible = !fnKeysVisible; revealControls() },
                            onToggleModifier = { bit -> modifiers = modifiers xor bit; revealControls() },
                            onKey = { code -> model.sendKey(code, modifiers, true); model.sendKey(code, 0, false); revealControls() },
                            onOpenActions = { actionsOpen = true },
                        )
                    }
                }
            }

            if (!controlsVisible) {
                SessionGlassSurface(
                    shape = CircleShape,
                    modifier = Modifier
                        .align(Alignment.TopEnd)
                        .statusBarsPadding()
                        .displayCutoutPadding()
                        .padding(top = 10.dp, end = 12.dp),
                ) {
                    IconButton(
                        onClick = ::revealControls,
                        modifier = Modifier.size(44.dp),
                    ) {
                        Icon(
                            Icons.Rounded.MoreHoriz,
                            contentDescription = stringResource(R.string.session_show_controls),
                            tint = Color.White,
                        )
                    }
                }
            }
        }

        if (model.networkOverlay) {
            Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier
                    .fillMaxSize()
                    .background(DarkQuietTokens.scrim)
                    .padding(24.dp),
            ) {
                SessionGlassSurface(modifier = Modifier.widthIn(max = 380.dp).fillMaxWidth()) {
                    Column(
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                        modifier = Modifier.padding(24.dp),
                    ) {
                        Icon(
                            if (model.networkOffline) Icons.Rounded.WifiOff else Icons.Rounded.Sync,
                            contentDescription = null,
                            tint = Color.White,
                            modifier = Modifier.size(34.dp),
                        )
                        Text(
                            text = stringResource(
                                if (model.networkOffline) R.string.stage_network_offline else R.string.stage_reconnecting,
                            ),
                            style = MaterialTheme.typography.titleMedium,
                            color = Color.White,
                        )
                        Text(
                            text = stringResource(R.string.stage_network_offline_desc),
                            style = MaterialTheme.typography.bodyMedium,
                            color = DarkQuietTokens.textSecondary,
                            textAlign = TextAlign.Center,
                        )
                        Button(
                            onClick = { model.disconnect(dismiss = true) },
                            colors = ButtonDefaults.buttonColors(containerColor = DarkQuietTokens.danger),
                            shape = RoundedCornerShape(10.dp),
                        ) {
                            Text(stringResource(R.string.action_disconnect))
                        }
                    }
                }
            }
        }
    }

    if (actionsOpen) {
        SessionActionsSheet(
            model = model,
            touchMode = touchMode,
            statsVisible = statsVisible,
            onFitToScreen = { fitRequest++ },
            onToggleStats = { statsVisible = !statsVisible },
            onOpenGestures = { pendingSheet = SessionPendingSheet.Gestures; actionsOpen = false },
            onOpenClipboard = { pendingSheet = SessionPendingSheet.Clipboard; actionsOpen = false },
            onDismiss = {
                actionsOpen = false
                when (pendingSheet) {
                    SessionPendingSheet.Clipboard -> clipboardOpen = true
                    SessionPendingSheet.Gestures -> gesturesOpen = true
                    SessionPendingSheet.None -> {}
                }
                pendingSheet = SessionPendingSheet.None
                revealControls()
            },
        )
    }

    if (clipboardOpen) {
        ClipboardSheet(model = model, onDismiss = { clipboardOpen = false; revealControls() })
    }

    if (gesturesOpen) {
        TouchGesturesSheet(touchMode = touchMode, onDismiss = { gesturesOpen = false; revealControls() })
    }

    if (showDisconnectConfirm) {
        AlertDialog(
            onDismissRequest = { showDisconnectConfirm = false },
            title = { Text(stringResource(R.string.session_disconnect_confirm_title)) },
            text = { Text(stringResource(R.string.session_disconnect_confirm_msg, model.sessionTitle)) },
            dismissButton = {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (model.isMobileHost) {
                        TextButton(
                            onClick = {
                                showDisconnectConfirm = false
                                model.sendSystemAction(MobileSystemAction.Back)
                            },
                        ) {
                            Text(stringResource(R.string.session_send_remote_back))
                        }
                    }
                    TextButton(onClick = { showDisconnectConfirm = false }) {
                        Text(stringResource(R.string.action_cancel))
                    }
                }
            },
            confirmButton = {
                Button(
                    onClick = {
                        showDisconnectConfirm = false
                        model.disconnect(dismiss = true)
                    },
                    colors = ButtonDefaults.buttonColors(containerColor = DarkQuietTokens.danger),
                ) {
                    Text(stringResource(R.string.action_disconnect))
                }
            },
        )
    }
}
