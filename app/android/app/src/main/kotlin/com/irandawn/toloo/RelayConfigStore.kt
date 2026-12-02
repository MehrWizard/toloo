package com.irandawn.toloo

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Log
import java.io.ByteArrayOutputStream
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Persists the relay-service node/room keys outside the UI process using an
 * Android Keystore AES key. The service must keep hosting after the UI process
 * dies, so it cannot rely on the UI's unlocked vault.
 */
object RelayConfigStore {
    private const val TAG = "TolooRelayStore"
    private const val KEY_ALIAS = "toloo_relay_host"
    private const val FILE_NAME = "relay-host.enc"
    private const val TAG_BITS = 128

    @Synchronized
    fun save(context: Context, json: String) {
        try {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.ENCRYPT_MODE, key())
            val encrypted = cipher.doFinal(json.toByteArray(Charsets.UTF_8))
            val output = ByteArrayOutputStream()
            output.write(cipher.iv.size)
            output.write(cipher.iv)
            output.write(encrypted)
            file(context).writeBytes(output.toByteArray())
        } catch (error: Exception) {
            Log.e(TAG, "could not store relay config", error)
        }
    }

    @Synchronized
    fun load(context: Context): String? {
        val source = file(context)
        if (!source.exists()) return null
        return try {
            val bytes = source.readBytes()
            if (bytes.size < 1 + 16) return null
            val ivLength = bytes[0].toInt() and 0xff
            if (ivLength <= 0 || bytes.size <= 1 + ivLength + 16) return null
            val iv = bytes.copyOfRange(1, 1 + ivLength)
            val data = bytes.copyOfRange(1 + ivLength, bytes.size)
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(TAG_BITS, iv))
            String(cipher.doFinal(data), Charsets.UTF_8)
        } catch (error: Exception) {
            Log.e(TAG, "could not load relay config", error)
            source.delete()
            null
        }
    }

    @Synchronized
    fun clear(context: Context) {
        file(context).delete()
    }

    private fun file(context: Context): File = File(context.noBackupFilesDir, FILE_NAME)

    private fun key(): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey(KEY_ALIAS, null) as? SecretKey)?.let { return it }
        val generator = KeyGenerator.getInstance(
            KeyProperties.KEY_ALGORITHM_AES,
            "AndroidKeyStore",
        )
        generator.init(
            KeyGenParameterSpec.Builder(
                KEY_ALIAS,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
            )
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setRandomizedEncryptionRequired(true)
                .build(),
        )
        return generator.generateKey()
    }
}
