package com.networkmonitor.android

import java.util.Calendar
import java.util.Locale

/** Dates civiles, fenêtres calendaires et libellés français (mêmes règles que Rust). */
object CalendarUtil {
    val MONTHS = arrayOf(
        "janvier", "février", "mars", "avril", "mai", "juin",
        "juillet", "août", "septembre", "octobre", "novembre", "décembre",
    )

    fun daysFromCivil(yearIn: Long, month: Long, day: Long): Long {
        val year = if (month <= 2) yearIn - 1 else yearIn
        val era = (if (year >= 0) year else year - 399) / 400
        val yoe = year - era * 400
        val mp = (month + 9) % 12
        val doy = (153 * mp + 2) / 5 + day - 1
        val doe = yoe * 365 + yoe / 4 - yoe / 100 + doy
        return era * 146097 + doe - 719468
    }

    fun civilFromDays(days: Long): Triple<Long, Long, Long> {
        val z = days + 719468
        val era = (if (z >= 0) z else z - 146096) / 146097
        val doe = z - era * 146097
        val yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365
        val year = yoe + era * 400
        val doy = doe - (365 * yoe + yoe / 4 - yoe / 100)
        val mp = (5 * doy + 2) / 153
        val day = doy - (153 * mp + 2) / 5 + 1
        val month = if (mp < 10) mp + 3 else mp - 9
        return Triple(if (month <= 2) year + 1 else year, month, day)
    }

    fun parseDay(day: String): Long? {
        val parts = day.split('-')
        if (parts.size != 3) return null
        val year = parts[0].toLongOrNull() ?: return null
        val month = parts[1].toLongOrNull() ?: return null
        val date = parts[2].toLongOrNull() ?: return null
        if (month !in 1..12 || date !in 1..31) return null
        return daysFromCivil(year, month, date)
    }

    fun formatDay(days: Long): String {
        val (year, month, day) = civilFromDays(days)
        return String.format(Locale.US, "%04d-%02d-%02d", year, month, day)
    }

    fun addDays(day: String, delta: Long): String? {
        val base = parseDay(day) ?: return null
        return formatDay(base + delta)
    }

    fun addDaysLong(days: Long, delta: Long): String = formatDay(days + delta)

    fun calendarWindow(today: String, period: Int): List<String> {
        val base = parseDay(today) ?: return emptyList()
        val count = if (period > 0) period else 1
        return (0 until count).map { formatDay(base - it) }
    }

    /**
     * Jours de la période en cours, du plus récent au plus ancien : aujourd'hui,
     * lundi → aujourd'hui (7) ou 1er du mois → aujourd'hui (30).
     */
    fun periodWindow(today: String, period: Int): List<String> {
        val base = parseDay(today) ?: return emptyList()
        val start = when (period) {
            7 -> base - weekdayMonday0(today)
            30 -> {
                val (year, month, _) = civilFromDays(base)
                daysFromCivil(year, month, 1L)
            }
            else -> base
        }
        if (start > base) return listOf(today)
        return (base downTo start).map { formatDay(it) }
    }

    fun labelFromDate(day: String): String {
        val parts = day.split('-')
        val month = parts.getOrNull(1)?.toIntOrNull() ?: 1
        val date = parts.getOrNull(2)?.toLongOrNull() ?: 1L
        val name = MONTHS.getOrElse(month - 1) { "" }
        return "$date $name"
    }

    fun localDay(momentMs: Long = System.currentTimeMillis()): String {
        val cal = Calendar.getInstance()
        cal.timeInMillis = momentMs
        return String.format(
            Locale.US,
            "%04d-%02d-%02d",
            cal.get(Calendar.YEAR),
            cal.get(Calendar.MONTH) + 1,
            cal.get(Calendar.DAY_OF_MONTH),
        )
    }

    /** Début (00:00:00.000) du jour civil local, en millisecondes. */
    fun localDayStart(day: String): Long? {
        val days = parseDay(day) ?: return null
        val (year, month, date) = civilFromDays(days)
        val cal = Calendar.getInstance()
        cal.set(year.toInt(), month.toInt() - 1, date.toInt(), 0, 0, 0)
        cal.set(Calendar.MILLISECOND, 0)
        return cal.timeInMillis
    }

    fun localHour(momentMs: Long = System.currentTimeMillis()): Int {
        val cal = Calendar.getInstance()
        cal.timeInMillis = momentMs
        return cal.get(Calendar.HOUR_OF_DAY)
    }

    fun localClock(momentMs: Long = System.currentTimeMillis()): String {
        val cal = Calendar.getInstance()
        cal.timeInMillis = momentMs
        return String.format(Locale.US, "%02d:%02d", cal.get(Calendar.HOUR_OF_DAY), cal.get(Calendar.MINUTE))
    }

    fun hourKey(day: String, hour: Int): String = String.format(Locale.US, "%sT%02d", day, hour)

    /** Jour de la semaine, lundi = 0, dimanche = 6. */
    fun weekdayMonday0(day: String): Int {
        val days = parseDay(day) ?: return 0
        return (((days + 3) % 7) + 7).toInt() % 7
    }

    fun daysInMonth(year: Int, month: Int): Int = when (month) {
        1, 3, 5, 7, 8, 10, 12 -> 31
        4, 6, 9, 11 -> 30
        else -> if (isLeap(year)) 29 else 28
    }

    fun isLeap(year: Int): Boolean = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0

    fun dayOfWeekLabel(day: String): String = when (weekdayMonday0(day)) {
        0 -> "lundi"
        1 -> "mardi"
        2 -> "mercredi"
        3 -> "jeudi"
        4 -> "vendredi"
        5 -> "samedi"
        else -> "dimanche"
    }
}
