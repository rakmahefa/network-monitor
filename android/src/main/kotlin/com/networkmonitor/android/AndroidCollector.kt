package com.networkmonitor.android

import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.TrafficStats
import android.telephony.TelephonyManager
import android.os.Build
import android.os.Process
import android.os.SystemClock
import org.json.JSONArray
import org.json.JSONObject
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TreeMap
import java.util.concurrent.Executors
import kotlin.math.max
import kotlin.math.min
import kotlin.math.round

data class ViewState(
    val dayOffset: Long = 0L,
    val iface: String? = null,
    val ssid: String? = null,
    val autoNetwork: Boolean = true,
    val appsPeriod: Long = 1L,
    val selectedBin: Int? = null,
    val page: String = "",
)

private data class Counters(
    val rx: Long,
    val tx: Long,
)

private const val BUCKET_REFRESH_MS = 60_000L

/// Pages qui affichent les listes d'applications, miroir de
/// `data::page_shows_app_icons` côté Rust. Les icônes en base64 pèsent
/// l'essentiel du JSON qui traverse JNI : inutile de les joindre ailleurs.
internal fun pageShowsAppIcons(page: String): Boolean =
    page !in setOf("appareils", "historique", "alertes", "reglages", "diagnostics")

private const val BUCKET_MAX_RETRY_MS = 5L * 60L * 1000L
private const val BUCKET_MARGIN_MS = 6L * 60L * 60L * 1000L

/**
 * Dernier lot de buckets `NetworkStats` résolu en noms d'applications.
 * C'est un instantané immuable : le snapshot UI ne lit que lui.
 */
private data class AppBucketCache(
    val day: String,
    val fetchedAtMs: Long,
    val bucketCount: Int,
    val bucketSeconds: Long,
    val uidCount: Int,
    val days: Map<String, Map<String, Pair<Long, Long>>>,
    val hours: Map<String, Map<Int, Map<String, Pair<Long, Long>>>>,
    /** Totaux absolus par type de réseau (Wi-Fi / mobile), jour et heure. */
    val typeDays: Map<Int, Map<String, Pair<Long, Long>>>,
    val typeHours: Map<Int, Map<String, Map<Int, Pair<Long, Long>>>>,
    /** Applications par type de réseau, jour et heure (UID déjà résolus). */
    val typeAppDays: Map<Int, Map<String, Map<String, Pair<Long, Long>>>>,
    val typeAppHours: Map<Int, Map<String, Map<Int, Map<String, Pair<Long, Long>>>>>,
)

/**
 * État partagé entre le fil de collecte et le fil de rafraîchissement des
 * buckets. Toutes les mutations passent par `bucketLock`.
 *
 * `epoch` invalide les résultats d'une requête lancée avant une révocation de
 * l'accès : ils ne doivent jamais écraser l'état « accès refusé ».
 */
private data class BucketState(
    val cache: AppBucketCache? = null,
    val problem: String = "",
    val error: String = "",
    val failures: Int = 0,
    val fetching: Boolean = false,
    val epoch: Long = 0L,
    val nextAttemptMs: Long = 0L,
)

/** Collecte Android, contrats locaux et construction du snapshot `data::Snapshot`. */
class AndroidCollector(context: Context, private val store: ContractStore) {
    private val appContext = context.applicationContext
    private val icons = Icons(appContext)
    private val installedUids = UidCache()

    private var trafficModel: TrafficModel? = null
    private var trafficError = ""
    private var appHours: MutableMap<String, MutableMap<Int, MutableMap<String, Pair<Long, Long>>>>? = null
    private var appDays: JSONObject? = null
    private var knownApps: JSONObject? = null
    private var knownChanged = false
    private var seeded = false
    private var seedDeadlineMs = 0L
    private var lastCounters: Map<String, Pair<Long, Long>>? = null
    private var lastUidCounters: Map<Int, Pair<Long, Long>>? = null
    private var lastSampleElapsedMs = 0L
    private var lastTrafficSaveMs = 0L
    private var lastTrafficRevision = -1L
    private var lastHoursSaveMs = 0L
    private var lastQuotaSaveMs = 0L
    private var lastSummaryMs = 0L
    private var quotaNotifyState: QuotaNotifyState? = null
    private var lastSsidSaveMs = 0L
    private var lastDevicesWriteMs = 0L
    private var sharingLoaded = false
    private var sharingDays: MutableMap<String, Pair<Long, Long>> = TreeMap()
    private var sharingKnown: MutableList<String> = ArrayList()
    private var sharingActive: List<String> = emptyList()
    private var sharingDetectMs = 0L
    private var lastSharingSaveMs = 0L
    private var sharingDirty = false
    private var sharingDay = ""
    private var sharingLastError = ""

    private var storeCacheRevision = -1L
    private var storeCache: TrafficStore? = null
    private var ssidCacheRevision = -1L
    private var ssidCacheToday = ""
    private var ssidCacheCurrent: CurrentSsidState? = null
    private var ssidCacheDoc: JSONObject? = null
    private var quotaCacheRevision = -1L
    private var quotaCacheToday = ""
    private var quotaCacheKey = ""
    private var quotaCacheDoc: JSONObject? = null

    private val bucketLock = Any()
    private val bucketLogLock = Any()
    private var bucketState = BucketState()
    private val bucketExecutor = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "networkstats").apply { isDaemon = true }
    }
    private var appBucketAppliedMs = 0L
    private var appBucketLoggedDay = ""
    private var appBucketErrorLoggedKey = ""

    private var totalsLoaded = false
    private var totalsDay = ""
    private var totalsSince = ""
    private var totalsSource = ""
    private var totalsApps = LinkedHashMap<String, Pair<Long, Long>>()
    private var totalsDirty = false
    private var baseRx = -1L
    private var baseTx = -1L
    private var latestDeviceRx = 0L
    private var latestDeviceTx = 0L

    private var ssidLoaded = false
    private var currentSsid = CurrentSsidState()
    private var seenInterfaces: MutableMap<String, String>? = null

    private var aboveSamples = 0
    private var lastSpikeElapsedMs: Long? = null

    @Synchronized
    fun collect(view: ViewState, forceSummary: Boolean = false): String {
        return try {
            buildSnapshot(view, forceSummary).toString()
        } catch (error: Throwable) {
            NetworkMonitorLog.error("collecteur: buildSnapshot en échec", error)
            fallbackSnapshot(view, "collecte Android indisponible : ${error.message ?: error.javaClass.simpleName}").toString()
        }
    }

    /// Pas de `@Synchronized` ici : le verrou du collecteur sert à `collect()`,
    /// qui construit tout le snapshot. `Icons` a le sien (`iconFor`), et une
    /// lecture d'icône n'a aucune raison d'attendre une collecte en cours.
    fun readIcon(name: String): String = icons.readIconJson(name)

    // ------------------------------------------------------------------ init

    private fun ensureLoaded(today: String) {
        val nowElapsed = SystemClock.elapsedRealtime()
        if (knownApps == null) {
            knownApps = store.loadKnownApps()
            seeded = knownApps!!.length() > 0
            seedDeadlineMs = nowElapsed + 25_000L
        }
        if (trafficModel == null) {
            val loaded = TrafficStore.read(store)
            trafficError = loaded.error
            val model = TrafficModel()
            model.load(loaded)
            trafficModel = model
            // Le fichier reflète déjà ce modèle : rien à réécrire tant que rien ne bouge.
            lastTrafficRevision = model.revision
        }
        if (appHours == null) {
            appHours = loadAppHours()
        }
        if (appDays == null) {
            appDays = loadAppDays()
            if (!store.appDaysFile.exists()) saveAppDays()
        }
        if (!totalsLoaded) {
            loadTotals(today)
        }
        if (!ssidLoaded) {
            currentSsid = SsidTraffic.readCurrent(store)
            ssidLoaded = true
        }
        ensureSharingLoaded()
        if (!store.appHoursFile.exists()) {
            saveAppHours(today)
        }
        if (!store.ipHoursFile.exists()) {
            try {
                store.atomicWrite(
                    store.ipHoursFile,
                    JSONObject()
                        .put("version", 1)
                        .put("kind", "ip-hours")
                        .put("days", JSONObject()),
                )
            } catch (_: Throwable) {
            }
        }
        if (!store.trafficFile.exists()) {
            try {
                val model = trafficModel ?: TrafficModel()
                store.atomicWriteText(store.trafficFile, model.toJsonText(today) + "\n")
                lastTrafficRevision = model.revision
                lastTrafficSaveMs = nowElapsed
            } catch (_: Throwable) {
            }
        }
        if (!store.trackingFile.exists()) {
            try {
                Tracking.publish(store, store.loadConfig(), today)
            } catch (_: Throwable) {
            }
        }
    }

    // ------------------------------------------------------------ app-totals

    private fun loadTotals(today: String) {
        totalsLoaded = true
        totalsDirty = false
        totalsDay = today
        totalsSince = CalendarUtil.localClock()
        baseRx = -1L
        baseTx = -1L
        totalsSource = ""
        totalsApps = LinkedHashMap()
        if (!store.appTotalsFile.exists()) return
        val doc = try {
            JSONObject(store.readText(store.appTotalsFile))
        } catch (_: Throwable) {
            return
        }
        val day = doc.str("day")
        val apps = doc.obj("apps") ?: JSONObject()
        if (day != today) {
            archiveDay(day, apps)
            return
        }
        val baseRxValue = doc.raw("base_rx")
        val baseTxValue = doc.raw("base_tx")
        if (baseRxValue != null && baseTxValue != null) {
            baseRx = doc.i64("base_rx", -1L)
            baseTx = doc.i64("base_tx", -1L)
        }
        totalsSince = doc.str("since")
        totalsSource = doc.str("source")
        for (name in apps.keysList()) {
            val entry = apps.obj(name) ?: continue
            val rx = entry.u64("rx")
            val tx = entry.u64("tx")
            if (rx + tx > 0) totalsApps[name] = Pair(rx, tx)
        }
    }

    private fun saveTotals() {
        if (!totalsDirty) return
        val apps = JSONObject()
        for ((name, value) in totalsApps.toSortedMap()) {
            apps.put(name, JSONObject().put("rx", value.first).put("tx", value.second))
        }
        val doc = JSONObject()
            .put("version", 2)
            .put("day", totalsDay)
            .put("since", totalsSince)
            .put("source", totalsSource)
            .put("start_rx", 0L)
            .put("start_tx", 0L)
            .put("apps", apps)
            .put("base_rx", max(baseRx, 0L))
            .put("base_tx", max(baseTx, 0L))
        try {
            store.atomicWriteCompact(store.appTotalsFile, doc)
            totalsDirty = false
        } catch (_: Throwable) {
        }
    }

    private fun loadAppDays(): JSONObject {
        val days = if (store.appDaysFile.exists()) {
            try {
                val raw = JSONObject(store.readText(store.appDaysFile))
                raw.obj("days") ?: JSONObject()
            } catch (_: Throwable) {
                JSONObject()
            }
        } else JSONObject()
        return days
    }

    private fun saveAppDays() {
        val days = appDays ?: return
        try {
            store.atomicWrite(
                store.appDaysFile,
                JSONObject().put("version", 1).put("days", days),
            )
        } catch (_: Throwable) {
        }
    }

    private fun pruneAppDays() {
        val days = appDays ?: return
        val keys = days.keysList().sorted().toMutableList()
        while (keys.size > 30) {
            val oldest = keys.removeAt(0)
            days.remove(oldest)
        }
    }

    /**
     * Range les totaux complets d'une journée. On remplace l'entrée au lieu de
     * l'additionner : un redémarrage ou un recalcul de buckets ne doit jamais
     * créer de double comptage.
     */
    private fun archiveDay(day: String, apps: JSONObject) {
        if (day.isEmpty() || apps.length() == 0) return
        val days = appDays ?: JSONObject().also { appDays = it }
        val target = JSONObject()
        for (name in apps.keysList()) {
            val entry = apps.obj(name) ?: continue
            val rx = entry.u64("rx")
            val tx = entry.u64("tx")
            if (rx + tx == 0L) continue
            target.put(name, JSONObject().put("rx", rx).put("tx", tx))
        }
        if (target.length() > 0) days.put(day, target)
        pruneAppDays()
        saveAppDays()
    }

    private fun archiveNamedDay(day: String, apps: Map<String, Pair<Long, Long>>) {
        val doc = JSONObject()
        for ((name, value) in apps) {
            if (value.first + value.second <= 0L) continue
            doc.put(name, JSONObject().put("rx", value.first).put("tx", value.second))
        }
        archiveDay(day, doc)
    }

    // ------------------------------------------------------------ app-hours

    private fun loadAppHours(): MutableMap<String, MutableMap<Int, MutableMap<String, Pair<Long, Long>>>> {
        val out = HashMap<String, MutableMap<Int, MutableMap<String, Pair<Long, Long>>>>()
        val doc = when (val loaded = store.readContract(store.appHoursFile, "app-hours")) {
            is ReadResult.Ok -> loaded.value
            is ReadResult.Err -> return out
        }
        val days = doc.obj("days") ?: return out
        for (day in days.keysList()) {
            val hours = days.obj(day) ?: continue
            for (hourKey in hours.keysList()) {
                val hour = hourKey.toIntOrNull() ?: continue
                if (hour !in 0..23) continue
                val apps = hours.obj(hourKey) ?: continue
                val bucket = out.getOrPut(day) { HashMap() }.getOrPut(hour) { HashMap() }
                for (name in apps.keysList()) {
                    val entry = apps.obj(name) ?: continue
                    val rx = entry.u64("rx")
                    val tx = entry.u64("tx")
                    if (rx + tx > 0) {
                        val previous = bucket[name] ?: Pair(0L, 0L)
                        bucket[name] = Pair(previous.first + rx, previous.second + tx)
                    }
                }
            }
        }
        return out
    }

    private fun saveAppHours(today: String) {
        val model = appHours ?: return
        val base = CalendarUtil.parseDay(today)
        val cutoff = if (base != null) CalendarUtil.formatDay(base - 29L) else today
        val daysOut = JSONObject()
        for (day in model.keys.filter { it >= cutoff }.sorted()) {
            val hours = model[day] ?: continue
            val hoursOut = JSONObject()
            for (hour in hours.keys.sorted()) {
                val apps = hours[hour] ?: continue
                val appsOut = JSONObject()
                for (name in apps.keys.sorted()) {
                    val value = apps[name]!!
                    if (value.first + value.second > 0) {
                        appsOut.put(name, JSONObject().put("rx", value.first).put("tx", value.second))
                    }
                }
                if (appsOut.length() > 0) hoursOut.put(hour.toString(), appsOut)
            }
            if (hoursOut.length() > 0) daysOut.put(day, hoursOut)
        }
        try {
            store.atomicWriteCompact(
                store.appHoursFile,
                JSONObject()
                    .put("version", 1)
                    .put("kind", "app-hours")
                    .put("days", daysOut),
            )
        } catch (_: Throwable) {
        }
    }

    // --------------------------------------------------------------- sampling

    private fun sampleUidDeltas(): Map<String, Pair<Long, Long>> {
        // Temps réel uniquement : TrafficStats ne voit que l'UID appelant, ce
        // qui est exact pour l'application elle-même. Les autres applications
        // viennent des buckets NetworkStats, avec leur granularité propre.
        return sampleUidDeltasTrafficStats()
    }

    private fun sampleUidDeltasTrafficStats(): Map<String, Pair<Long, Long>> {
        val uids = LinkedHashSet<Int>()
        uids.addAll(lastUidCounters?.keys ?: emptySet())
        uids.add(Process.myUid())
        for (uid in installedUids.get(SystemClock.elapsedRealtime(), ::loadInstalledUids)) {
            uids.add(uid)
        }
        val current = HashMap<Int, Pair<Long, Long>>()
        val deltas = LinkedHashMap<String, Pair<Long, Long>>()
        for (uid in uids) {
            val rx = TrafficStats.getUidRxBytes(uid)
            val tx = TrafficStats.getUidTxBytes(uid)
            if (rx < 0L || tx < 0L) continue
            current[uid] = Pair(rx, tx)
            val previous = lastUidCounters?.get(uid) ?: continue
            val deltaRx = max(rx - previous.first, 0L)
            val deltaTx = max(tx - previous.second, 0L)
            if (deltaRx + deltaTx == 0L) continue
            val name = icons.appNameForUid(uid) ?: continue
            val old = deltas[name] ?: Pair(0L, 0L)
            deltas[name] = Pair(old.first + deltaRx, old.second + deltaTx)
        }
        lastUidCounters = current
        return deltas
    }

    private fun loadInstalledUids(): IntArray {
        return try {
            appContext.packageManager
                .getInstalledApplications(0)
                .map { it.uid }
                .distinct()
                .toIntArray()
        } catch (_: Throwable) {
            IntArray(0)
        }
    }

    private fun mobileSubscriberId(): String? {
        return try {
            val telephony = appContext.getSystemService(Context.TELEPHONY_SERVICE) as? TelephonyManager
            telephony?.subscriberId
        } catch (_: SecurityException) {
            null
        } catch (_: Throwable) {
            null
        }
    }

    // ------------------------------------------------------ application buckets

    private fun refreshAppBuckets(today: String, nowMs: Long, usageGranted: Boolean) {
        if (!usageGranted) {
            synchronized(bucketLock) {
                val state = bucketState
                val alreadyDenied = state.problem == AppsStatusResolver.PROBLEM_PERMISSION_DENIED && !state.fetching
                bucketState = state.copy(
                    problem = AppsStatusResolver.PROBLEM_PERMISSION_DENIED,
                    error = AppsStatusResolver.ERROR_PERMISSION_DENIED,
                    failures = 0,
                    fetching = false,
                    epoch = if (alreadyDenied) state.epoch else state.epoch + 1L,
                    nextAttemptMs = 0L,
                )
            }
            logAppBucketError(
                today,
                AppsStatusResolver.PROBLEM_PERMISSION_DENIED,
                AppsStatusResolver.ERROR_PERMISSION_DENIED,
            )
            return
        }
        val yesterday = CalendarUtil.addDays(today, -1L) ?: return
        val yesterdayStart = CalendarUtil.localDayStart(yesterday) ?: return
        var epoch = 0L
        var shouldStart = false
        synchronized(bucketLock) {
            val state = bucketState
            val cached = state.cache
            val cachedToday = cached != null && cached.day == today
            val age = if (cached != null) nowMs - cached.fetchedAtMs else -1L
            val fresh = cachedToday && state.problem.isEmpty() &&
                age in 0L until BUCKET_REFRESH_MS
            if (fresh) return
            if (state.fetching) return
            if (nowMs < state.nextAttemptMs) return
            epoch = state.epoch
            val wasDenied = state.problem == AppsStatusResolver.PROBLEM_PERMISSION_DENIED
            bucketState = state.copy(
                fetching = true,
                problem = if (wasDenied) "" else state.problem,
                error = if (wasDenied) "" else state.error,
            )
            shouldStart = true
        }
        if (!shouldStart) return
        try {
            bucketExecutor.execute { runBucketRefresh(today, nowMs, yesterdayStart, epoch) }
        } catch (error: Throwable) {
            failBucketRefresh(
                today,
                epoch,
                AppsStatusResolver.PROBLEM_QUERY_FAILED,
                "planification du rafraîchissement NetworkStats impossible (${error.javaClass.simpleName})",
            )
        }
    }

    private fun runBucketRefresh(today: String, nowMs: Long, yesterdayStart: Long, epoch: Long) {
        try {
            val fetched = AppBuckets.fetch(
                appContext,
                yesterdayStart - BUCKET_MARGIN_MS,
                nowMs + BUCKET_MARGIN_MS,
                mobileSubscriberId(),
            )
            val detail = if (fetched.errors.isEmpty()) "" else " (${fetched.errors.joinToString(" · ")})"
            val failure = AppBuckets.fetchFailure(fetched)
            if (failure != null) {
                failBucketRefresh(today, epoch, failure.problem, "${failure.message}$detail")
                return
            }
            val attribution = AppBuckets.attribute(fetched.buckets, yesterdayStart, nowMs, nowMs)
            if (attribution.bucketCount == 0) {
                failBucketRefresh(
                    today,
                    epoch,
                    AppsStatusResolver.PROBLEM_NO_BUCKETS,
                    "aucun bucket NetworkStats dans la fenêtre$detail",
                )
                return
            }
            val uids = HashSet<Int>()
            for (apps in attribution.days.values) uids.addAll(apps.keys)
            val names = HashMap<Int, String>()
            var unresolved = 0
            for (uid in uids) {
                val name = icons.appNameForUid(uid)
                if (name == null) unresolved += 1 else names[uid] = name
            }
            if (uids.isNotEmpty() && names.isEmpty()) {
                failBucketRefresh(
                    today,
                    epoch,
                    AppsStatusResolver.PROBLEM_UID_RESOLUTION_FAILED,
                    "aucun UID résolu parmi ${uids.size} UID(s)$detail",
                )
                return
            }
            val days = resolveBucketDays(attribution.days, names)
            val hours = resolveBucketHours(attribution.hours, names)
            val cache = AppBucketCache(
                day = today,
                fetchedAtMs = nowMs,
                bucketCount = attribution.bucketCount,
                bucketSeconds = attribution.bucketSeconds,
                uidCount = uids.size,
                days = days,
                hours = hours,
                typeDays = attribution.typeDayTotals,
                typeHours = attribution.typeHourTotals,
                typeAppDays = resolveTypeAppDays(attribution.typeAppDays, names),
                typeAppHours = resolveTypeAppHours(attribution.typeAppHours, names),
            )
            val doneMs = System.currentTimeMillis()
            var installed = false
            synchronized(bucketLock) {
                val state = bucketState
                if (state.epoch == epoch) {
                    bucketState = state.copy(
                        cache = cache,
                        problem = "",
                        error = "",
                        failures = 0,
                        fetching = false,
                        nextAttemptMs = doneMs + BUCKET_REFRESH_MS,
                    )
                    installed = true
                }
            }
            if (!installed) return
            val shouldLog = synchronized(bucketLogLock) {
                if (appBucketLoggedDay == today) {
                    false
                } else {
                    appBucketLoggedDay = today
                    true
                }
            }
            if (shouldLog) {
                val unresolvedNote = if (unresolved > 0) ", $unresolved UID(s) non résolu(s)" else ""
                NetworkMonitorLog.info(
                    "networkstats: ${attribution.bucketCount} bucket(s), ${uids.size} UID(s), " +
                        "granularité ${attribution.bucketSeconds}s$unresolvedNote$detail",
                )
            }
        } catch (error: Throwable) {
            failBucketRefresh(
                today,
                epoch,
                AppsStatusResolver.PROBLEM_QUERY_FAILED,
                "requête NetworkStats en échec (${error.javaClass.simpleName}: ${error.message ?: "inconnue"})",
            )
        }
    }

    private fun failBucketRefresh(today: String, epoch: Long, problem: String, message: String) {
        val doneMs = System.currentTimeMillis()
        var applied = false
        synchronized(bucketLock) {
            val state = bucketState
            if (state.epoch != epoch) return
            val failures = state.failures + 1
            val factor = 1L shl (failures - 1).coerceIn(0, 3)
            val backoff = min(BUCKET_REFRESH_MS * factor, BUCKET_MAX_RETRY_MS)
            bucketState = state.copy(
                problem = problem,
                error = message,
                failures = failures,
                fetching = false,
                nextAttemptMs = doneMs + backoff,
            )
            applied = true
        }
        if (applied) logAppBucketError(today, problem, message)
    }

    private fun logAppBucketError(today: String, problem: String, message: String) {
        val key = "$today|$problem"
        val shouldLog = synchronized(bucketLogLock) {
            if (appBucketErrorLoggedKey == key) {
                false
            } else {
                appBucketErrorLoggedKey = key
                true
            }
        }
        if (shouldLog) NetworkMonitorLog.error("networkstats: $message")
    }

    private fun resolveBucketDays(
        days: Map<String, Map<Int, Pair<Long, Long>>>,
        names: Map<Int, String>,
    ): Map<String, Map<String, Pair<Long, Long>>> {
        val out = HashMap<String, Map<String, Pair<Long, Long>>>()
        for ((day, apps) in days) {
            val named = HashMap<String, Pair<Long, Long>>()
            for ((uid, value) in apps) {
                val name = names[uid] ?: continue
                val old = named[name] ?: Pair(0L, 0L)
                named[name] = Pair(old.first + value.first, old.second + value.second)
            }
            if (named.isNotEmpty()) out[day] = named
        }
        return out
    }

    private fun resolveBucketHours(
        hours: Map<String, Map<Int, Map<Int, Pair<Long, Long>>>>,
        names: Map<Int, String>,
    ): Map<String, Map<Int, Map<String, Pair<Long, Long>>>> {
        val out = HashMap<String, Map<Int, Map<String, Pair<Long, Long>>>>()
        for ((day, dayHours) in hours) {
            val namedDay = HashMap<Int, Map<String, Pair<Long, Long>>>()
            for ((hour, apps) in dayHours) {
                val named = HashMap<String, Pair<Long, Long>>()
                for ((uid, value) in apps) {
                    val name = names[uid] ?: continue
                    val old = named[name] ?: Pair(0L, 0L)
                    named[name] = Pair(old.first + value.first, old.second + value.second)
                }
                if (named.isNotEmpty()) namedDay[hour] = named
            }
            out[day] = namedDay
        }
        return out
    }

    private fun resolveTypeAppDays(
        source: Map<Int, Map<String, Map<Int, Pair<Long, Long>>>>,
        names: Map<Int, String>,
    ): Map<Int, Map<String, Map<String, Pair<Long, Long>>>> {
        val out = HashMap<Int, Map<String, Map<String, Pair<Long, Long>>>>()
        for ((type, days) in source) out[type] = resolveBucketDays(days, names)
        return out
    }

    private fun resolveTypeAppHours(
        source: Map<Int, Map<String, Map<Int, Map<Int, Pair<Long, Long>>>>>,
        names: Map<Int, String>,
    ): Map<Int, Map<String, Map<Int, Map<String, Pair<Long, Long>>>>> {
        val out = HashMap<Int, Map<String, Map<Int, Map<String, Pair<Long, Long>>>>>()
        for ((type, hours) in source) out[type] = resolveBucketHours(hours, names)
        return out
    }

    /**
     * Remplace les données de la journée par celles des buckets. On n'additionne
     * jamais : un recalcul complet reste idempotent après redémarrage.
     *
     * Retourne vrai quand un nouveau cache a été appliqué (pour forcer la
     * réécriture immédiate des contrats dérivés).
     */
    private fun applyAppBuckets(
        today: String,
        state: NetworkState,
        knownInterfaces: Collection<String>,
    ): Boolean {
        val cache = synchronized(bucketLock) { bucketState.cache } ?: return false
        if (cache.day != today) return false
        if (cache.fetchedAtMs <= appBucketAppliedMs) return false
        val model = trafficModel
        // Les buckets ne couvrent que Wi-Fi, mobile et tunnels : la part
        // Ethernet/USB du jour, mesurée depuis TrafficStats, doit survivre au
        // remplacement des totaux par les buckets.
        val coveredIface = { iface: String -> TrafficReconciliation.isCoveredByBuckets(iface) }
        val dayApps: Map<String, Pair<Long, Long>> = cache.days[today] ?: emptyMap()
        val nextTotals = AppTotals.merge(dayApps, model?.days?.get(today)?.values ?: emptyList(), coveredIface)
        if (nextTotals != totalsApps || totalsSource != "networkstats") totalsDirty = true
        totalsApps = LinkedHashMap(nextTotals)
        totalsSource = "networkstats"
        val hours = appHours ?: HashMap<String, MutableMap<Int, MutableMap<String, Pair<Long, Long>>>>().also {
            appHours = it
        }
        hours[today] = AppTotals.mergeHours(
            cache.hours[today] ?: emptyMap(),
            AppTotals.factsByHour(model?.hours ?: emptyMap(), today),
            coveredIface,
        )
        for ((day, dayHours) in cache.hours) {
            if (day == today) continue
            hours[day] = mutableHours(dayHours)
        }
        for ((day, apps) in cache.days) {
            if (day == today) continue
            archiveNamedDay(day, AppTotals.merge(apps, model?.days?.get(day)?.values ?: emptyList(), coveredIface))
        }
        if (model != null) {
            applyBucketTraffic(model, cache, today, state, knownInterfaces)
        }
        appBucketAppliedMs = cache.fetchedAtMs
        return true
    }

    /**
     * Reconstruit les faits `traffic.json` des jours couverts par les buckets.
     *
     * Les buckets ne distinguent que Wi-Fi et mobile : le Wi-Fi est rattaché au
     * SSID courant s'il est connu, sinon à « SSID masqué ». Le reliquat non
     * résolu (UID système, applications inconnues) devient « Non attribué ».
     */
    @Suppress("DEPRECATION")
    private fun applyBucketTraffic(
        model: TrafficModel,
        cache: AppBucketCache,
        today: String,
        state: NetworkState,
        knownInterfaces: Collection<String>,
    ) {
        val seen = loadSeenInterfaces()
        val candidates = LinkedHashSet<String>()
        candidates.addAll(knownInterfaces)
        candidates.addAll(seen.keys)
        if (state.activeIface.isNotEmpty()) candidates.add(state.activeIface)
        if (state.wifiIface.isNotEmpty()) candidates.add(state.wifiIface)
        val wifiIface = when {
            state.wifiIface.isNotEmpty() -> state.wifiIface
            state.activeIface.isNotEmpty() &&
                (state.transport == NetworkCapabilities.TRANSPORT_WIFI || NetworkUtil.isWifiName(state.activeIface)) ->
                state.activeIface
            else -> candidates.firstOrNull {
                NetworkUtil.isWifiName(it) ||
                    seen[it] == SsidTraffic.SSID_MASQUE ||
                    (state.ssid.isNotEmpty() && seen[it] == state.ssid)
            } ?: ""
        }
        val mobileIface = when {
            state.activeIface.isNotEmpty() &&
                (state.transport == NetworkCapabilities.TRANSPORT_CELLULAR || NetworkUtil.isMobileName(state.activeIface)) ->
                state.activeIface
            else -> candidates.firstOrNull {
                NetworkUtil.isMobileName(it) || seen[it] == SsidTraffic.DONNEES_MOBILES
            } ?: ""
        }
        val wifiObserved =
            state.ssid.isNotEmpty() && wifiIface.isNotEmpty() && wifiIface == state.wifiIface
        val knownWifiNetworks = model.days[today]?.values.orEmpty()
            .filter { wifiIface.isEmpty() || it.iface == wifiIface }
            .sortedByDescending { it.total }
            .map { it.network }
        val wifiNetwork = BucketSsidPolicy.wifiNetwork(
            currentSsid = state.ssid,
            wifiObserved = wifiObserved,
            knownWifiNetworks = knownWifiNetworks,
        )
        val covered = BucketSsidPolicy.coveredDays(today)

        val dayFacts = HashMap<String, MutableList<TrafficFact>>()
        val hourFacts = HashMap<String, MutableList<TrafficFact>>()

        fun addDay(day: String, fact: TrafficFact) {
            dayFacts.getOrPut(day) { ArrayList() }.add(fact)
        }

        fun addHour(hourKey: String, fact: TrafficFact) {
            hourFacts.getOrPut(hourKey) { ArrayList() }.add(fact)
        }

        for ((type, days) in cache.typeDays) {
            val iface = when (type) {
                ConnectivityManager.TYPE_WIFI -> wifiIface
                ConnectivityManager.TYPE_MOBILE -> mobileIface
                else -> ""
            }
            val network = when (type) {
                ConnectivityManager.TYPE_WIFI -> wifiNetwork
                ConnectivityManager.TYPE_MOBILE -> SsidTraffic.DONNEES_MOBILES
                else -> SsidTraffic.HORS_WIFI
            }
            val appDaysByDay = cache.typeAppDays[type] ?: emptyMap()
            for ((day, total) in days) {
                val apps = appDaysByDay[day] ?: emptyMap()
                var appRx = 0L
                var appTx = 0L
                for ((name, value) in apps) {
                    if (value.first + value.second <= 0L) continue
                    addDay(day, TrafficFact(name, network, iface, value.first, value.second))
                    appRx += value.first
                    appTx += value.second
                }
                val restRx = max(total.first - appRx, 0L)
                val restTx = max(total.second - appTx, 0L)
                if (restRx + restTx > 0L) {
                    addDay(day, TrafficFact(TrafficStore.APP_OTHER, network, iface, restRx, restTx))
                }
            }

            val hourTotals = cache.typeHours[type] ?: emptyMap()
            val appHoursByDay = cache.typeAppHours[type] ?: emptyMap()
            val daysWithHours = (hourTotals.keys + appHoursByDay.keys).toSet()
            for (day in daysWithHours) {
                val totalsByHour = hourTotals[day] ?: emptyMap()
                val appsByHour = appHoursByDay[day] ?: emptyMap()
                val hours = (totalsByHour.keys + appsByHour.keys).toSet()
                for (hour in hours) {
                    val total = totalsByHour[hour] ?: Pair(0L, 0L)
                    val apps = appsByHour[hour] ?: emptyMap()
                    val hourKey = CalendarUtil.hourKey(day, hour)
                    var appRx = 0L
                    var appTx = 0L
                    for ((name, value) in apps) {
                        if (value.first + value.second <= 0L) continue
                        addHour(hourKey, TrafficFact(name, network, iface, value.first, value.second))
                        appRx += value.first
                        appTx += value.second
                    }
                    val restRx = max(total.first - appRx, 0L)
                    val restTx = max(total.second - appTx, 0L)
                    if (restRx + restTx > 0L) {
                        addHour(hourKey, TrafficFact(TrafficStore.APP_OTHER, network, iface, restRx, restTx))
                    }
                }
            }
        }
        model.replaceDays(
            covered,
            dayFacts,
            hourFacts,
            preserveNetworks = setOf(SsidTraffic.HORS_WIFI),
        )
    }

    private fun mutableHours(
        source: Map<Int, Map<String, Pair<Long, Long>>>,
    ): MutableMap<Int, MutableMap<String, Pair<Long, Long>>> {
        val out = HashMap<Int, MutableMap<String, Pair<Long, Long>>>()
        for ((hour, apps) in source) out[hour] = HashMap(apps)
        return out
    }

    // --------------------------------------------------------------- snapshot

    private fun ensureSharingLoaded() {
        if (sharingLoaded) return
        val loaded = Sharing.load(store)
        sharingDays = loaded.first
        sharingKnown = loaded.second
        sharingLoaded = true
    }

    private fun loadSeenInterfaces(): MutableMap<String, String> {
        seenInterfaces?.let { return it }
        val map = LinkedHashMap<String, String>()
        if (store.interfacesFile.exists()) {
            try {
                val value = JSONObject(store.readText(store.interfacesFile))
                val obj = value.optJSONObject("interfaces") ?: value
                for (key in obj.keysList()) {
                    val label = obj.optString(key, "")
                    if (label.isNotEmpty()) map[key] = label
                }
            } catch (_: Exception) {
            }
        }
        seenInterfaces = map
        return map
    }

    private fun buildSnapshot(view: ViewState, forceSummary: Boolean = false): JSONObject {
        pageShowsIcons = pageShowsAppIcons(view.page)
        val nowWall = System.currentTimeMillis()
        val nowElapsed = SystemClock.elapsedRealtime()
        val today = CalendarUtil.localDay(nowWall)
        ensureLoaded(today)

        val config = store.loadConfig()
        val settings = Alerts.settingsFromConfig(config)
        val excluded = Tracking.excludedFromConfig(config).toSet()
        val ignoreInterfaces = HashSet<String>()
        config.obj("alerts")?.arr("ignore_interfaces")?.strings()?.forEach { ignoreInterfaces.add(it) }
        if (ignoreInterfaces.isEmpty()) ignoreInterfaces.add("lo")

        val state = NetworkUtil.currentState(appContext)
        val wifiPermissionGranted = Permissions.wifiGranted(appContext)
        val usageAccessGranted = Permissions.usageGranted(appContext)
        val notificationPermissionGranted = Permissions.notificationGranted(appContext)

        // 1. Compteurs d'interface.
        TetheringState.ensureRegistered(appContext)
        val counterRead = NetworkUtil.readCountersWithError()
        var counters = counterRead.values
            .filterKeys { it != "lo" && it !in ignoreInterfaces }
        if (counters.isEmpty()) {
            counters = NetworkUtil.fallbackCounters(state.activeIface)
                .filterKeys { it != "lo" && it !in ignoreInterfaces }
        }
        val sharingError = when {
            counterRead.error.isEmpty() -> ""
            counters.isNotEmpty() -> "compteurs par interface indisponibles"
            else -> counterRead.error
        }
        val deviceRx = counters.values.sumOf { it.first }
        val deviceTx = counters.values.sumOf { it.second }
        latestDeviceRx = deviceRx
        latestDeviceTx = deviceTx

        val elapsed = if (lastSampleElapsedMs > 0L) {
            max((nowElapsed - lastSampleElapsedMs) / 1000.0, 1e-6)
        } else 0.0
        val rates = HashMap<String, Pair<Double, Double>>()
        val deltaBytes = HashMap<String, Pair<Long, Long>>()
        val previousCounters = lastCounters
        if (previousCounters != null && elapsed > 0.0) {
            for ((name, delta) in CounterBaseline.deltas(previousCounters, counters)) {
                deltaBytes[name] = delta
                rates[name] = Pair(delta.first / elapsed, delta.second / elapsed)
            }
        }
        lastCounters = counters
        lastSampleElapsedMs = nowElapsed

        // 1 bis. Partage Wi-Fi (point d'accès) : volume du jour, hors quota.
        ensureSharingLoaded()
        if (sharingDay != today) {
            sharingDay = today
            sharingDirty = true
        }
        if (sharingDetectMs == 0L || nowElapsed - sharingDetectMs >= Sharing.DETECT_MS) {
            val withAddress = NetworkUtil.localAddresses().values.toSet()
            val interfaceNames = NetworkUtil.interfaceNames() ?: emptyList()
            val detected = Sharing.detect(
                counters,
                state,
                withAddress,
                interfaceNames,
                TetheringState.interfaces(),
            )
            if (detected != sharingActive) {
                sharingActive = detected
                sharingDirty = true
            }
            for (name in detected) {
                if (!sharingKnown.contains(name)) {
                    sharingKnown.add(name)
                    sharingDirty = true
                }
            }
            sharingKnown.sort()
            sharingDetectMs = nowElapsed
        }
        if (sharingActive.isNotEmpty()) {
            var sharingRx = 0L
            var sharingTx = 0L
            for (name in sharingActive) {
                val delta = deltaBytes[name] ?: continue
                sharingRx += delta.first
                sharingTx += delta.second
            }
            if (sharingRx + sharingTx > 0L) {
                val previous = sharingDays[today] ?: Pair(0L, 0L)
                sharingDays[today] = Pair(previous.first + sharingRx, previous.second + sharingTx)
                sharingDirty = true
            }
        }
        val sharingDaysBefore = sharingDays.size
        Sharing.prune(sharingDays, today)
        if (sharingDays.size != sharingDaysBefore) sharingDirty = true
        if (sharingError != sharingLastError) {
            sharingLastError = sharingError
            sharingDirty = true
        }
        val sharingDoc = Sharing.buildDoc(today, sharingActive, sharingKnown, sharingDays, sharingError)
        val sharingDue = lastSharingSaveMs == 0L || nowElapsed - lastSharingSaveMs >= Sharing.SAVE_MS
        if ((sharingDirty || !store.sharingFile.exists()) && (sharingDue || !store.sharingFile.exists())) {
            try {
                store.atomicWrite(store.sharingFile, sharingDoc)
            } catch (_: Throwable) {
            }
            lastSharingSaveMs = nowElapsed
            sharingDirty = false
        }
        val sharingSet = sharingActive.toSet()
        val sharingTodayRx = sharingDays[today]?.first ?: 0L
        val sharingTodayTx = sharingDays[today]?.second ?: 0L
        val sharingTodayTotal = sharingTodayRx + sharingTodayTx

        // 2. Base du jour et bascule de journée.
        val daySwitched = totalsDay != today
        if (daySwitched) {
            if (totalsDay.isNotEmpty()) {
                val apps = JSONObject()
                for ((name, value) in totalsApps) {
                    apps.put(name, JSONObject().put("rx", value.first).put("tx", value.second))
                }
                archiveDay(totalsDay, apps)
            }
            totalsDay = today
            totalsApps = LinkedHashMap()
            totalsSource = ""
            totalsSince = CalendarUtil.localClock(nowWall)
            baseRx = -1L
            baseTx = -1L
            totalsDirty = true
        }
        val baseMissing = baseRx < 0L || baseTx < 0L
        if (baseMissing) {
            baseRx = deviceRx
            baseTx = deviceTx
            if (totalsSince.isEmpty()) totalsSince = CalendarUtil.localClock(nowWall)
            totalsDirty = true
        }
        val baseline = if (daySwitched || baseMissing) {
            CounterBaseline.NONE
        } else {
            CounterBaseline.decide(previousCounters, counters)
        }
        if (baseline.reset) {
            // Vrai redémarrage : on archive la journée avant de repartir de zéro.
            if (totalsApps.isNotEmpty()) {
                val apps = JSONObject()
                for ((name, value) in totalsApps) {
                    apps.put(name, JSONObject().put("rx", value.first).put("tx", value.second))
                }
                archiveDay(today, apps)
            }
            totalsApps = LinkedHashMap()
            totalsSource = ""
            synchronized(bucketLock) {
                val state = bucketState
                bucketState = state.copy(
                    cache = null,
                    failures = 0,
                    fetching = false,
                    epoch = state.epoch + 1L,
                    nextAttemptMs = 0L,
                )
            }
            appBucketAppliedMs = 0L
            baseRx = 0L
            baseTx = 0L
            totalsSince = CalendarUtil.localClock(nowWall)
            totalsDirty = true
        } else if (baseline.adjust) {
            // Interface disparue ou apparue (VPN, tethering, repli TrafficStats) :
            // on recale la base sans perdre les totaux par application du jour.
            baseRx = max(baseRx - baseline.removedRx + baseline.addedRx, 0L)
            baseTx = max(baseTx - baseline.removedTx + baseline.addedTx, 0L)
            totalsDirty = true
        } else if (CounterBaseline.rebased(Pair(deviceRx, deviceTx), Pair(baseRx, baseTx))) {
            // Compteurs repartis de zéro entre deux processus (redémarrage de
            // l'appareil) : la base persistée est invalide, mais les octets déjà
            // mesurés par les buckets restent dans les totaux du jour.
            baseRx = 0L
            baseTx = 0L
            totalsSince = CalendarUtil.localClock(nowWall)
            totalsDirty = true
        }

        // 2 bis. Applications par buckets NetworkStats.
        refreshAppBuckets(today, nowWall, usageAccessGranted)
        val bucketApplied = applyAppBuckets(today, state, counters.keys)
        if (bucketApplied) {
            // Les contrats dérivés (traffic.json, quota, SSID) doivent suivre
            // immédiatement le nouveau cache de buckets.
            lastHoursSaveMs = 0L
            lastTrafficSaveMs = 0L
            lastSsidSaveMs = 0L
            lastQuotaSaveMs = 0L
        }
        val bucket = synchronized(bucketLock) { bucketState }
        val cache = bucket.cache
        val bucketActive = cache?.day == today || totalsSource == "networkstats"
        val appsStatus = AppsStatusResolver.resolve(
            today = today,
            cacheDay = cache?.day ?: "",
            cacheFetchedAtMs = cache?.fetchedAtMs ?: 0L,
            cacheBucketSeconds = cache?.bucketSeconds ?: 0L,
            problem = bucket.problem,
            error = bucket.error,
            fetching = bucket.fetching,
            totalsSource = totalsSource,
        )
        val appsSource = appsStatus.source
        val appsUpdatedAt = if (appsStatus.updatedAtMs > 0L) {
            Formatters.isoAt(appsStatus.updatedAtMs)
        } else {
            ""
        }
        val appsBucketSeconds = appsStatus.bucketSeconds

        // 3. Applications par UID.
        val appDeltas = sampleUidDeltas()
        val activeIface = state.activeIface
        val activeNetwork = if (activeIface.isNotEmpty()) {
            NetworkUtil.labelFor(activeIface, state)
        } else if (state.ssid.isNotEmpty()) {
            state.ssid
        } else {
            SsidTraffic.HORS_WIFI
        }

        val model = trafficModel ?: TrafficModel()
        val appBytesByNetIface = HashMap<Pair<String, String>, Pair<Long, Long>>()
        val dayKey = CalendarUtil.localDay(nowWall)
        val hour = CalendarUtil.localHour(nowWall)
        val hoursModel = appHours ?: HashMap()
        val hourBucket = hoursModel.getOrPut(dayKey) { HashMap() }.getOrPut(hour) { HashMap() }

        val known = knownApps ?: JSONObject()
        var knownTouched = false
        val seeding = !seeded && nowElapsed < seedDeadlineMs
        val minAppBytes = settings.i64("min_app_bytes", 4096L)
        val notifyNewApps = settings.bool("notify_new_apps", true)
        val appRates = LinkedHashMap<String, Pair<Double, Double>>()
        // Une interface ignorée ou un point d'accès de partage n'alimente pas les
        // octets par application, comme le fait le compagnon sous Linux.
        val activeIfaceExcluded =
            TrafficReconciliation.isActiveIfaceExcluded(activeIface, ignoreInterfaces, sharingSet)
        // Les buckets ne couvrent que Wi-Fi, mobile et les tunnels (qui portent
        // les octets d'un transport déjà compté) : sur Ethernet ou USB, les
        // octets par application restent attribués depuis TrafficStats.
        val bucketsOwnActiveIface = bucketActive &&
            (activeIface.isEmpty() ||
                TrafficReconciliation.isCoveredByBuckets(activeIface, state.transport))

        for ((name, delta) in appDeltas) {
            val total = delta.first + delta.second
            if (total <= 0L) continue
            if (TrafficReconciliation.accumulateAppDelta(
                    name = name,
                    delta = delta,
                    activeNetwork = activeNetwork,
                    activeIface = activeIface,
                    activeIfaceExcluded = activeIfaceExcluded,
                    bucketActive = bucketsOwnActiveIface,
                    model = model,
                    totalsApps = totalsApps,
                    dayKey = dayKey,
                    hour = hour,
                    hoursModel = hoursModel,
                    appBytesByNetIface = appBytesByNetIface,
                    appRates = appRates,
                    elapsed = elapsed,
                    nowWall = nowWall,
                )
            ) {
                totalsSource = "trafficstats"
                totalsDirty = true
            }
            if (name !in excluded) {
                if (known.obj(name) == null) {
                    if (seeding) {
                        known.put(name, JSONObject().put("first_seen", Formatters.nowIso()))
                        knownTouched = true
                    } else if (total >= minAppBytes) {
                        known.put(name, JSONObject().put("first_seen", Formatters.nowIso()))
                        knownTouched = true
                        if (notifyNewApps) {
                            store.appendEvent(
                                JSONObject()
                                    .put("ts", Formatters.nowIso())
                                    .put("type", "new_app")
                                    .put("app", name)
                                    .put("bytes", total),
                            )
                        }
                    }
                }
            }
        }
        if (seeding) {
            // Les applications déjà actives au démarrage sont mémorisées sans alerte.
            for (name in appDeltas.keys) {
                if (known.obj(name) == null) {
                    known.put(name, JSONObject().put("first_seen", Formatters.nowIso()))
                    knownTouched = true
                }
            }
            if (nowElapsed >= seedDeadlineMs) seeded = true
        } else if (!seeded && known.length() > 0) {
            seeded = true
        }
        if (bucketActive) {
            for (name in totalsApps.keys) {
                if (name in excluded) continue
                if (known.obj(name) == null) {
                    known.put(name, JSONObject().put("first_seen", Formatters.nowIso()))
                    knownTouched = true
                }
            }
        }
        if (knownTouched) {
            knownChanged = true
            try {
                store.saveKnownApps(known)
            } catch (_: Throwable) {
            }
        }

        // 4. Reste par interface, puis cellules « Non attribué ». En régime
        // « buckets », Wi-Fi, mobile et tunnels sont déjà couverts ; les autres
        // transports (Ethernet, USB) restent attribués ici.
        for ((name, delta) in deltaBytes) {
            TrafficReconciliation.reconcileRestByInterface(
                iface = name,
                delta = delta,
                activeIface = activeIface,
                activeNetwork = activeNetwork,
                ignoreInterfaces = ignoreInterfaces,
                sharingSet = sharingSet,
                appBytesByNetIface = appBytesByNetIface,
                model = model,
                nowWall = nowWall,
                networkLabel = { NetworkUtil.labelFor(it, state) },
                bucketActive = bucketActive,
            )
        }

        // 5. Alertes de pic (même périmètre que le quota : hors interfaces
        // ignorées et hors partage Wi-Fi actif).
        val alertsEnabled = settings.bool("enabled", true)
        if (alertsEnabled) {
            val spikeRates = rates.filterKeys { it !in ignoreInterfaces && it !in sharingSet }
            val spikeRx = spikeRates.values.sumOf { it.first }
            val spikeTx = spikeRates.values.sumOf { it.second }
            val thresholdMb = settings.f64("spike_mb_per_s", 3.0)
            val thresholdBytes = thresholdMb * 1024.0 * 1024.0
            val totalRate = spikeRx + spikeTx
            if (thresholdBytes > 0.0 && totalRate >= thresholdBytes) {
                aboveSamples += 1
            } else {
                aboveSamples = 0
            }
            val needed = max(settings.i64("spike_samples", 2L), 1L).toInt()
            val cooldownMs = max(settings.i64("cooldown_s", 300L), 0L) * 1000L
            val last = lastSpikeElapsedMs
            if (aboveSamples >= needed && (last == null || nowElapsed - last >= cooldownMs)) {
                val foreground = Attribution.recentForeground(appContext, nowWall)
                val event = JSONObject()
                    .put("ts", Formatters.nowIso())
                    .put("type", "spike")
                    .put("down_bps", Math.round(spikeRx))
                    .put("up_bps", Math.round(spikeTx))
                    .put("threshold_mb_s", thresholdMb)
                    .put("attribution", if (foreground != null) "foreground" else "unknown")
                if (foreground != null) event.put("app", foreground.label)
                store.appendEvent(event)
                lastSpikeElapsedMs = nowElapsed
                aboveSamples = 0
                val body = Alerts.spikeBody(
                    downBps = spikeRx,
                    upBps = spikeTx,
                    thresholdMbS = thresholdMb,
                    app = foreground?.label ?: "",
                    attribution = if (foreground != null) "foreground" else "unknown",
                )
                Alerts.notifyBestEffort(
                    appContext,
                    "Pic de trafic réseau",
                    body,
                    actionTitle = if (foreground != null) "Arrêter…" else null,
                    actionPackage = foreground?.packageName,
                )
            }
        }

        // 6. Écritures des contrats de suivi.
        saveTotals()
        if (lastHoursSaveMs == 0L || nowElapsed - lastHoursSaveMs >= 60_000L) {
            saveAppHours(today)
            lastHoursSaveMs = nowElapsed
        }
        if (lastTrafficSaveMs == 0L || nowElapsed - lastTrafficSaveMs >= 30_000L) {
            val exists = store.trafficFile.exists()
            if (ContractWriteGate.shouldWrite(exists, model.revision, lastTrafficRevision)) {
                try {
                    store.atomicWriteText(store.trafficFile, model.toJsonText(today) + "\n")
                    lastTrafficRevision = model.revision
                } catch (_: Throwable) {
                }
            }
            lastTrafficSaveMs = nowElapsed
        }

        // 7. SSID courant et contrat ssid.json.
        val wifiIface = if (state.wifiIface.isNotEmpty()) state.wifiIface else if (state.transport == android.net.NetworkCapabilities.TRANSPORT_WIFI) activeIface else ""
        if (state.ssid.isNotEmpty()) {
            if (currentSsid.ssid != state.ssid || currentSsid.interfaceName != wifiIface) {
                currentSsid = CurrentSsidState(
                    ssid = state.ssid,
                    interfaceName = wifiIface,
                    since = Formatters.nowIso(),
                    rx = 0L,
                    tx = 0L,
                )
            }
            val delta = deltaBytes[wifiIface] ?: deltaBytes[activeIface] ?: Pair(0L, 0L)
            if (delta.first + delta.second > 0L) {
                currentSsid.rx += delta.first
                currentSsid.tx += delta.second
            }
        } else if (currentSsid.ssid.isNotEmpty()) {
            currentSsid = CurrentSsidState()
        }
        val trafficStore = cachedTrafficStore(model)
        val ssidDoc = cachedSsidDoc(trafficStore, model, currentSsid, today)
        if (lastSsidSaveMs == 0L || nowElapsed - lastSsidSaveMs >= 30_000L || !store.ssidFile.exists()) {
            try {
                ssidDoc.put("ts", Formatters.nowIso())
                store.atomicWriteCompact(store.ssidFile, ssidDoc)
            } catch (_: Throwable) {
            }
            lastSsidSaveMs = nowElapsed
        }

        // 8. Quota.
        val quotaSettings = Quota.settingsFromConfig(config)
        val quotaDoc = cachedQuotaDoc(trafficStore, model, quotaSettings, today, sharingSet)
        if (lastQuotaSaveMs == 0L || nowElapsed - lastQuotaSaveMs >= 30_000L || !store.quotaFile.exists()) {
            try {
                quotaDoc.put("ts", Formatters.nowIso())
                store.atomicWriteCompact(store.quotaFile, quotaDoc)
            } catch (_: Throwable) {
            }
            lastQuotaSaveMs = nowElapsed
        }
        evaluateQuotaNotifications(
            quotaDoc,
            model,
            settings,
            state,
            today,
            nowWall,
            nowElapsed,
            sharingTodayTotal,
            sharingSet,
            sharingDoc.str("error"),
            forceSummary,
        )

        // 9. Débits en direct (battement de cœur).
        val liveDoc = buildLiveDoc(rates, appRates, state, activeNetwork, activeIface, nowWall)
        try {
            store.atomicWrite(store.liveRateFile, liveDoc)
        } catch (_: Throwable) {
        }
        val liveView = liveViewFromDoc(liveDoc, nowWall / 1000.0)

        // 10. Appareils et suivi.
        val refreshSeconds = config.obj("devices")?.i64("refresh_s", 30L)?.toInt() ?: 30
        val devicesDoc = Devices.ensureOrRefresh(appContext, store, state, refreshSeconds)
        val devicesView = Devices.viewFromDoc(devicesDoc)
        if (knownChanged) {
            try {
                Tracking.publish(store, config, today)
            } catch (_: Throwable) {
            }
            knownChanged = false
        }
        val trackingView = Tracking.read(store)

        // 11. Événements.
        val events = Alerts.parseEvents(store)

        // 12. Séries et applications.
        val ignored = ignoreInterfaces
        val names = counters.keys.sorted()
        val seen = loadSeenInterfaces()
        var seenChanged = false
        for (name in names) {
            val label = NetworkUtil.labelFor(name, state)
            if (seen[name] != label) {
                seen[name] = label
                seenChanged = true
            }
        }
        if (names.isEmpty() && state.activeIface.isNotEmpty()) {
            val label = NetworkUtil.labelFor(state.activeIface, state)
            if (seen[state.activeIface] != label) {
                seen[state.activeIface] = label
                seenChanged = true
            }
        }
        if (seenChanged) {
            try {
                val obj = JSONObject()
                for ((key, value) in seen) obj.put(key, value)
                store.atomicWrite(
                    store.interfacesFile,
                    JSONObject()
                        .put("version", 1)
                        .put("kind", "interfaces")
                        .put("interfaces", obj),
                )
                seenInterfaces = seen
            } catch (_: Throwable) {
            }
        }
        val allNames = seen.keys.sorted()
        val ifaces = if (allNames.isEmpty()) {
            listOf(state.activeIface.ifEmpty { "réseau" })
        } else {
            allNames
        }
        val ifaceLabels = JSONObject()
        for (name in ifaces) {
            val label = seen[name] ?: if (name == "réseau") name else NetworkUtil.labelFor(name, state)
            ifaceLabels.put(name, label)
        }

        // Filtre réseau résolu avant les buckets, le cache et les vues SSID.
        val networks = trafficStore.wifiSsidLabels()
        val defaultIface = NetworkUtil.defaultRoute(appContext)?.iface?.trim()?.takeIf { it.isNotEmpty() }
            ?: state.activeIface.trim().takeIf { it.isNotEmpty() }
        val selection = NetworkSelectionPolicy.resolve(
            autoNetwork = view.autoNetwork,
            explicitIface = view.iface,
            explicitSsid = view.ssid,
            knownNames = allNames,
            ifaces = ifaces,
            networks = networks,
            state = state,
            defaultIface = defaultIface,
        )
        val only = selection.iface
        val selectedSsid = selection.ssid
        val ssidRequested = selectedSsid != null

        val yesterdayDay = CalendarUtil.addDays(today, -1L)
        val bucketTypes = bucketTypesFor(only, state)
        val cacheDays = if (cache != null) {
            cache.typeDays.values.flatMap { it.keys }.toSet()
        } else {
            emptySet()
        }
        // Aujourd'hui reste navigable même sans mesure (traffic.json en retard,
        // appareil éteint) : la liste « Jours » garde le même index que `dayOffset`.
        val allDays = (collectDays(trafficStore) + cacheDays + today).distinct().sorted()
        val maxOffset = max(allDays.size - 1, 0).toLong()
        // Période partagée : 1 (jour), 7 (semaine en cours) ou 30 (mois en cours).
        val period = when (view.appsPeriod) {
            7L -> 7
            30L -> 30
            else -> 1
        }
        // La semaine et le mois en cours ne se naviguent pas.
        val offset = if (period > 1) 0L else view.dayOffset.coerceIn(0L, maxOffset)
        val activeBin = if (period > 1) null else view.selectedBin
        val target = if (allDays.isEmpty()) today else allDays[(allDays.size - 1 - offset.toInt()).coerceAtLeast(0)]
        val shownDay = if (offset == 0L) today else target
        // Barres, anneau et tranches suivent le jour affiché : à `dayOffset = 0`
        // ils portent sur aujourd'hui, même si la source horaire n'a rien publié.
        val chartDay = shownDay

        val activeCache = if (cache != null && cache.day == today && !ssidRequested &&
            (bucketTypes == null || bucketTypes.isNotEmpty())
        ) {
            cache
        } else {
            null
        }
        var bins = binsForDay(trafficStore, chartDay, only)
        if (activeCache != null && (chartDay == today || chartDay == yesterdayDay)) {
            val cacheHours = cacheHourTotals(activeCache, chartDay, bucketTypes)
            val rx = LongArray(12)
            val tx = LongArray(12)
            for ((hour, value) in cacheHours) {
                val slot = min(max(hour, 0) / 2, 11)
                rx[slot] += value.first
                tx[slot] += value.second
            }
            bins = bins.mapIndexed { index, bucket -> bucket.copy(rx = rx[index], tx = tx[index]) }
        }
        val periodRx = bins.sumOf { it.rx }
        val periodTx = bins.sumOf { it.tx }
        val dateLabel = CalendarUtil.labelFromDate(shownDay)

        val dayTotalsBase = dayTotalsByDay(trafficStore, allDays, only)
        val allOverrides = if (activeCache != null) cacheDayOverrides(activeCache, null) else emptyMap()
        val filteredOverrides = if (activeCache != null) {
            cacheDayOverrides(activeCache, bucketTypes)
        } else {
            emptyMap()
        }
        val allDayTotals = dayTotalsBase.all + allOverrides
        val filteredDayTotals = dayTotalsBase.filtered + filteredOverrides
        val dayUses = allDays.reversed().map { day ->
            val sums = filteredDayTotals[day] ?: Pair(0L, 0L)
            DayUse(day, CalendarUtil.labelFromDate(day), sums.first, sums.second)
        }
        val week = weekForDay(today, filteredDayTotals)
        val monthDays = monthDaysFor(today, filteredDayTotals)

        val months = buildMonths(trafficStore, only, filteredOverrides)
        val globalMonths = if (only == null) {
            months
        } else {
            buildMonths(trafficStore, null, allOverrides)
        }
        val total12m = globalMonths.sumOf { it.rx + it.tx }

        val bucketToday = if (cache != null && cache.day == today) {
            cacheDayTotal(cache, today, null)
        } else {
            null
        }
        val bucketOffWifi = if (bucketToday != null) {
            networkDayTotal(trafficStore, today, SsidTraffic.HORS_WIFI)
        } else {
            Pair(0L, 0L)
        }
        val todayRx = (bucketToday?.first ?: max(max(deviceRx - baseRx, 0L) - sharingTodayRx, 0L)) +
            bucketOffWifi.first
        val todayTx = (bucketToday?.second ?: max(max(deviceTx - baseTx, 0L) - sharingTodayTx, 0L)) +
            bucketOffWifi.second
        val attrRx = totalsApps.values.sumOf { it.first }
        val attrTx = totalsApps.values.sumOf { it.second }
        val otherRx = max(todayRx - attrRx, 0L)
        val otherTx = max(todayTx - attrTx, 0L)
        val todayTotal = todayRx + todayTx
        val yesterday = CalendarUtil.calendarWindow(today, 2).getOrNull(1)
            ?.let { allDayTotals[it] }?.let { it.first + it.second } ?: 0L

        val todayApps = buildAppsFromTotals(excluded)
        val appsTotal = todayApps.size
        val apps = todayApps.take(24).toMutableList()
        applyIcons(apps)

        // Applications sur la période partagée (fenêtre calendaire en cours).
        val archive = parseArchive()
        val periodApps = aggregatePeriod(
            today, period, archive, allDayTotals, todayApps,
            Pair(attrRx, attrTx), Pair(otherRx, otherTx), true, excluded,
        )
        val appsPeriodTotal = periodApps.first.size
        val appsPeriod = periodApps.first.take(24).toMutableList()
        applyIcons(appsPeriod)

        // Tranche de 2 h sélectionnée.
        val (sliceApps, sliceCover) = if (activeBin != null && activeBin in 0..11) {
            sliceFor(hoursModel, shownDay, activeBin * 2, excluded)
        } else {
            Pair(emptyList<AppUse>(), 0)
        }
        val sliceRx = activeBin?.let { bins.getOrNull(it)?.rx } ?: 0L
        val sliceTx = activeBin?.let { bins.getOrNull(it)?.tx } ?: 0L

        // Filtre Wi-Fi (SSID) : SSID validé contre le magasin `traffic.json`.
        val ssidSelected = selectedSsid != null
        val ssidName = selectedSsid ?: ""
        var ssidToday: List<Bucket> = emptyList()
        var ssidTodayApps: List<AppUse> = emptyList()
        var ssidTodaySliceApps: List<AppUse> = emptyList()
        var ssidWeek: List<Bucket> = emptyList()
        var ssidWeekApps: List<AppUse> = emptyList()
        var ssidMonth: List<Bucket> = emptyList()
        var ssidMonthApps: List<AppUse> = emptyList()
        if (selectedSsid != null) {
            val todayPeriod = ssidTodayPeriod(trafficStore, selectedSsid, today, activeBin)
            ssidToday = todayPeriod.first
            ssidTodayApps = todayPeriod.second
            ssidTodaySliceApps = todayPeriod.third
            val week = ssidPeriod(trafficStore, selectedSsid, today, 7)
            ssidWeek = week.first
            ssidWeekApps = week.second
            val month = ssidPeriod(trafficStore, selectedSsid, today, 30)
            ssidMonth = month.first
            ssidMonthApps = month.second
        }

        // Alertes du jour affiché.
        val alertsCount = Alerts.alertCount(events, shownDay)
        val alertsList = Alerts.alertsFor(events, shownDay)
        val recentAlerts = Alerts.recentAlerts(events, 80)

        // IP observées (page Appareils uniquement).
        val ipDay = if (view.page == "appareils") readIpDay(shownDay) else JSONArray()

        // Liens et système.
        val links = NetworkUtil.links()
        val hostname = Build.MODEL?.takeIf { it.isNotBlank() } ?: "Android"
        val kernel = (System.getProperty("os.version") ?: "") + " · " + NetworkUtil.androidVersionLabel()

        var dataProblem = ""
        if (counters.isEmpty()) dataProblem = "compteurs réseau indisponibles"
        if (trafficError.isNotEmpty()) {
            dataProblem = if (dataProblem.isEmpty()) trafficError else "$dataProblem · $trafficError"
        }

        val snapshot = JSONObject()
            .put("iface", only ?: ifaces.first())
            .put("iface_selected", only != null)
            .put("ifaces", jsonArrayOfStrings(ifaces))
            .put("iface_labels", ifaceLabels)
            .put("wifi_permission_granted", wifiPermissionGranted)
            .put("usage_access_granted", usageAccessGranted)
            .put("notification_permission_granted", notificationPermissionGranted)
            .put("apps_source", appsSource)
            .put("apps_updated_at", appsUpdatedAt)
            .put("apps_bucket_seconds", appsBucketSeconds)
            .put("apps_problem", appsStatus.problem)
            .put("apps_error", appsStatus.error)
            .put("day_offset", offset)
            .put("max_offset", maxOffset)
            .put("date_label", dateLabel)
            .put("bins", bucketsJson(bins))
            .put("week", bucketsJson(week))
            .put("month_days", bucketsJson(monthDays))
            .put("months", bucketsJson(months))
            .put("period_rx", periodRx)
            .put("period_tx", periodTx)
            .put("apps", appsJson(apps))
            .put("apps_total", appsTotal)
            .put("alerts", alertsCount)
            .put("alerts_list", alertsJson(alertsList))
            .put("days", daysJson(dayUses))
            .put("links", linksJson(links))
            .put("firewall", JSONObject().put("manager", "").put("state", ""))
            .put("other_rx", otherRx)
            .put("other_tx", otherTx)
            .put("attr_rx", attrRx)
            .put("attr_tx", attrTx)
            .put("since_label", totalsSince)
            .put("apps_stale", false)
            .put("data_problem", dataProblem)
            .put("data_stale", false)
            .put("data_age_s", 0L)
            .put("apps_period", appsJson(appsPeriod))
            .put("apps_period_total", appsPeriodTotal)
            .put("apps_period_days", period.toLong())
            .put("apps_period_covered", periodApps.second)
            .put("apps_period_label", periodApps.third)
            .put("apps_period_other_rx", periodApps.fourth.first)
            .put("apps_period_other_tx", periodApps.fourth.second)
            .put("apps_period_attr", periodApps.fifth)
            .put("devices", devicesView)
            .put("alert_settings", settings)
            .put("tracking", trackingView)
            .put("quota", quotaDoc)
            .put("sharing", Sharing.viewFromDoc(sharingDoc, today))
            .put("ssid_traffic", SsidTraffic.viewFromDoc(ssidDoc))
            .put("ssid_selected", ssidSelected)
            .put("ssid_name", ssidName)
            .put("ssid_networks", jsonArrayOfStrings(networks))
            .put("ssid_error", trafficError)
            .put("ssid_today", bucketsJson(ssidToday))
            .put("ssid_today_apps", appsJson(ssidTodayApps))
            .put("ssid_today_slice_apps", appsJson(ssidTodaySliceApps))
            .put("ssid_week", bucketsJson(ssidWeek))
            .put("ssid_month", bucketsJson(ssidMonth))
            .put("ssid_week_apps", appsJson(ssidWeekApps))
            .put("ssid_month_apps", appsJson(ssidMonthApps))
            .put("service", Alerts.serviceState(store))
            .put("recent_alerts", alertsJson(recentAlerts))
            .put("live", liveView)
            .put("slice_apps", appsJson(sliceApps))
            .put("slice_cover_hours", sliceCover)
            .put("slice_rx", sliceRx)
            .put("slice_tx", sliceTx)
            .put("ip_day", ipDay)
            .put("today_total", todayTotal)
            .put("yesterday_total", yesterday)
            .put("total_12m", total12m)
            .put("hostname", hostname)
            .put("kernel", kernel)
        return snapshot
    }

    // ------------------------------------------------------------- helpers

    @Volatile
    private var pageShowsIcons = true

    private fun applyIcons(apps: MutableList<AppUse>) {
        if (!pageShowsIcons) return
        for (app in apps) {
            if (app.icon == null) app.icon = icons.iconFor(app.name)
        }
    }

    private fun buildAppsFromTotals(excluded: Set<String>): List<AppUse> {
        val list = ArrayList<AppUse>()
        for ((name, value) in totalsApps) {
            if (name in excluded) continue
            if (value.first + value.second <= 0L) continue
            list.add(AppUse(name, value.first, value.second))
        }
        list.sortWith(compareByDescending<AppUse> { it.rx + it.tx }.thenBy { it.name })
        return list
    }

    private fun parseArchive(): Map<String, Map<String, Pair<Long, Long>>> {
        val out = HashMap<String, Map<String, Pair<Long, Long>>>()
        val days = appDays ?: return out
        for (day in days.keysList()) {
            val apps = days.obj(day) ?: continue
            val map = HashMap<String, Pair<Long, Long>>()
            for (name in apps.keysList()) {
                val entry = apps.obj(name) ?: continue
                val rx = entry.u64("rx")
                val tx = entry.u64("tx")
                if (rx + tx > 0) map[name] = Pair(rx, tx)
            }
            if (map.isNotEmpty()) out[day] = map
        }
        return out
    }

    private fun aggregatePeriod(
        today: String,
        period: Int,
        archive: Map<String, Map<String, Pair<Long, Long>>>,
        dayTotals: Map<String, Pair<Long, Long>>,
        todayApps: List<AppUse>,
        todayAttr: Pair<Long, Long>,
        todayOther: Pair<Long, Long>,
        todayCovered: Boolean,
        excluded: Set<String>,
    ): PeriodResult {
        val merged = HashMap<String, Pair<Long, Long>>()
        var attr = 0L
        var otherRx = 0L
        var otherTx = 0L
        var covered = 0
        for (day in CalendarUtil.periodWindow(today, period)) {
            if (day == today) {
                var keptRx = 0L
                var keptTx = 0L
                for (app in todayApps) {
                    if (app.name in excluded) continue
                    keptRx += app.rx
                    keptTx += app.tx
                    val previous = merged[app.name] ?: Pair(0L, 0L)
                    merged[app.name] = Pair(previous.first + app.rx, previous.second + app.tx)
                }
                // Les octets d'une application masquée rejoignent « Autre » :
                // somme(applications) + Autre reste égal au total de la période.
                attr += keptRx + keptTx
                otherRx += todayOther.first + max(todayAttr.first - keptRx, 0L)
                otherTx += todayOther.second + max(todayAttr.second - keptTx, 0L)
                if (todayCovered) covered += 1
                continue
            }
            val dayApps = archive[day]
            if (dayApps == null || dayApps.isEmpty()) continue
            covered += 1
            var keptRx = 0L
            var keptTx = 0L
            for ((name, value) in dayApps) {
                if (name in excluded) continue
                keptRx += value.first
                keptTx += value.second
                val previous = merged[name] ?: Pair(0L, 0L)
                merged[name] = Pair(previous.first + value.first, previous.second + value.second)
            }
            // `attr` ne compte plus que les applications listées ; le reste du
            // total du jour (masquées comprises) va dans « Autre ».
            attr += keptRx + keptTx
            val dayUse = dayTotals[day]
            if (dayUse != null) {
                otherRx += max(dayUse.first - keptRx, 0L)
                otherTx += max(dayUse.second - keptTx, 0L)
            }
        }
        val apps = merged.entries
            .filter { it.key !in excluded && it.value.first + it.value.second > 0L }
            .map { AppUse(it.key, it.value.first, it.value.second) }
            .sortedWith(compareByDescending<AppUse> { it.rx + it.tx }.thenBy { it.name })
        val periodLen = CalendarUtil.periodWindow(today, period).size.coerceAtLeast(1)
        val label = when {
            period <= 1 -> "Aujourd'hui"
            period == 7 && covered >= periodLen -> "semaine en cours"
            period == 7 -> "$covered jours mesurés cette semaine"
            covered >= periodLen -> "mois en cours"
            else -> "$covered jours mesurés ce mois"
        }
        return PeriodResult(apps, covered, label, Pair(otherRx, otherTx), attr)
    }

    private data class PeriodResult(
        val first: List<AppUse>,
        val second: Int,
        val third: String,
        val fourth: Pair<Long, Long>,
        val fifth: Long,
    )

    private fun sliceFor(
        hoursModel: Map<String, Map<Int, Map<String, Pair<Long, Long>>>>,
        day: String,
        start: Int,
        excluded: Set<String>,
    ): Pair<List<AppUse>, Int> {
        val map = HashMap<String, Pair<Long, Long>>()
        var covered = 0
        val dayHours = hoursModel[day]
        if (dayHours != null) {
            for (hour in start until min(start + 2, 24)) {
                val apps = dayHours[hour] ?: continue
                if (apps.isEmpty()) continue
                covered += 1
                for ((name, value) in apps) {
                    val previous = map[name] ?: Pair(0L, 0L)
                    map[name] = Pair(previous.first + value.first, previous.second + value.second)
                }
            }
        }
        val apps = map.entries
            .filter { it.key !in excluded && it.value.first + it.value.second > 0L }
            .map { AppUse(it.key, it.value.first, it.value.second) }
            .sortedWith(compareByDescending<AppUse> { it.rx + it.tx }.thenBy { it.name })
            .take(24)
            .toMutableList()
        applyIcons(apps)
        return Pair(apps, covered)
    }

    private fun collectDays(store: TrafficStore): List<String> {
        val set = HashSet<String>()
        for (bucket in store.hours) {
            if (bucket.key.length >= 10 && TrafficStore.validDayKey(bucket.key.substring(0, 10))) {
                set.add(bucket.key.substring(0, 10))
            }
        }
        for (bucket in store.days) {
            if (TrafficStore.validDayKey(bucket.key)) set.add(bucket.key)
        }
        return set.sorted()
    }

    /** Total des faits d'un réseau donné pour un jour (`traffic.json`). */
    private fun networkDayTotal(store: TrafficStore, day: String, network: String): Pair<Long, Long> {
        var rx = 0L
        var tx = 0L
        for (bucket in store.days) {
            if (bucket.key != day) continue
            for (fact in bucket.facts) {
                if (fact.network != network) continue
                rx += fact.rx
                tx += fact.tx
            }
        }
        return Pair(rx, tx)
    }

    private fun factsFor(facts: List<TrafficFact>, only: String?): List<TrafficFact> =
        if (only == null) facts else facts.filter { it.iface == only }

    private data class DayTotals(
        val all: Map<String, Pair<Long, Long>>,
        val filtered: Map<String, Pair<Long, Long>>,
    )

    /** Un seul parcours de `store.hours` alimente les totaux globaux et filtrés. */
    private fun dayTotalsByDay(store: TrafficStore, days: List<String>, only: String?): DayTotals {
        val daysByKey = HashMap<String, TrafficBucket>(store.days.size * 2)
        for (bucket in store.days) daysByKey[bucket.key] = bucket

        val hoursAll = HashMap<String, LongArray>()
        val hoursOnly = if (only == null) hoursAll else HashMap<String, LongArray>()
        for (bucket in store.hours) {
            if (bucket.key.length < 11) continue
            val day = bucket.key.substring(0, 10)
            val all = hoursAll.getOrPut(day) { LongArray(2) }
            val filtered = if (only == null) all else hoursOnly.getOrPut(day) { LongArray(2) }
            for (fact in bucket.facts) {
                all[0] += fact.rx
                all[1] += fact.tx
                if (only != null && fact.iface == only) {
                    filtered[0] += fact.rx
                    filtered[1] += fact.tx
                }
            }
        }

        fun totals(day: String, useFiltered: Boolean): Pair<Long, Long> {
            val fromHours = if (useFiltered && only != null) hoursOnly[day] else hoursAll[day]
            var rx = fromHours?.get(0) ?: 0L
            var tx = fromHours?.get(1) ?: 0L
            if (rx + tx == 0L) {
                val bucket = daysByKey[day]
                if (bucket != null) {
                    for (fact in bucket.facts) {
                        if (useFiltered && only != null && fact.iface != only) continue
                        rx += fact.rx
                        tx += fact.tx
                    }
                }
            }
            return Pair(rx, tx)
        }

        val all = HashMap<String, Pair<Long, Long>>(days.size * 2)
        val filtered = HashMap<String, Pair<Long, Long>>(days.size * 2)
        for (day in days) {
            all[day] = totals(day, false)
            filtered[day] = totals(day, true)
        }
        return DayTotals(all, filtered)
    }

    private fun cachedTrafficStore(model: TrafficModel): TrafficStore {
        val cached = storeCache
        if (cached != null && storeCacheRevision == model.revision) return cached
        val store = model.toStore()
        storeCache = store
        storeCacheRevision = model.revision
        return store
    }

    private fun cachedSsidDoc(
        trafficStore: TrafficStore,
        model: TrafficModel,
        current: CurrentSsidState,
        today: String,
    ): JSONObject {
        val cached = ssidCacheDoc
        if (cached != null &&
            ssidCacheRevision == model.revision &&
            ssidCacheToday == today &&
            ssidCacheCurrent == current
        ) {
            return cached
        }
        val doc = SsidTraffic.buildDoc(trafficStore, current, today)
        ssidCacheDoc = doc
        ssidCacheRevision = model.revision
        ssidCacheToday = today
        ssidCacheCurrent = current.copy()
        return doc
    }

    private fun cachedQuotaDoc(
        trafficStore: TrafficStore,
        model: TrafficModel,
        settings: JSONObject,
        today: String,
        excludedInterfaces: Set<String>,
    ): JSONObject {
        val key = quotaFingerprint(settings) + "|" + excludedInterfaces.sorted().joinToString(",")
        val cached = quotaCacheDoc
        if (cached != null &&
            quotaCacheRevision == model.revision &&
            quotaCacheToday == today &&
            quotaCacheKey == key
        ) {
            return cached
        }
        val doc = Quota.compute(trafficStore, settings, today, excludedInterfaces)
        quotaCacheDoc = doc
        quotaCacheRevision = model.revision
        quotaCacheToday = today
        quotaCacheKey = key
        return doc
    }

    private fun evaluateQuotaNotifications(
        quotaDoc: JSONObject,
        model: TrafficModel,
        settings: JSONObject,
        state: NetworkState,
        today: String,
        nowWall: Long,
        nowElapsed: Long,
        sharingToday: Long,
        excludedInterfaces: Set<String>,
        sharingError: String = "",
        forceSummary: Boolean = false,
    ) {
        val snapshot = QuotaSnapshot.fromDoc(quotaDoc)
        val previous = quotaNotifyState ?: Alerts.loadQuotaState(store).also { quotaNotifyState = it }
        val (next, actions) = Alerts.evaluateQuota(
            snapshot,
            previous,
            today,
            reminderEnabled = settings.bool("quota_reminder", true),
            alertsEnabled = settings.bool("enabled", true),
        )
        if (previous.key.isNotEmpty() && previous.key != next.key) {
            Alerts.clearQuotaAlerts(appContext)
        }
        if (next != previous) {
            quotaNotifyState = next
            Alerts.saveQuotaState(store, next)
        }
        var refreshSummary = actions.isNotEmpty()
        val nowIso = Formatters.isoAt(nowWall)
        for (action in actions) {
            if (action.type == Alerts.TYPE_CLEAR) {
                Alerts.clearQuotaAlerts(appContext)
                refreshSummary = true
                continue
            }
            try {
                store.appendEvent(snapshot.toEvent(action.type, nowIso))
            } catch (_: Throwable) {
            }
            Alerts.postQuotaAlert(appContext, action)
            refreshSummary = true
        }
        if (forceSummary || refreshSummary || lastSummaryMs == 0L || nowElapsed - lastSummaryMs >= 60_000L) {
            val totals = todayNetworkTotals(model, today, excludedInterfaces)
            val activeNetwork = NetworkSelectionPolicy.activeLabel(state)
            val activeBytes = NetworkSummary.bytesFor(totals, activeNetwork)
            val mobile = NetworkSummary.bytesFor(totals, TrafficStore.NET_MOBILE)
            val posted = Alerts.updateSummary(
                appContext,
                snapshot,
                activeNetwork,
                activeBytes,
                mobile,
                sharingToday,
                CalendarUtil.localClock(nowWall),
                ongoing = MonitorRuntime.serviceActive,
                sharedError = sharingError,
            )
            if (posted) lastSummaryMs = nowElapsed
        }
    }

    private fun todayNetworkTotals(
        model: TrafficModel,
        today: String,
        excludedInterfaces: Set<String>,
    ): Map<String, Long> {
        val cells = model.days[today] ?: return emptyMap()
        return NetworkSummary.totals(cells.values, excludedInterfaces)
    }

    private fun quotaFingerprint(settings: JSONObject): String =
        listOf("enabled", "bytes", "period", "start", "end", "interface")
            .joinToString("|") { settings.raw(it)?.toString() ?: "" }

    /** Types de réseau `NetworkStats` correspondant à une interface filtrée. */
    @Suppress("DEPRECATION")
    private fun bucketTypesFor(only: String?, state: NetworkState): Set<Int>? {
        if (only == null) return null
        if (NetworkUtil.isWifiName(only) ||
            (only == state.activeIface && state.transport == NetworkCapabilities.TRANSPORT_WIFI)
        ) {
            return setOf(ConnectivityManager.TYPE_WIFI)
        }
        if (NetworkUtil.isMobileName(only) ||
            (only == state.activeIface && state.transport == NetworkCapabilities.TRANSPORT_CELLULAR)
        ) {
            return setOf(ConnectivityManager.TYPE_MOBILE)
        }
        return emptySet()
    }

    private fun cacheDayTotal(
        cache: AppBucketCache,
        day: String,
        types: Set<Int>?,
    ): Pair<Long, Long> {
        var rx = 0L
        var tx = 0L
        for ((type, days) in cache.typeDays) {
            if (types != null && type !in types) continue
            val value = days[day] ?: continue
            rx += value.first
            tx += value.second
        }
        return Pair(rx, tx)
    }

    private fun cacheHourTotals(
        cache: AppBucketCache,
        day: String,
        types: Set<Int>?,
    ): Map<Int, Pair<Long, Long>> {
        val out = HashMap<Int, Pair<Long, Long>>()
        for ((type, days) in cache.typeHours) {
            if (types != null && type !in types) continue
            val hours = days[day] ?: continue
            for ((hour, value) in hours) {
                val previous = out[hour] ?: Pair(0L, 0L)
                out[hour] = Pair(previous.first + value.first, previous.second + value.second)
            }
        }
        return out
    }

    private fun cacheDayOverrides(
        cache: AppBucketCache,
        types: Set<Int>?,
    ): Map<String, Pair<Long, Long>> {
        val days = HashSet<String>()
        for (byDay in cache.typeDays.values) days.addAll(byDay.keys)
        val out = HashMap<String, Pair<Long, Long>>()
        for (day in days) out[day] = cacheDayTotal(cache, day, types)
        return out
    }

    private fun binsForDay(store: TrafficStore, day: String, only: String?): List<Bucket> {
        val bins = (0 until 12).map { Bucket(String.format(Locale.US, "%02dh", it * 2), 0L, 0L) }.toMutableList()
        val rx = LongArray(12)
        val tx = LongArray(12)
        for (bucket in store.hours) {
            if (!bucket.key.startsWith(day + "T")) continue
            val hour = bucket.key.substring(11).toIntOrNull() ?: continue
            val slot = min(max(hour, 0) / 2, 11)
            for (fact in factsFor(bucket.facts, only)) {
                rx[slot] += fact.rx
                tx[slot] += fact.tx
            }
        }
        return bins.mapIndexed { index, bucket -> bucket.copy(rx = rx[index], tx = tx[index]) }
    }

    private fun dayBarLabel(day: String, compact: Boolean): String {
        if (day.length < 10) return day
        return if (compact) day.substring(8, 10) else day.substring(8, 10) + "/" + day.substring(5, 7)
    }

    private fun weekForDay(
        endDay: String,
        totals: Map<String, Pair<Long, Long>>,
    ): List<Bucket> {
        val days = CalendarUtil.periodWindow(endDay, 7).reversed()
        return days.map { day ->
            val value = totals[day] ?: Pair(0L, 0L)
            Bucket(dayBarLabel(day, false), value.first, value.second)
        }
    }

    private fun monthDaysFor(
        endDay: String,
        totals: Map<String, Pair<Long, Long>>,
    ): List<Bucket> {
        val days = CalendarUtil.periodWindow(endDay, 30).reversed()
        return days.map { day ->
            val value = totals[day] ?: Pair(0L, 0L)
            Bucket(dayBarLabel(day, true), value.first, value.second)
        }
    }

    private fun buildMonths(
        store: TrafficStore,
        only: String?,
        dayOverrides: Map<String, Pair<Long, Long>> = emptyMap(),
    ): List<Bucket> {
        val byDay = TreeMap<String, Pair<Long, Long>>()
        for (bucket in store.days) {
            if (bucket.key.length < 7) continue
            var rx = 0L
            var tx = 0L
            for (fact in factsFor(bucket.facts, only)) {
                rx += fact.rx
                tx += fact.tx
            }
            val previous = byDay[bucket.key] ?: Pair(0L, 0L)
            byDay[bucket.key] = Pair(previous.first + rx, previous.second + tx)
        }
        for ((day, value) in dayOverrides) {
            if (day.length < 7) continue
            byDay[day] = value
        }
        val merged = TreeMap<String, Pair<Long, Long>>()
        for ((day, value) in byDay) {
            val monthKey = day.substring(0, 7)
            val previous = merged[monthKey] ?: Pair(0L, 0L)
            merged[monthKey] = Pair(previous.first + value.first, previous.second + value.second)
        }
        val list = merged.entries.map { (key, value) ->
            val month = key.substring(5, 7).toIntOrNull() ?: 1
            val name = CalendarUtil.MONTHS.getOrElse(month - 1) { "" }.take(4)
            Bucket(name, value.first, value.second)
        }
        return if (list.size > 12) list.takeLast(12) else list
    }

    private fun readIpDay(day: String): JSONArray {
        val out = JSONArray()
        val doc = when (val loaded = store.readContract(store.ipHoursFile, "ip-hours")) {
            is ReadResult.Ok -> loaded.value
            is ReadResult.Err -> return out
        }
        val dayObj = doc.obj("days")?.obj(day) ?: return out
        val totals = HashMap<String, Pair<Long, Long>>()
        for (hourKey in dayObj.keysList()) {
            val ips = dayObj.obj(hourKey) ?: continue
            for (address in ips.keysList()) {
                val entry = ips.obj(address) ?: continue
                val rx = entry.u64("rx")
                val tx = entry.u64("tx")
                val previous = totals[address] ?: Pair(0L, 0L)
                totals[address] = Pair(previous.first + rx, previous.second + tx)
            }
        }
        val list = totals.entries
            .filter { it.value.first + it.value.second > 0L }
            .sortedWith(compareByDescending<Map.Entry<String, Pair<Long, Long>>> { it.value.first + it.value.second }
                .thenBy { it.key })
        for ((ip, value) in list) {
            out.put(JSONArray().put(ip).put(value.first).put(value.second))
        }
        return out
    }

    // ----------------------------------------------------------------- SSID

    private fun ssidPeriod(
        store: TrafficStore,
        network: String,
        today: String,
        period: Int,
    ): Pair<List<Bucket>, List<AppUse>> {
        val days = CalendarUtil.periodWindow(today, period)
        val latest = days.firstOrNull() ?: today
        val earliest = days.lastOrNull() ?: today
        val summary = store.dayRangeSummary(network, earliest, latest)
        val compact = period >= 30
        val series = days.reversed().map { day ->
            val value = summary.totals[day] ?: Pair(0L, 0L)
            Bucket(dayBarLabel(day, compact), value.first, value.second)
        }
        val apps = summary.apps
            .map { AppUse(it.first, it.second, it.third) }
            .take(24)
            .toMutableList()
        applyIcons(apps)
        return Pair(series, apps)
    }

    private fun ssidTodayPeriod(
        store: TrafficStore,
        network: String,
        today: String,
        selectedBin: Int?,
    ): Triple<List<Bucket>, List<AppUse>, List<AppUse>> {
        val summary = store.dayHoursSummary(network, today, selectedBin)
        val series = summary.bins.mapIndexed { index, value ->
            Bucket(String.format(Locale.US, "%02dh", index * 2), value.first, value.second)
        }
        fun toApps(items: List<Triple<String, Long, Long>>): List<AppUse> {
            val apps = items.map { AppUse(it.first, it.second, it.third) }.take(24).toMutableList()
            applyIcons(apps)
            return apps
        }
        return Triple(series, toApps(summary.apps), toApps(summary.binApps))
    }

    // ----------------------------------------------------------------- Live

    private fun round1(value: Double): Double = round(value * 10.0) / 10.0

    private fun buildLiveDoc(
        rates: Map<String, Pair<Double, Double>>,
        appRates: Map<String, Pair<Double, Double>>,
        state: NetworkState,
        activeNetwork: String,
        activeIface: String,
        nowWall: Long,
    ): JSONObject {
        val interfaces = JSONObject()
        var rxTotal = 0.0
        var txTotal = 0.0
        for ((name, value) in rates.toSortedMap()) {
            rxTotal += value.first
            txTotal += value.second
            val ssid = if (state.ssid.isNotEmpty() && name == state.wifiIface) state.ssid else ""
            interfaces.put(
                name,
                JSONObject()
                    .put("rx_bps", round1(value.first))
                    .put("tx_bps", round1(value.second))
                    .put("ssid", ssid),
            )
        }
        val appsArray = JSONArray()
        for ((name, value) in appRates.toSortedMap()) {
            appsArray.put(
                JSONObject()
                    .put("app", name)
                    .put("network", activeNetwork)
                    .put("iface", activeIface)
                    .put("rx_bps", round1(value.first))
                    .put("tx_bps", round1(value.second)),
            )
        }
        return JSONObject()
            .put("version", 1)
            .put("kind", "live-rate")
            .put("ts", Formatters.nowIso())
            .put("epoch", nowWall / 1000.0)
            .put("elapsed_s", 0.0)
            .put("rx_bps", round1(rxTotal))
            .put("tx_bps", round1(txTotal))
            .put("interfaces", interfaces)
            .put("apps", appsArray)
    }

    private fun liveViewFromDoc(doc: JSONObject, nowSec: Double): JSONObject {
        val interfacesArray = JSONArray()
        val interfacesObj = doc.obj("interfaces") ?: JSONObject()
        val names = interfacesObj.keysList().sorted()
        var ssid = ""
        for (name in names) {
            val entry = interfacesObj.obj(name) ?: continue
            val itemSsid = entry.str("ssid")
            if (ssid.isEmpty() && itemSsid.isNotEmpty()) ssid = itemSsid
            interfacesArray.put(
                JSONObject()
                    .put("name", name)
                    .put("rx_bps", entry.f64("rx_bps"))
                    .put("tx_bps", entry.f64("tx_bps"))
                    .put("ssid", itemSsid),
            )
        }
        val appsArray = JSONArray()
        val apps = doc.arr("apps")?.objects() ?: emptyList()
        for (entry in apps) {
            val name = entry.str("app").trim()
            if (name.isEmpty()) continue
            appsArray.put(
                JSONObject()
                    .put("name", name)
                    .put("network", entry.str("network"))
                    .put("iface", entry.str("iface"))
                    .put("rx_bps", max(entry.f64("rx_bps"), 0.0))
                    .put("tx_bps", max(entry.f64("tx_bps"), 0.0)),
            )
        }
        val epoch = doc.f64("epoch", 0.0)
        val age = max(nowSec - epoch, 0.0).toLong()
        val ts = doc.str("ts")
        val measured = if (ts.length >= 19) ts.substring(11, 19) else SimpleDateFormat("HH:mm:ss", Locale.US).format(Date())
        return JSONObject()
            .put("rx_bps", doc.f64("rx_bps"))
            .put("tx_bps", doc.f64("tx_bps"))
            .put("measured", measured)
            .put("epoch", epoch)
            .put("age_s", age)
            .put("interfaces", interfacesArray)
            .put("apps", appsArray)
            .put("apps_available", true)
            .put("ssid", ssid)
            .put("error", "")
    }

    // ------------------------------------------------------------- fallback

    private fun fallbackSnapshot(view: ViewState, problem: String): JSONObject {
        val today = CalendarUtil.localDay()
        return JSONObject()
            .put("iface", "réseau")
            .put("iface_selected", false)
            .put("ifaces", JSONArray())
            .put("wifi_permission_granted", Permissions.wifiGranted(appContext))
            .put("usage_access_granted", Permissions.usageGranted(appContext))
            .put("notification_permission_granted", Permissions.notificationGranted(appContext))
            .put("day_offset", 0L)
            .put("max_offset", 0L)
            .put("date_label", CalendarUtil.labelFromDate(today))
            .put("bins", JSONArray())
            .put("week", JSONArray())
            .put("month_days", JSONArray())
            .put("months", JSONArray())
            .put("period_rx", 0L)
            .put("period_tx", 0L)
            .put("apps", JSONArray())
            .put("apps_total", 0)
            .put("alerts", 0)
            .put("alerts_list", JSONArray())
            .put("days", JSONArray())
            .put("links", JSONArray())
            .put("firewall", JSONObject().put("manager", "").put("state", ""))
            .put("other_rx", 0L)
            .put("other_tx", 0L)
            .put("attr_rx", 0L)
            .put("attr_tx", 0L)
            .put("since_label", "")
            .put("apps_source", AppsStatusResolver.SOURCE_TRAFFICSTATS)
            .put("apps_updated_at", "")
            .put("apps_bucket_seconds", 0L)
            .put("apps_problem", AppsStatusResolver.PROBLEM_COLLECT_FAILED)
            .put("apps_error", problem)
            .put("apps_stale", true)
            .put("data_problem", problem)
            .put("data_stale", false)
            .put("data_age_s", 0L)
            .put("apps_period", JSONArray())
            .put("apps_period_total", 0)
            .put("apps_period_days", 1L)
            .put("apps_period_covered", 0)
            .put("apps_period_label", "Aujourd'hui")
            .put("apps_period_other_rx", 0L)
            .put("apps_period_other_tx", 0L)
            .put("apps_period_attr", 0L)
            .put("devices", Devices.defaultView())
            .put("alert_settings", JSONObject()
                .put("enabled", true)
                .put("spike_mb_per_s", 3.0)
                .put("spike_samples", 2L)
                .put("cooldown_s", 300L)
                .put("notify_new_apps", true)
                .put("quota_reminder", true)
                .put("continuous", false)
                .put("min_app_bytes", 4096L))
            .put("tracking", Tracking.defaultView())
            .put("quota", Quota.emptyDoc())
            .put("sharing", Sharing.defaultView())
            .put("ssid_traffic", SsidTraffic.defaultView())
            .put("ssid_selected", false)
            .put("ssid_name", "")
            .put("ssid_networks", JSONArray())
            .put("ssid_error", "")
            .put("ssid_today", JSONArray())
            .put("ssid_today_apps", JSONArray())
            .put("ssid_today_slice_apps", JSONArray())
            .put("ssid_week", JSONArray())
            .put("ssid_month", JSONArray())
            .put("ssid_week_apps", JSONArray())
            .put("ssid_month_apps", JSONArray())
            .put("service", Alerts.serviceState(store))
            .put("recent_alerts", JSONArray())
            .put("live", JSONObject()
                .put("rx_bps", 0.0)
                .put("tx_bps", 0.0)
                .put("measured", "")
                .put("epoch", 0.0)
                .put("age_s", JSONObject.NULL)
                .put("interfaces", JSONArray())
                .put("apps", JSONArray())
                .put("apps_available", false)
                .put("ssid", "")
                .put("error", problem))
            .put("slice_apps", JSONArray())
            .put("slice_cover_hours", 0)
            .put("slice_rx", 0L)
            .put("slice_tx", 0L)
            .put("ip_day", JSONArray())
            .put("today_total", 0L)
            .put("yesterday_total", 0L)
            .put("total_12m", 0L)
            .put("hostname", "")
            .put("kernel", "")
    }
}
