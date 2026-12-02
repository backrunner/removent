package com.alkinum.removent.ui

import android.app.Application
import android.content.Intent
import android.content.SharedPreferences
import android.os.Build
import android.os.Handler
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.alkinum.removent.bridge.NativeBridge
import com.alkinum.removent.host.RemoventAccessibilityService
import com.alkinum.removent.host.RemoventHostService
import com.alkinum.removent.host.RemoventImeService
import com.alkinum.removent.host.ShizukuDispatcher
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

class HostControllerDelegate(
    private val app: Application,
    private val prefs: SharedPreferences,
    private val dataDir: String,
    private val mainHandler: Handler,
) {
    val pairedPeers = mutableStateListOf<PairedPeer>()

    var deviceName by mutableStateOf(prefs.getString("deviceName", Build.MODEL ?: "Android") ?: "Android")
    var authMode by mutableStateOf(prefs.getString("hostAuthMode", "pairing_code") ?: "pairing_code")
    var pairingPolicy by mutableStateOf(prefs.getString("hostPairingPolicy", "remember_device") ?: "remember_device")
    var password by mutableStateOf(prefs.getString("hostPassword", "") ?: "")
    var pairedOnly by mutableStateOf(prefs.getBoolean("hostPairedOnly", false))
    var admission by mutableStateOf(prefs.getString("hostAdmission", "AlwaysAsk") ?: "AlwaysAsk")

    var status by mutableStateOf(HostUiStatus())
    var invitation by mutableStateOf(HostInvitationState())
    var otpSetup by mutableStateOf(HostOtpSetup())
    var relayConfig by mutableStateOf(HostRelayConfig())
    var hostErrorText by mutableStateOf<String?>(null)

    var accessibilityGranted by mutableStateOf(false)
    var imeEnabled by mutableStateOf(false)
    var imeSelected by mutableStateOf(false)
    var shizukuInstalled by mutableStateOf(false)
    var shizukuAuthorized by mutableStateOf(false)
    var pendingAdmission by mutableStateOf<AdmissionRequest?>(null)

    private var activeDecisionSink: ((Boolean) -> Unit)? = null

    val serviceListener = object : RemoventHostService.Listener {
        override fun onHostStarted() {
            mainHandler.post { refreshState() }
        }

        override fun onHostStopped() {
            mainHandler.post {
                dismissPendingAdmission(false)
                refreshState()
            }
        }

        override fun onHostEvent(eventJson: String) {
            mainHandler.post {
                val type = runCatching { JSONObject(eventJson).optString("type") }.getOrDefault("")
                if (type == "admission_resolved") {
                    dismissPendingAdmission(false)
                }
                refreshState()
            }
        }

        override fun onPairingPin(pin: String) {
            mainHandler.post { refreshState() }
        }

        override fun onHostError(message: String) {
            mainHandler.post { hostErrorText = message }
        }

        override fun requestAdmission(peerName: String, fp16: String): Boolean {
            val latch = CountDownLatch(1)
            var allowed = false
            val decision: (Boolean) -> Unit = { accept ->
                allowed = accept
                pendingAdmission = null
                activeDecisionSink = null
                latch.countDown()
            }
            mainHandler.post {
                activeDecisionSink = decision
                pendingAdmission = AdmissionRequest(
                    peerName = peerName,
                    fp16 = fp16,
                    expiresAtMs = System.currentTimeMillis() + 30_000L,
                    onDecision = decision,
                )
            }
            latch.await(35, TimeUnit.SECONDS)
            mainHandler.post {
                if (activeDecisionSink === decision) {
                    pendingAdmission = null
                    activeDecisionSink = null
                }
            }
            return allowed
        }
    }

    private fun dismissPendingAdmission(accept: Boolean) {
        val sink = activeDecisionSink
        pendingAdmission = null
        activeDecisionSink = null
        sink?.invoke(accept)
    }

    fun updateDeviceName(name: String) {
        val cleaned = name.trim().ifBlank { Build.MODEL ?: "Android" }
        deviceName = cleaned
        prefs.edit().putString("deviceName", cleaned).apply()
    }

    fun saveSecurityPreferences(
        nextAuthMode: String,
        nextPairingPolicy: String,
        nextPassword: String,
        nextPairedOnly: Boolean,
        nextAdmission: String,
    ) {
        authMode = nextAuthMode
        pairingPolicy = nextPairingPolicy
        password = nextPassword
        pairedOnly = nextPairedOnly
        admission = nextAdmission
        prefs.edit()
            .putString("hostAuthMode", nextAuthMode)
            .putString("hostPairingPolicy", nextPairingPolicy)
            .putString("hostPassword", nextPassword)
            .putBoolean("hostPairedOnly", nextPairedOnly)
            .putString("hostAdmission", nextAdmission)
            .apply()
    }

    fun buildConfigJson(audioEnabled: Boolean, clipboardEnabled: Boolean): String = JSONObject()
        .put("data_dir", dataDir)
        .put("device_name", deviceName)
        .put("auth_mode", authMode)
        .put("pairing_policy", pairingPolicy)
        .put("password", password)
        .put("audio_enabled", audioEnabled)
        .put("clipboard_enabled", clipboardEnabled)
        .put("paired_only", pairedOnly)
        .put("admission", admission)
        .toString()

    fun refreshPermissions() {
        accessibilityGranted = RemoventAccessibilityService.isEnabled(app)
        imeEnabled = RemoventImeService.isEnabled(app)
        imeSelected = RemoventImeService.isSelected(app)
        shizukuInstalled = ShizukuDispatcher.isInstalled(app)
        shizukuAuthorized = shizukuInstalled && ShizukuDispatcher.isAuthorized()
        NativeBridge.nativeHostSetPermissions(RemoventHostService.hasProjectionPermission, accessibilityGranted)
    }

    fun refreshState() {
        runCatching {
            val obj = JSONObject(NativeBridge.nativeHostStatus())
            status = HostUiStatus(
                running = obj.optBoolean("running"),
                listening = obj.optBoolean("listening"),
                relayConnected = obj.optBoolean("relay_connected"),
                relayError = obj.optString("relay_error").takeIf { it.isNotEmpty() && it != "null" },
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
        refreshInvitation()
        refreshRelayConfig()
    }

    fun refreshInvitation() {
        runCatching {
            parseInvitation(JSONObject(NativeBridge.nativeHostInvitationStatus(dataDir)))
        }
    }

    fun generateInvitation() {
        runCatching {
            val obj = JSONObject(NativeBridge.nativeHostGenerateInvitation(dataDir))
            val err = obj.optString("error")
            if (err.isNotEmpty() && err != "null") {
                hostErrorText = err
            } else {
                parseInvitation(obj)
            }
        }
    }

    fun revokeInvitation() {
        NativeBridge.nativeHostRevokeInvitation(dataDir)
        invitation = HostInvitationState()
    }

    fun tickInvitationCountdown() {
        val current = invitation
        if (!current.active) return
        val nowUnix = System.currentTimeMillis() / 1000L
        val rem = current.expiresAtUnix - nowUnix
        if (rem <= 0L) {
            refreshInvitation()
        } else if (rem != current.remainingSecs) {
            invitation = current.copy(remainingSecs = rem)
        }
    }

    private fun parseInvitation(obj: JSONObject) {
        val active = obj.optBoolean("active", false)
        invitation = if (active) {
            HostInvitationState(
                active = true,
                code = obj.optString("code"),
                locator = obj.optString("locator"),
                expiresAtUnix = obj.optLong("expires_at_unix", 0L),
                remainingSecs = obj.optLong("remaining_secs", 0L),
            )
        } else {
            HostInvitationState()
        }
    }

    fun loadOtpSetup(regenerate: Boolean = false) {
        runCatching {
            val obj = JSONObject(NativeBridge.nativeHostOtpSetup(dataDir, deviceName, regenerate))
            val err = obj.optString("error").takeIf { it.isNotEmpty() && it != "null" }
            otpSetup = HostOtpSetup(
                secret = obj.optString("secret"),
                uri = obj.optString("uri"),
                qrWidth = obj.optInt("qr_width", 0),
                qrModules = obj.optString("qr_modules"),
                error = err,
            )
        }
    }

    fun refreshRelayConfig() {
        runCatching {
            val obj = JSONObject(NativeBridge.nativeHostLoadRelay(dataDir))
            relayConfig = HostRelayConfig(
                enabled = obj.optBoolean("enabled", false),
                server = obj.optString("server"),
                transport = obj.optString("transport", "websocket"),
                room = obj.optString("room"),
                hasToken = obj.optBoolean("has_token", false),
                serverName = obj.optString("server_name"),
                acceptInvalidCertificate = obj.optBoolean("accept_invalid_certificate", false),
                serverFingerprint = obj.optString("server_fingerprint"),
            )
        }
    }

    fun saveRelayConfig(
        enabled: Boolean,
        server: String,
        transport: String,
        room: String,
        token: String,
        replaceToken: Boolean,
        serverName: String,
        acceptInvalidCertificate: Boolean,
    ): String? {
        val payload = JSONObject()
            .put("enabled", enabled)
            .put("server", server.trim())
            .put("transport", transport)
            .put("room", room.trim())
            .put("token", token)
            .put("replace_token", replaceToken)
            .put("server_name", serverName.trim())
            .put("accept_invalid_certificate", acceptInvalidCertificate)
            .toString()
        val err = NativeBridge.nativeHostSaveRelay(dataDir, payload)
        if (err.isNullOrBlank()) {
            refreshRelayConfig()
        }
        return err?.takeIf { it.isNotBlank() }
    }

    fun kickController() {
        NativeBridge.nativeHostKickController()
        refreshState()
    }

    fun setPeerAutomation(fpHex: String, allowed: Boolean) {
        NativeBridge.nativeHostSetPeerAutomation(dataDir, fpHex, allowed)
        refreshState()
    }

    fun removePeer(fpHex: String) {
        NativeBridge.nativeHostRemovePeer(dataDir, fpHex)
        refreshState()
    }

    fun stopService() {
        app.startService(
            Intent(app, RemoventHostService::class.java).apply { action = RemoventHostService.ACTION_STOP },
        )
        refreshState()
    }
}
