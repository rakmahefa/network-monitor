package com.networkmonitor.android

/**
 * Fusion des totaux par application entre buckets `NetworkStats` et faits
 * mesurés depuis `TrafficStats`.
 *
 * Les buckets ne couvrent que Wi-Fi et mobile : les octets Ethernet/USB du jour
 * vivent uniquement dans `traffic.json`. Remplacer les totaux par les seuls
 * buckets effacerait donc cette part à chaque rafraîchissement (60 s), alors que
 * `traffic.json` la conserve (`preserveNetworks`).
 */
object AppTotals {
    /** Faits du jour mesurés sur un transport que les buckets ne couvrent pas. */
    fun uncovered(
        dayFacts: Collection<TrafficFact>,
        coveredIface: (String) -> Boolean,
    ): List<TrafficFact> = dayFacts.filter { fact ->
        fact.rx + fact.tx > 0L &&
            fact.app != TrafficStore.APP_OTHER &&
            !coveredIface(fact.iface)
    }

    fun merge(
        bucketApps: Map<String, Pair<Long, Long>>,
        dayFacts: Collection<TrafficFact>,
        coveredIface: (String) -> Boolean,
    ): Map<String, Pair<Long, Long>> {
        val out = LinkedHashMap(bucketApps)
        for (fact in uncovered(dayFacts, coveredIface)) {
            add(out, fact.app, fact.rx, fact.tx)
        }
        return out
    }

    fun mergeHours(
        bucketHours: Map<Int, Map<String, Pair<Long, Long>>>,
        hourFacts: Map<Int, Collection<TrafficFact>>,
        coveredIface: (String) -> Boolean,
    ): MutableMap<Int, MutableMap<String, Pair<Long, Long>>> {
        val out = HashMap<Int, MutableMap<String, Pair<Long, Long>>>()
        for ((hour, apps) in bucketHours) out[hour] = HashMap(apps)
        for ((hour, facts) in hourFacts) {
            for (fact in uncovered(facts, coveredIface)) {
                add(out.getOrPut(hour) { HashMap() }, fact.app, fact.rx, fact.tx)
            }
        }
        return out
    }

    /**
     * Heures de tous les jours du cache, faits non couverts fusionnés.
     *
     * Les jours passés suivent la même règle que `today` : les buckets seuls ne
     * contiennent pas les octets Ethernet/USB, donc les remplacer tels quels
     * effacerait définitivement cette part de `app-hours.json`.
     */
    fun mergeCachedHours(
        today: String,
        bucketHours: Map<String, Map<Int, Map<String, Pair<Long, Long>>>>,
        hours: Map<String, Map<Triple<String, String, String>, TrafficFact>>,
        coveredIface: (String) -> Boolean,
    ): Map<String, MutableMap<Int, MutableMap<String, Pair<Long, Long>>>> {
        val out = HashMap<String, MutableMap<Int, MutableMap<String, Pair<Long, Long>>>>()
        for (day in bucketHours.keys + today) {
            out[day] = mergeHours(bucketHours[day] ?: emptyMap(), factsByHour(hours, day), coveredIface)
        }
        return out
    }

    /** Faits d'un jour rangés par heure locale, à partir des seaux `traffic.json`. */
    fun factsByHour(
        hours: Map<String, Map<Triple<String, String, String>, TrafficFact>>,
        day: String,
    ): Map<Int, List<TrafficFact>> {
        val out = HashMap<Int, MutableList<TrafficFact>>()
        val prefix = "$day" + "T"
        for ((key, facts) in hours) {
            if (!key.startsWith(prefix)) continue
            val hour = key.substring(prefix.length).toIntOrNull() ?: continue
            out.getOrPut(hour) { ArrayList() }.addAll(facts.values)
        }
        return out
    }

    private fun add(target: MutableMap<String, Pair<Long, Long>>, app: String, rx: Long, tx: Long) {
        val previous = target[app] ?: Pair(0L, 0L)
        target[app] = Pair(previous.first + rx, previous.second + tx)
    }
}
