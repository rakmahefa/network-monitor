package com.networkmonitor.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class AlertsQuotaTest {
    private fun doc(
        consumed: Long,
        limit: Long = 1000L,
        period: String = "month",
        start: String = "2026-12-01",
        end: String = "2026-12-31",
        enabled: Boolean = true,
        error: String = "",
    ) = QuotaSnapshot(
        enabled = enabled,
        bytes = limit,
        consumed = consumed,
        period = period,
        start = start,
        end = end,
        interfaceName = "",
        error = error,
    )

    @Test
    fun crossingNinetyWarnsOnceThenHundredExceeds() {
        var (state, actions) = Alerts.evaluateQuota(doc(890L), QuotaNotifyState(), "2026-12-21")
        assertTrue(actions.isEmpty())

        val warned = Alerts.evaluateQuota(doc(900L), state, "2026-12-21")
        state = warned.first
        actions = warned.second
        assertEquals(listOf("quota_warning"), actions.map { it.type })
        assertEquals(90L, actions[0].percent)
        assertTrue(state.warned)

        val repeat = Alerts.evaluateQuota(doc(950L), state, "2026-12-21")
        state = repeat.first
        assertTrue(repeat.second.isEmpty())

        val exceeded = Alerts.evaluateQuota(doc(1000L), state, "2026-12-21")
        state = exceeded.first
        assertEquals(listOf("quota_exceeded"), exceeded.second.map { it.type })
        assertEquals(100L, exceeded.second[0].percent)
        assertTrue(state.warned)
        assertTrue(state.exceeded)
        assertTrue(Alerts.evaluateQuota(doc(1050L), state, "2026-12-21").second.isEmpty())
    }

    @Test
    fun directJumpOverHundredOnlyExceeds() {
        val (state, actions) = Alerts.evaluateQuota(doc(1200L), QuotaNotifyState(), "2026-12-21")
        assertEquals(listOf("quota_exceeded"), actions.map { it.type })
        assertFalse(state.warned)
        assertEquals(200L, actions[0].over)
    }

    @Test
    fun periodChangeResetsAlerts() {
        val first = Alerts.evaluateQuota(doc(1000L), QuotaNotifyState(), "2026-12-21").first
        val next = Alerts.evaluateQuota(
            doc(950L, start = "2027-01-01", end = "2027-01-31"),
            first,
            "2026-12-21",
        )
        assertEquals(listOf("quota_warning"), next.second.map { it.type })
        assertEquals("month|2027-01-01|2027-01-31", next.first.key)
    }

    @Test
    fun dailyReminderOncePerDayWhenEnabled() {
        val first = Alerts.evaluateQuota(doc(1000L), QuotaNotifyState(), "2026-12-21").first
        val nextDay = Alerts.evaluateQuota(doc(1100L), first, "2026-12-22")
        assertEquals(listOf("quota_reminder"), nextDay.second.map { it.type })
        assertTrue(Alerts.evaluateQuota(doc(1200L), nextDay.first, "2026-12-22").second.isEmpty())
        val dayAfter = Alerts.evaluateQuota(doc(1200L), nextDay.first, "2026-12-23")
        assertEquals(listOf("quota_reminder"), dayAfter.second.map { it.type })
        val disabled = Alerts.evaluateQuota(
            doc(1100L),
            first,
            "2026-12-22",
            reminderEnabled = false,
        )
        assertTrue(disabled.second.isEmpty())
    }

    @Test
    fun disabledOrErrorClearsStateAndRequestsClear() {
        val first = Alerts.evaluateQuota(doc(1000L), QuotaNotifyState(), "2026-12-21").first
        val cleared = Alerts.evaluateQuota(doc(1000L, enabled = false), first, "2026-12-21")
        assertEquals(listOf("clear"), cleared.second.map { it.type })
        assertEquals("", cleared.first.key)
        assertFalse(cleared.first.exceeded)
        assertTrue(
            Alerts.evaluateQuota(doc(1000L, enabled = false), cleared.first, "2026-12-21")
                .second
                .isEmpty(),
        )
        val error = Alerts.evaluateQuota(doc(1000L, error = "vnstat indisponible"), first, "2026-12-21")
        assertEquals(listOf("clear"), error.second.map { it.type })
    }

    @Test
    fun alertsDisabledSuppressesEverything() {
        val result = Alerts.evaluateQuota(
            doc(1200L),
            QuotaNotifyState(),
            "2026-12-21",
            alertsEnabled = false,
        )
        assertTrue(result.second.isEmpty())
    }

    @Test
    fun summaryBodyReportsActiveNetworkAndQuota() {
        val body = Alerts.summaryBody(doc(500L), "Maison", 700L, 300L, 0L, "10:30")
        assertEquals(
            listOf(
                "Maison : 700 o",
                "Mobile : 300 o",
                "Partage Wi-Fi : 0 o",
                "Quota : 50 % · reste 500 o",
                "Dernier relevé : 10:30",
            ),
            body.split("\n"),
        )
        val mobile = Alerts.summaryBody(doc(500L), "Données mobiles", 300L, 300L, 0L, "10:30")
        assertEquals(
            listOf(
                "Données mobiles : 300 o",
                "Partage Wi-Fi : 0 o",
                "Quota : 50 % · reste 500 o",
                "Dernier relevé : 10:30",
            ),
            mobile.split("\n"),
        )
        for (label in listOf("SSID masqué", "Hors Wi-Fi")) {
            val lines = Alerts.summaryBody(doc(500L), label, 40L, 300L, 0L, "10:30").split("\n")
            assertEquals("$label : 40 o", lines[0])
            assertEquals("Mobile : 300 o", lines[1])
        }
        val exceeded = Alerts.summaryBody(doc(1200L), "Hors Wi-Fi", 0L, 0L, 0L, "10:30")
        assertTrue(exceeded.contains("Quota dépassé : 120 %"))
        val unavailable = Alerts.summaryBody(
            doc(500L),
            "Hors Wi-Fi",
            0L,
            0L,
            0L,
            "10:30",
            sharedError = "mesure indisponible",
        )
        assertEquals("Partage Wi-Fi : indisponible", unavailable.split("\n")[2])
    }
}
