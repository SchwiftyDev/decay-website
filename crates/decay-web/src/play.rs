//! Browser-to-client Play handoff.
//!
//! The browser carries only a single-use, short-lived, origin-bound code. The
//! code maps to an experience identity and nothing else. It is not a session,
//! not a join token and not a long-lived credential. A client exchanges it over
//! TLS with the directory.
//!
//! @requirements F-08

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};

use crate::crypto::{ct_eq, opaque_token, sha256};
use crate::error::{Error, Result};
use crate::ids::ExperienceId;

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

/// A consumed launch code. It carries an experience and no credential.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LaunchIntent {
    /// Experience to open.
    pub experience: ExperienceId,
}

/// Single-use code storage.
#[async_trait]
pub trait LaunchCodeStore: Send + Sync + fmt::Debug {
    /// Store a code until its expiry.
    async fn issue(
        &self,
        code: &LaunchCode,
        experience: ExperienceId,
        origin: &Origin,
        expires_at: i64,
    ) -> Result<()>;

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
    origin: Origin,
    expires_at: i64,
}

/// In-memory store for tests and the local foundation.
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
    async fn issue(
        &self,
        code: &LaunchCode,
        experience: ExperienceId,
        origin: &Origin,
        expires_at: i64,
    ) -> Result<()> {
        let mut codes = self
            .codes
            .lock()
            .map_err(|_| Error::Crypto("launch code store lock poisoned".to_owned()))?;
        codes.insert(
            code.hash(),
            Pending {
                experience,
                origin: origin.clone(),
                expires_at,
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
        let experience = pending.experience;
        codes.remove(&hash);
        Ok(Some(LaunchIntent { experience }))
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
    use uuid::Uuid;

    #[tokio::test]
    async fn f08_launch_code_is_single_use_and_origin_bound() {
        let store = MemoryLaunchCodeStore::new();
        let code = LaunchCode::generate().unwrap();
        let origin = Origin::parse("https://decay.example").unwrap();
        let other = Origin::parse("https://evil.example").unwrap();
        let experience = ExperienceId::new(Uuid::new_v4());
        store
            .issue(&code, experience, &origin, 2_000)
            .await
            .unwrap();

        assert!(store.consume(&code, &other, 1_500).await.unwrap().is_none());
        let intent = store.consume(&code, &origin, 1_500).await.unwrap().unwrap();
        assert_eq!(intent.experience, experience);
        assert!(
            store
                .consume(&code, &origin, 1_500)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn f08_launch_code_never_carries_a_session() {
        let store = MemoryLaunchCodeStore::new();
        let code = LaunchCode::generate().unwrap();
        let origin = Origin::parse("https://decay.example").unwrap();
        store
            .issue(&code, ExperienceId::new(Uuid::nil()), &origin, 2_000)
            .await
            .unwrap();
        let intent = store.consume(&code, &origin, 1_000).await.unwrap().unwrap();
        let debug = format!("{intent:?}");
        assert!(debug.contains("LaunchIntent"));
        assert!(!debug.to_ascii_lowercase().contains("session"));
        assert!(!debug.to_ascii_lowercase().contains("token"));
        assert!(!format!("{code:?}").contains(code.expose()));
    }

    #[tokio::test]
    async fn expired_codes_are_removed() {
        let store = MemoryLaunchCodeStore::new();
        let code = LaunchCode::generate().unwrap();
        let origin = Origin::parse("https://decay.example").unwrap();
        store
            .issue(&code, ExperienceId::new(Uuid::nil()), &origin, 1_000)
            .await
            .unwrap();
        assert!(
            store
                .consume(&code, &origin, 1_000)
                .await
                .unwrap()
                .is_none()
        );
        assert!(store.consume(&code, &origin, 999).await.unwrap().is_none());
    }

    #[test]
    fn origins_are_strict() {
        assert!(Origin::parse("https://decay.example").is_ok());
        assert!(Origin::parse("https://decay.example/path").is_err());
        assert!(Origin::parse("javascript:alert(1)").is_err());
        assert!(Origin::parse("https://user:pass@decay.example").is_err());
    }
}
