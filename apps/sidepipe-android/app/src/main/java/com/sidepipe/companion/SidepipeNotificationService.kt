package com.sidepipe.companion

import android.app.Notification
import android.content.Context
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import org.json.JSONArray
import org.json.JSONObject
import java.security.MessageDigest

/**
 * Battery-friendly, zero-ML NotificationListenerService collector.
 * Strictly mirrors Sidepipe's boilerplate filter + basic OTP/key pre-scrubbing
 * before storing compact JSON events in the local outbox queue.
 */
class SidepipeNotificationService : NotificationListenerService() {

    private val boilerplate = listOf(
        "checking for new messages",
        "backup in progress",
        "usb debugging connected",
        "uploading...",
        "sent a sticker"
    )
    private val summaryStubRegex = Regex("""(?i)^\d+\s+messages?\s+from\s+\d+\s+chats?$""")

    private val otpRegex = Regex(
        """(?i)\b(?:otp|passcode|verification(?:\s+code)?|pin(?:\s+code)?|one[- ]time(?:\s+code)?)\b[^0-9]{0,16}\b\d{4,8}\b"""
    )
    private val apiKeyRegex = Regex(
        """\b(?:sk-[A-Za-z0-9_-]{20,}|AIza[0-9A-Za-z\-_]{35}|gh[pousr]_[A-Za-z0-9]{36,})\b"""
    )

    override fun onNotificationPosted(sbn: StatusBarNotification?) {
        sbn ?: return
        val prefs = getSharedPreferences(Prefs.NAME, Context.MODE_PRIVATE)
        if (!prefs.getBoolean(Prefs.KEY_ENABLED, true)) return

        val pkg = sbn.packageName ?: return
        val allowed = prefs.getStringSet(Prefs.KEY_ALLOWED_PACKAGES, defaultPackages()) ?: defaultPackages()
        if (pkg !in allowed) return

        val extras = sbn.notification?.extras ?: return
        val title = extras.getCharSequence(Notification.EXTRA_TITLE)?.toString()?.trim().orEmpty()
        val shortText = extras.getCharSequence(Notification.EXTRA_TEXT)?.toString()?.trim().orEmpty()
        val bigText = extras.getCharSequence(Notification.EXTRA_BIG_TEXT)?.toString()?.trim().orEmpty()
        val text = if (bigText.length >= shortText.length) bigText else shortText
        if (title.isEmpty() && text.isEmpty()) return

        val lower = text.lowercase()
        if (boilerplate.any { lower.contains(it) }) return
        if (summaryStubRegex.matches(text)) return

        val cleanTitle = scrub(title)
        val cleanText = scrub(text)
        val occurredAt = sbn.postTime
        // Bucket to 5-minute windows so updated WhatsApp/Slack notifications with shifted
        // `postTime` and identical text deduplicate cleanly instead of creating duplicate rows.
        val bucket5m = occurredAt / (5 * 60 * 1000L)
        val dedup = sha256("$pkg|$bucket5m|$cleanTitle|$cleanText")

        val event = JSONObject().apply {
            put("dedup_key", dedup)
            put("event_type", "message")
            put("occurred_at", occurredAt)
            put("title", cleanTitle.take(512))
            put("search_text", "$cleanTitle $cleanText".take(16384))
            put("payload", JSONObject().apply {
                put("platform", pkg)
                put("thread_id", sbn.key)
                put("sender_raw", cleanTitle.ifEmpty { JSONObject.NULL })
                put("direction", "inbound")
                put("snippet", cleanText.take(2000))
                put("app_package", pkg)
            })
        }

        Outbox.enqueue(this, event)
    }

    private fun scrub(raw: String): String {
        return raw
            .replace(apiKeyRegex, "[REDACTED_API_KEY]")
            .replace(otpRegex, "[REDACTED_OTP]")
    }

    private fun sha256(input: String): String {
        val bytes = MessageDigest.getInstance("SHA-256").digest(input.toByteArray(Charsets.UTF_8))
        return bytes.joinToString("") { "%02x".format(it) }
    }

    private fun defaultPackages(): Set<String> = setOf(
        "com.whatsapp",
        "com.slack",
        "com.google.android.gm",
        "com.discord"
    )
}

object Prefs {
    const val NAME = "sidepipe_prefs"
    const val KEY_ENABLED = "enabled"
    const val KEY_SERVER_URL = "server_url"
    const val KEY_TOKEN = "token"
    const val KEY_MAILBOX_ID = "mailbox_id"
    const val KEY_E2EE_KEY_HEX = "e2ee_key_hex"
    const val KEY_ALLOWED_PACKAGES = "allowed_packages"
    const val KEY_OUTBOX = "outbox_json"
    const val KEY_LAST_SYNC_AT = "last_sync_at"
    const val KEY_LAST_SYNC_STATUS = "last_sync_status"
}

object Outbox {
    private const val MAX_ITEMS = 500

    @Synchronized
    fun enqueue(context: Context, event: JSONObject) {
        val prefs = context.getSharedPreferences(Prefs.NAME, Context.MODE_PRIVATE)
        val arr = JSONArray(prefs.getString(Prefs.KEY_OUTBOX, "[]") ?: "[]")
        arr.put(event)
        val trimmed = JSONArray()
        val start = (arr.length() - MAX_ITEMS).coerceAtLeast(0)
        for (i in start until arr.length()) {
            trimmed.put(arr.getJSONObject(i))
        }
        prefs.edit().putString(Prefs.KEY_OUTBOX, trimmed.toString()).apply()
    }

    @Synchronized
    fun peekAll(context: Context): JSONArray {
        val prefs = context.getSharedPreferences(Prefs.NAME, Context.MODE_PRIVATE)
        return JSONArray(prefs.getString(Prefs.KEY_OUTBOX, "[]") ?: "[]")
    }

    @Synchronized
    fun removeByDedupKeys(context: Context, sentKeys: Set<String>) {
        if (sentKeys.isEmpty()) return
        val prefs = context.getSharedPreferences(Prefs.NAME, Context.MODE_PRIVATE)
        val arr = JSONArray(prefs.getString(Prefs.KEY_OUTBOX, "[]") ?: "[]")
        val remaining = JSONArray()
        for (i in 0 until arr.length()) {
            val item = arr.getJSONObject(i)
            if (item.optString("dedup_key") !in sentKeys) {
                remaining.put(item)
            }
        }
        prefs.edit().putString(Prefs.KEY_OUTBOX, remaining.toString()).apply()
    }
}
