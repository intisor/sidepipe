use crate::commitments::CommitmentExtractor;
use crate::entities::{self};
use crate::noise::{evaluate_noise, NoiseDecision};
use crate::scrubber::Scrubber;
use crate::stitcher::{stitch_unstitched_events, StitchStats, DEFAULT_WINDOW_MS};
use crate::triggers::{self, TriggerRecord};
use crate::types::{AclScope, AdapterEmitBatch, SearchHit, SessionSummary};
use crate::{now_ms, sha256_hex};
use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;
use std::path::Path;
use uuid::Uuid;

const SCHEMA_SQL: &str = include_str!("../../../contracts/schema.sql");

#[derive(Debug, Default, Clone)]
pub struct IngestStats {
    pub received: usize,
    pub inserted: usize,
    pub duplicates: usize,
    pub dropped_noise: usize,
    pub redactions: usize,
}

pub struct SidepipeDb {
    conn: Connection,
    scrubber: Scrubber,
    commitments: CommitmentExtractor,
}

impl SidepipeDb {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with_key(path, None)
    }

    /// Opens `sidepipe.db`, optionally applying a SQLCipher encryption key when compiled
    /// with `--features sqlcipher` (unlocked via OS keychain / Windows DPAPI).
    pub fn open_with_key(path: &Path, key_hex: Option<&str>) -> Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("failed to create db dir {}", parent.display()))?;
            }
        }
        let conn = Connection::open(path)
            .with_context(|| format!("failed to open sqlite db {}", path.display()))?;
        if let Some(key) = key_hex {
            let escaped = key.replace('\'', "''");
            conn.execute_batch(&format!("PRAGMA key = '{escaped}';"))
                .context("failed to apply SQLCipher PRAGMA key")?;
        }
        Self::init_conn(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init_conn(conn)
    }

    fn init_conn(conn: Connection) -> Result<Self> {
        conn.execute_batch(SCHEMA_SQL)
            .context("failed to apply contracts/schema.sql")?;
        Ok(Self {
            conn,
            scrubber: Scrubber::new(),
            commitments: CommitmentExtractor::new(),
        })
    }

    pub fn ensure_local_device(&self, device_id: &str, name: &str, platform: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO devices (device_id, name, platform, is_local, created_at)
             VALUES (?1, ?2, ?3, 1, ?4)",
            params![device_id, name, platform, now_ms()],
        )?;
        Ok(())
    }

    pub fn ensure_source(
        &self,
        source_id: &str,
        adapter_id: &str,
        adapter_version: &str,
        device_id: &str,
    ) -> Result<()> {
        let ts = now_ms();
        self.conn.execute(
            "INSERT OR IGNORE INTO sources
             (source_id, adapter_id, adapter_version, device_id, enabled, cursor_json, config_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 1, '{}', '{}', ?5, ?5)",
            params![source_id, adapter_id, adapter_version, device_id, ts],
        )?;
        Ok(())
    }

    pub fn get_cursor(&self, source_id: &str) -> Result<Value> {
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT cursor_json FROM sources WHERE source_id = ?1",
                params![source_id],
                |row| row.get(0),
            )
            .optional()?;
        match raw {
            Some(s) => {
                Ok(serde_json::from_str(&s).unwrap_or_else(|_| Value::Object(Default::default())))
            }
            None => Ok(Value::Object(Default::default())),
        }
    }

    pub fn list_domain_blacklist(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare("SELECT domain FROM domain_blacklist")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Runs Noise Gate -> Pre-Ingestion Scrubber -> TTL calculation -> idempotent SQLite write.
    pub fn ingest_batch(
        &mut self,
        device_id: &str,
        batch: &AdapterEmitBatch,
    ) -> Result<IngestStats> {
        self.ensure_source(&batch.source_id, &batch.adapter_id, "0.1.0", device_id)?;
        let blacklist = self.list_domain_blacklist()?;
        let mut stats = IngestStats {
            received: batch.events.len(),
            dropped_noise: batch.dropped_noise_count,
            ..Default::default()
        };

        let tx = self.conn.transaction()?;
        let ingested_at = now_ms();

        for ev in &batch.events {
            let tier = match evaluate_noise(ev, &blacklist) {
                NoiseDecision::Drop(_) => {
                    stats.dropped_noise += 1;
                    continue;
                }
                NoiseDecision::Keep(t) => t,
            };

            let (clean_title, c1) = self.scrubber.scrub_text(&ev.title);
            let (clean_text, c2) = self.scrubber.scrub_text(&ev.search_text);
            let (clean_payload, c3) = self.scrubber.scrub_json(&ev.payload);
            let scrub_count = c1 + c2 + c3;
            stats.redactions += scrub_count;

            let expires_at = tier.ttl_ms().map(|ttl| ev.occurred_at.saturating_add(ttl));
            let event_id = Uuid::new_v4().to_string();
            let payload_str = serde_json::to_string(&clean_payload)?;
            let entity_id = entities::resolve_or_create_entity(&tx, ev)?;

            let changed = tx.execute(
                "INSERT OR IGNORE INTO events
                 (event_id, dedup_key, source_id, device_id, event_type, occurred_at, ingested_at,
                  title, search_text, payload_json, entity_id, retention_tier, expires_at, scrub_count, starred)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 0)",
                params![
                    event_id,
                    ev.dedup_key,
                    batch.source_id,
                    device_id,
                    ev.event_type.as_str(),
                    ev.occurred_at,
                    ingested_at,
                    clean_title,
                    clean_text,
                    payload_str,
                    entity_id,
                    tier.as_str(),
                    expires_at,
                    scrub_count as i64,
                ],
            )?;

            if changed > 0 {
                stats.inserted += 1;
                // Extract deterministic self-commitments from newly inserted scrubbed events.
                let scrubbed_ev = crate::types::NormalizedEvent {
                    title: clean_title,
                    search_text: clean_text,
                    payload: clean_payload,
                    ..ev.clone()
                };
                let _ = triggers::evaluate_triggers(&tx, &batch.source_id, &scrubbed_ev);
                if let Some(comm) = self.commitments.extract(&event_id, &scrubbed_ev) {
                    let comm_id = Uuid::new_v4().to_string();
                    let comm_payload = serde_json::to_string(&comm.payload)?;
                    let c_changed = tx.execute(
                        "INSERT OR IGNORE INTO events
                         (event_id, dedup_key, source_id, device_id, event_type, occurred_at, ingested_at,
                          title, search_text, payload_json, retention_tier, expires_at, scrub_count, starred)
                         VALUES (?1, ?2, ?3, ?4, 'commitment', ?5, ?6, ?7, ?8, ?9, 'long_term', NULL, 0, 0)",
                        params![
                            comm_id,
                            comm.dedup_key,
                            batch.source_id,
                            device_id,
                            comm.occurred_at,
                            ingested_at,
                            comm.title,
                            comm.search_text,
                            comm_payload,
                        ],
                    )?;
                    if c_changed > 0 {
                        stats.inserted += 1;
                    }
                }
            } else {
                stats.duplicates += 1;
            }
        }

        let cursor_str = serde_json::to_string(&batch.new_cursor)?;
        tx.execute(
            "UPDATE sources SET cursor_json = ?1, last_run_at = ?2, last_error = NULL, updated_at = ?2
             WHERE source_id = ?3",
            params![cursor_str, ingested_at, batch.source_id],
        )?;
        tx.commit()?;
        Ok(stats)
    }

    pub fn search_context(
        &self,
        query: &str,
        types_filter: Option<&[String]>,
        limit: usize,
        scope: &AclScope,
    ) -> Result<Vec<SearchHit>> {
        let fts_query = sanitize_fts_query(query);
        if fts_query.is_empty() {
            return Ok(vec![]);
        }

        // Intersect caller's optional type filter with the ACL scope's allowed types in SQL
        // so high-ranking forbidden rows never starve valid authorized results.
        let effective_types: Vec<String> = match types_filter {
            Some(tf) if !tf.is_empty() => scope
                .allowed_types
                .iter()
                .filter(|t| tf.iter().any(|f| f == *t))
                .cloned()
                .collect(),
            _ => scope.allowed_types.clone(),
        };
        if effective_types.is_empty() || scope.allowed_sources.is_empty() {
            return Ok(vec![]);
        }

        let mut sql = String::from(
            "SELECT e.event_id, e.event_type, e.occurred_at, e.title,
                    snippet(events_fts, 1, '[', ']', '...', 24) AS snip,
                    e.source_id, e.session_id, bm25(events_fts) AS rank
             FROM events_fts
             JOIN events e ON events_fts.rowid = e.rowid
             WHERE events_fts MATCH ?",
        );
        let mut params_vec: Vec<rusqlite::types::Value> = vec![fts_query.into()];

        // event_type IN (...)
        let type_placeholders = vec!["?"; effective_types.len()].join(", ");
        sql.push_str(&format!(" AND e.event_type IN ({type_placeholders})"));
        for t in &effective_types {
            params_vec.push(t.clone().into());
        }

        // max_lookback_hours
        if let Some(hours) = scope.max_lookback_hours {
            let floor = now_ms() - hours.saturating_mul(3600 * 1000);
            sql.push_str(" AND e.occurred_at >= ?");
            params_vec.push(floor.into());
        }

        // allowed_sources filter (exact or `<prefix>.*`) unless wildcard `*`
        if !scope.allowed_sources.iter().any(|s| s == "*") {
            let mut source_clauses = Vec::new();
            for pat in &scope.allowed_sources {
                source_clauses.push("(e.source_id = ? OR e.source_id LIKE ?)");
                params_vec.push(pat.clone().into());
                params_vec.push(format!("{pat}.%").into());
            }
            sql.push_str(&format!(" AND ({})", source_clauses.join(" OR ")));
        }

        let capped_limit = limit.clamp(1, 50) as i64;
        sql.push_str(" ORDER BY rank ASC, e.occurred_at DESC LIMIT ?");
        params_vec.push(capped_limit.into());

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(params_vec), |row| {
            Ok(SearchHit {
                event_id: row.get(0)?,
                event_type: row.get(1)?,
                occurred_at: row.get(2)?,
                title: row.get(3)?,
                snippet: row.get(4)?,
                source_id: row.get(5)?,
                session_id: row.get(6)?,
                score: -row.get::<_, f64>(7)?,
            })
        })?;

        let mut hits = Vec::new();
        let mut seen_ids = std::collections::HashSet::new();
        for row in rows {
            let h = row?;
            seen_ids.insert(h.event_id.clone());
            hits.push(h);
        }

        // Hybrid fallback: when strict FTS5 returns fewer than `limit`, add OR-token / substring
        // matches so natural-language queries (e.g. "software job") still recall relevant events.
        let target_limit = limit.clamp(1, 50);
        if hits.len() < target_limit {
            let tokens: Vec<String> = query
                .split_whitespace()
                .map(|w| {
                    w.trim_matches(|c: char| !c.is_alphanumeric())
                        .to_ascii_lowercase()
                })
                .filter(|w| w.len() >= 3)
                .collect();
            if !tokens.is_empty() {
                let mut fb_sql = String::from(
                    "SELECT event_id, event_type, occurred_at, title, search_text, source_id, session_id
                     FROM events WHERE ",
                );
                let mut fb_params: Vec<rusqlite::types::Value> = Vec::new();
                let like_clauses: Vec<&str> = tokens
                    .iter()
                    .map(|_| "(LOWER(title) LIKE ? OR LOWER(search_text) LIKE ?)")
                    .collect();
                fb_sql.push_str(&format!("({})", like_clauses.join(" OR ")));
                for tok in &tokens {
                    let pat = format!("%{tok}%");
                    fb_params.push(pat.clone().into());
                    fb_params.push(pat.into());
                }
                let type_ph = vec!["?"; effective_types.len()].join(", ");
                fb_sql.push_str(&format!(" AND event_type IN ({type_ph})"));
                for t in &effective_types {
                    fb_params.push(t.clone().into());
                }
                if let Some(hours) = scope.max_lookback_hours {
                    let floor = now_ms() - hours.saturating_mul(3600 * 1000);
                    fb_sql.push_str(" AND occurred_at >= ?");
                    fb_params.push(floor.into());
                }
                if !scope.allowed_sources.iter().any(|s| s == "*") {
                    let mut source_clauses = Vec::new();
                    for pat in &scope.allowed_sources {
                        source_clauses.push("(source_id = ? OR source_id LIKE ?)");
                        fb_params.push(pat.clone().into());
                        fb_params.push(format!("{pat}.%").into());
                    }
                    fb_sql.push_str(&format!(" AND ({})", source_clauses.join(" OR ")));
                }
                fb_sql.push_str(" ORDER BY occurred_at DESC LIMIT ?");
                fb_params.push(((target_limit * 2) as i64).into());

                let mut fb_stmt = self.conn.prepare(&fb_sql)?;
                let fb_rows = fb_stmt.query_map(rusqlite::params_from_iter(fb_params), |r| {
                    Ok(SearchHit {
                        event_id: r.get(0)?,
                        event_type: r.get(1)?,
                        occurred_at: r.get(2)?,
                        title: r.get(3)?,
                        snippet: r.get::<_, String>(4)?.chars().take(240).collect(),
                        source_id: r.get(5)?,
                        session_id: r.get(6)?,
                        score: 0.25,
                    })
                })?;
                for r in fb_rows {
                    let h = r?;
                    if seen_ids.insert(h.event_id.clone()) {
                        hits.push(h);
                        if hits.len() >= target_limit {
                            break;
                        }
                    }
                }
            }
        }
        Ok(hits)
    }

    pub fn list_open_commitments(&self, limit: usize, scope: &AclScope) -> Result<Vec<SearchHit>> {
        if !scope.allowed_types.iter().any(|t| t == "commitment") {
            return Ok(vec![]);
        }
        let mut stmt = self.conn.prepare(
            "SELECT event_id, event_type, occurred_at, title, search_text, source_id, session_id
             FROM events
             WHERE event_type = 'commitment'
               AND COALESCE(json_extract(payload_json, '$.status'), 'open') = 'open'
             ORDER BY occurred_at DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit.clamp(1, 50) as i64], |row| {
            Ok(SearchHit {
                event_id: row.get(0)?,
                event_type: row.get(1)?,
                occurred_at: row.get(2)?,
                title: row.get(3)?,
                snippet: row.get(4)?,
                source_id: row.get(5)?,
                session_id: row.get(6)?,
                score: 1.0,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            let h = r?;
            if scope.allows_source(&h.source_id) {
                out.push(h);
            }
        }
        Ok(out)
    }

    pub fn create_acl_token(
        &self,
        label: &str,
        allowed_types: &[&str],
        allowed_sources: &[&str],
        max_lookback_hours: Option<i64>,
    ) -> Result<String> {
        let token_id = Uuid::new_v4().to_string();
        let plaintext = format!("sp_{}", Uuid::new_v4().simple());
        let hash = sha256_hex(&plaintext);
        self.conn.execute(
            "INSERT INTO acl_tokens
             (token_id, label, token_hash, allowed_types_json, allowed_sources_json, max_lookback_hours, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                token_id,
                label,
                hash,
                serde_json::to_string(allowed_types)?,
                serde_json::to_string(allowed_sources)?,
                max_lookback_hours,
                now_ms(),
            ],
        )?;
        Ok(plaintext)
    }

    pub fn verify_acl_token(&self, plaintext: &str) -> Result<Option<AclScope>> {
        let hash = sha256_hex(plaintext);
        let row: Option<(String, String, String, String, Option<i64>)> = self
            .conn
            .query_row(
                "SELECT token_id, label, allowed_types_json, allowed_sources_json, max_lookback_hours
                 FROM acl_tokens
                 WHERE token_hash = ?1 AND revoked_at IS NULL",
                params![hash],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let Some((token_id, label, types_json, sources_json, max_lookback_hours)) = row else {
            return Ok(None);
        };
        self.conn.execute(
            "UPDATE acl_tokens SET last_used_at = ?1 WHERE token_id = ?2",
            params![now_ms(), token_id],
        )?;
        Ok(Some(AclScope {
            token_id,
            label,
            allowed_types: serde_json::from_str(&types_json)?,
            allowed_sources: serde_json::from_str(&sources_json)?,
            max_lookback_hours,
        }))
    }

    pub fn list_acl_tokens(
        &self,
    ) -> Result<Vec<(String, String, String, String, Option<i64>, Option<i64>)>> {
        let mut stmt = self.conn.prepare(
            "SELECT token_id, label, allowed_types_json, allowed_sources_json, max_lookback_hours, revoked_at
             FROM acl_tokens
             ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn revoke_acl_token(&self, label_or_id: &str) -> Result<usize> {
        let changed = self.conn.execute(
            "UPDATE acl_tokens SET revoked_at = ?1 WHERE (label = ?2 OR token_id = ?2) AND revoked_at IS NULL",
            params![now_ms(), label_or_id],
        )?;
        Ok(changed)
    }

    pub fn panic_wipe_recent(&self, minutes: i64) -> Result<usize> {
        let cutoff = now_ms() - minutes.max(1).saturating_mul(60 * 1000);
        let deleted = self.conn.execute(
            "DELETE FROM events WHERE occurred_at >= ?1",
            params![cutoff],
        )?;
        self.prune_empty_sessions()?;
        Ok(deleted)
    }

    /// Recomputes `event_count` and removes orphaned sessions so wiped titles never linger.
    pub fn prune_empty_sessions(&self) -> Result<usize> {
        let pruned = self.conn.execute(
            "DELETE FROM sessions
             WHERE session_id NOT IN (SELECT DISTINCT session_id FROM events WHERE session_id IS NOT NULL)",
            [],
        )?;
        self.conn.execute(
            "UPDATE sessions
             SET event_count = (SELECT COUNT(*) FROM events e WHERE e.session_id = sessions.session_id)",
            [],
        )?;
        // Also refresh summary strings so they never drift from event_count.
        let ids: Vec<String> = {
            let mut stmt = self.conn.prepare("SELECT session_id FROM sessions")?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            let mut v = Vec::new();
            for r in rows {
                v.push(r?);
            }
            v
        };
        for id in ids {
            let summary = crate::stitcher::recompute_session_summary(&self.conn, &id)?;
            self.conn.execute(
                "UPDATE sessions SET summary = ?1 WHERE session_id = ?2",
                params![summary, id],
            )?;
        }
        Ok(pruned)
    }

    /// Updates a commitment's status (`open`, `done`, or `dismissed`) inside `payload_json`.
    pub fn set_commitment_status(&self, event_id: &str, status: &str) -> Result<bool> {
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT payload_json FROM events WHERE event_id = ?1 AND event_type = 'commitment'",
                params![event_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(payload_str) = raw else {
            return Ok(false);
        };
        let mut payload: Value =
            serde_json::from_str(&payload_str).unwrap_or_else(|_| serde_json::json!({}));
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("status".into(), Value::String(status.to_string()));
        }
        self.conn.execute(
            "UPDATE events SET payload_json = ?1 WHERE event_id = ?2",
            params![serde_json::to_string(&payload)?, event_id],
        )?;
        Ok(true)
    }

    pub fn list_entities(&self, limit: usize) -> Result<Vec<(String, String, String, i64)>> {
        entities::list_entities(&self.conn, limit)
    }

    pub fn merge_entities(&mut self, from_id: &str, into_id: &str) -> Result<usize> {
        entities::merge_entities(&mut self.conn, from_id, into_id)
    }

    pub fn get_entity_timeline(
        &self,
        name_or_alias: &str,
        limit: usize,
        scope: &AclScope,
    ) -> Result<Vec<SearchHit>> {
        entities::get_entity_timeline(&self.conn, name_or_alias, limit, scope)
    }

    /// Returns detailed scrubbed events inside a specific session, filtered by `scope`.
    pub fn get_session_detail(&self, session_id: &str, scope: &AclScope) -> Result<Value> {
        let session_meta: Option<(
            String,
            String,
            i64,
            i64,
            Option<String>,
            Option<String>,
            i64,
        )> = self
            .conn
            .query_row(
                "SELECT COALESCE(title, 'Session'), COALESCE(summary, ''), started_at, ended_at,
                        primary_workspace, primary_domain, event_count
                 FROM sessions WHERE session_id = ?1",
                params![session_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()?;
        let Some((title, summary, started_at, ended_at, workspace, domain, event_count)) =
            session_meta
        else {
            return Ok(serde_json::json!({ "found": false }));
        };

        let mut stmt = self.conn.prepare(
            "SELECT event_id, event_type, source_id, occurred_at, title, search_text, payload_json
             FROM events
             WHERE session_id = ?1
             ORDER BY occurred_at ASC",
        )?;
        let rows = stmt.query_map(params![session_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
            ))
        })?;

        let mut events_out = Vec::new();
        for r in rows {
            let (event_id, event_type, source_id, occurred_at, ev_title, search_text, payload_str) =
                r?;
            if !scope.allowed_types.iter().any(|t| t == &event_type) {
                continue;
            }
            if !scope.allows_source(&source_id) {
                continue;
            }
            let payload: Value = serde_json::from_str(&payload_str).unwrap_or(Value::Null);
            events_out.push(serde_json::json!({
                "event_id": event_id,
                "event_type": event_type,
                "source_id": source_id,
                "occurred_at": occurred_at,
                "title": ev_title,
                "description": search_text,
                "payload": payload
            }));
        }

        Ok(serde_json::json!({
            "found": true,
            "session_id": session_id,
            "title": title,
            "summary": summary,
            "started_at": started_at,
            "ended_at": ended_at,
            "duration_sec": (ended_at.saturating_sub(started_at)) / 1000,
            "primary_workspace": workspace,
            "primary_domain": domain,
            "event_count": event_count,
            "events": events_out
        }))
    }

    /// Generates a rich structured daily journal (sessions + deep descriptions) for the last `hours`.
    pub fn build_journal(&self, hours: i64, limit: usize, scope: &AclScope) -> Result<Vec<Value>> {
        let sessions = self.get_recent_sessions(hours, limit, scope)?;
        let mut entries = Vec::new();
        for s in sessions {
            entries.push(self.get_session_detail(&s.session_id, scope)?);
        }
        Ok(entries)
    }

    /// Generates the automated Daily Brief (Shipped, Commitments, Reply Debt, Opportunity Radar).
    pub fn build_daily_brief(&self, hours: i64, scope: &AclScope) -> Result<Value> {
        crate::brief::build_daily_brief(&self.conn, hours, scope)
    }

    pub fn add_trigger(
        &self,
        name: &str,
        event_type: Option<&str>,
        regex: &str,
        csv_path: Option<&str>,
    ) -> Result<String> {
        triggers::add_trigger(&self.conn, name, event_type, regex, csv_path)
    }

    pub fn list_triggers(&self) -> Result<Vec<TriggerRecord>> {
        triggers::list_triggers(&self.conn)
    }

    pub fn set_trigger_enabled(&self, trigger_id: &str, enabled: bool) -> Result<usize> {
        triggers::set_trigger_enabled(&self.conn, trigger_id, enabled)
    }

    pub fn event_count(&self) -> Result<i64> {
        let c: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))?;
        Ok(c)
    }

    pub fn session_count(&self) -> Result<i64> {
        let c: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))?;
        Ok(c)
    }

    pub fn device_status_rows(&self) -> Result<Vec<(String, String, i64, i64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT d.device_id, d.platform,
                    COUNT(e.event_id) AS cnt,
                    COALESCE(MAX(e.ingested_at), 0) AS latest
             FROM devices d
             LEFT JOIN events e ON e.device_id = d.device_id
             GROUP BY d.device_id, d.platform
             ORDER BY latest DESC",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Runs the Session Stitcher with the default 20-minute sliding window.
    pub fn stitch_sessions(&mut self) -> Result<StitchStats> {
        stitch_unstitched_events(&mut self.conn, DEFAULT_WINDOW_MS)
    }

    /// Removes expired non-starred events per the TTL Memory Decay spec.
    pub fn purge_expired(&self) -> Result<usize> {
        let deleted = self.conn.execute(
            "DELETE FROM events WHERE expires_at IS NOT NULL AND expires_at < ?1 AND starred = 0",
            params![now_ms()],
        )?;
        if deleted > 0 {
            self.prune_empty_sessions()?;
        }
        Ok(deleted)
    }

    /// Returns stitched sessions from the last `hours` containing at least one event allowed by `scope`.
    pub fn get_recent_sessions(
        &self,
        hours: i64,
        limit: usize,
        scope: &AclScope,
    ) -> Result<Vec<SessionSummary>> {
        let effective_hours = match scope.max_lookback_hours {
            Some(max_h) => hours.min(max_h).max(1),
            None => hours.max(1),
        };
        let cutoff = now_ms() - effective_hours.saturating_mul(3600 * 1000);
        let mut stmt = self.conn.prepare(
            "SELECT s.session_id, COALESCE(s.title, 'Session'), COALESCE(s.summary, ''),
                    s.started_at, s.ended_at, s.primary_workspace, s.primary_domain, s.event_count
             FROM sessions s
             WHERE s.ended_at >= ?1
             ORDER BY s.ended_at DESC
             LIMIT ?2",
        )?;

        let candidates = stmt.query_map(params![cutoff, (limit.clamp(1, 50) * 4) as i64], |r| {
            Ok(SessionSummary {
                session_id: r.get(0)?,
                title: r.get(1)?,
                summary: r.get(2)?,
                started_at: r.get(3)?,
                ended_at: r.get(4)?,
                primary_workspace: r.get(5)?,
                primary_domain: r.get(6)?,
                event_count: r.get(7)?,
            })
        })?;

        let mut out = Vec::new();
        for c in candidates {
            let sess = c?;
            if self.session_visible_to_scope(&sess.session_id, scope)? {
                out.push(sess);
                if out.len() >= limit.clamp(1, 50) {
                    break;
                }
            }
        }
        Ok(out)
    }

    fn session_visible_to_scope(&self, session_id: &str, scope: &AclScope) -> Result<bool> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT event_type, source_id FROM events WHERE session_id = ?1")?;
        let rows = stmt.query_map(params![session_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for r in rows {
            let (ev_type, source_id) = r?;
            if scope.allowed_types.iter().any(|t| t == &ev_type) && scope.allows_source(&source_id)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn sanitize_fts_query(raw: &str) -> String {
    raw.split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '_' && c != '-'))
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{}\"", w.replace('"', "")))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{EventType, NormalizedEvent};
    use serde_json::json;

    #[test]
    fn ingest_scrubs_and_enforces_acl_scope() {
        let mut db = SidepipeDb::open_in_memory().unwrap();
        db.ensure_local_device("dev-1", "test-pc", "windows")
            .unwrap();
        let ts = now_ms();
        let batch = AdapterEmitBatch {
            contract_version: "adapter-v1".into(),
            adapter_id: "git_shell".into(),
            source_id: "git_shell.default".into(),
            collected_at: ts,
            new_cursor: json!({"line": 2}),
            dropped_noise_count: 0,
            events: vec![
                NormalizedEvent {
                    dedup_key: "dk-git-0001".into(),
                    event_type: EventType::Artifact,
                    occurred_at: ts,
                    title: "feat: add snapshot reader".into(),
                    search_text:
                        "debugging sqlite wal snapshot with sk-abcdefghijklmnopqrstuvwxyz12345"
                            .into(),
                    retention_hint: None,
                    entity_hints: vec![],
                    payload: json!({"artifact_kind": "git_commit"}),
                },
                NormalizedEvent {
                    dedup_key: "dk-msg-0001".into(),
                    event_type: EventType::Message,
                    occurred_at: ts,
                    title: "private chat".into(),
                    search_text: "private whatsapp snapshot note".into(),
                    retention_hint: None,
                    entity_hints: vec![],
                    payload: json!({"platform": "whatsapp", "direction": "inbound", "snippet": "private"}),
                },
            ],
        };

        let stats = db.ingest_batch("dev-1", &batch).unwrap();
        assert_eq!(stats.inserted, 2);
        assert!(stats.redactions >= 1);

        let token = db
            .create_acl_token("ide", &["artifact", "action"], &["git_shell"], Some(24))
            .unwrap();
        let scope = db.verify_acl_token(&token).unwrap().unwrap();
        let hits = db.search_context("snapshot", None, 10, &scope).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].event_type, "artifact");
        assert!(!hits[0]
            .snippet
            .contains("sk-abcdefghijklmnopqrstuvwxyz12345"));
    }

    #[test]
    fn stitches_related_events_and_purges_expired() {
        let mut db = SidepipeDb::open_in_memory().unwrap();
        db.ensure_local_device("dev-1", "test-pc", "windows")
            .unwrap();
        let ts = now_ms();
        let old_ts = ts - (10 * 24 * 60 * 60 * 1000); // 10 days ago (past 7d ephemeral TTL)
        let batch = AdapterEmitBatch {
            contract_version: "adapter-v1".into(),
            adapter_id: "chromium_history".into(),
            source_id: "chromium.history.chrome".into(),
            collected_at: ts,
            new_cursor: json!({}),
            dropped_noise_count: 0,
            events: vec![
                NormalizedEvent {
                    dedup_key: "dk-stitch-1".into(),
                    event_type: EventType::Visit,
                    occurred_at: ts - 60_000,
                    title: "Rust SQLite Guide".into(),
                    search_text: "rust sqlite guide".into(),
                    retention_hint: None,
                    entity_hints: vec![],
                    payload: json!({"url": "https://doc.rust-lang.org/1", "domain": "doc.rust-lang.org"}),
                },
                NormalizedEvent {
                    dedup_key: "dk-stitch-2".into(),
                    event_type: EventType::Visit,
                    occurred_at: ts,
                    title: "Rust FTS5 Notes".into(),
                    search_text: "rust fts5 notes".into(),
                    retention_hint: None,
                    entity_hints: vec![],
                    payload: json!({"url": "https://doc.rust-lang.org/2", "domain": "doc.rust-lang.org"}),
                },
                NormalizedEvent {
                    dedup_key: "dk-ephemeral-old".into(),
                    event_type: EventType::Action,
                    occurred_at: old_ts,
                    title: "git status".into(),
                    search_text: "git status".into(),
                    retention_hint: None,
                    entity_hints: vec![],
                    payload: json!({"app_name": "powershell", "command_or_action": "git status"}),
                },
            ],
        };

        db.ingest_batch("dev-1", &batch).unwrap();
        let stitch = db.stitch_sessions().unwrap();
        assert_eq!(stitch.sessions_created, 1);
        assert_eq!(stitch.events_linked, 2);

        let sessions = db
            .get_recent_sessions(24, 10, &AclScope::allow_all_local())
            .unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].title, "Research: doc.rust-lang.org");
        assert_eq!(sessions[0].event_count, 2);

        let purged = db.purge_expired().unwrap();
        assert_eq!(purged, 1);

        // Verify panic_wipe_recent removes orphaned sessions so wiped titles never linger.
        let wiped = db.panic_wipe_recent(60).unwrap();
        assert_eq!(wiped, 2);
        assert_eq!(db.session_count().unwrap(), 0);
    }

    #[test]
    fn ingest_extracts_commitment_and_revokes_token() {
        let mut db = SidepipeDb::open_in_memory().unwrap();
        db.ensure_local_device("dev-1", "test-pc", "windows")
            .unwrap();
        let ts = now_ms();
        let batch = AdapterEmitBatch {
            contract_version: "adapter-v1".into(),
            adapter_id: "android_notifications".into(),
            source_id: "android_notifications.whatsapp".into(),
            collected_at: ts,
            new_cursor: json!({}),
            dropped_noise_count: 0,
            events: vec![NormalizedEvent {
                dedup_key: "dk-msg-c1".into(),
                event_type: EventType::Message,
                occurred_at: ts,
                title: "Maya".into(),
                search_text: "I'll send the design file tomorrow morning.".into(),
                retention_hint: None,
                entity_hints: vec![],
                payload: json!({"platform": "whatsapp", "direction": "outbound", "snippet": "ok"}),
            }],
        };
        let stats = db.ingest_batch("dev-1", &batch).unwrap();
        assert_eq!(stats.inserted, 2); // message + extracted commitment

        let tok = db
            .create_acl_token("assistant", &["message", "commitment"], &["*"], None)
            .unwrap();
        let scope = db.verify_acl_token(&tok).unwrap().unwrap();
        let commitments = db.list_open_commitments(10, &scope).unwrap();
        assert_eq!(commitments.len(), 1);
        assert_eq!(db.revoke_acl_token("assistant").unwrap(), 1);
        assert!(db.verify_acl_token(&tok).unwrap().is_none());
    }

    #[test]
    fn resolves_entities_merges_and_fires_csv_trigger() {
        let mut db = SidepipeDb::open_in_memory().unwrap();
        db.ensure_local_device("dev-1", "test-pc", "windows")
            .unwrap();
        let csv_path = std::env::temp_dir().join(format!("sidepipe_trg_{}.csv", Uuid::new_v4()));
        db.add_trigger(
            "bank_alerts",
            Some("message"),
            r"(?i)credited|debited",
            Some(csv_path.to_str().unwrap()),
        )
        .unwrap();

        let ts = now_ms();
        let batch = AdapterEmitBatch {
            contract_version: "adapter-v1".into(),
            adapter_id: "android_notifications".into(),
            source_id: "android_notifications.bank".into(),
            collected_at: ts,
            new_cursor: json!({}),
            dropped_noise_count: 0,
            events: vec![NormalizedEvent {
                dedup_key: "dk-bank-1".into(),
                event_type: EventType::Message,
                occurred_at: ts,
                title: "AcmeBank".into(),
                search_text: "Your account was credited with USD 500.".into(),
                retention_hint: None,
                entity_hints: vec![],
                payload: json!({"platform": "android", "sender_raw": "AcmeBank", "direction": "inbound", "snippet": "credit"}),
            }],
        };
        db.ingest_batch("dev-1", &batch).unwrap();

        let hits = db
            .get_entity_timeline("acmebank", 10, &AclScope::allow_all_local())
            .unwrap();
        assert_eq!(hits.len(), 1);

        let csv = std::fs::read_to_string(&csv_path).unwrap();
        assert!(csv.contains("credited"));
        let _ = std::fs::remove_file(&csv_path);
    }
}
