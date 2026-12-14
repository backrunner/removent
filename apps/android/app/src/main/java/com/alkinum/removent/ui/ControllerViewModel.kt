package com.alkinum.removent.ui

import android.app.Application
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.nsd.NsdManager
import android.net.wifi.WifiManager
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.AndroidViewModel
import com.alkinum.removent.R
import com.alkinum.removent.bridge.NativeBridge
import com.alkinum.removent.host.RemoventHostService
import com.alkinum.removent.ui.theme.AppThemeMode
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.UUID

class ControllerViewModel(app: Application) : AndroidViewModel(app) {
    private val prefs = app.getSharedPreferences("removent_ui", Context.MODE_PRIVATE)
    val dataDir: String = File(app.filesDir, "removent").apply { mkdirs() }.absolutePath
    private val mainHandler = Handler(Looper.getMainLooper())
    private var enginePtr: Long = 0L
    private var retryCommand: JSONObject? = null
    private var pendingInvitationDraft: ConnectionDraft? = null
    private var audioStarted = false
    private var audioActive = false
    private var audioRate = 48_000
    private var servicesStarted = false

    private var sampleStartMs = SystemClock.elapsedRealtime()
    private var sampleFrames = 0
    private var lastHostTickMs = 0L

    val host = HostControllerDelegate(app, prefs, dataDir, mainHandler)
    val bookmarks = mutableStateListOf<Bookmark>()
    val discoveredHosts = mutableStateListOf<DiscoveredHost>()
    private val bookmarksStore = ControllerBookmarksStore(
        app = app,
        dataDir = dataDir,
        bookmarks = bookmarks,
        onLocalFingerprint = { localFingerprint = it },
        onPendingInvitationDraft = { pendingInvitationDraft = it },
        audioEnabled = { audioEnabled },
        clipboardEnabled = { clipboardEnabled },
        callEngine = { cmd, recordError -> callEngine(cmd, recordError) },
        callEngineOrThrow = { cmd -> callEngineOrThrow(cmd) },
        beginSession = { cmd, title -> beginSession(cmd, title) },
    )

    var activeTab by mutableStateOf(AppTab.Connections)
    var themeMode by mutableStateOf(
        AppThemeMode.entries.firstOrNull { it.key == prefs.getString("themeMode", "dark") } ?: AppThemeMode.Dark,
    )
    var localFingerprint by mutableStateOf("")

    var presentingSession by mutableStateOf(false)
    var ready by mutableStateOf(false)
    var isConnecting by mutableStateOf(false)
    var isMobileHost by mutableStateOf(false)
    var recovering by mutableStateOf(false)
    var networkOverlay by mutableStateOf(false)
    var networkOffline by mutableStateOf(false)
    var sessionGeneration by mutableLongStateOf(0L)
        private set
    var sessionTitle by mutableStateOf("")
    var statusText by mutableStateOf("")
    var errorText by mutableStateOf<String?>(null)
    var authenticationMode by mutableStateOf("pairing_code")
    var needsPin by mutableStateOf(false)
    var certificatePrompt by mutableStateOf<CertificatePromptState?>(null)
    var codec by mutableStateOf("")
    var remoteClipboard by mutableStateOf(false)
    var remoteAudio by mutableStateOf(false)
    var canRefresh by mutableStateOf(false)
    var muted by mutableStateOf(false)
    var fps by mutableIntStateOf(0)
    var receivedFrames by mutableIntStateOf(0)
    var frameWidth by mutableIntStateOf(0)
    var frameHeight by mutableIntStateOf(0)

    var audioEnabled by mutableStateOf(prefs.getBoolean("audioEnabled", true))
    var clipboardEnabled by mutableStateOf(prefs.getBoolean("clipboardEnabled", true))
    var preferredTouchMode by mutableStateOf(
        TouchMode.entries.firstOrNull { it.key == prefs.getString("touchMode", "direct") } ?: TouchMode.Direct,
    )
    var sessionTouchMode by mutableStateOf<TouchMode?>(null)

    var discoverRemovent by mutableStateOf(prefs.getBoolean("discoverRemovent", true))
    var discoverVnc by mutableStateOf(prefs.getBoolean("discoverVNC", false))
    var discoverRdp by mutableStateOf(prefs.getBoolean("discoverRDP", false))

    val visibleNearby: List<DiscoveredHost>
        get() = DiscoveryDeduplicator.visible(discoveredHosts, bookmarks)

    private val lanDiscovery = LanDiscoveryHelper(
        nsdManager = app.getSystemService(NsdManager::class.java),
        wifiManager = app.applicationContext.getSystemService(WifiManager::class.java),
        postMain = { mainHandler.post(it) },
        onFound = { item ->
            discoveredHosts.removeAll { it.serviceName == item.serviceName }
            discoveredHosts.add(item)
        },
        onLost = { key -> discoveredHosts.removeAll { it.serviceName == key } },
    )

    private val connectivityManager = app.getSystemService(ConnectivityManager::class.java)
    private val networkCallback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) = updateReachability()
        override fun onLost(network: Network) = updateReachability()
        override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) = updateReachability()
    }

    private val pollRunnable = object : Runnable {
        override fun run() {
            pollEngineEvents()
            val nowMs = SystemClock.elapsedRealtime()
            if (nowMs - lastHostTickMs >= 1000L) {
                lastHostTickMs = nowMs
                host.tickInvitationCountdown()
                if (host.status.running || activeTab == AppTab.ThisDevice) {
                    host.refreshState()
                }
            }
            mainHandler.postDelayed(this, 33L)
        }
    }

    init {
        NativeBridge.ensureLoaded(app)
        enginePtr = NativeBridge.nativeCreate(dataDir, host.deviceName)
        RemoventHostService.hostListener = host.serviceListener
        runCatching { connectivityManager?.registerDefaultNetworkCallback(networkCallback) }
        updateReachability()
        reloadBookmarks()
        host.refreshPermissions()
        host.refreshState()
        startDiscovery()
        servicesStarted = true
        mainHandler.post(pollRunnable)
    }

    override fun onCleared() {
        mainHandler.removeCallbacks(pollRunnable)
        runCatching { connectivityManager?.unregisterNetworkCallback(networkCallback) }
        lanDiscovery.stop()
        NativeBridge.nativeAudioStop()
        if (enginePtr != 0L) {
            NativeBridge.nativeDestroy(enginePtr)
            enginePtr = 0L
        }
        RemoventHostService.hostListener = null
        super.onCleared()
    }

    private fun updateReachability() {
        val cm = connectivityManager
        val online = if (cm == null) {
            true
        } else {
            val active = cm.activeNetwork
            val caps = active?.let { cm.getNetworkCapabilities(it) }
            caps?.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET) == true
        }
        NativeBridge.nativeSetNetworkOnline(online)
    }

    fun onAppBackground() {
        servicesStarted = false
        lanDiscovery.stop()
        if (presentingSession) {
            disconnect(dismiss = false)
            statusText = getApplication<Application>().getString(R.string.session_paused_background)
        }
    }

    fun onAppForeground() {
        servicesStarted = true
        updateReachability()
        host.refreshPermissions()
        host.refreshState()
        startDiscovery()
    }

    fun startDiscovery() {
        discoveredHosts.clear()
        lanDiscovery.start(discoverRemovent, discoverVnc, discoverRdp)
    }

    fun setThemePreference(mode: AppThemeMode) {
        themeMode = mode
        prefs.edit().putString("themeMode", mode.key).apply()
    }

    fun setDiscoveryPreferences(removent: Boolean, vnc: Boolean, rdp: Boolean) {
        discoverRemovent = removent
        discoverVnc = vnc
        discoverRdp = rdp
        prefs.edit()
            .putBoolean("discoverRemovent", removent)
            .putBoolean("discoverVNC", vnc)
            .putBoolean("discoverRDP", rdp)
            .apply()
        if (servicesStarted) startDiscovery()
    }

    fun enableAllDiscovery() = setDiscoveryPreferences(removent = true, vnc = true, rdp = true)

    val effectiveTouchMode: TouchMode
        get() = sessionTouchMode ?: if (isMobileHost) TouchMode.TouchScreen else preferredTouchMode

    fun updateSessionTouchMode(mode: TouchMode) {
        sessionTouchMode = mode
        if (!isMobileHost || mode != TouchMode.TouchScreen) {
            preferredTouchMode = mode
            prefs.edit().putString("touchMode", mode.key).apply()
        }
    }

    fun saveControllerPreferences(touchMode: TouchMode, audio: Boolean, clipboard: Boolean) {
        preferredTouchMode = touchMode
        audioEnabled = audio
        clipboardEnabled = clipboard
        prefs.edit()
            .putString("touchMode", touchMode.key)
            .putBoolean("audioEnabled", audio)
            .putBoolean("clipboardEnabled", clipboard)
            .apply()
    }

    private fun callEngine(command: JSONObject, recordError: Boolean = true): JSONObject? {
        if (enginePtr == 0L) return null
        val raw = NativeBridge.nativeCall(enginePtr, command.toString()) ?: return null
        val res = JSONObject(raw)
        if (!res.optBoolean("ok")) {
            if (recordError) errorText = res.optString("error", getApplication<Application>().getString(R.string.err_command_failed))
            return null
        }
        return res
    }

    private fun callEngineOrThrow(command: JSONObject): JSONObject {
        val raw = NativeBridge.nativeCall(enginePtr, command.toString())
            ?: throw IllegalStateException(getApplication<Application>().getString(R.string.err_controller_unavailable))
        val res = JSONObject(raw)
        if (!res.optBoolean("ok")) {
            throw IllegalStateException(res.optString("error", getApplication<Application>().getString(R.string.err_command_failed)))
        }
        return res
    }

    fun reloadBookmarks() = bookmarksStore.reloadBookmarks()

    suspend fun loadNativeCredentials(draft: ConnectionDraft): Result<List<NativeCredentialItem>> =
        bookmarksStore.loadNativeCredentials(draft)

    suspend fun saveNativeCredentials(
        draft: ConnectionDraft,
        originalDraft: ConnectionDraft,
        edits: List<NativeCredentialItem>,
    ): Result<Unit> = bookmarksStore.saveNativeCredentials(draft, originalDraft, edits)

    fun validateDraft(draft: ConnectionDraft): Result<Unit> = bookmarksStore.validateDraft(draft)

    fun saveDraft(draft: ConnectionDraft): Result<String?> = bookmarksStore.saveDraft(draft)

    fun connectDraft(draft: ConnectionDraft): Result<Unit> = bookmarksStore.connectDraft(draft)

    fun deleteBookmark(id: String) = bookmarksStore.deleteBookmark(id)

    fun connectSaved(id: String, title: String) = bookmarksStore.connectSaved(id, title)

    fun connectUriTarget(hostAddress: String, port: Int, protocol: String = "removent", title: String = hostAddress) =
        bookmarksStore.connectUriTarget(hostAddress, port, protocol, title)

    fun sendWakeOnLan(bookmark: Bookmark): Result<Unit> = bookmarksStore.sendWakeOnLan(bookmark)

    fun sendWakeOnLanRaw(macAddress: String, destination: String, port: String): Result<Unit> =
        bookmarksStore.sendWakeOnLanRaw(macAddress, destination, port)

    fun configureWakeOnLan(
        bookmarkId: String?,
        discovered: DiscoveredHost?,
        macAddress: String,
        destination: String,
        port: String,
    ): Result<Unit> = bookmarksStore.configureWakeOnLan(bookmarkId, discovered, macAddress, destination, port)

    private fun beginSession(cmd: JSONObject, title: String) {
        val gen = callEngine(cmd)?.optJSONObject("value")?.optLong("generation") ?: return
        sessionGeneration = gen
        retryCommand = cmd
        sessionTitle = title
        presentingSession = true
        ready = false
        isConnecting = true
        isMobileHost = false
        sessionTouchMode = null
        recovering = false
        networkOverlay = false
        networkOffline = false
        needsPin = false
        certificatePrompt = null
        errorText = null
        fps = 0
        receivedFrames = 0
        sampleFrames = 0
        sampleStartMs = SystemClock.elapsedRealtime()
        frameWidth = 0
        frameHeight = 0
        codec = ""
        NativeBridge.nativeAudioStop()
        audioStarted = false
        statusText = getApplication<Application>().getString(R.string.stage_connecting)
    }

    fun retrySession() {
        retryCommand?.let { beginSession(it, sessionTitle) }
    }

    fun disconnect(dismiss: Boolean = true) {
        lanDiscovery.clearPendingPairing()
        callEngine(JSONObject().put("op", "disconnect"), recordError = false)
            ?.optJSONObject("value")?.optLong("generation")?.let { sessionGeneration = it }
        NativeBridge.nativeAudioStop()
        audioStarted = false
        ready = false
        isConnecting = false
        isMobileHost = false
        recovering = false
        networkOverlay = false
        networkOffline = false
        sessionTouchMode = null
        needsPin = false
        certificatePrompt = null
        statusText = getApplication<Application>().getString(R.string.stage_disconnected)
        if (dismiss) {
            presentingSession = false
            retryCommand = null
            pendingInvitationDraft = null
            errorText = null
        }
    }

    fun submitSystemAccount(username: String, password: String, remember: Boolean) {
        val payload = JSONObject()
            .put("username", username.trim())
            .put("password", password)
            .toString()
        submitPin(payload, remember)
    }

    fun submitPin(pin: String, remember: Boolean = false) {
        callEngine(JSONObject().put("op", "pin").put("generation", sessionGeneration).put("pin", pin).put("remember", remember))
        needsPin = false
        isConnecting = true
        errorText = null
        statusText = getApplication<Application>().getString(
            if (authenticationMode == "pairing_code") R.string.stage_waiting_computer else R.string.stage_authenticating,
        )
    }

    fun confirmCertificate(accept: Boolean, promptId: String? = null) {
        val current = certificatePrompt ?: return
        if (promptId != null && current.id != promptId) return
        callEngine(JSONObject().put("op", "confirm_certificate").put("generation", sessionGeneration).put("accept", accept))
        certificatePrompt = null
        if (accept) {
            isConnecting = true
            statusText = getApplication<Application>().getString(R.string.stage_connecting)
        } else {
            disconnect(dismiss = false)
        }
    }

    fun sendInput(event: JSONObject) {
        if (ready && !recovering) {
            callEngine(JSONObject().put("op", "input").put("generation", sessionGeneration).put("event", event))
        }
    }

    fun sendTouch(phase: String, points: List<Triple<Int, Int, Int>>) {
        val arr = JSONArray()
        for ((id, xNorm, yNorm) in points) {
            arr.put(
                JSONObject().put("id", id).put("x_norm", xNorm).put("y_norm", yNorm)
                    .put("pressure", if (phase == "up" || phase == "cancel") 0 else 255),
            )
        }
        sendInput(JSONObject().put("kind", "touch").put("phase", phase).put("points", arr))
    }

    fun sendSystemAction(action: MobileSystemAction) {
        sendInput(JSONObject().put("kind", "system_action").put("action", action.wireName))
    }

    fun sendKey(code: Int, modifiers: Int, down: Boolean, unicode: String? = null) {
        val ev = JSONObject().put("kind", "key").put("code", code).put("modifiers", modifiers).put("down", down)
        if (unicode != null) ev.put("unicode", unicode)
        sendInput(ev)
    }

    fun sendText(text: String) {
        var i = 0
        while (i < text.length) {
            val end = minOf(i + 64, text.length)
            sendInput(JSONObject().put("kind", "text").put("text", text.substring(i, end)))
            i = end
        }
    }

    fun sendClipboard(text: String): Boolean {
        val res = callEngine(JSONObject().put("op", "clipboard").put("generation", sessionGeneration).put("text", text))
        if (res != null) errorText = null
        return res != null
    }

    fun copyRemoteClipboard(): Boolean {
        val res = callEngine(JSONObject().put("op", "read_clipboard").put("generation", sessionGeneration)) ?: return false
        val text = res.optJSONObject("value")?.optString("text")?.takeIf { it.isNotEmpty() && it != "null" }
        if (text == null) {
            errorText = getApplication<Application>().getString(R.string.clipboard_remote_empty)
            return false
        }
        val cm = getApplication<Application>().getSystemService(ClipboardManager::class.java)
        cm?.setPrimaryClip(ClipData.newPlainText("Removent", text))
        errorText = null
        return true
    }

    fun requestKeyframe() {
        callEngine(JSONObject().put("op", "keyframe").put("generation", sessionGeneration))
    }

    fun toggleMute() {
        muted = !muted
        updateAudioOutput()
    }

    private fun updateAudioOutput() {
        val play = ready && remoteAudio && audioActive && !muted && !recovering
        if (audioStarted && !play) {
            NativeBridge.nativeAudioStop()
            audioStarted = false
        } else if (!audioStarted && play) {
            audioStarted = NativeBridge.nativeAudioStart(enginePtr, sessionGeneration, audioRate)
        }
    }

    fun blitNextFrame(currentBitmap: android.graphics.Bitmap?): android.graphics.Bitmap? {
        if (enginePtr == 0L || !ready) return currentBitmap
        if (audioStarted && NativeBridge.nativeAudioIsDisconnected()) {
            NativeBridge.nativeAudioStop()
            audioStarted = false
            updateAudioOutput()
        }
        val probe = currentBitmap ?: android.graphics.Bitmap.createBitmap(2, 2, android.graphics.Bitmap.Config.ARGB_8888)
        val packed = NativeBridge.nativeBlitFrame(enginePtr, sessionGeneration, probe)
        val nowMs = SystemClock.elapsedRealtime()
        if (nowMs - sampleStartMs >= 1000L) {
            fps = ((sampleFrames * 1000L) / (nowMs - sampleStartMs).coerceAtLeast(1L)).toInt()
            sampleFrames = 0
            sampleStartMs = nowMs
        }
        if (packed <= 0L) return currentBitmap
        val w = (packed ushr 32).toInt()
        val h = (packed and 0xFFFF_FFFFL).toInt()
        if (w <= 0 || h <= 0) return currentBitmap
        if (currentBitmap == null || currentBitmap.width != w || currentBitmap.height != h) {
            val resized = android.graphics.Bitmap.createBitmap(w, h, android.graphics.Bitmap.Config.ARGB_8888)
            if (currentBitmap == null) probe.recycle()
            NativeBridge.nativeBlitFrame(enginePtr, sessionGeneration, resized)
            frameWidth = w; frameHeight = h; receivedFrames++; sampleFrames++
            return resized
        }
        frameWidth = w; frameHeight = h; receivedFrames++; sampleFrames++
        return currentBitmap
    }

    private fun pollEngineEvents() {
        if (enginePtr == 0L) return
        for (i in 0 until 32) {
            val raw = NativeBridge.nativePollEvent(enginePtr) ?: break
            runCatching { acceptEvent(JSONObject(raw)) }
        }
    }

    private fun acceptEvent(ev: JSONObject) {
        if (ev.has("generation") && ev.optLong("generation") != sessionGeneration) return
        val app = getApplication<Application>()
        when (ev.optString("type")) {
            "pin" -> {
                authenticationMode = ev.optString("mode", "pairing_code")
                needsPin = true
                isConnecting = false
                statusText = when (authenticationMode) {
                    "system_account" -> app.getString(R.string.auth_subtitle_system_account)
                    "password" -> app.getString(R.string.auth_subtitle_password)
                    "otp" -> app.getString(R.string.auth_subtitle_otp)
                    else -> app.getString(R.string.auth_subtitle_pairing)
                }
            }
            "certificate" -> {
                certificatePrompt = CertificatePromptState(
                    id = UUID.randomUUID().toString(),
                    destination = ev.optString("destination"),
                    relay = ev.optBoolean("relay"),
                )
                statusText = app.getString(R.string.stage_confirm_first_connection)
            }
            "resolve_pairing" -> {
                val gen = ev.optLong("generation")
                lanDiscovery.resolvePairing(
                    locator = ev.optString("locator"),
                    onResolved = { hostAddr, port ->
                        callEngine(JSONObject().put("op", "pairing_address").put("generation", gen).put("host", hostAddr).put("port", port))
                    },
                    onError = { err ->
                        callEngine(JSONObject().put("op", "pairing_address").put("generation", gen).put("host", "").put("port", 0).put("error", err))
                    },
                )
            }
            "recovery" -> {
                recovering = true
                audioActive = false
                updateAudioOutput()
                networkOffline = ev.optBoolean("offline", false)
                networkOverlay = ev.optBoolean("visible", false)
                statusText = app.getString(if (networkOffline) R.string.stage_network_offline else R.string.stage_reconnecting)
            }
            "progress" -> if (!ready) {
                statusText = when (ev.optString("stage")) {
                    "Discovering" -> app.getString(R.string.stage_finding)
                    "Connecting" -> app.getString(R.string.stage_connecting)
                    "Negotiating" -> app.getString(R.string.stage_negotiating)
                    "Authenticating" -> app.getString(R.string.stage_authenticating)
                    "PreparingDesktop" -> app.getString(R.string.stage_preparing_desktop)
                    "Pairing" -> app.getString(R.string.stage_pairing)
                    else -> app.getString(R.string.stage_connecting)
                }
            }
            "notice" -> {
                errorText = when (ev.optString("code")) {
                    "keychain_read_failed" -> app.getString(R.string.err_keystore_read_reenter)
                    "keychain_write_failed" -> app.getString(R.string.err_keystore_save)
                    else -> null
                }
            }
            "ready" -> {
                ready = true; isConnecting = false; needsPin = false; certificatePrompt = null
                recovering = false; networkOverlay = false; networkOffline = false; errorText = null
                codec = ev.optString("codec")
                remoteAudio = ev.optBoolean("audio")
                remoteClipboard = ev.optBoolean("clipboard")
                canRefresh = ev.optBoolean("refresh")
                isMobileHost = ev.optBoolean("mobile_host")
                statusText = app.getString(R.string.stage_connected)
                saveResolvedInvitationIfNeeded(ev.optJSONObject("resolved"))
                audioRate = ev.optInt("sample_rate", 48_000)
                audioActive = false
                updateAudioOutput()
            }
            "audio_activity" -> {
                audioActive = ev.optBoolean("active")
                updateAudioOutput()
            }
            "closed" -> {
                ready = false; isConnecting = false; needsPin = false; certificatePrompt = null
                recovering = false; networkOverlay = false; networkOffline = false; isMobileHost = false
                NativeBridge.nativeAudioStop(); audioStarted = false
                statusText = app.getString(R.string.stage_disconnected)
                val err = ev.optString("error")
                if (err.isNotEmpty() && err != "null") {
                    errorText = if (err == "saved_native_credentials_failed") {
                        app.getString(R.string.err_saved_credentials_rejected)
                    } else {
                        err
                    }
                }
            }
        }
    }

    private fun saveResolvedInvitationIfNeeded(resolved: JSONObject?) {
        val draft = pendingInvitationDraft ?: return
        pendingInvitationDraft = null
        resolved ?: return
        val hostAddr = resolved.optString("host").takeIf { it.isNotBlank() } ?: return
        val port = resolved.optInt("port", 48688)
        val relay = RelayConfig.fromJson(resolved.optJSONObject("relay"))
        val resolvedDraft = draft.copy(
            host = hostAddr,
            port = port.toString(),
            name = draft.name.ifBlank { hostAddr },
            relayHostFingerprint = relay?.hostFingerprint ?: draft.relayHostFingerprint,
            saveConnection = true,
        )
        saveDraft(resolvedDraft)
    }
}
