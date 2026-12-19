package com.networkmonitor.android

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import org.json.JSONArray
import org.json.JSONObject

data class AlertEvent(
    val day: String,
    val timeHm: String,
    val timeMd: String,
    val type: String,
    val downBps: Long,
    val upBps: Long,
    val thresholdMbS: Double,
    val app: String,
    val bytes: Long,
) {
    fun label(): String = when (type) {
        "spike" -> "Pic de trafic"
        "new_app" -> "Nouvelle application"
        else -> type
    }

    fun detail(recent: Boolean): String = when (type) {
        "spike" -> {
            val base = "↓ ${Formatters.fmtBytes(downBps)}/s · ↑ ${Formatters.fmtBytes(upBps)}/s"
            if (recent) "$base (seuil ${Formatters.fmtNumber(thresholdMbS)} Mo/s)" else base
        }
        else -> "$app · ${Formatters.fmtBytes(bytes)}"
    }

    fun toAlert(recent: Boolean): AlertItem = AlertItem(
        time = if (recent) timeMd else timeHm,
        kind = label(),
        detail = detail(recent),
    )
}

object Alerts {
    const val CHANNEL_ID = "network-monitor"
    const val CHANNEL_NAME = "Network Monitor"
    private const val NOTIFICATION_ID = 1001

    fun settingsFromConfig(config: JSONObject): JSONObject {
        val alerts = config.obj("alerts") ?: JSONObject()
        return JSONObject()
            .put("enabled", alerts.bool("enabled", true))
            .put("spike_mb_per_s", alerts.f64("spike_mb_per_s", 3.0))
            .put("spike_samples", alerts.i64("spike_samples", 2L))
            .put("cooldown_s", alerts.i64("cooldown_s", 300L))
            .put("notify_new_apps", alerts.bool("notify_new_apps", true))
            .put("min_app_bytes", alerts.i64("min_app_bytes", 4096L))
    }

    fun readSettingsJson(store: ContractStore): JSONObject {
        if (!store.configFile.exists()) {
            return JSONObject().put("error", "${store.configFile.absolutePath} illisible : fichier absent")
        }
        val raw = try {
            JSONObject(store.readText(store.configFile))
        } catch (error: Exception) {
            return JSONObject().put("error", "config.json invalide : ${error.message ?: "JSON invalide"}")
        }
        return settingsFromConfig(raw)
    }

    fun validate(payload: JSONObject): Pair<JSONObject?, List<String>> {
        val source = payload.obj("alerts") ?: payload
        val errors = ArrayList<String>()
        val clean = JSONObject()
        val limits = listOf(
            Triple("spike_mb_per_s", "0.1 à 1000.0", Pair(0.1, 1000.0)),
            Triple("spike_samples", "1 à 30", Pair(1.0, 30.0)),
            Triple("cooldown_s", "60 à 86400", Pair(60.0, 86400.0)),
            Triple("min_app_bytes", "1 à 10485760", Pair(1.0, 10485760.0)),
        )
        for ((key, boundsLabel, bounds) in limits) {
            if (!source.has(key)) {
                errors.add("$key manquant")
                continue
            }
            val value = anyToDouble(source.raw(key))
            if (value == null) {
                errors.add("$key n'est pas un nombre")
                continue
            }
            if (key == "spike_mb_per_s") {
                if (value < bounds.first || value > bounds.second) {
                    errors.add("$key hors bornes ($boundsLabel)")
                    continue
                }
                val rounded = Math.round(value * 100.0) / 100.0
                clean.put(key, rounded)
            } else {
                val asLong = value.toLong()
                if (asLong.toDouble() < bounds.first || asLong.toDouble() > bounds.second) {
                    errors.add("$key hors bornes ($boundsLabel)")
                    continue
                }
                clean.put(key, asLong)
            }
        }
        for (key in listOf("enabled", "notify_new_apps")) {
            if (!source.has(key)) {
                errors.add("$key manquant")
            } else {
                clean.put(key, source.bool(key, false))
            }
        }
        return Pair(clean, errors)
    }

    fun serviceState(): JSONObject = JSONObject()
        .put("active", "actif")
        .put("enabled", "activé")
        .put("ok", true)
        .put("error", "")

    fun saveSettings(store: ContractStore, payload: JSONObject): JSONObject {
        val (clean, errors) = validate(payload)
        if (errors.isNotEmpty() || clean == null) {
            return JSONObject()
                .put("ok", false)
                .put("errors", jsonArrayOfStrings(errors))
                .put("service", serviceState())
        }
        val config = store.loadConfig()
        val before = config.obj("alerts")?.copyObject() ?: JSONObject()
        val merged = before.copyObject()
        for (key in clean.keysList()) merged.put(key, clean.opt(key))
        config.put("alerts", merged)
        try {
            store.saveConfig(config)
        } catch (error: Exception) {
            return JSONObject()
                .put("ok", false)
                .put("errors", jsonArrayOfStrings(listOf("écriture impossible : ${error.message}")))
                .put("service", serviceState())
        }
        // Sur Android le collecteur est embarqué : le « redémarrage » réussit toujours.
        return JSONObject()
            .put("ok", true)
            .put("errors", JSONArray())
            .put("saved", clean)
            .put("service", serviceState())
    }

    private fun canNotify(context: Context): Boolean {
        if (Build.VERSION.SDK_INT >= 33) {
            return context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) ==
                PackageManager.PERMISSION_GRANTED
        }
        return true
    }

    private fun postNotification(context: Context, title: String, body: String): Boolean {
        if (!canNotify(context)) return false
        val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return false
        if (Build.VERSION.SDK_INT >= 26) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                CHANNEL_NAME,
                NotificationManager.IMPORTANCE_DEFAULT,
            )
            channel.description = "Alertes de trafic de Network Monitor"
            manager.createNotificationChannel(channel)
        }
        val builder = if (Build.VERSION.SDK_INT >= 26) {
            Notification.Builder(context, CHANNEL_ID)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(context)
        }
        val notification = builder
            .setSmallIcon(android.R.drawable.stat_notify_sync)
            .setContentTitle(title)
            .setContentText(body)
            .setAutoCancel(true)
            .build()
        manager.notify(NOTIFICATION_ID, notification)
        return true
    }

    fun notifyBestEffort(context: Context, title: String, body: String) {
        try {
            postNotification(context, title, body)
        } catch (_: Exception) {
        }
    }

    fun testNotification(context: Context): JSONObject {
        return try {
            if (!canNotify(context)) {
                JSONObject().put("ok", false).put("error", "permission de notification refusée")
            } else if (postNotification(context, "Network Monitor", "Les notifications fonctionnent.")) {
                JSONObject().put("ok", true).put("error", "")
            } else {
                JSONObject().put("ok", false).put("error", "notification impossible")
            }
        } catch (error: Exception) {
            JSONObject().put("ok", false).put("error", error.message ?: "notification impossible")
        }
    }

    fun clearEvents(store: ContractStore): JSONObject {
        return try {
            store.atomicWriteText(store.eventsFile, "")
            JSONObject().put("ok", true).put("error", "")
        } catch (error: Exception) {
            JSONObject().put("ok", false).put("error", "vidage impossible : ${error.message}")
        }
    }

    fun parseEvents(store: ContractStore): List<AlertEvent> {
        val out = ArrayList<AlertEvent>()
        for (value in store.readEvents()) {
            val ts = value.str("ts")
            val type = value.str("type")
            if (ts.isEmpty() || type.isEmpty()) continue
            val day = if (ts.length >= 10) ts.substring(0, 10) else ts
            val timeHm = if (ts.length >= 16) ts.substring(11, 16) else ""
            val timeMd = if (ts.length >= 16) ts.substring(8, 10) + "/" + timeHm else ts
            val event = when (type) {
                "spike" -> AlertEvent(
                    day = day,
                    timeHm = timeHm,
                    timeMd = timeMd,
                    type = type,
                    downBps = value.u64("down_bps"),
                    upBps = value.u64("up_bps"),
                    thresholdMbS = value.f64("threshold_mb_s", 0.0),
                    app = "",
                    bytes = 0L,
                )
                "new_app" -> AlertEvent(
                    day = day,
                    timeHm = timeHm,
                    timeMd = timeMd,
                    type = type,
                    downBps = 0L,
                    upBps = 0L,
                    thresholdMbS = 0.0,
                    app = value.str("app", "?"),
                    bytes = value.u64("bytes"),
                )
                else -> continue
            }
            out.add(event)
        }
        return out
    }

    fun alertCount(events: List<AlertEvent>, day: String): Int {
        if (day.length != 10) return 0
        return events.count { it.day == day }
    }

    fun alertsFor(events: List<AlertEvent>, day: String): List<AlertItem> =
        events.filter { it.day == day }.map { it.toAlert(false) }.reversed()

    fun recentAlerts(events: List<AlertEvent>, limit: Int): List<AlertItem> =
        events.reversed().map { it.toAlert(true) }.take(limit)
}
