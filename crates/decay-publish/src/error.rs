//! One error type for the worker, because every caller is either an operator reading a log or the origin reading a
//! status code, and both need the sentence rather than a chain.

use std::fmt;

/// What the worker can refuse or fail at.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The configuration is missing or nonsense.
    #[error("configuration: {0}")]
    Config(String),
    /// The object store answered something other than success.
    #[error("object store: {method} {key} -> HTTP {status}{}", .detail.as_ref().map(|text| format!(": {text}")).unwrap_or_default())]
    Store {
        /// HTTP method.
        method: &'static str,
        /// Object key.
        key: String,
        /// Status code.
        status: u16,
        /// Body text, truncated.
        detail: Option<String>,
    },
    /// The transport to the object store failed.
    #[error("object store transport: {0}")]
    Transport(String),
    /// A hash or a length arrived malformed.
    #[error("request: {0}")]
    Request(String),
}

impl Error {
    /// The status the origin should answer when this error reaches it.
    #[must_use]
    pub fn status(&self) -> u16 {
        match self {
            Self::Config(_) | Self::Transport(_) => 503,
            Self::Store { status, .. } => *status,
            Self::Request(_) => 400,
        }
    }
}

/// The crate's result.
pub type Result<T> = std::result::Result<T, Error>;

/// A refusal the caller must be told about *before* bytes are accepted, with the number in the sentence.
#[derive(Debug, Clone)]
pub struct Refusal {
    /// Stable machine-readable code: `too-large`, `hash-mismatch`, `bad-hash`.
    pub code: &'static str,
    /// The status to answer.
    pub status: u16,
    /// The sentence a person reads; it carries the number when there is one.
    pub sentence: String,
}

impl Refusal {
    /// A body longer than the reservation allows.
    #[must_use]
    pub fn too_large(length: u64, allowed: u64) -> Self {
        Self {
            code: "too-large",
            status: 413,
            sentence: format!("max-bytes={allowed} (the body declares {length})"),
        }
    }

    /// The bytes are not the ones the name promises.
    #[must_use]
    pub fn hash_mismatch(expected: &str, actual: &str) -> Self {
        Self {
            code: "hash-mismatch",
            status: 422,
            sentence: format!("expected {expected}, received {actual}"),
        }
    }

    /// The name is not a SHA-256.
    #[must_use]
    pub fn bad_hash(value: &str) -> Self {
        Self {
            code: "bad-hash",
            status: 400,
            sentence: format!("{value} is not a lowercase hex sha256"),
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.sentence)
    }
}
