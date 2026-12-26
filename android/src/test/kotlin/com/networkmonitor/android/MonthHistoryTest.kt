package com.networkmonitor.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class MonthHistoryTest {
    @Test
    fun previousMonthsOnlyEndsWithCurrentMonthAtZero() {
        val byDay = mapOf(
            "2026-09-10" to Pair(100L, 10L),
            "2026-10-05" to Pair(200L, 20L),
            "2026-10-06" to Pair(300L, 30L),
        )

        val months = MonthHistory.buckets(byDay, "2026-12-25")

        assertEquals(3, months.size)
        assertEquals("sept", months[0].label)
        assertEquals(300L, months[1].rx)
        assertEquals(30L, months[1].tx)
        assertEquals("déce", months[2].label)
        assertEquals(0L, months[2].rx + months[2].tx)
    }

    @Test
    fun currentMonthKeepsItsOwnTotal() {
        val byDay = mapOf(
            "2026-11-30" to Pair(10L, 1L),
            "2026-12-01" to Pair(40L, 4L),
        )

        val months = MonthHistory.buckets(byDay, "2026-12-25")

        assertEquals(2, months.size)
        assertEquals("déce", months.last().label)
        assertEquals(44L, months.last().rx + months.last().tx)
    }

    @Test
    fun emptyHistoryStillExposesCurrentMonth() {
        val months = MonthHistory.buckets(emptyMap(), "2026-12-25")

        assertEquals(1, months.size)
        assertEquals("déce", months.last().label)
        assertEquals(0L, months.last().rx + months.last().tx)
    }

    @Test
    fun moreThanTwelveMonthsKeepsTheLastTwelveIncludingCurrent() {
        val byDay = (1..18).associate { index ->
            val year = 2025 + (index - 1) / 12
            val month = (index - 1) % 12 + 1
            String.format("2026-%02d", 1) to Pair(1L, 1L)
        }.toMutableMap()
        for (index in 1..18) {
            val year = 2025 + (index - 1) / 12
            val month = (index - 1) % 12 + 1
            byDay[String.format("%04d-%02d-05", year, month)] = Pair(index.toLong(), 0L)
        }

        val months = MonthHistory.buckets(byDay, "2026-12-25")

        assertEquals(12, months.size)
        assertEquals("déce", months.last().label)
        assertTrue(months.last().rx > 0L)
        assertEquals(12L, months.last().rx)
    }

    @Test
    fun malformedDaysAreIgnored() {
        val byDay = mapOf("2026-12" to Pair(5L, 5L), "x" to Pair(1L, 1L))

        val months = MonthHistory.buckets(byDay, "2026-12-25")

        assertEquals(1, months.size)
        assertEquals("déce", months.last().label)
        assertEquals(0L, months.last().rx + months.last().tx)
    }
}
