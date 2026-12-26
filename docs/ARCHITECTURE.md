# Sidepipe Architecture

> **Status:** v0.1 implementation aligned with [PRD.md](../PRD.md) and [`contracts/`](../contracts/).

## 1. High-Level Overview

Sidepipe is a **local-first, zero-OAuth context engine** split into a pure core library (`sidepipe-core`) and a headless daemon/CLI host (`sidepiped`). Future clients (Tauri 2.0 desktop UI, Kotlin Android companion via `uniffi-rs`, Wasm-sandboxed community adapters) consume the same core library and contracts.

```mermaid
flowchart TD
    subgraph Sources["Local Exhaust Sources"]
        CH["Chromium History (Chrome/Edge/Brave)"]
        PS["PowerShell ConsoleHost_history.txt"]
        GIT[".git/logs/HEAD"]
        AND["Android Stream (Phase 3)"]
    end

    subgraph Harvesters["Layer 1: sidepiped Adapters"]
        SNAP["SqliteSnapshot (RAII temp copy, RO)"]
        LOG["Incremental Line Readers"]
    end

    subgraph Core["Layer 2 & 3: sidepipe-core"]
        NOISE["Noise Gate + TTL Classifier"]
        SCRUB["Pre-Ingestion Scrubber"]
        DB["SQLite WAL + FTS5 + ACL Tokens"]
    end

    subgraph Bus["Layer 4: Exposure"]
        CLI["sidepiped CLI"]
        MCP["Scoped MCP Server (stdio JSON-RPC 2.0)"]
    end

    CH --> SNAP
    PS --> LOG
    GIT --> LOG
    AND -.-> Core
    SNAP --> NOISE
    LOG --> NOISE
    NOISE --> SCRUB
    SCRUB --> DB
    DB --> CLI
    DB --> MCP
```

## 2. Workspace & Crate Boundaries

| Path | Responsibility | Platform Assumptions |
|---|---|---|
| `crates/sidepipe-core` | Canonical types (`types.rs`), Pre-Ingestion Scrubber (`scrubber.rs`), Noise Gate (`noise.rs`), SQLite WAL/FTS5/ACL layer (`db.rs`). | Pure Rust + bundled SQLite. Zero OS-specific filesystem crawling. Target for `uniffi-rs` Kotlin bindings. |
| `crates/sidepiped` | Lock-free snapshotter (`snapshot.rs`), desktop adapters (`adapters/`), stdio MCP server (`mcp.rs`), CLI (`main.rs`). | Host OS paths (`%LOCALAPPDATA%`, `%APPDATA%`, `%TEMP%`). |
| `contracts/` | Language-agnostic SQLite schema, `AdapterV1` JSON Schema, MCP tool schema, scrubber/noise specification. | Source of truth across runtimes. |

## 3. Data Flow (Ingestion Pipeline)

Every ingestion run is strictly sequential per batch and idempotent:

1. **Source Read:** Adapter reads strictly past `sources.cursor_json`. For SQLite sources (`chromium_history`), `SqliteSnapshot::create` verifies the filename is **not** in `FORBIDDEN_FILE_NAMES`, copies DB + `-wal` + `-shm` to `%TEMP%\sidepipe-snap-<uuid>`, and opens the copy read-only (`SQLITE_OPEN_READ_ONLY`).
2. **Pre-Storage Noise Gate (`noise.rs`):** Drops `chrome://`, `edge://`, `about:`, `devtools://`, `file://`, OAuth bounce URLs, blacklisted domains, `<3s` dwell visits, and Android boilerplate. Routine shell commands (`ls`, `dir`, `cd`, `git status`) are downgraded to `ephemeral` (7-day TTL).
3. **In-Memory Pre-Ingestion Scrubbing (`scrubber.rs`):** Redacts JWTs, API keys, AWS keys, auth headers, `.env` secret assignments, OTPs, Luhn-valid payment cards, and high-entropy tokens (>= 4.5 bits/char) from `title`, `search_text`, and string leaves in `payload_json` (exempting `sha256`, `commit_hash`, `dedup_key`).
4. **Transactional Write (`db.rs`):** Inserts via `INSERT OR IGNORE` keyed on deterministic `dedup_key`, computes `expires_at` from `RetentionTier`, updates FTS5 via SQLite triggers, and advances `sources.cursor_json` atomically in the same transaction.
5. **Cleanup:** `SqliteSnapshot`'s `Drop` impl deletes the temp directory unconditionally.

## 4. Exposure & Zero-Trust Access

- **CLI (`sidepiped search` / `init` / `ingest` / `token` / `wipe`)**: Direct local operator interface.
- **MCP (`sidepiped mcp --token <tok>`)**: Stdio JSON-RPC 2.0 (`protocolVersion: "2024-11-05"`) exposing `search_context` and `list_open_commitments`. Every query intersects caller filters with the resolved `AclScope` (`allowed_types`, `allowed_sources`, `max_lookback_hours`).

## 5. Planned Evolution (Phase 2–4)

- **Phase 2 (v0.5):** Background scheduler loop, TTL decay sweeper, Session Stitcher (20-min sliding window), Entity/Alias merge UI, Local Event Triggers, Tauri 2.0 command palette.
- **Phase 3 (v0.8):** Asymmetric Compute Android companion (`NotificationListenerService` + `MediaStore` + `WorkManager`), QR pairing, `XChaCha20-Poly1305` delta sync over LAN mDNS or opaque relay.
- **Phase 4 (v1.0):** Wasm-sandboxed `AdapterV1` runtime (WASI with directory-scoped preopens and zero network capability) and SQLCipher encryption unlocked via OS keychain.
