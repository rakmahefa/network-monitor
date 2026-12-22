package com.networkmonitor.android

import org.json.JSONObject
import kotlin.math.max

data class QuotaBounds(val start: String, val end: String, val label: String, val period: String)

object Quota {
    const val KIND = "quota"
    const val MIN_BYTES = 1_048_576L
    const val MAX_BYTES = 54_975_581_388_800L
    const val DEFAULT_BYTES = 107_374_182_400L
    val PERIODS = listOf("day", "week", "month", "custom")

    fun defaultSettings(): JSONObject = JSONObject()
        .put("enabled", false)
        .put("bytes", DEFAULT_BYTES)
        .put("period", "month")
        .put("start", "")
        .put("end", "")
        .put("interface", "")

    fun settingsFromConfig(config: JSONObject): JSONObject {
        val quota = config.obj("quota") ?: JSONObject()
        return defaultSettings().let { defaults ->
            val out = JSONObject()
            for (key in defaults.keysList()) {
                out.put(key, if (quota.has(key)) quota.opt(key) else defaults.opt(key))
            }
            out
        }
    }

    private fun text(value: Any?): String = when (value) {
        null, JSONObject.NULL -> ""
        is String -> value
        else -> value.toString()
    }

    fun validate(payload: JSONObject): Pair<JSONObject?, List<String>> {
        val source = if (payload.obj("quota") != null) payload.obj("quota")!! else payload
        val errors = ArrayList<String>()
        val clean = JSONObject()

        if (!source.has("enabled")) {
            errors.add("enabled manquant")
        } else {
            clean.put("enabled", source.bool("enabled", false))
        }

        val bytesValue = source.raw("bytes")
        var limit = -1L
        if (bytesValue != null) {
            val asDouble = anyToDouble(bytesValue)
            if (asDouble != null && asDouble.isFinite()) {
                limit = asDouble.toLong()
            }
        } else {
            limit = 0L
        }
        if (limit < MIN_BYTES || limit > MAX_BYTES) {
            errors.add("bytes hors bornes ($MIN_BYTES à $MAX_BYTES)")
        } else {
            clean.put("bytes", limit)
        }

        val period = if (!source.has("period")) "month" else text(source.raw("period"))
        if (period !in PERIODS) {
            errors.add("period inconnu (${PERIODS.joinToString(", ")})")
        } else {
            clean.put("period", period)
        }

        var start = text(source.raw("start"))
        var end = text(source.raw("end"))
        if (period == "custom") {
            val startDay = CalendarUtil.parseDay(start)
            val endDay = CalendarUtil.parseDay(end)
            if (startDay == null) errors.add("start doit être une date AAAA-MM-JJ")
            if (endDay == null) errors.add("end doit être une date AAAA-MM-JJ")
            if (startDay != null && endDay != null && endDay < startDay) {
                errors.add("end doit être après start")
            }
        } else if (period in PERIODS) {
            start = ""
            end = ""
        }
        clean.put("start", start)
        clean.put("end", end)

        val ifaceRaw = source.raw("interface")
        if (ifaceRaw != null && ifaceRaw !is String) {
            errors.add("interface doit être un nom")
        } else {
            clean.put("interface", (ifaceRaw as? String ?: "").trim())
        }
        return Pair(clean, errors)
    }

    fun periodBounds(settings: JSONObject, today: String): QuotaBounds {
        val rawPeriod = settings.str("period", "month")
        val period = if (rawPeriod in PERIODS) rawPeriod else "month"
        val todayDays = CalendarUtil.parseDay(today) ?: 0L
        val (year, month, date) = CalendarUtil.civilFromDays(todayDays)
        return when (period) {
            "day" -> QuotaBounds(today, today, "aujourd'hui", period)
            "week" -> {
                val weekday = CalendarUtil.weekdayMonday0(today)
                val start = CalendarUtil.formatDay(todayDays - weekday.toLong())
                val end = CalendarUtil.formatDay(todayDays - weekday.toLong() + 6L)
                val endDate = CalendarUtil.civilFromDays(todayDays - weekday.toLong() + 6L)
                val label = String.format(
                    java.util.Locale.US,
                    "semaine jusqu'au %02d/%02d/%04d",
                    endDate.third, endDate.second, endDate.first,
                )
                QuotaBounds(start, end, label, period)
            }
            "custom" -> {
                val startDay = CalendarUtil.parseDay(settings.str("start"))
                val endDay = CalendarUtil.parseDay(settings.str("end"))
                val start = if (startDay != null && endDay != null && endDay >= startDay) {
                    CalendarUtil.formatDay(startDay)
                } else today
                val end = if (startDay != null && endDay != null && endDay >= startDay) {
                    CalendarUtil.formatDay(endDay)
                } else today
                val endCivil = CalendarUtil.civilFromDays(CalendarUtil.parseDay(end) ?: todayDays)
                val label = String.format(
                    java.util.Locale.US,
                    "jusqu'au %02d/%02d/%04d",
                    endCivil.third, endCivil.second, endCivil.first,
                )
                QuotaBounds(start, end, label, period)
            }
            else -> {
                val lastDay = CalendarUtil.daysInMonth(year.toInt(), month.toInt())
                val start = CalendarUtil.formatDay(todayDays - date + 1L)
                val endDays = todayDays - date + lastDay.toLong()
                val end = CalendarUtil.formatDay(endDays)
                val label = String.format(
                    java.util.Locale.US,
                    "mois jusqu'au %02d/%02d/%04d",
                    lastDay, month.toInt(), year.toInt(),
                )
                QuotaBounds(start, end, label, "month")
            }
        }
    }

    fun compute(
        store: TrafficStore,
        settings: JSONObject,
        today: String,
        excludedInterfaces: Set<String> = emptySet(),
    ): JSONObject {
        val bounds = periodBounds(settings, today)
        val bytesLimit = max(toLong(settings.raw("bytes")), 0L)
        val enabled = settings.bool("enabled", false)
        val interfaceName = settings.str("interface")
        var consumed = 0L
        var error = ""
        if (enabled) {
            if (store.error.isNotEmpty()) {
                error = store.error
            } else {
                for (bucket in store.days) {
                    if (bucket.key < bounds.start || bucket.key > bounds.end) continue
                    for (fact in bucket.facts) {
                        if (fact.iface in excludedInterfaces) continue
                        if (interfaceName.isNotEmpty() && fact.iface != interfaceName) continue
                        consumed += fact.rx + fact.tx
                    }
                }
            }
        }
        val startDays = CalendarUtil.parseDay(bounds.start) ?: 0L
        val endDays = CalendarUtil.parseDay(bounds.end) ?: 0L
        val todayDays = CalendarUtil.parseDay(today) ?: 0L
        val daysTotal = max(endDays - startDays + 1L, 1L)
        val daysLeft = if (endDays >= todayDays) endDays - todayDays + 1L else 0L
        val remaining = max(bytesLimit - consumed, 0L)
        val over = max(consumed - bytesLimit, 0L)
        val allowance = if (enabled && daysLeft > 0L) remaining / daysLeft else 0L
        return JSONObject()
            .put("version", 1)
            .put("kind", KIND)
            .put("ts", Formatters.nowIso())
            .put("enabled", enabled)
            .put("bytes", bytesLimit)
            .put("consumed", consumed)
            .put("remaining", remaining)
            .put("over", over)
            .put("period", bounds.period)
            .put("start", bounds.start)
            .put("end", bounds.end)
            .put("label", bounds.label)
            .put("days_total", daysTotal)
            .put("days_left", daysLeft)
            .put("daily_allowance", allowance)
            .put("interface", interfaceName)
            .put("error", error)
    }

    private fun toLong(value: Any?): Long {
        if (value == null || value == JSONObject.NULL) return 0L
        return when (value) {
            is Number -> value.toLong()
            is String -> value.trim().toDoubleOrNull()?.toLong() ?: 0L
            else -> 0L
        }
    }

    fun emptyDoc(error: String = ""): JSONObject = JSONObject()
        .put("enabled", false)
        .put("bytes", 0L)
        .put("consumed", 0L)
        .put("remaining", 0L)
        .put("over", 0L)
        .put("period", "")
        .put("start", "")
        .put("end", "")
        .put("label", "")
        .put("days_total", 0L)
        .put("days_left", 0L)
        .put("daily_allowance", 0L)
        .put("interface", "")
        .put("error", error)

    fun read(store: ContractStore): JSONObject {
        return when (val loaded = store.readContract(store.quotaFile, KIND)) {
            is ReadResult.Err -> emptyDoc(loaded.message)
            is ReadResult.Ok -> loaded.value
        }
    }

    fun publish(store: ContractStore, traffic: TrafficStore, config: JSONObject, today: String): JSONObject {
        val settings = settingsFromConfig(config)
        val doc = compute(traffic, settings, today, Sharing.activeInterfaces(store))
        try {
            store.atomicWriteCompact(store.quotaFile, doc)
        } catch (_: Exception) {
        }
        return doc
    }
}
