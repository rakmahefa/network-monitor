package com.networkmonitor.android

import android.content.Context
import android.net.TetheringInterface
import android.net.TetheringManager
import android.os.Build
import java.util.concurrent.Executor

/**
 * Interface(s) de partage Wi-Fi fournies par `TetheringManager` (API 36+).
 *
 * La liste est mise à jour par le callback système ; avant la première
 * notification (ou sur API < 36), la détection retombe sur les noms d'API et
 * les préfixes d'interface. Aucune permission supplémentaire n'est requise.
 */
object TetheringState {
    @Volatile
    private var interfaces: Set<String> = emptySet()

    @Volatile
    private var registered = false

    @Volatile
    private var callback: Any? = null

    @Volatile
    private var manager: TetheringManager? = null

    fun interfaces(): Set<String> = interfaces

    @android.annotation.TargetApi(Build.VERSION_CODES.BAKLAVA)
    fun ensureRegistered(context: Context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.BAKLAVA || registered) return
        synchronized(this) {
            if (registered) return
            try {
                val service = context.applicationContext
                    .getSystemService(Context.TETHERING_SERVICE) as? TetheringManager ?: return
                val listener = object : TetheringManager.TetheringEventCallback {
                    override fun onTetheredInterfacesChanged(
                        tetheredInterfaces: Set<TetheringInterface>,
                    ) {
                        interfaces = tetheredInterfaces
                            .mapNotNull { item -> item.getInterface() }
                            .filter { name -> name.isNotBlank() }
                            .toSet()
                    }
                }
                val executor = Executor { command -> command.run() }
                service.registerTetheringEventCallback(executor, listener)
                callback = listener
                manager = service
                registered = true
            } catch (_: Throwable) {
            }
        }
    }
}
