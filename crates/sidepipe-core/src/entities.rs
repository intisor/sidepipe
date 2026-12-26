use crate::now_ms;
use crate::types::{AclScope, NormalizedEvent, SearchHit};
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use uuid::Uuid;

/// Resolves or creates a canonical entity for an event using explicit `entity_hints`
/// or deterministic fallback signals (non-generic domain / sender).
pub fn resolve_or_create_entity(
    conn: &Connection,
    event: &NormalizedEvent,
) -> Result<Option<String>> {
    // 1. Explicit adapter hints take priority
    if let Some(hint) = event.entity_hints.first() {
        let val = hint.value.trim().to_ascii_lowercase();
        if !val.is_empty() {
            let name = hint.display_name.as_deref().unwrap_or(hint.value.trim());
            let entity_type = match hint.namespace.as_str() {
                "domain" => "domain",
                "repo" => "repo",
                _ => "person",
            };
            let id = upsert_alias(conn, &hint.namespace, &val, name, entity_type)?;
            return Ok(Some(id));
        }
    }

    // 2. Fallback: sender_raw on messages, or domain on visits
    if let Some(sender) = event.payload.get("sender_raw").and_then(|v| v.as_str()) {
        let clean = sender.trim();
        if !clean.is_empty() {
            let ns = if clean.contains('@') {
                "email"
            } else if clean.starts_with('+') {
                "phone"
            } else {
                "handle"
            };
            let id = upsert_alias(conn, ns, &clean.to_ascii_lowercase(), clean, "person")?;
            return Ok(Some(id));
        }
    }

    if let Some(domain) = event.payload.get("domain").and_then(|v| v.as_str()) {
        let d = domain.trim().to_ascii_lowercase();
        if !d.is_empty() && d != "localhost" && d != "127.0.0.1" {
            let id = upsert_alias(conn, "domain", &d, &d, "domain")?;
            return Ok(Some(id));
        }
    }

    Ok(None)
}

fn upsert_alias(
    conn: &Connection,
    namespace: &str,
    alias_value: &str,
    canonical_name: &str,
    entity_type: &str,
) -> Result<String> {
    let existing: Option<String> = conn
        .query_row(
            "SELECT COALESCE(e.merged_into, e.entity_id)
             FROM entity_aliases a
             JOIN entities e ON a.entity_id = e.entity_id
             WHERE a.namespace = ?1 AND a.alias_value = ?2",
            params![namespace, alias_value],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = existing {
        return Ok(id);
    }

    let ts = now_ms();
    let entity_id = Uuid::new_v4().to_string();
    let alias_id = Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO entities (entity_id, canonical_name, entity_type, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?4)",
        params![entity_id, canonical_name, entity_type, ts],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO entity_aliases (alias_id, entity_id, namespace, alias_value, confidence, created_at)
         VALUES (?1, ?2, ?3, ?4, 1.0, ?5)",
        params![alias_id, entity_id, namespace, alias_value, ts],
    )?;
    Ok(entity_id)
}

pub fn merge_entities(conn: &mut Connection, from_id: &str, into_id: &str) -> Result<usize> {
    let ts = now_ms();
    let tx = conn.transaction()?;
    tx.execute(
        "UPDATE entity_aliases SET entity_id = ?1 WHERE entity_id = ?2",
        params![into_id, from_id],
    )?;
    let moved_events = tx.execute(
        "UPDATE events SET entity_id = ?1 WHERE entity_id = ?2",
        params![into_id, from_id],
    )?;
    tx.execute(
        "UPDATE entities SET merged_into = ?1, updated_at = ?2 WHERE entity_id = ?3",
        params![into_id, ts, from_id],
    )?;
    tx.commit()?;
    Ok(moved_events)
}

pub fn list_entities(
    conn: &Connection,
    limit: usize,
) -> Result<Vec<(String, String, String, i64)>> {
    let mut stmt = conn.prepare(
        "SELECT e.entity_id, e.canonical_name, e.entity_type,
                (SELECT COUNT(*) FROM events ev WHERE ev.entity_id = e.entity_id) AS cnt
         FROM entities e
         WHERE e.merged_into IS NULL
         ORDER BY cnt DESC, e.updated_at DESC
         LIMIT ?1",
    )?;
    let rows = stmt.query_map(params![limit.clamp(1, 200) as i64], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn get_entity_timeline(
    conn: &Connection,
    name_or_alias: &str,
    limit: usize,
    scope: &AclScope,
) -> Result<Vec<SearchHit>> {
    let needle = name_or_alias.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return Ok(vec![]);
    }

    let mut id_stmt = conn.prepare(
        "SELECT DISTINCT COALESCE(e.merged_into, e.entity_id)
         FROM entities e
         LEFT JOIN entity_aliases a ON a.entity_id = e.entity_id
         WHERE LOWER(e.canonical_name) LIKE ?1
            OR a.alias_value LIKE ?1",
    )?;
    let pattern = format!("%{needle}%");
    let entity_ids: Vec<String> = id_stmt
        .query_map(params![pattern], |r| r.get(0))?
        .filter_map(|r| r.ok())
        .collect();
    if entity_ids.is_empty() {
        return Ok(vec![]);
    }

    let placeholders = vec!["?"; entity_ids.len()].join(", ");
    let sql = format!(
        "SELECT event_id, event_type, occurred_at, title, search_text, source_id, session_id
         FROM events
         WHERE entity_id IN ({placeholders})
         ORDER BY occurred_at DESC
         LIMIT ?"
    );
    let mut p: Vec<rusqlite::types::Value> = entity_ids.into_iter().map(Into::into).collect();
    p.push(((limit.clamp(1, 50) * 4) as i64).into());

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(p), |r| {
        Ok(SearchHit {
            event_id: r.get(0)?,
            event_type: r.get(1)?,
            occurred_at: r.get(2)?,
            title: r.get(3)?,
            snippet: r.get(4)?,
            source_id: r.get(5)?,
            session_id: r.get(6)?,
            score: 1.0,
        })
    })?;

    let min_ts = scope
        .max_lookback_hours
        .map(|h| now_ms() - h.saturating_mul(3600 * 1000));
    let mut out = Vec::new();
    for r in rows {
        let hit = r?;
        if !scope.allowed_types.iter().any(|t| t == &hit.event_type) {
            continue;
        }
        if !scope.allows_source(&hit.source_id) {
            continue;
        }
        if let Some(floor) = min_ts {
            if hit.occurred_at < floor {
                continue;
            }
        }
        out.push(hit);
        if out.len() >= limit.clamp(1, 50) {
            break;
        }
    }
    Ok(out)
}
