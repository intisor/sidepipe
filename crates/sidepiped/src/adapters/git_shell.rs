use anyhow::Result;
use serde_json::{json, Value};
use sidepipe_core::{
    now_ms, sha256_hex, AdapterEmitBatch, EventType, NormalizedEvent, RetentionTier,
};
use std::path::{Path, PathBuf};

pub fn default_powershell_history_path() -> Option<PathBuf> {
    std::env::var("APPDATA").ok().map(|appdata| {
        PathBuf::from(appdata)
            .join("Microsoft\\Windows\\PowerShell\\PSReadLine\\ConsoleHost_history.txt")
    })
}

pub fn collect_powershell_history(
    source_id: &str,
    history_path: &Path,
    cursor: &Value,
    tail_max: usize,
) -> Result<AdapterEmitBatch> {
    let content = std::fs::read_to_string(history_path)?;
    let lines: Vec<&str> = content.lines().collect();
    let total = lines.len();
    let prev_line = cursor
        .get("last_line")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as usize;
    let prev_hash = cursor.get("last_line_hash").and_then(|v| v.as_str());

    // Detect PSReadLine rotation/wrapping by checking both line count and last seen line hash.
    let cursor_valid = prev_line > 0
        && prev_line <= total
        && prev_hash
            .map(|h| sha256_hex(lines[prev_line - 1].trim()) == h)
            .unwrap_or(true);

    let is_initial = prev_line == 0 || !cursor_valid;
    let start = if is_initial {
        total.saturating_sub(tail_max)
    } else {
        prev_line
    };

    // Anchor historical timestamps to file mtime (with 1s spacing) instead of stamping
    // every old command as `now_ms()`, so `wipe --minutes` and TTL decay work accurately.
    let mtime_ms = std::fs::metadata(history_path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or_else(now_ms);
    let now = now_ms();

    let mut events = Vec::new();
    for (idx, raw) in lines.iter().enumerate().skip(start) {
        let cmd = raw.trim();
        if cmd.is_empty() {
            continue;
        }
        let occurred_at = if is_initial {
            let offset_ms =
                (total.saturating_sub(1).saturating_sub(idx) as i64).saturating_mul(1000);
            mtime_ms.saturating_sub(offset_ms)
        } else {
            now
        };
        let dedup_key = sha256_hex(&format!("{source_id}|line|{idx}|{cmd}"));
        events.push(NormalizedEvent {
            dedup_key,
            event_type: EventType::Action,
            occurred_at,
            title: cmd.chars().take(120).collect(),
            search_text: cmd.to_string(),
            retention_hint: None,
            entity_hints: vec![],
            payload: json!({
                "app_name": "powershell",
                "command_or_action": cmd,
                "workspace_path": Value::Null,
                "duration_sec": Value::Null,
                "exit_code": Value::Null
            }),
        });
    }

    let last_line_hash = lines
        .last()
        .map(|l| sha256_hex(l.trim()))
        .unwrap_or_default();

    Ok(AdapterEmitBatch {
        contract_version: "adapter-v1".into(),
        adapter_id: "git_shell".into(),
        source_id: source_id.into(),
        collected_at: now,
        new_cursor: json!({ "last_line": total, "last_line_hash": last_line_hash }),
        dropped_noise_count: 0,
        events,
    })
}

/// Parses `.git/logs/HEAD` for commit/checkout/merge actions in a workspace repo.
pub fn collect_git_reflog(
    source_id: &str,
    repo_root: &Path,
    cursor: &Value,
) -> Result<AdapterEmitBatch> {
    let head_log = repo_root.join(".git").join("logs").join("HEAD");
    if !head_log.exists() {
        return Ok(AdapterEmitBatch {
            contract_version: "adapter-v1".into(),
            adapter_id: "git_shell".into(),
            source_id: source_id.into(),
            collected_at: now_ms(),
            new_cursor: cursor.clone(),
            dropped_noise_count: 0,
            events: vec![],
        });
    }

    let content = std::fs::read_to_string(&head_log)?;
    let lines: Vec<&str> = content.lines().collect();
    let prev_line = cursor
        .get("last_line")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as usize;
    let start = if prev_line <= lines.len() {
        prev_line
    } else {
        0
    };
    let repo_str = repo_root.to_string_lossy().to_string();

    let mut events = Vec::new();
    for (idx, line) in lines.iter().enumerate().skip(start) {
        let Some((meta, message)) = line.split_once('\t') else {
            continue;
        };
        let parts: Vec<&str> = meta.split_whitespace().collect();
        if parts.len() < 3 {
            continue;
        }
        let commit_hash = parts[1];
        let ts_sec: i64 = parts
            .iter()
            .rev()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| now_ms() / 1000);
        let occurred_at = ts_sec * 1000;
        let is_commit = message.starts_with("commit");
        let dedup_key = sha256_hex(&format!("{source_id}|{idx}|{commit_hash}|{message}"));

        events.push(NormalizedEvent {
            dedup_key,
            event_type: if is_commit {
                EventType::Artifact
            } else {
                EventType::Action
            },
            occurred_at,
            title: message.chars().take(120).collect(),
            search_text: format!("{message} {repo_str}"),
            retention_hint: Some(if is_commit {
                RetentionTier::LongTerm
            } else {
                RetentionTier::Standard
            }),
            entity_hints: vec![],
            payload: if is_commit {
                json!({
                    "artifact_kind": "git_commit",
                    "repo_path": repo_str,
                    "commit_hash": commit_hash,
                    "branch": Value::Null
                })
            } else {
                json!({
                    "app_name": "git",
                    "command_or_action": message,
                    "workspace_path": repo_str,
                    "duration_sec": Value::Null,
                    "exit_code": Value::Null
                })
            },
        });
    }

    Ok(AdapterEmitBatch {
        contract_version: "adapter-v1".into(),
        adapter_id: "git_shell".into(),
        source_id: source_id.into(),
        collected_at: now_ms(),
        new_cursor: json!({ "last_line": lines.len() }),
        dropped_noise_count: 0,
        events,
    })
}
