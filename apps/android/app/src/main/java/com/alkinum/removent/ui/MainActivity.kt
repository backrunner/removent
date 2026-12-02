package com.alkinum.removent.ui

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Devices
import androidx.compose.material.icons.rounded.PhoneAndroid
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationRail
import androidx.compose.material3.NavigationRailItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.core.content.ContextCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import com.alkinum.removent.R
import com.alkinum.removent.host.RemoventHostService
import com.alkinum.removent.host.ShizukuDispatcher
import com.alkinum.removent.ui.theme.CapsuleTone
import com.alkinum.removent.ui.theme.LocalQuietTokens
import com.alkinum.removent.ui.theme.QuietGroupCard
import com.alkinum.removent.ui.theme.RemoventTheme
import com.alkinum.removent.ui.theme.StatusCapsule
import com.alkinum.removent.ui.theme.TabularStyle
import com.alkinum.removent.ui.theme.resolveIsDarkTheme
import kotlinx.coroutines.delay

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
                putExtra(
                    RemoventHostService.EXTRA_HOST_CONFIG,
                    model.host.buildConfigJson(model.audioEnabled, model.clipboardEnabled),
                )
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
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        handleIncomingIntent(intent)

        setContent {
            var connectionDraft by remember { mutableStateOf<ConnectionDraft?>(null) }
            var wolBookmark by remember { mutableStateOf<Bookmark?>(null) }
            var wolDiscovered by remember { mutableStateOf<DiscoveredHost?>(null) }
            val showWol = wolBookmark != null || wolDiscovered != null

            RemoventTheme(themeMode = model.themeMode) {
                val isDark = resolveIsDarkTheme(model.themeMode)
                val immersive = model.presentingSession && model.ready

                SideEffect {
                    val controller = WindowCompat.getInsetsController(window, window.decorView)
                    val darkSystemChrome = isDark || model.presentingSession
                    controller.isAppearanceLightStatusBars = !darkSystemChrome
                    controller.isAppearanceLightNavigationBars = !darkSystemChrome
                    controller.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                    if (immersive) {
                        controller.hide(WindowInsetsCompat.Type.systemBars())
                        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                    } else {
                        controller.show(WindowInsetsCompat.Type.systemBars())
                        window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                    }
                }

                if (model.presentingSession) {
                    SessionScreen(model = model)
                } else {
                    MainShell(
                        model = model,
                        onAddConnection = { connectionDraft = ConnectionDraft() },
                        onQuickPair = { connectionDraft = ConnectionDraft(initialPairingFocus = true) },
                        onEditBookmark = { bm -> connectionDraft = ConnectionDraft.fromBookmark(bm) },
                        onOpenDiscovered = { d -> connectionDraft = ConnectionDraft.fromDiscovered(d) },
                        onConfigureWakeBookmark = { bm -> wolBookmark = bm; wolDiscovered = null },
                        onConfigureWakeDiscovered = { d -> wolDiscovered = d; wolBookmark = null },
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

                connectionDraft?.let { draft ->
                    ConnectionFormSheet(
                        model = model,
                        initialDraft = draft,
                        onDismiss = { connectionDraft = null },
                    )
                }

                if (showWol) {
                    WakeOnLanSheet(
                        model = model,
                        bookmark = wolBookmark,
                        discovered = wolDiscovered,
                        onDismiss = { wolBookmark = null; wolDiscovered = null },
                    )
                }

                model.host.pendingAdmission?.let { req ->
                    AdmissionDialog(request = req)
                }
            }
        }
    }

    override fun onStart() {
        super.onStart()
        model.onAppForeground()
    }

    override fun onStop() {
        if (!isChangingConfigurations) {
            model.onAppBackground()
        }
        super.onStop()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleIncomingIntent(intent)
    }

    private fun handleIncomingIntent(intent: Intent?) {
        intent ?: return
        if (intent.action == ACTION_QUICK_SHARE) {
            model.activeTab = AppTab.ThisDevice
            requestPermissionsAndShare()
            return
        }
        if (intent.hasExtra(EXTRA_OPEN_TAB)) {
            val idx = intent.getIntExtra(EXTRA_OPEN_TAB, 0)
            model.activeTab = AppTab.entries.getOrElse(idx) { AppTab.Connections }
        }
        val uri = intent.data ?: return
        if (uri.scheme != "removent") return
        val host = uri.host?.takeIf { it.isNotBlank() } ?: uri.path?.trimStart('/') ?: return
        val port = uri.port.takeIf { it > 0 } ?: 48688
        model.connectUriTarget(host, port, "removent", host)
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

    companion object {
        const val ACTION_QUICK_SHARE = "com.alkinum.removent.ACTION_QUICK_SHARE"
        const val EXTRA_OPEN_TAB = "open_tab"
    }
}

@Composable
private fun MainShell(
    model: ControllerViewModel,
    onAddConnection: () -> Unit,
    onQuickPair: () -> Unit,
    onEditBookmark: (Bookmark) -> Unit,
    onOpenDiscovered: (DiscoveredHost) -> Unit,
    onConfigureWakeBookmark: (Bookmark) -> Unit,
    onConfigureWakeDiscovered: (DiscoveredHost) -> Unit,
    onRequestShare: () -> Unit,
    onOpenAccessibilitySettings: () -> Unit,
    onOpenImeSettings: () -> Unit,
    onRequestShizuku: () -> Unit,
) {
    val tokens = LocalQuietTokens.current
    val navItems: List<Triple<AppTab, ImageVector, Int>> = listOf(
        Triple(AppTab.Connections, Icons.Rounded.Devices, R.string.tab_connections),
        Triple(AppTab.ThisDevice, Icons.Rounded.PhoneAndroid, R.string.tab_this_device),
        Triple(AppTab.Settings, Icons.Rounded.Settings, R.string.tab_settings),
    )

    fun selectTab(tab: AppTab) {
        model.activeTab = tab
        if (tab == AppTab.ThisDevice) {
            model.host.refreshPermissions()
            model.host.refreshState()
        }
    }

    BoxWithConstraints(modifier = Modifier.fillMaxSize()) {
        val useRail = maxWidth >= 600.dp
        if (useRail) {
            Row(modifier = Modifier.fillMaxSize()) {
                NavigationRail(
                    containerColor = tokens.sidebar,
                    contentColor = tokens.textPrimary,
                    modifier = Modifier.fillMaxHeight().statusBarsPadding(),
                ) {
                    navItems.forEach { (tab, icon, labelRes) ->
                        NavigationRailItem(
                            selected = model.activeTab == tab,
                            onClick = { selectTab(tab) },
                            icon = { Icon(icon, contentDescription = stringResource(labelRes)) },
                            label = { Text(stringResource(labelRes)) },
                        )
                    }
                }
                Box(modifier = Modifier.weight(1f).fillMaxHeight()) {
                    TabContent(
                        model = model,
                        onAddConnection = onAddConnection,
                        onQuickPair = onQuickPair,
                        onEditBookmark = onEditBookmark,
                        onOpenDiscovered = onOpenDiscovered,
                        onConfigureWakeBookmark = onConfigureWakeBookmark,
                        onConfigureWakeDiscovered = onConfigureWakeDiscovered,
                        onRequestShare = onRequestShare,
                        onOpenAccessibilitySettings = onOpenAccessibilitySettings,
                        onOpenImeSettings = onOpenImeSettings,
                        onRequestShizuku = onRequestShizuku,
                    )
                }
            }
        } else {
            Scaffold(
                containerColor = tokens.background,
                contentWindowInsets = WindowInsets.safeDrawing,
                bottomBar = {
                    NavigationBar(containerColor = tokens.sidebar) {
                        navItems.forEach { (tab, icon, labelRes) ->
                            NavigationBarItem(
                                selected = model.activeTab == tab,
                                onClick = { selectTab(tab) },
                                icon = { Icon(icon, contentDescription = stringResource(labelRes)) },
                                label = { Text(stringResource(labelRes)) },
                            )
                        }
                    }
                },
            ) { padding ->
                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(bottom = padding.calculateBottomPadding())
                        .consumeWindowInsets(WindowInsets.navigationBars),
                ) {
                    TabContent(
                        model = model,
                        onAddConnection = onAddConnection,
                        onQuickPair = onQuickPair,
                        onEditBookmark = onEditBookmark,
                        onOpenDiscovered = onOpenDiscovered,
                        onConfigureWakeBookmark = onConfigureWakeBookmark,
                        onConfigureWakeDiscovered = onConfigureWakeDiscovered,
                        onRequestShare = onRequestShare,
                        onOpenAccessibilitySettings = onOpenAccessibilitySettings,
                        onOpenImeSettings = onOpenImeSettings,
                        onRequestShizuku = onRequestShizuku,
                    )
                }
            }
        }
    }
}

@Composable
private fun TabContent(
    model: ControllerViewModel,
    onAddConnection: () -> Unit,
    onQuickPair: () -> Unit,
    onEditBookmark: (Bookmark) -> Unit,
    onOpenDiscovered: (DiscoveredHost) -> Unit,
    onConfigureWakeBookmark: (Bookmark) -> Unit,
    onConfigureWakeDiscovered: (DiscoveredHost) -> Unit,
    onRequestShare: () -> Unit,
    onOpenAccessibilitySettings: () -> Unit,
    onOpenImeSettings: () -> Unit,
    onRequestShizuku: () -> Unit,
) {
    when (model.activeTab) {
        AppTab.Connections -> ConnectionsScreen(
            model = model,
            onAddConnection = onAddConnection,
            onQuickPair = onQuickPair,
            onEditBookmark = onEditBookmark,
            onOpenDiscovered = onOpenDiscovered,
            onConfigureWakeBookmark = onConfigureWakeBookmark,
            onConfigureWakeDiscovered = onConfigureWakeDiscovered,
        )
        AppTab.ThisDevice -> ThisDeviceScreen(
            model = model,
            onRequestShare = onRequestShare,
            onOpenAccessibilitySettings = onOpenAccessibilitySettings,
            onOpenImeSettings = onOpenImeSettings,
            onRequestShizuku = onRequestShizuku,
        )
        AppTab.Settings -> SettingsScreen(model = model)
    }
}

@Composable
private fun AdmissionDialog(request: AdmissionRequest) {
    val tokens = LocalQuietTokens.current
    var nowMs by remember(request) { mutableLongStateOf(System.currentTimeMillis()) }

    LaunchedEffect(request) {
        while (true) {
            delay(500L)
            nowMs = System.currentTimeMillis()
        }
    }

    val remainingMs = (request.expiresAtMs - nowMs).coerceIn(0L, 30_000L)
    val remainingSecs = ((remainingMs + 999L) / 1000L).toInt()

    Dialog(onDismissRequest = { request.onDecision(false) }) {
        Surface(
            shape = RoundedCornerShape(14.dp),
            color = tokens.overlay,
        ) {
            QuietGroupCard {
                Column(
                    modifier = Modifier.padding(18.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Text(stringResource(R.string.admission_title), style = MaterialTheme.typography.titleLarge, color = tokens.textPrimary)
                    Text(request.peerName, style = MaterialTheme.typography.titleMedium, color = tokens.textPrimary)
                    StatusCapsule(request.fp16, CapsuleTone.Accent)
                    LinearProgressIndicator(
                        progress = { remainingMs / 30_000f },
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Text(
                        text = stringResource(R.string.admission_countdown, remainingSecs),
                        style = TabularStyle.copy(fontSize = 12.sp),
                        color = tokens.textSecondary,
                    )
                    Row(
                        horizontalArrangement = Arrangement.End,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        TextButton(onClick = { request.onDecision(false) }) {
                            Text(stringResource(R.string.action_deny))
                        }
                        Button(
                            onClick = { request.onDecision(true) },
                            shape = RoundedCornerShape(8.dp),
                        ) {
                            Text(stringResource(R.string.action_allow))
                        }
                    }
                }
            }
        }
    }
}
