//! Wire types for the Platform Data Actor.
//!
//! @requirements F-11

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ids::IdempotencyKey;

/// ISO-4217-style currency code, validated at the boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Currency([u8; 3]);

impl Currency {
    /// Parse three uppercase ASCII letters.
    pub fn parse(value: &str) -> Result<Self, String> {
        let bytes = value.as_bytes();
        if bytes.len() != 3 || !bytes.iter().all(u8::is_ascii_uppercase) {
            return Err("currency must be three uppercase ASCII letters".to_owned());
        }
        Ok(Self([bytes[0], bytes[1], bytes[2]]))
    }

    /// Wire representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or("XXX")
    }
}

impl TryFrom<String> for Currency {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<Currency> for String {
    fn from(value: Currency) -> Self {
        value.as_str().to_owned()
    }
}

/// A read-only balance snapshot. The web never computes a balance and never
/// stores one; it renders this answer verbatim.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
pub struct BalanceView {
    amount_minor: i64,
    currency: Currency,
    as_of_unix: i64,
}

impl BalanceView {
    /// Build a view. Only the Actor client should call this.
    #[must_use]
    pub const fn new(amount_minor: i64, currency: Currency, as_of_unix: i64) -> Self {
        Self {
            amount_minor,
            currency,
            as_of_unix,
        }
    }

    /// Minor units (for example cents).
    #[must_use]
    pub const fn amount_minor(&self) -> i64 {
        self.amount_minor
    }

    /// Currency.
    #[must_use]
    pub const fn currency(&self) -> Currency {
        self.currency
    }

    /// When the Actor answered.
    #[must_use]
    pub const fn as_of_unix(&self) -> i64 {
        self.as_of_unix
    }
}

/// A typed command envelope. The Actor owns the meaning and the validation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PlatformCommand {
    /// Stable command name.
    pub kind: String,
    /// Opaque, bounded payload.
    pub payload: serde_json::Value,
}

impl PlatformCommand {
    /// Construct a command. The name is intentionally explicit; product
    /// commands must be added to a reviewed enum before launch.
    #[must_use]
    pub fn new(kind: impl Into<String>, payload: serde_json::Value) -> Self {
        Self {
            kind: kind.into(),
            payload,
        }
    }
}

/// Receipt returned by the Actor for an accepted command.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
pub struct CommandReceipt {
    /// Actor-side operation identifier.
    pub operation_id: Uuid,
    /// Unix seconds when accepted.
    pub accepted_at: i64,
}

/// Actor health surface.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlatformHealth {
    /// Actor is reachable.
    pub reachable: bool,
    /// Ledger is readable.
    pub ledger_available: bool,
}

/// A request to execute a command, carrying its idempotency key.
#[derive(Clone, Debug)]
pub struct CommandRequest {
    /// The command.
    pub command: PlatformCommand,
    /// Mandatory key. There is deliberately no constructor without one.
    pub idempotency_key: IdempotencyKey,
}
