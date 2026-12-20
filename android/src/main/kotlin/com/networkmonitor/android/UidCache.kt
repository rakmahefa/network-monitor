package com.networkmonitor.android

/**
 * Cache court de la liste des UID installés.
 *
 * `PackageManager.getInstalledApplications()` matérialise toutes les
 * `ApplicationInfo` : cet appel binder n'a pas sa place à chaque snapshot.
 * La liste ne change qu'à l'installation ou à la désinstallation ; un cache de
 * 60 s suffit et `invalidate()` couvre les changements connus.
 */
class UidCache(private val ttlMs: Long = 60_000L) {
    private var uids: IntArray = IntArray(0)
    private var loadedAtMs: Long? = null

    fun get(nowMs: Long, load: () -> IntArray): IntArray {
        val at = loadedAtMs
        if (at != null && nowMs - at < ttlMs) return uids
        uids = load()
        loadedAtMs = nowMs
        return uids
    }

    fun invalidate() {
        loadedAtMs = null
    }
}
