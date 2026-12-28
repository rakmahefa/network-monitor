package com.networkmonitor.android

import org.json.JSONArray
import org.json.JSONObject
import java.util.TreeMap

data class TrafficFact(
    val app: String,
    val network: String,
    val iface: String,
    val rx: Long,
    val tx: Long,
) {
    val total: Long get() = rx + tx
}

class TrafficBucket(val key: String, val facts: List<TrafficFact>) {
    fun totalRx(): Long = facts.sumOf { it.rx }
    fun totalTx(): Long = facts.sumOf { it.tx }
    fun total(): Long = totalRx() + totalTx()
}

data class DayRangeSummary(
    val totals: Map<String, Pair<Long, Long>>,
    val apps: List<Triple<String, Long, Long>>,
)

data class DayHoursSummary(
    val bins: List<Pair<Long, Long>>,
    val apps: List<Triple<String, Long, Long>>,
    val binApps: List<Triple<String, Long, Long>>,
)

/** Applications du plus utilisé au moins utilisé, puis par nom. */
private fun sortedApps(merged: Map<String, Pair<Long, Long>>): List<Triple<String, Long, Long>> =
    merged.entries
        .map { Triple(it.key, it.value.first, it.value.second) }
        .sortedWith(compareByDescending<Triple<String, Long, Long>> { it.second + it.third }
            .thenBy { it.first })

/** Magasin unifié en lecture, nettoyé et trié comme le compagnon Python. */
class TrafficStore(
    val hours: List<TrafficBucket> = emptyList(),
    val days: List<TrafficBucket> = emptyList(),
    val error: String = "",
) {
    fun hour(key: String): TrafficBucket? = hours.firstOrNull { it.key == key }
    fun day(key: String): TrafficBucket? = days.firstOrNull { it.key == key }

    fun networkLabels(): List<String> {
        val totals = HashMap<String, Long>()
        for (bucket in days) {
            for (fact in bucket.facts) {
                totals[fact.network] = (totals[fact.network] ?: 0L) + fact.total
            }
        }
        return totals.entries
            .sortedWith(compareByDescending<Map.Entry<String, Long>> { it.value }.thenBy { it.key })
            .map { it.key }
    }

    fun wifiSsidLabels(): List<String> =
        networkLabels().filter { it != NET_OFF_WIFI && it != NET_WIFI_HIDDEN && it != NET_MOBILE }

    fun totalsByDay(network: String, start: String, end: String): Map<String, Pair<Long, Long>> {
        val out = TreeMap<String, Pair<Long, Long>>()
        for (bucket in days) {
            if (bucket.key < start || bucket.key > end) continue
            for (fact in bucket.facts) {
                if (fact.network != network) continue
                val previous = out[bucket.key] ?: Pair(0L, 0L)
                out[bucket.key] = Pair(previous.first + fact.rx, previous.second + fact.tx)
            }
        }
        return out
    }

    fun appTotals(network: String, start: String, end: String): List<Triple<String, Long, Long>> {
        val merged = HashMap<String, Pair<Long, Long>>()
        for (bucket in days) {
            if (bucket.key < start || bucket.key > end) continue
            for (fact in bucket.facts) {
                if (fact.network != network) continue
                val previous = merged[fact.app] ?: Pair(0L, 0L)
                merged[fact.app] = Pair(previous.first + fact.rx, previous.second + fact.tx)
            }
        }
        return sortedApps(merged)
    }

    /** Totaux par jour et applications, en une seule passe sur `days`. */
    fun dayRangeSummary(network: String, start: String, end: String): DayRangeSummary {
        val totals = TreeMap<String, Pair<Long, Long>>()
        val merged = HashMap<String, Pair<Long, Long>>()
        for (bucket in days) {
            if (bucket.key < start || bucket.key > end) continue
            for (fact in bucket.facts) {
                if (fact.network != network) continue
                val day = totals[bucket.key] ?: Pair(0L, 0L)
                totals[bucket.key] = Pair(day.first + fact.rx, day.second + fact.tx)
                val app = merged[fact.app] ?: Pair(0L, 0L)
                merged[fact.app] = Pair(app.first + fact.rx, app.second + fact.tx)
            }
        }
        return DayRangeSummary(totals, sortedApps(merged))
    }

    /** Douze tranches de 2 h, applications du jour et de la tranche, en une passe sur `hours`. */
    fun dayHoursSummary(network: String, day: String, selectedBin: Int?): DayHoursSummary {
        val prefix = day + "T"
        val selected = selectedBin?.takeIf { it in 0..11 }
        val bins = Array(12) { Pair(0L, 0L) }
        val dayApps = HashMap<String, Pair<Long, Long>>()
        val binApps = HashMap<String, Pair<Long, Long>>()
        for (bucket in hours) {
            if (!bucket.key.startsWith(prefix)) continue
            val hour = bucket.key.substring(prefix.length).toIntOrNull() ?: continue
            if (hour !in 0..23) continue
            val bin = hour / 2
            for (fact in bucket.facts) {
                if (fact.network != network) continue
                val slot = bins[bin]
                bins[bin] = Pair(slot.first + fact.rx, slot.second + fact.tx)
                val app = dayApps[fact.app] ?: Pair(0L, 0L)
                dayApps[fact.app] = Pair(app.first + fact.rx, app.second + fact.tx)
                if (bin == selected) {
                    val binApp = binApps[fact.app] ?: Pair(0L, 0L)
                    binApps[fact.app] = Pair(binApp.first + fact.rx, binApp.second + fact.tx)
                }
            }
        }
        return DayHoursSummary(bins.toList(), sortedApps(dayApps), sortedApps(binApps))
    }

    fun totalsByHourRange(network: String, start: String, end: String): Map<String, Pair<Long, Long>> {
        val out = TreeMap<String, Pair<Long, Long>>()
        for (bucket in hours) {
            if (bucket.key < start || bucket.key > end) continue
            for (fact in bucket.facts) {
                if (fact.network != network) continue
                val previous = out[bucket.key] ?: Pair(0L, 0L)
                out[bucket.key] = Pair(previous.first + fact.rx, previous.second + fact.tx)
            }
        }
        return out
    }

    fun appTotalsByHourRange(network: String, start: String, end: String): List<Triple<String, Long, Long>> {
        val merged = HashMap<String, Pair<Long, Long>>()
        for (bucket in hours) {
            if (bucket.key < start || bucket.key > end) continue
            for (fact in bucket.facts) {
                if (fact.network != network) continue
                val previous = merged[fact.app] ?: Pair(0L, 0L)
                merged[fact.app] = Pair(previous.first + fact.rx, previous.second + fact.tx)
            }
        }
        return sortedApps(merged)
    }

    companion object {
        const val KIND = "traffic-store"
        const val APP_OTHER = "Non attribué"
        const val NET_OFF_WIFI = "Hors Wi-Fi"
        const val NET_WIFI_HIDDEN = "SSID masqué"
        const val NET_MOBILE = "Données mobiles"
        const val KEEP_DAYS = 90

        private fun digits(bytes: String, start: Int, end: Int): Boolean {
            for (index in start until end) {
                if (!bytes[index].isDigit()) return false
            }
            return true
        }

        private fun number(bytes: String, start: Int, end: Int): Int =
            bytes.substring(start, end).toIntOrNull() ?: -1

        fun validDayBytes(bytes: String): Boolean {
            if (bytes.length != 10) return false
            if (!digits(bytes, 0, 4)) return false
            if (bytes[4] != '-') return false
            if (!digits(bytes, 5, 7)) return false
            if (bytes[7] != '-') return false
            if (!digits(bytes, 8, 10)) return false
            val month = number(bytes, 5, 7)
            val day = number(bytes, 8, 10)
            return month in 1..12 && day in 1..31
        }

        fun validDayKey(key: String): Boolean = validDayBytes(key)

        fun validHourKey(key: String): Boolean {
            if (key.length != 13) return false
            if (!validDayBytes(key.substring(0, 10))) return false
            if (key[10] != 'T') return false
            if (!digits(key, 11, 13)) return false
            return number(key, 11, 13) in 0..23
        }

        private fun parseFact(value: JSONObject): TrafficFact? {
            val appRaw = value.raw("app")
            val networkRaw = value.raw("network")
            if (appRaw !is String || networkRaw !is String) return null
            val app = appRaw.trim()
            val network = networkRaw.trim()
            if (app.isEmpty() || network.isEmpty()) return null
            val ifaceRaw = value.raw("iface")
            val iface = if (ifaceRaw is String) ifaceRaw.trim() else ""
            val rx = value.strictU64("rx", 0L) ?: return null
            val tx = value.strictU64("tx", 0L) ?: return null
            if (rx + tx == 0L) return null
            return TrafficFact(app, network, iface, rx, tx)
        }

        fun cleanEntries(raw: JSONArray?): List<TrafficFact> {
            if (raw == null) return emptyList()
            val merged = HashMap<Triple<String, String, String>, TrafficFact>()
            for (index in 0 until raw.length()) {
                val item = raw.opt(index)
                if (item !is JSONObject) continue
                val fact = parseFact(item) ?: continue
                val key = Triple(fact.app, fact.network, fact.iface)
                val existing = merged[key]
                merged[key] = if (existing == null) {
                    fact
                } else {
                    TrafficFact(fact.app, fact.network, fact.iface, existing.rx + fact.rx, existing.tx + fact.tx)
                }
            }
            return merged.values.sortedWith(
                compareBy<TrafficFact> { it.app }.thenBy { it.network }.thenBy { it.iface }
            )
        }

        fun cleanBuckets(raw: JSONObject?, hour: Boolean): List<TrafficBucket> {
            if (raw == null) return emptyList()
            val out = ArrayList<TrafficBucket>()
            for (key in raw.keysList()) {
                if (!(if (hour) validHourKey(key) else validDayKey(key))) continue
                val entries = raw.arr(key)
                val facts = cleanEntries(entries)
                if (facts.isNotEmpty()) out.add(TrafficBucket(key, facts))
            }
            out.sortBy { it.key }
            return out
        }

        fun parse(doc: JSONObject): TrafficStore {
            for (field in listOf("hours", "days")) {
                if (doc.has(field) && doc.raw(field) !is JSONObject) {
                    return TrafficStore(error = "traffic.json : « $field » n'est pas un objet")
                }
            }
            val hours = cleanBuckets(doc.obj("hours"), true)
            val days = cleanBuckets(doc.obj("days"), false)
            return TrafficStore(hours, days, "")
        }

        fun read(store: ContractStore): TrafficStore {
            if (!store.trafficFile.exists()) return TrafficStore()
            return when (val loaded = store.readContract(store.trafficFile, KIND)) {
                is ReadResult.Err -> TrafficStore(error = loaded.message)
                is ReadResult.Ok -> parse(loaded.value)
            }
        }
    }
}

class TrafficModel {
    val hours = TreeMap<String, MutableMap<Triple<String, String, String>, TrafficFact>>()
    val days = TreeMap<String, MutableMap<Triple<String, String, String>, TrafficFact>>()

    /** Texte JSON déjà encodé de chaque seau, invalidé au seau modifié seulement. */
    private val encodedHours = HashMap<String, String>()
    private val encodedDays = HashMap<String, String>()

    /** Incrémenté à chaque mutation, pour ne recalculer les dérivés que si besoin. */
    internal var revision: Long = 0L
        private set

    fun load(from: TrafficStore) {
        hours.clear()
        days.clear()
        encodedHours.clear()
        encodedDays.clear()
        for (bucket in from.hours) {
            val target = HashMap<Triple<String, String, String>, TrafficFact>()
            for (fact in bucket.facts) target[Triple(fact.app, fact.network, fact.iface)] = fact
            hours[bucket.key] = target
        }
        for (bucket in from.days) {
            val target = HashMap<Triple<String, String, String>, TrafficFact>()
            for (fact in bucket.facts) target[Triple(fact.app, fact.network, fact.iface)] = fact
            days[bucket.key] = target
        }
        revision++
    }

    fun add(app: String, network: String, iface: String, rx: Long, tx: Long, momentMs: Long) {
        if (rx < 0 || tx < 0 || rx + tx == 0L) return
        val cleanApp = app.trim().ifEmpty { TrafficStore.APP_OTHER }
        val cleanNetwork = network.trim().ifEmpty { TrafficStore.NET_OFF_WIFI }
        val cleanIface = iface.trim()
        val dayKey = CalendarUtil.localDay(momentMs)
        val hourKey = CalendarUtil.hourKey(dayKey, CalendarUtil.localHour(momentMs))
        val key = Triple(cleanApp, cleanNetwork, cleanIface)
        for ((bucketKey, target) in listOf(Pair(hourKey, hours), Pair(dayKey, days))) {
            val bucket = target.getOrPut(bucketKey) { HashMap() }
            val existing = bucket[key]
            bucket[key] = if (existing == null) {
                TrafficFact(cleanApp, cleanNetwork, cleanIface, rx, tx)
            } else {
                TrafficFact(cleanApp, cleanNetwork, cleanIface, existing.rx + rx, existing.tx + tx)
            }
        }
        encodedHours.remove(hourKey)
        encodedDays.remove(dayKey)
        revision++
    }

    /**
     * Remplace les jours couverts (et leurs heures) par des faits issus des
     * buckets `NetworkStats`. Les jours hors fenêtre restent intacts, ainsi que
     * les faits dont le réseau figure dans [preserveNetworks] : les buckets ne
     * couvrant que Wi-Fi et mobile, les faits « Hors Wi-Fi » mesurés depuis les
     * compteurs d'interface ne doivent pas être effacés.
     */
    fun replaceDays(
        coveredDays: Set<String>,
        dayFacts: Map<String, List<TrafficFact>>,
        hourFacts: Map<String, List<TrafficFact>>,
        preserveNetworks: Set<String> = emptySet(),
    ) {
        var changed = false
        for (day in coveredDays) {
            if (days[day] != null) {
                val kept = keepNetworks(days.remove(day)!!, preserveNetworks)
                if (kept.isEmpty()) {
                    encodedDays.remove(day)
                } else {
                    days[day] = kept
                    encodedDays.remove(day)
                }
                changed = true
            }
            val prefix = "$day" + "T"
            val oldHours = hours.keys.filter { it.startsWith(prefix) }
            for (key in oldHours) {
                val previous = hours[key] ?: continue
                val kept = keepNetworks(previous, preserveNetworks)
                if (kept.isEmpty()) {
                    hours.remove(key)
                } else {
                    hours[key] = kept
                }
                encodedHours.remove(key)
                changed = true
            }
        }
        for ((day, facts) in dayFacts) {
            if (day !in coveredDays) continue
            val target = HashMap<Triple<String, String, String>, TrafficFact>()
            for (fact in facts) mergeFact(target, fact)
            if (target.isNotEmpty()) {
                val bucket = days.getOrPut(day) { HashMap() }
                for ((key, fact) in target.entries.toList()) mergeFact(bucket, fact)
                encodedDays.remove(day)
                changed = true
            }
        }
        for ((hourKey, facts) in hourFacts) {
            if (hourKey.substringBefore('T') !in coveredDays) continue
            val target = HashMap<Triple<String, String, String>, TrafficFact>()
            for (fact in facts) mergeFact(target, fact)
            if (target.isNotEmpty()) {
                val bucket = hours.getOrPut(hourKey) { HashMap() }
                for ((key, fact) in target.entries.toList()) mergeFact(bucket, fact)
                encodedHours.remove(hourKey)
                changed = true
            }
        }
        if (changed) revision++
    }

    private fun keepNetworks(
        facts: MutableMap<Triple<String, String, String>, TrafficFact>,
        preserveNetworks: Set<String>,
    ): HashMap<Triple<String, String, String>, TrafficFact> {
        val out = HashMap<Triple<String, String, String>, TrafficFact>()
        for ((key, fact) in facts) {
            if (fact.network in preserveNetworks) out[key] = fact
        }
        return out
    }

    private fun mergeFact(
        target: MutableMap<Triple<String, String, String>, TrafficFact>,
        fact: TrafficFact,
    ) {
        if (fact.rx <= 0L && fact.tx <= 0L) return
        val key = Triple(fact.app, fact.network, fact.iface)
        val existing = target[key]
        target[key] = if (existing == null) {
            fact
        } else {
            TrafficFact(fact.app, fact.network, fact.iface, existing.rx + fact.rx, existing.tx + fact.tx)
        }
    }

    fun prune(today: String) {
        val base = CalendarUtil.parseDay(today) ?: return
        val cutoff = CalendarUtil.formatDay(base - (TrafficStore.KEEP_DAYS - 1).toLong())
        val oldHours = hours.keys.filter { it.length >= 10 && it.substring(0, 10) < cutoff }
        for (key in oldHours) {
            hours.remove(key)
            encodedHours.remove(key)
        }
        val oldDays = days.keys.filter { it < cutoff }
        for (key in oldDays) {
            days.remove(key)
            encodedDays.remove(key)
        }
        if (oldHours.isNotEmpty() || oldDays.isNotEmpty()) revision++
    }

    fun toStore(): TrafficStore {
        // L'ordre des faits n'est jamais utilisé par les agrégats ; `toJsonText`
        // trie explicitement à l'écriture. Trier ici coûtait l'essentiel du snapshot.
        val hourBuckets = hours.entries.map { (key, cells) ->
            TrafficBucket(key, cells.values.toList())
        }
        val dayBuckets = days.entries.map { (key, cells) ->
            TrafficBucket(key, cells.values.toList())
        }
        return TrafficStore(hourBuckets, dayBuckets, "")
    }

    /** Texte JSON d'un seau, trié comme `bucketToJson`, calculé une seule fois par seau. */
    private fun bucketJsonText(cells: Map<Triple<String, String, String>, TrafficFact>): String {
        val facts = cells.values.sortedWith(
            compareBy<TrafficFact> { it.app }.thenBy { it.network }.thenBy { it.iface }
        )
        val out = StringBuilder(2 + facts.size * 96)
        out.append('[')
        for ((index, fact) in facts.withIndex()) {
            if (index > 0) out.append(',')
            out.append("{\"app\":").append(JSONObject.quote(fact.app))
                .append(",\"network\":").append(JSONObject.quote(fact.network))
                .append(",\"iface\":").append(JSONObject.quote(fact.iface))
                .append(",\"rx\":").append(fact.rx)
                .append(",\"tx\":").append(fact.tx)
                .append('}')
        }
        out.append(']')
        return out.toString()
    }

    private fun cachedBucketText(
        cache: HashMap<String, String>,
        key: String,
        cells: MutableMap<Triple<String, String, String>, TrafficFact>,
    ): String = cache.getOrPut(key) { bucketJsonText(cells) }

    /**
     * Document complet en texte compact, sans reconstruire les seaux inchangés :
     * seuls les seaux mutés depuis la dernière écriture sont réencodés.
     */
    fun toJsonText(today: String): String {
        prune(today)
        val out = StringBuilder(256 + encodedHours.size * 512 + encodedDays.size * 512)
        out.append("{\"version\":1,\"kind\":").append(JSONObject.quote(TrafficStore.KIND))
            .append(",\"ts\":").append(JSONObject.quote(Formatters.nowIso()))
            .append(",\"retention_days\":").append(TrafficStore.KEEP_DAYS)
        for ((name, buckets, cache) in listOf(
            Triple("hours", hours, encodedHours),
            Triple("days", days, encodedDays),
        )) {
            out.append(",\"").append(name).append("\":{")
            var first = true
            for ((key, cells) in buckets) {
                if (!first) out.append(',')
                first = false
                out.append(JSONObject.quote(key)).append(':')
                    .append(cachedBucketText(cache, key, cells))
            }
            out.append('}')
        }
        out.append('}')
        return out.toString()
    }

    fun toJsonObject(today: String): JSONObject = JSONObject(toJsonText(today))
}
