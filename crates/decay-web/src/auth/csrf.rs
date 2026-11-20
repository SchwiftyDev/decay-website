//! Session-bound CSRF tokens.
//!
//! The token is a random nonce, an issue time and a keyed MAC over the nonce,
//! time and session binding. It lives in a `__Host-` cookie and in a hidden form
//! field. A token minted for one session cannot be replayed against another.
//!
//! @requirements F-05

use axum::http::HeaderValue;
use cookie::{Cookie, SameSite};

use crate::crypto::{LocalKey, ct_eq, decode_base64url, encode_base64url, random_bytes};
use crate::error::{Error, Result};

/// CSRF cookie name.
pub const CSRF_COOKIE: &str = "__Host-decay_csrf";
/// Form field name.
pub const CSRF_FIELD: &str = "csrf_token";
/// Request header used by the rare JS island, if one is ever ratified.
pub const CSRF_HEADER: &str = "x-csrf-token";

const NONCE_BYTES: usize = 32;
const MAC_BYTES: usize = 32;
const TOKEN_BYTES: usize = NONCE_BYTES + 8 + MAC_BYTES;

/// Issuer and verifier for CSRF tokens.
#[derive(Debug)]
pub struct CsrfService {
    key: LocalKey,
    ttl_secs: i64,
}

impl CsrfService {
    /// Build a service. The key is web-local, never a platform key.
    #[must_use]
    pub fn new(key: LocalKey, ttl_secs: i64) -> Self {
        Self { key, ttl_secs }
    }

    /// Issue a token bound to a session hash, or `b"anonymous"`.
    pub fn issue(&self, binding: &[u8], now: i64) -> Result<String> {
        let nonce = random_bytes::<NONCE_BYTES>()?;
        let timestamp = now.to_be_bytes();
        let mac = self.key.keyed_hash(&[&nonce, &timestamp, binding]);
        let mut token = Vec::with_capacity(TOKEN_BYTES);
        token.extend_from_slice(&nonce);
        token.extend_from_slice(&timestamp);
        token.extend_from_slice(&mac);
        Ok(encode_base64url(&token))
    }

    /// Verify a token, its age and its session binding.
    #[must_use]
    pub fn verify(&self, token: &str, binding: &[u8], now: i64) -> bool {
        let Ok(bytes) = decode_base64url(token) else {
            return false;
        };
        if bytes.len() != TOKEN_BYTES {
            return false;
        }
        let (nonce, rest) = bytes.split_at(NONCE_BYTES);
        let (timestamp, mac) = rest.split_at(8);
        let Ok(timestamp_bytes) = <[u8; 8]>::try_from(timestamp) else {
            return false;
        };
        let issued_at = i64::from_be_bytes(timestamp_bytes);
        let age = now.saturating_sub(issued_at);
        if age < -60 || age >= self.ttl_secs {
            return false;
        }
        let expected = self.key.keyed_hash(&[nonce, timestamp, binding]);
        ct_eq(&expected, mac)
    }

    /// Cookie bound to the token.
    pub fn cookie(&self, token: &str) -> Result<HeaderValue> {
        let cookie = Cookie::build((CSRF_COOKIE, token))
            .path("/")
            .secure(true)
            .http_only(true)
            .same_site(SameSite::Lax)
            .max_age(cookie::time::Duration::seconds(self.ttl_secs))
            .build();
        HeaderValue::from_str(&cookie.to_string())
            .map_err(|error| Error::Config(format!("invalid CSRF cookie: {error}")))
    }

    /// Header that clears the cookie.
    pub fn clear_cookie(&self) -> Result<HeaderValue> {
        let cookie = Cookie::build((CSRF_COOKIE, ""))
            .path("/")
            .secure(true)
            .http_only(true)
            .same_site(SameSite::Lax)
            .max_age(cookie::time::Duration::ZERO)
            .build();
        HeaderValue::from_str(&cookie.to_string())
            .map_err(|error| Error::Config(format!("invalid CSRF cookie: {error}")))
    }

    /// Token lifetime.
    #[must_use]
    pub const fn ttl_secs(&self) -> i64 {
        self.ttl_secs
    }
}

/// Read the CSRF token from a raw `Cookie` header.
#[must_use]
pub fn token_from_cookie_header(header: &str) -> Option<String> {
    header.split(';').find_map(|pair| {
        let (name, value) = pair.trim().split_once('=')?;
        if name == CSRF_COOKIE && !value.is_empty() {
            Some(value.to_owned())
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service() -> CsrfService {
        CsrfService::new(LocalKey::parse_encoded(&"A".repeat(43)).unwrap(), 3_600)
    }

    #[test]
    fn f05_csrf_rejects_missing_and_foreign_tokens() {
        let service = service();
        let session_a = [1_u8; 32];
        let session_b = [2_u8; 32];
        let token = service.issue(&session_a, 1_000).unwrap();
        assert!(service.verify(&token, &session_a, 1_010));
        assert!(!service.verify(&token, &session_b, 1_010));
        assert!(!service.verify("not-a-token", &session_a, 1_010));
        assert!(!service.verify(&token, &session_a, 5_000));
        assert!(!service.verify(&token, &session_a, 900));
    }

    #[test]
    fn cookie_is_host_prefixed() {
        let service = service();
        let token = service.issue(b"anonymous", 1_000).unwrap();
        let header = service.cookie(&token).unwrap();
        let value = header.to_str().unwrap();
        assert!(value.starts_with("__Host-decay_csrf="));
        assert!(value.contains("Secure"));
        assert!(value.contains("HttpOnly"));
        assert_eq!(
            token_from_cookie_header(value).as_deref(),
            Some(token.as_str())
        );
    }
}
