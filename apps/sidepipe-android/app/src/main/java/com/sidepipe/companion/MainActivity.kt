package com.sidepipe.companion

import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.provider.Settings
import android.view.View
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.Switch
import android.widget.TextView
import androidx.appcompat.app.AppCompatActivity
import androidx.work.Constraints
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import org.json.JSONObject
import java.util.concurrent.TimeUnit

class MainActivity : AppCompatActivity() {

    private lateinit var status: TextView
    private lateinit var urlInput: EditText
    private lateinit var tokenInput: EditText
    private lateinit var mailboxInput: EditText
    private lateinit var keyInput: EditText
    private lateinit var pkgInput: EditText
    private lateinit var enableSwitch: Switch

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val prefs = getSharedPreferences(Prefs.NAME, Context.MODE_PRIVATE)

        status = TextView(this).apply {
            textSize = 15f
        }
        enableSwitch = Switch(this).apply {
            text = "Capture notifications"
            isChecked = prefs.getBoolean(Prefs.KEY_ENABLED, true)
            setOnCheckedChangeListener { _, checked ->
                prefs.edit().putBoolean(Prefs.KEY_ENABLED, checked).apply()
                refreshStatus()
            }
        }
        urlInput = EditText(this).apply {
            hint = "Relay URL (default: https://contextsync.intitech.dev)"
            val saved = prefs.getString(Prefs.KEY_SERVER_URL, "")
            setText(if (saved.isNullOrBlank()) "https://contextsync.intitech.dev" else saved)
        }
        tokenInput = EditText(this).apply {
            hint = "Auth Bearer token"
            setText(prefs.getString(Prefs.KEY_TOKEN, ""))
        }
        mailboxInput = EditText(this).apply {
            hint = "contextsync Mailbox ID (blank for LAN)"
            setText(prefs.getString(Prefs.KEY_MAILBOX_ID, ""))
        }
        keyInput = EditText(this).apply {
            hint = "E2EE Key (64 hex chars)"
            setText(prefs.getString(Prefs.KEY_E2EE_KEY_HEX, ""))
        }
        pkgInput = EditText(this).apply {
            hint = "Allowed packages (comma-separated)"
            val pkgs = prefs.getStringSet(
                Prefs.KEY_ALLOWED_PACKAGES,
                setOf("com.whatsapp", "com.slack", "com.google.android.gm", "com.discord")
            ) ?: emptySet()
            setText(pkgs.joinToString(","))
        }

        val advancedBox = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            visibility = View.GONE
            addView(urlInput)
            addView(tokenInput)
            addView(mailboxInput)
            addView(keyInput)
            addView(pkgInput)
        }

        val pastePairBtn = Button(this).apply {
            text = "Paste Pairing Link & Connect"
            setOnClickListener {
                val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                val clip = cm.primaryClip?.getItemAt(0)?.coerceToText(this@MainActivity)?.toString()?.trim().orEmpty()
                if (!applyPairingString(clip)) {
                    status.text = "Clipboard doesn't contain a valid sidepipe://pair link or JSON."
                }
            }
        }
        val permBtn = Button(this).apply {
            text = "Enable Notification Access"
            setOnClickListener {
                startActivity(Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS))
            }
        }
        val syncNowBtn = Button(this).apply {
            text = "Send Test Ping & Sync Now"
            setOnClickListener {
                enqueueHeartbeatPing()
                status.text = "Sending encrypted ping..."
            }
        }
        val toggleAdvBtn = Button(this).apply {
            text = "Show Advanced Settings"
            setOnClickListener {
                val show = advancedBox.visibility != View.VISIBLE
                advancedBox.visibility = if (show) View.VISIBLE else View.GONE
                text = if (show) "Hide Advanced Settings" else "Show Advanced Settings"
            }
        }
        val saveBtn = Button(this).apply {
            text = "Save Advanced Settings"
            setOnClickListener {
                saveFromInputs()
            }
        }
        advancedBox.addView(saveBtn)

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(44, 44, 44, 44)
            addView(status)
            addView(enableSwitch)
            addView(pastePairBtn)
            addView(permBtn)
            addView(syncNowBtn)
            addView(toggleAdvBtn)
            addView(advancedBox)
        }
        setContentView(ScrollView(this).apply { addView(root) })

        refreshStatus()
        handleDeepLink(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleDeepLink(intent)
    }

    private fun handleDeepLink(intent: Intent?) {
        val data: Uri = intent?.data ?: return
        if (data.scheme == "sidepipe" && data.host == "pair") {
            applyPairingString(data.toString())
        }
    }

    private fun applyPairingString(raw: String): Boolean {
        if (raw.isBlank()) return false
        return try {
            val (relay, mailbox, token, key) = if (raw.startsWith("sidepipe://pair")) {
                val u = Uri.parse(raw)
                Quad(
                    u.getQueryParameter("url") ?: "https://contextsync.intitech.dev",
                    u.getQueryParameter("mailbox").orEmpty(),
                    u.getQueryParameter("token").orEmpty(),
                    u.getQueryParameter("key").orEmpty()
                )
            } else {
                val j = JSONObject(raw)
                Quad(
                    j.optString("relay_url", "https://contextsync.intitech.dev"),
                    j.optString("mailbox_id", ""),
                    j.optString("auth_token", ""),
                    j.optString("e2ee_key_hex", "")
                )
            }
            if (token.isBlank()) return false
            urlInput.setText(relay)
            mailboxInput.setText(mailbox)
            tokenInput.setText(token)
            keyInput.setText(key)
            saveFromInputs("Paired & scheduled!")
            true
        } catch (_: Exception) {
            false
        }
    }

    private fun saveFromInputs(prefix: String = "Saved!") {
        val prefs = getSharedPreferences(Prefs.NAME, Context.MODE_PRIVATE)
        val allowed = pkgInput.text.toString()
            .split(",")
            .map { it.trim() }
            .filter { it.isNotEmpty() }
            .toSet()
        val isRelay = mailboxInput.text.toString().trim().isNotEmpty()
        prefs.edit()
            .putBoolean(Prefs.KEY_ENABLED, enableSwitch.isChecked)
            .putString(Prefs.KEY_SERVER_URL, urlInput.text.toString().trim())
            .putString(Prefs.KEY_TOKEN, tokenInput.text.toString().trim())
            .putString(Prefs.KEY_MAILBOX_ID, mailboxInput.text.toString().trim())
            .putString(Prefs.KEY_E2EE_KEY_HEX, keyInput.text.toString().trim())
            .putStringSet(Prefs.KEY_ALLOWED_PACKAGES, allowed)
            .apply()
        schedulePeriodicSync(isRelay)
        // Automatically send an encrypted heartbeat ping so both phone & PC show live proof.
        enqueueHeartbeatPing()
        val mode = if (isRelay) "contextsync E2EE (4G/5G + Wi-Fi)" else "LAN Wi-Fi"
        status.text = "$prefix [$mode] Sending connection proof ping..."
    }

    private fun enqueueHeartbeatPing() {
        val now = System.currentTimeMillis()
        val ping = JSONObject().apply {
            put("dedup_key", "ping-${android.os.Build.MODEL.replace(" ", "-").lowercase()}-$now")
            put("event_type", "action")
            put("occurred_at", now)
            put("title", "Connection proof ping (${android.os.Build.MODEL})")
            put("search_text", "sidepipe connection proof heartbeat ${android.os.Build.MODEL}")
            put("payload", JSONObject().apply {
                put("app_name", "sidepipe_companion")
                put("command_or_action", "heartbeat_ping")
                put("workspace_path", JSONObject.NULL)
                put("duration_sec", JSONObject.NULL)
                put("exit_code", 0)
            })
        }
        Outbox.enqueue(this, ping)
        val req = OneTimeWorkRequestBuilder<SyncWorker>().build()
        val wm = WorkManager.getInstance(this)
        wm.enqueue(req)
        wm.getWorkInfoByIdLiveData(req.id).observe(this) { info ->
            if (info != null && info.state.isFinished) {
                refreshStatus()
            }
        }
    }

    private fun refreshStatus() {
        val prefs = getSharedPreferences(Prefs.NAME, Context.MODE_PRIVATE)
        val paired = !prefs.getString(Prefs.KEY_TOKEN, "").isNullOrBlank()
        val isRelay = !prefs.getString(Prefs.KEY_MAILBOX_ID, "").isNullOrBlank()
        val lastStatus = prefs.getString(Prefs.KEY_LAST_SYNC_STATUS, "Never") ?: "Never"
        val lastAt = prefs.getLong(Prefs.KEY_LAST_SYNC_AT, 0L)
        val timeStr = if (lastAt > 0L) {
            java.text.SimpleDateFormat("HH:mm:ss", java.util.Locale.getDefault()).format(java.util.Date(lastAt))
        } else {
            "-"
        }
        val mode = when {
            !paired -> "Not paired"
            isRelay -> "Paired [contextsync E2EE]"
            else -> "Paired [LAN Wi-Fi]"
        }
        status.text = "Status: $mode\nLast sync: $lastStatus @ $timeStr\nQueued: ${Outbox.peekAll(this).length()}"
    }

    private fun schedulePeriodicSync(useAnyNetwork: Boolean) {
        val constraints = Constraints.Builder()
            .setRequiredNetworkType(
                if (useAnyNetwork) NetworkType.CONNECTED else NetworkType.UNMETERED
            )
            .build()
        val req = PeriodicWorkRequestBuilder<SyncWorker>(15, TimeUnit.MINUTES)
            .setConstraints(constraints)
            .build()
        WorkManager.getInstance(this).enqueueUniquePeriodicWork(
            "sidepipe_wifi_sync",
            ExistingPeriodicWorkPolicy.UPDATE,
            req
        )
    }

    private data class Quad(val a: String, val b: String, val c: String, val d: String)
}
