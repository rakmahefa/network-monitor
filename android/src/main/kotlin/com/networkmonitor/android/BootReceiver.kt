package com.networkmonitor.android

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/**
 * Relance le suivi continu au démarrage de l'appareil si l'utilisateur l'a
 * activé. Meilleur effort : certains constructeurs bloquent le démarrage
 * automatique sauf autorisation explicite.
 */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        val action = intent?.action ?: return
        if (action != Intent.ACTION_BOOT_COMPLETED && action != Intent.ACTION_MY_PACKAGE_REPLACED) return
        try {
            val app = context.applicationContext
            val store = MonitorRuntime.store(app)
            if (Alerts.continuousEnabled(store)) {
                MonitorService.start(app)
            }
        } catch (error: Throwable) {
            NetworkMonitorLog.error("BootReceiver: démarrage impossible", error)
        }
    }
}
