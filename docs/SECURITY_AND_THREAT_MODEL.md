# Security & Threat Model

Sidepipe intentionally aggregates high-value personal context into one queryable local index. Security is therefore enforced as **pre-storage invariants**, not after-the-fact UI warnings.

## 1. Threat Matrix & Mitigations

| Threat (STRIDE) | Risk | Mandatory Mitigation | Current v0.1 Status |
|---|---|---|---|
| **Antivirus / SmartScreen false positives** ("infostealer" heuristics) | Unsigned binary touching browser profile folders triggers Windows Defender quarantine. | Hard-refuse `Cookies`, `Login Data`, `Login Data for Account`, `Web Data`, `Local State` in `snapshot.rs`. Code-sign public releases. Offer optional browser extension alternative. | Path deny-list enforced in `SqliteSnapshot::create`. |
| **Sensitive data leakage** (Information Disclosure) | Terminal history, URLs, or chat notifications contain API keys, JWTs, OTPs, passwords, or card numbers. | Deterministic in-memory scrubber runs **before** every SQLite insert. Plaintext secrets never touch `events` or `events_fts`. | Implemented in `crates/sidepipe-core/src/scrubber.rs` (`scrub_count` recorded per row). |
| **Prompt-injected or over-privileged AI agent** (Elevation of Privilege) | An IDE coding agent with MCP access reads private WhatsApp DMs or bank alerts. | Scoped capability tokens stored as SHA-256 hashes in `acl_tokens`. Every MCP call filters by `allowed_types`, `allowed_sources`, and `max_lookback_hours`. | Implemented in `db.rs` and `mcp.rs`. Plaintext token printed once on creation. |
| **Local DB theft at rest** (Information Disclosure) | Stolen laptop exposes `sidepipe.db`. | Encrypt DB with SQLCipher unlocked via Windows DPAPI / macOS Keychain. | Planned (Phase 2/4); bundled SQLite in v0.1. |
| **Live DB corruption / lock contention** (Tampering / DoS) | Reading Chrome's live `History` DB in RW mode corrupts or locks the browser. | Copy DB + `-wal` + `-shm` to ephemeral temp dir, open `SQLITE_OPEN_READ_ONLY`, delete via RAII `Drop`. | Implemented in `crates/sidepiped/src/snapshot.rs`. |
| **Unwanted recent capture** (Privacy) | User visits a sensitive page before blacklisting it. | `domain_blacklist`, `app_blocklist`, and `sidepiped wipe --minutes N`. | `domain_blacklist` & `wipe` implemented in v0.1. |
| **Malicious community adapter** (Tampering / Exfil) | Third-party parser reads unrelated files or phones home. | `AdapterV1` sets `requires_network: false` and explicit `declared_paths`; Phase 4 executes third-party adapters inside a zero-network Wasm sandbox. | Contract enforced in `adapter-v1.schema.json`; Wasm planned Phase 4. |

## 2. Cryptographic & Secret Rules

- **ACL tokens:** Generated with UUIDv4 entropy (`sp_<hex>`), stored **only** as SHA-256 hash (`acl_tokens.token_hash`).
- **E2EE sync (Phase 3):** Device pairing exchanges X25519 keys via QR code; payloads encrypted client-side with `XChaCha20-Poly1305`. Any cloud relay sees opaque ciphertext only.
- **No telemetry by default:** `sidepiped` makes zero outbound network calls.

## 3. Microsoft Defender & AV-Friendly Operations

Unsigned binaries that repeatedly open files under `%LOCALAPPDATA%\Google\Chrome\User Data` resemble infostealer Trojans to heuristic engines. Sidepipe mitigates this structurally:

1. **Defender-Friendly `--inbox-only` Mode:** Pass `--inbox-only` to `sidepiped ingest` or `sidepiped watch` so the binary **never reads browser `User Data` folders**. Instead, push `NormalizedEvent` JSONL lines into `%LOCALAPPDATA%\Sidepipe\inbox\*.jsonl` (from an optional browser extension or script).
2. **Change-Gated Polling:** `sidepiped watch` (minimum `30s`, default `300s` interval) checks each source file's `(size, mtime)` before taking any snapshot, avoiding aggressive repeated reads.
3. **Hard Credential Deny-List:** `SqliteSnapshot::create` unconditionally refuses `Cookies`, `Login Data`, `Login Data for Account`, `Web Data`, and `Local State`.
4. **Release Hygiene (Public Distribution):** Code-sign release binaries with Authenticode (EV/OV or Azure Trusted Signing) and submit false positives directly to Microsoft Security Intelligence (`microsoft.com/wdsi/filesubmission`) rather than instructing users to disable Defender globally.

## 4. Non-Goals / Residual Risks

- `sidepiped` does not protect against an attacker with full local admin/root privileges while the database is unlocked in memory.
- Regex/entropy scrubbing reduces secret exposure dramatically but cannot guarantee 100% recall on arbitrary custom secret formats (e.g., short plaintext passwords without a `password=` key). Users should maintain `domain_blacklist` and `app_blocklist` for sensitive services.
