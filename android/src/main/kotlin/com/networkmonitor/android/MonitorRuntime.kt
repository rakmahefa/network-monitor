package com.networkmonitor.android

import android.content.Context

/**
 * État partagé du processus : un seul collecteur pour l'interface et le
 * service de suivi continu.
 */
object MonitorRuntime {
    private val lock = Any()
    private var sharedStore: ContractStore? = null
    private var sharedCollector: AndroidCollector? = null

    @Volatile
    var serviceActive: Boolean = false
        private set

    fun store(context: Context): ContractStore {
        val app = context.applicationContext
        synchronized(lock) {
            val existing = sharedStore
            if (existing != null) return existing
            val created = ContractStore(app)
            sharedStore = created
            return created
        }
    }

    fun collector(context: Context): AndroidCollector {
        val app = context.applicationContext
        synchronized(lock) {
            val existing = sharedCollector
            if (existing != null) return existing
            val store = sharedStore ?: ContractStore(app).also { sharedStore = it }
            val created = AndroidCollector(app, store)
            sharedCollector = created
            return created
        }
    }

    fun markService(active: Boolean) {
        serviceActive = active
    }
}
