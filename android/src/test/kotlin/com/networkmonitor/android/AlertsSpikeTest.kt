package com.networkmonitor.android

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AlertsSpikeTest {
    @Test
    fun legacySpikeEventParsesWithoutAttributionFields() {
        val event = parseAlertEvent(
            JSONObject(
                """{"ts":"2026-12-21T10:15:00+01:00","type":"spike","down_bps":2048,"up_bps":0,"threshold_mb_s":3.0}""",
            ),
        )!!
        assertEquals("2026-12-21", event.day)
        assertEquals("", event.app)
        assertEquals(0L, event.pid)
        assertEquals("", event.attribution)
        assertEquals("↓ 2,0 Ko/s · ↑ 0 o/s", event.detail(false))
        assertEquals("↓ 2,0 Ko/s · ↑ 0 o/s (seuil 3 Mo/s)", event.detail(true))
    }

    @Test
    fun spikeEventShowsSocketOrForegroundAttribution() {
        val socket = parseAlertEvent(
            JSONObject(
                """{"ts":"2026-12-21T10:15:00+01:00","type":"spike","down_bps":2048,"up_bps":0,"threshold_mb_s":3.0,"app":"firefox","pid":1234,"attribution":"socket"}""",
            ),
        )!!
        assertTrue(socket.detail(false).endsWith(" · Principal contributeur : firefox (PID 1234)"))
        assertEquals(1234L, socket.pid)

        val foreground = parseAlertEvent(
            JSONObject(
                """{"ts":"2026-12-21T10:15:00+01:00","type":"spike","down_bps":2048,"up_bps":0,"threshold_mb_s":3.0,"app":"YouTube","attribution":"foreground"}""",
            ),
        )!!
        assertTrue(
            foreground.detail(true)
                .endsWith(" · Application au premier plan : YouTube (indicatif)"),
        )

        val unknown = parseAlertEvent(
            JSONObject(
                """{"ts":"2026-12-21T10:15:00+01:00","type":"spike","down_bps":2048,"up_bps":0,"threshold_mb_s":3.0,"attribution":"unknown"}""",
            ),
        )!!
        assertTrue(unknown.detail(false).endsWith(" · Attribution : non attribuée"))
        assertNull(parseAlertEvent(JSONObject("""{"ts":"","type":"spike"}""")))
    }

    @Test
    fun spikeBodyIsMultiLineAndHonestAboutAttribution() {
        val known = Alerts.spikeBody(
            downBps = 2.0 * 1024 * 1024,
            upBps = 512.0 * 1024,
            thresholdMbS = 3.0,
            app = "YouTube",
            attribution = "foreground",
        )
        assertEquals(
            listOf(
                "↓ 2,0 Mo/s · ↑ 512,0 Ko/s (seuil 3,0 Mo/s)",
                "Application au premier plan : YouTube (indicatif)",
            ),
            known.split("\n"),
        )
        val unknown = Alerts.spikeBody(1024.0, 0.0, 1.5)
        assertEquals(
            listOf(
                "↓ 1,0 Ko/s · ↑ 0 o/s (seuil 1,5 Mo/s)",
                "Attribution : non attribuée",
            ),
            unknown.split("\n"),
        )
    }

    @Test
    fun latestForegroundIgnoresOwnPackageAndKeepsNewest() {
        val events = listOf(
            Pair(100L, "com.android.chrome"),
            Pair(200L, "com.networkmonitor.android"),
            Pair(150L, "org.mozilla.firefox"),
            Pair(120L, "com.android.chrome"),
        )
        assertEquals(
            Pair(150L, "org.mozilla.firefox"),
            Attribution.latestForeground(events, "com.networkmonitor.android"),
        )
        assertNull(Attribution.latestForeground(emptyList(), "com.networkmonitor.android"))
        assertNull(
            Attribution.latestForeground(
                listOf(Pair(300L, "com.networkmonitor.android")),
                "com.networkmonitor.android",
            ),
        )
    }
}
