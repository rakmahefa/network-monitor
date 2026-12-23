package com.networkmonitor.android

import android.content.Context
import android.os.Build
import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale

/**
 * Exécuteur des actions de l'interface (mêmes commandes que le compagnon
 * Python : `alerts --save|--test|--clear`, `tracking --save`,
 * `quota --save`, `devices --write [--scan]`).
 *
 * Le résultat contient toujours `ok` et `message` en plus des champs du
 * compagnon (`errors`, `saved`, `doc`, `quota`…) quand ils s'appliquent.
 */
object AndroidActions {
    private fun nowDay(): String = CalendarUtil.localDay()

    private fun parseArgs(argsJson: String): List<String>? {
        val text = argsJson.trim()
        if (text.isEmpty()) return emptyList()
        return try {
            when (text.first()) {
                '[' -> JSONArray(text).strings()
                '{' -> {
                    val obj = JSONObject(text)
                    val direct = obj.arr("args")
                    when {
                        direct != null -> direct.strings()
                        obj.has("command") -> {
                            val out = ArrayList<String>()
                            out.add(obj.str("command"))
                            obj.arr("flags")?.strings()?.let { out.addAll(it) }
                            obj.arr("arguments")?.strings()?.let { out.addAll(it) }
                            out
                        }
                        else -> null
                    }
                }
                else -> null
            }
        } catch (_: Exception) {
            null
        }
    }

    private fun failure(message: String): JSONObject = JSONObject()
        .put("ok", false)
        .put("message", message)
        .put("errors", jsonArrayOfStrings(listOf(message)))

    private fun flagAfter(args: List<String>, flag: String): String? {
        val index = args.indexOf(flag)
        if (index < 0 || index + 1 >= args.size) return null
        return args[index + 1]
    }

    private fun hasFlag(args: List<String>, flag: String): Boolean = args.contains(flag)

    private fun parsePayload(text: String?): Pair<JSONObject?, String?> {
        if (text == null) {
            return Pair(null, "JSON invalide : argument manquant")
        }
        return try {
            val value = JSONObject(text)
            Pair(value, null)
        } catch (error: Exception) {
            Pair(null, "JSON invalide : ${error.message ?: "objet attendu"}")
        }
    }

    fun execute(context: Context, store: ContractStore, argsJson: String): JSONObject {
        val args = parseArgs(argsJson)
            ?: return failure("arguments d'action invalides")
        if (args.isEmpty()) return failure("commande manquante")
        val command = args[0].trim().lowercase(Locale.ROOT)
        return try {
            when (command) {
                "alerts" -> alerts(context, store, args)
                "tracking" -> tracking(store, args)
                "quota" -> quota(store, args)
                "devices" -> devices(context, store, args)
                "permissions" -> permissions(context, args)
                "usage" -> usage(context, args)
                "status", "state" -> JSONObject().put("ok", true).put("errors", JSONArray())
                else -> failure("commande inconnue : ${args[0]}")
            }
        } catch (error: Exception) {
            failure(error.message ?: error.javaClass.simpleName)
        }
    }

    // ---------------------------------------------------------------- alerts

    private fun alerts(context: Context, store: ContractStore, args: List<String>): JSONObject {
        if (hasFlag(args, "--save")) {
            val (payload, parseError) = parsePayload(flagAfter(args, "--save"))
            if (payload == null) {
                return JSONObject()
                    .put("ok", false)
                    .put("errors", jsonArrayOfStrings(listOf(parseError ?: "JSON invalide")))
                    .put("service", Alerts.serviceState(store))
            }
            val result = Alerts.saveSettings(store, payload)
            if (result.bool("ok", false)) {
                val alerts = store.loadConfig().obj("alerts")
                val continuous = alerts?.bool("continuous", false) == true
                if (continuous) {
                    if (!Permissions.notificationGranted(context)) {
                        Permissions.requestNotificationPermission()
                    }
                    MonitorService.start(context)
                } else {
                    MonitorService.stop(context)
                }
                result.put("service", Alerts.serviceState(store))
                if (alerts?.bool("enabled", true) == true &&
                    !Permissions.notificationGranted(context)
                ) {
                    Permissions.requestNotificationPermission()
                }
            }
            return result
        }
        if (hasFlag(args, "--test")) {
            return Alerts.testNotification(context)
        }
        if (hasFlag(args, "--clear")) {
            return Alerts.clearEvents(store)
        }
        val config = store.loadConfig()
        val events = Alerts.parseEvents(store)
        return JSONObject()
            .put("ok", true)
            .put("errors", JSONArray())
            .put("alerts", Alerts.settingsFromConfig(config))
            .put("service", Alerts.serviceState(store))
            .put("events", alertsJson(Alerts.recentAlerts(events, 80)))
    }

    // -------------------------------------------------------------- permissions

    private fun permissions(context: Context, args: List<String>): JSONObject {
        if (hasFlag(args, "--request")) {
            val requested = Permissions.requestWifiPermission()
            return JSONObject()
                .put("ok", requested)
                .put("errors", JSONArray())
                .put("wifi_permission_granted", Permissions.wifiGranted(context))
                .put("usage_access_granted", Permissions.usageGranted(context))
                .put("notification_permission_granted", Permissions.notificationGranted(context))
                .put("message", if (requested) "demande de permission envoyée" else "activité indisponible")
        }
        if (hasFlag(args, "--request-notifications")) {
            val granted = Permissions.notificationGranted(context)
            val requested = Permissions.requestNotificationPermission()
            val api = Build.VERSION.SDK_INT
            return JSONObject()
                .put("ok", api >= Build.VERSION_CODES.TIRAMISU && requested)
                .put("errors", JSONArray())
                .put("notification_permission_granted", granted)
                .put(
                    "message",
                    Permissions.notificationRequestMessage(api, granted, requested),
                )
        }
        if (hasFlag(args, "--open-notifications")) {
            val opened = Permissions.openNotificationSettings(context)
            return JSONObject()
                .put("ok", opened)
                .put("errors", JSONArray())
                .put("notification_permission_granted", Permissions.notificationGranted(context))
                .put(
                    "message",
                    if (opened) "réglages de notification ouverts" else "impossible d'ouvrir les réglages",
                )
        }
        return JSONObject()
            .put("ok", true)
            .put("errors", JSONArray())
            .put("wifi_permission_granted", Permissions.wifiGranted(context))
            .put("usage_access_granted", Permissions.usageGranted(context))
            .put("notification_permission_granted", Permissions.notificationGranted(context))
    }

    private fun usage(context: Context, args: List<String>): JSONObject {
        if (hasFlag(args, "--open")) {
            val opened = Permissions.openUsageSettings(context)
            return JSONObject()
                .put("ok", opened)
                .put("errors", JSONArray())
                .put("usage_access_granted", Permissions.usageGranted(context))
                .put("message", if (opened) "réglages ouverts" else "impossible d'ouvrir les réglages")
        }
        return JSONObject()
            .put("ok", true)
            .put("errors", JSONArray())
            .put("usage_access_granted", Permissions.usageGranted(context))
    }

    // -------------------------------------------------------------- tracking

    private val trackingDay get() = nowDay()

    private fun tracking(store: ContractStore, args: List<String>): JSONObject {
        if (!hasFlag(args, "--save")) {
            val config = store.loadConfig()
            return JSONObject()
                .put("ok", true)
                .put("errors", JSONArray())
                .put("doc", Tracking.trackingDoc(store, config, trackingDay))
        }
        val (payload, parseError) = parsePayload(flagAfter(args, "--save"))
        if (payload == null) {
            return JSONObject()
                .put("ok", false)
                .put("errors", jsonArrayOfStrings(listOf(parseError ?: "JSON invalide")))
        }
        val (clean, errors) = Tracking.validateExcluded(payload)
        if (errors.isNotEmpty()) {
            return JSONObject()
                .put("ok", false)
                .put("errors", jsonArrayOfStrings(errors))
        }
        val config = store.loadConfig()
        val sorted = clean.distinct().sortedBy { it.lowercase(Locale.ROOT) }
        val trackingSection = config.obj("tracking") ?: JSONObject()
        trackingSection.put("excluded_apps", jsonArrayOfStrings(sorted))
        config.put("tracking", trackingSection)
        return try {
            store.saveConfig(config)
            val doc = Tracking.publish(store, config, trackingDay)
            JSONObject()
                .put("ok", true)
                .put("errors", JSONArray())
                .put("doc", doc)
        } catch (error: Exception) {
            JSONObject()
                .put("ok", false)
                .put("errors", jsonArrayOfStrings(listOf("écriture impossible : ${error.message}")))
        }
    }

    // ----------------------------------------------------------------- quota

    private fun quota(store: ContractStore, args: List<String>): JSONObject {
        if (hasFlag(args, "--save")) {
            val (payload, parseError) = parsePayload(flagAfter(args, "--save"))
            if (payload == null) {
                return JSONObject()
                    .put("ok", false)
                    .put("errors", jsonArrayOfStrings(listOf(parseError ?: "JSON invalide")))
            }
            val (clean, errors) = Quota.validate(payload)
            if (errors.isNotEmpty() || clean == null) {
                return JSONObject()
                    .put("ok", false)
                    .put("errors", jsonArrayOfStrings(errors))
            }
            val config = store.loadConfig()
            config.put("quota", clean)
            return try {
                store.saveConfig(config)
                val traffic = TrafficStore.read(store)
                val doc = Quota.publish(store, traffic, config, nowDay())
                JSONObject()
                    .put("ok", true)
                    .put("errors", JSONArray())
                    .put("quota", doc)
            } catch (error: Exception) {
                JSONObject()
                    .put("ok", false)
                    .put("errors", jsonArrayOfStrings(listOf("écriture impossible : ${error.message}")))
            }
        }
        val config = store.loadConfig()
        val settings = Quota.settingsFromConfig(config)
        val today = nowDay()
        val traffic = TrafficStore.read(store)
        val doc = Quota.compute(traffic, settings, today, Sharing.activeInterfaces(store))
        val bounds = Quota.periodBounds(settings, today)
        val interfaces = JSONArray()
        val names = traffic.days.flatMap { bucket -> bucket.facts.map { it.iface } }
            .filter { it.isNotEmpty() }
            .distinct()
            .sorted()
        for (name in names) interfaces.put(name)
        return JSONObject()
            .put("ok", true)
            .put("errors", JSONArray())
            .put("quota", doc)
            .put("settings", settings)
            .put("period", bounds.period)
            .put("label", bounds.label)
            .put("start", bounds.start)
            .put("end", bounds.end)
            .put("interfaces", interfaces)
    }

    // --------------------------------------------------------------- devices

    private fun devices(context: Context, store: ContractStore, args: List<String>): JSONObject {
        if (!hasFlag(args, "--write")) {
            val view = Devices.read(store)
            return JSONObject()
                .put("ok", view.str("error").isEmpty())
                .put("errors", if (view.str("error").isEmpty()) JSONArray() else jsonArrayOfStrings(listOf(view.str("error"))))
                .put("view", view)
        }
        val scan = hasFlag(args, "--scan")
        return try {
            val state = NetworkUtil.currentState(context)
            val doc = Devices.writeSnapshot(context, store, state, scan)
            JSONObject()
                .put("ok", true)
                .put("errors", JSONArray())
                .put("doc", doc)
                .put("count", doc.i64("count"))
                .put("ssid", doc.str("ssid"))
        } catch (error: Exception) {
            JSONObject()
                .put("ok", false)
                .put("errors", jsonArrayOfStrings(listOf("lecture des appareils impossible : ${error.message}")))
        }
    }

    /** Message court affiché par l'interface, comme `companion::run_blocking`. */
    fun message(result: JSONObject, ok: Boolean): String {
        val existing = result.str("message").trim()
        if (existing.isNotEmpty()) return existing
        if (ok) return "Terminé."
        val errors = result.arr("errors")?.strings()?.filter { it.isNotEmpty() }.orEmpty()
        if (errors.isNotEmpty()) return errors.joinToString(" · ")
        val error = result.str("error").trim()
        if (error.isNotEmpty()) return error
        return "échec"
    }
}
