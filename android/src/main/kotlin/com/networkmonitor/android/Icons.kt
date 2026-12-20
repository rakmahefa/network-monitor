package com.networkmonitor.android

import android.content.Context
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.drawable.BitmapDrawable
import android.graphics.drawable.Drawable
import android.util.Base64
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.util.Locale

/** Icônes et libellés d'applications, lus via `PackageManager`. */
class Icons(context: Context) {
    private val appContext = context.applicationContext
    private val pm: PackageManager = appContext.packageManager

    private var refreshedAt = 0L
    private val packageToLabel = HashMap<String, String>()
    private val labelToPackage = HashMap<String, String>()
    private val uidToName = HashMap<Int, String>()
    private val iconCache = HashMap<String, String?>()

    @Synchronized
    private fun refreshIfNeeded() {
        val now = System.currentTimeMillis()
        if (refreshedAt != 0L && now - refreshedAt < 60_000L) return
        refreshedAt = now
        packageToLabel.clear()
        labelToPackage.clear()
        uidToName.clear()
        try {
            val apps = pm.getInstalledApplications(0)
            for (info in apps) {
                val pkg = info.packageName ?: continue
                val label = try {
                    info.loadLabel(pm)?.toString()?.trim().orEmpty()
                } catch (_: Throwable) {
                    ""
                }.ifEmpty { pkg }
                packageToLabel[pkg] = label
                if (!labelToPackage.containsKey(label)) labelToPackage[label] = pkg
                if (!uidToName.containsKey(info.uid)) uidToName[info.uid] = label
            }
        } catch (_: Throwable) {
        }
    }

    @Synchronized
    fun appNameForUid(uid: Int): String? {
        refreshIfNeeded()
        val cached = uidToName[uid]
        if (cached != null) return cached
        return try {
            val packages = pm.getPackagesForUid(uid)
            if (packages == null || packages.isEmpty()) return null
            for (raw in packages) {
                val pkg = raw?.trim().orEmpty()
                if (pkg.isEmpty()) continue
                val label = packageToLabel[pkg] ?: try {
                    pm.getApplicationLabel(pm.getApplicationInfo(pkg, 0)).toString().trim().ifEmpty { pkg }
                } catch (_: Throwable) {
                    pkg
                }
                packageToLabel[pkg] = label
                if (!labelToPackage.containsKey(label)) labelToPackage[label] = pkg
                uidToName[uid] = label
                return label
            }
            null
        } catch (_: Throwable) {
            null
        }
    }

    @Synchronized
    fun iconFor(name: String): String? {
        refreshIfNeeded()
        if (iconCache.containsKey(name)) return iconCache[name]
        val pkg = labelToPackage[name] ?: if (packageToLabel.containsKey(name)) name else null
        if (pkg == null) {
            iconCache[name] = null
            return null
        }
        val uri = try {
            val drawable = pm.getApplicationIcon(pkg)
            drawableToDataUri(drawable)
        } catch (_: Throwable) {
            null
        }
        iconCache[name] = uri
        return uri
    }

    private fun drawableToDataUri(drawable: Drawable): String? {
        val bitmap = if (drawable is BitmapDrawable && drawable.bitmap != null) {
            drawable.bitmap
        } else {
            val size = 48
            val created = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888)
            val canvas = Canvas(created)
            drawable.setBounds(0, 0, canvas.width, canvas.height)
            drawable.draw(canvas)
            created
        }
        val output = ByteArrayOutputStream()
        if (!bitmap.compress(Bitmap.CompressFormat.PNG, 100, output)) return null
        val bytes = output.toByteArray()
        if (bytes.isEmpty()) return null
        return "data:image/png;base64," + Base64.encodeToString(bytes, Base64.NO_WRAP)
    }

    fun readIconJson(name: String): String {
        val icon = iconFor(name) ?: ""
        return JSONObject().put("icon", icon).toString()
    }

    fun debugLabel(uid: Int): String {
        return appNameForUid(uid) ?: String.format(Locale.US, "UID %d", uid)
    }
}
