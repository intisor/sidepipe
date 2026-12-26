use crate::snapshot::SqliteSnapshot;
use anyhow::Result;
use serde_json::{json, Value};
use sidepipe_core::{
    now_ms, sha256_hex, AdapterEmitBatch, EventType, NormalizedEvent, RetentionTier,
};
use std::path::{Path, PathBuf};

pub fn default_antigravity_summaries_db() -> Option<PathBuf> {
    std::env::var("USERPROFILE").ok().map(|home| {
        PathBuf::from(home)
            .join(".gemini")
            .join("antigravity")
            .join("conversation_summaries.db")
    })
}

/// Reads Antigravity conversation metadata (`conversation_summaries` table only)
/// via lock-free read-only snapshot. Never reads `mcp_oauth_tokens.json` or credentials.
pub fn collect_antigravity_summaries(
    source_id: &str,
    db_path: &Path,
    cursor: &Value,
    limit: usize,
) -> Result<AdapterEmitBatch> {
    let last_mod = cursor
        .get("last_modified_time")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let snap = SqliteSnapshot::create(db_path)?;
    let conn = snap.open_readonly()?;

    // On initial backfill, grab the MOST RECENT `limit` conversations.
    // On incremental sync, read ASC so we never jump `max_mod` past older unseen rows.
    let mut stmt = if last_mod.is_empty() {
        conn.prepare(
            "SELECT conversation_id, COALESCE(title, ''), COALESCE(preview, ''),
                    step_count, last_modified_time, COALESCE(workspace_uris, ''),
                    COALESCE(status, ''), COALESCE(project_id, '')
             FROM conversation_summaries
             WHERE last_modified_time > ?1
             ORDER BY last_modified_time DESC
             LIMIT ?2",
        )?
    } else {
        conn.prepare(
            "SELECT conversation_id, COALESCE(title, ''), COALESCE(preview, ''),
                    step_count, last_modified_time, COALESCE(workspace_uris, ''),
                    COALESCE(status, ''), COALESCE(project_id, '')
             FROM conversation_summaries
             WHERE last_modified_time > ?1
             ORDER BY last_modified_time ASC
             LIMIT ?2",
        )?
    };

    let mut max_mod = last_mod.to_string();
    let mut events = Vec::new();
    let mut fetched = Vec::new();

    let rows = stmt.query_map(rusqlite::params![last_mod, limit as i64], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, String>(6)?,
            row.get::<_, String>(7)?,
        ))
    })?;

    for r in rows {
        fetched.push(r?);
    }

    for (
        conv_id,
        title,
        preview,
        step_count,
        last_modified_time,
        workspace_uris,
        status,
        project_id,
    ) in fetched
    {
        if last_modified_time.as_str() > max_mod.as_str() {
            max_mod = last_modified_time.clone();
        }
        let occurred_at = parse_iso_like_ms(&last_modified_time).unwrap_or_else(now_ms);
        let workspace_path = extract_first_workspace_path(&workspace_uris);
        let display_title = if title.trim().is_empty() {
            format!(
                "Antigravity conversation {}",
                &conv_id[..conv_id.len().min(8)]
            )
        } else {
            title.trim().to_string()
        };

        // Pull deep context (user prompts + agent summary) from `conversations_fts` if present.
        let (user_excerpt, agent_excerpt) = fetch_conversation_excerpt(&conn, &conv_id);
        let snippet: String = preview.chars().take(600).collect();
        let deep_description = if !user_excerpt.is_empty() || !agent_excerpt.is_empty() {
            format!("Asked: {} | Built/Outcome: {}", user_excerpt, agent_excerpt)
        } else {
            snippet.clone()
        };
        let search_text: String = format!(
            "{display_title}\n{deep_description}\n{}\n{project_id}",
            workspace_path.as_deref().unwrap_or("")
        )
        .chars()
        .take(4000)
        .collect();
        let dedup_key = sha256_hex(&format!("{source_id}|{conv_id}|{last_modified_time}|v2"));

        events.push(NormalizedEvent {
            dedup_key,
            event_type: EventType::Action,
            occurred_at,
            title: display_title.chars().take(512).collect(),
            search_text,
            retention_hint: Some(RetentionTier::LongTerm),
            entity_hints: vec![],
            payload: json!({
                "app_name": "antigravity",
                "command_or_action": format!("conversation ({step_count} steps, {status})"),
                "workspace_path": workspace_path,
                "duration_sec": Value::Null,
                "exit_code": Value::Null,
                "description": deep_description.chars().take(2000).collect::<String>(),
                "user_prompt_excerpt": user_excerpt,
                "agent_outcome_excerpt": agent_excerpt
            }),
        });
    }

    Ok(AdapterEmitBatch {
        contract_version: "adapter-v1".into(),
        adapter_id: "antigravity".into(),
        source_id: source_id.into(),
        collected_at: now_ms(),
        new_cursor: json!({ "last_modified_time": max_mod }),
        dropped_noise_count: 0,
        events,
    })
}

fn fetch_conversation_excerpt(conn: &rusqlite::Connection, conv_id: &str) -> (String, String) {
    let res: rusqlite::Result<(String, String)> = conn.query_row(
        "SELECT COALESCE(user_body, ''), COALESCE(agent_body, '')
         FROM conversations_fts
         WHERE conversation_id = ?1
         ORDER BY chunk_index DESC
         LIMIT 1",
        rusqlite::params![conv_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    );
    match res {
        Ok((u, a)) => (compact_excerpt(&u, 500), compact_excerpt(&a, 900)),
        Err(_) => (String::new(), String::new()),
    }
}

fn compact_excerpt(raw: &str, max_chars: usize) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = collapsed.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}...")
    } else {
        head
    }
}

fn extract_first_workspace_path(workspace_uris: &str) -> Option<String> {
    let parsed: Value = serde_json::from_str(workspace_uris).ok()?;
    let first = parsed.as_array()?.first()?.as_str()?;
    let cleaned = first
        .strip_prefix("file:///")
        .or_else(|| first.strip_prefix("file://"))
        .unwrap_or(first);
    Some(cleaned.replace("%20", " ").replace('/', "\\"))
}

/// Parses RFC3339-like timestamps (`YYYY-MM-DDTHH:MM:SS...` or `YYYY-MM-DD HH:MM:SS...`) to Unix ms.
fn parse_iso_like_ms(raw: &str) -> Option<i64> {
    if raw.len() < 19 {
        return None;
    }
    let b = raw.as_bytes();
    let year: i64 = std::str::from_utf8(&b[0..4]).ok()?.parse().ok()?;
    let month: u32 = std::str::from_utf8(&b[5..7]).ok()?.parse().ok()?;
    let day: u32 = std::str::from_utf8(&b[8..10]).ok()?.parse().ok()?;
    let hour: i64 = std::str::from_utf8(&b[11..13]).ok()?.parse().ok()?;
    let min: i64 = std::str::from_utf8(&b[14..16]).ok()?.parse().ok()?;
    let sec: i64 = std::str::from_utf8(&b[17..19]).ok()?.parse().ok()?;
    let days = days_from_civil(year, month, day);
    Some((days * 86_400 + hour * 3_600 + min * 60 + sec) * 1000)
}

/// Howard Hinnant's civil-from-days inverse (UTC days since 1970-01-01).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u64;
    let m = month as u64;
    let d = day as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}
