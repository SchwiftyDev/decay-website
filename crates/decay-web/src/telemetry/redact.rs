//! Redaction at the audit sink (A8).
//!
//! Debug impls on credentials already print `<redacted>`, but an audit payload is free-form JSON and a caller can pass a
//! token by mistake. This module scrubs values under a sensitive key before the payload is hashed or stored, so the
//! chain cannot hold a secret even when one is planted. The key match is case-insensitive and includes compound names
//! such as `x-api-key`, because a leak does not respect naming style.
//!
//! @requirements F-16

use serde_json::Value;

/// What a scrubbed value becomes. One spelling everywhere, so a test can assert it.
pub const REDACTED: &str = "<redacted>";

/// Key fragments that mean "do not store this".
const SENSITIVE: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "token",
    "authorization",
    "cookie",
    "credential",
    "api_key",
    "apikey",
    "private_key",
    "recovery",
];

/// Whether a payload key names a secret.
#[must_use]
pub fn sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase().replace(['-', ' '], "_");
    SENSITIVE.iter().any(|fragment| lower.contains(fragment))
}

/// Replace every value under a sensitive key, recursively, in place.
pub fn scrub(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, child) in map.iter_mut() {
                if sensitive_key(key) {
                    *child = Value::String(REDACTED.to_owned());
                } else {
                    scrub(child);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                scrub(item);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a8_a_planted_secret_is_scrubbed_at_any_depth() {
        let mut payload = json!({
            "token": "planted-secret",
            "nested": {"x-api-key": "planted-secret", "outcome": "ok"},
            "list": [{"authorization": "planted-secret"}, "free text"],
            "outcome": "visible",
        });
        scrub(&mut payload);
        let text = payload.to_string();
        assert!(!text.contains("planted-secret"), "{text}");
        assert_eq!(payload["token"], REDACTED);
        assert_eq!(payload["nested"]["x-api-key"], REDACTED);
        assert_eq!(payload["list"][0]["authorization"], REDACTED);
        assert_eq!(payload["outcome"], "visible");
        assert_eq!(
            payload["list"][1], "free text",
            "an unkeyed value is not guessed at"
        );
    }

    #[test]
    fn a8_the_key_match_does_not_care_about_case() {
        assert!(sensitive_key("Authorization"));
        assert!(sensitive_key("SESSION_TOKEN"));
        assert!(!sensitive_key("outcome"));
        assert!(!sensitive_key("count"));
    }
}
