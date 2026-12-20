package com.networkmonitor.android

import org.junit.Assert.assertEquals
import org.junit.Test

class AppsStatusTest {
    private val today = "2026-12-20"
    private val fetchedAt = 1_766_130_000_000L

    @Test
    fun freshNetworkStatsCacheIsReportedAsNetworkStats() {
        val status = AppsStatusResolver.resolve(
            today = today,
            cacheDay = today,
            cacheFetchedAtMs = fetchedAt,
            cacheBucketSeconds = 3600L,
            problem = AppsStatusResolver.PROBLEM_NONE,
            error = "",
            fetching = false,
            totalsSource = AppsStatusResolver.SOURCE_NETWORKSTATS,
        )

        assertEquals(AppsStatusResolver.SOURCE_NETWORKSTATS, status.source)
        assertEquals(AppsStatusResolver.PROBLEM_NONE, status.problem)
        assertEquals("", status.error)
        assertEquals(fetchedAt, status.updatedAtMs)
        assertEquals(3600L, status.bucketSeconds)
    }

    @Test
    fun noCacheAndNoUsageFallsBackToTrafficStats() {
        val status = AppsStatusResolver.resolve(
            today = today,
            cacheDay = "",
            cacheFetchedAtMs = 0L,
            cacheBucketSeconds = 0L,
            problem = AppsStatusResolver.PROBLEM_NONE,
            error = "",
            fetching = false,
            totalsSource = AppsStatusResolver.SOURCE_TRAFFICSTATS,
        )

        assertEquals(AppsStatusResolver.SOURCE_TRAFFICSTATS, status.source)
        assertEquals(AppsStatusResolver.PROBLEM_NONE, status.problem)
        assertEquals("", status.error)
        assertEquals(0L, status.updatedAtMs)
        assertEquals(0L, status.bucketSeconds)
    }

    @Test
    fun revokedAccessKeepsTodayCacheAsStale() {
        val status = AppsStatusResolver.resolve(
            today = today,
            cacheDay = today,
            cacheFetchedAtMs = fetchedAt,
            cacheBucketSeconds = 900L,
            problem = AppsStatusResolver.PROBLEM_PERMISSION_DENIED,
            error = "",
            fetching = false,
            totalsSource = AppsStatusResolver.SOURCE_NETWORKSTATS,
        )

        assertEquals(AppsStatusResolver.SOURCE_STALE, status.source)
        assertEquals(AppsStatusResolver.PROBLEM_PERMISSION_DENIED, status.problem)
        assertEquals(AppsStatusResolver.ERROR_PERMISSION_DENIED, status.error)
        assertEquals(fetchedAt, status.updatedAtMs)
        assertEquals(900L, status.bucketSeconds)
    }

    @Test
    fun yesterdayCacheWithActiveNetworkStatsTotalsIsStale() {
        val status = AppsStatusResolver.resolve(
            today = today,
            cacheDay = "2026-12-19",
            cacheFetchedAtMs = fetchedAt,
            cacheBucketSeconds = 3600L,
            problem = AppsStatusResolver.PROBLEM_NONE,
            error = "",
            fetching = false,
            totalsSource = AppsStatusResolver.SOURCE_NETWORKSTATS,
        )

        assertEquals(AppsStatusResolver.SOURCE_STALE, status.source)
        assertEquals(AppsStatusResolver.PROBLEM_NONE, status.problem)
        assertEquals(fetchedAt, status.updatedAtMs)
        assertEquals(3600L, status.bucketSeconds)
    }

    @Test
    fun yesterdayCacheWithoutNetworkStatsTotalsFallsBackToTrafficStats() {
        val status = AppsStatusResolver.resolve(
            today = today,
            cacheDay = "2026-12-19",
            cacheFetchedAtMs = fetchedAt,
            cacheBucketSeconds = 3600L,
            problem = AppsStatusResolver.PROBLEM_NONE,
            error = "",
            fetching = false,
            totalsSource = AppsStatusResolver.SOURCE_TRAFFICSTATS,
        )

        assertEquals(AppsStatusResolver.SOURCE_TRAFFICSTATS, status.source)
        assertEquals(AppsStatusResolver.PROBLEM_NONE, status.problem)
        assertEquals(0L, status.bucketSeconds)
    }

    @Test
    fun firstFetchWithoutCacheIsReportedAsRefreshing() {
        val status = AppsStatusResolver.resolve(
            today = today,
            cacheDay = "",
            cacheFetchedAtMs = 0L,
            cacheBucketSeconds = 0L,
            problem = AppsStatusResolver.PROBLEM_NONE,
            error = "",
            fetching = true,
            totalsSource = AppsStatusResolver.SOURCE_TRAFFICSTATS,
        )

        assertEquals(AppsStatusResolver.SOURCE_TRAFFICSTATS, status.source)
        assertEquals(AppsStatusResolver.PROBLEM_REFRESHING, status.problem)
        assertEquals(AppsStatusResolver.ERROR_REFRESHING, status.error)
        assertEquals(0L, status.updatedAtMs)
    }

    @Test
    fun explicitProblemAndErrorAreKept() {
        val status = AppsStatusResolver.resolve(
            today = today,
            cacheDay = "",
            cacheFetchedAtMs = 0L,
            cacheBucketSeconds = 0L,
            problem = AppsStatusResolver.PROBLEM_QUERY_FAILED,
            error = "requête NetworkStats refusée (wifi: SecurityException)",
            fetching = false,
            totalsSource = AppsStatusResolver.SOURCE_TRAFFICSTATS,
        )

        assertEquals(AppsStatusResolver.SOURCE_TRAFFICSTATS, status.source)
        assertEquals(AppsStatusResolver.PROBLEM_QUERY_FAILED, status.problem)
        assertEquals("requête NetworkStats refusée (wifi: SecurityException)", status.error)
        assertEquals(0L, status.updatedAtMs)
    }

    @Test
    fun explicitErrorWinsOverDerivedMessage() {
        val status = AppsStatusResolver.resolve(
            today = today,
            cacheDay = today,
            cacheFetchedAtMs = fetchedAt,
            cacheBucketSeconds = 900L,
            problem = AppsStatusResolver.PROBLEM_PERMISSION_DENIED,
            error = "message personnalisé",
            fetching = false,
            totalsSource = AppsStatusResolver.SOURCE_NETWORKSTATS,
        )

        assertEquals(AppsStatusResolver.SOURCE_STALE, status.source)
        assertEquals("message personnalisé", status.error)
    }

    @Test
    fun refreshingWithTodayCacheKeepsFreshCacheWithoutProblem() {
        val status = AppsStatusResolver.resolve(
            today = today,
            cacheDay = today,
            cacheFetchedAtMs = fetchedAt,
            cacheBucketSeconds = 900L,
            problem = AppsStatusResolver.PROBLEM_NONE,
            error = "",
            fetching = true,
            totalsSource = AppsStatusResolver.SOURCE_NETWORKSTATS,
        )

        assertEquals(AppsStatusResolver.SOURCE_NETWORKSTATS, status.source)
        assertEquals(AppsStatusResolver.PROBLEM_NONE, status.problem)
        assertEquals("", status.error)
        assertEquals(fetchedAt, status.updatedAtMs)
        assertEquals(900L, status.bucketSeconds)
    }
}
