package com.networkmonitor.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AppBucketsTest {
    private val day = "2026-12-20"
    private val dayStart = CalendarUtil.localDayStart(day)!!
    private val hour = 60L * 60L * 1000L

    private fun at(hourOfDay: Int, minute: Int = 0): Long =
        dayStart + hourOfDay * hour + minute * 60_000L

    @Suppress("DEPRECATION")
    private fun bucket(
        uid: Int,
        start: Long,
        end: Long,
        rx: Long,
        tx: Long = 0L,
    ) = AppBucket(uid, start, end, rx, tx, android.net.ConnectivityManager.TYPE_WIFI)

    @Test
    fun bucketInsideOneHourIsAttributedEntirely() {
        val result = AppBuckets.attribute(
            listOf(bucket(10001, at(10), at(11), rx = 1000L, tx = 400L)),
            fromMs = dayStart,
            toMs = dayStart + 24 * hour,
            nowMs = dayStart + 24 * hour,
        )

        assertEquals(1, result.bucketCount)
        assertEquals(3600L, result.bucketSeconds)
        assertEquals(mapOf(10001 to Pair(1000L, 400L)), result.days[day])
        assertEquals(
            mapOf(10001 to Pair(1000L, 400L)),
            result.hours[day]?.get(10),
        )
        assertTrue(result.hours[day]?.get(11).isNullOrEmpty())
    }

    @Test
    fun bucketSpanningTwoHoursIsSplitProportionallyAndExactly() {
        val result = AppBuckets.attribute(
            listOf(bucket(10001, at(10, 30), at(11, 30), rx = 3601L, tx = 1801L)),
            fromMs = dayStart,
            toMs = dayStart + 24 * hour,
            nowMs = dayStart + 24 * hour,
        )

        val first = result.hours[day]?.get(10)?.get(10001)!!
        val second = result.hours[day]?.get(11)?.get(10001)!!
        assertEquals(3601L, first.first + second.first)
        assertEquals(1801L, first.second + second.second)
        assertEquals(1800L, first.first)
        assertEquals(1801L, second.first)
        assertEquals(900L, first.second)
        assertEquals(901L, second.second)
    }

    @Test
    fun bucketSpanningMidnightIsSplitAcrossLocalDays() {
        val nextDay = CalendarUtil.addDays(day, 1L)!!
        val result = AppBuckets.attribute(
            listOf(bucket(10001, at(23, 30), at(23, 30) + hour, rx = 6000L, tx = 2000L)),
            fromMs = dayStart,
            toMs = dayStart + 48 * hour,
            nowMs = dayStart + 48 * hour,
        )

        assertEquals(mapOf(10001 to Pair(3000L, 1000L)), result.days[day])
        assertEquals(mapOf(10001 to Pair(3000L, 1000L)), result.days[nextDay])
        assertEquals(3600L, result.bucketSeconds)
    }

    @Test
    fun bucketPartiallyInFutureUsesElapsedPortionOnly() {
        val now = at(10, 20)
        val result = AppBuckets.attribute(
            listOf(bucket(10001, at(10), at(11), rx = 2000L, tx = 1000L)),
            fromMs = dayStart,
            toMs = now,
            nowMs = now,
        )

        // Le bucket courant est encore partiel : la portion écoulée (20 min)
        // porte la totalité des octets, sans extrapolation sur l'heure entière.
        assertEquals(mapOf(10001 to Pair(2000L, 1000L)), result.hours[day]?.get(10))
        assertEquals(3600L, result.bucketSeconds)
    }

    @Test
    fun bucketIsClippedToRequestedWindow() {
        val result = AppBuckets.attribute(
            listOf(bucket(10001, at(8), at(10), rx = 1000L, tx = 400L)),
            fromMs = at(9),
            toMs = at(10),
            nowMs = at(10),
        )

        assertEquals(mapOf(10001 to Pair(500L, 200L)), result.hours[day]?.get(9))
        assertTrue(result.hours[day]?.get(8).isNullOrEmpty())
        assertEquals(7200L, result.bucketSeconds)
    }

    @Test
    fun bucketsOutsideWindowOrInvalidAreIgnored() {
        val result = AppBuckets.attribute(
            listOf(
                bucket(10001, at(7), at(8), rx = 1000L),
                bucket(10001, at(10), at(10), rx = 1000L),
                bucket(10001, at(10), at(11), rx = -1L, tx = 10L),
                bucket(10002, at(10), at(11), rx = 0L, tx = 0L),
                bucket(10003, at(10), at(11), rx = 0L, tx = 500L),
            ),
            fromMs = at(9),
            toMs = at(12),
            nowMs = at(12),
        )

        assertEquals(1, result.bucketCount)
        assertEquals(setOf(day), result.days.keys)
        assertEquals(mapOf(10003 to Pair(0L, 500L)), result.days[day])
    }

    @Test
    fun multipleBucketsForSameUidAreSummed() {
        val result = AppBuckets.attribute(
            listOf(
                bucket(10001, at(10), at(11), rx = 100L, tx = 10L),
                bucket(10001, at(10), at(11), rx = 200L, tx = 20L),
                bucket(10002, at(11), at(12), rx = 50L),
            ),
            fromMs = dayStart,
            toMs = dayStart + 24 * hour,
            nowMs = dayStart + 24 * hour,
        )

        assertEquals(3, result.bucketCount)
        assertEquals(mapOf(10001 to Pair(300L, 30L), 10002 to Pair(50L, 0L)), result.days[day])
        assertEquals(mapOf(10001 to Pair(300L, 30L)), result.hours[day]?.get(10))
    }

    @Test
    fun emptyInputReturnsEmptyAttribution() {
        val result = AppBuckets.attribute(emptyList(), dayStart, dayStart + hour, dayStart + hour)

        assertTrue(result.days.isEmpty())
        assertTrue(result.hours.isEmpty())
        assertEquals(0, result.bucketCount)
        assertEquals(0L, result.bucketSeconds)
    }

    @Test
    @Suppress("DEPRECATION")
    fun totalsAreAggregatedByTypeAndDay() {
        val mobile = android.net.ConnectivityManager.TYPE_MOBILE
        val result = AppBuckets.attribute(
            listOf(
                bucket(10001, at(10), at(11), rx = 1000L, tx = 100L),
                AppBucket(10002, at(10), at(11), 500L, 50L, mobile),
            ),
            fromMs = dayStart,
            toMs = dayStart + 24 * hour,
            nowMs = dayStart + 24 * hour,
        )

        assertEquals(Pair(1500L, 150L), result.dayTotals[day])
        assertEquals(Pair(1500L, 150L), result.hourTotals[day]?.get(10))
        assertEquals(
            mapOf(day to Pair(1000L, 100L)),
            result.typeDayTotals[android.net.ConnectivityManager.TYPE_WIFI],
        )
        assertEquals(
            mapOf(day to Pair(500L, 50L)),
            result.typeDayTotals[mobile],
        )
        assertEquals(
            Pair(500L, 50L),
            result.typeHourTotals[mobile]?.get(day)?.get(10),
        )
        assertEquals(
            mapOf(10001 to Pair(1000L, 100L)),
            result.typeAppDays[android.net.ConnectivityManager.TYPE_WIFI]?.get(day),
        )
        assertEquals(
            mapOf(10002 to Pair(500L, 50L)),
            result.typeAppDays[mobile]?.get(day),
        )
        assertEquals(
            mapOf(10002 to Pair(500L, 50L)),
            result.typeAppHours[mobile]?.get(day)?.get(10),
        )
    }

    private fun fetch(
        buckets: List<AppBucket>,
        queriedTypes: Int,
        errors: List<String>,
    ) = AppBucketFetchResult(buckets, queriedTypes, errors)

    @Test
    fun partialFetchWithMobileErrorIsNotInstallable() {
        // Wi-Fi répond, mobile échoue : installer ce cache effacerait le mobile.
        val failure = AppBuckets.fetchFailure(
            fetch(
                listOf(bucket(10001, at(10), at(11), rx = 1000L)),
                queriedTypes = 1,
                errors = listOf("mobile: SecurityException: abonnement inconnu"),
            ),
        )

        assertNotNull(failure)
        assertEquals(AppsStatusResolver.PROBLEM_QUERY_FAILED, failure!!.problem)
        assertTrue(failure.message.contains("mobile"))
        assertEquals(listOf("mobile"), AppBuckets.failedTypes(listOf("mobile: SecurityException: x")))
    }

    @Test
    fun partialFetchWithWifiErrorIsNotInstallable() {
        // Cas inverse : mobile répond, Wi-Fi échoue.
        val failure = AppBuckets.fetchFailure(
            fetch(
                listOf(bucket(10002, at(10), at(11), rx = 500L)),
                queriedTypes = 1,
                errors = listOf("wifi: SecurityException: permission refusée"),
            ),
        )

        assertNotNull(failure)
        assertEquals(AppsStatusResolver.PROBLEM_QUERY_FAILED, failure!!.problem)
        assertTrue(failure.message.contains("wifi"))
    }

    @Test
    fun completeFetchCanBeInstalled() {
        assertNull(
            AppBuckets.fetchFailure(
                fetch(
                    listOf(bucket(10001, at(10), at(11), rx = 1000L)),
                    queriedTypes = 2,
                    errors = emptyList(),
                ),
            ),
        )
    }

    @Test
    fun refusedAndEmptyFetchesKeepTheirProblemCodes() {
        val refused = AppBuckets.fetchFailure(
            fetch(emptyList(), queriedTypes = 0, errors = listOf("NetworkStatsManager indisponible")),
        )
        assertEquals(AppsStatusResolver.PROBLEM_QUERY_FAILED, refused?.problem)

        val empty = AppBuckets.fetchFailure(fetch(emptyList(), queriedTypes = 2, errors = emptyList()))
        assertEquals(AppsStatusResolver.PROBLEM_NO_BUCKETS, empty?.problem)
    }
}
