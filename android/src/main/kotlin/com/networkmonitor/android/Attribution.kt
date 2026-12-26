package com.networkmonitor.android

import android.app.usage.UsageEvents
import android.app.usage.UsageStatsManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build

/** Application au premier plan observée au moment d'un pic (meilleur effort). */
data class ForegroundApp(val packageName: String, val label: String)

/**
 * Attribution indicative d'un pic Android.
 *
 * `NetworkStatsManager` agrège des buckets de plusieurs heures et
 * `TrafficStats` par UID n'expose que l'UID appelant : seule la dernière
 * activité reprise via `UsageStatsManager` (si `PACKAGE_USAGE_STATS` est
 * accordé) donne un indice immédiat. Ce n'est pas une preuve de causalité ;
 * une attribution exacte nécessiterait un `VpnService`, hors périmètre.
 */
object Attribution {
    const val FOREGROUND_WINDOW_MS = 15_000L

    /** Package le plus récent parmi `events`, hors notre propre package. */
    fun latestForeground(
        events: List<Pair<Long, String>>,
        ownPackage: String,
    ): Pair<Long, String>? {
        var best: Pair<Long, String>? = null
        for ((timestamp, packageName) in events) {
            if (packageName.isEmpty() || packageName == ownPackage) continue
            if (best == null || timestamp >= best.first) {
                best = Pair(timestamp, packageName)
            }
        }
        return best
    }

    fun recentForeground(
        context: Context,
        nowMs: Long,
        maxAgeMs: Long = FOREGROUND_WINDOW_MS,
    ): ForegroundApp? {
        if (!Permissions.usageGranted(context)) return null
        val manager = context.getSystemService(Context.USAGE_STATS_SERVICE) as? UsageStatsManager
            ?: return null
        val events = try {
            manager.queryEvents(nowMs - maxAgeMs, nowMs)
        } catch (_: Throwable) {
            null
        } ?: return null
        val observed = ArrayList<Pair<Long, String>>()
        val event = UsageEvents.Event()
        try {
            while (events.hasNextEvent()) {
                if (!events.getNextEvent(event)) break
                val resumed = if (Build.VERSION.SDK_INT >= 29) {
                    event.eventType == UsageEvents.Event.ACTIVITY_RESUMED
                } else {
                    @Suppress("DEPRECATION")
                    event.eventType == UsageEvents.Event.MOVE_TO_FOREGROUND
                }
                if (!resumed) continue
                val packageName = event.packageName ?: continue
                observed.add(Pair(event.timeStamp, packageName))
            }
        } catch (_: Throwable) {
            return null
        }
        val latest = latestForeground(observed, context.packageName) ?: return null
        return ForegroundApp(latest.second, packageLabel(context, latest.second))
    }

    private fun packageLabel(context: Context, packageName: String): String {
        return try {
            val manager = context.packageManager
            val info = if (Build.VERSION.SDK_INT >= 33) {
                manager.getApplicationInfo(
                    packageName,
                    PackageManager.ApplicationInfoFlags.of(0L),
                )
            } else {
                @Suppress("DEPRECATION")
                manager.getApplicationInfo(packageName, 0)
            }
            val label = manager.getApplicationLabel(info)?.toString()?.trim().orEmpty()
            label.ifEmpty { packageName }
        } catch (_: Throwable) {
            packageName
        }
    }
}

/**
 * Politique d'attribution des buckets `NetworkStats`.
 *
 * Un bucket ne porte ni SSID ni heure de connexion. Réattribuer les jours
 * passés avec le SSID courant réécrit l'historique à chaque relevé : seuls les
 * buckets du jour courant sont donc réécrits. Hors Wi-Fi, le dernier SSID connu
 * du jour est conservé au lieu de relabelliser ses octets « SSID masqué ».
 */
object BucketSsidPolicy {
    fun coveredDays(today: String): Set<String> = linkedSetOf(today)

    fun isSsid(network: String): Boolean =
        network.isNotEmpty() &&
            network != SsidTraffic.SSID_MASQUE &&
            network != SsidTraffic.HORS_WIFI &&
            network != SsidTraffic.DONNEES_MOBILES

    fun wifiNetwork(
        currentSsid: String,
        wifiObserved: Boolean,
        knownWifiNetworks: Collection<String>,
    ): String {
        if (wifiObserved && currentSsid.isNotEmpty()) return currentSsid
        return knownWifiNetworks.firstOrNull { isSsid(it) } ?: SsidTraffic.SSID_MASQUE
    }
}
