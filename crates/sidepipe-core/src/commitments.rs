use crate::sha256_hex;
use crate::types::{EventType, NormalizedEvent, RetentionTier};
use regex::Regex;
use serde_json::json;

/// Deterministic extractor for self-commitments & follow-ups in scrubbed text.
/// Only runs on `message` and `action` events; never panics.
pub struct CommitmentExtractor {
    pattern: Regex,
}

impl Default for CommitmentExtractor {
    fn default() -> Self {
        Self::new()
    }
}

impl CommitmentExtractor {
    pub fn new() -> Self {
        Self {
            pattern: Regex::new(
                r"(?i)\b(?:i['’]?ll|i will|let['’]?s circle back|follow up|remind me to|todo:|remember to)\b[^.\n]{4,140}",
            )
            .expect("valid commitment regex"),
        }
    }

    pub fn extract(
        &self,
        source_event_id: &str,
        event: &NormalizedEvent,
    ) -> Option<NormalizedEvent> {
        if !matches!(event.event_type, EventType::Message | EventType::Action) {
            return None;
        }
        // Only extract self-commitments from outbound messages or actions — never random
        // inbound group-chat quotes from other people saying "I will...".
        if event.event_type == EventType::Message {
            let dir = event
                .payload
                .get("direction")
                .and_then(|v| v.as_str())
                .unwrap_or("inbound");
            if dir != "outbound" {
                return None;
            }
        }
        // Skip noisy shell commands that just mention strings like "todo:"
        let hay = if !event.search_text.is_empty() {
            &event.search_text
        } else {
            &event.title
        };
        let m = self.pattern.find(hay)?;
        let phrase = m.as_str().trim();
        let dedup_key = sha256_hex(&format!("commitment|{source_event_id}|{phrase}"));
        Some(NormalizedEvent {
            dedup_key,
            event_type: EventType::Commitment,
            occurred_at: event.occurred_at,
            title: phrase.chars().take(120).collect(),
            search_text: phrase.to_string(),
            retention_hint: Some(RetentionTier::LongTerm),
            entity_hints: vec![],
            payload: json!({
                "source_event_id": source_event_id,
                "counterparty_raw": serde_json::Value::Null,
                "due_hint": serde_json::Value::Null,
                "status": "open"
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_self_commitment_from_message() {
        let ex = CommitmentExtractor::new();
        let ev = NormalizedEvent {
            dedup_key: "dk-msg-commit-1".into(),
            event_type: EventType::Message,
            occurred_at: 1000,
            title: "Maya".into(),
            search_text: "Sounds good, I'll send the updated APK tonight.".into(),
            retention_hint: None,
            entity_hints: vec![],
            payload: json!({"platform": "whatsapp", "direction": "outbound", "snippet": "ok"}),
        };
        let found = ex.extract("ev-1", &ev).expect("should extract commitment");
        assert_eq!(found.event_type, EventType::Commitment);
        assert!(found.title.to_lowercase().contains("send the updated apk"));
    }

    #[test]
    fn ignores_visit_events() {
        let ex = CommitmentExtractor::new();
        let ev = NormalizedEvent {
            dedup_key: "dk-visit-1".into(),
            event_type: EventType::Visit,
            occurred_at: 1000,
            title: "TODO: blog post".into(),
            search_text: "I'll show you how rust works".into(),
            retention_hint: None,
            entity_hints: vec![],
            payload: json!({"url": "https://example.com", "domain": "example.com"}),
        };
        assert!(ex.extract("ev-2", &ev).is_none());
    }

    #[test]
    fn ignores_inbound_group_chat_quotes() {
        let ex = CommitmentExtractor::new();
        let ev = NormalizedEvent {
            dedup_key: "dk-msg-in-1".into(),
            event_type: EventType::Message,
            occurred_at: 1000,
            title: "Group Chat".into(),
            search_text: "I will build the next big thing".into(),
            retention_hint: None,
            entity_hints: vec![],
            payload: json!({"platform": "com.whatsapp", "direction": "inbound", "snippet": "quote"}),
        };
        assert!(ex.extract("ev-3", &ev).is_none());
    }
}
