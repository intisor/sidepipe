-- Sidepipe Core Local Database Schema (v0.1)
-- Engine: SQLite 3.45+ (WAL mode, FTS5 enabled)
-- Note: For production deployments, wrap with SQLCipher unlocked via OS keychain.

PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;
PRAGMA busy_timeout = 5000;
PRAGMA temp_store = MEMORY;

-- ============================================================================
-- 1. SCHEMA METADATA
-- ============================================================================
CREATE TABLE IF NOT EXISTS schema_meta (
    key         TEXT PRIMARY KEY,
    value       TEXT NOT NULL,
    updated_at  INTEGER NOT NULL -- Unix epoch milliseconds (UTC)
);

INSERT OR IGNORE INTO schema_meta (key, value, updated_at)
VALUES ('schema_version', '0.1.0', CAST(strftime('%s','now') AS INTEGER) * 1000);

-- ============================================================================
-- 2. DEVICES (Local + Paired Cross-Device Companions)
-- ============================================================================
CREATE TABLE IF NOT EXISTS devices (
    device_id       TEXT PRIMARY KEY,
    name            TEXT NOT NULL,
    platform        TEXT NOT NULL CHECK (platform IN ('windows', 'macos', 'linux', 'android', 'ios')),
    is_local        INTEGER NOT NULL DEFAULT 0 CHECK (is_local IN (0, 1)),
    public_key_b64  TEXT,                       -- X25519 / pairing public key (for E2EE sync)
    last_seen_at    INTEGER,
    created_at      INTEGER NOT NULL
);

-- ============================================================================
-- 3. REGISTERED ADAPTER SOURCES & CURSORS
-- ============================================================================
CREATE TABLE IF NOT EXISTS sources (
    source_id           TEXT PRIMARY KEY,       -- e.g. 'chromium.history.default'
    adapter_id          TEXT NOT NULL,          -- e.g. 'chromium_history'
    adapter_version     TEXT NOT NULL,          -- SemVer
    device_id           TEXT NOT NULL REFERENCES devices(device_id) ON DELETE CASCADE,
    enabled             INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    cursor_json         TEXT NOT NULL DEFAULT '{}',
    config_json         TEXT NOT NULL DEFAULT '{}',
    last_run_at         INTEGER,
    last_error          TEXT,
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_sources_adapter ON sources(adapter_id);

-- ============================================================================
-- 4. ENTITIES & CROSS-APP ALIAS RESOLUTION
-- ============================================================================
CREATE TABLE IF NOT EXISTS entities (
    entity_id       TEXT PRIMARY KEY,           -- ULID / UUID
    canonical_name  TEXT NOT NULL,
    entity_type     TEXT NOT NULL CHECK (entity_type IN ('person', 'org', 'project', 'repo', 'domain')),
    notes           TEXT,
    merged_into     TEXT REFERENCES entities(entity_id) ON DELETE SET NULL,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS entity_aliases (
    alias_id        TEXT PRIMARY KEY,
    entity_id       TEXT NOT NULL REFERENCES entities(entity_id) ON DELETE CASCADE,
    namespace       TEXT NOT NULL,              -- e.g. 'email', 'phone', 'github', 'slack', 'whatsapp', 'domain'
    alias_value     TEXT NOT NULL,              -- normalized lowercase identifier
    confidence      REAL NOT NULL DEFAULT 1.0 CHECK (confidence >= 0.0 AND confidence <= 1.0),
    created_at      INTEGER NOT NULL,
    UNIQUE(namespace, alias_value)
);

CREATE INDEX IF NOT EXISTS idx_entity_aliases_entity ON entity_aliases(entity_id);

-- ============================================================================
-- 5. STITCHED SESSIONS
-- ============================================================================
CREATE TABLE IF NOT EXISTS sessions (
    session_id      TEXT PRIMARY KEY,           -- ULID / UUID
    title           TEXT,
    summary         TEXT,
    started_at      INTEGER NOT NULL,
    ended_at        INTEGER NOT NULL,
    primary_workspace TEXT,
    primary_domain  TEXT,
    starred         INTEGER NOT NULL DEFAULT 0 CHECK (starred IN (0, 1)),
    event_count     INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_sessions_time ON sessions(started_at DESC, ended_at DESC);

-- ============================================================================
-- 6. UNIVERSAL EVENTS TABLE (5 Canonical Primitives)
-- ============================================================================
CREATE TABLE IF NOT EXISTS events (
    event_id        TEXT PRIMARY KEY,           -- ULID / UUID
    dedup_key       TEXT UNIQUE,                -- Deterministic hash to make ingestion idempotent
    source_id       TEXT NOT NULL REFERENCES sources(source_id) ON DELETE CASCADE,
    device_id       TEXT NOT NULL REFERENCES devices(device_id) ON DELETE CASCADE,
    event_type      TEXT NOT NULL CHECK (event_type IN ('visit', 'message', 'artifact', 'action', 'commitment')),
    occurred_at     INTEGER NOT NULL,           -- Unix epoch ms (UTC)
    ingested_at     INTEGER NOT NULL,
    title           TEXT NOT NULL DEFAULT '',
    search_text     TEXT NOT NULL DEFAULT '',   -- Scrubbed plain text indexed by FTS5
    payload_json    TEXT NOT NULL DEFAULT '{}', -- Type-specific fields per AdapterV1 schema
    entity_id       TEXT REFERENCES entities(entity_id) ON DELETE SET NULL,
    session_id      TEXT REFERENCES sessions(session_id) ON DELETE SET NULL,
    retention_tier  TEXT NOT NULL DEFAULT 'standard' CHECK (retention_tier IN ('ephemeral', 'standard', 'long_term')),
    expires_at      INTEGER,                    -- NULL for long_term (permanent)
    scrub_count     INTEGER NOT NULL DEFAULT 0, -- Number of secrets/OTPs redacted pre-ingestion
    starred         INTEGER NOT NULL DEFAULT 0 CHECK (starred IN (0, 1))
);

CREATE INDEX IF NOT EXISTS idx_events_occurred ON events(occurred_at DESC);
CREATE INDEX IF NOT EXISTS idx_events_type_time ON events(event_type, occurred_at DESC);
CREATE INDEX IF NOT EXISTS idx_events_session ON events(session_id, occurred_at ASC);
CREATE INDEX IF NOT EXISTS idx_events_entity ON events(entity_id, occurred_at DESC);
CREATE INDEX IF NOT EXISTS idx_events_expires ON events(expires_at) WHERE expires_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_events_source ON events(source_id, occurred_at DESC);

-- ============================================================================
-- 7. FULL-TEXT SEARCH (FTS5) + SYNC TRIGGERS
-- ============================================================================
CREATE VIRTUAL TABLE IF NOT EXISTS events_fts USING fts5(
    title,
    search_text,
    event_type UNINDEXED,
    content='events',
    content_rowid='rowid',
    tokenize='porter unicode61'
);

CREATE TRIGGER IF NOT EXISTS trg_events_ai AFTER INSERT ON events BEGIN
    INSERT INTO events_fts(rowid, title, search_text, event_type)
    VALUES (new.rowid, new.title, new.search_text, new.event_type);
END;

CREATE TRIGGER IF NOT EXISTS trg_events_ad AFTER DELETE ON events BEGIN
    INSERT INTO events_fts(events_fts, rowid, title, search_text, event_type)
    VALUES ('delete', old.rowid, old.title, old.search_text, old.event_type);
END;

CREATE TRIGGER IF NOT EXISTS trg_events_au AFTER UPDATE OF title, search_text, event_type ON events BEGIN
    INSERT INTO events_fts(events_fts, rowid, title, search_text, event_type)
    VALUES ('delete', old.rowid, old.title, old.search_text, old.event_type);
    INSERT INTO events_fts(rowid, title, search_text, event_type)
    VALUES (new.rowid, new.title, new.search_text, new.event_type);
END;

-- ============================================================================
-- 8. SCOPED CAPABILITY TOKENS (Zero-Trust MCP / REST ACL)
-- ============================================================================
CREATE TABLE IF NOT EXISTS acl_tokens (
    token_id            TEXT PRIMARY KEY,
    label               TEXT NOT NULL,          -- e.g. 'vscode-copilot', 'claude-desktop'
    token_hash          TEXT NOT NULL UNIQUE,   -- SHA-256 / BLAKE3 hash (never store plaintext)
    allowed_types_json  TEXT NOT NULL,          -- JSON array of event_type values
    allowed_sources_json TEXT NOT NULL,         -- JSON array of adapter_id patterns (e.g. ["git_shell","chromium_history"])
    max_lookback_hours  INTEGER,                -- NULL = unlimited
    revoked_at          INTEGER,
    last_used_at        INTEGER,
    created_at          INTEGER NOT NULL
);

-- ============================================================================
-- 9. PRIVACY CONTROLS (Domain Blacklist & Redaction Rules)
-- ============================================================================
CREATE TABLE IF NOT EXISTS domain_blacklist (
    domain          TEXT PRIMARY KEY,           -- lowercase exact or suffix pattern e.g. '*.bank.example'
    reason          TEXT,
    created_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS app_blocklist (
    app_identifier  TEXT PRIMARY KEY,           -- Android package name or desktop executable
    reason          TEXT,
    created_at      INTEGER NOT NULL
);

-- ============================================================================
-- 10. LOCAL EVENT HOOKS (Active Triggers)
-- ============================================================================
CREATE TABLE IF NOT EXISTS triggers (
    trigger_id      TEXT PRIMARY KEY,
    name            TEXT NOT NULL,
    enabled         INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    match_json      TEXT NOT NULL,              -- e.g. {"event_type":"message","regex":"(?i)credited|debited"}
    action_json     TEXT NOT NULL,              -- e.g. {"type":"append_csv","path":"ledger.csv"}
    last_fired_at   INTEGER,
    fire_count      INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

-- ============================================================================
-- 11. CROSS-DEVICE SYNC CURSORS
-- ============================================================================
CREATE TABLE IF NOT EXISTS sync_cursors (
    peer_device_id  TEXT PRIMARY KEY REFERENCES devices(device_id) ON DELETE CASCADE,
    last_pulled_at  INTEGER NOT NULL DEFAULT 0,
    last_pushed_at  INTEGER NOT NULL DEFAULT 0,
    last_event_id   TEXT,
    updated_at      INTEGER NOT NULL
);
