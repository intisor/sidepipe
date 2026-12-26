pub mod brief;
pub mod commitments;
pub mod db;
pub mod entities;
pub mod noise;
pub mod scrubber;
pub mod stitcher;
pub mod triggers;
pub mod types;

pub use commitments::CommitmentExtractor;
pub use db::{IngestStats, SidepipeDb};
pub use noise::{evaluate_noise, NoiseDecision};
pub use scrubber::Scrubber;
pub use stitcher::StitchStats;
pub use triggers::TriggerRecord;
pub use types::{
    AclScope, AdapterEmitBatch, EventType, NormalizedEvent, RetentionTier, SearchHit,
    SessionSummary,
};

pub fn now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

pub fn sha256_hex(input: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}
