package com.networkmonitor.android

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.io.IOException

sealed class ReadResult {
    data class Ok(val value: JSONObject) : ReadResult()
    data class Err(val message: String) : ReadResult()
}

/**
 * Décide si un contrat dérivé doit être réécrit. Sans ce test, un contrat
 * inchangé était remplacé (avec fsync) à chaque période de sauvegarde, même
 * au repos complet.
 */
internal object ContractWriteGate {
    fun shouldWrite(fileExists: Boolean, revision: Long, lastRevision: Long): Boolean =
        !fileExists || revision != lastRevision
}

/** Chemins, lecture vérifiée et écriture atomique des contrats locaux. */
class ContractStore(context: Context) {
    private val appContext = context.applicationContext
    val dir: File = File(appContext.filesDir, "glasswire-companion")

    val configFile = File(dir, "config.json")
    val knownAppsFile = File(dir, "known_apps.json")
    val eventsFile = File(dir, "events.jsonl")
    val eventsOldFile = File(dir, "events.old.jsonl")
    val appTotalsFile = File(dir, "app-totals.json")
    val appDaysFile = File(dir, "app-days.json")
    val appHoursFile = File(dir, "app-hours.json")
    val ipHoursFile = File(dir, "ip-hours.json")
    val liveRateFile = File(dir, "live-rate.json")
    val devicesFile = File(dir, "devices.json")
    val ssidFile = File(dir, "ssid.json")
    val trafficFile = File(dir, "traffic.json")
    val interfacesFile = File(dir, "interfaces.json")
    val trackingFile = File(dir, "tracking.json")
    val quotaFile = File(dir, "quota.json")
    val notifyStateFile = File(dir, "notify-state.json")
    val sharingFile = File(dir, "sharing.json")

    init {
        ensureDefaults()
    }

    @Synchronized
    fun ensureDefaults() {
        if (!dir.exists()) dir.mkdirs()
        if (!configFile.exists()) {
            try {
                atomicWrite(configFile, defaultConfig())
            } catch (_: Exception) {
            }
        }
        if (!knownAppsFile.exists()) {
            try {
                atomicWriteText(knownAppsFile, "{}\n")
            } catch (_: Exception) {
            }
        }
        if (!eventsFile.exists()) {
            try {
                atomicWriteText(eventsFile, "")
            } catch (_: Exception) {
            }
        }
    }

    fun defaultConfig(): JSONObject =
        JSONObject()
            .put("alerts", JSONObject()
                .put("enabled", true)
                .put("spike_mb_per_s", 3.0)
                .put("spike_samples", 2)
                .put("cooldown_s", 300)
                .put("notify_new_apps", true)
                .put("quota_reminder", true)
                .put("continuous", false)
                .put("min_app_bytes", 4096)
                .put("ignore_interfaces", JSONArray().put("lo")))
            .put("devices", JSONObject().put("refresh_s", 30))
            .put("tracking", JSONObject().put("excluded_apps", JSONArray()))
            .put("quota", JSONObject()
                .put("enabled", false)
                .put("bytes", 107374182400L)
                .put("period", "month")
                .put("start", "")
                .put("end", "")
                .put("interface", ""))

    fun deepMerge(base: JSONObject, override: JSONObject): JSONObject {
        val out = JSONObject()
        for (key in base.keysList()) out.put(key, base.opt(key))
        for (key in override.keysList()) {
            val value = override.opt(key)
            val current = out.opt(key)
            if (value is JSONObject && current is JSONObject) {
                out.put(key, deepMerge(current, value))
            } else {
                out.put(key, value)
            }
        }
        return out
    }

    fun loadConfig(): JSONObject {
        val defaults = defaultConfig()
        if (!configFile.exists()) return defaults
        return try {
            val raw = JSONObject(readText(configFile))
            deepMerge(defaults, raw)
        } catch (_: Exception) {
            defaults
        }
    }

    fun saveConfig(config: JSONObject) {
        atomicWrite(configFile, config)
    }

    fun loadKnownApps(): JSONObject {
        return try {
            if (!knownAppsFile.exists()) JSONObject() else JSONObject(readText(knownAppsFile))
        } catch (_: Exception) {
            JSONObject()
        }
    }

    fun saveKnownApps(apps: JSONObject) {
        atomicWrite(knownAppsFile, apps)
    }

    fun readText(file: File): String = file.readText(Charsets.UTF_8)

    fun readJson(file: File): ReadResult {
        val path = file.absolutePath
        if (!file.exists()) return ReadResult.Err("$path illisible : fichier absent")
        return try {
            val value = JSONObject(readText(file))
            ReadResult.Ok(value)
        } catch (error: Exception) {
            ReadResult.Err("$path invalide : ${error.message ?: "JSON invalide"}")
        }
    }

    fun readContract(file: File, kind: String): ReadResult {
        val path = file.absolutePath
        val loaded = readJson(file)
        val value = when (loaded) {
            is ReadResult.Err -> return loaded
            is ReadResult.Ok -> loaded.value
        }
        val version = value.raw("version")
        val versionNumber = unsignedLong(version)
        if (versionNumber != 1L) {
            val shown = if (version == null) "Null" else version.toString()
            return ReadResult.Err("$path : version $shown, attendu 1")
        }
        val actualKind = value.raw("kind")
        if (actualKind != kind) {
            val shown = if (actualKind is String) "\"$actualKind\"" else actualKind?.toString() ?: "Null"
            return ReadResult.Err("$path : type $shown, attendu $kind")
        }
        return ReadResult.Ok(value)
    }

    fun atomicWrite(file: File, value: JSONObject) {
        atomicWriteText(file, value.toString(2) + "\n")
    }

    /** Comme [atomicWrite], sans indentation : pour les gros contrats machine. */
    fun atomicWriteCompact(file: File, value: JSONObject) {
        atomicWriteText(file, value.toString() + "\n")
    }

    @Synchronized
    fun atomicWriteText(file: File, text: String) {
        val parent = file.parentFile
        if (parent != null && !parent.exists()) parent.mkdirs()
        val tmp = File(parent, file.name + ".tmp")
        try {
            FileOutputStream(tmp).use { output ->
                output.write(text.toByteArray(Charsets.UTF_8))
                output.flush()
                try {
                    output.fd.sync()
                } catch (_: Exception) {
                }
            }
            if (!tmp.renameTo(file)) {
                file.delete()
                if (!tmp.renameTo(file)) {
                    tmp.copyTo(file, overwrite = true)
                    tmp.delete()
                }
            }
        } catch (error: IOException) {
            try {
                if (tmp.exists()) tmp.delete()
            } catch (_: Exception) {
            }
            throw error
        }
    }

    fun readEvents(): List<JSONObject> {
        if (!eventsFile.exists()) return emptyList()
        val out = ArrayList<JSONObject>()
        try {
            readText(eventsFile).lineSequence().forEach { line ->
                val trimmed = line.trim()
                if (trimmed.isEmpty()) return@forEach
                try {
                    out.add(JSONObject(trimmed))
                } catch (_: Exception) {
                }
            }
        } catch (_: Exception) {
        }
        return out
    }

    fun appendEvent(event: JSONObject) {
        try {
            if (eventsFile.exists() && eventsFile.length() > 1_000_000L) {
                if (eventsOldFile.exists()) eventsOldFile.delete()
                eventsFile.renameTo(eventsOldFile)
            }
            if (!dir.exists()) dir.mkdirs()
            FileOutputStream(eventsFile, true).use { output ->
                output.write((event.toString() + "\n").toByteArray(Charsets.UTF_8))
            }
        } catch (_: Exception) {
        }
    }

    fun fileError(file: File, loaded: ReadResult): String? =
        if (loaded is ReadResult.Err) loaded.message else null
}
