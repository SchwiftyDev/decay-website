//! Outbound token brokering.
//!
//! The web tier never holds a join-token, notary or build-signing key. It can
//! ask an external directory for a short-lived token; it cannot mint one. This
//! module intentionally contains no key type, no key parser and no signing
//! operation.
//!
//! @requirements F-22

use std::fmt;

use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};
use thiserror::Error;

use crate::ids::{ExperienceId, Pseudonym};

/// A request for a short-lived token. Sent outbound; never trusted inbound.
#[derive(Clone, Debug)]
pub struct TokenRequest {
    /// Experience the token can launch.
    pub experience: ExperienceId,
    /// Public requester pseudonym.
    pub requested_by: Pseudonym,
    /// Correlation nonce minted on this side.
    pub nonce: String,
}

/// A token returned by the directory.
#[derive(Clone)]
pub struct DirectoryToken {
    /// Opaque, short-lived token.
    value: SecretString,
    /// Unix seconds expiry.
    expires_at: i64,
}

impl DirectoryToken {
    /// Wrap a response. Only the broker client should call this.
    pub fn new(value: String, expires_at: i64) -> Self {
        Self {
            value: SecretString::from(value),
            expires_at,
        }
    }

    /// Expose the value only when relaying it over TLS.
    #[must_use]
    pub fn expose(&self) -> &str {
        self.value.expose_secret()
    }

    /// Expiry.
    #[must_use]
    pub const fn expires_at(&self) -> i64 {
        self.expires_at
    }
}

impl fmt::Debug for DirectoryToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DirectoryToken")
            .field("value", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// Broker failure.
#[derive(Debug, Error)]
pub enum TokenBrokerError {
    /// Directory unreachable.
    #[error("token directory unavailable")]
    Unavailable,
    /// Request rejected.
    #[error("token request rejected")]
    Rejected,
}

/// Outbound seam. Implementations must not log the response token.
#[async_trait]
pub trait DirectoryTokenClient: Send + Sync + fmt::Debug {
    /// Ask the directory for a token. There is no mint method by design.
    async fn request_token(
        &self,
        request: TokenRequest,
    ) -> Result<DirectoryToken, TokenBrokerError>;
}

/// Fail-closed broker used when the directory is not configured.
#[derive(Clone, Copy, Debug, Default)]
pub struct UnavailableDirectory;

#[async_trait]
impl DirectoryTokenClient for UnavailableDirectory {
    async fn request_token(
        &self,
        _request: TokenRequest,
    ) -> Result<DirectoryToken, TokenBrokerError> {
        Err(TokenBrokerError::Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use uuid::Uuid;

    use super::*;

    #[derive(Debug, Default)]
    struct RecordingBroker {
        seen: Mutex<Vec<TokenRequest>>,
    }

    #[async_trait]
    impl DirectoryTokenClient for RecordingBroker {
        async fn request_token(
            &self,
            request: TokenRequest,
        ) -> Result<DirectoryToken, TokenBrokerError> {
            self.seen.lock().unwrap().push(request);
            Ok(DirectoryToken::new("short-lived".to_owned(), 2_000))
        }
    }

    #[tokio::test]
    async fn f22_token_requests_are_outbound_only() {
        let broker = RecordingBroker::default();
        let request = TokenRequest {
            experience: ExperienceId::new(Uuid::nil()),
            requested_by: Pseudonym::parse("decay_fan").unwrap(),
            nonce: "n".repeat(32),
        };
        let token = broker.request_token(request).await.unwrap();
        assert_eq!(token.expose(), "short-lived");
        assert!(!format!("{token:?}").contains("short-lived"));
        assert_eq!(broker.seen.lock().unwrap().len(), 1);
        assert!(
            UnavailableDirectory
                .request_token(TokenRequest {
                    experience: ExperienceId::new(Uuid::nil()),
                    requested_by: Pseudonym::parse("decay_fan").unwrap(),
                    nonce: "n".repeat(32),
                })
                .await
                .is_err()
        );
    }
}
