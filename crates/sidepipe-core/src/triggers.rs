use crate::now_ms;
use crate::types::NormalizedEvent;
use anyhow::Result;
use regex::Regex;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use uuid::Uuid;

fn get_cached_regex(pat: &str) -> Option<Regex> {
    static CACHE: OnceLock<Mutex<HashMap<String, Regex>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(map) = cache.lock() {
        if let Some(re) = map.get(pat) {
            return Some(re.clone());
        }
    }
    let compiled = Regex::new(pat).ok()?;
    if let Ok(mut map) = cache.lock() {
        if map.len() < 256 {
            map.insert(pat.to_string(), compiled.clone());
        }
    }
    Some(compiled)
}

#[derive(Debug, Clone)]
pub struct TriggerRecord {
    pub trigger_id: String,
    pub name: String,
    pub enabled: bool,
    pub match_json: String,
    pub action_json: String,
    pub fire_count: i64,
}

pub fn add_trigger(
    conn: &Connection,
    name: &str,
    event_type: Option<&str>,
    regex: &str,
    csv_path: Option<&str>,
) -> Result<String> {
    // Validate regex upfront so invalid triggers can never be stored.
    Regex::new(regex)?;
    let trigger_id = Uuid::new_v4().to_string();
    let ts = now_ms();
    let match_json = json!({
        "event_type": event_type,
        "regex": regex
    })
    .to_string();
    let action_json = match csv_path {
        Some(p) => json!({ "type": "append_csv", "path": p }).to_string(),
        None => json!({ "type": "log_only" }).to_string(),
    };
    conn.execute(
        "INSERT INTO triggers (trigger_id, name, enabled, match_json, action_json, fire_count, created_at, updated_at)
         VALUES (?1, ?2, 1, ?3, ?4, 0, ?5, ?5)",
        params![trigger_id, name, match_json, action_json, ts],
    )?;
    Ok(trigger_id)
}

pub fn list_triggers(conn: &Connection) -> Result<Vec<TriggerRecord>> {
    let mut stmt = conn.prepare(
        "SELECT trigger_id, name, enabled, match_json, action_json, fire_count
         FROM triggers ORDER BY created_at DESC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(TriggerRecord {
            trigger_id: r.get(0)?,
            name: r.get(1)?,
            enabled: r.get::<_, i64>(2)? != 0,
            match_json: r.get(3)?,
            action_json: r.get(4)?,
            fire_count: r.get(5)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn set_trigger_enabled(conn: &Connection, trigger_id: &str, enabled: bool) -> Result<usize> {
    let changed = conn.execute(
        "UPDATE triggers SET enabled = ?1, updated_at = ?2 WHERE trigger_id = ?3 OR name = ?3",
        params![if enabled { 1 } else { 0 }, now_ms(), trigger_id],
    )?;
    Ok(changed)
}

/// Evaluates all enabled triggers against a scrubbed event and returns how many fired.
pub fn evaluate_triggers(
    conn: &Connection,
    source_id: &str,
    event: &NormalizedEvent,
) -> Result<usize> {
    let triggers = list_triggers(conn)?;
    let mut fired = 0usize;
    let ts = now_ms();

    for trg in triggers {
        if !trg.enabled {
            continue;
        }
        let Ok(m) = serde_json::from_str::<Value>(&trg.match_json) else {
            continue;
        };
        if let Some(expected_type) = m.get("event_type").and_then(|v| v.as_str()) {
            if expected_type != event.event_type.as_str() {
                continue;
            }
        }
        let Some(pat) = m.get("regex").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(re) = get_cached_regex(pat) else {
            continue;
        };
        if !re.is_match(&event.search_text) && !re.is_match(&event.title) {
            continue;
        }

        // Execute local action
        if let Ok(action) = serde_json::from_str::<Value>(&trg.action_json) {
            if action.get("type").and_then(|v| v.as_str()) == Some("append_csv") {
                if let Some(path_str) = action.get("path").and_then(|v| v.as_str()) {
                    let _ = append_csv_row(
                        Path::new(path_str),
                        event.occurred_at,
                        event.event_type.as_str(),
                        source_id,
                        &event.title,
                        &event.search_text,
                    );
                }
            }
        }

        conn.execute(
            "UPDATE triggers SET last_fired_at = ?1, fire_count = fire_count + 1, updated_at = ?1 WHERE trigger_id = ?2",
            params![ts, trg.trigger_id],
        )?;
        fired += 1;
    }

    Ok(fired)
}

fn append_csv_row(
    path: &Path,
    occurred_at: i64,
    event_type: &str,
    source_id: &str,
    title: &str,
    text: &str,
) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let write_header = !path.exists();
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    if write_header {
        writeln!(file, "occurred_at,event_type,source_id,title,text")?;
    }
    writeln!(
        file,
        "{occurred_at},{},{},{},{}",
        csv_escape(event_type),
        csv_escape(source_id),
        csv_escape(title),
        csv_escape(text)
    )?;
    Ok(())
}

fn csv_escape(raw: &str) -> String {
    let cleaned = raw.replace(['\r', '\n'], " ");
    // Neutralize Excel/spreadsheet formula injection (=, +, -, @, tab).
    let safe = if cleaned.starts_with(['=', '+', '-', '@', '\t']) {
        format!("'{cleaned}")
    } else {
        cleaned
    };
    let escaped = safe.replace('"', "\"\"");
    format!("\"{escaped}\"")
}
