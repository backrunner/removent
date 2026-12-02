package com.alkinum.removent.ui

import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import com.alkinum.removent.bridge.NativeBridge
import org.json.JSONArray
import java.net.InetAddress

object DiscoveryDeduplicator {
    fun normalizeHostKey(raw: String): String {
        val trimmed = raw.trim().trimStart('[').trimEnd(']').trimEnd('.').lowercase()
        val zoneIdx = trimmed.indexOf('%')
        val withoutZone = if (zoneIdx > 0) trimmed.substring(0, zoneIdx) else trimmed
        return withoutZone
    }

    fun visible(
        discovered: List<DiscoveredHost>,
        bookmarks: List<Bookmark>,
    ): List<DiscoveredHost> {
        val seenKeys = HashSet<String>()
        val result = ArrayList<DiscoveredHost>(discovered.size)
        for (item in discovered) {
            val matchesSaved = bookmarks.any { bm ->
                if (bm.relay != null || bm.protocol != item.protocol || bm.port != item.port) {
                    false
                } else {
                    val savedKey = normalizeHostKey(bm.host)
                    val itemKey = normalizeHostKey(item.host)
                    savedKey == itemKey || item.advertisedHosts.any { normalizeHostKey(it) == savedKey }
                }
            }
            if (matchesSaved) continue
            val dedupKey = "${item.protocol.wireName}:${normalizeHostKey(item.host)}:${item.port}"
            if (seenKeys.add(dedupKey)) {
                result.add(item)
            }
        }
        return result.sortedBy { it.name.lowercase() }
    }
}

class LanDiscoveryHelper(
    private val nsdManager: NsdManager?,
    private val wifiManager: WifiManager?,
    private val postMain: (Runnable) -> Unit,
    private val onFound: (DiscoveredHost) -> Unit,
    private val onLost: (String) -> Unit,
) {
    private data class BrowserBinding(
        val serviceType: String,
        val protocol: ConnectionProtocol,
        val listener: NsdManager.DiscoveryListener,
    )

    private val browsers = ArrayList<BrowserBinding>()
    private var multicastLock: WifiManager.MulticastLock? = null
    private var pendingLocator: String? = null
    private var pendingCallbacks: Pair<(String, Int) -> Unit, (String) -> Unit>? = null
    private val knownServices = LinkedHashMap<String, DiscoveredHost>()

    fun start(removent: Boolean, vnc: Boolean, rdp: Boolean) {
        stop()
        val mgr = nsdManager ?: return
        val targets = buildList {
            if (removent) add("_removent._udp." to ConnectionProtocol.Removent)
            if (vnc) add("_rfb._tcp." to ConnectionProtocol.Vnc)
            if (rdp) {
                add("_rdp._tcp." to ConnectionProtocol.Rdp)
                add("_ms-wbt-server._tcp." to ConnectionProtocol.Rdp)
            }
        }
        if (targets.isEmpty()) return

        runCatching {
            val lock = wifiManager?.createMulticastLock("Removent:ClientDiscovery")?.apply {
                setReferenceCounted(false)
                acquire()
            }
            multicastLock = lock
        }

        for ((serviceType, protocol) in targets) {
            val listener = createListener(mgr, serviceType, protocol)
            browsers.add(BrowserBinding(serviceType, protocol, listener))
            runCatching { mgr.discoverServices(serviceType, NsdManager.PROTOCOL_DNS_SD, listener) }
        }
    }

    private fun createListener(
        mgr: NsdManager,
        serviceType: String,
        protocol: ConnectionProtocol,
    ): NsdManager.DiscoveryListener = object : NsdManager.DiscoveryListener {
        override fun onDiscoveryStarted(regType: String) {}
        override fun onDiscoveryStopped(type: String) {}
        override fun onStartDiscoveryFailed(type: String, errorCode: Int) {}
        override fun onStopDiscoveryFailed(type: String, errorCode: Int) {}

        override fun onServiceLost(serviceInfo: NsdServiceInfo) {
            val key = "$serviceType|${serviceInfo.serviceName}"
            postMain(Runnable {
                knownServices.remove(key)
                onLost(key)
            })
        }

        override fun onServiceFound(serviceInfo: NsdServiceInfo) {
            resolveServiceInfo(mgr, serviceInfo) { resolved ->
                val rawAddrs = extractAddresses(resolved)
                if (rawAddrs.isEmpty()) return@resolveServiceInfo
                val filteredHost = if (protocol == ConnectionProtocol.Removent) {
                    val arr = JSONArray(rawAddrs).toString()
                    NativeBridge.nativeDiscoveryHost(arr)?.takeIf { it.isNotBlank() } ?: return@resolveServiceInfo
                } else {
                    rawAddrs.first()
                }
                val attrs = extractAttributes(resolved)
                val friendlyName = attrs["name"]?.takeIf { it.isNotBlank() } ?: resolved.serviceName
                val pairLocator = attrs["pair"]?.takeIf { it.length == 6 }
                val pairExp = attrs["pair-exp"]?.toLongOrNull() ?: 0L
                val key = "$serviceType|${resolved.serviceName}"
                val port = resolved.port.takeIf { it > 0 } ?: protocol.defaultPort
                val item = DiscoveredHost(
                    name = friendlyName,
                    serviceName = key,
                    protocol = protocol,
                    host = filteredHost,
                    port = port,
                    pairingLocator = pairLocator,
                    pairingExpiresAt = pairExp,
                    advertisedHosts = rawAddrs,
                )
                postMain(Runnable {
                    knownServices[key] = item
                    checkPendingLocator(item)
                    onFound(item)
                })
            }
        }
    }

    private fun resolveServiceInfo(
        mgr: NsdManager,
        info: NsdServiceInfo,
        onResolved: (NsdServiceInfo) -> Unit,
    ) {
        @Suppress("DEPRECATION")
        mgr.resolveService(
            info,
            object : NsdManager.ResolveListener {
                override fun onResolveFailed(serviceInfo: NsdServiceInfo, code: Int) {}
                override fun onServiceResolved(resolved: NsdServiceInfo) {
                    onResolved(resolved)
                }
            },
        )
    }

    private fun extractAddresses(info: NsdServiceInfo): List<String> {
        val addrs = ArrayList<String>()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            info.hostAddresses.mapNotNullTo(addrs) { it.hostAddress?.takeIf(String::isNotBlank) }
        }
        @Suppress("DEPRECATION")
        val single: InetAddress? = info.host
        single?.hostAddress?.takeIf { it.isNotBlank() && it !in addrs }?.let(addrs::add)
        return addrs
    }

    private fun extractAttributes(info: NsdServiceInfo): Map<String, String> {
        val out = HashMap<String, String>()
        info.attributes?.forEach { (k, v) ->
            if (v != null) {
                out[k] = String(v, Charsets.UTF_8)
            }
        }
        return out
    }

    private fun checkPendingLocator(item: DiscoveredHost) {
        val target = pendingLocator ?: return
        val callbacks = pendingCallbacks ?: return
        val nowUnix = System.currentTimeMillis() / 1000L
        if (item.protocol == ConnectionProtocol.Removent &&
            item.pairingLocator == target &&
            (item.pairingExpiresAt == 0L || item.pairingExpiresAt > nowUnix)
        ) {
            pendingLocator = null
            pendingCallbacks = null
            callbacks.first(item.host, item.port)
        }
    }

    fun resolvePairing(
        locator: String,
        onResolved: (String, Int) -> Unit,
        onError: (String) -> Unit,
    ) {
        val nowUnix = System.currentTimeMillis() / 1000L
        val matches = knownServices.values.filter {
            it.protocol == ConnectionProtocol.Removent &&
                it.pairingLocator == locator &&
                (it.pairingExpiresAt == 0L || it.pairingExpiresAt > nowUnix)
        }
        if (matches.size == 1) {
            onResolved(matches[0].host, matches[0].port)
            return
        }
        if (matches.size > 1) {
            onError("Ambiguous pairing code")
            return
        }
        if (nsdManager == null) {
            onError("LAN discovery unavailable")
            return
        }
        pendingLocator = locator
        pendingCallbacks = onResolved to onError
        postMain(Runnable {
            if (pendingLocator == locator) {
                // Keep waiting via active discovery until timeout in Rust (~15s).
            }
        })
    }

    fun clearPendingPairing() {
        pendingLocator = null
        pendingCallbacks = null
    }

    fun stop() {
        clearPendingPairing()
        for (binding in browsers) {
            runCatching { nsdManager?.stopServiceDiscovery(binding.listener) }
        }
        browsers.clear()
        knownServices.clear()
        multicastLock?.let { if (it.isHeld) runCatching { it.release() } }
        multicastLock = null
    }
}
