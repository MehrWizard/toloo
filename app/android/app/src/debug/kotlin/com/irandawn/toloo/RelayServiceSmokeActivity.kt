package com.irandawn.toloo

import android.app.Activity
import android.os.Bundle
import android.util.Log
import android.widget.TextView

/**
 * Debug-only fixture for CI: configures the :relay process, binds the UI
 * process to it, and waits to be killed so the service-survival test can run.
 */
class RelayServiceSmokeActivity : Activity() {
    private external fun nativeTestConfig(dataDir: String): String

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        System.loadLibrary("toloo_app")
        val config = nativeTestConfig(filesDir.absolutePath)
        require(config.isNotEmpty()) { "empty relay smoke config" }
        RelayServiceClient.start(this, "ws://0.0.0.0:17701", config)
        setContentView(TextView(this).apply { text = "Toloo relay smoke" })
        Log.i(TAG, "relay smoke ready")
    }

    companion object {
        private const val TAG = "TolooSmoke"
    }
}
