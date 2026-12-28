package com.networkmonitor.android

import android.net.NetworkCapabilities
import kotlin.math.min

/**
 * Règles pures de réconciliation du trafic par application.
 *
 * Une interface ignorée (`alerts.ignore_interfaces`) ou un point d'accès de
 * partage Wi-Fi ne doit jamais alimenter les agrégats par application ni le
 * reste par interface, comme le fait le compagnon sous Linux.
 */
object TrafficReconciliation {
    fun isActiveIfaceExcluded(
        activeIface: String,
        ignoreInterfaces: Set<String>,
        sharingSet: Set<String>,
    ): Boolean =
        activeIface.isNotEmpty() && (activeIface in ignoreInterfaces || activeIface in sharingSet)

    /**
     * Les buckets `NetworkStats` ne couvrent que Wi-Fi et mobile. Une interface
     * Ethernet, VPN ou USB reste hors de leur périmètre : son trafic doit être
     * attribué depuis les compteurs, comme le fait le compagnon sous Linux.
     */
    fun isBucketTransport(iface: String): Boolean =
        NetworkUtil.isWifiName(iface) || NetworkUtil.isMobileName(iface)

    // Préfixes des interfaces de tunnel (WireGuard, ZeroTier, Tailscale, tap…).
    private val tunnelPrefixes = listOf("tun", "tap", "wg", "zt", "tailscale")

    /**
     * Un tunnel VPN transporte les octets d'un réseau physique déjà compté par
     * les buckets `NetworkStats` : l'attribuer depuis `TrafficStats` le
     * compterait deux fois.
     */
    fun isTunnel(iface: String, transport: Int = TRANSPORT_UNKNOWN): Boolean {
        if (transport == NetworkCapabilities.TRANSPORT_VPN) return true
        val lower = iface.lowercase()
        return lower.isNotEmpty() && tunnelPrefixes.any { lower.startsWith(it) }
    }

    /**
     * Vrai quand les buckets `NetworkStats` couvrent déjà le trafic de cette
     * interface : Wi-Fi, mobile, ou tunnel dont le transport physique est
     * compté par ailleurs. Ethernet et USB restent hors de leur périmètre.
     */
    fun isCoveredByBuckets(iface: String, transport: Int = TRANSPORT_UNKNOWN): Boolean =
        isBucketTransport(iface) || isTunnel(iface, transport)

    fun isInterfaceExcluded(
        iface: String,
        ignoreInterfaces: Set<String>,
        sharingSet: Set<String>,
    ): Boolean = iface in sharingSet || iface in ignoreInterfaces

    /**
     * Accumule le delta d'une application si l'interface active n'est pas
     * exclue. Retourne vrai lorsque les totaux du jour et les heures ont été
     * mis à jour (source `TrafficStats`, hors cache `NetworkStats`).
     */
    fun accumulateAppDelta(
        name: String,
        delta: Pair<Long, Long>,
        activeNetwork: String,
        activeIface: String,
        activeIfaceExcluded: Boolean,
        bucketActive: Boolean,
        model: TrafficModel,
        totalsApps: MutableMap<String, Pair<Long, Long>>,
        dayKey: String,
        hour: Int,
        hoursModel: MutableMap<String, MutableMap<Int, MutableMap<String, Pair<Long, Long>>>>,
        appBytesByNetIface: MutableMap<Pair<String, String>, Pair<Long, Long>>,
        appRates: MutableMap<String, Pair<Double, Double>>,
        elapsed: Double,
        nowWall: Long,
    ): Boolean {
        if (delta.first + delta.second <= 0L) return false
        if (activeIfaceExcluded) return false
        var totalsUpdated = false
        if (!bucketActive) {
            model.add(name, activeNetwork, activeIface, delta.first, delta.second, nowWall)
            val previous = totalsApps[name] ?: Pair(0L, 0L)
            totalsApps[name] = Pair(previous.first + delta.first, previous.second + delta.second)
            totalsUpdated = true
            val hourApps = hoursModel.getOrPut(dayKey) { HashMap() }.getOrPut(hour) { HashMap() }
            val hourPrevious = hourApps[name] ?: Pair(0L, 0L)
            hourApps[name] = Pair(hourPrevious.first + delta.first, hourPrevious.second + delta.second)
        }
        val key = Pair(activeNetwork, activeIface)
        val prevBudget = appBytesByNetIface[key] ?: Pair(0L, 0L)
        appBytesByNetIface[key] = Pair(prevBudget.first + delta.first, prevBudget.second + delta.second)
        if (elapsed > 0.0) {
            appRates[name] = Pair(delta.first / elapsed, delta.second / elapsed)
        }
        return totalsUpdated
    }

    /**
     * Ajoute le reste d'une interface non attribué aux applications. Retourne
     * faux (aucun `model.add`) pour les interfaces ignorées, de partage, ou
     * déjà couvertes par les buckets `NetworkStats`.
     */
    fun reconcileRestByInterface(
        iface: String,
        delta: Pair<Long, Long>,
        activeIface: String,
        activeNetwork: String,
        ignoreInterfaces: Set<String>,
        sharingSet: Set<String>,
        appBytesByNetIface: Map<Pair<String, String>, Pair<Long, Long>>,
        model: TrafficModel,
        nowWall: Long,
        networkLabel: (String) -> String,
        bucketActive: Boolean = false,
    ): Boolean {
        if (isInterfaceExcluded(iface, ignoreInterfaces, sharingSet)) return false
        if (bucketActive && isCoveredByBuckets(iface)) return false
        if (delta.first + delta.second == 0L) return false
        val network = if (iface == activeIface) activeNetwork else networkLabel(iface)
        val budget = appBytesByNetIface[Pair(network, iface)] ?: Pair(0L, 0L)
        val restRx = delta.first - min(delta.first, budget.first)
        val restTx = delta.second - min(delta.second, budget.second)
        if (restRx + restTx > 0L) {
            model.add(TrafficStore.APP_OTHER, network, iface, restRx, restTx, nowWall)
            return true
        }
        return false
    }
}
