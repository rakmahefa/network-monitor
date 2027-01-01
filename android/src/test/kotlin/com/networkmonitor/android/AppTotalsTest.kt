package com.networkmonitor.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class AppTotalsTest {
    private val day = "2026-12-28"

    private fun fact(app: String, iface: String, rx: Long, tx: Long) =
        TrafficFact(app, SsidTraffic.HORS_WIFI, iface, rx, tx)

    private val covered = { iface: String -> TrafficReconciliation.isCoveredByBuckets(iface) }

    private val buckets = mapOf("Firefox" to Pair(100L, 10L), "curl" to Pair(0L, 5L))

    private val dayFacts = listOf(
        fact("Firefox", "eth0", 500L, 50L),
        fact("curl", "usb0", 70L, 7L),
        // Couverts par les buckets : ne doivent pas être additionnés deux fois.
        fact("Firefox", "wlan0", 999L, 99L),
        fact("Firefox", "rmnet0", 888L, 88L),
        fact("Firefox", "tun0", 777L, 77L),
        // Le reliquat Ethernet reste dans « Autre », pas dans la liste des applications.
        fact(TrafficStore.APP_OTHER, "eth0", 42L, 4L),
    )

    @Test
    fun ethernetTotalsSurviveTwoBucketRefreshes() {
        val first = AppTotals.merge(buckets, dayFacts, covered)
        assertEquals(Pair(600L, 60L), first["Firefox"])
        assertEquals(Pair(70L, 12L), first["curl"])

        val second = AppTotals.merge(buckets, dayFacts, covered)
        assertEquals(Pair(600L, 60L), second["Firefox"])
        assertEquals(Pair(70L, 12L), second["curl"])
        assertNull(second[TrafficStore.APP_OTHER])
    }

    @Test
    fun mergeKeepsBucketAppsWithoutFacts() {
        val merged = AppTotals.merge(mapOf("Slack" to Pair(3L, 4L)), emptyList(), covered)
        assertEquals(Pair(3L, 4L), merged["Slack"])
        assertEquals(1, merged.size)
    }

    @Test
    fun ethernetHoursAreMergedIntoBucketHours() {
        val bucketHours = mapOf(10 to mapOf<String, Pair<Long, Long>>("Firefox" to Pair(100L, 10L)))
        val hourFacts = mapOf(
            10 to listOf(fact("Firefox", "eth0", 500L, 50L), fact("Firefox", "wlan0", 999L, 99L)),
            11 to listOf(fact("curl", "eth0", 70L, 7L)),
        )
        val merged = AppTotals.mergeHours(bucketHours, hourFacts, covered)
        assertEquals(Pair(600L, 60L), merged[10]?.get("Firefox"))
        assertEquals(Pair(70L, 7L), merged[11]?.get("curl"))
        assertEquals(2, merged.size)
    }

    @Test
    fun pastDayHoursKeepEthernetFactsAndSkipCoveredInterfaces() {
        // `cache.hours` contient la veille : remplacer ses heures par les seuls
        // buckets effacerait définitivement la part eth0/usb0 de `app-hours.json`.
        val yesterday = "2026-12-27"
        val cacheHours = mapOf(
            day to mapOf(8 to mapOf<String, Pair<Long, Long>>("Firefox" to Pair(100L, 10L))),
            yesterday to mapOf(20 to mapOf<String, Pair<Long, Long>>("Firefox" to Pair(40L, 4L))),
        )
        val hours = HashMap<String, Map<Triple<String, String, String>, TrafficFact>>()
        hours[CalendarUtil.hourKey(day, 8)] = mapOf(
            Triple("Firefox", SsidTraffic.HORS_WIFI, "eth0") to fact("Firefox", "eth0", 500L, 50L),
            Triple("Firefox", SsidTraffic.HORS_WIFI, "wlan0") to fact("Firefox", "wlan0", 999L, 99L),
        )
        hours[CalendarUtil.hourKey(yesterday, 20)] = mapOf(
            Triple("Firefox", SsidTraffic.HORS_WIFI, "eth0") to fact("Firefox", "eth0", 300L, 30L),
            Triple("curl", SsidTraffic.HORS_WIFI, "usb0") to fact("curl", "usb0", 70L, 7L),
            Triple("Firefox", SsidTraffic.HORS_WIFI, "rmnet0") to fact("Firefox", "rmnet0", 888L, 88L),
        )

        val merged = AppTotals.mergeCachedHours(day, cacheHours, hours, covered)

        assertEquals(setOf(day, yesterday), merged.keys)
        assertEquals(Pair(600L, 60L), merged[day]?.get(8)?.get("Firefox"))
        assertEquals(Pair(340L, 34L), merged[yesterday]?.get(20)?.get("Firefox"))
        assertEquals(Pair(70L, 7L), merged[yesterday]?.get(20)?.get("curl"))
    }

    @Test
    fun mergingCachedHoursTwiceDoesNotDoubleCount() {
        val yesterday = "2026-12-27"
        val cacheHours = mapOf(
            yesterday to mapOf(20 to mapOf<String, Pair<Long, Long>>("Firefox" to Pair(40L, 4L))),
        )
        val hours = HashMap<String, Map<Triple<String, String, String>, TrafficFact>>()
        hours[CalendarUtil.hourKey(yesterday, 20)] = mapOf(
            Triple("Firefox", SsidTraffic.HORS_WIFI, "eth0") to fact("Firefox", "eth0", 300L, 30L),
        )

        val first = AppTotals.mergeCachedHours(day, cacheHours, hours, covered)
        val second = AppTotals.mergeCachedHours(day, cacheHours, hours, covered)

        assertEquals(first, second)
        assertEquals(Pair(340L, 34L), second[yesterday]?.get(20)?.get("Firefox"))
    }

    @Test
    fun todayIsKeptEvenWhenTheCacheHasNoEntryForIt() {
        val hours = HashMap<String, Map<Triple<String, String, String>, TrafficFact>>()
        hours[CalendarUtil.hourKey(day, 8)] = mapOf(
            Triple("curl", SsidTraffic.HORS_WIFI, "eth0") to fact("curl", "eth0", 70L, 7L),
        )
        val merged = AppTotals.mergeCachedHours(day, emptyMap(), hours, covered)
        assertEquals(setOf(day), merged.keys)
        assertEquals(Pair(70L, 7L), merged[day]?.get(8)?.get("curl"))
    }

    @Test
    fun factsByHourKeepsOnlyRequestedDay() {
        val facts = HashMap<String, Map<Triple<String, String, String>, TrafficFact>>()
        facts[CalendarUtil.hourKey(day, 9)] = mapOf(
            Triple("Firefox", SsidTraffic.HORS_WIFI, "eth0") to fact("Firefox", "eth0", 10L, 1L),
        )
        facts[CalendarUtil.hourKey(day, 13)] = mapOf(
            Triple("curl", SsidTraffic.HORS_WIFI, "eth0") to fact("curl", "eth0", 20L, 2L),
        )
        facts[CalendarUtil.hourKey("2026-12-27", 13)] = mapOf(
            Triple("wget", SsidTraffic.HORS_WIFI, "eth0") to fact("wget", "eth0", 30L, 3L),
        )
        val byHour = AppTotals.factsByHour(facts, day)
        assertEquals(setOf(9, 13), byHour.keys)
        assertEquals(1, byHour[9]?.size)
        assertEquals("curl", byHour[13]?.first()?.app)
    }
}
