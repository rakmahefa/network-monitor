package com.networkmonitor.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class TrafficModelTest {
    @Test
    fun replaceDaysReplacesCoveredDaysAndKeepsOlderHistory() {
        val model = TrafficModel()
        model.load(
            TrafficStore(
                hours = listOf(
                    TrafficBucket(
                        "2026-12-20T10",
                        listOf(TrafficFact("Ancien", "Hors Wi-Fi", "wlan0", 10L, 5L)),
                    ),
                    TrafficBucket(
                        "2026-12-19T08",
                        listOf(TrafficFact("Veille", "Hors Wi-Fi", "wlan0", 20L, 10L)),
                    ),
                ),
                days = listOf(
                    TrafficBucket(
                        "2026-12-20",
                        listOf(TrafficFact("Ancien", "Hors Wi-Fi", "wlan0", 10L, 5L)),
                    ),
                    TrafficBucket(
                        "2026-12-18",
                        listOf(TrafficFact("Archive", "Hors Wi-Fi", "wlan0", 30L, 15L)),
                    ),
                ),
            ),
        )
        val before = model.revision
        model.replaceDays(
            coveredDays = setOf("2026-12-19", "2026-12-20"),
            dayFacts = mapOf(
                "2026-12-20" to listOf(
                    TrafficFact("Firefox", "Maison", "wlan0", 1000L, 100L),
                    TrafficFact("Non attribué", "Maison", "wlan0", 200L, 20L),
                ),
            ),
            hourFacts = mapOf(
                "2026-12-20T10" to listOf(
                    TrafficFact("Firefox", "Maison", "wlan0", 1000L, 100L),
                    TrafficFact("Non attribué", "Maison", "wlan0", 200L, 20L),
                ),
            ),
        )

        assertTrue(model.revision > before)
        // La veille couverte sans trafic est vidée, pas laissée avec l'ancien relevé.
        assertTrue(model.days["2026-12-19"] == null)
        assertTrue(model.hours["2026-12-19T08"] == null)
        assertEquals(
            mapOf(Triple("Firefox", "Maison", "wlan0") to Pair(1000L, 100L)),
            model.days["2026-12-20"]?.get(Triple("Firefox", "Maison", "wlan0"))?.let {
                mapOf(Triple("Firefox", "Maison", "wlan0") to Pair(it.rx, it.tx))
            },
        )
        assertEquals(
            Pair(1000L, 100L),
            model.hours["2026-12-20T10"]?.get(Triple("Firefox", "Maison", "wlan0"))
                ?.let { Pair(it.rx, it.tx) },
        )
        assertTrue(model.days["2026-12-18"]?.isNotEmpty() == true)
    }
}
