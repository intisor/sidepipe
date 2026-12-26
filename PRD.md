# Product Requirements Document: Sidepipe

- **Working Name:** Sidepipe
- **Core Daemon:** `sidepiped`
- **Version:** 1.0 (Draft)
- **Date:** 2026-12-24
- **Product Model:** Open-Core Infrastructure (`sidepiped`) + Flagship Power-User Client

---

## 1. Executive Summary & Vision

**Sidepipe** is a local-first, cross-device context engine and power-user memory tool built on the **Local-Exhaust Computing** paradigm. Instead of relying on fragmented, rate-limited, OAuth-gated cloud APIs, Sidepipe taps the local disk caches of desktop applications and the live OS event streams of Android devices.

It normalizes, scrubs, filters, and stitches raw exhaust into a unified, queryable, end-to-end encrypted (E2EE) timeline—exposed simultaneously to AI agents via a **scoped MCP server** and to humans via a sub-second desktop/mobile command palette.

### Dual-Track Strategy

- **Track A — Infrastructure (Open Source):** A headless, low-overhead background daemon (`sidepiped`) with a community-extensible **AdapterV1** plugin specification, a local SQLite/FTS5 index (with optional vector extension), and a zero-trust MCP/REST exposure layer.
- **Track B — Flagship Client (Commercial / Power-User):** A native-feeling desktop and mobile companion app built exclusively on top of `sidepiped`'s local API (`127.0.0.1`), delivering instant cross-device recall, visual session timelines, E2EE device sync, and automated local event triggers.

---

## 2. Problem Statement

Modern knowledge workers and developers operate across 10+ siloed applications spanning at least two devices (laptop and phone).

1. **Fragmented Context:** A single task spans a Git commit, 14 browser tabs, a terminal error, a WhatsApp message, and a downloaded PDF. No single app sees the whole picture.
2. **Cloud-API Friction:** Cross-app integrations via official APIs demand OAuth approvals, recurring fees, and fragile platform compliance—and many apps (personal WhatsApp, local IDEs) expose no viable API at all.
3. **Agent Blindness:** Local and cloud AI agents are blind to what the user is actively working on across devices unless the user manually copy-pastes context.
4. **Cold-Start & Privacy Friction:** Existing "AI memory" tools either demand manual note-taking (high friction) or record continuous screen video and upload it to the cloud (high storage cost, severe privacy risk).

---

## 3. System Architecture Overview

```text
[ Desktop Disk Caches ]               [ Android Live Streams ]
(SQLite, LevelDB, .git)               (Notifications, MediaStore)
          │                                       │
          ▼                                       ▼
┌──────────────────────────────────────────────────────────┐
│  LAYER 1: HARVESTERS (Pluggable AdapterV1 Runtime)       │
│  Lock-free snapshots, delta cursors, OS-safe reads       │
└────────────────────────────┬─────────────────────────────┘
                             ▼
┌──────────────────────────────────────────────────────────┐
│  LAYER 2: SANITIZATION & INTELLIGENCE ENGINE             │
│  Pre-Ingestion Scrubber -> Noise Gate ->                 │
│  Entity/Alias Resolution -> Session Stitching            │
└────────────────────────────┬─────────────────────────────┘
                             ▼
┌──────────────────────────────────────────────────────────┐
│  LAYER 3: LOCAL BRAIN & E2EE SYNC                        │
│  SQLite (WAL) + FTS5 + Optional Vectors +                │
│  Memory Decay (TTL) + Encrypted Delta Sync               │
└──────────────┬──────────────────────────┬────────────────┘
               ▼                          ▼
┌──────────────────────────┐  ┌────────────────────────────┐
│  LAYER 4A: AGENT BUS     │  │  LAYER 4B: HUMAN UI        │
│  Scoped MCP Server       │  │  Command Palette           │
│  Local REST / WebSocket  │  │  Timeline & Triggers       │
└──────────────────────────┘  └────────────────────────────┘
```

### Contracts & Specs

- Database schema: [`contracts/schema.sql`](./contracts/schema.sql)
- Adapter plugin contract: [`contracts/adapter-v1.schema.json`](./contracts/adapter-v1.schema.json)
- Scoped MCP tool contract: [`contracts/mcp-tools.schema.json`](./contracts/mcp-tools.schema.json)
- Scrubber, Noise Gate, TTL & Snapshot spec: [`contracts/scrub-and-noise.spec.md`](./contracts/scrub-and-noise.spec.md)

---

## 4. Functional Requirements

### 4.1 Harvesters & Adapter Plugin Specification

Every data source is an isolated adapter conforming to `AdapterV1` ([`contracts/adapter-v1.schema.json`](./contracts/adapter-v1.schema.json)).

**Desktop Ingestion (Disk-Exhaust):**
- **Lock-Free Snapshot Reading:** Adapters must never open live application SQLite databases in read-write mode. They must copy the target DB (plus `-wal` and `-shm` if present) to an ephemeral temp directory (or fall back to immutable read-only mode), diff against the stored cursor, and immediately delete the temp copy. See [`contracts/scrub-and-noise.spec.md`](./contracts/scrub-and-noise.spec.md#5-os-safe-sqlite-snapshot-procedure).
- **Initial Core Adapters (v0.1–v0.5):**
  - `chromium_history` (Chrome, Edge, Brave): Read `History` (`urls`, `visits`, `downloads`) and `Bookmarks`. Strictly **forbid** touching `Cookies`, `Login Data`, or `Web Data`.
  - `git_shell`: Watch `.git/logs/HEAD` across configured workspace roots and shell histories (PowerShell `ConsoleHost_history.txt`, Zsh, Bash).
  - `vscode_state`: Parse VS Code `state.vscdb` for active workspaces and recently opened files.
  - `fs_artifacts`: Watch `Screenshots` and `Downloads` folders for new files.

**Android Ingestion (Stream-Exhaust):**
- `NotificationListenerService`: Capture incoming notifications (package, title/sender, body, timestamp) from user-approved apps.
- `MediaStore` observer: Detect new screenshots, downloaded PDFs, and WhatsApp media files.
- `UsageStatsManager`: Capture coarse foreground-app sessions to anchor mobile timelines.

### 4.2 Universal Event Schema

All adapters normalize raw data into five canonical event primitives (see [`contracts/schema.sql`](./contracts/schema.sql)):

| Primitive | Description | Core Payload Fields |
|---|---|---|
| `visit` | Web pages, docs, tabs | `url`, `domain`, `title`, `referrer_url`, `dwell_time_sec` |
| `message` | Chats, emails, notifications | `platform`, `thread_id`, `sender_raw`, `direction`, `snippet` |
| `artifact` | Files, PDFs, screenshots, commits | `file_path`, `mime_type`, `source_url`, `extracted_text`, `sha256` |
| `action` | Terminal commands, app switches, branch checkouts | `app_name`, `command_or_action`, `workspace_path`, `exit_code` |
| `commitment` | Extracted promises, deadlines, follow-ups | `source_event_id`, `counterparty_raw`, `due_hint`, `status` |

### 4.3 Intelligence Layer (Local Processing)

1. **Noise Gate (Pre-Storage Filtering):** Drop ephemeral junk before writing to SQLite (OAuth redirects, `localhost` reload spam, `<3s` dwell visits, Android boilerplate notifications).
2. **Memory Decay (TTL Engine):**
   - `ephemeral` (**7 days**): Raw app switches, routine commands (`ls`, `cd`, `git status`).
   - `standard` (**90 days**): General web visits, non-priority notifications.
   - `long_term` (**permanent**): Git commits, downloaded docs, stitched sessions, commitments, starred/referenced items.
3. **Local Entity & Alias Resolution:** Maintain `entities` and `entity_aliases` mapping disparate identifiers (phone, `@handle`, email, GitHub username) to one canonical entity ID, with one-click merge in the UI.
4. **Session Stitching Engine:** Cluster events within a configurable sliding window (default: **20 minutes**) sharing common entities, domains, or workspace paths into a unified `sessions` record.

### 4.4 Active Trigger Engine (Local Event Hooks)

User-defined rules following `IF <event_match> THEN <local_action>`:
- `message` matching bank credit/debit pattern → extract amount/sender and append to a local CSV/SQLite ledger.
- `action` (Git branch checkout) → surface a desktop notification with the last 3 docs URLs from the previous session on that branch.
- `artifact` (new screenshot) → run desktop-side OCR and index extracted text.

### 4.5 Exposure Layer (Agent & Developer APIs)

- **Scoped MCP Server:** Exposes `search_context`, `get_recent_sessions`, `get_entity_timeline`, and `list_open_commitments` gated by capability tokens ([`contracts/mcp-tools.schema.json`](./contracts/mcp-tools.schema.json)).
- **Local REST & WebSocket API:** Bound strictly to `127.0.0.1` for the flagship client and local scripts.

### 4.6 Flagship Power-User Client UI

- **Global Command Palette (`Ctrl+Space` / `Alt+K`):** Sub-100ms search across desktop and mobile events.
- **Session Timeline View:** Groups the day into coherent work blocks instead of flat logs.
- **Privacy & Redaction Dashboard:** Per-app/per-chat toggles, domain blacklist, and a **Panic Wipe** control (last 15 min / 1 hr / 24 hr).

---

## 5. Cross-Device Sync & Asymmetric Compute

1. **Dumb Mobile Collector:** Zero OCR, zero vector embedding, zero session stitching on Android. Buffers lightweight JSON deltas and media hashes.
2. **Smart Desktop Hub:** Over shared Wi-Fi/LAN (or an optional E2EE relay), Android pushes deltas to `sidepiped`. The desktop performs heavy compute (OCR, embeddings, stitching) and syncs the compact index back.
3. **End-to-End Encryption (E2EE):** All cross-device payloads are encrypted client-side (`XChaCha20-Poly1305`) using a key derived during QR-code pairing. Optional cloud relays see only opaque ciphertext.

---

## 6. Security, Privacy & OS Trust Model

| Threat / Risk | Mandatory Mitigation |
|---|---|
| Antivirus / SmartScreen false positives ("infostealer" heuristics) | Never touch browser `Cookies`, `Login Data`, or credential vaults. Code-sign public binaries. Offer an optional browser extension as an AV-friendly alternative to raw `History` reads. |
| Sensitive data leakage (OTPs, API keys, passwords) | Pre-Ingestion Scrubbing in memory before any DB write: deterministic regex + Shannon entropy redaction ([`contracts/scrub-and-noise.spec.md`](./contracts/scrub-and-noise.spec.md)). |
| Rogue / prompt-injected AI agents | Scoped capability tokens (ACL) per MCP client stored hashed in `acl_tokens`. Zero-trust even on `127.0.0.1`. |
| Local DB theft on disk | Support SQLCipher encryption at rest unlocked via OS keychain (Windows DPAPI / macOS Keychain). |

---

## 7. Non-Functional Requirements (Performance Budgets)

- **Desktop Daemon RAM:** < 40 MB idle, < 120 MB during active OCR/embedding bursts.
- **Desktop Daemon CPU:** < 1% average background utilization.
- **Search Latency:** < 50 ms for FTS5 keyword queries; < 200 ms for hybrid semantic queries over 100k events.
- **Android Battery Impact:** < 2% daily battery consumption (batched `WorkManager` syncs, zero on-device ML).
- **Offline-First:** 100% of core capture, search, and MCP features work with zero internet connectivity.

---

## 8. Technology Strategy

- **Language-Agnostic Core Contracts First:** `schema.sql`, `adapter-v1.schema.json`, and `mcp-tools.schema.json` decouple the spec from the runtime.
- **v0.1 Prototyping Path:** Validate the loop immediately using an already-installed runtime (Node/TypeScript, Python 3.14, or .NET) to avoid toolchain setup drag.
- **Long-Term Open-Core Target:** **Rust** (`sidepiped` + `rusqlite` bundled SQLCipher + `rmcp` + `uniffi-rs` shared scrubber/crypto for Kotlin Android + **Tauri 2.0** client + Wasm-sandboxed community adapters).

---

## 9. Phased Rollout Roadmap

### Phase 1: v0.1 — The Vertical Slice
- Core daemon with SQLite WAL + FTS5 + Pre-Ingestion Scrubber.
- 2 Adapters: Chromium `History` (lock-free snapshot) + `.git` / PowerShell history.
- Scoped MCP server (`search_context`).
- **Exit Criteria:** Query an IDE/local agent about yesterday's coding and browsing with zero manual input.

### Phase 2: v0.5 — Power-User Client & Intelligence
- Tauri Global Command Palette and Session Timeline UI.
- Noise Gate, TTL Decay worker, Session Stitcher, Entity/Alias resolution, Panic Wipe, Trigger rules v1.

### Phase 3: v0.8 — Cross-Device Android Companion
- Kotlin Android collector (`NotificationListenerService` + `MediaStore`).
- QR pairing + E2EE LAN delta sync (Asymmetric Compute) + desktop-side OCR.

### Phase 4: v1.0 — Open-Core Launch
- Public `AdapterV1` SDK (plus Wasm sandbox direction) and community adapters (Slack, Discord, WhatsApp Desktop, Obsidian).
- Signed desktop installers and optional paid Pro tier for managed E2EE cloud relay.

---

## 10. Success Metrics & Defensibility

- **North Star Metric:** Weekly Active Recalls (successful cross-app/cross-device context retrievals by user or agent).
- **Defensibility Pillars:**
  1. **Community Adapter Ecosystem:** Shared open-source parser maintenance (`yt-dlp` model).
  2. **Compounding Longitudinal Graph:** Stitched, entity-resolved history that outlives app caches.
  3. **Zero-Trust Agent Hub:** One permission-scoped memory bus shared by all of a user's AI agents.
