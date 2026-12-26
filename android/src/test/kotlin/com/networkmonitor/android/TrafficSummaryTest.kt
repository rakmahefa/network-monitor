package com.networkmonitor.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class TrafficSummaryTest {
    private val day = "2026-12-18"

    private fun fact(app: String, network: String, rx: Long, tx: Long) =
        TrafficFact(app, network, "wlan0", rx, tx)

    private val store = TrafficStore(
        hours = listOf(
            TrafficBucket("2026-12-17T23", listOf(fact("veille", "Maison", 9L, 1L))),
            TrafficBucket(
                "2026-12-18T00",
                listOf(fact("firefox", "Maison", 100L, 10L), fact("alpha", "Maison", 30L, 0L)),
            ),
            TrafficBucket("2026-12-18T01", listOf(fact("firefox", "Maison", 50L, 5L))),
            TrafficBucket("2026-12-18T11", listOf(fact("zulu", "Maison", 0L, 30L))),
            TrafficBucket("2026-12-18T22", listOf(fact("bun", "Maison", 7L, 3L))),
            TrafficBucket("2026-12-18T23", listOf(fact("bun", "Maison", 1L, 0L))),
            TrafficBucket("2026-12-18T05", listOf(fact("firefox", "Atelier", 400L, 40L))),
        ),
        days = listOf(
            TrafficBucket("2026-12-12", listOf(fact("bun", "Maison", 30L, 0L))),
            TrafficBucket("2026-12-18", listOf(
                fact("firefox", "Maison", 150L, 15L),
                fact("alpha", "Maison", 30L, 0L),
                fact("firefox", "Atelier", 400L, 40L),
            )),
        ),
    )

    @Test
    fun dayRangeSummaryMatchesRangeHelpers() {
        for (period in listOf(7, 30)) {
            val days = CalendarUtil.periodWindow(day, period)
            val latest = days.first()
            val earliest = days.last()
            val summary = store.dayRangeSummary("Maison", earliest, latest)
            assertEquals(store.totalsByDay("Maison", earliest, latest), summary.totals)
            assertEquals(store.appTotals("Maison", earliest, latest), summary.apps)
        }

        val summary = store.dayRangeSummary("Maison", "2026-12-12", day)
        assertEquals(
            listOf(Triple("firefox", 150L, 15L), Triple("alpha", 30L, 0L), Triple("bun", 30L, 0L)),
            summary.apps,
        )
        assertTrue(store.dayRangeSummary("Inconnu", "2026-12-12", day).totals.isEmpty())
        assertTrue(store.dayRangeSummary("Inconnu", "2026-12-12", day).apps.isEmpty())
    }

    @Test
    fun dayHoursSummaryMatchesRangeHelpers() {
        val expectedBins = (0 until 12).map { index ->
            val totals = store.totalsByHourRange(
                "Maison",
                String.format("%sT%02d", day, index * 2),
                String.format("%sT%02d", day, index * 2 + 1),
            )
            Pair(totals.values.sumOf { it.first }, totals.values.sumOf { it.second })
        }
        val expectedDayApps = store.appTotalsByHourRange("Maison", "${day}T00", "${day}T23")

        for (bin in 0..11) {
            val summary = store.dayHoursSummary("Maison", day, bin)
            assertEquals(expectedBins, summary.bins)
            assertEquals(expectedDayApps, summary.apps)
            assertEquals(
                store.appTotalsByHourRange(
                    "Maison",
                    String.format("%sT%02d", day, bin * 2),
                    String.format("%sT%02d", day, bin * 2 + 1),
                ),
                summary.binApps,
            )
        }

        val first = store.dayHoursSummary("Maison", day, 0)
        assertEquals(Pair(180L, 15L), first.bins[0])
        assertEquals(listOf(Triple("firefox", 150L, 15L), Triple("alpha", 30L, 0L)), first.binApps)
        // 23 h retombe dans la tranche 22 h → 23 h, et la veille n'y entre pas.
        assertEquals(Pair(8L, 3L), first.bins[11])

        assertTrue(store.dayHoursSummary("Maison", day, null).binApps.isEmpty())
        assertTrue(store.dayHoursSummary("Maison", day, 12).binApps.isEmpty())

        val empty = store.dayHoursSummary("Maison", "2026-12-19", 3)
        assertEquals(List(12) { Pair(0L, 0L) }, empty.bins)
        assertTrue(empty.apps.isEmpty())
        assertTrue(empty.binApps.isEmpty())
    }
}
