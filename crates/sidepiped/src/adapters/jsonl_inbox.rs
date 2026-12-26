use anyhow::Result;
use serde_json::json;
use sidepipe_core::{now_ms, AdapterEmitBatch, NormalizedEvent};
use std::path::{Path, PathBuf};

/// Default Defender-friendly drop folder where browser extensions or scripts push JSONL events,
/// avoiding direct reads inside `%LOCALAPPDATA%\Google\Chrome` / Edge / Brave.
pub fn default_inbox_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local).join("Sidepipe").join("inbox")
    } else {
        PathBuf::from(".sidepipe").join("inbox")
    }
}

/// Reads all `*.jsonl` files from `inbox_dir`, parses `NormalizedEvent` lines,
/// and archives processed files into `inbox_dir/processed/`.
pub fn collect_jsonl_inbox(source_id: &str, inbox_dir: &Path) -> Result<(AdapterEmitBatch, usize)> {
    let mut events = Vec::new();
    let mut dropped = 0usize;
    let mut files_processed = 0usize;

    if !inbox_dir.exists() {
        return Ok((
            AdapterEmitBatch {
                contract_version: "adapter-v1".into(),
                adapter_id: "jsonl_inbox".into(),
                source_id: source_id.into(),
                collected_at: now_ms(),
                new_cursor: json!({ "last_run_at": now_ms() }),
                dropped_noise_count: 0,
                events,
            },
            0,
        ));
    }

    let processed_dir = inbox_dir.join("processed");
    std::fs::create_dir_all(&processed_dir)?;

    for entry in std::fs::read_dir(inbox_dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_jsonl = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("jsonl"))
            .unwrap_or(false);
        if !is_jsonl {
            continue;
        }

        let content = std::fs::read_to_string(&path)?;
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            match serde_json::from_str::<NormalizedEvent>(trimmed) {
                Ok(ev) => events.push(ev),
                Err(_) => dropped += 1,
            }
        }

        if let Some(name) = path.file_name() {
            let dst = processed_dir.join(format!("{}-{}", now_ms(), name.to_string_lossy()));
            let _ = std::fs::rename(&path, dst);
        }
        files_processed += 1;
    }

    Ok((
        AdapterEmitBatch {
            contract_version: "adapter-v1".into(),
            adapter_id: "jsonl_inbox".into(),
            source_id: source_id.into(),
            collected_at: now_ms(),
            new_cursor: json!({ "last_run_at": now_ms(), "files_processed": files_processed }),
            dropped_noise_count: dropped,
            events,
        },
        files_processed,
    ))
}
