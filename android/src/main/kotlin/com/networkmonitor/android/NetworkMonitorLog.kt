package com.networkmonitor.android

import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.util.Log
import java.io.File
import java.io.FileOutputStream
import java.io.OutputStream
import java.io.PrintWriter
import java.io.StringWriter
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/**
 * Journal de diagnostic écrit dans Download/networkmonitor-AAAA...log.
 *
 * Sur Android 10 et plus, le fichier passe par MediaStore (aucune permission
 * de stockage demandée). Sur les versions plus anciennes, on essaie le
 * dossier Download public, puis le dossier externe de l'application.
 * Chaque ligne est écrite et vidée tout de suite pour survivre à un crash.
 */
object NetworkMonitorLog {
    private const val LOGCAT_TAG = "NetworkMonitor"
    private var appContext: Context? = null
    private var output: OutputStream? = null
    private var location = "non initialisé"
    private var started = false
    private val stampFormat = SimpleDateFormat("yyyy-MM-dd HH:mm:ss.SSS", Locale.US)

    @JvmStatic
    @Synchronized
    fun init(context: Context) {
        if (started) return
        started = true
        val app = context.applicationContext
        appContext = app
        try {
            openSink(app)
        } catch (error: Throwable) {
            location = "échec ${error.javaClass.simpleName}: ${error.message}"
        }
        writeLocked("INFO", "log: fichier $location")
    }

    /** Appelé depuis Rust par JNI : `NetworkMonitorLog.write(level, message)`. */
    @JvmStatic
    @Synchronized
    fun write(level: String, message: String) {
        writeLocked(level, message)
    }

    fun info(message: String) {
        write("INFO", message)
    }

    fun error(message: String, throwable: Throwable? = null) {
        val detail = if (throwable == null) message else "$message\n${stackTrace(throwable)}"
        write("ERROR", detail)
    }

    fun crash(where: String, throwable: Throwable) {
        write("CRASH", "$where\n${stackTrace(throwable)}")
    }

    fun crash(where: String, thread: Thread, throwable: Throwable) {
        write("CRASH", "$where (fil ${thread.name})\n${stackTrace(throwable)}")
    }

    private fun stackTrace(throwable: Throwable): String {
        val writer = StringWriter()
        PrintWriter(writer).use { throwable.printStackTrace(it) }
        return writer.toString().trimEnd()
    }

    @Synchronized
    private fun writeLocked(level: String, message: String) {
        val line = "${stampFormat.format(Date())} ${level.padEnd(5)} $message"
        try {
            if (level == "ERROR" || level == "CRASH" || level == "PANIC") {
                Log.e(LOGCAT_TAG, line)
            } else {
                Log.i(LOGCAT_TAG, line)
            }
        } catch (_: Throwable) {
        }
        val stream = output ?: return
        try {
            stream.write((line + "\n").toByteArray(Charsets.UTF_8))
            stream.flush()
        } catch (_: Throwable) {
            try {
                stream.close()
            } catch (_: Throwable) {
            }
            output = null
        }
    }

    private fun openSink(context: Context) {
        val name = "networkmonitor-${SimpleDateFormat("yyyyMMdd-HHmmss", Locale.US).format(Date())}.log"
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val opened = openMediaStore(context, name)
            if (opened != null) {
                output = opened.first
                location = opened.second
                return
            }
        }
        val publicDir = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS)
        if (publicDir != null && (publicDir.exists() || publicDir.mkdirs())) {
            try {
                val file = File(publicDir, name)
                val stream = FileOutputStream(file, true)
                output = stream
                location = file.absolutePath
                return
            } catch (_: Throwable) {
            }
        }
        val external = context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS)
        if (external != null && (external.exists() || external.mkdirs())) {
            try {
                val file = File(external, name)
                val stream = FileOutputStream(file, true)
                output = stream
                location = file.absolutePath
                return
            } catch (_: Throwable) {
            }
        }
        val internal = File(context.filesDir, "logs")
        if (internal.exists() || internal.mkdirs()) {
            val file = File(internal, name)
            val stream = FileOutputStream(file, true)
            output = stream
            location = file.absolutePath
        }
    }

    private fun openMediaStore(context: Context, name: String): Pair<OutputStream, String>? {
        var uri: Uri? = null
        try {
            val resolver = context.contentResolver
            val values = ContentValues().apply {
                put(MediaStore.MediaColumns.DISPLAY_NAME, name)
                put(MediaStore.MediaColumns.MIME_TYPE, "text/plain")
                put(MediaStore.MediaColumns.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS)
                put(MediaStore.MediaColumns.IS_PENDING, 1)
            }
            uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values) ?: return null
            val stream = resolver.openOutputStream(uri, "w") ?: return null
            val ready = ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }
            resolver.update(uri, ready, null, null)
            return Pair(stream, "Download/$name (MediaStore)")
        } catch (_: Throwable) {
            if (uri != null) {
                try {
                    context.contentResolver.delete(uri, null, null)
                } catch (_: Throwable) {
                }
            }
            return null
        }
    }
}
