package com.networkmonitor.android

import java.util.TreeMap

/**
 * Agrégation des totaux quotidiens en mois pour l'onglet Historique.
 *
 * Le mois courant est toujours présent, même à zéro : l'interface lit le
 * dernier mois de la liste comme « Ce mois » et ne doit donc jamais afficher
 * un autre mois sous ce libellé (installation récente, téléphone hors réseau
 * depuis le 1er du mois).
 */
internal object MonthHistory {
    /** Nombre de mois affichés par l'interface (« 12 derniers mois »). */
    const val LIMIT = 12

    fun buckets(
        byDay: Map<String, Pair<Long, Long>>,
        today: String,
        limit: Int = LIMIT,
    ): List<Bucket> {
        val merged = TreeMap<String, Pair<Long, Long>>()
        for ((day, value) in byDay) {
            if (day.length < 7) continue
            val key = day.substring(0, 7)
            val previous = merged[key] ?: Pair(0L, 0L)
            merged[key] = Pair(previous.first + value.first, previous.second + value.second)
        }
        if (today.length >= 7) merged.putIfAbsent(today.substring(0, 7), Pair(0L, 0L))
        val list = merged.map { (key, value) -> bucket(key, value) }
        return if (list.size > limit) list.takeLast(limit) else list
    }

    private fun bucket(key: String, value: Pair<Long, Long>): Bucket {
        val month = key.substring(5, 7).toIntOrNull() ?: 1
        val name = CalendarUtil.MONTHS.getOrElse(month - 1) { "" }.take(4)
        return Bucket(name, value.first, value.second)
    }
}
