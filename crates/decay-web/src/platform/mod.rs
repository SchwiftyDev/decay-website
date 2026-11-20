//! Platform Data Actor client seam.
//!
//! The website reads balances and player state as views and sends commands with
//! mandatory idempotency keys. It never owns a ledger and never computes a
//! balance. Every call takes an [`Authorized`] token, so the web-side
//! authorization decision cannot be skipped at this seam.
//!
//! @requirements F-11, F-22

pub mod tokens;
pub mod types;

use async_trait::async_trait;
use thiserror::Error;

use crate::auth::authz::{
    Authorized, ExecutePlatformCommand, PayoutView, PlatformSubject, ViewPayout,
};
use crate::error::AppError;

pub use types::{
    BalanceView, CommandReceipt, CommandRequest, Currency, PlatformCommand, PlatformHealth,
};

/// Actor failures. The website maps these to fail-closed responses.
#[derive(Debug, Error)]
pub enum PlatformError {
    /// The Actor cannot be reached.
    #[error("platform data actor unavailable")]
    Unavailable,
    /// The Actor rejected the command after validation.
    #[error("platform command rejected")]
    Rejected,
    /// The requested view does not exist.
    #[error("platform view not found")]
    NotFound,
    /// The response violated the wire contract.
    #[error("platform response invalid: {0}")]
    Invalid(String),
}

impl From<PlatformError> for AppError {
    fn from(error: PlatformError) -> Self {
        match error {
            PlatformError::NotFound => Self::NotFound,
            PlatformError::Rejected | PlatformError::Invalid(_) => {
                tracing::warn!(error = %error, "platform command rejected");
                Self::BadRequest
            }
            PlatformError::Unavailable => {
                tracing::error!(error = %error, "platform unavailable");
                Self::Unavailable
            }
        }
    }
}

/// The only interface the website has to money and player state.
#[async_trait]
pub trait PlatformDataActor: Send + Sync + std::fmt::Debug {
    /// Health probe used by readiness and degradation.
    async fn health(&self) -> PlatformHealth;

    /// Read a balance view for an authorized payout subject.
    async fn read_balance(
        &self,
        authorization: &Authorized<ViewPayout, PayoutView>,
    ) -> Result<Option<BalanceView>, PlatformError>;

    /// Execute a command exactly once per idempotency key.
    async fn execute(
        &self,
        authorization: &Authorized<ExecutePlatformCommand, PlatformSubject>,
        request: CommandRequest,
    ) -> Result<CommandReceipt, PlatformError>;
}

/// Fail-closed client used when no Actor is configured.
#[derive(Clone, Copy, Debug, Default)]
pub struct UnavailablePlatform;

#[async_trait]
impl PlatformDataActor for UnavailablePlatform {
    async fn health(&self) -> PlatformHealth {
        PlatformHealth {
            reachable: false,
            ledger_available: false,
        }
    }

    async fn read_balance(
        &self,
        _authorization: &Authorized<ViewPayout, PayoutView>,
    ) -> Result<Option<BalanceView>, PlatformError> {
        Err(PlatformError::Unavailable)
    }

    async fn execute(
        &self,
        _authorization: &Authorized<ExecutePlatformCommand, PlatformSubject>,
        _request: CommandRequest,
    ) -> Result<CommandReceipt, PlatformError> {
        Err(PlatformError::Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use uuid::Uuid;

    use super::*;
    use crate::auth::authz::{Action, Authorizer, Decision, Policy, Principal, Resource, Role};
    use crate::ids::{IdempotencyKey, Pseudonym};

    #[derive(Debug)]
    struct AllowAll;

    impl Policy for AllowAll {
        fn decide(
            &self,
            _principal: &Principal,
            _action: &'static str,
            _resource: &dyn Resource,
        ) -> Decision {
            Decision::Allow
        }
    }

    fn fixtures() -> (
        Authorized<ViewPayout, PayoutView>,
        Authorized<ExecutePlatformCommand, PlatformSubject>,
        CommandRequest,
    ) {
        let principal = Principal::new(
            Pseudonym::parse("decay_fan").unwrap(),
            [Role::Player],
            false,
        );
        let authorizer = Authorizer::new(Arc::new(AllowAll));
        let payout = authorizer
            .authorize::<ViewPayout, _>(
                &principal,
                PayoutView {
                    subject: Pseudonym::parse("creator_one").unwrap(),
                },
            )
            .unwrap();
        let subject = authorizer
            .authorize::<ExecutePlatformCommand, _>(
                &principal,
                PlatformSubject {
                    subject: Pseudonym::parse("creator_one").unwrap(),
                },
            )
            .unwrap();
        let request = CommandRequest {
            command: PlatformCommand::new("noop", serde_json::json!({})),
            idempotency_key: IdempotencyKey::parse("cmd_01JABCDEF0123456789").unwrap(),
        };
        (payout, subject, request)
    }

    #[tokio::test]
    async fn f11_unavailable_platform_is_reported_not_faked() {
        let (payout, subject, request) = fixtures();
        let actor = UnavailablePlatform;
        assert!(!actor.health().await.reachable);
        assert!(matches!(
            actor.read_balance(&payout).await,
            Err(PlatformError::Unavailable)
        ));
        assert!(matches!(
            actor.execute(&subject, request).await,
            Err(PlatformError::Unavailable)
        ));
    }

    #[tokio::test]
    async fn f11_commands_require_idempotency_key() {
        let (_payout, _subject, request) = fixtures();
        assert_eq!(request.idempotency_key.as_str(), "cmd_01JABCDEF0123456789");
        assert_eq!(ViewPayout::NAME, "payout.view");
        assert_eq!(ExecutePlatformCommand::NAME, "platform.command");
        assert_eq!(
            PlatformCommand::new("noop", serde_json::json!({"id": Uuid::nil()})).kind,
            "noop"
        );
    }
}
