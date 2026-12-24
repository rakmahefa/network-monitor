package com.networkmonitor.android

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale
import kotlin.math.max

data class AlertEvent(
    val day: String,
    val timeHm: String,
    val timeMd: String,
    val type: String,
    val downBps: Long = 0L,
    val upBps: Long = 0L,
    val thresholdMbS: Double = 0.0,
    val app: String = "",
    val pid: Long = 0L,
    val attribution: String = "",
    val bytes: Long = 0L,
    val percent: Long = 0L,
    val consumed: Long = 0L,
    val over: Long = 0L,
) {
    fun label(): String = when (type) {
        "spike" -> "Pic de trafic"
        "new_app" -> "Nouvelle application"
        "quota_warning" -> "Quota presque atteint"
        "quota_exceeded" -> "Quota dépassé"
        "quota_reminder" -> "Rappel de quota"
        else -> type
    }

    fun detail(recent: Boolean): String = when (type) {
        "spike" -> {
            val base = "↓ ${Formatters.fmtBytes(downBps)}/s · ↑ ${Formatters.fmtBytes(upBps)}/s" +
                if (recent) " (seuil ${Formatters.fmtNumber(thresholdMbS)} Mo/s)" else ""
            val attr = Alerts.spikeAttribution(app, pid, attribution)
            if (attr.isEmpty()) base else "$base · $attr"
        }
        "quota_warning" -> "${percent} % · ${Formatters.fmtBytes(consumed)} sur ${Formatters.fmtBytes(bytes)}"
        "quota_exceeded", "quota_reminder" -> {
            val base = "${percent} % · ${Formatters.fmtBytes(consumed)} sur ${Formatters.fmtBytes(bytes)}"
            val suffix = if (over > 0L) "dépassement ${Formatters.fmtBytes(over)}" else "plafond atteint"
            "$base · $suffix"
        }
        else -> "$app · ${Formatters.fmtBytes(bytes)}"
    }

    fun toAlert(recent: Boolean): AlertItem = AlertItem(
        time = if (recent) timeMd else timeHm,
        kind = label(),
        detail = detail(recent),
    )
}

internal fun parseAlertEvent(value: JSONObject): AlertEvent? {
    val ts = value.str("ts")
    val type = value.str("type")
    if (ts.isEmpty() || type.isEmpty()) return null
    val day = if (ts.length >= 10) ts.substring(0, 10) else ts
    val timeHm = if (ts.length >= 16) ts.substring(11, 16) else ""
    val timeMd = if (ts.length >= 16) ts.substring(8, 10) + "/" + timeHm else ts
    return when (type) {
        "spike" -> AlertEvent(
            day = day,
            timeHm = timeHm,
            timeMd = timeMd,
            type = type,
            downBps = value.u64("down_bps"),
            upBps = value.u64("up_bps"),
            thresholdMbS = value.f64("threshold_mb_s", 0.0),
            app = value.str("app"),
            pid = value.u64("pid"),
            attribution = value.str("attribution"),
        )
        "new_app" -> AlertEvent(
            day = day,
            timeHm = timeHm,
            timeMd = timeMd,
            type = type,
            app = value.str("app", "?"),
            bytes = value.u64("bytes"),
        )
        "quota_warning", "quota_exceeded", "quota_reminder" -> AlertEvent(
            day = day,
            timeHm = timeHm,
            timeMd = timeMd,
            type = type,
            bytes = value.u64("bytes"),
            percent = value.u64("percent"),
            consumed = value.u64("consumed"),
            over = value.u64("over"),
        )
        else -> null
    }
}

/** Document `quota.json` réduit aux champs utiles aux seuils. */
data class QuotaSnapshot(
    val enabled: Boolean,
    val bytes: Long,
    val consumed: Long,
    val period: String,
    val start: String,
    val end: String,
    val interfaceName: String,
    val error: String,
) {
    val over: Long get() = if (bytes > 0L) max(consumed - bytes, 0L) else 0L
    val percent: Long get() = Alerts.percentOf(consumed, bytes)

    fun toEvent(type: String, ts: String): JSONObject = JSONObject()
        .put("ts", ts)
        .put("type", type)
        .put("percent", percent)
        .put("consumed", max(consumed, 0L))
        .put("bytes", max(bytes, 0L))
        .put("over", over)
        .put("period", period)
        .put("start", start)
        .put("end", end)
        .put("interface", interfaceName)

    companion object {
        fun fromDoc(doc: JSONObject): QuotaSnapshot = QuotaSnapshot(
            enabled = doc.bool("enabled", false),
            bytes = doc.u64("bytes"),
            consumed = doc.u64("consumed"),
            period = doc.str("period"),
            start = doc.str("start"),
            end = doc.str("end"),
            interfaceName = doc.str("interface"),
            error = doc.str("error"),
        )
    }
}

/** État persistant de la machine à états quota (`notify-state.json`). */
data class QuotaNotifyState(
    val key: String = "",
    val warned: Boolean = false,
    val exceeded: Boolean = false,
    val reminderDay: String = "",
    val summaryId: Long = 0L,
)

/** Alerte de quota à journaliser et notifier. */
data class QuotaAlert(
    val type: String,
    val percent: Long,
    val consumed: Long,
    val bytes: Long,
    val over: Long,
    val period: String,
    val start: String,
    val end: String,
    val interfaceName: String,
)

object Alerts {
    const val CHANNEL_ID = "network-monitor"
    const val CHANNEL_NAME = "Network Monitor"
    const val CHANNEL_QUOTA_ID = "network-monitor-quota"
    const val CHANNEL_QUOTA_NAME = "Alertes de quota"
    const val CHANNEL_STATUS_ID = "network-monitor-status"
    const val CHANNEL_STATUS_NAME = "Résumé du jour"
    const val GROUP = "network-monitor"
    const val SUMMARY_ID = 1000
    const val ALERT_ID = 1001
    const val WARNING_ID = 1101
    const val EXCEEDED_ID = 1102
    const val REMINDER_ID = 1103
    const val WARN_PERCENT = 90L
    const val SUMMARY_TITLE = "Données utilisées aujourd'hui"
    const val TYPE_WARNING = "quota_warning"
    const val TYPE_EXCEEDED = "quota_exceeded"
    const val TYPE_REMINDER = "quota_reminder"
    const val TYPE_CLEAR = "clear"

    fun settingsFromConfig(config: JSONObject): JSONObject {
        val alerts = config.obj("alerts") ?: JSONObject()
        return JSONObject()
            .put("enabled", alerts.bool("enabled", true))
            .put("spike_mb_per_s", alerts.f64("spike_mb_per_s", 3.0))
            .put("spike_samples", alerts.i64("spike_samples", 2L))
            .put("cooldown_s", alerts.i64("cooldown_s", 300L))
            .put("notify_new_apps", alerts.bool("notify_new_apps", true))
            .put("quota_reminder", alerts.bool("quota_reminder", true))
            .put("continuous", alerts.bool("continuous", false))
            .put("min_app_bytes", alerts.i64("min_app_bytes", 4096L))
    }

    /** Suivi continu opt-in (service de premier plan Android). */
    fun continuousEnabled(store: ContractStore): Boolean =
        store.loadConfig().obj("alerts")?.bool("continuous", false) == true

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
        for (key in listOf("enabled", "notify_new_apps", "quota_reminder", "continuous")) {
            if (!source.has(key)) {
                when (key) {
                    "quota_reminder" -> clean.put(key, true)
                    "continuous" -> clean.put(key, false)
                    else -> errors.add("$key manquant")
                }
            } else {
                clean.put(key, source.bool(key, false))
            }
        }
        return Pair(clean, errors)
    }

    fun serviceState(store: ContractStore? = null): JSONObject {
        val continuous = store?.let { continuousEnabled(it) } ?: false
        val running = MonitorRuntime.serviceActive
        return JSONObject()
            .put("active", if (running) "actif" else "arrêté")
            .put("enabled", if (continuous) "activé" else "désactivé")
            .put("ok", true)
            .put("error", "")
    }

    fun saveSettings(store: ContractStore, payload: JSONObject): JSONObject {
        val (clean, errors) = validate(payload)
        if (errors.isNotEmpty() || clean == null) {
            return JSONObject()
                .put("ok", false)
                .put("errors", jsonArrayOfStrings(errors))
                .put("service", serviceState(store))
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
                .put("service", serviceState(store))
        }
        // Sur Android le collecteur est embarqué : le « redémarrage » réussit toujours.
        return JSONObject()
            .put("ok", true)
            .put("errors", JSONArray())
            .put("saved", clean)
            .put("service", serviceState(store))
    }

    // ------------------------------------------------------- quota (pur)

    /** Pourcentage arrondi au plus proche, comme le compagnon Python. */
    fun percentOf(consumed: Long, limit: Long): Long {
        if (limit <= 0L) return 0L
        val clean = max(consumed, 0L)
        return (clean * 100L + limit / 2L) / limit
    }

    fun titleFor(type: String): String = when (type) {
        TYPE_WARNING -> "Quota de données presque atteint"
        TYPE_EXCEEDED -> "Quota de données dépassé"
        TYPE_REMINDER -> "Quota de données toujours dépassé"
        else -> "Quota de données"
    }

    fun bodyFor(type: String, consumed: Long, limit: Long, over: Long, percent: Long): String {
        val base = "$percent % consommés (${Formatters.fmtBytes(consumed)} sur ${Formatters.fmtBytes(limit)})"
        if (type == TYPE_WARNING) {
            return "$base · reste ${Formatters.fmtBytes(max(limit - consumed, 0L))}"
        }
        val suffix = if (over > 0L) "dépassement de ${Formatters.fmtBytes(over)}" else "plafond atteint"
        return "$base · $suffix"
    }

    fun spikeAttribution(app: String, pid: Long, attribution: String): String {
        val cleanApp = app.trim()
        val cleanAttr = attribution.trim()
        return when {
            cleanApp.isNotEmpty() && cleanAttr == "foreground" ->
                "Application au premier plan : $cleanApp (indicatif)"
            cleanApp.isNotEmpty() && pid > 0L ->
                "Principal contributeur : $cleanApp (PID $pid)"
            cleanApp.isNotEmpty() -> "Application : $cleanApp"
            cleanAttr == "unknown" -> "Attribution : non attribuée"
            else -> ""
        }
    }

    fun spikeBody(
        downBps: Double,
        upBps: Double,
        thresholdMbS: Double,
        app: String = "",
        pid: Long = 0L,
        attribution: String = "",
    ): String {
        val threshold = String.format(Locale.US, "%.1f", thresholdMbS).replace('.', ',')
        val base = "↓ ${Formatters.fmtRate(downBps)} · ↑ ${Formatters.fmtRate(upBps)}" +
            " (seuil $threshold Mo/s)"
        val line = spikeAttribution(app, pid, attribution).ifEmpty {
            "Attribution : non attribuée"
        }
        return "$base\n$line"
    }

    fun summaryBody(
        quota: QuotaSnapshot,
        activeNetwork: String,
        activeBytes: Long,
        mobile: Long,
        shared: Long,
        clock: String,
        sharedError: String = "",
    ): String {
        val label = activeNetwork.trim().ifEmpty { SsidTraffic.HORS_WIFI }
        val lines = ArrayList<String>()
        lines.add("$label : ${Formatters.fmtBytes(max(activeBytes, 0L))}")
        if (label != SsidTraffic.DONNEES_MOBILES) {
            lines.add("Mobile : ${Formatters.fmtBytes(max(mobile, 0L))}")
        }
        lines.add(
            if (sharedError.trim().isNotEmpty()) {
                "Partage Wi-Fi : indisponible"
            } else {
                "Partage Wi-Fi : ${Formatters.fmtBytes(max(shared, 0L))}"
            },
        )
        val limit = max(quota.bytes, 0L)
        val consumed = max(quota.consumed, 0L)
        val over = if (limit > 0L) max(consumed - limit, 0L) else 0L
        val percent = percentOf(consumed, limit)
        lines.add(
            when {
                quota.error.trim().isNotEmpty() -> "Quota : calcul indisponible"
                !quota.enabled || limit <= 0L -> "Quota : désactivé"
                consumed >= limit -> {
                    val suffix = if (over > 0L) " · +${Formatters.fmtBytes(over)}" else ""
                    "Quota dépassé : $percent %$suffix"
                }
                else -> "Quota : $percent % · reste ${Formatters.fmtBytes(max(limit - consumed, 0L))}"
            },
        )
        lines.add("Dernier relevé : $clock")
        return lines.joinToString("\n")
    }

    fun evaluateQuota(
        doc: QuotaSnapshot,
        state: QuotaNotifyState,
        today: String,
        reminderEnabled: Boolean = true,
        alertsEnabled: Boolean = true,
    ): Pair<QuotaNotifyState, List<QuotaAlert>> {
        val limit = max(doc.bytes, 0L)
        val consumed = max(doc.consumed, 0L)
        val over = if (limit > 0L) max(consumed - limit, 0L) else 0L
        val percent = percentOf(consumed, limit)
        val active = doc.enabled &&
            alertsEnabled &&
            doc.error.trim().isEmpty() &&
            limit > 0L
        if (!active) {
            val wasActive = state.key.isNotEmpty() || state.warned || state.exceeded || state.reminderDay.isNotEmpty()
            val cleared = state.copy(key = "", warned = false, exceeded = false, reminderDay = "")
            val actions = if (wasActive) {
                listOf(QuotaAlert(TYPE_CLEAR, 0L, 0L, 0L, 0L, "", "", "", ""))
            } else {
                emptyList()
            }
            return Pair(cleared, actions)
        }
        var current = state
        val key = "${doc.period}|${doc.start}|${doc.end}"
        if (key != current.key) {
            current = current.copy(key = key, warned = false, exceeded = false, reminderDay = "")
        }
        val actions = ArrayList<QuotaAlert>()
        fun emit(type: String) {
            actions.add(
                QuotaAlert(
                    type = type,
                    percent = percent,
                    consumed = consumed,
                    bytes = limit,
                    over = over,
                    period = doc.period,
                    start = doc.start,
                    end = doc.end,
                    interfaceName = doc.interfaceName,
                ),
            )
        }
        val exceeded = limit > 0L && consumed >= limit
        val warning = !exceeded && limit > 0L && consumed * 100L >= limit * WARN_PERCENT
        if (exceeded && !current.exceeded) {
            current = current.copy(exceeded = true, reminderDay = today)
            emit(TYPE_EXCEEDED)
        } else if (warning && !current.warned && !current.exceeded) {
            current = current.copy(warned = true)
            emit(TYPE_WARNING)
        }
        if (exceeded && reminderEnabled && current.reminderDay != today) {
            current = current.copy(reminderDay = today)
            emit(TYPE_REMINDER)
        }
        return Pair(current, actions)
    }

    fun loadQuotaState(store: ContractStore): QuotaNotifyState {
        if (!store.notifyStateFile.exists()) return QuotaNotifyState()
        return try {
            val doc = JSONObject(store.readText(store.notifyStateFile))
            QuotaNotifyState(
                key = doc.str("key"),
                warned = doc.bool("warned", false),
                exceeded = doc.bool("exceeded", false),
                reminderDay = doc.str("reminder_day"),
                summaryId = max(doc.u64("summary_id", 0L), 0L),
            )
        } catch (_: Exception) {
            QuotaNotifyState()
        }
    }

    fun saveQuotaState(store: ContractStore, state: QuotaNotifyState) {
        try {
            store.atomicWrite(
                store.notifyStateFile,
                JSONObject()
                    .put("version", 1)
                    .put("key", state.key)
                    .put("warned", state.warned)
                    .put("exceeded", state.exceeded)
                    .put("reminder_day", state.reminderDay)
                    .put("summary_id", state.summaryId),
            )
        } catch (_: Exception) {
        }
    }

    // --------------------------------------------------- notifications

    private fun canNotify(context: Context): Boolean {
        if (Build.VERSION.SDK_INT >= 33) {
            return context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) ==
                PackageManager.PERMISSION_GRANTED
        }
        return true
    }

    private fun ensureChannels(manager: NotificationManager) {
        if (Build.VERSION.SDK_INT < 26) return
        val alerts = NotificationChannel(
            CHANNEL_ID,
            CHANNEL_NAME,
            NotificationManager.IMPORTANCE_DEFAULT,
        )
        alerts.description = "Alertes de trafic de Network Monitor"
        manager.createNotificationChannel(alerts)
        val quota = NotificationChannel(
            CHANNEL_QUOTA_ID,
            CHANNEL_QUOTA_NAME,
            NotificationManager.IMPORTANCE_DEFAULT,
        )
        quota.description = "Avertissements et dépassements de quota de données"
        manager.createNotificationChannel(quota)
        val status = NotificationChannel(
            CHANNEL_STATUS_ID,
            CHANNEL_STATUS_NAME,
            NotificationManager.IMPORTANCE_LOW,
        )
        status.description = "Résumé du trafic utilisé aujourd'hui"
        status.setShowBadge(false)
        manager.createNotificationChannel(status)
    }

    private fun newBuilder(context: Context, channelId: String): Notification.Builder =
        if (Build.VERSION.SDK_INT >= 26) {
            Notification.Builder(context, channelId)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(context)
        }

    private fun quotaPendingIntent(context: Context): PendingIntent {
        val intent = Intent().apply {
            setClassName(context.packageName, "dev.dioxus.main.MainActivity")
            addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
            putExtra("open", "quota")
        }
        return PendingIntent.getActivity(
            context,
            SUMMARY_ID,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }

    private fun addQuotaAction(builder: Notification.Builder, context: Context) {
        val pending = quotaPendingIntent(context)
        builder.setContentIntent(pending)
        builder.addAction(
            Notification.Action.Builder(
                android.R.drawable.ic_menu_manage,
                "Gérer",
                pending,
            ).build(),
        )
    }

    private fun appDetailsPendingIntent(context: Context, packageName: String): PendingIntent {
        val intent = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS).apply {
            data = Uri.parse("package:$packageName")
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        return PendingIntent.getActivity(
            context,
            ALERT_ID,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }

    private fun postNotification(
        context: Context,
        title: String,
        body: String,
        actionTitle: String? = null,
        actionPackage: String? = null,
    ): Boolean {
        if (!canNotify(context)) return false
        val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return false
        ensureChannels(manager)
        val firstLine = body.lineSequence().firstOrNull() ?: body
        val builder = newBuilder(context, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_monitor)
            .setContentTitle(title)
            .setContentText(firstLine)
            .setStyle(Notification.BigTextStyle().bigText(body))
            .setGroup(GROUP)
            .setAutoCancel(true)
        if (!actionPackage.isNullOrBlank()) {
            val pending = appDetailsPendingIntent(context, actionPackage)
            builder.setContentIntent(pending)
            if (!actionTitle.isNullOrBlank()) {
                builder.addAction(
                    Notification.Action.Builder(
                        android.R.drawable.ic_menu_manage,
                        actionTitle,
                        pending,
                    ).build(),
                )
            }
        }
        manager.notify(ALERT_ID, builder.build())
        return true
    }

    fun postQuotaAlert(context: Context, alert: QuotaAlert): Boolean {
        if (!canNotify(context)) return false
        val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return false
        ensureChannels(manager)
        val id = when (alert.type) {
            TYPE_WARNING -> WARNING_ID
            TYPE_EXCEEDED -> EXCEEDED_ID
            TYPE_REMINDER -> REMINDER_ID
            else -> return false
        }
        val title = titleFor(alert.type)
        val body = bodyFor(alert.type, alert.consumed, alert.bytes, alert.over, alert.percent)
        val warning = alert.type == TYPE_WARNING
        val builder = newBuilder(context, CHANNEL_QUOTA_ID)
            .setSmallIcon(R.drawable.ic_stat_monitor)
            .setColor(if (warning) 0xFFFFA000.toInt() else 0xFFD32F2F.toInt())
            .setContentTitle(title)
            .setContentText(body)
            .setStyle(Notification.BigTextStyle().bigText(body))
            .setGroup(GROUP)
            .setAutoCancel(true)
            .setCategory(Notification.CATEGORY_STATUS)
        addQuotaAction(builder, context)
        if (Build.VERSION.SDK_INT < 26) {
            builder.setPriority(
                if (alert.type == TYPE_EXCEEDED) Notification.PRIORITY_HIGH else Notification.PRIORITY_DEFAULT,
            )
        }
        manager.notify(id, builder.build())
        return true
    }

    private fun buildSummary(
        context: Context,
        quota: QuotaSnapshot,
        activeNetwork: String,
        activeBytes: Long,
        mobile: Long,
        shared: Long,
        clock: String,
        ongoing: Boolean,
        sharedError: String = "",
    ): Notification {
        val body = summaryBody(quota, activeNetwork, activeBytes, mobile, shared, clock, sharedError)
        val firstLine = body.lineSequence().firstOrNull() ?: SUMMARY_TITLE
        val builder = newBuilder(context, CHANNEL_STATUS_ID)
            .setSmallIcon(R.drawable.ic_stat_monitor)
            .setContentTitle(SUMMARY_TITLE)
            .setContentText(firstLine)
            .setStyle(Notification.BigTextStyle().bigText(body))
            .setGroup(GROUP)
            .setGroupSummary(true)
            .setOnlyAlertOnce(true)
            .setAutoCancel(false)
            .setOngoing(ongoing)
        addQuotaAction(builder, context)
        if (Build.VERSION.SDK_INT < 26) {
            builder.setPriority(Notification.PRIORITY_LOW)
        }
        return builder.build()
    }

    /** Notification de premier plan affichée dès le démarrage du service. */
    fun ongoingNotification(context: Context): Notification {
        val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
        if (manager != null) ensureChannels(manager)
        var quota = QuotaSnapshot.fromDoc(Quota.emptyDoc())
        var activeNetwork = SsidTraffic.HORS_WIFI
        var activeBytes = 0L
        var mobile = 0L
        var shared = 0L
        var sharedError = ""
        val today = CalendarUtil.localDay()
        try {
            val store = MonitorRuntime.store(context)
            if (store.quotaFile.exists()) {
                quota = QuotaSnapshot.fromDoc(JSONObject(store.readText(store.quotaFile)))
            }
            val sharingSet = Sharing.activeInterfaces(store)
            if (store.sharingFile.exists()) {
                val sharingDoc = JSONObject(store.readText(store.sharingFile))
                shared = Sharing.todayTotal(sharingDoc, today)
                sharedError = sharingDoc.str("error")
            }
            val state = NetworkUtil.currentState(context)
            activeNetwork = NetworkSelectionPolicy.activeLabel(state)
            val bucket = TrafficStore.read(store).day(today)
            if (bucket != null) {
                val totals = NetworkSummary.totals(bucket.facts, sharingSet)
                activeBytes = NetworkSummary.bytesFor(totals, activeNetwork)
                mobile = NetworkSummary.bytesFor(totals, TrafficStore.NET_MOBILE)
            }
        } catch (_: Throwable) {
        }
        return buildSummary(
            context,
            quota,
            activeNetwork,
            activeBytes,
            mobile,
            shared,
            CalendarUtil.localClock(),
            true,
            sharedError,
        )
    }

    fun updateSummary(
        context: Context,
        quota: QuotaSnapshot,
        activeNetwork: String,
        activeBytes: Long,
        mobile: Long,
        shared: Long,
        clock: String,
        ongoing: Boolean = MonitorRuntime.serviceActive,
        sharedError: String = "",
    ): Boolean {
        if (!canNotify(context)) return false
        val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return false
        ensureChannels(manager)
        manager.notify(
            SUMMARY_ID,
            buildSummary(
                context,
                quota,
                activeNetwork,
                activeBytes,
                mobile,
                shared,
                clock,
                ongoing,
                sharedError,
            ),
        )
        return true
    }

    fun cancelSummary(context: Context) {
        try {
            val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
            manager.cancel(SUMMARY_ID)
        } catch (_: Exception) {
        }
    }

    fun clearQuotaAlerts(context: Context) {
        try {
            val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
            manager.cancel(WARNING_ID)
            manager.cancel(EXCEEDED_ID)
            manager.cancel(REMINDER_ID)
        } catch (_: Exception) {
        }
    }

    fun notifyBestEffort(
        context: Context,
        title: String,
        body: String,
        actionTitle: String? = null,
        actionPackage: String? = null,
    ) {
        try {
            postNotification(context, title, body, actionTitle, actionPackage)
        } catch (_: Exception) {
        }
    }

    fun testNotification(context: Context): JSONObject {
        return try {
            if (!canNotify(context)) {
                Permissions.requestNotificationPermission()
                JSONObject().put("ok", false).put("error", "permission de notification demandée")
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
            parseAlertEvent(value)?.let { out.add(it) }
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
