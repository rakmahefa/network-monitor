package com.networkmonitor.android

import android.net.NetworkCapabilities
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class NetworkSelectionTest {
    private val ifaces = listOf("eth0", "wlan0", "wwan0")
    private val networks = listOf("Maison")

    private fun state(
        activeIface: String = "wlan0",
        transport: Int = NetworkCapabilities.TRANSPORT_WIFI,
        ssid: String = "",
        wifiIface: String = "wlan0",
    ) = NetworkState(activeIface, transport, ssid, wifiIface)

    private fun resolve(
        auto: Boolean = true,
        iface: String? = null,
        ssid: String? = null,
        known: List<String> = ifaces,
        available: List<String> = ifaces,
        networks: List<String> = this.networks,
        state: NetworkState = state(),
        defaultIface: String? = "wlan0",
    ) = NetworkSelectionPolicy.resolve(
        autoNetwork = auto,
        explicitIface = iface,
        explicitSsid = ssid,
        knownNames = known,
        ifaces = available,
        networks = networks,
        state = state,
        defaultIface = defaultIface,
    )

    @Test
    fun automaticPrefersKnownActiveSsid() {
        val selection = resolve(state = state(ssid = "Maison"))
        assertEquals("Maison", selection.ssid)
        assertNull(selection.iface)
    }

    @Test
    fun unknownSsidFallsBackToWifiHardwareInterface() {
        val selection = resolve(state = state(ssid = "Bureau"))
        assertEquals("wlan0", selection.iface)
        assertNull(selection.ssid)
    }

    @Test
    fun hiddenWifiSelectsWifiInterface() {
        val selection = resolve(state = state(ssid = ""))
        assertEquals("wlan0", selection.iface)
        assertNull(selection.ssid)
    }

    @Test
    fun cellularSelectsMobileInterface() {
        val selection = resolve(
            state = state(
                activeIface = "wwan0",
                transport = NetworkCapabilities.TRANSPORT_CELLULAR,
                ssid = "",
                wifiIface = "",
            ),
            defaultIface = "wwan0",
        )
        assertEquals("wwan0", selection.iface)
        assertNull(selection.ssid)
    }

    @Test
    fun ethernetUsesDefaultRouteThenFirstKnownInterface() {
        val ethernet = state(
            activeIface = "eth0",
            transport = NetworkCapabilities.TRANSPORT_ETHERNET,
            ssid = "",
            wifiIface = "",
        )
        assertEquals("eth0", resolve(state = ethernet, defaultIface = "eth0").iface)
        assertEquals("eth0", resolve(state = ethernet, defaultIface = "tun0").iface)
    }

    @Test
    fun noRealInterfaceLeavesSelectionEmpty() {
        val ethernet = state(
            activeIface = "",
            transport = TRANSPORT_UNKNOWN,
            ssid = "",
            wifiIface = "",
        )
        val selection = resolve(
            known = emptyList(),
            available = listOf("réseau"),
            state = ethernet,
            defaultIface = null,
        )
        assertNull(selection.iface)
        assertNull(selection.ssid)
    }

    @Test
    fun explicitSelectionIsValidatedAndIgnoresAutoResolution() {
        val active = state(ssid = "Maison")
        val explicit = resolve(auto = false, iface = "eth0", ssid = "Maison", state = active)
        assertEquals("eth0", explicit.iface)
        assertEquals("Maison", explicit.ssid)
        val unknown = resolve(auto = false, iface = "eth9", ssid = "Inconnu", state = active)
        assertNull(unknown.iface)
        assertNull(unknown.ssid)
        val all = resolve(auto = false, state = active)
        assertNull(all.iface)
        assertNull(all.ssid)
    }

    @Test
    fun returningToAutoIgnoresStaleExplicitFields() {
        val mobile = state(
            activeIface = "wwan0",
            transport = NetworkCapabilities.TRANSPORT_CELLULAR,
            ssid = "",
            wifiIface = "",
        )
        val selection = resolve(
            auto = true,
            iface = "eth0",
            ssid = "Maison",
            state = mobile,
            defaultIface = "wwan0",
        )
        assertEquals("wwan0", selection.iface)
        assertNull(selection.ssid)
    }

    @Test
    fun activeLabelFollowsSamePriority() {
        assertEquals("Maison", NetworkSelectionPolicy.activeLabel(state(ssid = "Maison")))
        assertEquals("SSID masqué", NetworkSelectionPolicy.activeLabel(state(ssid = "")))
        assertEquals(
            "Données mobiles",
            NetworkSelectionPolicy.activeLabel(
                state(
                    activeIface = "wwan0",
                    transport = NetworkCapabilities.TRANSPORT_CELLULAR,
                    ssid = "",
                    wifiIface = "",
                ),
            ),
        )
        assertEquals(
            "Hors Wi-Fi",
            NetworkSelectionPolicy.activeLabel(
                state(
                    activeIface = "eth0",
                    transport = NetworkCapabilities.TRANSPORT_ETHERNET,
                    ssid = "",
                    wifiIface = "",
                ),
            ),
        )
    }

    @Test
    fun summaryTotalsExcludeSharingAndGroupByLabel() {
        val facts = listOf(
            TrafficFact("a", "Maison", "wlan0", 70, 30),
            TrafficFact("a", "Maison", "ap0", 500, 500),
            TrafficFact("b", "Données mobiles", "wwan0", 10, 5),
            TrafficFact("c", "Hors Wi-Fi", "eth0", 1, 1),
            TrafficFact("d", "", "eth1", 2, 3),
        )
        val totals = NetworkSummary.totals(facts, setOf("ap0"))
        assertEquals(
            mapOf("Maison" to 100L, "Données mobiles" to 15L, "Hors Wi-Fi" to 7L),
            totals,
        )
        assertEquals(100L, NetworkSummary.bytesFor(totals, "Maison"))
        assertEquals(0L, NetworkSummary.bytesFor(totals, "Inconnu"))
    }
}
