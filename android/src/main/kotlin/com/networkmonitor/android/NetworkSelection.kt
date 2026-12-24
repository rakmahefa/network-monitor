package com.networkmonitor.android

import android.net.NetworkCapabilities

/** Filtre résolu de l'Aperçu : interface matérielle et/ou SSID. */
data class NetworkSelection(
    val iface: String? = null,
    val ssid: String? = null,
)

/** Résolution du réseau actif pour l'Aperçu et le résumé, sans état global. */
object NetworkSelectionPolicy {
    fun wifiActive(state: NetworkState): Boolean =
        state.transport == NetworkCapabilities.TRANSPORT_WIFI ||
            state.wifiIface.isNotEmpty() ||
            (state.transport == TRANSPORT_UNKNOWN &&
                (state.ssid.isNotEmpty() || NetworkUtil.isWifiName(state.activeIface)))

    fun mobileActive(state: NetworkState): Boolean =
        state.transport == NetworkCapabilities.TRANSPORT_CELLULAR ||
            NetworkUtil.isMobileName(state.activeIface)

    /** Libellé du réseau actif : SSID, SSID masqué, Données mobiles ou Hors Wi-Fi. */
    fun activeLabel(state: NetworkState): String {
        if (wifiActive(state)) {
            return state.ssid.trim().ifEmpty { SsidTraffic.SSID_MASQUE }
        }
        if (mobileActive(state)) return SsidTraffic.DONNEES_MOBILES
        return SsidTraffic.HORS_WIFI
    }

    /**
     * Priorité automatique : SSID Wi-Fi actif présent dans le magasin, puis
     * interface Wi-Fi matérielle, puis mobile actif, route par défaut et première
     * interface connue. Un choix explicite reste stable tant qu'il est valide.
     */
    fun resolve(
        autoNetwork: Boolean,
        explicitIface: String?,
        explicitSsid: String?,
        knownNames: List<String>,
        ifaces: List<String>,
        networks: List<String>,
        state: NetworkState,
        defaultIface: String?,
    ): NetworkSelection {
        val requestedIface = explicitIface?.trim()?.takeIf { it.isNotEmpty() }
        val requestedSsid = explicitSsid?.trim()?.takeIf { it.isNotEmpty() }
        if (!autoNetwork) {
            val iface = requestedIface?.takeIf {
                knownNames.isEmpty() || knownNames.contains(it)
            }
            val ssid = requestedSsid?.takeIf { networks.contains(it) }
            return NetworkSelection(iface = iface, ssid = ssid)
        }
        val realIfaces = ifaces.filter { it.isNotEmpty() && it != "réseau" }
        if (wifiActive(state)) {
            val ssid = state.ssid.trim()
            if (ssid.isNotEmpty() && networks.contains(ssid)) {
                return NetworkSelection(ssid = ssid)
            }
            val wifiIface = state.wifiIface.trim().ifEmpty { state.activeIface.trim() }
            if (wifiIface.isNotEmpty() && realIfaces.contains(wifiIface)) {
                return NetworkSelection(iface = wifiIface)
            }
        } else if (mobileActive(state)) {
            val mobile = state.activeIface.trim()
            if (mobile.isNotEmpty() && realIfaces.contains(mobile)) {
                return NetworkSelection(iface = mobile)
            }
        }
        val route = defaultIface?.trim()?.takeIf { it.isNotEmpty() }
        if (route != null && realIfaces.contains(route)) {
            return NetworkSelection(iface = route)
        }
        return NetworkSelection(iface = realIfaces.firstOrNull())
    }
}

/** Agrégats par libellé réseau du jour, hors interfaces de partage actives. */
object NetworkSummary {
    fun totals(facts: Iterable<TrafficFact>, excludedInterfaces: Set<String>): Map<String, Long> {
        val out = HashMap<String, Long>()
        for (fact in facts) {
            if (fact.iface in excludedInterfaces) continue
            val total = fact.rx + fact.tx
            if (total <= 0L) continue
            val network = fact.network.trim().ifEmpty { TrafficStore.NET_OFF_WIFI }
            out[network] = (out[network] ?: 0L) + total
        }
        return out
    }

    fun bytesFor(totals: Map<String, Long>, network: String): Long = totals[network] ?: 0L
}
