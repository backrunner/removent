package com.alkinum.removent.ui

import org.json.JSONObject

enum class AppTab {
    Connections,
    ThisDevice,
    Settings,
}

enum class TouchMode(val key: String) {
    Direct("direct"),
    Trackpad("trackpad"),
    TouchScreen("native_touch"),
}

enum class ConnectionProtocol(val wireName: String, val title: String, val defaultPort: Int) {
    Removent("removent", "Removent", 48688),
    Vnc("vnc", "VNC", 5900),
    Rdp("rdp", "RDP", 3389);

    companion object {
        fun fromWire(value: String): ConnectionProtocol =
            entries.firstOrNull { it.wireName.equals(value, ignoreCase = true) } ?: Removent
    }
}

enum class VideoQuality(val wireName: String) {
    Low("low"),
    Standard("standard"),
    High("high"),
    Ultra("ultra");

    companion object {
        fun fromWire(value: String): VideoQuality =
            entries.firstOrNull { it.wireName.equals(value, ignoreCase = true) } ?: Standard
    }
}

enum class MobileSystemAction(val wireName: String) {
    Back("back"),
    Home("home"),
    Recents("recents"),
    Notifications("notifications"),
    QuickSettings("quick_settings"),
    Lock("lock_screen"),
    VolumeUp("volume_up"),
    VolumeDown("volume_down"),
    RotateScreen("rotate_screen"),
}

data class RelayConfig(
    val endpoint: String = "",
    val transport: String = "websocket",
    val serverFingerprint: String = "",
    val hostFingerprint: String = "",
    val serverName: String = "",
    val acceptInvalidCertificate: Boolean = false,
) {
    fun toJson(): JSONObject = JSONObject()
        .put("endpoint", endpoint.trim())
        .put("transport", transport)
        .put("server_fingerprint", serverFingerprint.trim())
        .put("host_fingerprint", hostFingerprint.trim())
        .put("server_name", serverName.trim())
        .put("accept_invalid_certificate", acceptInvalidCertificate)

    companion object {
        fun fromJson(obj: JSONObject?): RelayConfig? {
            obj ?: return null
            val endpoint = obj.optString("endpoint")
            if (endpoint.isBlank()) return null
            return RelayConfig(
                endpoint = endpoint,
                transport = obj.optString("transport", "websocket"),
                serverFingerprint = obj.optString("server_fingerprint"),
                hostFingerprint = obj.optString("host_fingerprint"),
                serverName = obj.optString("server_name"),
                acceptInvalidCertificate = obj.optBoolean("accept_invalid_certificate", false),
            )
        }
    }
}

data class WakeOnLanConfig(
    val macAddress: String,
    val destination: String = "255.255.255.255",
    val port: Int = 9,
) {
    companion object {
        fun fromJson(obj: JSONObject?): WakeOnLanConfig? {
            obj ?: return null
            val mac = obj.optString("mac_address")
            if (mac.isBlank()) return null
            return WakeOnLanConfig(
                macAddress = mac,
                destination = obj.optString("destination", "255.255.255.255"),
                port = obj.optInt("port", 9),
            )
        }
    }
}

data class Bookmark(
    val id: String,
    val name: String,
    val protocol: ConnectionProtocol,
    val host: String,
    val port: Int,
    val username: String,
    val domain: String,
    val videoQuality: VideoQuality,
    val acceptInvalidCert: Boolean,
    val relay: RelayConfig? = null,
    val wakeOnLan: WakeOnLanConfig? = null,
    val passwordHint: Boolean = false,
    val credentialsReviewRequired: Boolean = false,
) {
    val displayTitle: String
        get() = name.ifBlank { if (relay != null) host else "$host:$port" }

    val detailText: String
        get() = if (relay != null) host else "$host:$port"
}

data class NativeCredentialItem(
    val host: List<Int>,
    val mode: String,
    val username: String,
    val password: String,
    val remember: Boolean,
)

data class ConnectionDraft(
    val bookmarkId: String? = null,
    val protocol: ConnectionProtocol = ConnectionProtocol.Removent,
    val name: String = "",
    val host: String = "",
    val port: String = "48688",
    val videoQuality: VideoQuality = VideoQuality.Standard,
    val useRelay: Boolean = false,
    val relayEndpoint: String = "",
    val relayTransport: String = "websocket",
    val relayServerName: String = "",
    val verifyRelayCertificate: Boolean = true,
    val relayServerFingerprint: String = "",
    val relayHostFingerprint: String = "",
    val username: String = "",
    val password: String = "",
    val domain: String = "",
    val acceptInvalidCert: Boolean = false,
    val hasSavedPassword: Boolean = false,
    val replaceSavedPassword: Boolean = false,
    val saveConnection: Boolean = true,
    val rememberAfterPairing: Boolean = true,
    val initialPairingFocus: Boolean = false,
) {
    val isPairingCode: Boolean
        get() = protocol == ConnectionProtocol.Removent && PairingCodeHelper.parseInvitation(host) != null

    val credentialId: String?
        get() = if (bookmarkId != null && hasSavedPassword && !replaceSavedPassword && password.isEmpty()) {
            bookmarkId
        } else {
            null
        }

    val title: String
        get() {
            val trimmed = name.trim()
            if (trimmed.isNotEmpty()) return trimmed
            val h = host.trim()
            if (h.isNotEmpty()) return h
            return protocol.title
        }

    fun toRequestJson(audio: Boolean, clipboard: Boolean): JSONObject {
        val parsedPort = if (useRelay || isPairingCode) 0 else (port.toIntOrNull() ?: protocol.defaultPort)
        val obj = JSONObject()
            .put("protocol", protocol.wireName)
            .put("host", host.trim())
            .put("port", parsedPort)
            .put("username", username.trim())
            .put("password", password)
            .put("domain", domain.trim())
            .put("accept_invalid_certificate", acceptInvalidCert)
            .put("video_quality", videoQuality.wireName)
            .put("audio", audio)
            .put("clipboard", clipboard)
        if (protocol == ConnectionProtocol.Removent && useRelay) {
            obj.put(
                "relay",
                RelayConfig(
                    endpoint = relayEndpoint,
                    transport = relayTransport,
                    serverFingerprint = relayServerFingerprint,
                    hostFingerprint = relayHostFingerprint,
                    serverName = relayServerName,
                    acceptInvalidCertificate = !verifyRelayCertificate,
                ).toJson(),
            )
        }
        return obj
    }

    companion object {
        fun fromBookmark(bm: Bookmark): ConnectionDraft = ConnectionDraft(
            bookmarkId = bm.id,
            protocol = bm.protocol,
            name = bm.name,
            host = bm.host,
            port = bm.port.toString(),
            videoQuality = bm.videoQuality,
            useRelay = bm.relay != null,
            relayEndpoint = bm.relay?.endpoint ?: "",
            relayTransport = bm.relay?.transport ?: "websocket",
            relayServerName = bm.relay?.serverName ?: "",
            verifyRelayCertificate = !(bm.relay?.acceptInvalidCertificate ?: false),
            relayServerFingerprint = bm.relay?.serverFingerprint ?: "",
            relayHostFingerprint = bm.relay?.hostFingerprint ?: "",
            username = bm.username,
            domain = bm.domain,
            acceptInvalidCert = bm.acceptInvalidCert,
            hasSavedPassword = bm.passwordHint || bm.credentialsReviewRequired,
            replaceSavedPassword = false,
            saveConnection = true,
        )

        fun fromDiscovered(device: DiscoveredHost): ConnectionDraft = ConnectionDraft(
            protocol = device.protocol,
            name = device.name,
            host = device.host,
            port = device.port.toString(),
            saveConnection = true,
        )
    }
}

data class DiscoveredHost(
    val name: String,
    val serviceName: String,
    val protocol: ConnectionProtocol,
    val host: String,
    val port: Int,
    val pairingLocator: String? = null,
    val pairingExpiresAt: Long = 0L,
    val advertisedHosts: List<String> = emptyList(),
)

data class PairedPeer(
    val fingerprint: String,
    val name: String,
    val shortFp: String,
    val trusted: Boolean,
    val automationAllowed: Boolean,
)

data class HostUiStatus(
    val running: Boolean = false,
    val listening: Boolean = false,
    val relayConnected: Boolean = false,
    val relayError: String? = null,
    val pairingPin: String? = null,
    val activePeerName: String? = null,
    val activePeerFp16: String? = null,
    val codec: String? = null,
    val deviceId: String = "",
    val deviceFingerprint: String = "",
)

data class HostInvitationState(
    val active: Boolean = false,
    val code: String = "",
    val locator: String = "",
    val expiresAtUnix: Long = 0L,
    val remainingSecs: Long = 0L,
)

data class HostOtpSetup(
    val secret: String = "",
    val uri: String = "",
    val qrWidth: Int = 0,
    val qrModules: String = "",
    val error: String? = null,
)

data class HostRelayConfig(
    val enabled: Boolean = false,
    val server: String = "",
    val transport: String = "websocket",
    val room: String = "",
    val hasToken: Boolean = false,
    val serverName: String = "",
    val acceptInvalidCertificate: Boolean = false,
    val serverFingerprint: String = "",
)

data class CertificatePromptState(
    val id: String,
    val destination: String,
    val relay: Boolean,
)

data class AdmissionRequest(
    val peerName: String,
    val fp16: String,
    val expiresAtMs: Long,
    val onDecision: (Boolean) -> Unit,
)

object PairingCodeHelper {
    fun parseInvitation(input: String): Pair<String, String>? {
        val digits = input.filter { it != '-' && !it.isWhitespace() }
        if (digits.length != 12 || !digits.all { it in '0'..'9' }) return null
        return digits.substring(0, 6) to digits.substring(6, 12)
    }

    fun formatPin(pin: String): String {
        val digits = pin.filter { it in '0'..'9' }
        return if (digits.length == 6) "${digits.substring(0, 3)} ${digits.substring(3, 6)}" else pin
    }

    fun formatInvitation(code: String): String {
        val digits = code.filter { it in '0'..'9' }
        return if (digits.length == 12) "${digits.substring(0, 6)} ${digits.substring(6, 12)}" else code
    }
}

object NormalizedCoordinateHelper {
    fun normalizePoint(px: Float, py: Float, width: Float, height: Float): Pair<Int, Int> {
        if (width <= 0f || height <= 0f) return 0 to 0
        val nx = (px / width).coerceIn(0f, 1f)
        val ny = (py / height).coerceIn(0f, 1f)
        return (nx * 65535f).toInt().coerceIn(0, 65535) to (ny * 65535f).toInt().coerceIn(0, 65535)
    }
}
