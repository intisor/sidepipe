use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sidepipe_core::{now_ms, AdapterEmitBatch, NormalizedEvent, SidepipeDb};
use std::path::{Path, PathBuf};
use std::process::Command;
use uuid::Uuid;

pub const DEFAULT_RELAY_URL: &str = "https://contextsync.intitech.dev";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayConfig {
    pub relay_url: String,
    pub mailbox_id: String,
    pub auth_token: String,
    pub e2ee_key_hex: String,
}

pub fn default_config_path() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local)
            .join("Sidepipe")
            .join("contextsync.json")
    } else {
        PathBuf::from(".sidepipe").join("contextsync.json")
    }
}

pub fn generate_and_save_pairing(relay_url: &str, cfg_path: &Path) -> Result<RelayConfig> {
    if let Some(parent) = cfg_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mailbox_id = Uuid::new_v4().simple().to_string(); // 32 hex chars
    let auth_token = format!("cs_{}", Uuid::new_v4().simple());
    // 256-bit key = 64 hex chars (from two UUIDv4 entropy values)
    let e2ee_key_hex = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let cfg = RelayConfig {
        relay_url: relay_url.trim_end_matches('/').to_string(),
        mailbox_id,
        auth_token,
        e2ee_key_hex,
    };
    std::fs::write(cfg_path, serde_json::to_string_pretty(&cfg)?)?;
    Ok(cfg)
}

pub fn load_config(cfg_path: &Path) -> Result<RelayConfig> {
    let raw = std::fs::read_to_string(cfg_path).with_context(|| {
        format!(
            "contextsync config not found at {} — run `sidepiped pair` first",
            cfg_path.display()
        )
    })?;
    Ok(serde_json::from_str(&raw)?)
}

/// Pulls opaque encrypted blobs from contextsync, decrypts locally with AES-256-GCM,
/// ingests through Sidepipe's scrubber/noise gate/stitcher, and ACKs deleted blobs.
pub fn pull_and_ingest(
    db: &mut SidepipeDb,
    cfg: &RelayConfig,
) -> Result<(usize, usize, usize, usize)> {
    let pull_url = format!("{}/v1/pull", cfg.relay_url.trim_end_matches('/'));
    let raw = curl_json("GET", &pull_url, cfg, None)?;
    let resp: Value =
        serde_json::from_str(&raw).context("invalid JSON from contextsync /v1/pull")?;
    if !resp.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        let err = resp
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown");
        // Mailbox not yet registered (no pushes yet) is a normal empty state.
        if err == "mailbox not found" {
            return Ok((0, 0, 0, 0));
        }
        bail!("contextsync pull failed: {err}");
    }

    let Some(blobs) = resp.get("blobs").and_then(|v| v.as_array()) else {
        return Ok((0, 0, 0, 0));
    };
    if blobs.is_empty() {
        return Ok((0, 0, 0, 0));
    }

    let key_bytes = hex_to_bytes(&cfg.e2ee_key_hex)?;
    if key_bytes.len() != 32 {
        bail!("invalid e2ee_key_hex length (expected 32 bytes / 64 hex chars)");
    }
    let cipher = Aes256Gcm::new_from_slice(&key_bytes)
        .map_err(|e| anyhow::anyhow!("cipher init failed: {e}"))?;

    let mut acked_ids = Vec::new();
    let mut inserted_total = 0usize;
    let mut redactions_total = 0usize;
    let mut dropped_total = 0usize;

    for blob in blobs {
        let Some(id) = blob.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(nonce_b64) = blob.get("nonce_b64").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(ct_b64) = blob.get("ciphertext_b64").and_then(|v| v.as_str()) else {
            continue;
        };
        let nonce_bytes = B64.decode(nonce_b64).context("invalid nonce_b64")?;
        let ct_bytes = B64.decode(ct_b64).context("invalid ciphertext_b64")?;
        if nonce_bytes.len() != 12 {
            bail!("unexpected GCM nonce length: {}", nonce_bytes.len());
        }
        let plaintext = cipher
            .decrypt(Nonce::from_slice(&nonce_bytes), ct_bytes.as_ref())
            .map_err(|_| anyhow::anyhow!("AES-256-GCM decryption failed for blob {id}"))?;
        let payload: Value =
            serde_json::from_slice(&plaintext).context("decrypted payload is not valid JSON")?;

        let device_id = payload
            .get("device_id")
            .and_then(|v| v.as_str())
            .unwrap_or("android-companion");
        let device_name = payload
            .get("device_name")
            .and_then(|v| v.as_str())
            .unwrap_or(device_id);
        let platform = payload
            .get("platform")
            .and_then(|v| v.as_str())
            .unwrap_or("android");
        let adapter_id = payload
            .get("adapter_id")
            .and_then(|v| v.as_str())
            .unwrap_or("android_notifications");
        let source_id = payload
            .get("source_id")
            .and_then(|v| v.as_str())
            .unwrap_or("android_notifications.default");

        let events: Vec<NormalizedEvent> = match payload.get("events").cloned() {
            Some(v) => serde_json::from_value(v)?,
            None => vec![],
        };

        db.ensure_local_device(device_id, device_name, platform)?;
        let batch = AdapterEmitBatch {
            contract_version: "adapter-v1".into(),
            adapter_id: adapter_id.into(),
            source_id: source_id.into(),
            collected_at: now_ms(),
            new_cursor: json!({ "last_pull_at": now_ms(), "last_blob_id": id }),
            dropped_noise_count: 0,
            events,
        };
        let stats = db.ingest_batch(device_id, &batch)?;
        inserted_total += stats.inserted;
        redactions_total += stats.redactions;
        dropped_total += stats.dropped_noise;
        acked_ids.push(id.to_string());
    }

    if !acked_ids.is_empty() {
        let _ = db.stitch_sessions();
        let ack_url = format!("{}/v1/ack", cfg.relay_url.trim_end_matches('/'));
        let ack_body = json!({ "ids": acked_ids }).to_string();
        let _ = curl_json("POST", &ack_url, cfg, Some(&ack_body));
    }

    Ok((
        acked_ids.len(),
        inserted_total,
        dropped_total,
        redactions_total,
    ))
}

fn curl_json(method: &str, url: &str, cfg: &RelayConfig, body: Option<&str>) -> Result<String> {
    let mut cmd = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    cmd.args([
        "-sS",
        "-X",
        method,
        url,
        "-H",
        &format!("X-Mailbox-Id: {}", cfg.mailbox_id),
        "-H",
        &format!("Authorization: Bearer {}", cfg.auth_token),
        "-H",
        "Content-Type: application/json",
    ]);
    if let Some(b) = body {
        cmd.args(["-d", b]);
    }
    let out = cmd.output().context("failed to execute curl")?;
    if !out.status.success() {
        bail!(
            "curl failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

fn hex_to_bytes(hex: &str) -> Result<Vec<u8>> {
    if hex.len() % 2 != 0 {
        bail!("hex string must have even length");
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    for i in (0..hex.len()).step_by(2) {
        let byte = u8::from_str_radix(&hex[i..i + 2], 16)
            .with_context(|| format!("invalid hex at offset {i}"))?;
        out.push(byte);
    }
    Ok(out)
}
