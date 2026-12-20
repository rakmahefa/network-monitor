package com.networkmonitor.android

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Test

class UidCacheTest {
    @Test
    fun installedUidsAreReloadedOnlyAfterTtl() {
        var calls = 0
        val cache = UidCache(ttlMs = 60_000L)
        val load = {
            calls += 1
            intArrayOf(10_000 + calls)
        }

        assertArrayEquals(intArrayOf(10_001), cache.get(nowMs = 0L, load = load))
        assertArrayEquals(intArrayOf(10_001), cache.get(nowMs = 59_999L, load = load))
        assertEquals(1, calls)

        assertArrayEquals(intArrayOf(10_002), cache.get(nowMs = 60_000L, load = load))
        assertEquals(2, calls)
    }

    @Test
    fun invalidateForcesReload() {
        var calls = 0
        val cache = UidCache(ttlMs = 60_000L)
        val load = {
            calls += 1
            intArrayOf(calls)
        }

        cache.get(nowMs = 1_000L, load = load)
        cache.invalidate()
        cache.get(nowMs = 1_001L, load = load)

        assertEquals(2, calls)
    }
}
