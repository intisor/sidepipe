use anyhow::{bail, Result};
use serde_json::{json, Value};
use sidepipe_core::{now_ms, AdapterEmitBatch, NormalizedEvent, SidepipeDb};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

/// Zero-dependency HTTP ingest server for Android companion / local scripts.
/// Default bind is `127.0.0.1:47891`; pass `--bind 0.0.0.0:47891` explicitly for Wi-Fi LAN sync.
/// Every `POST /v1/ingest` requires `Authorization: Bearer <acl_token>`.
pub fn run_ingest_server(db: &mut SidepipeDb, bind_addr: &str) -> Result<()> {
    let listener = TcpListener::bind(bind_addr)?;
    println!("sidepiped serve listening on http://{bind_addr} (POST /v1/ingest, GET /health)");

    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                if let Err(e) = handle_conn(db, stream) {
                    eprintln!("[serve] request error: {e}");
                }
            }
            Err(e) => eprintln!("[serve] accept error: {e}"),
        }
    }
    Ok(())
}

fn handle_conn(db: &mut SidepipeDb, mut stream: TcpStream) -> Result<()> {
    stream.set_read_timeout(Some(std::time::Duration::from_secs(10)))?;
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let mut header_end: Option<usize> = None;

    loop {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if header_end.is_none() {
            header_end = find_header_end(&buf);
        }
        if let Some(end) = header_end {
            let content_len = parse_content_length(&buf[..end]);
            if buf.len() >= end + 4 + content_len {
                break;
            }
        }
        if buf.len() > 8 * 1024 * 1024 {
            write_json(
                &mut stream,
                413,
                "Payload Too Large",
                &json!({"ok": false, "error": "body too large"}),
            )?;
            return Ok(());
        }
    }

    let Some(end) = header_end else {
        return Ok(());
    };
    let headers_str = String::from_utf8_lossy(&buf[..end]);
    let mut lines = headers_str.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");

    if method == "GET" && path == "/health" {
        return write_json(
            &mut stream,
            200,
            "OK",
            &json!({"ok": true, "service": "sidepiped", "version": env!("CARGO_PKG_VERSION")}),
        );
    }

    if method == "POST" && path == "/v1/ingest" {
        let auth_token = parse_bearer_token(&headers_str);
        let Some(token) = auth_token else {
            return write_json(
                &mut stream,
                401,
                "Unauthorized",
                &json!({"ok": false, "error": "missing bearer token"}),
            );
        };
        let Some(_scope) = db.verify_acl_token(&token)? else {
            return write_json(
                &mut stream,
                403,
                "Forbidden",
                &json!({"ok": false, "error": "invalid or revoked token"}),
            );
        };

        let body_bytes = &buf[end + 4..];
        let payload: Value = match serde_json::from_slice(body_bytes) {
            Ok(v) => v,
            Err(e) => {
                return write_json(
                    &mut stream,
                    400,
                    "Bad Request",
                    &json!({"ok": false, "error": format!("invalid json: {e}")}),
                )
            }
        };

        let device_id = payload
            .get("device_id")
            .and_then(|v| v.as_str())
            .unwrap_or("mobile-companion");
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
            Some(ev_val) => match serde_json::from_value(ev_val) {
                Ok(list) => list,
                Err(e) => {
                    return write_json(
                        &mut stream,
                        400,
                        "Bad Request",
                        &json!({"ok": false, "error": format!("invalid events: {e}")}),
                    )
                }
            },
            None => {
                return write_json(
                    &mut stream,
                    400,
                    "Bad Request",
                    &json!({"ok": false, "error": "missing events array"}),
                )
            }
        };

        // Ensure device row exists so FK constraints pass cleanly
        db.ensure_local_device(device_id, device_name, platform)?;
        let batch = AdapterEmitBatch {
            contract_version: "adapter-v1".into(),
            adapter_id: adapter_id.into(),
            source_id: source_id.into(),
            collected_at: now_ms(),
            new_cursor: json!({ "last_push_at": now_ms() }),
            dropped_noise_count: 0,
            events,
        };
        let stats = db.ingest_batch(device_id, &batch)?;
        let stitch = db.stitch_sessions()?;
        return write_json(
            &mut stream,
            200,
            "OK",
            &json!({
                "ok": true,
                "inserted": stats.inserted,
                "duplicates": stats.duplicates,
                "dropped_noise": stats.dropped_noise,
                "redactions": stats.redactions,
                "sessions_created": stitch.sessions_created
            }),
        );
    }

    write_json(
        &mut stream,
        404,
        "Not Found",
        &json!({"ok": false, "error": "not found"}),
    )
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn parse_content_length(header_bytes: &[u8]) -> usize {
    let s = String::from_utf8_lossy(header_bytes);
    for line in s.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                return v.trim().parse().unwrap_or(0);
            }
        }
    }
    0
}

fn parse_bearer_token(headers: &str) -> Option<String> {
    for line in headers.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("authorization") {
                let val = v.trim();
                if let Some(tok) = val
                    .strip_prefix("Bearer ")
                    .or_else(|| val.strip_prefix("bearer "))
                {
                    let t = tok.trim();
                    if !t.is_empty() {
                        return Some(t.to_string());
                    }
                }
            }
        }
    }
    None
}

fn write_json(stream: &mut TcpStream, code: u16, reason: &str, body: &Value) -> Result<()> {
    let payload = serde_json::to_vec(body)?;
    let resp = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    stream.write_all(resp.as_bytes())?;
    stream.write_all(&payload)?;
    stream.flush()?;
    if code >= 500 {
        bail!("server error {code}");
    }
    Ok(())
}
