# Sidepipe Bridge (MV3 Browser Extension)

Microsoft Defender–friendly browser integration for **Sidepipe**. Uses official browser **Native Messaging** (`com.sidepipe.bridge`) to send active tab visit metadata directly to `sidepiped native-host` over stdio — no scraping `%LOCALAPPDATA%\Google\Chrome\User Data`, no cookies, no passwords, and no HTTP ports.

## Permissions (Minimal)
- `tabs` — read active tab URL and title when you switch/finish loading a tab.
- `nativeMessaging` — pipe normalized `visit` events to `sidepiped.exe native-host`.
- `storage` — buffer queued events while offline + store pause toggle & blocked domains.
- `alarms` — retry flushing the queue once per minute.

## Install & Connect
1. Open `chrome://extensions` (or `edge://extensions` / `brave://extensions`).
2. Enable **Developer mode** and click **Load unpacked**.
3. Select this folder: `extensions/sidepipe-bridge`.
4. Copy the generated **Extension ID** and register the local native host (per-user `HKCU`, no admin needed):
   ```powershell
   .\extensions\sidepipe-bridge\register-host.ps1 -ExtensionId "<YOUR_EXTENSION_ID>"
   ```
5. Optionally run `sidepiped watch --inbox-only` so `sidepiped` never reads browser `User Data` folders directly.
