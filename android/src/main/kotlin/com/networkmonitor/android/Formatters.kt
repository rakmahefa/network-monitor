package com.networkmonitor.android

import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlin.math.max
import kotlin.math.round

/** Mise en forme française : unités binaires, débits, dates ISO. */
object Formatters {
    private val UNITS = arrayOf("o", "Ko", "Mo", "Go", "To")

    fun fmtScaled(input: Double): String {
        var value = input
        var index = 0
        while (value >= 1024.0 && index < UNITS.size - 1) {
            value /= 1024.0
            index += 1
        }
        if (index == 0) {
            return "${value.toLong()} ${UNITS[index]}"
        }
        // Un arrondi qui atteint 1024 passe à l'unité suivante.
        val rounded = round(value * 10.0) / 10.0
        if (rounded >= 1024.0 && index < UNITS.size - 1) {
            value /= 1024.0
            index += 1
        }
        return String.format(Locale.US, "%.1f", value).replace('.', ',') + " " + UNITS[index]
    }

    fun fmtBytes(value: Long): String = fmtScaled(value.toDouble())

    fun fmtRate(bytesPerSecond: Double): String = fmtScaled(max(bytesPerSecond, 0.0)) + "/s"

    fun nowIso(): String = isoAt(System.currentTimeMillis())

    fun isoAt(momentMs: Long): String {
        val format = SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ssXXX", Locale.US)
        return format.format(Date(momentMs))
    }

    fun fmtTime(iso: String): String {
        if (iso.isEmpty()) return "—"
        val patterns = arrayOf(
            "yyyy-MM-dd'T'HH:mm:ssXXX",
            "yyyy-MM-dd'T'HH:mm:ss.SSSXXX",
            "yyyy-MM-dd'T'HH:mm:ss",
            "yyyy-MM-dd'T'HH:mm:ss.SSS",
        )
        for (pattern in patterns) {
            try {
                val parser = SimpleDateFormat(pattern, Locale.US)
                val date = parser.parse(iso)
                if (date != null) {
                    return SimpleDateFormat("dd/MM HH:mm", Locale.US).format(date)
                }
            } catch (_: Exception) {
            }
        }
        return iso
    }

    /** Formatage court d'un nombre pour les messages (3.0 -> "3", 2.5 -> "2.5"). */
    fun fmtNumber(value: Double): String {
        if (value.isNaN() || value.isInfinite()) return value.toString()
        if (value == Math.rint(value) && kotlin.math.abs(value) < 1e15) {
            return value.toLong().toString()
        }
        val text = String.format(Locale.US, "%.6f", value).trimEnd('0').trimEnd('.')
        return if (text.isEmpty() || text == "-0") "0" else text
    }

    fun unitValue(bytes: Long, unit: String): String {
        val factor = if (unit == "Mo") 1024.0 * 1024.0 else 1024.0 * 1024.0 * 1024.0
        val value = bytes.toDouble() / factor
        var text = String.format(Locale.US, "%.2f", value)
        text = text.trimEnd('0').trimEnd('.')
        return if (text.isEmpty()) "0" else text
    }

    fun bytesFromValue(text: String, unit: String): Long? {
        val value = text.trim().replace(',', '.').toDoubleOrNull() ?: return null
        if (value.isNaN() || value.isInfinite() || value < 0.0) return null
        val factor = if (unit == "Mo") 1024.0 * 1024.0 else 1024.0 * 1024.0 * 1024.0
        return round(value * factor).toLong()
    }

    fun quotaPercent(consumed: Long, bytes: Long): Double {
        if (bytes <= 0L) return 0.0
        return (consumed.toDouble() / bytes.toDouble() * 100.0).coerceIn(0.0, 100.0)
    }
}
