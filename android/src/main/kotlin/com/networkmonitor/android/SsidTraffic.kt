package com.networkmonitor.android

import org.json.JSONArray
import org.json.JSONObject
import java.util.TreeMap

data class CurrentSsidState(
    var ssid: String = "",
    var interfaceName: String = "",
    var since: String = "",
    var rx: Long = 0L,
    var tx: Long = 0L,
) {
    fun toJson(): JSONObject = JSONObject()
        .put("ssid", ssid)
        .put("interface", interfaceName)
        .put("since", since)
        .put("rx", rx)
        .put("tx", tx)
}

object SsidTraffic {
    const val KIND = "ssid-traffic"
    const val HORS_WIFI = "Hors Wi-Fi"
    const val SSID_MASQUE = "SSID masqué"
    const val DONNEES_MOBILES = "Données mobiles"
    const val KEEP_DAYS = 30

    fun labelFor(name: String, ssid: String, ssidInterface: String, wireless: Set<String>): String {
        if (ssid.isNotEmpty() && name == ssidInterface) return ssid
        if (name in wireless) return SSID_MASQUE
        return HORS_WIFI
    }

    fun buildDays(store: TrafficStore, today: String): Map<String, Map<String, Pair<Long, Long>>> {
        val base = CalendarUtil.parseDay(today) ?: return emptyMap()
        val cutoff = CalendarUtil.formatDay(base - (KEEP_DAYS - 1).toLong())
        val out = TreeMap<String, Map<String, Pair<Long, Long>>>()
        for (bucket in store.days) {
            if (bucket.key < cutoff) continue
            val networks = TreeMap<String, Pair<Long, Long>>()
            for (fact in bucket.facts) {
                val previous = networks[fact.network] ?: Pair(0L, 0L)
                networks[fact.network] = Pair(previous.first + fact.rx, previous.second + fact.tx)
            }
            if (networks.isNotEmpty()) out[bucket.key] = networks
        }
        return out
    }

    fun summarize(days: Map<String, Map<String, Pair<Long, Long>>>, today: String): JSONObject {
        val periods = JSONObject()
        val specs = listOf(
            Triple("day", 1, "aujourd'hui"),
            Triple("week", 7, "7 derniers jours"),
            Triple("month", 30, "30 derniers jours"),
        )
        val base = CalendarUtil.parseDay(today) ?: 0L
        for ((key, span, label) in specs) {
            val start = CalendarUtil.formatDay(base - (span - 1).toLong())
            val merged = HashMap<String, Pair<Long, Long>>()
            for ((day, networks) in days) {
                if (day < start || day > today) continue
                for ((name, value) in networks) {
                    val previous = merged[name] ?: Pair(0L, 0L)
                    merged[name] = Pair(previous.first + value.first, previous.second + value.second)
                }
            }
            val ssids = merged.entries
                .map { Triple(it.key, it.value.first, it.value.second) }
                .sortedWith(compareByDescending<Triple<String, Long, Long>> { it.second + it.third }
                    .thenBy { it.first })
            val array = JSONArray()
            var rx = 0L
            var tx = 0L
            for (item in ssids) {
                rx += item.second
                tx += item.third
                array.put(JSONObject()
                    .put("name", item.first)
                    .put("rx", item.second)
                    .put("tx", item.third))
            }
            periods.put(key, JSONObject()
                .put("label", label)
                .put("start", start)
                .put("end", today)
                .put("rx", rx)
                .put("tx", tx)
                .put("ssids", array))
        }
        return periods
    }

    fun daysToJson(days: Map<String, Map<String, Pair<Long, Long>>>): JSONObject {
        val out = JSONObject()
        for ((day, networks) in days) {
            val entry = JSONObject()
            for ((name, value) in networks) {
                entry.put(name, JSONObject().put("rx", value.first).put("tx", value.second))
            }
            out.put(day, entry)
        }
        return out
    }

    fun buildDoc(
        store: TrafficStore,
        current: CurrentSsidState,
        today: String,
    ): JSONObject {
        val days = buildDays(store, today)
        return JSONObject()
            .put("version", 1)
            .put("kind", KIND)
            .put("ts", Formatters.nowIso())
            .put("current", current.toJson())
            .put("days", daysToJson(days))
            .put("periods", summarize(days, today))
    }

    fun currentFromDoc(doc: JSONObject?): CurrentSsidState {
        val current = doc?.obj("current") ?: return CurrentSsidState()
        return CurrentSsidState(
            ssid = current.str("ssid"),
            interfaceName = current.str("interface"),
            since = current.str("since"),
            rx = current.u64("rx"),
            tx = current.u64("tx"),
        )
    }

    fun readCurrent(store: ContractStore): CurrentSsidState {
        return when (val loaded = store.readContract(store.ssidFile, KIND)) {
            is ReadResult.Ok -> currentFromDoc(loaded.value)
            is ReadResult.Err -> CurrentSsidState()
        }
    }

    private fun periodJson(value: JSONObject?): JSONObject {
        if (value == null) {
            return JSONObject()
                .put("label", "")
                .put("start", "")
                .put("end", "")
                .put("rx", 0L)
                .put("tx", 0L)
                .put("ssids", JSONArray())
        }
        val out = JSONObject()
            .put("label", value.str("label"))
            .put("start", value.str("start"))
            .put("end", value.str("end"))
        val ssids = JSONArray()
        var rx = value.u64("rx")
        var tx = value.u64("tx")
        val list = value.arr("ssids")
        var sumRx = 0L
        var sumTx = 0L
        if (list != null) {
            for (item in list.objects()) {
                val name = item.str("name")
                if (name.isEmpty()) continue
                val itemRx = item.u64("rx")
                val itemTx = item.u64("tx")
                sumRx += itemRx
                sumTx += itemTx
                ssids.put(JSONObject().put("name", name).put("rx", itemRx).put("tx", itemTx))
            }
        }
        if (rx == 0L && tx == 0L) {
            rx = sumRx
            tx = sumTx
        }
        out.put("rx", rx).put("tx", tx).put("ssids", ssids)
        return out
    }

    fun defaultView(error: String = ""): JSONObject = JSONObject()
        .put("current", CurrentSsidState().toJson())
        .put("day", periodJson(null))
        .put("week", periodJson(null))
        .put("month", periodJson(null))
        .put("error", error)

    fun viewFromDoc(doc: JSONObject): JSONObject {
        val periods = doc.obj("periods")
        if (periods == null) {
            return defaultView("ssid.json : « periods » n'est pas un objet")
        }
        return JSONObject()
            .put("current", currentFromDoc(doc).toJson())
            .put("day", periodJson(periods.obj("day")))
            .put("week", periodJson(periods.obj("week")))
            .put("month", periodJson(periods.obj("month")))
            .put("error", "")
    }

    fun viewFromStore(store: ContractStore): JSONObject {
        return when (val loaded = store.readContract(store.ssidFile, KIND)) {
            is ReadResult.Err -> defaultView(loaded.message)
            is ReadResult.Ok -> viewFromDoc(loaded.value)
        }
    }
}
