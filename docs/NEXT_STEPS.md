# Sidepipe — Complete Next Steps Roadmap

> Current baseline (verified): `sidepipe-core` + `sidepiped` (`4.31 MB` release binary), `8/8` unit tests passing, SQLite WAL + FTS5 + Pre-Ingestion Scrubber + Noise Gate + TTL Decay + Session Stitcher + ACL-scoped MCP server wired into Antigravity + Defender-friendly `jsonl_inbox` + MV3 `sidepipe-bridge` extension + `native-host`.

---

## Track 1: Finish Dogfooding Loop (Immediate — This Week)
1. **Load & register `sidepipe-bridge`** in Chrome/Edge/Brave using [register-host.ps1](../extensions/sidepipe-bridge/register-host.ps1).
2. **Switch daemon to `--inbox-only`:** Run `sidepiped watch --interval-sec 300 --inbox-only --workspace <repo>` (optionally as a Windows Scheduled Task on logon).
3. **Add `VS Code state.vscdb` adapter** (`crates/sidepiped/src/adapters/vscode.rs`) to capture active workspaces and recently opened files into `action`/`artifact` events.
4. **Verify weekly recall quality:** Restart Antigravity, ask it real questions via the `sidepipe` MCP tools (`search_context`, `get_recent_sessions`), and tune Noise Gate / domain blacklist rules based on actual misses.

## Track 2: Hardening & Security (Phase 2 — v0.5)
1. **SQLCipher encryption at rest:** Switch `rusqlite` feature to `bundled-sqlcipher`, unlock key via Windows DPAPI (`keyring` crate).
2. **Code signing & SmartScreen trust:** Sign `sidepiped.exe` with Authenticode / Azure Trusted Signing; submit clean release builds to Microsoft Security Intelligence if flagged.
3. **Entity & Alias Resolution:** Populate `entities` / `entity_aliases` automatically during ingestion and add CLI/UI `entity merge` command.
4. **Local Event Triggers (`triggers` table):** Execute deterministic rules (`IF event matches regex THEN append CSV / desktop toast / run local script`).
5. **Local hybrid semantic search:** Optional `sqlite-vec` + lightweight local embedding model for vibe-based recall alongside FTS5 BM25.
6. **Complete MCP surface:** Implement `get_entity_timeline` and commitment extraction heuristics for `list_open_commitments`.

## Track 3: Flagship Power-User UI (Phase 2 — v0.5)
1. **Tauri 2.0 shell** (`apps/sidepipe-ui`): talks strictly to `sidepipe-core` / local API (zero direct disk scraping).
2. **Global Command Palette (`Ctrl+Space` / `Alt+K`):** sub-100ms FTS5 search with event-type pills and instant copy/open.
3. **Session Timeline View:** grouped work blocks showing linked tabs, commands, commits, and files.
4. **Privacy Dashboard:** one-click `Panic Wipe` (15m / 1h / 24h), app/domain toggles, ACL token manager, and live `redactions` counter.

## Track 4: Cross-Device Android Companion (Phase 3 — v0.8)
1. **Extract `uniffi-rs` crate** exposing `Scrubber`, `NoiseGate`, and E2EE crypto (`XChaCha20-Poly1305`) to Kotlin so redaction rules never drift between desktop and phone.
2. **Kotlin Android collector** (`NotificationListenerService` + `MediaStore` observer + `WorkManager` batched sync; zero on-device ML/OCR).
3. **QR-code device pairing + LAN mDNS delta sync:** push lightweight mobile events to `sidepiped`, run heavy OCR/embedding/stitching on desktop, sync compact index back.

## Track 5: Open-Core Launch & Defensibility (Phase 4 — v1.0)
1. **Wasm-sandboxed `AdapterV1` runtime** (`wasm32-wasip1`, directory-scoped preopens, zero network) for community adapters (Slack, Discord, WhatsApp Desktop, Obsidian, Firefox).
2. **Signed installers** (MSI/NSIS for Windows, DMG for macOS, APK for Android).
3. **Optional Pro tier:** managed E2EE cloud relay for remote cellular sync and encrypted backup (zero-knowledge ciphertext only).
