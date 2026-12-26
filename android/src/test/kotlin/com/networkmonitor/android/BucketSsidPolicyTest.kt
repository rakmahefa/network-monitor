package com.networkmonitor.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class BucketSsidPolicyTest {
    @Test
    fun coveredDaysOnlyRewritesToday() {
        assertEquals(setOf("2026-12-26"), BucketSsidPolicy.coveredDays("2026-12-26"))
    }

    @Test
    fun observedWifiUsesCurrentSsid() {
        assertEquals(
            "Bureau",
            BucketSsidPolicy.wifiNetwork("Bureau", wifiObserved = true, knownWifiNetworks = listOf("Maison")),
        )
    }

    @Test
    fun mobileMeasurementKeepsLastKnownSsid() {
        assertEquals(
            "Maison",
            BucketSsidPolicy.wifiNetwork("", wifiObserved = false, knownWifiNetworks = listOf("Maison")),
        )
    }

    @Test
    fun unknownDayKeepsSystemLabelInsteadOfGuessing() {
        assertEquals(
            SsidTraffic.SSID_MASQUE,
            BucketSsidPolicy.wifiNetwork("", wifiObserved = false, knownWifiNetworks = emptyList()),
        )
    }

    @Test
    fun systemLabelsAreNotSsids() {
        assertFalse(BucketSsidPolicy.isSsid(SsidTraffic.SSID_MASQUE))
        assertFalse(BucketSsidPolicy.isSsid(SsidTraffic.DONNEES_MOBILES))
        assertFalse(BucketSsidPolicy.isSsid(SsidTraffic.HORS_WIFI))
        assertFalse(BucketSsidPolicy.isSsid(""))
        assertTrue(BucketSsidPolicy.isSsid("Maison"))
    }

    @Test
    fun knownNetworksAreFilteredToRealSsids() {
        assertEquals(
            "Maison",
            BucketSsidPolicy.wifiNetwork(
                "",
                wifiObserved = false,
                knownWifiNetworks = listOf(
                    SsidTraffic.DONNEES_MOBILES,
                    SsidTraffic.SSID_MASQUE,
                    "Maison",
                ),
            ),
        )
    }
}
