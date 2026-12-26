use anyhow::Result;
use serde_json::{json, Value};
use sidepipe_core::{AclScope, SidepipeDb};
use std::io::{self, BufRead, Write};

/// Minimal stdio JSON-RPC 2.0 MCP server matching `contracts/mcp-tools.schema.json`.
/// Re-resolves the caller's `AclScope` from SQLite on every `tools/call` so scope
/// updates and token revocations take effect immediately with zero restart.
pub fn run_stdio_mcp(db: &SidepipeDb, token: Option<&str>) -> Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("parse error: {e}") }
                });
                writeln!(out, "{err_resp}")?;
                out.flush()?;
                continue;
            }
        };

        let id = req.get("id").cloned();
        let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        // Notifications have no id; skip sending a response.
        if id.is_none() {
            continue;
        }
        let id = id.unwrap();

        let response = match method {
            "initialize" => {
                let acl_label = match resolve_live_scope(db, token) {
                    Ok(s) => s.label,
                    Err(e) => {
                        let err_resp = json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": { "code": -32001, "message": e }
                        });
                        writeln!(out, "{err_resp}")?;
                        out.flush()?;
                        continue;
                    }
                };
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": "2024-11-05",
                        "capabilities": { "tools": {} },
                        "serverInfo": {
                            "name": "sidepiped",
                            "version": env!("CARGO_PKG_VERSION"),
                            "aclLabel": acl_label
                        }
                    }
                })
            }
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "tools": [
                        {
                            "name": "search_context",
                            "description": "Search scrubbed cross-app context events using FTS5 keyword search (ACL-scoped).",
                            "inputSchema": {
                                "type": "object",
                                "required": ["query"],
                                "properties": {
                                    "query": { "type": "string" },
                                    "types": { "type": "array", "items": { "type": "string" } },
                                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 15 }
                                }
                            }
                        },
                        {
                            "name": "list_open_commitments",
                            "description": "List open extracted commitments visible within the caller's ACL scope.",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 25 }
                                }
                            }
                        },
                        {
                            "name": "get_recent_sessions",
                            "description": "Return stitched cross-app work sessions from the last N hours, filtered by token ACL.",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "hours": { "type": "integer", "minimum": 1, "maximum": 720, "default": 24 },
                                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 }
                                }
                            }
                        },
                        {
                            "name": "get_entity_timeline",
                            "description": "Return recent events associated with a canonical entity name or alias (domain, email, phone, handle).",
                            "inputSchema": {
                                "type": "object",
                                "required": ["entity_name_or_alias"],
                                "properties": {
                                    "entity_name_or_alias": { "type": "string" },
                                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 }
                                }
                            }
                        },
                        {
                            "name": "get_session_detail",
                            "description": "Return full scrubbed descriptions, excerpts, and payloads for every event inside a stitched session (for deep journaling & synthesis).",
                            "inputSchema": {
                                "type": "object",
                                "required": ["session_id"],
                                "properties": {
                                    "session_id": { "type": "string" }
                                }
                            }
                        },
                        {
                            "name": "get_daily_brief",
                            "description": "Generate an automated daily intelligence brief: shipped work, open commitments, reply debt, and opportunity radar (ACL-scoped).",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "hours": { "type": "integer", "minimum": 1, "maximum": 168, "default": 24 }
                                }
                            }
                        }
                    ]
                }
            }),
            "tools/call" => match resolve_live_scope(db, token) {
                Ok(scope) => handle_tool_call(db, &scope, &id, &params),
                Err(e) => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32001, "message": e }
                }),
            },
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("method not found: {method}") }
            }),
        };

        writeln!(out, "{response}")?;
        out.flush()?;
    }

    Ok(())
}

fn resolve_live_scope(
    db: &SidepipeDb,
    token: Option<&str>,
) -> std::result::Result<AclScope, String> {
    match token {
        Some(t) => db
            .verify_acl_token(t)
            .map_err(|e| format!("acl verification error: {e}"))?
            .ok_or_else(|| "ACL token invalid or revoked".to_string()),
        None => Ok(AclScope::allow_all_local()),
    }
}

fn handle_tool_call(db: &SidepipeDb, scope: &AclScope, id: &Value, params: &Value) -> Value {
    let tool = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let result = match tool {
        "search_context" => {
            let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(15) as usize;
            let types: Option<Vec<String>> = args.get("types").and_then(|v| {
                v.as_array().map(|arr| {
                    arr.iter()
                        .filter_map(|i| i.as_str().map(String::from))
                        .collect()
                })
            });
            db.search_context(query, types.as_deref(), limit, scope)
                .map(|hits| json!({ "results": hits, "truncated": false }))
        }
        "list_open_commitments" => {
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(25) as usize;
            db.list_open_commitments(limit, scope)
                .map(|hits| json!({ "results": hits }))
        }
        "get_recent_sessions" => {
            let hours = args.get("hours").and_then(|v| v.as_i64()).unwrap_or(24);
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(20) as usize;
            db.get_recent_sessions(hours, limit, scope)
                .map(|sessions| json!({ "sessions": sessions }))
        }
        "get_entity_timeline" => {
            let name = args
                .get("entity_name_or_alias")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(20) as usize;
            db.get_entity_timeline(name, limit, scope)
                .map(|results| json!({ "results": results }))
        }
        "get_session_detail" => {
            let sid = args
                .get("session_id")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            db.get_session_detail(sid, scope)
        }
        "get_daily_brief" => {
            let hours = args.get("hours").and_then(|v| v.as_i64()).unwrap_or(24);
            db.build_daily_brief(hours, scope)
        }
        _ => {
            return json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32602, "message": format!("unknown tool: {tool}") }
            });
        }
    };

    match result {
        Ok(payload) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "content": [{ "type": "text", "text": serde_json::to_string_pretty(&payload).unwrap_or_default() }],
                "isError": false
            }
        }),
        Err(e) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "content": [{ "type": "text", "text": format!("error: {e}") }],
                "isError": true
            }
        }),
    }
}
