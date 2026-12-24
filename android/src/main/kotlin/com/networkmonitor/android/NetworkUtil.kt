package com.networkmonitor.android

import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.wifi.WifiManager
import android.os.Build
import java.io.File
import java.net.Inet4Address
import java.net.InetAddress
import java.net.NetworkInterface

const val TRANSPORT_UNKNOWN = -1

data class NetworkState(
    val activeIface: String = "",
    val transport: Int = TRANSPORT_UNKNOWN,
    val ssid: String = "",
    val wifiIface: String = "",
)

data class DefaultRoute(val gateway: String, val iface: String)

data class InterfaceCounters(
    val values: Map<String, Pair<Long, Long>>,
    val error: String = "",
)

object NetworkUtil {
    fun currentState(context: Context): NetworkState {
        val cm = context.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
            ?: return readWifiOnly(context, "")
        var iface = ""
        var transport = TRANSPORT_UNKNOWN
        var gateway = ""
        try {
            val network = cm.activeNetwork
            if (network != null) {
                val caps = cm.getNetworkCapabilities(network)
                if (caps != null) {
                    transport = when {
                        caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) -> NetworkCapabilities.TRANSPORT_WIFI
                        caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) -> NetworkCapabilities.TRANSPORT_CELLULAR
                        caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) -> NetworkCapabilities.TRANSPORT_ETHERNET
                        caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN) -> NetworkCapabilities.TRANSPORT_VPN
                        else -> TRANSPORT_UNKNOWN
                    }
                }
                val link = cm.getLinkProperties(network)
                if (link != null) {
                    iface = link.interfaceName ?: ""
                }
            }
        } catch (_: Exception) {
        }
        if (iface.isEmpty()) {
            iface = primaryInterface()
        }
        val ssid = readSsid(context)
        val wifiIface = if (transport == NetworkCapabilities.TRANSPORT_WIFI) iface else ""
        return NetworkState(iface, transport, ssid, wifiIface)
    }

    private fun readWifiOnly(context: Context, iface: String): NetworkState {
        val ssid = readSsid(context)
        return NetworkState(iface, if (ssid.isNotEmpty()) NetworkCapabilities.TRANSPORT_WIFI else TRANSPORT_UNKNOWN, ssid, if (ssid.isNotEmpty()) iface else "")
    }

    private fun readSsid(context: Context): String {
        return try {
            val wifi = context.applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
                ?: return ""
            @Suppress("DEPRECATION")
            val info = wifi.connectionInfo ?: return ""
            @Suppress("DEPRECATION")
            var ssid = info.ssid ?: ""
            if (ssid.length >= 2 && ssid.startsWith("\"") && ssid.endsWith("\"")) {
                ssid = ssid.substring(1, ssid.length - 1)
            }
            ssid = ssid.trim()
            if (ssid == "<unknown ssid>" || ssid == "0x" || ssid == "unknown") "" else ssid
        } catch (_: SecurityException) {
            ""
        } catch (_: Exception) {
            ""
        }
    }

    fun defaultRoute(context: Context): DefaultRoute? {
        return try {
            val cm = context.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager ?: return null
            val network = cm.activeNetwork ?: return null
            val link = cm.getLinkProperties(network) ?: return null
            val iface = link.interfaceName ?: ""
            for (route in link.routes) {
                if (!route.isDefaultRoute) continue
                val gateway = route.gateway
                if (gateway is Inet4Address) {
                    return DefaultRoute(gateway.hostAddress ?: "", iface)
                }
            }
            null
        } catch (_: Exception) {
            null
        }
    }

    fun primaryInterface(): String {
        return try {
            val interfaces = NetworkInterface.getNetworkInterfaces() ?: return ""
            while (interfaces.hasMoreElements()) {
                val item = interfaces.nextElement()
                if (!item.isUp || item.isLoopback) continue
                val addresses = item.inetAddresses
                while (addresses.hasMoreElements()) {
                    val address = addresses.nextElement()
                    if (!address.isLoopbackAddress) return item.name
                }
            }
            ""
        } catch (_: Exception) {
            ""
        }
    }

    fun readCounters(): Map<String, Pair<Long, Long>> = readCountersWithError().values

    /**
     * Compteurs par interface : API 31+ `TrafficStats.getRxBytes/getTxBytes`,
     * avec repli `/proc/net/dev` si la source API est vide ou indisponible.
     * `error` est renseigné quand aucune source lisible n'a donné de compteur.
     */
    fun readCountersWithError(): InterfaceCounters {
        val names = interfaceNames()
        val proc = readProcCounters()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            val candidates = LinkedHashSet<String>()
            names?.let { candidates.addAll(it) }
            proc?.keys?.let { candidates.addAll(it) }
            val stats = readTrafficStats(candidates)
            if (stats.isNotEmpty()) {
                val merged = LinkedHashMap<String, Pair<Long, Long>>()
                merged.putAll(stats)
                if (proc != null) {
                    for ((name, value) in proc) {
                        if (!merged.containsKey(name)) merged[name] = value
                    }
                }
                return InterfaceCounters(merged)
            }
        }
        if (proc != null && proc.isNotEmpty()) return InterfaceCounters(proc)
        return InterfaceCounters(emptyMap(), "compteurs réseau indisponibles")
    }

    fun interfaceNames(): List<String>? {
        return try {
            val interfaces = NetworkInterface.getNetworkInterfaces() ?: return null
            val out = LinkedHashSet<String>()
            while (interfaces.hasMoreElements()) {
                val name = interfaces.nextElement().name
                if (name.isNotEmpty()) out.add(name)
            }
            out.toList()
        } catch (_: Exception) {
            null
        }
    }

    @android.annotation.TargetApi(Build.VERSION_CODES.S)
    private fun readTrafficStats(names: Collection<String>): Map<String, Pair<Long, Long>> {
        val out = LinkedHashMap<String, Pair<Long, Long>>()
        for (name in names) {
            try {
                val rx = android.net.TrafficStats.getRxBytes(name)
                val tx = android.net.TrafficStats.getTxBytes(name)
                if (rx >= 0L && tx >= 0L) out[name] = Pair(rx, tx)
            } catch (_: Exception) {
            }
        }
        return out
    }

    private fun readProcCounters(): Map<String, Pair<Long, Long>>? {
        return try {
            val file = File("/proc/net/dev")
            if (!file.canRead()) return null
            val out = LinkedHashMap<String, Pair<Long, Long>>()
            val lines = file.readLines(Charsets.US_ASCII)
            for (line in lines.drop(2)) {
                val colon = line.indexOf(':')
                if (colon <= 0) continue
                val name = line.substring(0, colon).trim()
                val fields = line.substring(colon + 1).trim().split(Regex("\\s+"))
                if (fields.size < 9) continue
                val rx = fields[0].toLongOrNull() ?: continue
                val tx = fields[8].toLongOrNull() ?: continue
                if (name.isNotEmpty()) out[name] = Pair(rx, tx)
            }
            out
        } catch (_: Exception) {
            null
        }
    }

    fun fallbackCounters(activeIface: String): Map<String, Pair<Long, Long>> {
        if (activeIface.isEmpty()) return emptyMap()
        val rx = android.net.TrafficStats.getTotalRxBytes()
        val tx = android.net.TrafficStats.getTotalTxBytes()
        if (rx < 0 || tx < 0) return emptyMap()
        return mapOf(activeIface to Pair(rx, tx))
    }

    fun isWifiName(name: String): Boolean {
        val lower = name.lowercase()
        return lower.startsWith("wlan") || lower.startsWith("wifi") || lower.startsWith("swlan") ||
            lower.startsWith("ap") || lower.startsWith("p2p")
    }

    // Préfixes des interfaces cellulaires, alignés sur `MOBILE_PREFIXES` du compagnon
    // côté compagnon (modem intégré, USB, PPP).
    val mobilePrefixes = listOf("wwan", "rmnet", "pdp", "ppp", "ccmni", "seth")

    fun isMobileName(name: String): Boolean {
        val lower = name.lowercase()
        return mobilePrefixes.any { lower.startsWith(it) }
    }

    fun labelFor(name: String, state: NetworkState): String {
        if (state.ssid.isNotEmpty() && name == state.wifiIface) return state.ssid
        if (isWifiName(name) || (name.isNotEmpty() && name == state.activeIface && state.transport == NetworkCapabilities.TRANSPORT_WIFI)) {
            return SsidTraffic.SSID_MASQUE
        }
        if (isMobileName(name) || (name.isNotEmpty() && name == state.activeIface && state.transport == NetworkCapabilities.TRANSPORT_CELLULAR)) {
            return SsidTraffic.DONNEES_MOBILES
        }
        return SsidTraffic.HORS_WIFI
    }

    fun links(): List<Link> {
        val out = ArrayList<Link>()
        try {
            val interfaces = NetworkInterface.getNetworkInterfaces() ?: return emptyList()
            while (interfaces.hasMoreElements()) {
                val item = interfaces.nextElement()
                val state = try {
                    if (item.isUp) "UP" else "DOWN"
                } catch (_: Exception) {
                    "UNKNOWN"
                }
                out.add(Link(item.name, state))
            }
        } catch (_: Exception) {
        }
        out.sortBy { it.name }
        return out
    }

    fun localAddresses(): Map<String, String> {
        val out = HashMap<String, String>()
        try {
            val interfaces = NetworkInterface.getNetworkInterfaces() ?: return out
            while (interfaces.hasMoreElements()) {
                val item = interfaces.nextElement()
                val addresses = item.inetAddresses
                while (addresses.hasMoreElements()) {
                    val address = addresses.nextElement()
                    val host = address.hostAddress ?: continue
                    val ip = host.substringBefore('%')
                    if (ip.isNotEmpty() && !address.isLoopbackAddress) {
                        out[ip] = item.name
                    }
                }
            }
        } catch (_: Exception) {
        }
        return out
    }

    fun isIpv4(ip: String): Boolean {
        return try {
            InetAddress.getByName(ip) is Inet4Address
        } catch (_: Exception) {
            !ip.contains(':')
        }
    }

    fun compareIp(a: String, b: String): Int {
        val addrA = try {
            InetAddress.getByName(a.substringBefore('%')).address
        } catch (_: Exception) {
            return a.compareTo(b)
        }
        val addrB = try {
            InetAddress.getByName(b.substringBefore('%')).address
        } catch (_: Exception) {
            return a.compareTo(b)
        }
        val family = (if (addrA.size == 4) 0 else 1).compareTo(if (addrB.size == 4) 0 else 1)
        if (family != 0) return family
        val length = minOf(addrA.size, addrB.size)
        for (index in 0 until length) {
            val left = addrA[index].toInt() and 0xff
            val right = addrB[index].toInt() and 0xff
            if (left != right) return left.compareTo(right)
        }
        return addrA.size.compareTo(addrB.size)
    }

    fun androidVersionLabel(): String {
        return "Android ${Build.VERSION.RELEASE}"
    }
}
