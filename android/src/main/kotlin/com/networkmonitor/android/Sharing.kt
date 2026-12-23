package com.networkmonitor.android

import org.json.JSONArray
import org.json.JSONObject
import java.util.TreeMap
import kotlin.math.max

/**
 * Partage Wi-Fi (point d'accès) : détection au mieux et volume du jour.
 *
 * Le trafic des appareils connectés au point d'accès est mesuré sur les
 * interfaces AP (`/proc/net/dev`), sans permission supplémentaire. Il reste
 * informatif : il est exclu du quota de données et du magasin `traffic.json`.
 */
object Sharing {
    const val KIND = "wifi-sharing"
    const val KEEP_DAYS = 90
    const val SAVE_MS = 30_000L
    const val DETECT_MS = 30_000L
    private val AP_PREFIXES = listOf("ap", "softap", "swlan", "uap", "wifi_ap")
    private val DAY_PATTERN = Regex("^\\d{4}-\\d{2}-\\d{2}$")

    fun looksLikeAp(name: String): Boolean {
        val lower = name.lowercase()
        if (lower.startsWith("p2p")) return false
        return AP_PREFIXES.any { lower.startsWith(it) }
    }

    /**
     * Interfaces de partage probables : nom d'AP connu, ou interface Wi-Fi
     * distincte du Wi-Fi connecté et du réseau actif, avec une adresse locale.
     */
    fun detect(
        counters: Map<String, Pair<Long, Long>>,
        state: NetworkState,
        withAddress: Set<String>,
        interfaceNames: Collection<String> = emptyList(),
        tethered: Set<String> = emptySet(),
    ): List<String> {
        val names = LinkedHashSet<String>()
        names.addAll(counters.keys)
        names.addAll(interfaceNames)
        names.addAll(tethered)
        val out = ArrayList<String>()
        for (name in names) {
            if (name == "lo" || name.lowercase().startsWith("p2p")) continue
            val ap = name in tethered || looksLikeAp(name)
            val nonDefaultWifi = NetworkUtil.isWifiName(name) &&
                name != state.wifiIface &&
                name != state.activeIface &&
                withAddress.contains(name)
            if (ap || nonDefaultWifi) out.add(name)
        }
        out.sort()
        return out
    }

    fun cleanDays(raw: JSONObject?): MutableMap<String, Pair<Long, Long>> {
        val out = TreeMap<String, Pair<Long, Long>>()
        if (raw == null) return out
        for (day in raw.keysList()) {
            if (!DAY_PATTERN.matches(day)) continue
            val entry = raw.obj(day) ?: continue
            val rx = max(entry.u64("rx"), 0L)
            val tx = max(entry.u64("tx"), 0L)
            if (rx + tx > 0L) out[day] = Pair(rx, tx)
        }
        return out
    }

    fun cleanNames(raw: JSONArray?): MutableList<String> {
        val out = ArrayList<String>()
        if (raw == null) return out
        for (index in 0 until raw.length()) {
            val name = raw.optString(index, "").trim()
            if (name.isNotEmpty() && !out.contains(name)) out.add(name)
        }
        out.sort()
        return out
    }

    fun prune(days: MutableMap<String, Pair<Long, Long>>, today: String) {
        val todayDays = CalendarUtil.parseDay(today) ?: return
        val cutoff = CalendarUtil.formatDay(todayDays - (KEEP_DAYS - 1).toLong())
        val iterator = days.keys.iterator()
        while (iterator.hasNext()) {
            if (iterator.next() < cutoff) iterator.remove()
        }
    }

    fun load(store: ContractStore): Pair<MutableMap<String, Pair<Long, Long>>, MutableList<String>> {
        if (!store.sharingFile.exists()) return Pair(TreeMap(), ArrayList())
        val doc = try {
            JSONObject(store.readText(store.sharingFile))
        } catch (_: Throwable) {
            return Pair(TreeMap(), ArrayList())
        }
        return loadFromDoc(doc)
    }

    fun loadFromDoc(doc: JSONObject): Pair<MutableMap<String, Pair<Long, Long>>, MutableList<String>> {
        val days = TreeMap<String, Pair<Long, Long>>()
        val known = ArrayList<String>()
        if (doc.i64("version", 0L) != 1L || doc.str("kind") != KIND) return Pair(days, known)
        days.putAll(cleanDays(doc.obj("days")))
        // `interfaces` est le dernier état actif : jamais fusionné dans `known`,
        // sinon une interface redevenue station resterait exclue à vie.
        known.addAll(cleanNames(doc.arr("known_interfaces")))
        return Pair(days, known)
    }

    /** Interfaces de partage déjà vues : traçabilité et affichage seulement. */
    fun knownInterfaces(store: ContractStore): Set<String> {
        return knownFromDoc(readSharingDoc(store))
    }

    fun knownFromDoc(doc: JSONObject?): Set<String> {
        if (doc == null) return emptySet()
        if (doc.i64("version", 0L) != 1L || doc.str("kind") != KIND) return emptySet()
        return cleanNames(doc.arr("known_interfaces")).toSet()
    }

    /** Interfaces AP actives : seules exclues du quota et des agrégats. */
    fun activeInterfaces(store: ContractStore): Set<String> {
        return activeFromDoc(readSharingDoc(store))
    }

    fun activeFromDoc(doc: JSONObject?): Set<String> {
        if (doc == null) return emptySet()
        if (doc.i64("version", 0L) != 1L || doc.str("kind") != KIND) return emptySet()
        return cleanNames(doc.arr("interfaces")).toSet()
    }

    private fun readSharingDoc(store: ContractStore): JSONObject? {
        if (!store.sharingFile.exists()) return null
        return try {
            JSONObject(store.readText(store.sharingFile))
        } catch (_: Throwable) {
            null
        }
    }

    fun buildDoc(
        today: String,
        active: List<String>,
        known: List<String>,
        days: Map<String, Pair<Long, Long>>,
        error: String = "",
    ): JSONObject {
        val sortedActive = active.distinct().sorted()
        val allKnown = LinkedHashSet<String>()
        allKnown.addAll(known)
        allKnown.addAll(sortedActive)
        val entry = days[today] ?: Pair(0L, 0L)
        val rx = max(entry.first, 0L)
        val tx = max(entry.second, 0L)
        val daysJson = JSONObject()
        for (day in days.keys.sorted()) {
            val value = days[day] ?: continue
            daysJson.put(
                day,
                JSONObject().put("rx", max(value.first, 0L)).put("tx", max(value.second, 0L)),
            )
        }
        val activeJson = JSONArray()
        for (name in sortedActive) activeJson.put(name)
        val knownJson = JSONArray()
        for (name in allKnown.sorted()) knownJson.put(name)
        return JSONObject()
            .put("version", 1)
            .put("kind", KIND)
            .put("ts", Formatters.nowIso())
            .put("active", sortedActive.isNotEmpty())
            .put("interface", sortedActive.firstOrNull() ?: "")
            .put("interfaces", activeJson)
            .put("known_interfaces", knownJson)
            .put("today", today)
            .put("today_rx", rx)
            .put("today_tx", tx)
            .put("today_total", rx + tx)
            .put("days", daysJson)
            .put("error", error)
    }

    fun viewFromDoc(doc: JSONObject, today: String): JSONObject {
        val sameDay = doc.str("today") == today
        val rx = if (sameDay) doc.u64("today_rx") else 0L
        val tx = if (sameDay) doc.u64("today_tx") else 0L
        val total = if (sameDay) doc.u64("today_total", rx + tx) else 0L
        return JSONObject()
            .put("active", doc.bool("active", false))
            .put("interface", doc.str("interface"))
            .put("interfaces", doc.arr("interfaces") ?: JSONArray())
            .put("today", doc.str("today"))
            .put("today_rx", rx)
            .put("today_tx", tx)
            .put("today_total", total)
            .put("error", doc.str("error"))
    }

    fun defaultView(): JSONObject = JSONObject()
        .put("active", false)
        .put("interface", "")
        .put("interfaces", JSONArray())
        .put("today", "")
        .put("today_rx", 0L)
        .put("today_tx", 0L)
        .put("today_total", 0L)
        .put("error", "")

    fun todayTotal(doc: JSONObject, today: String): Long {
        if (doc.str("today") != today) return 0L
        return doc.u64("today_total")
    }
}
