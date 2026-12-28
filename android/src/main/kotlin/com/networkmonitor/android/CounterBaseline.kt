package com.networkmonitor.android

/**
 * Décide comment recaler la base du jour quand les compteurs d'interface
 * changent entre deux relevés.
 *
 * Comparer des sommes ne suffit pas : la disparition d'une interface (VPN
 * coupé, tethering USB débranché) fait baisser la somme alors qu'aucun compteur
 * n'a été remis à zéro. Seule une baisse sur un ensemble d'interfaces inchangé
 * traduit un vrai redémarrage.
 */
object CounterBaseline {
    /**
     * `reset` : compteurs réellement remis à zéro, la journée doit être
     * archivée et la base repartir de zéro. Sinon `removed*`/`added*` portent
     * les octets des interfaces disparues/apparues, à retirer/ajouter à la
     * base du jour pour que le total depuis minuit reste exact.
     */
    data class Decision(
        val reset: Boolean,
        val removedRx: Long = 0L,
        val removedTx: Long = 0L,
        val addedRx: Long = 0L,
        val addedTx: Long = 0L,
    ) {
        val adjust: Boolean
            get() = !reset && (removedRx + removedTx + addedRx + addedTx > 0L)
    }

    val NONE = Decision(reset = false)

    /**
     * Écarts entre deux relevés. Un compteur qui recule est une remise à zéro
     * (redémarrage ou recréation d'interface) : la valeur courante représente
     * alors les octets écoulés depuis la remise à zéro.
     */
    fun deltas(
        previous: Map<String, Pair<Long, Long>>?,
        current: Map<String, Pair<Long, Long>>,
    ): Map<String, Pair<Long, Long>> {
        if (previous == null) return emptyMap()
        val out = LinkedHashMap<String, Pair<Long, Long>>()
        for ((name, value) in current) {
            val prev = previous[name] ?: continue
            val rx = if (value.first >= prev.first) value.first - prev.first else value.first
            val tx = if (value.second >= prev.second) value.second - prev.second else value.second
            out[name] = Pair(maxOf(rx, 0L), maxOf(tx, 0L))
        }
        return out
    }

    /**
     * Compteurs repartis de zéro depuis la base persistée : la base vient d'un
     * autre processus (redémarrage de l'appareil) et n'a plus de sens. Les
     * valeurs négatives signalent une base absente, pas un redémarrage.
     */
    fun rebased(device: Pair<Long, Long>, base: Pair<Long, Long>): Boolean {
        if (base.first < 0L || base.second < 0L) return false
        return device.first < base.first || device.second < base.second
    }

    fun decide(
        previous: Map<String, Pair<Long, Long>>?,
        current: Map<String, Pair<Long, Long>>,
    ): Decision {
        if (previous == null || previous.isEmpty()) return NONE
        val removed = previous.keys - current.keys
        val added = current.keys - previous.keys
        if (removed.isEmpty() && added.isEmpty()) {
            val regressed = current.any { (name, value) ->
                val prev = previous[name] ?: return@any false
                value.first < prev.first || value.second < prev.second
            }
            return if (regressed) Decision(reset = true) else NONE
        }
        var removedRx = 0L
        var removedTx = 0L
        for (name in removed) {
            val prev = previous[name] ?: continue
            removedRx += maxOf(prev.first, 0L)
            removedTx += maxOf(prev.second, 0L)
        }
        var addedRx = 0L
        var addedTx = 0L
        for (name in added) {
            val value = current[name] ?: continue
            addedRx += maxOf(value.first, 0L)
            addedTx += maxOf(value.second, 0L)
        }
        return Decision(
            reset = false,
            removedRx = removedRx,
            removedTx = removedTx,
            addedRx = addedRx,
            addedTx = addedTx,
        )
    }
}
