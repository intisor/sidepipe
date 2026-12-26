use crate::snapshot::SqliteSnapshot;
use anyhow::Result;
use serde_json::{json, Value};
use sidepipe_core::{now_ms, sha256_hex, AdapterEmitBatch, EventType, NormalizedEvent};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Chromium stores timestamps as microseconds since 1601-01-01T00:00:00Z.
const CHROME_EPOCH_OFFSET_US: i64 = 11_644_473_600_000_000;

pub fn default_chromium_history_paths() -> Vec<(&'static str, PathBuf)> {
    let mut out = Vec::new();
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let base = PathBuf::from(local_app_data);
        out.push((
            "chrome",
            base.join("Google\\Chrome\\User Data\\Default\\History"),
        ));
        out.push((
            "edge",
            base.join("Microsoft\\Edge\\User Data\\Default\\History"),
        ));
        out.push((
            "brave",
            base.join("BraveSoftware\\Brave-Browser\\User Data\\Default\\History"),
        ));
    }
    out
}

pub fn collect_chromium_history(
    source_id: &str,
    browser: &str,
    history_path: &Path,
    cursor: &Value,
    limit: usize,
) -> Result<AdapterEmitBatch> {
    let last_visit_us = cursor
        .get("last_visit_time_us")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);

    let snap = SqliteSnapshot::create(history_path)?;
    let conn = snap.open_readonly()?;

    // On initial backfill (cursor == 0), pull the MOST RECENT visits (DESC then reverse),
    // instead of starving on the oldest 500 visits from months ago.
    let mut raw_rows: Vec<(String, String, i64, i64)> = if last_visit_us == 0 {
        let mut stmt = conn.prepare(
            "SELECT u.url, COALESCE(u.title, ''), v.visit_time, COALESCE(v.visit_duration, 0)
             FROM visits v
             JOIN urls u ON v.url = u.id
             ORDER BY v.visit_time DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(rusqlite::params![limit as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        out.reverse();
        out
    } else {
        let mut stmt = conn.prepare(
            "SELECT u.url, COALESCE(u.title, ''), v.visit_time, COALESCE(v.visit_duration, 0)
             FROM visits v
             JOIN urls u ON v.url = u.id
             WHERE v.visit_time > ?1
             ORDER BY v.visit_time ASC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(rusqlite::params![last_visit_us, limit as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        out
    };

    let mut max_visit_us = last_visit_us;
    let mut seen_localhost_buckets: HashSet<(String, i64)> = HashSet::new();
    let mut dropped_noise_count = 0usize;
    let mut events = Vec::new();

    for (url, title, visit_time_us, duration_us) in raw_rows.drain(..) {
        if visit_time_us > max_visit_us {
            max_visit_us = visit_time_us;
        }
        let occurred_at = chrome_us_to_unix_ms(visit_time_us);
        let domain = extract_domain(&url);

        // Localhost / 127.0.0.1 5-minute bucket dedup (cross-run safe via bucketed dedup_key).
        let is_local_host = domain == "localhost" || domain == "127.0.0.1";
        let dedup_key = if is_local_host {
            let bucket = occurred_at / (5 * 60 * 1000);
            if !seen_localhost_buckets.insert((url.clone(), bucket)) {
                dropped_noise_count += 1;
                continue;
            }
            sha256_hex(&format!("{source_id}|localhost_bucket|{bucket}|{url}"))
        } else {
            sha256_hex(&format!("{source_id}|{visit_time_us}|{url}"))
        };

        let dwell_time_sec: Option<i64> = if duration_us > 0 {
            Some(duration_us / 1_000_000)
        } else {
            None
        };

        let search_text = format!("{title} {domain} {url}");

        events.push(NormalizedEvent {
            dedup_key,
            event_type: EventType::Visit,
            occurred_at,
            title: if title.is_empty() {
                domain.clone()
            } else {
                title
            },
            search_text,
            retention_hint: None,
            entity_hints: vec![],
            payload: json!({
                "url": url,
                "domain": domain,
                "referrer_url": Value::Null,
                "dwell_time_sec": dwell_time_sec,
                "browser": browser
            }),
        });
    }

    Ok(AdapterEmitBatch {
        contract_version: "adapter-v1".into(),
        adapter_id: "chromium_history".into(),
        source_id: source_id.into(),
        collected_at: now_ms(),
        new_cursor: json!({ "last_visit_time_us": max_visit_us }),
        dropped_noise_count,
        events,
    })
}

fn chrome_us_to_unix_ms(chrome_us: i64) -> i64 {
    if chrome_us <= CHROME_EPOCH_OFFSET_US {
        return 0;
    }
    (chrome_us - CHROME_EPOCH_OFFSET_US) / 1000
}

fn extract_domain(url: &str) -> String {
    let without_scheme = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let host_port = without_scheme.split(['/', '?', '#']).next().unwrap_or("");
    let host = host_port.split(':').next().unwrap_or("");
    host.to_ascii_lowercase()
}
