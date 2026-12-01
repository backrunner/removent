package com.alkinum.removent.ui

import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo

enum class TouchMode(val key: String) {
    Direct("direct"),
    Trackpad("trackpad"),
    TouchScreen("native_touch"),
}

enum class MobileSystemAction(val wireName: String) {
    Back("back"),
    Home("home"),
    Recents("recents"),
    Notifications("notifications"),
    Lock("lock_screen"),
}

data class Bookmark(
    val id: String,
    val name: String,
    val protocol: String,
    val host: String,
    val port: Int,
    val username: String,
    val videoQuality: String,
    val acceptInvalidCert: Boolean,
)

data class DiscoveredHost(
    val name: String,
    val serviceName: String,
    val host: String,
    val port: Int,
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
    val pairingPin: String? = null,
    val activePeerName: String? = null,
    val activePeerFp16: String? = null,
    val codec: String? = null,
    val deviceId: String = "",
    val deviceFingerprint: String = "",
)

data class CertificatePromptState(val destination: String, val relay: Boolean)
data class AdmissionRequest(val peerName: String, val fp16: String, val onDecision: (Boolean) -> Unit)

object NormalizedCoordinateHelper {
    fun normalizePoint(px: Float, py: Float, width: Float, height: Float): Pair<Int, Int> {
        if (width <= 0f || height <= 0f) return 0 to 0
        val nx = (px / width).coerceIn(0f, 1f)
        val ny = (py / height).coerceIn(0f, 1f)
        return (nx * 65535f).toInt().coerceIn(0, 65535) to (ny * 65535f).toInt().coerceIn(0, 65535)
    }
}

class LanDiscoveryHelper(
    private val nsdManager: NsdManager?,
    private val postMain: (Runnable) -> Unit,
    private val onFound: (DiscoveredHost) -> Unit,
    private val onLost: (String) -> Unit,
) {
    private var discoveryListener: NsdManager.DiscoveryListener? = null

    fun start() {
        val mgr = nsdManager ?: return
        val listener = object : NsdManager.DiscoveryListener {
            override fun onDiscoveryStarted(regType: String) {}
            override fun onDiscoveryStopped(serviceType: String) {}
            override fun onStartDiscoveryFailed(serviceType: String, errorCode: Int) {}
            override fun onStopDiscoveryFailed(serviceType: String, errorCode: Int) {}
            override fun onServiceLost(serviceInfo: NsdServiceInfo) {
                postMain(Runnable { onLost(serviceInfo.serviceName) })
            }

            override fun onServiceFound(serviceInfo: NsdServiceInfo) {
                @Suppress("DEPRECATION")
                mgr.resolveService(
                    serviceInfo,
                    object : NsdManager.ResolveListener {
                        override fun onResolveFailed(info: NsdServiceInfo, code: Int) {}
                        override fun onServiceResolved(resolved: NsdServiceInfo) {
                            val host = resolved.host?.hostAddress ?: return
                            val item = DiscoveredHost(
                                name = resolved.serviceName,
                                serviceName = resolved.serviceName,
                                host = host,
                                port = resolved.port.takeIf { it > 0 } ?: 48688,
                            )
                            postMain(Runnable { onFound(item) })
                        }
                    },
                )
            }
        }
        discoveryListener = listener
        runCatching { mgr.discoverServices("_removent._udp.", NsdManager.PROTOCOL_DNS_SD, listener) }
    }

    fun resolvePairing(
        locator: String,
        onResolved: (String, Int) -> Unit,
        onError: (String) -> Unit,
    ) {
        val mgr = nsdManager ?: run {
            onError("NsdManager unavailable")
            return
        }
        val info = NsdServiceInfo().apply {
            serviceName = locator
            serviceType = "_removent._udp"
        }
        @Suppress("DEPRECATION")
        mgr.resolveService(
            info,
            object : NsdManager.ResolveListener {
                override fun onResolveFailed(serviceInfo: NsdServiceInfo, errorCode: Int) {
                    postMain(Runnable { onError("Pairing device not found on LAN") })
                }

                override fun onServiceResolved(resolved: NsdServiceInfo) {
                    val addr = resolved.host?.hostAddress ?: return
                    val port = resolved.port
                    postMain(Runnable { onResolved(addr, port) })
                }
            },
        )
    }

    fun stop() {
        val listener = discoveryListener ?: return
        discoveryListener = null
        runCatching { nsdManager?.stopServiceDiscovery(listener) }
    }
}
