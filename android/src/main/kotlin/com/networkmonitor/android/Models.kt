package com.networkmonitor.android

import org.json.JSONArray
import org.json.JSONObject

data class Bucket(val label: String, val rx: Long, val tx: Long) {
    fun toJson(): JSONObject = JSONObject()
        .put("label", label)
        .put("rx", rx)
        .put("tx", tx)
}

data class AppUse(
    var name: String,
    var rx: Long,
    var tx: Long,
    var icon: String? = null,
    var liveBps: Double? = null,
) {
    fun toJson(): JSONObject = JSONObject().apply {
        put("name", name)
        put("rx", rx)
        put("tx", tx)
        if (icon != null) put("icon", icon) else put("icon", JSONObject.NULL)
        if (liveBps != null) put("live_bps", liveBps) else put("live_bps", JSONObject.NULL)
    }
}

data class DayUse(val day: String, val label: String, val rx: Long, val tx: Long) {
    fun toJson(): JSONObject = JSONObject()
        .put("day", day)
        .put("label", label)
        .put("rx", rx)
        .put("tx", tx)
}

data class AlertItem(val time: String, val kind: String, val detail: String) {
    fun toJson(): JSONObject = JSONObject()
        .put("time", time)
        .put("kind", kind)
        .put("detail", detail)
}

data class Link(val name: String, val state: String) {
    fun toJson(): JSONObject = JSONObject().put("name", name).put("state", state)
}

internal fun bucketsJson(buckets: List<Bucket>): JSONArray {
    val array = JSONArray()
    for (bucket in buckets) array.put(bucket.toJson())
    return array
}

internal fun appsJson(apps: List<AppUse>): JSONArray {
    val array = JSONArray()
    for (app in apps) array.put(app.toJson())
    return array
}

internal fun daysJson(days: List<DayUse>): JSONArray {
    val array = JSONArray()
    for (day in days) array.put(day.toJson())
    return array
}

internal fun alertsJson(alerts: List<AlertItem>): JSONArray {
    val array = JSONArray()
    for (alert in alerts) array.put(alert.toJson())
    return array
}

internal fun linksJson(links: List<Link>): JSONArray {
    val array = JSONArray()
    for (link in links) array.put(link.toJson())
    return array
}
