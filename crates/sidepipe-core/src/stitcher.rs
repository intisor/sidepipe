use crate::now_ms;
use anyhow::Result;
use rusqlite::{params, Connection};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// Sliding window for stitching adjacent events into a single session (20 min).
pub const DEFAULT_WINDOW_MS: i64 = 20 * 60 * 1000;

const GENERIC_DOMAINS: &[&str] = &[
    "google.com",
    "www.google.com",
    "bing.com",
    "duckduckgo.com",
    "youtube.com",
    "www.youtube.com",
    "x.com",
    "twitter.com",
    "facebook.com",
    "instagram.com",
    "reddit.com",
    "www.reddit.com",
];

#[derive(Debug, Default, Clone)]
pub struct StitchStats {
    pub sessions_created: usize,
    pub events_linked: usize,
}

#[derive(Debug)]
struct UnstitchedEvent {
    event_id: String,
    event_type: String,
    occurred_at: i64,
    title: String,
    workspace: Option<String>,
    domain: Option<String>,
    entity_id: Option<String>,
}

/// Clusters unstitched events sharing workspace, non-generic domain, or entity within `window_ms`.
/// Singleton events remain unstitched (`session_id = NULL`).
pub fn stitch_unstitched_events(conn: &mut Connection, window_ms: i64) -> Result<StitchStats> {
    let events: Vec<UnstitchedEvent> = {
        let mut stmt = conn.prepare(
            "SELECT event_id, event_type, occurred_at, title, payload_json, entity_id
             FROM events
             WHERE session_id IS NULL
             ORDER BY occurred_at ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let payload_raw: String = row.get(4)?;
            let payload: Value = serde_json::from_str(&payload_raw).unwrap_or(Value::Null);
            let workspace = payload
                .get("workspace_path")
                .or_else(|| payload.get("repo_path"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_ascii_lowercase());
            let domain = payload
                .get("domain")
                .and_then(|v| v.as_str())
                .map(|s| s.to_ascii_lowercase())
                .filter(|d| !GENERIC_DOMAINS.contains(&d.as_str()));

            Ok(UnstitchedEvent {
                event_id: row.get(0)?,
                event_type: row.get(1)?,
                occurred_at: row.get(2)?,
                title: row.get(3)?,
                workspace,
                domain,
                entity_id: row.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        out
    };

    let mut stats = StitchStats::default();
    let mut still_unstitched: Vec<UnstitchedEvent> = Vec::new();

    // First, try extending an existing recent session matching workspace or domain.
    let ts = now_ms();
    let tx = conn.transaction()?;
    for ev in events {
        let mut matched_session: Option<(String, i64)> = None;
        if let Some(ref ws) = ev.workspace {
            let row = tx.query_row(
                "SELECT session_id, ended_at FROM sessions
                 WHERE primary_workspace = ?1 AND ended_at >= ?2 AND ended_at <= ?3
                 ORDER BY ended_at DESC LIMIT 1",
                params![ws, ev.occurred_at.saturating_sub(window_ms), ev.occurred_at],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            );
            if let Ok(found) = row {
                matched_session = Some(found);
            }
        }
        if matched_session.is_none() {
            if let Some(ref dom) = ev.domain {
                let row = tx.query_row(
                    "SELECT session_id, ended_at FROM sessions
                     WHERE primary_domain = ?1 AND ended_at >= ?2 AND ended_at <= ?3
                     ORDER BY ended_at DESC LIMIT 1",
                    params![
                        dom,
                        ev.occurred_at.saturating_sub(window_ms),
                        ev.occurred_at
                    ],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
                );
                if let Ok(found) = row {
                    matched_session = Some(found);
                }
            }
        }

        if let Some((session_id, ended_at)) = matched_session {
            let new_end = ended_at.max(ev.occurred_at);
            tx.execute(
                "UPDATE events SET session_id = ?1 WHERE event_id = ?2",
                params![session_id, ev.event_id],
            )?;
            let updated_summary = recompute_session_summary(&tx, &session_id)?;
            tx.execute(
                "UPDATE sessions
                 SET ended_at = ?1,
                     event_count = (SELECT COUNT(*) FROM events WHERE session_id = ?3),
                     summary = ?4,
                     updated_at = ?2
                 WHERE session_id = ?3",
                params![new_end, ts, session_id, updated_summary],
            )?;
            stats.events_linked += 1;
        } else {
            still_unstitched.push(ev);
        }
    }

    if still_unstitched.len() < 2 {
        tx.commit()?;
        return Ok(stats);
    }

    let mut clusters: Vec<Vec<&UnstitchedEvent>> = Vec::new();
    let mut current: Vec<&UnstitchedEvent> = Vec::new();

    for ev in &still_unstitched {
        if let Some(last) = current.last() {
            let within_window = ev.occurred_at.saturating_sub(last.occurred_at) <= window_ms;
            let shared_affinity = within_window && has_affinity(&current, ev);
            if shared_affinity {
                current.push(ev);
                continue;
            }
            if current.len() >= 2 {
                clusters.push(current);
            }
            current = vec![ev];
        } else {
            current.push(ev);
        }
    }
    if current.len() >= 2 {
        clusters.push(current);
    }

    for cluster in clusters {
        let session_id = Uuid::new_v4().to_string();
        let started_at = cluster.first().unwrap().occurred_at;
        let ended_at = cluster.last().unwrap().occurred_at;
        let primary_workspace = most_common(cluster.iter().filter_map(|e| e.workspace.as_deref()));
        let primary_domain = most_common(cluster.iter().filter_map(|e| e.domain.as_deref()));
        let title = build_session_title(
            &cluster,
            primary_workspace.as_deref(),
            primary_domain.as_deref(),
        );
        let summary = build_session_summary(&cluster);

        tx.execute(
            "INSERT INTO sessions
             (session_id, title, summary, started_at, ended_at, primary_workspace, primary_domain, starred, event_count, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?9, ?9)",
            params![
                session_id,
                title,
                summary,
                started_at,
                ended_at,
                primary_workspace,
                primary_domain,
                cluster.len() as i64,
                ts
            ],
        )?;

        for ev in &cluster {
            tx.execute(
                "UPDATE events SET session_id = ?1 WHERE event_id = ?2",
                params![session_id, ev.event_id],
            )?;
            stats.events_linked += 1;
        }
        stats.sessions_created += 1;
    }

    tx.commit()?;
    Ok(stats)
}

fn has_affinity(cluster: &[&UnstitchedEvent], candidate: &UnstitchedEvent) -> bool {
    let workspaces: HashSet<&str> = cluster
        .iter()
        .filter_map(|e| e.workspace.as_deref())
        .collect();
    if let Some(ws) = candidate.workspace.as_deref() {
        if workspaces.contains(ws) {
            return true;
        }
    }

    let domains: HashSet<&str> = cluster.iter().filter_map(|e| e.domain.as_deref()).collect();
    if let Some(dom) = candidate.domain.as_deref() {
        if domains.contains(dom) {
            return true;
        }
    }

    let entities: HashSet<&str> = cluster
        .iter()
        .filter_map(|e| e.entity_id.as_deref())
        .collect();
    if let Some(ent) = candidate.entity_id.as_deref() {
        if entities.contains(ent) {
            return true;
        }
    }

    false
}

fn most_common<'a>(iter: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for item in iter {
        *counts.entry(item).or_insert(0) += 1;
    }
    counts
        .into_iter()
        .max_by_key(|(_, c)| *c)
        .map(|(k, _)| k.to_string())
}

fn build_session_title(
    cluster: &[&UnstitchedEvent],
    workspace: Option<&str>,
    domain: Option<&str>,
) -> String {
    if let Some(ws) = workspace {
        let leaf = ws.rsplit(['\\', '/']).next().unwrap_or(ws);
        return format!("Workspace: {leaf}");
    }
    if let Some(dom) = domain {
        return format!("Research: {dom}");
    }
    cluster
        .first()
        .map(|e| e.title.chars().take(80).collect())
        .unwrap_or_else(|| "Session".to_string())
}

fn build_session_summary(cluster: &[&UnstitchedEvent]) -> String {
    let mut by_type: HashMap<&str, usize> = HashMap::new();
    for ev in cluster {
        *by_type.entry(ev.event_type.as_str()).or_insert(0) += 1;
    }
    let mut parts: Vec<String> = by_type
        .into_iter()
        .map(|(k, v)| format!("{v} {k}"))
        .collect();
    parts.sort();
    parts.join(", ")
}

pub fn recompute_session_summary(conn: &Connection, session_id: &str) -> Result<String> {
    let mut stmt = conn.prepare(
        "SELECT event_type, COUNT(*) FROM events WHERE session_id = ?1 GROUP BY event_type ORDER BY event_type ASC",
    )?;
    let rows = stmt.query_map(params![session_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
    })?;
    let mut parts = Vec::new();
    for r in rows {
        let (t, c) = r?;
        parts.push(format!("{c} {t}"));
    }
    Ok(parts.join(", "))
}
