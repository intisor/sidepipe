# Sidepipe Command Palette UI (Phase C — Tauri 2.0 Shell)

Frontend scaffold for the sub-100ms `Ctrl+Space` desktop recall palette, Session Timeline, and Privacy/Panic Wipe dashboard. Talks exclusively to `sidepipe-core` via Tauri `invoke()` commands (`search_context`, `get_recent_sessions`, `panic_wipe`).

## Next Command (When Ready to Bundle Native Window)
```powershell
cd apps/sidepipe-ui
npm install
npx @tauri-apps/cli@latest init
npx @tauri-apps/cli@latest dev
```
