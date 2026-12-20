package com.networkmonitor.android

/**
 * État exposé à l'interface pour la liste des applications.
 *
 * `source` décrit la provenance des octets par application :
 * - `networkstats` : buckets `NetworkStats` résolus pour aujourd'hui ;
 * - `stale` : dernières données conservées, mais le rafraîchissement a échoué
 *   ou l'accès a été révoqué ;
 * - `trafficstats` : repli sur les compteurs `TrafficStats` par UID (seul
 *   l'UID appelant est généralement visible).
 *
 * `problem` donne la cause précise quand la liste est incomplète, `error` son
 * libellé lisible. Les deux sont vides quand tout va bien.
 */
data class AppsStatus(
    val source: String,
    val problem: String,
    val error: String,
    val updatedAtMs: Long,
    val bucketSeconds: Long,
)

object AppsStatusResolver {
    const val SOURCE_NETWORKSTATS = "networkstats"
    const val SOURCE_STALE = "stale"
    const val SOURCE_TRAFFICSTATS = "trafficstats"

    const val PROBLEM_NONE = ""
    const val PROBLEM_PERMISSION_DENIED = "permission_denied"
    const val PROBLEM_QUERY_FAILED = "query_failed"
    const val PROBLEM_NO_BUCKETS = "no_buckets"
    const val PROBLEM_UID_RESOLUTION_FAILED = "uid_resolution_failed"
    const val PROBLEM_REFRESHING = "refreshing"
    const val PROBLEM_COLLECT_FAILED = "collect_failed"

    const val ERROR_PERMISSION_DENIED = "accès aux données d'utilisation refusé"
    const val ERROR_REFRESHING = "lecture des statistiques par application en cours"

    fun resolve(
        today: String,
        cacheDay: String,
        cacheFetchedAtMs: Long,
        cacheBucketSeconds: Long,
        problem: String,
        error: String,
        fetching: Boolean,
        totalsSource: String,
    ): AppsStatus {
        val hasCache = cacheDay.isNotEmpty()
        val cacheToday = hasCache && cacheDay == today
        val active = cacheToday || totalsSource == SOURCE_NETWORKSTATS
        val source = when {
            cacheToday && problem.isEmpty() -> SOURCE_NETWORKSTATS
            cacheToday -> SOURCE_STALE
            !active -> SOURCE_TRAFFICSTATS
            else -> SOURCE_STALE
        }
        val effectiveProblem = when {
            problem.isNotEmpty() -> problem
            !cacheToday && fetching -> PROBLEM_REFRESHING
            else -> PROBLEM_NONE
        }
        val effectiveError = when {
            error.isNotEmpty() -> error
            effectiveProblem == PROBLEM_PERMISSION_DENIED -> ERROR_PERMISSION_DENIED
            effectiveProblem == PROBLEM_REFRESHING -> ERROR_REFRESHING
            else -> ""
        }
        val usesCache = hasCache && (cacheToday || source == SOURCE_STALE)
        return AppsStatus(
            source = source,
            problem = effectiveProblem,
            error = effectiveError,
            updatedAtMs = if (usesCache) cacheFetchedAtMs else 0L,
            bucketSeconds = if (usesCache) cacheBucketSeconds else 0L,
        )
    }
}
