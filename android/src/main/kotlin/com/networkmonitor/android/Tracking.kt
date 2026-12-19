package com.networkmonitor.android

import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale

object Tracking {
    const val KIND = "tracking"

    private fun sortKey(name: String): String = name.lowercase(Locale.ROOT)

    fun excludedFromConfig(config: JSONObject): List<String> {
        val tracking = config.obj("tracking") ?: JSONObject()
        val list = tracking.arr("excluded_apps") ?: return emptyList()
        val out = LinkedHashSet<String>()
        for (item in list.strings()) {
            val trimmed = item.trim()
            if (trimmed.isNotEmpty()) out.add(trimmed)
        }
        return out.toList()
    }

    fun validateExcluded(payload: JSONObject): Pair<List<String>, List<String>> {
        val source: Any? = if (payload.has("excluded_apps")) payload.raw("excluded_apps") else payload
        val array = source as? JSONArray
            ?: return Pair(emptyList(), listOf("excluded_apps doit être une liste"))
        val clean = ArrayList<String>()
        val errors = ArrayList<String>()
        for (index in 0 until array.length()) {
            val item = array.opt(index)
            if (item !is String || item.trim().isEmpty()) {
                errors.add("excluded_apps contient un nom vide")
                continue
            }
            val name = item.trim()
            if (name !in clean) clean.add(name)
        }
        return Pair(clean, errors)
    }

    fun trackingDoc(store: ContractStore, config: JSONObject, today: String): JSONObject {
        val excluded = excludedFromConfig(config).distinct().sortedBy { sortKey(it) }
        val excludedSet = excluded.toSet()
        val known = store.loadKnownApps()
        val names = LinkedHashSet<String>()
        names.addAll(known.keysList())
        names.addAll(excluded)
        val sortedNames = names.sortedBy { sortKey(it) }
        val apps = JSONArray()
        var tracked = 0
        var hidden = 0
        for (name in sortedNames) {
            val isTracked = name !in excludedSet
            if (isTracked) tracked += 1 else hidden += 1
            val knownEntry = known.obj(name)
            val firstSeen = knownEntry?.str("first_seen") ?: ""
            apps.put(JSONObject()
                .put("name", name)
                .put("first_seen", firstSeen)
                .put("tracked", isTracked))
        }
        return JSONObject()
            .put("version", 1)
            .put("kind", KIND)
            .put("ts", Formatters.nowIso())
            .put("apps", apps)
            .put("excluded", jsonArrayOfStrings(excluded))
            .put("total", sortedNames.size)
            .put("tracked", tracked)
            .put("hidden", hidden)
    }

    fun publish(store: ContractStore, config: JSONObject, today: String): JSONObject {
        val doc = trackingDoc(store, config, today)
        store.atomicWrite(store.trackingFile, doc)
        return doc
    }

    fun viewFromDoc(doc: JSONObject): JSONObject {
        val excluded = doc.arr("excluded")?.strings() ?: emptyList()
        val apps = doc.arr("apps")?.objects() ?: emptyList()
        val viewApps = JSONArray()
        var tracked = 0
        for (item in apps) {
            val name = item.raw("name") as? String
            if (name == null) continue
            val isTracked = if (item.has("tracked")) item.bool("tracked", true) else true
            if (isTracked) tracked += 1
            viewApps.put(JSONObject().put("name", name).put("tracked", isTracked))
        }
        val total = viewApps.length()
        return JSONObject()
            .put("apps", viewApps)
            .put("excluded", jsonArrayOfStrings(excluded))
            .put("total", total)
            .put("tracked", tracked)
            .put("hidden", maxOf(total - tracked, 0))
            .put("error", "")
    }

    fun defaultView(error: String = ""): JSONObject = JSONObject()
        .put("apps", JSONArray())
        .put("excluded", JSONArray())
        .put("total", 0)
        .put("tracked", 0)
        .put("hidden", 0)
        .put("error", error)

    fun read(store: ContractStore): JSONObject {
        return when (val loaded = store.readContract(store.trackingFile, KIND)) {
            is ReadResult.Err -> defaultView(loaded.message)
            is ReadResult.Ok -> viewFromDoc(loaded.value)
        }
    }
}
