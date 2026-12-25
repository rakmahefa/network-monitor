package com.networkmonitor.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class NetworkUtilTest {
    // Mêmes cas d'entrée que `test_ssid_traffic.py` côté compagnon.
    private val mobile = listOf("wwan0", "rmnet0", "ppp0", "pdp0", "ccmni0", "seth0", "WWAN1")
    private val notMobile = listOf("eth0", "wlan0", "lo", "", "dummy0")
    private val offWifi = listOf("eth0", "lo", "", "dummy0")

    @Test
    fun mobilePrefixesMatchCompanionReference() {
        assertEquals(
            listOf("wwan", "rmnet", "pdp", "ppp", "ccmni", "seth"),
            NetworkUtil.mobilePrefixes,
        )
    }

    @Test
    fun isMobileNameClassifiesPppAndRejectsDummy() {
        for (name in mobile) assertTrue(name, NetworkUtil.isMobileName(name))
        for (name in notMobile) assertFalse(name, NetworkUtil.isMobileName(name))
    }

    @Test
    fun labelForSeparatesMobileInterfaces() {
        val state = NetworkState()
        for (name in mobile) assertEquals(name, SsidTraffic.DONNEES_MOBILES, NetworkUtil.labelFor(name, state))
        for (name in offWifi) assertEquals(name, SsidTraffic.HORS_WIFI, NetworkUtil.labelFor(name, state))
        assertEquals(SsidTraffic.SSID_MASQUE, NetworkUtil.labelFor("wlan0", state))
    }
}
