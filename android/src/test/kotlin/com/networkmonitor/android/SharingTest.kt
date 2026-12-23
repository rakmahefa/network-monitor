package com.networkmonitor.android

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.TreeMap

class SharingTest {
    @Test
    fun detectsAccessPointInterfaceNames() {
        assertTrue(Sharing.looksLikeAp("ap0"))
        assertTrue(Sharing.looksLikeAp("uap0"))
        assertTrue(Sharing.looksLikeAp("swlan0"))
        assertTrue(Sharing.looksLikeAp("softap1"))
        assertFalse(Sharing.looksLikeAp("wlan0"))
        assertFalse(Sharing.looksLikeAp("p2p-wlan0-0"))
        assertFalse(Sharing.looksLikeAp("rmnet_data0"))
    }

    @Test
    fun pruneKeepsNinetyDays() {
        val days = TreeMap<String, Pair<Long, Long>>()
        days["2026-09-22"] = Pair(1L, 2L)
        days["2026-12-21"] = Pair(3L, 4L)
        Sharing.prune(days, "2026-12-21")
        assertFalse(days.containsKey("2026-09-22"))
        assertEquals(Pair(3L, 4L), days["2026-12-21"])
    }

    @Test
    fun inactiveHotspotInterfaceIsNoLongerExcluded() {
        val doc = JSONObject()
            .put("version", 1L)
            .put("kind", Sharing.KIND)
            .put("interfaces", JSONArray())
            .put("known_interfaces", JSONArray(listOf("wlan0")))
        // `known` garde la trace, mais l'exclusion suit uniquement l'état actif.
        assertEquals(setOf("wlan0"), Sharing.knownFromDoc(doc))
        assertEquals(emptySet<String>(), Sharing.activeFromDoc(doc))
    }

    @Test
    fun detectUsesInterfaceNamesWithoutCounters() {
        val detected = Sharing.detect(
            counters = emptyMap(),
            state = NetworkState(activeIface = "rmnet_data0"),
            withAddress = emptySet(),
            interfaceNames = listOf("ap0", "lo", "p2p-wlan0-0", "rmnet_data0"),
        )
        assertEquals(listOf("ap0"), detected)
    }

    @Test
    fun detectWifiNameWithAddressWhenNotActiveWifi() {
        val state = NetworkState(activeIface = "rmnet_data0", wifiIface = "")
        val detected = Sharing.detect(
            counters = mapOf("wlan0" to Pair(1L, 1L)),
            state = state,
            withAddress = setOf("wlan0"),
            interfaceNames = listOf("wlan0", "rmnet_data0"),
        )
        assertEquals(listOf("wlan0"), detected)
        assertEquals(
            emptyList<String>(),
            Sharing.detect(
                counters = mapOf("wlan0" to Pair(1L, 1L)),
                state = state,
                withAddress = emptySet(),
                interfaceNames = listOf("wlan0"),
            ),
        )
    }

    @Test
    fun detectHonorsTetheringManagerInterfaces() {
        val state = NetworkState(activeIface = "wlan0", wifiIface = "wlan0")
        val detected = Sharing.detect(
            counters = emptyMap(),
            state = state,
            withAddress = emptySet(),
            interfaceNames = listOf("wlan0"),
            tethered = setOf("wlan0"),
        )
        assertEquals(listOf("wlan0"), detected)
    }

    @Test
    fun buildDocCarriesErrorAndZeroVolume() {
        val days = TreeMap<String, Pair<Long, Long>>()
        val doc = Sharing.buildDoc(
            today = "2026-12-21",
            active = emptyList(),
            known = listOf("ap0"),
            days = days,
            error = "compteurs par interface indisponibles",
        )
        assertEquals("compteurs par interface indisponibles", doc.str("error"))
        val view = Sharing.viewFromDoc(doc, "2026-12-21")
        assertEquals("compteurs par interface indisponibles", view.str("error"))
        assertFalse(view.bool("active", true))
        assertEquals(0L, view.i64("today_total"))
    }

    @Test
    fun lastActiveInterfaceIsNotMergedIntoKnown() {
        val doc = JSONObject()
            .put("version", 1L)
            .put("kind", Sharing.KIND)
            .put("interfaces", JSONArray(listOf("wlan0")))
            .put("known_interfaces", JSONArray())
        val loaded = Sharing.loadFromDoc(doc)
        assertEquals(emptyList<String>(), loaded.second)
        assertEquals(setOf("wlan0"), Sharing.activeFromDoc(doc))
    }
}
