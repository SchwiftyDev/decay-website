//! Browser-to-client Play handoff (P4, extended by A4).
//!
//! The browser carries only a single-use, short-lived, origin-bound, account-bound code. The code maps to an
//! experience, an account and nothing else. It is not a session, not a join token and not a long-lived credential. A
//! launcher exchanges it over TLS with its own device chain; the exchange compares the chain's account with the code's
//! account and refuses a mismatch by name without burning the code (`ACCOUNTS` §5).
//!
//! A minted ticket carries a `jti`. The consumed row keeps it, which is the fact presence is checked against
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
use crate::ids::{ExperienceId, Pseudonym};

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
    /// The only account that may redeem it.
    pub account: Pseudonym,
    /// Identity of this launch, kept by the consumed row.
    pub jti: Uuid,
    /// Unix seconds after which the code is refused.
    pub expires_at: i64,
}

impl LaunchTicket {
    /// The deep link a launcher handles: exactly `decay://join?code=<43 characters>` (D10, §3.10).
    ///
    /// Nothing else is put in the link. A URL that carries an experience id, an account, a build or a token is a URL
    /// that leaks what it names wherever it is pasted.
    #[must_use]
    pub fn deep_link(&self) -> String {
        format!("decay://join?code={}", self.code.expose())
    }
}

/// Mint a ticket and store its hash. The code itself is never stored.
pub async fn mint(
    store: &dyn LaunchCodeStore,
    experience: ExperienceId,
    account: Pseudonym,
    origin: &Origin,
    now: i64,
) -> Result<LaunchTicket> {
    let ticket = LaunchTicket {
        code: LaunchCode::generate()?,
        experience,
        account,
        jti: Uuid::new_v4(),
        expires_at: now.saturating_add(TICKET_TTL_SECS),
    };
    store.issue(&ticket, origin).await?;
    Ok(ticket)
}

/// A consumed launch code. It carries an experience, an account, a `jti` and no credential.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LaunchIntent {
    /// Experience to open.
    pub experience: ExperienceId,
    /// The account the code was minted for.
    pub account: Pseudonym,
    /// Identity of this launch, recorded by the exchange.
    pub jti: Uuid,
}

/// The answer to a consume attempt. `Mismatch` and `Expired` do not burn a code that is still valid for its owner.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Consume {
    /// Spent by its rightful account from the right origin.
    Consumed(LaunchIntent),
    /// Wrong origin or wrong account. The code is untouched.
    Mismatch,
    /// Past its minute. The row is done.
    Expired,
    /// Never issued, or already consumed.
    Unknown,
}

/// Single-use code storage.
#[async_trait]
pub trait LaunchCodeStore: Send + Sync + fmt::Debug {
    /// Store a ticket's hash until its expiry.
    async fn issue(&self, ticket: &LaunchTicket, origin: &Origin) -> Result<()>;

    /// Consume a code exactly once, for one origin and one account. A mismatched origin or account does not burn it.
    async fn consume(
        &self,
        code: &LaunchCode,
        origin: &Origin,
        account: &Pseudonym,
        now: i64,
    ) -> Result<Consume>;
}

#[derive(Clone, Debug)]
struct Pending {
    experience: ExperienceId,
    account: Pseudonym,
    jti: Uuid,
    origin: Origin,
    expires_at: i64,
    consumed: bool,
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
                account: ticket.account.clone(),
                jti: ticket.jti,
                origin: origin.clone(),
                expires_at: ticket.expires_at,
                consumed: false,
            },
        );
        Ok(())
    }

    async fn consume(
        &self,
        code: &LaunchCode,
        origin: &Origin,
        account: &Pseudonym,
        now: i64,
    ) -> Result<Consume> {
        let mut codes = self
            .codes
            .lock()
            .map_err(|_| Error::Crypto("launch code store lock poisoned".to_owned()))?;
        let hash = code.hash();
        let Some((consumed, expires_at)) = codes.get(&hash).map(|p| (p.consumed, p.expires_at))
        else {
            return Ok(Consume::Unknown);
        };
        if consumed {
            return Ok(Consume::Unknown);
        }
        if now >= expires_at {
            codes.remove(&hash);
            return Ok(Consume::Expired);
        }
        let Some(pending) = codes.get_mut(&hash) else {
            return Ok(Consume::Unknown);
        };
        if pending.origin != *origin || &pending.account != account {
            return Ok(Consume::Mismatch);
        }
        let intent = LaunchIntent {
            experience: pending.experience,
            account: pending.account.clone(),
            jti: pending.jti,
        };
        pending.consumed = true;
        Ok(Consume::Consumed(intent))
    }
}

/// Constant-time check used by stores when comparing stored hashes.
#[must_use]
pub fn hash_matches(stored: &[u8; 32], code: &LaunchCode) -> bool {
    ct_eq(stored, &code.hash())
}

pub use crate::play_pg::PgLaunchCodeStore;

#[cfg(test)]
mod tests {
    use super::*;

    fn origin() -> Origin {
        Origin::parse("https://decay.example").expect("origin")
    }

    fn account() -> Pseudonym {
        Pseudonym::parse("moon").expect("account")
    }

    #[tokio::test]
    async fn f08_launch_code_is_single_use_origin_bound_and_account_bound() {
        let store = MemoryLaunchCodeStore::new();
        let other = Origin::parse("https://evil.example").expect("origin");
        let experience = ExperienceId::new(Uuid::new_v4());
        let ticket = mint(&store, experience, account(), &origin(), 1_000)
            .await
            .expect("mint");

        assert_eq!(
            store
                .consume(&ticket.code, &other, &account(), 1_010)
                .await
                .expect("consume"),
            Consume::Mismatch,
            "a foreign origin does not burn the code"
        );
        let stranger = Pseudonym::parse("mars").expect("account");
        assert_eq!(
            store
                .consume(&ticket.code, &origin(), &stranger, 1_010)
                .await
                .expect("consume"),
            Consume::Mismatch,
            "another account does not burn it either"
        );
        let intent = store
            .consume(&ticket.code, &origin(), &account(), 1_010)
            .await
            .expect("consume");
        let Consume::Consumed(intent) = intent else {
            panic!("the rightful account consumes it");
        };
        assert_eq!(intent.experience, experience);
        assert_eq!(intent.account, account());
        assert_eq!(intent.jti, ticket.jti);
        assert_eq!(
            store
                .consume(&ticket.code, &origin(), &account(), 1_010)
                .await
                .expect("consume"),
            Consume::Unknown,
            "replay is unknown, not a second launch"
        );
    }

    #[tokio::test]
    async fn f08_a_ticket_lives_one_minute_and_carries_a_fresh_jti() {
        let store = MemoryLaunchCodeStore::new();
        let experience = ExperienceId::new(Uuid::nil());
        let one = mint(&store, experience, account(), &origin(), 1_000)
            .await
            .expect("mint");
        let two = mint(&store, experience, account(), &origin(), 1_000)
            .await
            .expect("mint");
        assert_eq!(one.expires_at, 1_060);
        assert_ne!(one.jti, two.jti);
        assert_ne!(one.code.expose(), two.code.expose());
        assert_eq!(
            store
                .consume(&one.code, &origin(), &account(), 1_060)
                .await
                .expect("consume"),
            Consume::Expired,
            "the expiry second is already too late"
        );
        assert_eq!(
            store
                .consume(&two.code, &origin(), &account(), 1_059)
                .await
                .expect("consume")
                .clone(),
            Consume::Consumed(LaunchIntent {
                experience,
                account: account(),
                jti: two.jti,
            })
        );
    }

    #[tokio::test]
    async fn f08_the_deep_link_names_the_action_and_the_code_only() {
        let store = MemoryLaunchCodeStore::new();
        let ticket = mint(
            &store,
            ExperienceId::new(Uuid::nil()),
            account(),
            &origin(),
            1_000,
        )
        .await
        .expect("mint");
        let link = ticket.deep_link();
        assert_eq!(link, format!("decay://join?code={}", ticket.code.expose()));
        assert_eq!(link.matches('=').count(), 1);
        assert!(!link.contains('&'), "no second parameter rides along");
        assert!(!link.contains(&ticket.jti.to_string()));
        assert!(!link.contains(account().as_str()));
    }

    #[tokio::test]
    async fn f08_launch_intent_never_carries_a_session() {
        let store = MemoryLaunchCodeStore::new();
        let ticket = mint(
            &store,
            ExperienceId::new(Uuid::nil()),
            account(),
            &origin(),
            1_000,
        )
        .await
        .expect("mint");
        let Consume::Consumed(intent) = store
            .consume(&ticket.code, &origin(), &account(), 1_001)
            .await
            .expect("consume")
        else {
            panic!("consumed");
        };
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
