package com.networkmonitor.android

import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.TimeUnit

/**
 * Service de premier plan opt-in « Suivi continu ».
 *
 * Il collecte l'état réseau toutes les 60 s avec le même collecteur que
 * l'interface, évalue les seuils de quota et maintient le résumé du jour en
 * notification `ongoing`. Aucun wake lock : Doze décale les ticks et les
 * buckets NetworkStats rattrapent au réveil.
 */
class MonitorService : Service() {
    private var executor: ScheduledExecutorService? = null
    private var started = false

    private val tick = Runnable {
        try {
            MonitorRuntime.collector(applicationContext).collect(ViewState(), forceSummary = true)
        } catch (error: Throwable) {
            NetworkMonitorLog.error("service: relevé en échec", error)
        }
    }

    override fun onCreate() {
        super.onCreate()
        NetworkMonitorLog.init(applicationContext)
        MonitorRuntime.markService(true)
        executor = Executors.newSingleThreadScheduledExecutor { runnable ->
            Thread(runnable, "network-monitor-service").apply { isDaemon = true }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopSelf()
            return START_NOT_STICKY
        }
        val store = MonitorRuntime.store(applicationContext)
        if (!Alerts.continuousEnabled(store)) {
            stopSelf()
            return START_NOT_STICKY
        }
        val notification = Alerts.ongoingNotification(this)
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                startForeground(
                    Alerts.SUMMARY_ID,
                    notification,
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE,
                )
            } else {
                startForeground(Alerts.SUMMARY_ID, notification)
            }
        } catch (error: Throwable) {
            NetworkMonitorLog.error("service: passage au premier plan impossible", error)
            stopSelf()
            return START_NOT_STICKY
        }
        if (!started) {
            started = true
            executor?.scheduleWithFixedDelay(tick, 0L, TICK_MS, TimeUnit.MILLISECONDS)
        }
        return START_STICKY
    }

    override fun onDestroy() {
        MonitorRuntime.markService(false)
        started = false
        try {
            executor?.shutdownNow()
        } catch (_: Throwable) {
        }
        executor = null
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                stopForeground(STOP_FOREGROUND_REMOVE)
            } else {
                @Suppress("DEPRECATION")
                stopForeground(true)
            }
        } catch (_: Throwable) {
        }
        Alerts.cancelSummary(applicationContext)
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    companion object {
        const val ACTION_STOP = "com.networkmonitor.android.action.STOP_MONITOR"
        const val TICK_MS = 60_000L

        fun start(context: Context): Boolean {
            val app = context.applicationContext
            return try {
                val intent = Intent(app, MonitorService::class.java)
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    app.startForegroundService(intent)
                } else {
                    app.startService(intent)
                }
                MonitorRuntime.markService(true)
                true
            } catch (error: Throwable) {
                NetworkMonitorLog.error("service: démarrage impossible", error)
                false
            }
        }

        fun stop(context: Context): Boolean {
            val app = context.applicationContext
            return try {
                app.stopService(Intent(app, MonitorService::class.java))
                MonitorRuntime.markService(false)
                Alerts.cancelSummary(app)
                true
            } catch (error: Throwable) {
                NetworkMonitorLog.error("service: arrêt impossible", error)
                false
            }
        }
    }
}
