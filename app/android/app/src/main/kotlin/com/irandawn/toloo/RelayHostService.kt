package com.irandawn.toloo

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.RemoteException
import android.util.Log

/**
 * Runs in the `:relay` process so the foreground relay outlives the UI
 * process. While the UI is bound it stays on standby; once the UI process
 * dies (binder death), it reopens the pool and resumes hosting.
 */
class RelayHostService : Service() {
    private var configJson: String? = null
    private var relayRunning = false
    private var nativeReady = false
    private var clientBound = false
    private var clientToken: IBinder? = null
    private var destroyed = false
    private var address = "local relay"
    private val handler = Handler(Looper.getMainLooper())
    private val retry = object : Runnable {
        override fun run() {
            maybeStartRelay()
        }
    }
    private val deathRecipient = IBinder.DeathRecipient {
        handler.post { onClientGone() }
    }

    private external fun nativeStartRelay(configJson: String): Boolean
    private external fun nativeStopRelay()

    private val binder = object : IRelayService.Stub() {
        override fun watchClient(token: IBinder) {
            handler.post { attachClient(token) }
        }
    }

    private fun attachClient(token: IBinder) {
        if (destroyed) return
        val previous = clientToken
        if (previous === token) return
        previous?.let {
            runCatching { it.unlinkToDeath(deathRecipient, 0) }
        }
        clientToken = token
        clientBound = true
        handler.removeCallbacks(retry)
        stopRelayNow()
        Log.i(TAG, "relay client bound")
        try {
            token.linkToDeath(deathRecipient, 0)
        } catch (error: RemoteException) {
            Log.w(TAG, "relay client already gone", error)
            onClientGone()
        }
    }

    private fun onClientGone() {
        clientBound = false
        clientToken = null
        scheduleRelayStart()
    }

    override fun onCreate() {
        super.onCreate()
        createChannel()
        startForeground(NOTIFICATION_ID, notification("Relay host is starting"))
        nativeReady = try {
            System.loadLibrary("toloo_app")
            true
        } catch (error: UnsatisfiedLinkError) {
            Log.e(TAG, "relay native library failed to load", error)
            false
        }
        configJson = RelayConfigStore.load(this)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        intent?.getStringExtra(EXTRA_ADDRESS)?.let { address = it }
        if (intent != null) {
            RelayConfigStore.load(this)?.let { configJson = it }
        } else if (configJson == null) {
            configJson = RelayConfigStore.load(this)
        }
        if (configJson == null) {
            Log.w(TAG, "relay service has no stored configuration")
            stopSelf()
            return START_NOT_STICKY
        }
        if (!clientBound) {
            scheduleRelayStart()
        } else {
            updateNotification("Relay host is on standby")
        }
        return START_STICKY
    }

    override fun onBind(intent: Intent?): IBinder {
        clientBound = true
        handler.removeCallbacks(retry)
        stopRelayNow()
        return binder
    }

    override fun onUnbind(intent: Intent?): Boolean {
        onClientGone()
        return false
    }

    override fun onDestroy() {
        destroyed = true
        handler.removeCallbacksAndMessages(null)
        clientToken?.let {
            runCatching { it.unlinkToDeath(deathRecipient, 0) }
        }
        clientToken = null
        stopRelayNow()
        stopForeground(STOP_FOREGROUND_REMOVE)
        super.onDestroy()
    }

    private fun scheduleRelayStart() {
        if (destroyed || clientBound || configJson == null) return
        handler.removeCallbacks(retry)
        handler.postDelayed(retry, RETRY_MS)
    }

    private fun maybeStartRelay() {
        if (destroyed || clientBound || relayRunning) return
        val json = configJson ?: return
        if (!nativeReady) {
            Log.e(TAG, "relay native library is not loaded")
            return
        }
        relayRunning = try {
            nativeStartRelay(json)
        } catch (error: Throwable) {
            Log.e(TAG, "relay start failed", error)
            false
        }
        if (relayRunning) {
            Log.i(TAG, "relay started in background process")
            updateNotification("Relay host is running")
        } else {
            handler.postDelayed(retry, RETRY_MS)
        }
    }

    private fun stopRelayNow() {
        if (!relayRunning) return
        if (nativeReady) {
            try {
                nativeStopRelay()
            } catch (error: Throwable) {
                Log.w(TAG, "relay stop failed", error)
            }
        }
        relayRunning = false
        updateNotification("Relay host is on standby")
    }

    private fun createChannel() {
        val manager =
            getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        manager.createNotificationChannel(
            NotificationChannel(
                CHANNEL_ID,
                "Relay host",
                NotificationManager.IMPORTANCE_LOW,
            ).apply { description = "Keeps the local Toloo relay running" },
        )
    }

    private fun updateNotification(text: String) {
        val manager =
            getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        manager.notify(NOTIFICATION_ID, notification(text))
    }

    private fun notification(text: String): Notification {
        val intent = Intent(this, TolooActivity::class.java)
        val pending = PendingIntent.getActivity(
            this,
            0,
            intent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        return Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.mipmap.ic_launcher)
            .setContentTitle("Toloo relay host")
            .setContentText(text)
            .setSubText(address)
            .setContentIntent(pending)
            .setOngoing(true)
            .build()
    }

    companion object {
        private const val TAG = "TolooRelay"
        private const val CHANNEL_ID = "toloo_relay_host"
        private const val NOTIFICATION_ID = 2001
        private const val RETRY_MS = 3_000L
        const val EXTRA_ADDRESS = "address"
    }
}
