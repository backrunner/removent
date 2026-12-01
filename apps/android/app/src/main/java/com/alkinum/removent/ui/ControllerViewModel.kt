package com.alkinum.removent.ui

import android.app.Application
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.net.nsd.NsdManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.AndroidViewModel
import com.alkinum.removent.bridge.NativeBridge
import com.alkinum.removent.host.RemoventAccessibilityService
import com.alkinum.removent.host.RemoventHostService
import com.alkinum.removent.host.RemoventImeService
import com.alkinum.removent.host.ShizukuDispatcher
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

class ControllerViewModel(app: Application) : AndroidViewModel(app) {
    private val prefs = app.getSharedPreferences("removent_ui", Context.MODE_PRIVATE)
    val dataDir: String = File(app.filesDir, "removent").apply { mkdirs() }.absolutePath
    private val mainHandler = Handler(Looper.getMainLooper())
    private var enginePtr: Long = 0L
    private var retryCommand: JSONObject? = null
    private var audioStarted = false

    val bookmarks = mutableStateListOf<Bookmark>()
    val discoveredHosts = mutableStateListOf<DiscoveredHost>()
    val pairedPeers = mutableStateListOf<PairedPeer>()

    var activeTab by mutableIntStateOf(0)
    var presentingSession by mutableStateOf(false)
    var ready by mutableStateOf(false)
    var isConnecting by mutableStateOf(false)
    var isMobileHost by mutableStateOf(false)
    var recovering by mutableStateOf(false)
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
    var receivedFrames by mutableIntStateOf(0)
    var frameWidth by mutableIntStateOf(0)
    var frameHeight by mutableIntStateOf(0)

    var audioEnabled by mutableStateOf(prefs.getBoolean("audioEnabled", true))
    var clipboardEnabled by mutableStateOf(prefs.getBoolean("clipboardEnabled", true))
    var preferredTouchMode by mutableStateOf(
        TouchMode.entries.firstOrNull { it.key == prefs.getString("touchMode", "direct") } ?: TouchMode.Direct
    )
    var sessionTouchMode by mutableStateOf<TouchMode?>(null)

    var deviceName by mutableStateOf(prefs.getString("deviceName", Build.MODEL ?: "Android") ?: "Android")
    var hostAuthMode by mutableStateOf(prefs.getString("hostAuthMode", "pairing_code") ?: "pairing_code")
    var hostPassword by mutableStateOf(prefs.getString("hostPassword", "") ?: "")
    var hostPairedOnly by mutableStateOf(prefs.getBoolean("hostPairedOnly", false))
    var hostAdmission by mutableStateOf(prefs.getString("hostAdmission", "AlwaysAsk") ?: "AlwaysAsk")
    var hostStatus by mutableStateOf(HostUiStatus())
    var accessibilityGranted by mutableStateOf(false)
    var imeEnabled by mutableStateOf(false)
    var shizukuInstalled by mutableStateOf(false)
    var shizukuAuthorized by mutableStateOf(false)
    var pendingAdmission by mutableStateOf<AdmissionRequest?>(null)

    private val lanDiscovery = LanDiscoveryHelper(
        nsdManager = app.getSystemService(NsdManager::class.java),
        postMain = { mainHandler.post(it) },
        onFound = { item ->
            discoveredHosts.removeAll { it.serviceName == item.serviceName }
            discoveredHosts.add(item)
        },
        onLost = { name -> discoveredHosts.removeAll { it.serviceName == name } },
    )

    private val pollRunnable = object : Runnable {
        override fun run() {
            pollEngineEvents()
            refreshHostState()
            mainHandler.postDelayed(this, 33L)
        }
    }

    init {
        NativeBridge.ensureLoaded(app)
        enginePtr = NativeBridge.nativeCreate(dataDir, deviceName)
        RemoventHostService.hostListener = object : RemoventHostService.Listener {
            override fun onHostStarted() = mainHandler.post { refreshHostState() }.let {}
            override fun onHostStopped() = mainHandler.post { refreshHostState() }.let {}
            override fun onHostEvent(eventJson: String) = mainHandler.post { refreshHostState() }.let {}
            override fun onPairingPin(pin: String) = mainHandler.post { refreshHostState() }.let {}
            override fun onHostError(message: String) {
                mainHandler.post { errorText = message }
            }

            override fun requestAdmission(peerName: String, fp16: String): Boolean {
                val latch = CountDownLatch(1)
                var allowed = false
                mainHandler.post {
                    pendingAdmission = AdmissionRequest(peerName, fp16) { decision ->
                        allowed = decision
                        pendingAdmission = null
                        latch.countDown()
                    }
                }
                latch.await(55, TimeUnit.SECONDS)
                return allowed
            }
        }
        reloadBookmarks()
        refreshPermissions()
        lanDiscovery.start()
        mainHandler.post(pollRunnable)
    }

    override fun onCleared() {
        mainHandler.removeCallbacks(pollRunnable)
        lanDiscovery.stop()
        NativeBridge.nativeAudioStop()
        if (enginePtr != 0L) {
            NativeBridge.nativeDestroy(enginePtr)
            enginePtr = 0L
        }
        RemoventHostService.hostListener = null
        super.onCleared()
    }

    val effectiveTouchMode: TouchMode
        get() = sessionTouchMode ?: if (isMobileHost) TouchMode.TouchScreen else preferredTouchMode

    fun updateSessionTouchMode(mode: TouchMode) {
        sessionTouchMode = mode
        if (!isMobileHost || mode != TouchMode.TouchScreen) {
            preferredTouchMode = mode
            prefs.edit().putString("touchMode", mode.key).apply()
        }
    }

    fun saveControllerPreferences(audio: Boolean, clipboard: Boolean) {
        audioEnabled = audio
        clipboardEnabled = clipboard
        prefs.edit().putBoolean("audioEnabled", audio).putBoolean("clipboardEnabled", clipboard).apply()
    }

    fun saveHostPreferences(name: String, authMode: String, password: String, pairedOnly: Boolean, admission: String) {
        deviceName = name.ifBlank { Build.MODEL ?: "Android" }
        hostAuthMode = authMode
        hostPassword = password
        hostPairedOnly = pairedOnly
        hostAdmission = admission
        prefs.edit()
            .putString("deviceName", deviceName)
            .putString("hostAuthMode", authMode)
            .putString("hostPassword", password)
            .putBoolean("hostPairedOnly", pairedOnly)
            .putString("hostAdmission", admission)
            .apply()
    }

    fun refreshPermissions() {
        val ctx = getApplication<Application>()
        accessibilityGranted = RemoventAccessibilityService.isEnabled(ctx)
        imeEnabled = RemoventImeService.isEnabled(ctx)
        shizukuInstalled = ShizukuDispatcher.isInstalled(ctx)
        shizukuAuthorized = shizukuInstalled && ShizukuDispatcher.isAuthorized()
        NativeBridge.nativeHostSetPermissions(RemoventHostService.hasProjectionPermission, accessibilityGranted)
    }

    fun refreshHostState() {
        runCatching {
            val obj = JSONObject(NativeBridge.nativeHostStatus())
            hostStatus = HostUiStatus(
                running = obj.optBoolean("running"),
                listening = obj.optBoolean("listening"),
                relayConnected = obj.optBoolean("relay_connected"),
                pairingPin = obj.optString("pairing_pin").takeIf { it.isNotEmpty() && it != "null" },
                activePeerName = obj.optString("active_peer_name").takeIf { it.isNotEmpty() && it != "null" },
                activePeerFp16 = obj.optString("active_peer_fp16").takeIf { it.isNotEmpty() && it != "null" },
                codec = obj.optString("codec").takeIf { it.isNotEmpty() && it != "null" },
                deviceId = obj.optString("device_id"),
                deviceFingerprint = obj.optString("device_fingerprint"),
            )
        }
        runCatching {
            val arr = JSONArray(NativeBridge.nativeHostPairedPeers(dataDir))
            pairedPeers.clear()
            for (i in 0 until arr.length()) {
                val p = arr.getJSONObject(i)
                pairedPeers.add(
                    PairedPeer(
                        fingerprint = p.optString("fingerprint"),
                        name = p.optString("name"),
                        shortFp = p.optString("short_fp"),
                        trusted = p.optBoolean("trusted"),
                        automationAllowed = p.optBoolean("automation_allowed"),
                    )
                )
            }
        }
    }

    fun buildHostConfigJson(): String = JSONObject()
        .put("data_dir", dataDir)
        .put("device_name", deviceName)
        .put("auth_mode", hostAuthMode)
        .put("password", hostPassword)
        .put("audio_enabled", audioEnabled)
        .put("clipboard_enabled", clipboardEnabled)
        .put("paired_only", hostPairedOnly)
        .put("admission", hostAdmission)
        .toString()

    fun kickHostController() {
        NativeBridge.nativeHostKickController()
        refreshHostState()
    }

    fun setPeerAutomation(fpHex: String, allowed: Boolean) {
        NativeBridge.nativeHostSetPeerAutomation(dataDir, fpHex, allowed)
        refreshHostState()
    }

    fun removePeer(fpHex: String) {
        NativeBridge.nativeHostRemovePeer(dataDir, fpHex)
        refreshHostState()
    }

    fun stopHostService() {
        val ctx = getApplication<Application>()
        ctx.startService(Intent(ctx, RemoventHostService::class.java).apply { action = RemoventHostService.ACTION_STOP })
        refreshHostState()
    }

    private fun callEngine(command: JSONObject): JSONObject? {
        if (enginePtr == 0L) return null
        val raw = NativeBridge.nativeCall(enginePtr, command.toString()) ?: return null
        val res = JSONObject(raw)
        if (!res.optBoolean("ok")) {
            errorText = res.optString("error", "Command failed")
            return null
        }
        return res
    }

    fun reloadBookmarks() {
        val conns = callEngine(JSONObject().put("op", "list"))?.optJSONObject("value")?.optJSONArray("connections") ?: return
        bookmarks.clear()
        for (i in 0 until conns.length()) {
            val c = conns.getJSONObject(i)
            bookmarks.add(
                Bookmark(
                    id = c.optString("id"),
                    name = c.optString("name"),
                    protocol = c.optString("protocol"),
                    host = c.optString("host"),
                    port = c.optInt("port", 48688),
                    username = c.optString("username"),
                    videoQuality = c.optString("video_quality", "standard"),
                    acceptInvalidCert = c.optBoolean("accept_invalid_certificate", false),
                )
            )
        }
    }

    fun saveAndConnect(
        name: String,
        protocol: String,
        host: String,
        port: Int,
        username: String,
        password: String,
        quality: String,
        existingId: String?,
        connectImmediately: Boolean,
    ) {
        val req = JSONObject()
            .put("protocol", protocol).put("host", host.trim()).put("port", port)
            .put("username", username).put("password", password).put("video_quality", quality)
        val saveCmd = JSONObject().put("op", "save").put("request", req).put("name", name.ifBlank { host.trim() })
        if (!existingId.isNullOrEmpty()) saveCmd.put("id", existingId)
        val saved = callEngine(saveCmd) ?: return
        reloadBookmarks()
        if (connectImmediately) {
            saved.optJSONObject("value")?.optString("id")?.let { connectSaved(it, name.ifBlank { host.trim() }) }
        }
    }

    fun deleteBookmark(id: String) {
        callEngine(JSONObject().put("op", "delete").put("id", id))
        reloadBookmarks()
    }

    fun connectSaved(id: String, title: String) {
        beginSession(
            JSONObject().put("op", "connect_saved").put("id", id).put("audio", audioEnabled).put("clipboard", clipboardEnabled),
            title,
        )
    }

    fun connectPairingOrDirect(host: String, port: Int, protocol: String = "removent", title: String = host) {
        val req = JSONObject().put("protocol", protocol).put("host", host.trim()).put("port", port).put("video_quality", "standard")
        beginSession(
            JSONObject().put("op", "connect").put("request", req).put("audio", audioEnabled).put("clipboard", clipboardEnabled),
            title,
        )
    }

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
        networkOffline = false
        needsPin = false
        certificatePrompt = null
        errorText = null
        receivedFrames = 0
        frameWidth = 0
        frameHeight = 0
        codec = ""
        NativeBridge.nativeAudioStop()
        audioStarted = false
        statusText = "Connecting"
    }

    fun retrySession() { retryCommand?.let { beginSession(it, sessionTitle) } }

    fun disconnect(dismiss: Boolean = true) {
        callEngine(JSONObject().put("op", "disconnect"))?.optJSONObject("value")?.optLong("generation")?.let { sessionGeneration = it }
        NativeBridge.nativeAudioStop()
        audioStarted = false
        ready = false
        isConnecting = false
        isMobileHost = false
        sessionTouchMode = null
        needsPin = false
        certificatePrompt = null
        if (dismiss) {
            presentingSession = false
            retryCommand = null
            errorText = null
        }
    }

    fun submitPin(pin: String, remember: Boolean = false) {
        callEngine(JSONObject().put("op", "pin").put("generation", sessionGeneration).put("pin", pin).put("remember", remember))
        needsPin = false
        isConnecting = true
    }

    fun confirmCertificate(accept: Boolean) {
        callEngine(JSONObject().put("op", "confirm_certificate").put("generation", sessionGeneration).put("accept", accept))
        certificatePrompt = null
        if (!accept) disconnect(dismiss = false)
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

    fun requestKeyframe() {
        callEngine(JSONObject().put("op", "keyframe").put("generation", sessionGeneration))
    }

    fun toggleMute() {
        muted = !muted
        if (muted) {
            NativeBridge.nativeAudioStop()
            audioStarted = false
        } else if (ready && remoteAudio) {
            audioStarted = NativeBridge.nativeAudioStart(enginePtr, sessionGeneration, 48_000)
        }
    }

    fun blitNextFrame(currentBitmap: Bitmap?): Bitmap? {
        if (enginePtr == 0L || !ready) return currentBitmap
        if (audioStarted && !muted && NativeBridge.nativeAudioIsDisconnected()) {
            NativeBridge.nativeAudioStop()
            audioStarted = NativeBridge.nativeAudioStart(enginePtr, sessionGeneration, 48_000)
        }
        val probe = currentBitmap ?: Bitmap.createBitmap(2, 2, Bitmap.Config.ARGB_8888)
        val packed = NativeBridge.nativeBlitFrame(enginePtr, sessionGeneration, probe)
        if (packed <= 0L) return currentBitmap
        val w = (packed ushr 32).toInt()
        val h = (packed and 0xFFFF_FFFFL).toInt()
        if (w <= 0 || h <= 0) return currentBitmap
        if (currentBitmap == null || currentBitmap.width != w || currentBitmap.height != h) {
            val resized = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
            if (currentBitmap == null) probe.recycle()
            NativeBridge.nativeBlitFrame(enginePtr, sessionGeneration, resized)
            frameWidth = w; frameHeight = h; receivedFrames++
            return resized
        }
        frameWidth = w; frameHeight = h; receivedFrames++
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
        when (ev.optString("type")) {
            "pin" -> {
                authenticationMode = ev.optString("mode", "pairing_code")
                needsPin = true; isConnecting = false; statusText = authenticationMode
            }
            "certificate" -> certificatePrompt = CertificatePromptState(ev.optString("destination"), ev.optBoolean("relay"))
            "resolve_pairing" -> {
                val gen = ev.optLong("generation")
                lanDiscovery.resolvePairing(
                    locator = ev.optString("locator"),
                    onResolved = { host, port ->
                        callEngine(JSONObject().put("op", "pairing_address").put("generation", gen).put("host", host).put("port", port))
                    },
                    onError = { err ->
                        callEngine(JSONObject().put("op", "pairing_address").put("generation", gen).put("host", "").put("port", 0).put("error", err))
                    },
                )
            }
            "recovering" -> { recovering = true; networkOffline = false; statusText = "Reconnecting" }
            "offline" -> { recovering = true; networkOffline = true; statusText = "Offline" }
            "progress" -> if (!ready) statusText = ev.optString("stage")
            "ready" -> {
                ready = true; isConnecting = false; needsPin = false; certificatePrompt = null
                recovering = false; networkOffline = false; errorText = null
                codec = ev.optString("codec")
                remoteAudio = ev.optBoolean("audio")
                remoteClipboard = ev.optBoolean("clipboard")
                canRefresh = ev.optBoolean("refresh")
                isMobileHost = ev.optBoolean("mobile_host")
                statusText = "Connected"
                if (remoteAudio && !muted) {
                    audioStarted = NativeBridge.nativeAudioStart(enginePtr, sessionGeneration, ev.optInt("sample_rate", 48_000))
                }
            }
            "closed" -> {
                ready = false; isConnecting = false; needsPin = false; certificatePrompt = null
                recovering = false; networkOffline = false; isMobileHost = false
                NativeBridge.nativeAudioStop(); audioStarted = false; statusText = "Disconnected"
                val err = ev.optString("error")
                if (err.isNotEmpty() && err != "null") errorText = err
            }
        }
    }
}
