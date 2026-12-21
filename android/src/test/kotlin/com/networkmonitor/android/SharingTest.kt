package com.networkmonitor.android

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
}
