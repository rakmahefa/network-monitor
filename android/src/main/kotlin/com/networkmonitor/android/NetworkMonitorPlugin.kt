package com.networkmonitor.android

import android.app.Activity
import org.json.JSONObject

/**
 * Point d'entrée JNI du module Android.
 *
 * Les noms de méthodes correspondent exactement à ceux générés par
 * `#[manganis::ffi("../android")] extern "Kotlin"` : `snapshotJson`,
 * `readSettingsJson`, `executeActionJson`, `readIconJson`.
 */
class NetworkMonitorPlugin(activity: Activity) {
    private val activity = activity
    private val context = activity.applicationContext
    private val store = MonitorRuntime.store(context)
    private val collector = MonitorRuntime.collector(context)
    private var snapshots = 0

    init {
        Permissions.activity = activity
        NetworkMonitorLog.info("plugin: NetworkMonitorPlugin créé")
    }

    @Synchronized
    fun snapshotJson(viewJson: String): String {
        snapshots += 1
        if (snapshots == 1) NetworkMonitorLog.info("plugin: premier appel snapshotJson")
        return try {
            val view = parseView(viewJson)
            collector.collect(view)
        } catch (error: Throwable) {
            NetworkMonitorLog.error("plugin: snapshotJson en échec", error)
            val fallback = ViewState()
            try {
                collector.collect(fallback)
            } catch (inner: Throwable) {
                NetworkMonitorLog.error("plugin: snapshotJson secours en échec", inner)
                JSONObject()
                    .put("data_problem", "collecte Android indisponible : ${inner.message ?: inner.javaClass.simpleName}")
                    .put("apps_stale", true)
                    .toString()
            }
        }
    }

    @Synchronized
    fun readSettingsJson(): String {
        return try {
            Alerts.readSettingsJson(store).toString()
        } catch (error: Throwable) {
            NetworkMonitorLog.error("plugin: readSettingsJson en échec", error)
            JSONObject().put("error", "config.json invalide : ${error.message}").toString()
        }
    }

    @Synchronized
    fun executeActionJson(argsJson: String): String {
        val result = try {
            AndroidActions.execute(context, store, argsJson)
        } catch (error: Throwable) {
            NetworkMonitorLog.error("plugin: executeActionJson en échec", error)
            JSONObject()
                .put("ok", false)
                .put("message", error.message ?: error.javaClass.simpleName)
                .put("errors", jsonArrayOfStrings(listOf(error.message ?: error.javaClass.simpleName)))
        }
        return try {
            val ok = result.bool("ok", false)
            result.put("ok", ok)
            result.put("message", AndroidActions.message(result, ok))
            result.toString()
        } catch (_: Throwable) {
            JSONObject()
                .put("ok", false)
                .put("message", "échec de l'action")
                .toString()
        }
    }

    @Synchronized
    fun takeOpenTargetJson(): String {
        return try {
            JSONObject().put("open", OpenTarget.take()).toString()
        } catch (_: Throwable) {
            JSONObject().put("open", "").toString()
        }
    }

    @Synchronized
    fun readIconJson(name: String): String {
        return try {
            collector.readIcon(name)
        } catch (_: Throwable) {
            JSONObject().put("icon", "").toString()
        }
    }

    private fun parseView(viewJson: String): ViewState {
        val text = viewJson.trim()
        if (text.isEmpty()) return ViewState()
        val obj = try {
            JSONObject(text)
        } catch (_: Throwable) {
            return ViewState()
        }
        val selectedBin = when (val raw = obj.raw("selected_bin")) {
            null -> null
            is Number -> raw.toInt()
            is String -> raw.toIntOrNull()
            else -> null
        }?.takeIf { it in 0..11 }
        val iface = obj.str("iface").trim().ifEmpty { null }
        val ssid = obj.str("ssid").trim().ifEmpty { null }
        val autoNetwork = when (val raw = obj.raw("auto_network")) {
            null -> true
            is Boolean -> raw
            is String -> raw.trim().lowercase() != "false"
            is Number -> raw.toInt() != 0
            else -> true
        }
        return ViewState(
            dayOffset = obj.i64("day_offset", 0L),
            iface = iface,
            ssid = ssid,
            autoNetwork = autoNetwork,
            appsPeriod = obj.i64("apps_period", 1L),
            selectedBin = selectedBin,
            page = obj.str("page"),
        )
    }
}
