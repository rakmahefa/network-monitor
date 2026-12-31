package com.networkmonitor.android

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class TrafficModelTest {
    @Test
    fun replaceDaysReplacesCoveredDaysAndKeepsOlderHistory() {
        val model = TrafficModel()
        model.load(
            TrafficStore(
                hours = listOf(
                    TrafficBucket(
                        "2026-12-20T10",
                        listOf(TrafficFact("Ancien", "Hors Wi-Fi", "wlan0", 10L, 5L)),
                    ),
                    TrafficBucket(
                        "2026-12-19T08",
                        listOf(TrafficFact("Veille", "Hors Wi-Fi", "wlan0", 20L, 10L)),
                    ),
                ),
                days = listOf(
                    TrafficBucket(
                        "2026-12-20",
                        listOf(TrafficFact("Ancien", "Hors Wi-Fi", "wlan0", 10L, 5L)),
                    ),
                    TrafficBucket(
                        "2026-12-18",
                        listOf(TrafficFact("Archive", "Hors Wi-Fi", "wlan0", 30L, 15L)),
                    ),
                ),
            ),
        )
        val before = model.revision
        model.replaceDays(
            coveredDays = setOf("2026-12-19", "2026-12-20"),
            dayFacts = mapOf(
                "2026-12-20" to listOf(
                    TrafficFact("Firefox", "Maison", "wlan0", 1000L, 100L),
                    TrafficFact("Non attribué", "Maison", "wlan0", 200L, 20L),
                ),
            ),
            hourFacts = mapOf(
                "2026-12-20T10" to listOf(
                    TrafficFact("Firefox", "Maison", "wlan0", 1000L, 100L),
                    TrafficFact("Non attribué", "Maison", "wlan0", 200L, 20L),
                ),
            ),
        )

        assertTrue(model.revision > before)
        // La veille couverte sans trafic est vidée, pas laissée avec l'ancien relevé.
        assertTrue(model.days["2026-12-19"] == null)
        assertTrue(model.hours["2026-12-19T08"] == null)
        assertEquals(
            mapOf(Triple("Firefox", "Maison", "wlan0") to Pair(1000L, 100L)),
            model.days["2026-12-20"]?.get(Triple("Firefox", "Maison", "wlan0"))?.let {
                mapOf(Triple("Firefox", "Maison", "wlan0") to Pair(it.rx, it.tx))
            },
        )
        assertEquals(
            Pair(1000L, 100L),
            model.hours["2026-12-20T10"]?.get(Triple("Firefox", "Maison", "wlan0"))
                ?.let { Pair(it.rx, it.tx) },
        )
        assertTrue(model.days["2026-12-18"]?.isNotEmpty() == true)
    }

    @Test
    fun replaceDaysKeepsOffWifiFactsWhileBucketsRewriteWifi() {
        val model = TrafficModel()
        model.load(
            TrafficStore(
                hours = listOf(
                    TrafficBucket(
                        "2026-12-21T09",
                        listOf(
                            TrafficFact("Non attribué", "Hors Wi-Fi", "eth0", 900L, 100L),
                            TrafficFact("Firefox", "Maison", "wlan0", 10L, 1L),
                        ),
                    ),
                ),
                days = listOf(
                    TrafficBucket(
                        "2026-12-21",
                        listOf(
                            TrafficFact("Non attribué", "Hors Wi-Fi", "eth0", 900L, 100L),
                            TrafficFact("Firefox", "Maison", "wlan0", 10L, 1L),
                        ),
                    ),
                ),
            ),
        )
        model.replaceDays(
            coveredDays = setOf("2026-12-21"),
            dayFacts = mapOf(
                "2026-12-21" to listOf(TrafficFact("Firefox", "Maison", "wlan0", 5000L, 500L)),
            ),
            hourFacts = mapOf(
                "2026-12-21T09" to listOf(TrafficFact("Firefox", "Maison", "wlan0", 5000L, 500L)),
            ),
            preserveNetworks = setOf("Hors Wi-Fi"),
        )

        val day = model.days["2026-12-21"].orEmpty()
        assertEquals(Pair(900L, 100L), day[Triple("Non attribué", "Hors Wi-Fi", "eth0")]?.let { Pair(it.rx, it.tx) })
        // Le fait Wi-Fi est remplacé par le bucket, pas additionné à l'ancien.
        assertEquals(Pair(5000L, 500L), day[Triple("Firefox", "Maison", "wlan0")]?.let { Pair(it.rx, it.tx) })
        assertEquals(2, day.size)

        val hour = model.hours["2026-12-21T09"].orEmpty()
        assertEquals(Pair(900L, 100L), hour[Triple("Non attribué", "Hors Wi-Fi", "eth0")]?.let { Pair(it.rx, it.tx) })
        assertEquals(Pair(5000L, 500L), hour[Triple("Firefox", "Maison", "wlan0")]?.let { Pair(it.rx, it.tx) })
    }

    @Test
    fun replaceDaysIgnoresFactsOutsideCoveredDays() {
        val model = TrafficModel()
        model.load(
            TrafficStore(
                hours = listOf(
                    TrafficBucket(
                        "2026-12-21T23",
                        listOf(TrafficFact("Firefox", "Maison", "wlan0", 1000L, 100L)),
                    ),
                ),
                days = listOf(
                    TrafficBucket(
                        "2026-12-21",
                        listOf(TrafficFact("Firefox", "Maison", "wlan0", 1000L, 100L)),
                    ),
                ),
            ),
        )
        // Le cache NetworkStats porte la veille et le jour courant : seuls les
        // jours de `coveredDays` doivent être réécrits, la veille reste intacte.
        repeat(3) {
            model.replaceDays(
                coveredDays = setOf("2026-12-22"),
                dayFacts = mapOf(
                    "2026-12-21" to listOf(TrafficFact("Firefox", "Maison", "wlan0", 1000L, 100L)),
                    "2026-12-22" to listOf(TrafficFact("Firefox", "Maison", "wlan0", 2000L, 200L)),
                ),
                hourFacts = mapOf(
                    "2026-12-21T23" to listOf(TrafficFact("Firefox", "Maison", "wlan0", 1000L, 100L)),
                    "2026-12-22T09" to listOf(TrafficFact("Firefox", "Maison", "wlan0", 2000L, 200L)),
                ),
            )
        }

        val yesterday = model.days["2026-12-21"].orEmpty()
        assertEquals(
            Pair(1000L, 100L),
            yesterday[Triple("Firefox", "Maison", "wlan0")]?.let { Pair(it.rx, it.tx) },
        )
        val yesterdayHour = model.hours["2026-12-21T23"].orEmpty()
        assertEquals(
            Pair(1000L, 100L),
            yesterdayHour[Triple("Firefox", "Maison", "wlan0")]?.let { Pair(it.rx, it.tx) },
        )
        // Le jour couvert est remplacé par le bucket, pas additionné à chaque passage.
        val today = model.days["2026-12-22"].orEmpty()
        assertEquals(
            Pair(2000L, 200L),
            today[Triple("Firefox", "Maison", "wlan0")]?.let { Pair(it.rx, it.tx) },
        )
        val todayHour = model.hours["2026-12-22T09"].orEmpty()
        assertEquals(
            Pair(2000L, 200L),
            todayHour[Triple("Firefox", "Maison", "wlan0")]?.let { Pair(it.rx, it.tx) },
        )
    }

    private fun bucketArray(cells: Map<Triple<String, String, String>, TrafficFact>): JSONArray {
        val array = JSONArray()
        for (fact in cells.values.sortedWith(
            compareBy<TrafficFact> { it.app }.thenBy { it.network }.thenBy { it.iface }
        )) {
            array.put(
                JSONObject()
                    .put("app", fact.app)
                    .put("network", fact.network)
                    .put("iface", fact.iface)
                    .put("rx", fact.rx)
                    .put("tx", fact.tx),
            )
        }
        return array
    }

    /** Document de référence : réencodage complet, comme avant le cache. */
    private fun fullReencode(model: TrafficModel): JSONObject {
        val hoursJson = JSONObject()
        for ((key, cells) in model.hours) hoursJson.put(key, bucketArray(cells))
        val daysJson = JSONObject()
        for ((key, cells) in model.days) daysJson.put(key, bucketArray(cells))
        return JSONObject()
            .put("version", 1)
            .put("kind", "traffic-store")
            .put("ts", "x")
            .put("retention_days", 90)
            .put("hours", hoursJson)
            .put("days", daysJson)
    }

    /** `toJsonText` doit produire exactement le document du réencodage complet. */
    private fun assertSameDocument(model: TrafficModel, today: String) {
        val parsed = JSONObject(model.toJsonText(today))
        val expected = fullReencode(model)
        assertEquals(expected.getInt("version"), parsed.getInt("version"))
        assertEquals(expected.getString("kind"), parsed.getString("kind"))
        assertEquals(expected.getInt("retention_days"), parsed.getInt("retention_days"))
        assertTrue(parsed.get("ts") is String && parsed.getString("ts").isNotEmpty())
        assertTrue(expected.getJSONObject("hours").similar(parsed.getJSONObject("hours")))
        assertTrue(expected.getJSONObject("days").similar(parsed.getJSONObject("days")))
    }

    private fun model(days: Int, apps: Int): TrafficModel {
        val model = TrafficModel()
        val store = TrafficStore(
            hours = (0 until days).flatMap { dayIndex ->
                val day = CalendarUtil.formatDay(
                    (CalendarUtil.parseDay("2026-12-20") ?: 0L) - dayIndex,
                )
                (0 until 24).map { hour ->
                    TrafficBucket(
                        CalendarUtil.hourKey(day, hour),
                        (0 until apps).map { app ->
                            TrafficFact("App $app", "Maison", "wlan0", 1000L + app, 100L + app)
                        },
                    )
                }
            },
            days = (0 until days).map { dayIndex ->
                val day = CalendarUtil.formatDay(
                    (CalendarUtil.parseDay("2026-12-20") ?: 0L) - dayIndex,
                )
                TrafficBucket(
                    day,
                    (0 until apps).map { app ->
                        TrafficFact("App $app", "Maison", "wlan0", 24000L + app, 2400L + app)
                    },
                )
            },
        )
        model.load(store)
        return model
    }

    @Test
    fun toJsonTextMatchesFullReencodeAfterEachMutation() {
        val model = TrafficModel()
        model.load(
            TrafficStore(
                hours = listOf(
                    TrafficBucket(
                        "2026-12-20T10",
                        listOf(TrafficFact("Firefox", "Maison", "wlan0", 10L, 5L)),
                    ),
                ),
                days = listOf(
                    TrafficBucket(
                        "2026-12-20",
                        listOf(TrafficFact("Firefox", "Maison", "wlan0", 10L, 5L)),
                    ),
                ),
            ),
        )
        assertSameDocument(model, "2026-12-20")

        model.add("Firefox", "Maison", "wlan0", 100L, 10L, System.currentTimeMillis())
        assertSameDocument(model, "2026-12-20")

        model.replaceDays(
            coveredDays = setOf("2026-12-20"),
            dayFacts = mapOf(
                "2026-12-20" to listOf(
                    TrafficFact("Firefox", "Maison", "wlan0", 900L, 90L),
                    TrafficFact("Non attribué", "Maison", "wlan0", 50L, 5L),
                ),
            ),
            hourFacts = mapOf(
                "2026-12-20T10" to listOf(
                    TrafficFact("Firefox", "Maison", "wlan0", 900L, 90L),
                ),
            ),
        )
        assertSameDocument(model, "2026-12-20")
    }

    @Test
    fun toJsonTextKeepsOnlyMutatedBucketsEncoded() {
        val model = model(days = 90, apps = 20)
        val today = "2026-12-20"
        // Premier appel : tous les seaux sont encodés et mis en cache.
        model.toJsonText(today)
        assertSameDocument(model, today)

        // Une seule écriture sale un seau d'heure et un seau de jour.
        model.add("Firefox", "Maison", "wlan0", 7L, 3L, System.currentTimeMillis())
        assertSameDocument(model, today)

        // Le prune retire les seaux trop anciens du texte comme du document.
        model.prune(today)
        assertSameDocument(model, today)
        assertTrue(model.hours.keys.all { it.substring(0, 10) >= "2026-09-22" })
    }

    @Test
    fun toJsonTextRoundTripsThroughTheContractParser() {
        val model = model(days = 3, apps = 3)
        model.add("Firefox", "Maison", "wlan0", 7L, 3L, System.currentTimeMillis())
        val text = model.toJsonText("2026-12-20")
        val parsed = TrafficStore.parse(JSONObject(text))
        assertEquals("", parsed.error)
        assertEquals(model.hours.keys.toList(), parsed.hours.map { it.key })
        assertEquals(model.days.keys.toList(), parsed.days.map { it.key })
        for (bucket in parsed.hours) {
            val cells = model.hours.getValue(bucket.key)
            assertEquals(cells.size, bucket.facts.size)
            for (fact in bucket.facts) {
                val original = cells.getValue(Triple(fact.app, fact.network, fact.iface))
                assertEquals(original.rx, fact.rx)
                assertEquals(original.tx, fact.tx)
            }
        }
    }

    @Test
    fun toJsonTextAvoidsReencodingUnchangedBuckets() {
        val model = model(days = 90, apps = 20)
        val today = "2026-12-20"
        val momentMs = System.currentTimeMillis()
        model.add("Firefox", "Maison", "wlan0", 1L, 1L, momentMs)

        repeat(5) {
            model.toJsonText(today)
            fullReencode(model)
        }

        val cached = LongArray(20) {
            val start = System.nanoTime()
            model.toJsonText(today)
            System.nanoTime() - start
        }.sorted()
        val full = LongArray(20) {
            val start = System.nanoTime()
            fullReencode(model).toString()
            System.nanoTime() - start
        }.sorted()

        val cachedMedian = cached[cached.size / 2]
        val fullMedian = full[full.size / 2]
        println(
            "toJsonText : ${cachedMedian / 1000} µs, réencodage complet : " +
                "${fullMedian / 1000} µs, ${model.hours.size} heures, " +
                "${model.hours.size * 20 + model.days.size * 20} cellules",
        )
        assertTrue(
            "cache ($cachedMedian ns) devrait être bien plus rapide que $fullMedian ns",
            cachedMedian * 5 < fullMedian,
        )
    }
}
