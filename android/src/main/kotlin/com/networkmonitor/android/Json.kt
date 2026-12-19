package com.networkmonitor.android

import org.json.JSONArray
import org.json.JSONObject
import java.math.BigInteger

/**
 * Petits accesseurs typés sur `org.json`, calqués sur les lectures `serde_json`
 * du compagnon Rust : une valeur du mauvais type retombe sur la valeur par
 * défaut, comme `Value::as_str().unwrap_or("")` ou `as_u64().unwrap_or(0)`.
 */
internal fun JSONObject.raw(key: String): Any? {
    if (!has(key)) return null
    val value = opt(key) ?: return null
    return if (value == JSONObject.NULL) null else value
}

internal fun JSONObject.str(key: String, def: String = ""): String {
    val value = raw(key)
    return if (value is String) value else def
}

internal fun JSONObject.bool(key: String, def: Boolean = false): Boolean {
    val value = raw(key)
    return if (value is Boolean) value else def
}

internal fun JSONObject.obj(key: String): JSONObject? = raw(key) as? JSONObject

internal fun JSONObject.arr(key: String): JSONArray? = raw(key) as? JSONArray

internal fun JSONObject.hasValue(key: String): Boolean = raw(key) != null

/** Entier non signé, comme `serde_json::Value::as_u64`. */
internal fun JSONObject.u64(key: String, def: Long = 0L): Long {
    val value = raw(key) ?: return def
    return unsignedLong(value) ?: def
}

/** Entier signé, comme `serde_json::Value::as_i64`. */
internal fun JSONObject.i64(key: String, def: Long = 0L): Long {
    val value = raw(key) ?: return def
    return signedLong(value) ?: def
}

internal fun JSONObject.f64(key: String, def: Double = 0.0): Double {
    val value = raw(key) ?: return def
    return if (value is Number) value.toDouble() else def
}

internal fun JSONObject.uint(key: String, def: Long = 0L): Long = u64(key, def)

internal fun unsignedLong(value: Any?): Long? {
    if (value is Boolean) return null
    return when (value) {
        is Int -> if (value >= 0) value.toLong() else null
        is Long -> if (value >= 0) value else null
        is Short -> if (value >= 0) value.toLong() else null
        is Byte -> if (value >= 0) value.toLong() else null
        is BigInteger -> if (value.signum() >= 0 && value.bitLength() < 64) value.toLong() else null
        else -> null
    }
}

internal fun signedLong(value: Any?): Long? {
    if (value is Boolean) return null
    return when (value) {
        is Int -> value.toLong()
        is Long -> value
        is Short -> value.toLong()
        is Byte -> value.toLong()
        is BigInteger -> if (value.bitLength() < 64) value.toLong() else null
        else -> null
    }
}

/** Strictement un entier JSON positif ou nul (refuse chaînes, flottants, booléens). */
internal fun JSONObject.strictU64(key: String, def: Long = 0L): Long? {
    if (!has(key)) return def
    val value = raw(key) ?: return null
    return unsignedLong(value)
}

/** Valeur numérique ou chaîne convertible en double, pour les validations. */
internal fun anyToDouble(value: Any?): Double? {
    if (value == null || value == JSONObject.NULL || value is Boolean) return null
    return when (value) {
        is Number -> value.toDouble()
        is String -> value.trim().toDoubleOrNull()
        else -> null
    }
}

internal fun JSONObject.optDoubleLike(key: String): Double? = anyToDouble(raw(key))

internal fun jsonObjectOf(vararg pairs: Pair<String, Any?>): JSONObject {
    val obj = JSONObject()
    for ((key, value) in pairs) {
        when (value) {
            null -> obj.put(key, JSONObject.NULL)
            else -> obj.put(key, value)
        }
    }
    return obj
}

internal fun jsonArrayOfStrings(values: Collection<String>): JSONArray {
    val array = JSONArray()
    for (value in values) array.put(value)
    return array
}

internal fun JSONObject.keysList(): List<String> {
    val list = ArrayList<String>()
    val iterator = keys()
    while (iterator.hasNext()) list.add(iterator.next())
    return list
}

internal fun JSONArray.objects(): List<JSONObject> {
    val list = ArrayList<JSONObject>()
    for (index in 0 until length()) {
        val item = opt(index)
        if (item is JSONObject) list.add(item)
    }
    return list
}

internal fun JSONArray.strings(): List<String> {
    val list = ArrayList<String>()
    for (index in 0 until length()) {
        val item = opt(index)
        if (item is String) list.add(item)
    }
    return list
}

internal fun JSONObject.copyObject(): JSONObject = JSONObject(toString())
