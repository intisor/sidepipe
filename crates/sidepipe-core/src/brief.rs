use crate::now_ms;
use crate::types::AclScope;
use anyhow::Result;
use rusqlite::{params, Connection};
use serde_json::{json, Value};

const REPLY_MARKERS: &[&str] = &[
    "?",
    "please ",
    "can you",
    "could you",
    "let me know",
    "send me",
    "waiting for",
    "any update",
];

const OPPORTUNITY_MARKERS: &[&str] = &[
    "hiring",
    "software engineer",
    "associate engineer",
    "developer",
    "internship",
    "fresh graduate",
    "apply",
    "hackathon",
    "grant",
    "fellowship",
    "bounty",
    "scholarship",
];

/// Builds a structured daily intelligence brief across sessions, commitments,
/// reply debt, opportunity radar, and redaction counts for the last `hours`.
pub fn build_daily_brief(conn: &Connection, hours: i64, scope: &AclScope) -> Result<Value> {
    let eff_hours = match scope.max_lookback_hours {
        Some(m) => hours.min(m).max(1),
        None => hours.max(1),
    };
    let cutoff = now_ms() - eff_hours.saturating_mul(3600 * 1000);

    // 1. Summary stats
    let (total_events, total_redactions): (i64, i64) = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(scrub_count), 0) FROM events WHERE occurred_at >= ?1",
        params![cutoff],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;

    // 2. Scan recent visible events for reply debt & opportunities
    let mut stmt = conn.prepare(
        "SELECT event_id, event_type, source_id, occurred_at, title, search_text, payload_json
         FROM events
         WHERE occurred_at >= ?1
         ORDER BY occurred_at DESC
         LIMIT 300",
    )?;
    let rows = stmt.query_map(params![cutoff], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
        ))
    })?;

    let mut reply_debt = Vec::new();
    let mut opportunities = Vec::new();
    let mut commitments = Vec::new();
    let mut shipped = Vec::new();
    let mut seen_reply = std::collections::HashSet::new();
    let mut seen_opp = std::collections::HashSet::new();
    let mut seen_shipped = std::collections::HashSet::new();
    let mut seen_commit = std::collections::HashSet::new();

    for r in rows {
        let (event_id, event_type, source_id, occurred_at, title, text, payload_raw) = r?;
        if !scope.allowed_types.iter().any(|t| t == &event_type) || !scope.allows_source(&source_id)
        {
            continue;
        }
        let lower = format!("{title} {text}").to_ascii_lowercase();
        let lower_no_urls: String = lower
            .split_whitespace()
            .filter(|w| !w.starts_with("http://") && !w.starts_with("https://"))
            .collect::<Vec<_>>()
            .join(" ");
        let preview: String = text.chars().take(240).collect();
        let dedup_sig = format!(
            "{}|{}",
            title.trim().to_ascii_lowercase(),
            preview
                .chars()
                .take(80)
                .collect::<String>()
                .to_ascii_lowercase()
        );

        if event_type == "commitment" {
            let status = serde_json::from_str::<Value>(&payload_raw)
                .ok()
                .and_then(|v| v.get("status").and_then(|s| s.as_str()).map(String::from))
                .unwrap_or_else(|| "open".into());
            if status == "open"
                && commitments.len() < 15
                && seen_commit.insert(title.trim().to_ascii_lowercase())
            {
                commitments.push(json!({
                    "event_id": event_id,
                    "title": title,
                    "source_id": source_id,
                    "occurred_at": occurred_at
                }));
            }
            continue;
        }

        if event_type == "message"
            && reply_debt.len() < 10
            && REPLY_MARKERS.iter().any(|m| lower_no_urls.contains(m))
            && seen_reply.insert(dedup_sig.clone())
        {
            reply_debt.push(json!({
                "event_id": event_id,
                "title": title,
                "preview": preview,
                "source_id": source_id,
                "occurred_at": occurred_at
            }));
        }

        if (event_type == "message" || event_type == "visit")
            && opportunities.len() < 10
            && OPPORTUNITY_MARKERS.iter().any(|m| lower.contains(m))
            && seen_opp.insert(dedup_sig)
        {
            opportunities.push(json!({
                "event_id": event_id,
                "title": title,
                "preview": preview,
                "source_id": source_id,
                "occurred_at": occurred_at
            }));
        }

        if (source_id.starts_with("antigravity") || event_type == "artifact")
            && shipped.len() < 10
            && seen_shipped.insert(title.trim().to_ascii_lowercase())
        {
            shipped.push(json!({
                "event_id": event_id,
                "title": title,
                "preview": preview,
                "source_id": source_id,
                "occurred_at": occurred_at
            }));
        }
    }

    Ok(json!({
        "window_hours": eff_hours,
        "total_events": total_events,
        "total_redactions": total_redactions,
        "shipped": shipped,
        "open_commitments": commitments,
        "reply_debt": reply_debt,
        "opportunities": opportunities
    }))
}

/// Renders the structured daily brief into clean, flat terminal-ready Markdown.
pub fn format_brief_markdown(brief: &Value) -> String {
    let mut out = String::new();
    let hrs = brief
        .get("window_hours")
        .and_then(|v| v.as_i64())
        .unwrap_or(24);
    let evs = brief
        .get("total_events")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let red = brief
        .get("total_redactions")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    out.push_str(&format!("# Sidepipe Daily Brief (last {hrs}h)\n"));
    out.push_str(&format!(
        "Events captured: {evs} | Secrets/OTPs redacted: {red}\n\n"
    ));

    append_section(&mut out, "## Shipped & Active Work", brief.get("shipped"));
    append_section(
        &mut out,
        "## Open Commitments",
        brief.get("open_commitments"),
    );
    append_section(
        &mut out,
        "## Reply Debt (Needs Response)",
        brief.get("reply_debt"),
    );
    append_section(
        &mut out,
        "## Opportunity Radar (Jobs / Grants / Hackathons)",
        brief.get("opportunities"),
    );
    out
}

fn append_section(out: &mut String, heading: &str, items: Option<&Value>) {
    out.push_str(heading);
    out.push('\n');
    let arr = items.and_then(|v| v.as_array());
    match arr {
        Some(list) if !list.is_empty() => {
            for item in list {
                let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("?");
                let src = item.get("source_id").and_then(|v| v.as_str()).unwrap_or("");
                let prev = item.get("preview").and_then(|v| v.as_str()).unwrap_or("");
                if prev.is_empty() {
                    out.push_str(&format!("- [{src}] {title}\n"));
                } else {
                    let short: String = prev.replace('\n', " ").chars().take(160).collect();
                    out.push_str(&format!("- [{src}] **{title}** — {short}\n"));
                }
            }
        }
        _ => out.push_str("- (none in window)\n"),
    }
    out.push('\n');
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{AdapterEmitBatch, EventType, NormalizedEvent};
    use crate::SidepipeDb;

    #[test]
    fn brief_detects_reply_debt_and_opportunities() {
        let mut db = SidepipeDb::open_in_memory().unwrap();
        db.ensure_local_device("dev-1", "pc", "windows").unwrap();
        let ts = now_ms();
        let batch = AdapterEmitBatch {
            contract_version: "adapter-v1".into(),
            adapter_id: "android_notifications".into(),
            source_id: "android_notifications.default".into(),
            collected_at: ts,
            new_cursor: json!({}),
            dropped_noise_count: 0,
            events: vec![NormalizedEvent {
                dedup_key: "dk-opp-1".into(),
                event_type: EventType::Message,
                occurred_at: ts,
                title: "Dev Group".into(),
                search_text:
                    "Hiring: Associate Engineer - Software Engineering. Can you send me your CV?"
                        .into(),
                retention_hint: None,
                entity_hints: vec![],
                payload: json!({"platform": "com.whatsapp", "direction": "inbound", "snippet": "hiring"}),
            }],
        };
        db.ingest_batch("dev-1", &batch).unwrap();
        let brief = db
            .build_daily_brief(24, &AclScope::allow_all_local())
            .unwrap();
        assert_eq!(brief["opportunities"].as_array().unwrap().len(), 1);
        assert_eq!(brief["reply_debt"].as_array().unwrap().len(), 1);
    }
}
