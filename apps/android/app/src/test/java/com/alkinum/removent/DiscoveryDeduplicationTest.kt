package com.alkinum.removent

import com.alkinum.removent.ui.Bookmark
import com.alkinum.removent.ui.ConnectionProtocol
import com.alkinum.removent.ui.DiscoveredHost
import com.alkinum.removent.ui.DiscoveryDeduplicator
import com.alkinum.removent.ui.PairingCodeHelper
import com.alkinum.removent.ui.RelayConfig
import com.alkinum.removent.ui.VideoQuality
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class DiscoveryDeduplicationTest {
    private fun bookmark(
        id: String,
        protocol: ConnectionProtocol = ConnectionProtocol.Removent,
        host: String,
        port: Int = 48688,
        relay: RelayConfig? = null,
    ) = Bookmark(
        id = id,
        name = id,
        protocol = protocol,
        host = host,
        port = port,
        username = "",
        domain = "",
        videoQuality = VideoQuality.Standard,
        acceptInvalidCert = false,
        relay = relay,
    )

    @Test
    fun normalizesHostsAcrossIpv6ZonesAndTrailingDots() {
        assertEquals("fe80::1", DiscoveryDeduplicator.normalizeHostKey("[fe80::1%wlan0]"))
        assertEquals("office-mac.local", DiscoveryDeduplicator.normalizeHostKey(" Office-Mac.local. "))
    }

    @Test
    fun filtersSavedDirectBookmarksButKeepsRelayedAndDistinctProtocols() {
        val bookmarks = listOf(
            bookmark(id = "direct-ipv4", host = "192.168.1.20", port = 48688),
            bookmark(
                id = "relayed-mac",
                host = "studio-fp",
                port = 48688,
                relay = RelayConfig(endpoint = "wss://relay.example.com"),
            ),
            bookmark(id = "vnc-port-diff", protocol = ConnectionProtocol.Vnc, host = "192.168.1.30", port = 5901),
        )

        val discovered = listOf(
            // Matches saved direct bookmark via advertisedHosts -> hidden
            DiscoveredHost(
                name = "MacBook Pro",
                serviceName = "macbook._removent._tcp",
                protocol = ConnectionProtocol.Removent,
                host = "macbook.local",
                port = 48688,
                advertisedHosts = listOf("192.168.1.20", "fe80::2"),
            ),
            // Same primary host as a relay bookmark -> stays visible for LAN direct access
            DiscoveredHost(
                name = "zeta-workstation",
                serviceName = "studio-1",
                protocol = ConnectionProtocol.Removent,
                host = "studio-fp",
                port = 48688,
            ),
            // Duplicate of zeta-workstation on same protocol/host/port -> deduplicated
            DiscoveredHost(
                name = "zeta-dup",
                serviceName = "studio-2",
                protocol = ConnectionProtocol.Removent,
                host = "STUDIO-FP.",
                port = 48688,
            ),
            // Same host as VNC bookmark but different port -> visible and sorted before zeta
            DiscoveredHost(
                name = "Alpha VNC",
                serviceName = "alpha-vnc",
                protocol = ConnectionProtocol.Vnc,
                host = "192.168.1.30",
                port = 5900,
            ),
        )

        val visible = DiscoveryDeduplicator.visible(discovered, bookmarks)
        assertEquals(listOf("Alpha VNC", "zeta-workstation"), visible.map { it.name })
    }

    @Test
    fun parsesAndFormatsPairingAndInvitationCodes() {
        assertEquals("123456" to "789012", PairingCodeHelper.parseInvitation("123456 789012"))
        assertEquals("123456" to "789012", PairingCodeHelper.parseInvitation("123456-789012"))
        assertNull(PairingCodeHelper.parseInvitation("123456"))
        assertNull(PairingCodeHelper.parseInvitation("12345678901a"))
        assertEquals("123 456", PairingCodeHelper.formatPin("123456"))
        assertEquals("123456 789012", PairingCodeHelper.formatInvitation("123456789012"))
    }
}
