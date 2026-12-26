use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventType {
    Visit,
    Message,
    Artifact,
    Action,
    Commitment,
}

impl EventType {
    pub fn as_str(&self) -> &'static str {
        match self {
            EventType::Visit => "visit",
            EventType::Message => "message",
            EventType::Artifact => "artifact",
            EventType::Action => "action",
            EventType::Commitment => "commitment",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "visit" => Some(EventType::Visit),
            "message" => Some(EventType::Message),
            "artifact" => Some(EventType::Artifact),
            "action" => Some(EventType::Action),
            "commitment" => Some(EventType::Commitment),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetentionTier {
    Ephemeral,
    Standard,
    LongTerm,
}

impl RetentionTier {
    pub fn as_str(&self) -> &'static str {
        match self {
            RetentionTier::Ephemeral => "ephemeral",
            RetentionTier::Standard => "standard",
            RetentionTier::LongTerm => "long_term",
        }
    }

    pub fn ttl_ms(&self) -> Option<i64> {
        match self {
            RetentionTier::Ephemeral => Some(7 * 24 * 60 * 60 * 1000),
            RetentionTier::Standard => Some(90 * 24 * 60 * 60 * 1000),
            RetentionTier::LongTerm => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntityHint {
    pub namespace: String,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NormalizedEvent {
    pub dedup_key: String,
    pub event_type: EventType,
    pub occurred_at: i64,
    pub title: String,
    pub search_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention_hint: Option<RetentionTier>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entity_hints: Vec<EntityHint>,
    #[serde(default)]
    pub payload: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdapterEmitBatch {
    pub contract_version: String,
    pub adapter_id: String,
    pub source_id: String,
    pub collected_at: i64,
    pub new_cursor: Value,
    #[serde(default)]
    pub dropped_noise_count: usize,
    pub events: Vec<NormalizedEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AclScope {
    pub token_id: String,
    pub label: String,
    pub allowed_types: Vec<String>,
    pub allowed_sources: Vec<String>,
    pub max_lookback_hours: Option<i64>,
}

impl AclScope {
    pub fn allow_all_local() -> Self {
        Self {
            token_id: "local-cli".to_string(),
            label: "local-cli".to_string(),
            allowed_types: vec![
                "visit".into(),
                "message".into(),
                "artifact".into(),
                "action".into(),
                "commitment".into(),
            ],
            allowed_sources: vec!["*".into()],
            max_lookback_hours: None,
        }
    }

    pub fn allows_source(&self, source_id: &str) -> bool {
        self.allowed_sources.iter().any(|pattern| {
            pattern == "*"
                || source_id == pattern
                || source_id.starts_with(&format!("{pattern}."))
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub event_id: String,
    pub event_type: String,
    pub occurred_at: i64,
    pub title: String,
    pub snippet: String,
    pub source_id: String,
    pub session_id: Option<String>,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSummary {
    pub session_id: String,
    pub title: String,
    pub summary: String,
    pub started_at: i64,
    pub ended_at: i64,
    pub primary_workspace: Option<String>,
    pub primary_domain: Option<String>,
    pub event_count: i64,
}
