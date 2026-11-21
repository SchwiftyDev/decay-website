//! Browser-to-client Play handoff (P4).
//!
//! The browser carries only a single-use, short-lived, origin-bound code. The code maps to an experience identity and
//! nothing else. It is not a session, not a join token and not a long-lived credential. A client exchanges it over TLS
//! with the directory; the exchange itself is the launcher's half (A2/A4), and this module mints only what the site
//! hands over.
//!
//! A minted ticket carries a `jti`. The consumed row keeps it, which is the fact presence is later checked against
//! (`ACCOUNTS` §6): a player is present because a ticket with this `jti` was consumed, not because a client said so.
//!
//! @requirements F-08

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};
use uuid::Uuid;

use crate::crypto::{ct_eq, opaque_token, sha256};
use crate::error::{Error, Result};
use crate::ids::ExperienceId;

/// How long a launch code lives. A launcher redeeming it is one click away, so a minute is long enough for the round
/// trip and short enough that a screenshot of the page is stale before it is useful.
pub const TICKET_TTL_SECS: i64 = 60;

/// A one-time launch code.
#[derive(Clone)]
pub struct LaunchCode(SecretString);

impl LaunchCode {
    /// Generate a fresh code.
    pub fn generate() -> Result<Self> {
        Ok(Self(SecretString::from(opaque_token()?)))
    }

    /// Parse a code from a link.
    pub fn parse(value: &str) -> Result<Self> {
        if value.len() != 43
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        {
            return Err(Error::Parse("invalid launch code".to_owned()));
        }
        Ok(Self(SecretString::from(value.to_owned())))
    }

    /// Hash stored server-side.
    #[must_use]
    pub fn hash(&self) -> [u8; 32] {
        sha256(self.0.expose_secret().as_bytes())
    }

    /// Code value for the link.
    #[must_use]
    pub fn expose(&self) -> &str {
        self.0.expose_secret()
    }
}

impl fmt::Debug for LaunchCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("LaunchCode(<redacted>)")
    }
}

/// The only allowed launch origin, parsed from configuration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Origin(String);

impl Origin {
    /// Parse an http or https origin with no path, query, fragment or userinfo.
    pub fn parse(value: &str) -> Result<Self> {
        let url = url::Url::parse(value)
            .map_err(|error| Error::Parse(format!("invalid origin: {error}")))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(Error::Parse("origin must use http or https".to_owned()));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(Error::Parse(
                "origin must not contain credentials".to_owned(),
            ));
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(Error::Parse("origin must not contain a query".to_owned()));
        }
        if !url.path().is_empty() && url.path() != "/" {
            return Err(Error::Parse("origin must not contain a path".to_owned()));
        }
        Ok(Self(url.origin().ascii_serialization()))
    }

    /// Origin string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A minted launch: the code the page hands over, and the identity behind it.
#[derive(Clone, Debug)]
pub struct LaunchTicket {
    /// The single-use code.
    pub code: LaunchCode,
    /// Experience to open.
    pub experience: ExperienceId,
    /// Identity of this launch, kept by the consumed row.
    pub jti: Uuid,
    /// Unix seconds after which the code is refused.
    pub expires_at: i64,
}

impl LaunchTicket {
    /// The deep link a launcher handles: exactly `decay://join?code=<43 characters>` (D10, §3.10).
    ///
    /// Nothing else is put in the link. A URL that carries an experience id, a build or a token is a URL that leaks
    /// what it names wherever it is pasted.
    #[must_use]
    pub fn deep_link(&self) -> String {
        format!("decay://join?code={}", self.code.expose())
    }
}

/// Mint a ticket and store its hash. The code itself is never stored.
pub async fn mint(
    store: &dyn LaunchCodeStore,
    experience: ExperienceId,
    origin: &Origin,
    now: i64,
) -> Result<LaunchTicket> {
    let ticket = LaunchTicket {
        code: LaunchCode::generate()?,
        experience,
        jti: Uuid::new_v4(),
        expires_at: now.saturating_add(TICKET_TTL_SECS),
    };
    store.issue(&ticket, origin).await?;
    Ok(ticket)
}

/// A consumed launch code. It carries an experience, a `jti` and no credential.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LaunchIntent {
    /// Experience to open.
    pub experience: ExperienceId,
    /// Identity of this launch, recorded by the exchange.
    pub jti: Uuid,
}

/// Single-use code storage.
#[async_trait]
pub trait LaunchCodeStore: Send + Sync + fmt::Debug {
    /// Store a ticket's hash until its expiry.
    async fn issue(&self, ticket: &LaunchTicket, origin: &Origin) -> Result<()>;

    /// Consume a code exactly once. A mismatched origin does not burn the code.
    async fn consume(
        &self,
        code: &LaunchCode,
        origin: &Origin,
        now: i64,
    ) -> Result<Option<LaunchIntent>>;
}

#[derive(Clone, Debug)]
struct Pending {
    experience: ExperienceId,
    jti: Uuid,
    origin: Origin,
    expires_at: i64,
}

/// In-memory store for tests and the local foundation. A real deployment uses Postgres, so a restart between mint and
/// exchange does not lose the code (`ACCOUNTS` §5).
#[derive(Clone, Debug, Default)]
pub struct MemoryLaunchCodeStore {
    codes: Arc<Mutex<HashMap<[u8; 32], Pending>>>,
}

impl MemoryLaunchCodeStore {
    /// Empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl LaunchCodeStore for MemoryLaunchCodeStore {
    async fn issue(&self, ticket: &LaunchTicket, origin: &Origin) -> Result<()> {
        let mut codes = self
            .codes
            .lock()
            .map_err(|_| Error::Crypto("launch code store lock poisoned".to_owned()))?;
        codes.insert(
            ticket.code.hash(),
            Pending {
                experience: ticket.experience,
                jti: ticket.jti,
                origin: origin.clone(),
                expires_at: ticket.expires_at,
            },
        );
        Ok(())
    }

    async fn consume(
        &self,
        code: &LaunchCode,
        origin: &Origin,
        now: i64,
    ) -> Result<Option<LaunchIntent>> {
        let mut codes = self
            .codes
            .lock()
            .map_err(|_| Error::Crypto("launch code store lock poisoned".to_owned()))?;
        let hash = code.hash();
        let Some(pending) = codes.get(&hash) else {
            return Ok(None);
        };
        if pending.origin != *origin || now >= pending.expires_at {
            if now >= pending.expires_at {
                codes.remove(&hash);
            }
            return Ok(None);
        }
        let intent = LaunchIntent {
            experience: pending.experience,
            jti: pending.jti,
        };
        codes.remove(&hash);
        Ok(Some(intent))
    }
}

/// Constant-time check used by stores when comparing stored hashes.
#[must_use]
pub fn hash_matches(stored: &[u8; 32], code: &LaunchCode) -> bool {
    ct_eq(stored, &code.hash())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin() -> Origin {
        Origin::parse("https://decay.example").expect("origin")
    }

    #[tokio::test]
    async fn f08_launch_code_is_single_use_and_origin_bound() {
        let store = MemoryLaunchCodeStore::new();
        let other = Origin::parse("https://evil.example").expect("origin");
        let experience = ExperienceId::new(Uuid::new_v4());
        let ticket = mint(&store, experience, &origin(), 1_000)
            .await
            .expect("mint");

        assert!(
            store
                .consume(&ticket.code, &other, 1_010)
                .await
                .expect("consume")
                .is_none(),
            "a foreign origin does not burn the code"
        );
        let intent = store
            .consume(&ticket.code, &origin(), 1_010)
            .await
            .expect("consume")
            .expect("intent");
        assert_eq!(intent.experience, experience);
        assert_eq!(intent.jti, ticket.jti);
        assert!(
            store
                .consume(&ticket.code, &origin(), 1_010)
                .await
                .expect("consume")
                .is_none(),
            "reuse is refused"
        );
    }

    #[tokio::test]
    async fn f08_a_ticket_lives_one_minute_and_carries_a_fresh_jti() {
        let store = MemoryLaunchCodeStore::new();
        let experience = ExperienceId::new(Uuid::nil());
        let one = mint(&store, experience, &origin(), 1_000)
            .await
            .expect("mint");
        let two = mint(&store, experience, &origin(), 1_000)
            .await
            .expect("mint");
        assert_eq!(one.expires_at, 1_060);
        assert_ne!(one.jti, two.jti);
        assert_ne!(one.code.expose(), two.code.expose());
        assert!(
            store
                .consume(&one.code, &origin(), 1_060)
                .await
                .expect("consume")
                .is_none(),
            "the expiry second is already too late"
        );
        assert!(
            store
                .consume(&two.code, &origin(), 1_059)
                .await
                .expect("consume")
                .is_some()
        );
    }

    #[tokio::test]
    async fn f08_the_deep_link_names_the_action_and_the_code_only() {
        let store = MemoryLaunchCodeStore::new();
        let ticket = mint(&store, ExperienceId::new(Uuid::nil()), &origin(), 1_000)
            .await
            .expect("mint");
        let link = ticket.deep_link();
        assert_eq!(link, format!("decay://join?code={}", ticket.code.expose()));
        assert_eq!(link.matches('=').count(), 1);
        assert!(!link.contains('&'), "no second parameter rides along");
        assert!(!link.contains(&ticket.jti.to_string()));
    }

    #[tokio::test]
    async fn f08_launch_intent_never_carries_a_session() {
        let store = MemoryLaunchCodeStore::new();
        let ticket = mint(&store, ExperienceId::new(Uuid::nil()), &origin(), 1_000)
            .await
            .expect("mint");
        let intent = store
            .consume(&ticket.code, &origin(), 1_001)
            .await
            .expect("consume")
            .expect("intent");
        let debug = format!("{intent:?}");
        assert!(debug.contains("LaunchIntent"));
        assert!(!debug.to_ascii_lowercase().contains("session"));
        assert!(!debug.to_ascii_lowercase().contains("token"));
        assert!(!format!("{:?}", ticket.code).contains(ticket.code.expose()));
        assert!(!format!("{ticket:?}").contains(ticket.code.expose()));
    }

    #[test]
    fn origins_are_strict() {
        assert!(Origin::parse("https://decay.example").is_ok());
        assert!(Origin::parse("https://decay.example/path").is_err());
        assert!(Origin::parse("javascript:alert(1)").is_err());
        assert!(Origin::parse("https://user:pass@decay.example").is_err());
    }
}
