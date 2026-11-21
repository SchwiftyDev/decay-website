//! Publish tickets (A7): the start of an upload, bound to one account and one experience.
//!
//! The ticket is a web-local MAC, never a platform signing key. It names the account, the experience, the byte ceiling
//! and an expiry; the reservation endpoint verifies it before touching the ledger, and the stamp means a captured ticket
//! cannot be re-pointed at another experience or extended. The ticket authorises the start, not the bytes: the publish
//! worker still enforces the cap and the hash while it streams.
//!
//! @requirements F-09, F-23

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::crypto::{LocalKey, ct_eq, decode_base64url, decode_hex, encode_base64url, hex_lower};

/// How long one ticket authorises a start.
pub const TICKET_TTL_SECS: i64 = 600;
/// Most slots one reservation may ask for.
pub const MAX_SLOTS: usize = 512;
/// The platform storage ceiling a reservation is checked against: 80% of the 10 GB line.
pub const PLATFORM_STORAGE_CAP: i64 = 8 * 1024 * 1_048_576;

/// What a ticket says.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Ticket {
    /// The account the upload belongs to.
    pub account: Uuid,
    /// The experience it may write.
    pub experience: Uuid,
    /// Total bytes this ticket starts.
    pub max_bytes: i64,
    /// Unique ticket identity.
    pub jti: Uuid,
    /// Unix seconds after which it is refused.
    pub exp: i64,
}

/// Mints and verifies publish tickets.
#[derive(Clone)]
pub struct TicketSigner {
    key: LocalKey,
}

impl TicketSigner {
    /// Bind a signer.
    #[must_use]
    pub fn new(key: LocalKey) -> Self {
        Self { key }
    }

    /// Mint a ticket for one account and experience, returning the opaque value and the claims.
    #[must_use]
    pub fn mint(
        &self,
        account: Uuid,
        experience: Uuid,
        max_bytes: i64,
        now: i64,
    ) -> (String, Ticket) {
        let ticket = Ticket {
            account,
            experience,
            max_bytes,
            jti: Uuid::new_v4(),
            exp: now.saturating_add(TICKET_TTL_SECS),
        };
        let payload = serde_json::to_vec(&ticket).unwrap_or_default();
        let encoded = encode_base64url(&payload);
        let signature = hex_lower(
            &self
                .key
                .keyed_hash(&[b"publish-ticket", encoded.as_bytes()]),
        );
        (format!("v1.{encoded}.{signature}"), ticket)
    }

    /// Verify a presented ticket and its expiry.
    #[must_use]
    pub fn open(&self, value: &str, now: i64) -> Option<Ticket> {
        let mut parts = value.split('.');
        if parts.next()? != "v1" {
            return None;
        }
        let encoded = parts.next()?;
        let signature = parts.next()?;
        if parts.next().is_some() {
            return None;
        }
        let given = decode_hex::<32>(signature).ok()?;
        let expected = self
            .key
            .keyed_hash(&[b"publish-ticket", encoded.as_bytes()]);
        if !ct_eq(&given, &expected) {
            return None;
        }
        let payload = decode_base64url(encoded).ok()?;
        let ticket: Ticket = serde_json::from_slice(&payload).ok()?;
        if ticket.exp <= now {
            return None;
        }
        Some(ticket)
    }
}

impl std::fmt::Debug for TicketSigner {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("TicketSigner(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signer() -> TicketSigner {
        TicketSigner::new(LocalKey::parse_encoded(&"A".repeat(43)).expect("key"))
    }

    #[test]
    fn f23_a_ticket_round_trips_and_expires() {
        let signer = signer();
        let account = Uuid::new_v4();
        let experience = Uuid::new_v4();
        let (value, ticket) = signer.mint(account, experience, 1_000, 5_000);
        assert_eq!(
            signer.open(&value, 5_001),
            Some(ticket.clone()),
            "the claims survive the round trip"
        );
        assert!(signer.open(&value, 5_000 + TICKET_TTL_SECS).is_none());
        assert_eq!(ticket.account, account);
        assert_eq!(ticket.experience, experience);
    }

    #[test]
    fn f23_a_tampered_ticket_is_refused_by_name() {
        let signer = signer();
        let (value, _) = signer.mint(Uuid::new_v4(), Uuid::new_v4(), 1_000, 5_000);
        let mut parts: Vec<&str> = value.split('.').collect();
        let forged = parts[1].replace('A', "B");
        parts[1] = &forged;
        assert!(signer.open(&parts.join("."), 5_001).is_none());
        assert!(signer.open("v1.not-a-ticket", 5_001).is_none());
    }
}
