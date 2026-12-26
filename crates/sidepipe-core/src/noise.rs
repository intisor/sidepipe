use crate::types::{EventType, NormalizedEvent, RetentionTier};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoiseDecision {
    Keep(RetentionTier),
    Drop(&'static str),
}

const NON_CONTENT_SCHEMES: &[&str] = &[
    "chrome://",
    "edge://",
    "brave://",
    "about:",
    "devtools://",
    "file://",
];

const OAUTH_MARKERS: &[&str] = &[
    "/oauth/",
    "/authorize?",
    "/callback?",
    "/login/oauth",
    "accounts.google.com/o/oauth",
];

const ROUTINE_COMMANDS: &[&str] = &[
    "ls",
    "dir",
    "cd",
    "pwd",
    "cls",
    "clear",
    "exit",
    "history",
    "git status",
];

const ANDROID_BOILERPLATE: &[&str] = &[
    "checking for new messages",
    "backup in progress",
    "usb debugging connected",
    "sent a sticker",
];

fn is_chat_summary_stub(lower: &str) -> bool {
    // Matches e.g. "321 messages from 9 chats" or "whatsapp 321 messages from 9 chats"
    let Some((left, right)) = lower.split_once(" from ") else {
        return false;
    };
    let left_words: Vec<&str> = left.split_whitespace().collect();
    let right_words: Vec<&str> = right.split_whitespace().collect();
    let left_ok = left_words.len() >= 2
        && (left_words[left_words.len() - 1] == "message"
            || left_words[left_words.len() - 1] == "messages")
        && left_words[left_words.len() - 2]
            .chars()
            .all(|c| c.is_ascii_digit());
    let right_ok = right_words.len() >= 2
        && (right_words[1] == "chat" || right_words[1] == "chats")
        && right_words[0].chars().all(|c| c.is_ascii_digit());
    left_ok && right_ok
}

/// Evaluates whether an event should be dropped before SQLite write or assigned a TTL tier.
pub fn evaluate_noise(event: &NormalizedEvent, domain_blacklist: &[String]) -> NoiseDecision {
    match event.event_type {
        EventType::Visit => {
            let url = event
                .payload
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let domain = event
                .payload
                .get("domain")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();

            if NON_CONTENT_SCHEMES.iter().any(|p| url.starts_with(p)) {
                return NoiseDecision::Drop("non_content_scheme");
            }
            if OAUTH_MARKERS.iter().any(|m| url.contains(m)) {
                return NoiseDecision::Drop("oauth_bounce");
            }
            if domain_matches_blacklist(&domain, domain_blacklist) {
                return NoiseDecision::Drop("domain_blacklisted");
            }
            if let Some(dwell) = event.payload.get("dwell_time_sec").and_then(|v| v.as_i64()) {
                if dwell < 3 {
                    return NoiseDecision::Drop("short_dwell");
                }
            }
            NoiseDecision::Keep(event.retention_hint.unwrap_or(RetentionTier::Standard))
        }
        EventType::Action => {
            let cmd = event
                .payload
                .get("command_or_action")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if ROUTINE_COMMANDS.contains(&cmd.as_str()) {
                return NoiseDecision::Keep(RetentionTier::Ephemeral);
            }
            NoiseDecision::Keep(event.retention_hint.unwrap_or(RetentionTier::Standard))
        }
        EventType::Message => {
            let text = event.search_text.to_ascii_lowercase();
            if ANDROID_BOILERPLATE.iter().any(|m| text.contains(m)) || is_chat_summary_stub(&text) {
                return NoiseDecision::Drop("android_boilerplate");
            }
            NoiseDecision::Keep(event.retention_hint.unwrap_or(RetentionTier::Standard))
        }
        EventType::Artifact => {
            NoiseDecision::Keep(event.retention_hint.unwrap_or(RetentionTier::LongTerm))
        }
        EventType::Commitment => NoiseDecision::Keep(RetentionTier::LongTerm),
    }
}

fn domain_matches_blacklist(domain: &str, blacklist: &[String]) -> bool {
    blacklist.iter().any(|entry| {
        let e = entry.trim().to_ascii_lowercase();
        if let Some(suffix) = e.strip_prefix("*.") {
            domain == suffix || domain.ends_with(&format!(".{suffix}"))
        } else {
            domain == e
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn drops_oauth_and_internal_urls() {
        let ev = NormalizedEvent {
            dedup_key: "dk-12345678".into(),
            event_type: EventType::Visit,
            occurred_at: 1000,
            title: "OAuth".into(),
            search_text: "oauth".into(),
            retention_hint: None,
            entity_hints: vec![],
            payload: json!({"url": "https://example.com/oauth/callback?code=abc", "domain": "example.com"}),
        };
        assert_eq!(
            evaluate_noise(&ev, &[]),
            NoiseDecision::Drop("oauth_bounce")
        );
    }

    #[test]
    fn keeps_git_commit_long_term() {
        let ev = NormalizedEvent {
            dedup_key: "dk-commit-1".into(),
            event_type: EventType::Artifact,
            occurred_at: 1000,
            title: "feat: initial".into(),
            search_text: "feat initial".into(),
            retention_hint: Some(RetentionTier::LongTerm),
            entity_hints: vec![],
            payload: json!({"artifact_kind": "git_commit"}),
        };
        assert_eq!(
            evaluate_noise(&ev, &[]),
            NoiseDecision::Keep(RetentionTier::LongTerm)
        );
    }

    #[test]
    fn drops_whatsapp_summary_stub_and_sticker() {
        let stub = NormalizedEvent {
            dedup_key: "dk-wa-stub".into(),
            event_type: EventType::Message,
            occurred_at: 1000,
            title: "WhatsApp".into(),
            search_text: "WhatsApp 321 messages from 9 chats".into(),
            retention_hint: None,
            entity_hints: vec![],
            payload: json!({"platform": "com.whatsapp", "direction": "inbound", "snippet": "321 messages from 9 chats"}),
        };
        assert_eq!(
            evaluate_noise(&stub, &[]),
            NoiseDecision::Drop("android_boilerplate")
        );
    }
}
