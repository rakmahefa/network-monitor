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
