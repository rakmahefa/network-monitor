package com.networkmonitor.android

import android.content.Intent

/** Cible d'ouverture demandée par une notification (extra `open=quota`). */
object OpenTarget {
    @Volatile
    private var pending: String = ""

    fun offer(intent: Intent?) {
        val open = intent?.getStringExtra("open")?.trim().orEmpty()
        if (open.isNotEmpty()) pending = open
    }

    fun take(): String {
        val value = pending
        pending = ""
        return value
    }
}
