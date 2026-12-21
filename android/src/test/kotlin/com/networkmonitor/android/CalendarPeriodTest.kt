package com.networkmonitor.android

import org.junit.Assert.assertEquals
import org.junit.Test

class CalendarPeriodTest {
    @Test
    fun periodWindowIsCalendarAndCurrentPeriodOnly() {
        // Mercredi 16 décembre 2026 : lundi 14 → mercredi 16.
        assertEquals(
            listOf("2026-12-16", "2026-12-15", "2026-12-14"),
            CalendarUtil.periodWindow("2026-12-16", 7),
        )
        // Lundi : un seul jour dans la semaine en cours.
        assertEquals(listOf("2026-12-21"), CalendarUtil.periodWindow("2026-12-21", 7))
        // Le 1er du mois : un seul jour.
        assertEquals(listOf("2026-12-01"), CalendarUtil.periodWindow("2026-12-01", 30))
        // Le 31 : le 1er du mois est inclus.
        val month = CalendarUtil.periodWindow("2026-12-31", 30)
        assertEquals(31, month.size)
        assertEquals("2026-12-31", month.first())
        assertEquals("2026-12-01", month.last())
        // La fenêtre glissante reste disponible pour « hier ».
        assertEquals(7, CalendarUtil.calendarWindow("2026-12-13", 7).size)
    }
}
