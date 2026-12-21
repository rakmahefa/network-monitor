package dev.dioxus.main

import android.content.Intent
import android.os.Bundle
import com.networkmonitor.android.Alerts
import com.networkmonitor.android.MonitorRuntime
import com.networkmonitor.android.MonitorService
import com.networkmonitor.android.NetworkMonitorLog
import com.networkmonitor.android.OpenTarget

typealias BuildConfig = com.networkmonitor.app.BuildConfig

/**
 * Activité principale : démarre le journal avant WryActivity et enregistre
 * les exceptions Java non rattrapées dans Download/networkmonitor-*.log.
 */
class MainActivity : WryActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        OpenTarget.offer(intent)
        NetworkMonitorLog.init(applicationContext)
        val previous = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { thread, error ->
            NetworkMonitorLog.crash("exception non rattrapée", thread, error)
            previous?.uncaughtException(thread, error)
        }
        NetworkMonitorLog.info("MainActivity.onCreate début")
        try {
            super.onCreate(savedInstanceState)
            NetworkMonitorLog.info("MainActivity.onCreate fin")
        } catch (error: Throwable) {
            NetworkMonitorLog.crash("MainActivity.onCreate", error)
            throw error
        }
        try {
            val app = applicationContext
            if (Alerts.continuousEnabled(MonitorRuntime.store(app))) {
                MonitorService.start(app)
            }
        } catch (error: Throwable) {
            NetworkMonitorLog.error("MainActivity: suivi continu", error)
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        OpenTarget.offer(intent)
        NetworkMonitorLog.info("MainActivity.onNewIntent")
    }

    override fun onStart() {
        NetworkMonitorLog.info("MainActivity.onStart")
        super.onStart()
    }

    override fun onResume() {
        NetworkMonitorLog.info("MainActivity.onResume")
        super.onResume()
    }

    override fun onPause() {
        NetworkMonitorLog.info("MainActivity.onPause")
        super.onPause()
    }

    override fun onStop() {
        NetworkMonitorLog.info("MainActivity.onStop")
        super.onStop()
    }

    override fun onDestroy() {
        NetworkMonitorLog.info("MainActivity.onDestroy")
        super.onDestroy()
    }
}
