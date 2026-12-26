package com.sidepipe.companion

import android.content.Context
import android.os.Build
import android.util.Base64
import androidx.work.CoroutineWorker
import androidx.work.WorkerParameters
import org.json.JSONObject
import java.io.OutputStreamWriter
import java.net.HttpURLConnection
import java.net.URL
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

/**
 * Dual-mode sync worker:
 * 1. contextsync E2EE relay mode (works on 4G/5G & any Wi-Fi over HTTPS):
 *    When `mailbox_id` and 64-hex `e2ee_key_hex` are set, encrypts the batch locally
 *    with AES-256-GCM and POSTs only opaque ciphertext to `<server_url>/v1/push`.
 * 2. Direct LAN mode (fallback): POSTs plaintext JSON to `http://<lan-ip>:47891/v1/ingest`.
 */
class SyncWorker(
    appContext: Context,
    params: WorkerParameters
) : CoroutineWorker(appContext, params) {

    override suspend fun doWork(): Result {
        val prefs = applicationContext.getSharedPreferences(Prefs.NAME, Context.MODE_PRIVATE)
        val serverUrl = prefs.getString(Prefs.KEY_SERVER_URL, "")?.trim().orEmpty()
        val token = prefs.getString(Prefs.KEY_TOKEN, "")?.trim().orEmpty()
        val mailboxId = prefs.getString(Prefs.KEY_MAILBOX_ID, "")?.trim().orEmpty()
        val e2eeKeyHex = prefs.getString(Prefs.KEY_E2EE_KEY_HEX, "")?.trim().orEmpty()
        if (serverUrl.isEmpty() || token.isEmpty()) return Result.success()

        val events = Outbox.peekAll(applicationContext)
        if (events.length() == 0) return Result.success()
        val sentKeys = mutableSetOf<String>()
        for (i in 0 until events.length()) {
            val key = events.getJSONObject(i).optString("dedup_key")
            if (key.isNotEmpty()) sentKeys.add(key)
        }

        val plaintextJson = JSONObject().apply {
            put("device_id", "android-${Build.MODEL.replace(" ", "-").lowercase()}")
            put("device_name", Build.MODEL)
            put("platform", "android")
            put("adapter_id", "android_notifications")
            put("source_id", "android_notifications.default")
            put("events", events)
        }.toString()

        val useRelay = mailboxId.isNotEmpty() && e2eeKeyHex.length == 64
        val endpoint = if (useRelay) {
            serverUrl.trimEnd('/') + "/v1/push"
        } else {
            serverUrl.trimEnd('/') + "/v1/ingest"
        }

        val body = if (useRelay) {
            encryptEnvelope(plaintextJson, e2eeKeyHex)
        } else {
            plaintextJson
        }

        return try {
            val conn = (URL(endpoint).openConnection() as HttpURLConnection).apply {
                requestMethod = "POST"
                connectTimeout = 8000
                readTimeout = 10000
                doOutput = true
                setRequestProperty("Content-Type", "application/json")
                setRequestProperty("Authorization", "Bearer $token")
                if (useRelay) {
                    setRequestProperty("X-Mailbox-Id", mailboxId.lowercase())
                }
            }
            OutputStreamWriter(conn.outputStream, Charsets.UTF_8).use { it.write(body) }
            val code = conn.responseCode
            conn.disconnect()
            if (code in 200..299) {
                Outbox.removeByDedupKeys(applicationContext, sentKeys)
                prefs.edit()
                    .putLong(Prefs.KEY_LAST_SYNC_AT, System.currentTimeMillis())
                    .putString(Prefs.KEY_LAST_SYNC_STATUS, "OK (HTTP $code, sent ${sentKeys.size})")
                    .apply()
                Result.success()
            } else {
                prefs.edit()
                    .putLong(Prefs.KEY_LAST_SYNC_AT, System.currentTimeMillis())
                    .putString(Prefs.KEY_LAST_SYNC_STATUS, "ERR HTTP $code")
                    .apply()
                Result.retry()
            }
        } catch (e: Exception) {
            prefs.edit()
                .putLong(Prefs.KEY_LAST_SYNC_AT, System.currentTimeMillis())
                .putString(Prefs.KEY_LAST_SYNC_STATUS, "ERR ${e.javaClass.simpleName}")
                .apply()
            Result.retry()
        }
    }

    private fun encryptEnvelope(plaintext: String, keyHex: String): String {
        val keyBytes = hexToBytes(keyHex)
        val nonce = ByteArray(12)
        SecureRandom().nextBytes(nonce)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, SecretKeySpec(keyBytes, "AES"), GCMParameterSpec(128, nonce))
        val ciphertext = cipher.doFinal(plaintext.toByteArray(Charsets.UTF_8))
        return JSONObject().apply {
            put("alg", "AES-256-GCM")
            put("nonce_b64", Base64.encodeToString(nonce, Base64.NO_WRAP))
            put("ciphertext_b64", Base64.encodeToString(ciphertext, Base64.NO_WRAP))
        }.toString()
    }

    private fun hexToBytes(hex: String): ByteArray {
        val len = hex.length
        val out = ByteArray(len / 2)
        var i = 0
        while (i < len) {
            out[i / 2] = ((Character.digit(hex[i], 16) shl 4) + Character.digit(hex[i + 1], 16)).toByte()
            i += 2
        }
        return out
    }
}
