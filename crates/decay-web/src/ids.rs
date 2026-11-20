//! Typed identifiers and boundary validation.
//!
//! Every identifier that comes from the network is parsed once, here, into a
//! type that cannot be confused with another. Raw strings do not travel deeper
//! than the handler boundary.
//!
//! @requirements F-01, F-06, F-10

use std::fmt;

use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

use crate::error::{AppError, Error, Result};

/// A validated correlation identifier attached to every request.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct RequestId(String);

impl RequestId {
    /// Accept an inbound identifier only if it is short, visible ASCII.
    pub fn parse(value: &str) -> Result<Self> {
        let value = value.trim();
        if !(8..=64).contains(&value.len())
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        {
            return Err(Error::Parse("invalid request id".to_owned()));
        }
        Ok(Self(value.to_owned()))
    }

    /// Generate a new identifier.
    #[must_use]
    pub fn generate() -> Self {
        Self(Uuid::new_v4().to_string())
    }

    /// Borrow the identifier.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RequestId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// A public handle for a creator or player. Never the account record.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Pseudonym(String);

impl Pseudonym {
    /// Normalize and validate a public handle.
    pub fn parse(value: &str) -> Result<Self> {
        let normalized: String = value.trim().nfkc().collect();
        let length = normalized.chars().count();
        if !(3..=32).contains(&length) {
            return Err(Error::Parse(
                "pseudonym must be 3 to 32 characters".to_owned(),
            ));
        }
        if !normalized
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-'))
        {
            return Err(Error::Parse(
                "pseudonym may contain only ASCII letters, digits, '_' and '-'".to_owned(),
            ));
        }
        Ok(Self(normalized))
    }

    /// Borrow the handle.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Pseudonym {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// A client-supplied idempotency key for a state-changing command.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct IdempotencyKey(String);

impl IdempotencyKey {
    /// Parse a key. Too-short or high-entropy-free keys are rejected.
    pub fn parse(value: &str) -> Result<Self> {
        let value = value.trim();
        if !(16..=128).contains(&value.len()) {
            return Err(Error::Parse(
                "idempotency key must be 16 to 128 characters".to_owned(),
            ));
        }
        if !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-'))
        {
            return Err(Error::Parse(
                "idempotency key contains an unsupported character".to_owned(),
            ));
        }
        let mut bytes = value.bytes();
        let first = bytes.next();
        if bytes.all(|byte| Some(byte) == first) {
            return Err(Error::Parse(
                "idempotency key must not be a single repeated character".to_owned(),
            ));
        }
        Ok(Self(value.to_owned()))
    }

    /// Borrow the key for storage and transport.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Internal account identity. It never appears in a template or a JSON view.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct AccountId(Uuid);

impl AccountId {
    /// Wrap a database identity.
    #[must_use]
    pub const fn new(value: Uuid) -> Self {
        Self(value)
    }

    /// Inner value for database binding only.
    #[must_use]
    pub const fn into_inner(self) -> Uuid {
        self.0
    }
}

/// A published experience identity.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct ExperienceId(Uuid);

impl ExperienceId {
    /// Wrap an experience identity.
    #[must_use]
    pub const fn new(value: Uuid) -> Self {
        Self(value)
    }

    /// Inner value for the platform wire format.
    #[must_use]
    pub const fn into_inner(self) -> Uuid {
        self.0
    }
}

/// A content record identity.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct ContentId(Uuid);

impl ContentId {
    /// Wrap a content identity.
    #[must_use]
    pub const fn new(value: Uuid) -> Self {
        Self(value)
    }

    /// Inner value for database binding only.
    #[must_use]
    pub const fn into_inner(self) -> Uuid {
        self.0
    }
}

/// Convert a parse error into a client-safe bad request.
pub fn bad_request<T>(result: Result<T>) -> std::result::Result<T, AppError> {
    result.map_err(|_| AppError::BadRequest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f01_pseudonyms_normalize_and_validate() {
        let parsed = Pseudonym::parse("  Ｄecay_-an  ").unwrap();
        assert_eq!(parsed.as_str(), "Decay_-an");
        assert!(Pseudonym::parse("ab").is_err());
        assert!(Pseudonym::parse("bad name").is_err());
        assert!(Pseudonym::parse("run\u{202e}away").is_err());
    }

    #[test]
    fn f10_idempotency_keys_are_typed() {
        let key = IdempotencyKey::parse("cmd_01JABCDE-0123456789").unwrap();
        assert_eq!(key.as_str(), "cmd_01JABCDE-0123456789");
        assert!(IdempotencyKey::parse("short").is_err());
        assert!(IdempotencyKey::parse("aaaaaaaaaaaaaaaaaaaa").is_err());
        assert!(IdempotencyKey::parse("cmd key with spaces!!").is_err());
    }

    #[test]
    fn request_ids_reject_control_characters() {
        assert!(RequestId::parse("abc").is_err());
        assert!(RequestId::parse("valid-request-id").is_ok());
        assert!(RequestId::parse("bad\nrequest").is_err());
        assert!(!RequestId::generate().as_str().is_empty());
    }
}
