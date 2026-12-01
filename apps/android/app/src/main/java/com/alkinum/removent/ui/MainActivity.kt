package com.alkinum.removent.ui

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.res.stringResource
import androidx.core.content.ContextCompat
import com.alkinum.removent.R
import com.alkinum.removent.host.RemoventHostService
import com.alkinum.removent.host.ShizukuDispatcher
import com.alkinum.removent.ui.theme.RemoventTheme

class MainActivity : ComponentActivity() {
    private val model: ControllerViewModel by viewModels()

    private val projectionLauncher = registerForActivityResult(
        ActivityResultContracts.StartActivityForResult(),
    ) { res ->
        val data = res.data
        if (res.resultCode == Activity.RESULT_OK && data != null) {
            val intent = Intent(this, RemoventHostService::class.java).apply {
                action = RemoventHostService.ACTION_START
                putExtra(RemoventHostService.EXTRA_RESULT_CODE, res.resultCode)
                putExtra(RemoventHostService.EXTRA_RESULT_DATA, data)
                putExtra(RemoventHostService.EXTRA_HOST_CONFIG, model.buildHostConfigJson())
            }
            ContextCompat.startForegroundService(this, intent)
        }
    }

    private val permissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions(),
    ) {
        launchScreenCapturePrompt()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        handleIncomingUri(intent)
        setContent {
            var showConnectionSheet by remember { mutableStateOf(false) }
            var editingBookmark by remember { mutableStateOf<Bookmark?>(null) }
            var showSettings by remember { mutableStateOf(false) }

            RemoventTheme {
                if (model.presentingSession) {
                    SessionScreen(model = model)
                } else {
                    HomeScreen(
                        model = model,
                        onAddConnection = { editingBookmark = null; showConnectionSheet = true },
                        onEditBookmark = { bm -> editingBookmark = bm; showConnectionSheet = true },
                        onOpenSettings = { showSettings = true },
                        onRequestShare = { requestPermissionsAndShare() },
                        onOpenAccessibilitySettings = {
                            startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS))
                        },
                        onOpenImeSettings = {
                            startActivity(Intent(Settings.ACTION_INPUT_METHOD_SETTINGS))
                        },
                        onRequestShizuku = { ShizukuDispatcher.requestPermission() },
                    )
                }

                if (showConnectionSheet) {
                    ConnectionSheet(
                        editing = editingBookmark,
                        onDismiss = { showConnectionSheet = false },
                        onSave = { name, protocol, host, port, username, password, quality, connect ->
                            model.saveAndConnect(
                                name = name,
                                protocol = protocol,
                                host = host,
                                port = port,
                                username = username,
                                password = password,
                                quality = quality,
                                existingId = editingBookmark?.id,
                                connectImmediately = connect,
                            )
                            showConnectionSheet = false
                        },
                    )
                }

                if (showSettings) {
                    SettingsSheet(
                        model = model,
                        onDismiss = { showSettings = false },
                    )
                }

                model.pendingAdmission?.let { req ->
                    AlertDialog(
                        onDismissRequest = { req.onDecision(false) },
                        title = { Text("Allow remote connection") },
                        text = { Text("${req.peerName} (${req.fp16})") },
                        confirmButton = {
                            Button(onClick = { req.onDecision(true) }) {
                                Text(stringResource(R.string.action_allow))
                            }
                        },
                        dismissButton = {
                            TextButton(onClick = { req.onDecision(false) }) {
                                Text(stringResource(R.string.action_deny))
                            }
                        },
                    )
                }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        model.refreshPermissions()
        model.refreshHostState()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleIncomingUri(intent)
    }

    private fun handleIncomingUri(intent: Intent?) {
        val uri = intent?.data ?: return
        if (uri.scheme != "removent") return
        val host = uri.host?.takeIf { it.isNotBlank() } ?: uri.path?.trimStart('/') ?: return
        val port = uri.port.takeIf { it > 0 } ?: 48688
        model.connectPairingOrDirect(host, port, "removent", host)
    }

    private fun requestPermissionsAndShare() {
        val missing = ArrayList<String>()
        if (ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            missing.add(Manifest.permission.RECORD_AUDIO)
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            missing.add(Manifest.permission.POST_NOTIFICATIONS)
        }
        if (missing.isNotEmpty()) {
            permissionLauncher.launch(missing.toTypedArray())
        } else {
            launchScreenCapturePrompt()
        }
    }

    private fun launchScreenCapturePrompt() {
        val mgr = getSystemService(MediaProjectionManager::class.java) ?: return
        projectionLauncher.launch(mgr.createScreenCaptureIntent())
    }
}
