package com.networkmonitor.android

import android.app.usage.NetworkStats
import android.app.usage.NetworkStatsManager
import android.content.Context
import android.net.ConnectivityManager
import android.os.Build
import java.util.Calendar
import kotlin.math.max
import kotlin.math.min

/**
 * Un bucket `NetworkStatsManager` horodaté.
 *
 * La durée et l'alignement des buckets sont définis par l'appareil : ne jamais
 * supposer une durée fixe.
 */
data class AppBucket(
    val uid: Int,
    val startMs: Long,
    val endMs: Long,
    val rx: Long,
    val tx: Long,
    val networkType: Int,
)

/**
 * Attribution des buckets par jour local, heure locale et UID.
 *
 * `bucketCount` compte les buckets utiles dans la fenêtre ; `bucketSeconds`
 * donne la plus grande durée observée, pour l'affichage de la granularité.
 */
data class BucketAttribution(
    val days: Map<String, Map<Int, Pair<Long, Long>>>,
    val hours: Map<String, Map<Int, Map<Int, Pair<Long, Long>>>>,
    val bucketCount: Int,
    val bucketSeconds: Long,
    /** Totaux par jour, tous UID et tous types de réseau confondus. */
    val dayTotals: Map<String, Pair<Long, Long>> = emptyMap(),
    /** Totaux par heure, tous UID et tous types de réseau confondus. */
    val hourTotals: Map<String, Map<Int, Pair<Long, Long>>> = emptyMap(),
    /** Totaux par type de réseau puis par jour. */
    val typeDayTotals: Map<Int, Map<String, Pair<Long, Long>>> = emptyMap(),
    /** Totaux par type de réseau, puis par jour et par heure. */
    val typeHourTotals: Map<Int, Map<String, Map<Int, Pair<Long, Long>>>> = emptyMap(),
    /** Totaux par type de réseau, par jour et par UID. */
    val typeAppDays: Map<Int, Map<String, Map<Int, Pair<Long, Long>>>> = emptyMap(),
    /** Totaux par type de réseau, par jour, par heure et par UID. */
    val typeAppHours: Map<Int, Map<String, Map<Int, Map<Int, Pair<Long, Long>>>>> = emptyMap(),
)

/**
 * Résultat d'une requête `NetworkStatsManager` : les buckets lus, le nombre de
 * types de réseau interrogés avec succès et les erreurs par type.
 */
data class AppBucketFetchResult(
    val buckets: List<AppBucket>,
    val queriedTypes: Int,
    val errors: List<String>,
)

/** Cause d'un rafraîchissement NetworkStats non installable. */
data class FetchFailure(
    val problem: String,
    val message: String,
)

object AppBuckets {
    /**
     * Interroge `queryDetails` pour Wi-Fi et mobile.
     *
     * Une seule requête par type de réseau. Le `subscriberId` mobile n'est
     * fourni que sur les anciennes versions : à partir d'Android 10 (API 29),
     * `null` demande tous les réseaux mobiles.
     *
     * Chaque échec est conservé avec son type de réseau pour le diagnostic ;
     * un échec sur un type n'empêche pas l'autre de répondre.
     */
    @Suppress("DEPRECATION")
    fun fetch(
        context: Context,
        startMs: Long,
        endMs: Long,
        mobileSubscriberId: String?,
    ): AppBucketFetchResult {
        val manager = context.getSystemService(Context.NETWORK_STATS_SERVICE) as? NetworkStatsManager
            ?: return AppBucketFetchResult(
                emptyList(),
                0,
                listOf("NetworkStatsManager indisponible"),
            )
        val types = intArrayOf(ConnectivityManager.TYPE_WIFI, ConnectivityManager.TYPE_MOBILE)
        val out = ArrayList<AppBucket>()
        val errors = ArrayList<String>()
        var queried = 0
        for (type in types) {
            val label = if (type == ConnectivityManager.TYPE_WIFI) "wifi" else "mobile"
            val subscriberId = if (
                type == ConnectivityManager.TYPE_MOBILE && Build.VERSION.SDK_INT < Build.VERSION_CODES.Q
            ) {
                mobileSubscriberId
            } else {
                null
            }
            val stats: NetworkStats? = try {
                manager.queryDetails(type, subscriberId, startMs, endMs)
            } catch (error: Throwable) {
                errors.add("$label: ${error.javaClass.simpleName}${error.message?.let { ": $it" } ?: ""}")
                null
            }
            if (stats == null) continue
            queried += 1
            try {
                val bucket = NetworkStats.Bucket()
                while (stats.hasNextBucket()) {
                    if (!stats.getNextBucket(bucket)) break
                    val uid = bucket.uid
                    if (uid < 0) continue
                    val rx = max(bucket.rxBytes, 0L)
                    val tx = max(bucket.txBytes, 0L)
                    if (rx + tx == 0L) continue
                    val start = bucket.startTimeStamp
                    val end = bucket.endTimeStamp
                    if (start <= 0L || end <= start) continue
                    out.add(AppBucket(uid, start, end, rx, tx, type))
                }
            } catch (error: Throwable) {
                errors.add("$label: lecture des buckets impossible (${error.javaClass.simpleName})")
            } finally {
                try {
                    stats.close()
                } catch (_: Throwable) {
                }
            }
        }
        return AppBucketFetchResult(out, queried, errors)
    }

    /**
     * Types de réseau dont la requête a échoué, extraits des messages de
     * `fetch` (`"mobile: SecurityException: …"` → `"mobile"`).
     */
    fun failedTypes(errors: List<String>): List<String> =
        errors.map { it.substringBefore(':').trim() }.filter { it.isNotEmpty() }.distinct()

    /**
     * Cause d'un rafraîchissement non installable, `null` quand le résultat
     * couvre tous les types.
     *
     * Un type en erreur rend le cache partiel : `TrafficStore.replaceDays`
     * supprime tous les faits du jour avant d'ajouter les fournis, donc
     * l'installer effacerait le trafic du type qui n'a pas répondu.
     */
    fun fetchFailure(fetched: AppBucketFetchResult): FetchFailure? {
        val failed = failedTypes(fetched.errors)
        return when {
            failed.isNotEmpty() -> FetchFailure(
                AppsStatusResolver.PROBLEM_QUERY_FAILED,
                "requête NetworkStats incomplète (${failed.joinToString(", ")}), cache précédent conservé",
            )
            fetched.queriedTypes == 0 ->
                FetchFailure(AppsStatusResolver.PROBLEM_QUERY_FAILED, "requête NetworkStats refusée")
            fetched.buckets.isEmpty() ->
                FetchFailure(AppsStatusResolver.PROBLEM_NO_BUCKETS, "aucun bucket NetworkStats")
            else -> null
        }
    }

    /**
     * Répartit les octets de chaque bucket sur les heures locales qu'il
     * chevauche, au prorata du recouvrement.
     *
     * `nowMs` est l'instant de la requête : un bucket dont la fin est dans le
     * futur est le bucket courant, encore partiel. Ses octets sont alors
     * répartis sur la portion écoulée, et non sur la durée théorique complète.
     */
    fun attribute(
        buckets: List<AppBucket>,
        fromMs: Long,
        toMs: Long,
        nowMs: Long = toMs,
    ): BucketAttribution {
        val hours = HashMap<String, MutableMap<Int, MutableMap<Int, Pair<Long, Long>>>>()
        val dayTotals = HashMap<String, Pair<Long, Long>>()
        val hourTotals = HashMap<String, MutableMap<Int, Pair<Long, Long>>>()
        val typeDayTotals = HashMap<Int, MutableMap<String, Pair<Long, Long>>>()
        val typeHourTotals = HashMap<Int, MutableMap<String, MutableMap<Int, Pair<Long, Long>>>>()
        val typeAppDays = HashMap<Int, MutableMap<String, MutableMap<Int, Pair<Long, Long>>>>()
        val typeAppHours = HashMap<Int, MutableMap<String, MutableMap<Int, MutableMap<Int, Pair<Long, Long>>>>>()
        var longest = 0L
        var counted = 0
        for (bucket in buckets) {
            val duration = bucket.endMs - bucket.startMs
            if (duration <= 0L) continue
            if (bucket.rx < 0L || bucket.tx < 0L) continue
            if (bucket.rx == 0L && bucket.tx == 0L) continue
            val effectiveEnd = if (bucket.endMs > nowMs) nowMs else bucket.endMs
            val effectiveDuration = effectiveEnd - bucket.startMs
            if (effectiveDuration <= 0L) continue
            val end = min(effectiveEnd, toMs)
            var cursor = max(bucket.startMs, fromMs)
            if (cursor >= end) continue
            counted += 1
            longest = max(longest, duration)
            while (cursor < end) {
                val next = min(nextHourStart(cursor), end)
                if (next <= cursor) break
                val before = cursor - bucket.startMs
                val after = next - bucket.startMs
                val rx = share(bucket.rx, before, after, effectiveDuration)
                val tx = share(bucket.tx, before, after, effectiveDuration)
                if (rx + tx > 0L) {
                    val day = CalendarUtil.localDay(cursor)
                    val hour = CalendarUtil.localHour(cursor)
                    val dayHours = hours.getOrPut(day) { HashMap() }
                    val appHours = dayHours.getOrPut(hour) { HashMap() }
                    add(appHours, bucket.uid, rx, tx)
                    addTotal(dayTotals, day, rx, tx)
                    addDayHourTotal(hourTotals, day, hour, rx, tx)
                    addTotal(typeDayTotals.getOrPut(bucket.networkType) { HashMap() }, day, rx, tx)
                    addTypeHourTotal(typeHourTotals.getOrPut(bucket.networkType) { HashMap() }, day, hour, rx, tx)
                    val typeDays = typeAppDays.getOrPut(bucket.networkType) { HashMap() }
                    add(typeDays.getOrPut(day) { HashMap() }, bucket.uid, rx, tx)
                    val typeHours = typeAppHours.getOrPut(bucket.networkType) { HashMap() }
                    val typeDayHours = typeHours.getOrPut(day) { HashMap() }
                    add(typeDayHours.getOrPut(hour) { HashMap() }, bucket.uid, rx, tx)
                }
                cursor = next
            }
        }
        val days = HashMap<String, MutableMap<Int, Pair<Long, Long>>>()
        for ((day, dayHours) in hours) {
            val apps = HashMap<Int, Pair<Long, Long>>()
            for (appHours in dayHours.values) {
                for ((uid, value) in appHours) add(apps, uid, value.first, value.second)
            }
            if (apps.isNotEmpty()) days[day] = apps
        }
        return BucketAttribution(
            days = days,
            hours = hours,
            bucketCount = counted,
            bucketSeconds = max(longest / 1000L, 0L),
            dayTotals = dayTotals,
            hourTotals = hourTotals,
            typeDayTotals = typeDayTotals,
            typeHourTotals = typeHourTotals,
            typeAppDays = typeAppDays,
            typeAppHours = typeAppHours,
        )
    }

    private fun addTotal(
        target: MutableMap<String, Pair<Long, Long>>,
        day: String,
        rx: Long,
        tx: Long,
    ) {
        val previous = target[day] ?: Pair(0L, 0L)
        target[day] = Pair(previous.first + rx, previous.second + tx)
    }

    private fun addDayHourTotal(
        target: MutableMap<String, MutableMap<Int, Pair<Long, Long>>>,
        day: String,
        hour: Int,
        rx: Long,
        tx: Long,
    ) {
        val dayHours = target.getOrPut(day) { HashMap() }
        val previous = dayHours[hour] ?: Pair(0L, 0L)
        dayHours[hour] = Pair(previous.first + rx, previous.second + tx)
    }

    private fun addTypeHourTotal(
        target: MutableMap<String, MutableMap<Int, Pair<Long, Long>>>,
        day: String,
        hour: Int,
        rx: Long,
        tx: Long,
    ) {
        val dayHours = target.getOrPut(day) { HashMap() }
        val previous = dayHours[hour] ?: Pair(0L, 0L)
        dayHours[hour] = Pair(previous.first + rx, previous.second + tx)
    }

    private fun add(target: MutableMap<Int, Pair<Long, Long>>, uid: Int, rx: Long, tx: Long) {
        val previous = target[uid] ?: Pair(0L, 0L)
        target[uid] = Pair(previous.first + rx, previous.second + tx)
    }

    /**
     * Part d'un octet attribuée à la tranche `[before, after)` : la différence
     * des cumuls arrondis garantit que la somme des parts vaut exactement la
     * valeur initiale.
     */
    private fun share(value: Long, before: Long, after: Long, duration: Long): Long {
        if (value <= 0L) return 0L
        val beforePart = (value.toDouble() * before.toDouble() / duration.toDouble()).toLong()
        val afterPart = (value.toDouble() * after.toDouble() / duration.toDouble()).toLong()
        return max(afterPart - beforePart, 0L)
    }

    private fun hourStart(ms: Long): Long {
        val cal = Calendar.getInstance()
        cal.timeInMillis = ms
        cal.set(Calendar.MINUTE, 0)
        cal.set(Calendar.SECOND, 0)
        cal.set(Calendar.MILLISECOND, 0)
        return cal.timeInMillis
    }

    private fun nextHourStart(ms: Long): Long {
        val cal = Calendar.getInstance()
        cal.timeInMillis = hourStart(ms)
        cal.add(Calendar.HOUR_OF_DAY, 1)
        return cal.timeInMillis
    }
}
