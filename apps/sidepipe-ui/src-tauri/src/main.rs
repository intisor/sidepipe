#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde_json::{json, Value};
use sidepipe_core::{AclScope, SearchHit, SessionSummary, SidepipeDb};
use std::path::PathBuf;
use std::process::Command;

fn db_path() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local).join("Sidepipe").join("sidepipe.db")
    } else {
        PathBuf::from(".sidepipe").join("sidepipe.db")
    }
}

fn sidepiped_exe() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let installed = PathBuf::from(local)
            .join("Sidepipe")
            .join("bin")
            .join("sidepiped.exe");
        if installed.exists() {
            return installed;
        }
    }
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            let sibling = dir.join("sidepiped.exe");
            if sibling.exists() {
                return sibling;
            }
        }
    }
    PathBuf::from("sidepiped.exe")
}

#[tauri::command]
fn search_context(
    query: String,
    event_type: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<SearchHit>, String> {
    let db = SidepipeDb::open(&db_path()).map_err(|e| e.to_string())?;
    let types = event_type.map(|t| vec![t]);
    db.search_context(
        &query,
        types.as_deref(),
        limit.unwrap_or(25),
        &AclScope::allow_all_local(),
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn get_recent_sessions(
    hours: Option<i64>,
    limit: Option<usize>,
) -> Result<Vec<SessionSummary>, String> {
    let db = SidepipeDb::open(&db_path()).map_err(|e| e.to_string())?;
    db.get_recent_sessions(
        hours.unwrap_or(24),
        limit.unwrap_or(30),
        &AclScope::allow_all_local(),
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn build_journal(hours: Option<i64>, limit: Option<usize>) -> Result<Vec<Value>, String> {
    let db = SidepipeDb::open(&db_path()).map_err(|e| e.to_string())?;
    db.build_journal(
        hours.unwrap_or(24),
        limit.unwrap_or(20),
        &AclScope::allow_all_local(),
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn get_daily_brief(hours: Option<i64>) -> Result<Value, String> {
    let db = SidepipeDb::open(&db_path()).map_err(|e| e.to_string())?;
    db.build_daily_brief(hours.unwrap_or(24), &AclScope::allow_all_local())
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn get_status() -> Result<Value, String> {
    let db = SidepipeDb::open(&db_path()).map_err(|e| e.to_string())?;
    let events = db.event_count().map_err(|e| e.to_string())?;
    let sessions = db.session_count().map_err(|e| e.to_string())?;
    let devices: Vec<Value> = db
        .device_status_rows()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|(id, platform, cnt, latest_ms)| {
            json!({
                "device_id": id,
                "platform": platform,
                "events": cnt,
                "last_ingested_ms": latest_ms
            })
        })
        .collect();
    let commitments = db
        .list_open_commitments(10, &AclScope::allow_all_local())
        .map_err(|e| e.to_string())?;
    Ok(json!({
        "db_path": db_path().to_string_lossy(),
        "events": events,
        "sessions": sessions,
        "devices": devices,
        "open_commitments": commitments
    }))
}

#[tauri::command]
fn pull_relay_now() -> Result<String, String> {
    let out = Command::new(sidepiped_exe())
        .arg("pull")
        .output()
        .map_err(|e| format!("failed to run sidepiped pull: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !out.status.success() {
        return Err(if stderr.is_empty() { stdout } else { stderr });
    }
    Ok(stdout)
}

#[tauri::command]
fn pair_relay() -> Result<String, String> {
    let out = Command::new(sidepiped_exe())
        .arg("pair")
        .output()
        .map_err(|e| format!("failed to run sidepiped pair: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !out.status.success() {
        return Err(if stderr.is_empty() { stdout } else { stderr });
    }
    Ok(stdout)
}

#[tauri::command]
fn mark_commitment_done(event_id: String) -> Result<bool, String> {
    let db = SidepipeDb::open(&db_path()).map_err(|e| e.to_string())?;
    db.set_commitment_status(&event_id, "done")
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn panic_wipe(minutes: i64) -> Result<usize, String> {
    let db = SidepipeDb::open(&db_path()).map_err(|e| e.to_string())?;
    db.panic_wipe_recent(minutes).map_err(|e| e.to_string())
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            search_context,
            get_recent_sessions,
            build_journal,
            get_daily_brief,
            get_status,
            pull_relay_now,
            pair_relay,
            mark_commitment_done,
            panic_wipe
        ])
        .run(tauri::generate_context!())
        .expect("error while running Sidepipe Tauri app");
}
