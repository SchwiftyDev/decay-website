//! Password policy and breach checking.
//!
//! Passkeys are primary. Passwords exist only where a passkey is impossible,
//! including child accounts. The KDF lives in [`crate::crypto`]; this module
//! owns policy and the fail-closed breach-check seam.
//!
//! @requirements F-12

use async_trait::async_trait;

use crate::crypto::{hash_password, verify_password};
use crate::error::{Error, Result};

/// Password rules.
#[derive(Clone, Copy, Debug)]
pub struct PasswordPolicy {
    /// Minimum Unicode scalar count.
    pub min_chars: usize,
    /// Maximum bytes accepted before hashing.
    pub max_bytes: usize,
}

impl Default for PasswordPolicy {
    fn default() -> Self {
        Self {
            min_chars: 12,
            max_bytes: 128,
        }
    }
}

impl PasswordPolicy {
    /// Validate a candidate without touching a store.
    pub fn validate(&self, password: &str) -> Result<()> {
        let chars = password.chars().count();
        if chars < self.min_chars {
            return Err(Error::Parse(format!(
                "password must be at least {} characters",
                self.min_chars
            )));
        }
        if password.len() > self.max_bytes {
            return Err(Error::Parse(
                "password is longer than the accepted maximum".to_owned(),
            ));
        }
        if password
            .chars()
            .any(|character| character.is_control() || character == '\u{7f}')
        {
            return Err(Error::Parse(
                "password must not contain control characters".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Result of a breached-password lookup.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BreachStatus {
    /// Not present in the checked corpus.
    Safe,
    /// Present; the password must be rejected.
    Breached,
    /// The checker could not answer. Callers fail closed.
    Unavailable,
}

/// Breach-check seam. Implementations must not send the password in clear.
#[async_trait]
pub trait BreachChecker: Send + Sync + std::fmt::Debug {
    /// Check a candidate.
    async fn check(&self, password: &str) -> BreachStatus;
}

/// Development checker. Never use in production; named to make that obvious.
#[derive(Debug, Default)]
pub struct AllowAllBreachChecker;

#[async_trait]
impl BreachChecker for AllowAllBreachChecker {
    async fn check(&self, _password: &str) -> BreachStatus {
        BreachStatus::Safe
    }
}

/// Checker used when no provider is configured. Fails closed.
#[derive(Debug, Default)]
pub struct UnavailableBreachChecker;

#[async_trait]
impl BreachChecker for UnavailableBreachChecker {
    async fn check(&self, _password: &str) -> BreachStatus {
        BreachStatus::Unavailable
    }
}

/// Validate, check and hash a new password.
pub async fn create_password<C: BreachChecker>(
    policy: &PasswordPolicy,
    checker: &C,
    password: &str,
) -> Result<String> {
    policy.validate(password)?;
    match checker.check(password).await {
        BreachStatus::Safe => hash_password(password),
        BreachStatus::Breached => Err(Error::Parse(
            "that password appears in a breach corpus; choose another".to_owned(),
        )),
        BreachStatus::Unavailable => Err(Error::NotConfigured("breach checker")),
    }
}

/// Verify an existing password after policy checks.
pub fn check_password(policy: &PasswordPolicy, password: &str, encoded: &str) -> bool {
    policy.validate(password).is_ok() && verify_password(password, encoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f12_password_policy_rejects_short() {
        let policy = PasswordPolicy::default();
        assert!(policy.validate("short").is_err());
        assert!(policy.validate("correct horse battery staple").is_ok());
        assert!(policy.validate("has\u{0}control").is_err());
        assert!(policy.validate(&"x".repeat(129)).is_err());
    }

    #[tokio::test]
    async fn f12_breach_checker_fails_closed() {
        let policy = PasswordPolicy::default();
        let error = create_password(
            &policy,
            &UnavailableBreachChecker,
            "correct horse battery staple",
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("breach checker"));
    }
}
