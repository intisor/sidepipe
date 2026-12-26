# Sidepipe Android Companion (Phase B — v0.1)

Lightweight, battery-friendly Kotlin collector implementing **Asymmetric Compute**:
- Captures notifications **strictly** from user-selected app packages via `NotificationListenerService`.
- Mirrors boilerplate filtering & basic OTP/API-key redaction **before** writing to the local outbox.
- Pushes compact JSON batches over **unmetered Wi-Fi** via `WorkManager` to `sidepiped serve --bind 0.0.0.0:47891` (`POST /v1/ingest`).
- Zero on-device OCR/embeddings, zero `AccessibilityService`, zero `READ_SMS`.

## Setup
1. Start the desktop hub with an `assistant` token:
   ```powershell
   .\target\staging\release\sidepiped.exe token create android-phone --profile assistant
   .\target\staging\release\sidepiped.exe serve --bind 0.0.0.0:47891
   ```
2. Open `apps/sidepipe-android` in Android Studio (or run `gradle assembleDebug` with `ANDROID_HOME=%LOCALAPPDATA%\Android\Sdk` and Java 17).
3. Install on your phone, tap **Open Notification Access Settings**, enable **Sidepipe Companion**, enter your laptop LAN URL (`http://<laptop-ip>:47891`) + Bearer token, and tap **Save & Schedule Wi-Fi Sync**.
