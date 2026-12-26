# Data Model & Sync Design

Canonical DDL lives in [`contracts/schema.sql`](../contracts/schema.sql). This document explains invariants, indexing, and cross-device sync semantics.

## 1. Core Tables

| Table | Purpose | Key Invariants |
|---|---|---|
| `schema_meta` | Schema version tracking (`0.1.0`) | Used for forward migrations |
| `devices` | Local machine + paired phones/laptops | `is_local = 1` for host daemon |
| `sources` | Registered adapter instances + `cursor_json` | Cursor updated atomically with ingested batch |
| `events` | 5 universal primitives (`visit`, `message`, `artifact`, `action`, `commitment`) | `dedup_key UNIQUE` guarantees idempotent re-ingestion |
| `events_fts` | FTS5 virtual table (`porter unicode61`) | Kept in sync by `AFTER INSERT/DELETE/UPDATE` triggers |
| `entities` / `entity_aliases` | Canonical identity graph across apps | `UNIQUE(namespace, alias_value)` prevents duplicate alias bindings |
| `sessions` | Stitched cross-app work blocks | Sliding 20-min window with workspace/domain/entity affinity |
| `acl_tokens` | Zero-trust MCP capability tokens | Stores `token_hash` only; `revoked_at` disables immediately |
| `domain_blacklist` / `app_blocklist` | User privacy exclusions | Checked before writing events |
| `triggers` | Local event hooks (`IF match THEN action`) | Evaluated after scrub/noise gate |
| `sync_cursors` | Per-peer delta sync bookmarks | Tracks pull/push timestamps and last event ID |

## 2. Idempotency & Deduplication

Every adapter computes a deterministic `dedup_key`:
- **Chromium `History`:** `sha256(source_id + "|" + visit_time_us + "|" + url)`
- **PowerShell history:** `sha256(source_id + "|line|" + line_index + "|" + cmd)`
- **Git reflog:** `sha256(source_id + "|" + line_index + "|" + commit_hash + "|" + message)`

Because `events.dedup_key` has a `UNIQUE` constraint and `ingest_batch` uses `INSERT OR IGNORE`, re-running `sidepiped ingest` safely yields `inserted=0, dup=N`.

## 3. FTS5 Search & ACL Filtering

Queries pass through `sanitize_fts_query` (wraps terms in double quotes to prevent FTS5 syntax injection) and rank via `bm25(events_fts)`. Results are filtered in SQL/application layer against `AclScope`:
1. `event_type` must be in `scope.allowed_types`
2. `source_id` must match `scope.allowed_sources` (`*`, exact match, or `<prefix>.*`)
3. `occurred_at >= now_ms() - max_lookback_hours * 3_600_000` (if bounded)

## 4. Memory Decay (TTL)

| Tier | TTL | Default Assignment |
|---|---|---|
| `ephemeral` | 7 days | Routine shell commands (`ls`, `dir`, `cd`, `pwd`, `cls`, `clear`, `exit`, `history`, `git status`), raw app switches |
| `standard` | 90 days | Web `visit`, non-starred `message`, non-commit `action` |
| `long_term` | `NULL` (permanent) | `artifact` (git commits, PDFs, downloads), `commitment`, starred events, stitched `sessions` |

## 5. E2EE Cross-Device Sync (Phase 3 Spec)

- **Asymmetric Compute:** Android buffers lightweight normalized JSON events and file hashes; desktop performs OCR, embeddings, and session stitching.
- **Transport:** LAN discovery via mDNS first; optional opaque relay server for remote/cellular sync.
- **Envelope:** Each batch is encrypted with `XChaCha20-Poly1305` (random 24-byte nonce per message) and authenticated with device pairing keys stored in `devices.public_key_b64`.
- **Conflict Resolution:** Events are append-only by `dedup_key` (set union). Stars and commitment statuses use Last-Write-Wins (LWW) timestamps.
