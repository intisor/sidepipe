use regex::{Captures, Regex};
use serde_json::Value;
use std::collections::HashMap;

/// Deterministic pre-ingestion scrubber per `contracts/scrub-and-noise.spec.md`.
/// Never panics and always runs in memory before any SQLite write.
pub struct Scrubber {
    api_key_re: Regex,
    aws_key_re: Regex,
    jwt_re: Regex,
    auth_header_re: Regex,
    env_secret_re: Regex,
    otp_re: Regex,
    card_candidate_re: Regex,
    token_re: Regex,
}

impl Default for Scrubber {
    fn default() -> Self {
        Self::new()
    }
}

impl Scrubber {
    pub fn new() -> Self {
        Self {
            api_key_re: Regex::new(
                r"\b(?:sk-[A-Za-z0-9_-]{20,}|AIza[0-9A-Za-z\-_]{35}|gh[pousr]_[A-Za-z0-9]{36,})\b",
            )
            .expect("valid api_key_re"),
            aws_key_re: Regex::new(r"\bAKIA[0-9A-Z]{16}\b").expect("valid aws_key_re"),
            jwt_re: Regex::new(
                r"\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b",
            )
            .expect("valid jwt_re"),
            auth_header_re: Regex::new(
                r#"(?i)(authorization|bearer)\s*[:=]\s*['"]?[A-Za-z0-9._\-]{16,}"#,
            )
            .expect("valid auth_header_re"),
            env_secret_re: Regex::new(
                r#"(?i)\b(password|passwd|secret|api_key|access_key|access_token|client_secret|token|private_key|sig)\s*[:=]\s*['"]?[^\s'&"]{8,}"#,
            )
            .expect("valid env_secret_re"),
            otp_re: Regex::new(
                r"(?i)\b(?:otp|passcode|verification(?:\s+code)?|pin(?:\s+code)?|one[- ]time(?:\s+code)?)\b[^0-9]{0,16}\b\d{4,8}\b",
            )
            .expect("valid otp_re"),
            card_candidate_re: Regex::new(r"\b(?:\d[ -]*?){13,19}\b")
                .expect("valid card_candidate_re"),
            token_re: Regex::new(r"\S{32,}").expect("valid token_re"),
        }
    }

    /// Scrubs a string and returns `(sanitized, redaction_count)`.
    pub fn scrub_text(&self, input: &str) -> (String, usize) {
        if input.is_empty() {
            return (String::new(), 0);
        }

        let mut count = 0usize;
        let mut s = input.to_string();

        s = replace_and_count(&self.jwt_re, &s, "[REDACTED_JWT]", &mut count);
        s = replace_and_count(&self.api_key_re, &s, "[REDACTED_API_KEY]", &mut count);
        s = replace_and_count(&self.aws_key_re, &s, "[REDACTED_AWS_KEY]", &mut count);
        s = replace_and_count(&self.auth_header_re, &s, "[REDACTED_AUTH]", &mut count);

        let env_replaced = self.env_secret_re.replace_all(&s, |caps: &Captures| {
            count += 1;
            format!("{}=[REDACTED_SECRET]", &caps[1])
        });
        s = env_replaced.into_owned();

        s = replace_and_count(&self.otp_re, &s, "[REDACTED_OTP]", &mut count);

        let card_replaced = self.card_candidate_re.replace_all(&s, |caps: &Captures| {
            let m = caps.get(0).unwrap();
            let candidate = m.as_str();
            // Skip international phone numbers prefixed with '+' (e.g. +234...) that happen to pass Luhn.
            let is_phone_prefixed = s[..m.start()].ends_with('+');
            if !is_phone_prefixed && passes_luhn(candidate) {
                count += 1;
                "[REDACTED_CARD]".to_string()
            } else {
                candidate.to_string()
            }
        });
        s = card_replaced.into_owned();

        let entropy_replaced = self.token_re.replace_all(&s, |caps: &Captures| {
            let tok = &caps[0];
            if is_exempt_token(tok) {
                return tok.to_string();
            }
            if shannon_entropy(tok) >= 4.5 {
                count += 1;
                "[REDACTED_HIGH_ENTROPY]".to_string()
            } else {
                tok.to_string()
            }
        });
        s = entropy_replaced.into_owned();

        (s, count)
    }

    /// Recursively scrubs string values in JSON payloads while skipping hash fields.
    pub fn scrub_json(&self, value: &Value) -> (Value, usize) {
        let mut total = 0usize;
        let out = self.scrub_json_inner(value, None, &mut total);
        (out, total)
    }

    fn scrub_json_inner(&self, value: &Value, key: Option<&str>, total: &mut usize) -> Value {
        if let Some(k) = key {
            if matches!(k, "sha256" | "commit_hash" | "dedup_key") {
                return value.clone();
            }
        }
        match value {
            Value::String(s) => {
                let (clean, c) = self.scrub_text(s);
                *total += c;
                Value::String(clean)
            }
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|item| self.scrub_json_inner(item, None, total))
                    .collect(),
            ),
            Value::Object(map) => {
                let mut new_map = serde_json::Map::with_capacity(map.len());
                for (k, v) in map {
                    new_map.insert(k.clone(), self.scrub_json_inner(v, Some(k), total));
                }
                Value::Object(new_map)
            }
            other => other.clone(),
        }
    }
}

fn replace_and_count(re: &Regex, input: &str, replacement: &str, count: &mut usize) -> String {
    re.replace_all(input, |_: &Captures| {
        *count += 1;
        replacement.to_string()
    })
    .into_owned()
}

fn is_exempt_token(tok: &str) -> bool {
    let lower = tok.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("[redacted_")
        || tok.contains('\\')
        || tok.contains('/')
    {
        return true;
    }
    // Plain lowercase/hex hashes of 40 or 64 chars are often git SHAs / sha256s.
    if (tok.len() == 40 || tok.len() == 64) && tok.bytes().all(|b| b.is_ascii_hexdigit()) {
        return true;
    }
    false
}

pub fn shannon_entropy(s: &str) -> f64 {
    if s.is_empty() {
        return 0.0;
    }
    let mut freq: HashMap<char, usize> = HashMap::new();
    let mut len = 0usize;
    for ch in s.chars() {
        *freq.entry(ch).or_insert(0) += 1;
        len += 1;
    }
    let len_f = len as f64;
    freq.values().fold(0.0, |acc, &c| {
        let p = c as f64 / len_f;
        acc - p * p.log2()
    })
}

pub fn passes_luhn(raw: &str) -> bool {
    let digits: Vec<u32> = raw.chars().filter_map(|c| c.to_digit(10)).collect();
    if digits.len() < 13 || digits.len() > 19 {
        return false;
    }
    let mut sum = 0u32;
    let mut double = false;
    for &d in digits.iter().rev() {
        let val = if double {
            let x = d * 2;
            if x > 9 {
                x - 9
            } else {
                x
            }
        } else {
            d
        };
        sum += val;
        double = !double;
    }
    sum % 10 == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_secrets_and_otps() {
        let scrubber = Scrubber::new();
        let (out, count) = scrubber
            .scrub_text("Using key sk-abcdefghijklmnopqrstuvwxyz12345 and OTP code is 482910");
        assert!(out.contains("[REDACTED_API_KEY]"), "got: {out}");
        assert!(out.contains("[REDACTED_OTP]"), "got: {out}");
        assert!(!out.contains("482910"));
        assert!(count >= 2);
    }

    #[test]
    fn redacts_jwt_and_env_secret() {
        let scrubber = Scrubber::new();
        let (out, count) = scrubber.scrub_text(
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c password=supersecretvalue",
        );
        assert!(out.contains("[REDACTED_JWT]"), "got: {out}");
        assert!(out.contains("password=[REDACTED_SECRET]"), "got: {out}");
        assert!(count >= 2);
    }

    #[test]
    fn leaves_normal_text_and_git_sha_untouched() {
        let scrubber = Scrubber::new();
        let sample = "commit 20ddd01716abcdef0123456789abcdef01234567 fixing sqlite wal locks error code 4001";
        let (out, count) = scrubber.scrub_text(sample);
        assert_eq!(out, sample);
        assert_eq!(count, 0);
    }

    #[test]
    fn redacts_url_access_token_param() {
        let scrubber = Scrubber::new();
        let (out, count) = scrubber
            .scrub_text("https://api.example.com/v1?access_token=my_super_secret_12345&page=1");
        assert!(out.contains("access_token=[REDACTED_SECRET]"), "got: {out}");
        assert!(!out.contains("my_super_secret_12345"));
        assert!(count >= 1);
    }

    #[test]
    fn ignores_international_phone_numbers_for_luhn_card_check() {
        let scrubber = Scrubber::new();
        // 13-digit phone-like sequence that passes Luhn checksum.
        let sample = "Reply from +2348031234565 confirmed";
        let (out, count) = scrubber.scrub_text(sample);
        assert_eq!(out, sample);
        assert_eq!(count, 0);
    }
}
