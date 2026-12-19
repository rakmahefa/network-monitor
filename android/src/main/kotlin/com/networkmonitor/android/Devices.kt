package com.networkmonitor.android

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.net.InetAddress
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

object Devices {
    const val KIND = "devices"

    private data class RawDevice(
        val name: String,
        val ip: String,
        val mac: String,
        val interfaceName: String,
        val state: String,
        val role: String,
        val ssid: String,
    )

    fun defaultView(error: String = ""): JSONObject = JSONObject()
        .put("devices", JSONArray())
        .put("count", 0)
        .put("updated_at", "")
        .put("ssid", "")
        .put("ssid_interface", "")
        .put("error", error)

    fun viewFromDoc(doc: JSONObject): JSONObject {
        val view = JSONObject()
            .put("devices", JSONArray())
            .put("count", 0)
            .put("updated_at", doc.str("updated_at"))
            .put("ssid", doc.str("ssid"))
            .put("ssid_interface", doc.str("ssid_interface"))
            .put("error", "")
        val list = doc.arr("devices")
        if (list == null) {
            view.put("error", "devices.json : « devices » n'est pas une liste")
            return view
        }
        val devices = JSONArray()
        var error = ""
        for (entry in list.objects()) {
            val ip = entry.str("ip")
            if (ip.isEmpty()) {
                error = "devices.json : un appareil n'a pas d'adresse IP"
                continue
            }
            devices.put(JSONObject()
                .put("name", entry.str("name"))
                .put("ip", ip)
                .put("mac", entry.str("mac"))
                .put("interface", entry.str("interface"))
                .put("state", entry.str("state"))
                .put("role", entry.str("role"))
                .put("ssid", entry.str("ssid")))
        }
        view.put("devices", devices)
        view.put("count", devices.length())
        if (error.isNotEmpty()) view.put("error", error)
        return view
    }

    fun read(store: ContractStore): JSONObject {
        return when (val loaded = store.readContract(store.devicesFile, KIND)) {
            is ReadResult.Err -> defaultView(loaded.message)
            is ReadResult.Ok -> viewFromDoc(loaded.value)
        }
    }

    private fun parseArp(): List<RawDevice> {
        val out = ArrayList<RawDevice>()
        try {
            val file = File("/proc/net/arp")
            if (!file.canRead()) return out
            val lines = file.readLines(Charsets.US_ASCII)
            for (line in lines.drop(1)) {
                val fields = line.trim().split(Regex("\\s+"))
                if (fields.size < 6) continue
                val ip = fields[0]
                val flagsText = fields[2]
                val mac = fields[3]
                val iface = fields[5]
                if (ip.isEmpty() || mac == "00:00:00:00:00:00") continue
                val flags = try {
                    flagsText.removePrefix("0x").toLong(16)
                } catch (_: Exception) {
                    0L
                }
                if (flags == 0L) continue
                val state = if ((flags and 0x2L) != 0L) "REACHABLE" else "STALE"
                out.add(RawDevice("", ip, mac, iface, state, "", ""))
            }
        } catch (_: Exception) {
        }
        return out
    }

    private fun reverseNames(ips: List<String>): Map<String, String> {
        val result = HashMap<String, String>()
        if (ips.isEmpty()) return result
        val pool = Executors.newFixedThreadPool(4) { runnable ->
            val thread = Thread(runnable, "nm-dns")
            thread.isDaemon = true
            thread
        }
        try {
            val futures = ips.map { ip ->
                Pair(ip, pool.submit<String> {
                    try {
                        InetAddress.getByName(ip).canonicalHostName
                    } catch (_: Exception) {
                        ""
                    }
                })
            }
            val deadline = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(1500)
            for ((ip, future) in futures) {
                val remaining = deadline - System.nanoTime()
                if (remaining <= 0) {
                    result[ip] = ""
                    future.cancel(true)
                    continue
                }
                result[ip] = try {
                    val value = future.get(remaining, TimeUnit.NANOSECONDS)
                    if (value == null || value == ip) "" else value
                } catch (_: Exception) {
                    future.cancel(true)
                    ""
                }
            }
        } finally {
            pool.shutdownNow()
        }
        return result
    }

    private fun bestEffortScan(context: Context, state: NetworkState) {
        try {
            val route = NetworkUtil.defaultRoute(context) ?: return
            val gateway = route.gateway.substringBefore('%')
            val parts = gateway.split('.')
            if (parts.size != 4 || parts.any { it.isEmpty() || (it.toIntOrNull() ?: -1) !in 0..255 }) return
            val prefix = parts.take(3).joinToString(".") + "."
            val pool = Executors.newFixedThreadPool(32) { runnable ->
                val thread = Thread(runnable, "nm-scan")
                thread.isDaemon = true
                thread
            }
            try {
                val futures = ArrayList<java.util.concurrent.Future<Boolean>>()
                for (host in 1..254) {
                    val ip = prefix + host
                    futures.add(pool.submit<Boolean> {
                        try {
                            InetAddress.getByName(ip).isReachable(250)
                        } catch (_: Exception) {
                            false
                        }
                    })
                }
                val deadline = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(3500)
                for (future in futures) {
                    val remaining = deadline - System.nanoTime()
                    if (remaining <= 0) {
                        future.cancel(true)
                        continue
                    }
                    try {
                        future.get(remaining, TimeUnit.NANOSECONDS)
                    } catch (_: Exception) {
                        future.cancel(true)
                    }
                }
            } finally {
                pool.shutdownNow()
            }
        } catch (_: Exception) {
        }
    }

    fun buildDoc(context: Context, state: NetworkState, scan: Boolean): JSONObject {
        if (scan) bestEffortScan(context, state)
        val arp = parseArp()
        val own = NetworkUtil.localAddresses()
        val route = NetworkUtil.defaultRoute(context)
        val gatewayIp = route?.gateway?.substringBefore('%') ?: ""
        val gatewayIface = route?.iface ?: state.activeIface
        val raw = ArrayList<RawDevice>()
        val seen = HashSet<String>()
        for (device in arp) {
            if (!seen.add(device.ip)) continue
            var role = ""
            if (device.ip == gatewayIp) role = "Passerelle"
            else if (own.containsKey(device.ip)) role = "Cet ordinateur"
            raw.add(device.copy(role = role))
        }
        if (gatewayIp.isNotEmpty() && seen.add(gatewayIp) && !own.containsKey(gatewayIp)) {
            raw.add(RawDevice("", gatewayIp, "", gatewayIface, "REACHABLE", "Passerelle", ""))
        }
        val names = reverseNames(raw.map { it.ip })
        val decorated = raw.map { device ->
            var name = names[device.ip] ?: ""
            if (name.isEmpty()) name = if (device.role.isNotEmpty()) device.role else device.ip
            val ssid = if (state.ssid.isNotEmpty() && device.interfaceName.isNotEmpty() &&
                device.interfaceName == state.wifiIface
            ) state.ssid else ""
            RawDevice(name, device.ip, device.mac, device.interfaceName, device.state, device.role, ssid)
        }.sortedWith { left, right -> NetworkUtil.compareIp(left.ip, right.ip) }

        val array = JSONArray()
        for (device in decorated) {
            array.put(JSONObject()
                .put("name", device.name)
                .put("ip", device.ip)
                .put("mac", device.mac)
                .put("interface", device.interfaceName)
                .put("state", device.state)
                .put("role", device.role)
                .put("ssid", device.ssid))
        }
        return JSONObject()
            .put("version", 1)
            .put("kind", KIND)
            .put("updated_at", Formatters.nowIso())
            .put("updated_epoch", System.currentTimeMillis() / 1000.0)
            .put("count", decorated.size)
            .put("ssid", state.ssid)
            .put("ssid_interface", state.wifiIface)
            .put("devices", array)
    }

    fun writeSnapshot(context: Context, store: ContractStore, state: NetworkState, scan: Boolean): JSONObject {
        val doc = buildDoc(context, state, scan)
        store.atomicWrite(store.devicesFile, doc)
        return doc
    }

    fun ensureOrRefresh(
        context: Context,
        store: ContractStore,
        state: NetworkState,
        refreshSeconds: Int,
    ): JSONObject {
        val now = System.currentTimeMillis() / 1000.0
        val doc = if (store.devicesFile.exists()) {
            when (val loaded = store.readContract(store.devicesFile, KIND)) {
                is ReadResult.Ok -> loaded.value
                is ReadResult.Err -> null
            }
        } else null
        if (doc != null) {
            val epoch = doc.f64("updated_epoch", 0.0)
            val refresh = if (refreshSeconds > 0) refreshSeconds else 30
            if (epoch > 0.0 && now - epoch < refresh) return doc
        }
        return try {
            writeSnapshot(context, store, state, false)
        } catch (_: Exception) {
            doc ?: buildDoc(context, state, false)
        }
    }
}
