package com.networkmonitor.android

import android.net.NetworkCapabilities
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class TrafficReconciliationTest {
    private val dayKey = "2026-12-22"
    private val hour = 10
    private val nowWall = CalendarUtil.localDayStart(dayKey)!! + hour * 3_600_000L

    private fun emptyHours() =
        HashMap<String, MutableMap<Int, MutableMap<String, Pair<Long, Long>>>>()

    private fun runAppDelta(
        activeIface: String,
        ignoreInterfaces: Set<String> = emptySet(),
        sharingSet: Set<String> = emptySet(),
        bucketActive: Boolean = false,
        delta: Pair<Long, Long> = Pair(1_000L, 400L),
        elapsed: Double = 2.0,
    ): AppResult {
        val model = TrafficModel()
        val totalsApps = LinkedHashMap<String, Pair<Long, Long>>()
        val hoursModel = emptyHours()
        val appBytesByNetIface = HashMap<Pair<String, String>, Pair<Long, Long>>()
        val appRates = LinkedHashMap<String, Pair<Double, Double>>()
        val excluded = TrafficReconciliation.isActiveIfaceExcluded(
            activeIface,
            ignoreInterfaces,
            sharingSet,
        )
        val totalsUpdated = TrafficReconciliation.accumulateAppDelta(
            name = "Firefox",
            delta = delta,
            activeNetwork = "Maison",
            activeIface = activeIface,
            activeIfaceExcluded = excluded,
            bucketActive = bucketActive,
            model = model,
            totalsApps = totalsApps,
            dayKey = dayKey,
            hour = hour,
            hoursModel = hoursModel,
            appBytesByNetIface = appBytesByNetIface,
            appRates = appRates,
            elapsed = elapsed,
            nowWall = nowWall,
        )
        return AppResult(
            model = model,
            totalsApps = totalsApps,
            hoursModel = hoursModel,
            appBytesByNetIface = appBytesByNetIface,
            appRates = appRates,
            totalsUpdated = totalsUpdated,
            activeIfaceExcluded = excluded,
        )
    }

    private data class AppResult(
        val model: TrafficModel,
        val totalsApps: Map<String, Pair<Long, Long>>,
        val hoursModel: Map<String, Map<Int, Map<String, Pair<Long, Long>>>>,
        val appBytesByNetIface: Map<Pair<String, String>, Pair<Long, Long>>,
        val appRates: Map<String, Pair<Double, Double>>,
        val totalsUpdated: Boolean,
        val activeIfaceExcluded: Boolean,
    )

    @Test
    fun activeIfaceExcludedDetectsIgnoredAndSharingInterfaces() {
        assertTrue(TrafficReconciliation.isActiveIfaceExcluded("rmnet_data0", setOf("rmnet_data0"), emptySet()))
        assertTrue(TrafficReconciliation.isActiveIfaceExcluded("swlan0", emptySet(), setOf("swlan0")))
        assertFalse(TrafficReconciliation.isActiveIfaceExcluded("wlan0", setOf("rmnet_data0"), setOf("swlan0")))
        assertFalse(TrafficReconciliation.isActiveIfaceExcluded("", setOf(""), setOf("")))
    }

    @Test
    fun ignoredActiveInterfaceDoesNotFeedAppAggregates() {
        val result = runAppDelta(
            activeIface = "rmnet_data0",
            ignoreInterfaces = setOf("rmnet_data0"),
        )

        assertTrue(result.activeIfaceExcluded)
        assertFalse(result.totalsUpdated)
        assertTrue(result.model.days.isEmpty())
        assertTrue(result.model.hours.isEmpty())
        assertTrue(result.totalsApps.isEmpty())
        assertTrue(result.hoursModel.isEmpty())
        assertTrue(result.appBytesByNetIface.isEmpty())
        assertTrue(result.appRates.isEmpty())
    }

    @Test
    fun sharingActiveInterfaceDoesNotFeedAppAggregates() {
        val result = runAppDelta(
            activeIface = "swlan0",
            sharingSet = setOf("swlan0"),
        )

        assertTrue(result.activeIfaceExcluded)
        assertFalse(result.totalsUpdated)
        assertTrue(result.model.days.isEmpty())
        assertTrue(result.model.hours.isEmpty())
        assertTrue(result.totalsApps.isEmpty())
        assertTrue(result.hoursModel.isEmpty())
        assertTrue(result.appBytesByNetIface.isEmpty())
        assertTrue(result.appRates.isEmpty())
    }

    @Test
    fun activeInterfaceFeedsAllAppAggregates() {
        val result = runAppDelta(activeIface = "wlan0")

        assertFalse(result.activeIfaceExcluded)
        assertTrue(result.totalsUpdated)
        assertTrue(result.model.days.isNotEmpty())
        assertTrue(result.model.hours.isNotEmpty())
        assertEquals(Pair(1_000L, 400L), result.totalsApps["Firefox"])
        assertEquals(
            Pair(1_000L, 400L),
            result.hoursModel[dayKey]?.get(hour)?.get("Firefox"),
        )
        assertEquals(
            Pair(1_000L, 400L),
            result.appBytesByNetIface[Pair("Maison", "wlan0")],
        )
        assertEquals(Pair(500.0, 200.0), result.appRates["Firefox"])
    }

    @Test
    fun bucketCacheStillFeedsBudgetAndRatesWithoutTrafficStatsTotals() {
        val result = runAppDelta(
            activeIface = "wlan0",
            bucketActive = true,
        )

        assertFalse(result.totalsUpdated)
        assertTrue(result.model.days.isEmpty())
        assertTrue(result.model.hours.isEmpty())
        assertTrue(result.totalsApps.isEmpty())
        assertTrue(result.hoursModel.isEmpty())
        assertEquals(
            Pair(1_000L, 400L),
            result.appBytesByNetIface[Pair("Maison", "wlan0")],
        )
        assertEquals(Pair(500.0, 200.0), result.appRates["Firefox"])
    }

    @Test
    fun restLoopSkipsIgnoredAndSharingInterfaces() {
        val ignored = restResult("rmnet_data0", ignoreInterfaces = setOf("rmnet_data0"))
        assertFalse(ignored.added)
        assertTrue(ignored.model.days.isEmpty())
        assertEquals(0, ignored.labelCalls)

        val sharing = restResult("swlan0", sharingSet = setOf("swlan0"))
        assertFalse(sharing.added)
        assertTrue(sharing.model.days.isEmpty())
        assertEquals(0, sharing.labelCalls)
    }

    @Test
    fun tunnelInterfacesAreDetected() {
        assertTrue(TrafficReconciliation.isTunnel("tun0"))
        assertTrue(TrafficReconciliation.isTunnel("wg0"))
        assertTrue(TrafficReconciliation.isTunnel("tailscale0"))
        assertTrue(TrafficReconciliation.isTunnel("ztabcdef"))
        assertTrue(TrafficReconciliation.isTunnel("tap0"))
        assertFalse(TrafficReconciliation.isTunnel("eth0"))
        assertFalse(TrafficReconciliation.isTunnel("usb0"))
        assertFalse(TrafficReconciliation.isTunnel("wlan0"))
        assertFalse(TrafficReconciliation.isTunnel(""))
        assertTrue(TrafficReconciliation.isTunnel("ppp0", NetworkCapabilities.TRANSPORT_VPN))
    }

    @Test
    fun tunnelsAreCoveredByBucketsButEthernetIsNot() {
        assertTrue(TrafficReconciliation.isCoveredByBuckets("wlan0"))
        assertTrue(TrafficReconciliation.isCoveredByBuckets("rmnet_data0"))
        assertTrue(TrafficReconciliation.isCoveredByBuckets("tun0"))
        assertTrue(TrafficReconciliation.isCoveredByBuckets("iface0", NetworkCapabilities.TRANSPORT_VPN))
        assertFalse(TrafficReconciliation.isCoveredByBuckets("eth0"))
        assertFalse(TrafficReconciliation.isCoveredByBuckets("usb0"))
    }

    @Test
    fun vpnActiveInterfaceDoesNotFeedAppTotalsWhileBucketsAreActive() {
        val bucketActive = true
        val covered = TrafficReconciliation.isCoveredByBuckets("tun0", NetworkCapabilities.TRANSPORT_VPN)
        assertTrue(covered)

        val result = runAppDelta(activeIface = "tun0", bucketActive = bucketActive && covered)

        assertFalse(result.totalsUpdated)
        assertTrue(result.totalsApps.isEmpty())
        assertTrue(result.model.days.isEmpty())
        assertTrue(result.model.hours.isEmpty())
        assertTrue(result.hoursModel.isEmpty())
        assertEquals(
            Pair(1_000L, 400L),
            result.appBytesByNetIface[Pair("Maison", "tun0")],
        )
    }

    @Test
    fun vpnActiveInterfaceStillFeedsAppTotalsWithoutBuckets() {
        val result = runAppDelta(activeIface = "tun0", bucketActive = false)

        assertTrue(result.totalsUpdated)
        assertEquals(Pair(1_000L, 400L), result.totalsApps["Firefox"])
        assertEquals(
            Pair(1_000L, 400L),
            result.model.days[dayKey]?.get(Triple("Firefox", "Maison", "tun0"))
                ?.let { Pair(it.rx, it.tx) },
        )
    }

    @Test
    fun restLoopSkipsTunnelsAndBucketTransportsWhenBucketsAreActive() {
        for (iface in listOf("tun0", "wg0", "wlan0", "rmnet_data0")) {
            val result = restResult(iface, bucketActive = true)
            assertFalse("reste compté pour $iface", result.added)
            assertTrue("fait ajouté pour $iface", result.model.days.isEmpty())
            assertEquals(0, result.labelCalls)
        }

        val ethernet = restResult("eth0", bucketActive = true)
        assertTrue(ethernet.added)
    }

    @Test
    fun restLoopAddsRemainderAfterAppBudget() {
        val model = TrafficModel()
        val result = restResult(
            "rmnet_data0",
            delta = Pair(1_000L, 400L),
            appBytesByNetIface = mapOf(Pair("Données mobiles", "rmnet_data0") to Pair(600L, 100L)),
            model = model,
        )

        assertTrue(result.added)
        val facts = result.model.days.values.flatMap { it.values }.map { it.toPair() }
        assertEquals(listOf(Triple(TrafficStore.APP_OTHER, "Données mobiles", "rmnet_data0") to Pair(400L, 300L)), facts)
        assertEquals(0, result.labelCalls)
    }

    private fun TrafficFact.toPair() =
        Triple(app, network, iface) to Pair(rx, tx)

    private data class RestResult(
        val added: Boolean,
        val model: TrafficModel,
        val labelCalls: Int,
    )

    private fun restResult(
        iface: String,
        delta: Pair<Long, Long> = Pair(1_000L, 400L),
        ignoreInterfaces: Set<String> = emptySet(),
        sharingSet: Set<String> = emptySet(),
        appBytesByNetIface: Map<Pair<String, String>, Pair<Long, Long>> = emptyMap(),
        model: TrafficModel = TrafficModel(),
        bucketActive: Boolean = false,
    ): RestResult {
        var labelCalls = 0
        val added = TrafficReconciliation.reconcileRestByInterface(
            iface = iface,
            delta = delta,
            activeIface = iface,
            activeNetwork = "Données mobiles",
            ignoreInterfaces = ignoreInterfaces,
            sharingSet = sharingSet,
            appBytesByNetIface = appBytesByNetIface,
            model = model,
            nowWall = nowWall,
            networkLabel = {
                labelCalls += 1
                "Autre"
            },
            bucketActive = bucketActive,
        )
        return RestResult(added, model, labelCalls)
    }

    @Test
    fun bucketTransportOnlyCoversWifiAndMobile() {
        assertTrue(TrafficReconciliation.isBucketTransport("wlan0"))
        assertTrue(TrafficReconciliation.isBucketTransport("rmnet_data0"))
        assertTrue(TrafficReconciliation.isBucketTransport("ccmni0"))
        assertFalse(TrafficReconciliation.isBucketTransport("eth0"))
        assertFalse(TrafficReconciliation.isBucketTransport("tun0"))
        assertFalse(TrafficReconciliation.isBucketTransport("usb0"))
    }

    @Test
    fun offBucketIfaceKeepsRestAsHorsWifi() {
        val model = TrafficModel()
        val appBytes = mapOf(Pair(SsidTraffic.HORS_WIFI, "eth0") to Pair(400L, 100L))
        val added = TrafficReconciliation.reconcileRestByInterface(
            iface = "eth0",
            delta = Pair(1_000L, 300L),
            activeIface = "eth0",
            activeNetwork = SsidTraffic.HORS_WIFI,
            ignoreInterfaces = emptySet(),
            sharingSet = emptySet(),
            appBytesByNetIface = appBytes,
            model = model,
            nowWall = nowWall,
            networkLabel = { SsidTraffic.HORS_WIFI },
        )
        assertTrue(added)
        val fact = model.days[dayKey]?.get(Triple(TrafficStore.APP_OTHER, SsidTraffic.HORS_WIFI, "eth0"))
        assertEquals(Pair(600L, 200L), fact?.let { Pair(it.rx, it.tx) })
    }
}
