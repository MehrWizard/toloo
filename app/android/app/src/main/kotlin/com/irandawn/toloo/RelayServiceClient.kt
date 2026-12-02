package com.irandawn.toloo

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.Binder
import android.os.IBinder
import android.os.RemoteException
import android.util.Log

/**
 * UI-process side of the relay service. The client binder lets the service
 * detect process death without polling; the binding uses the application
 * context so it lives until the UI process dies.
 */
object RelayServiceClient {
    private const val TAG = "TolooRelayClient"

    private var bound = false
    private val clientToken = Binder()

    private val connection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName?, service: IBinder?) {
            val relay = IRelayService.Stub.asInterface(service)
            if (relay == null) {
                Log.w(TAG, "relay service binder missing")
                return
            }
            try {
                relay.watchClient(clientToken)
            } catch (error: RemoteException) {
                Log.w(TAG, "could not watch relay service", error)
            }
        }

        override fun onServiceDisconnected(name: ComponentName?) {
            Log.w(TAG, "relay service disconnected")
        }
    }

    @Synchronized
    fun start(context: Context, address: String, configJson: String) {
        RelayConfigStore.save(context, configJson)
        val app = context.applicationContext
        val intent = Intent(app, RelayHostService::class.java)
            .putExtra(RelayHostService.EXTRA_ADDRESS, address)
        try {
            app.startForegroundService(intent)
        } catch (error: Exception) {
            Log.e(TAG, "could not start relay service", error)
            return
        }
        if (!bound) {
            bound = app.bindService(
                Intent(app, RelayHostService::class.java),
                connection,
                Context.BIND_AUTO_CREATE,
            )
            if (!bound) Log.w(TAG, "could not bind relay service")
        }
    }

    @Synchronized
    fun stop(context: Context) {
        val app = context.applicationContext
        if (bound) {
            try {
                app.unbindService(connection)
            } catch (error: Exception) {
                Log.w(TAG, "relay service was not bound", error)
            }
            bound = false
        }
        app.stopService(Intent(app, RelayHostService::class.java))
        RelayConfigStore.clear(app)
    }
}
