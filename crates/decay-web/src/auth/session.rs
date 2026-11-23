//! Opaque sessions.
//!
//! A browser gets 256 bits of OS entropy in a `__Host-` cookie. The database
//! stores only a SHA-256 hash of that token. A bounded in-process cache fronts
//! the store; revocation removes the cache entry before it removes the row.
//!
//! @requirements F-04

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::http::HeaderValue;
use cookie::{Cookie, SameSite};
use secrecy::{ExposeSecret, SecretString};

use crate::crypto::{opaque_token, sha256};
use crate::error::{Error, Result};
use crate::ids::Pseudonym;
use crate::time::SharedClock;

use super::session_cache::SessionCache;

/// Session cookie name. The `__Host-` prefix requires Secure, Path=/ and no
/// Domain attribute.
pub const SESSION_COOKIE: &str = "__Host-decay_session";

/// How strongly the user authenticated.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum AuthLevel {
    /// A normal authenticated session.
    Authenticated,
    /// A recent re-authentication; required for destructive actions.
    RecentlyAuthenticated,
    /// Staff access. Staff also use a separate origin and origin-bound MFA.
    Staff,
}

impl AuthLevel {
    /// Wire and database representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Authenticated => "authenticated",
            Self::RecentlyAuthenticated => "recently_authenticated",
            Self::Staff => "staff",
        }
    }

    /// Parse a stored representation. Unknown values fail closed.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "authenticated" => Some(Self::Authenticated),
            "recently_authenticated" => Some(Self::RecentlyAuthenticated),
            "staff" => Some(Self::Staff),
            _ => None,
        }
    }
}

/// Authentication methods recorded in the session (AMR).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AuthMethod {
    /// `WebAuthn` passkey.
    Passkey,
    /// Password plus a second factor where required.
    Password,
    /// Recovery flow that satisfied the strongest factor.
    Recovery,
    /// Parent or guardian channel.
    Parent,
    /// Device-bound attestation.
    Device,
    /// An external `OpenID` Connect provider.
    Oidc,
}

impl AuthMethod {
    /// Wire and database representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Passkey => "passkey",
            Self::Password => "password",
            Self::Recovery => "recovery",
            Self::Parent => "parent",
            Self::Device => "device",
            Self::Oidc => "oidc",
        }
    }

    /// Parse a stored representation. Unknown methods are dropped.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "passkey" => Some(Self::Passkey),
            "password" => Some(Self::Password),
            "recovery" => Some(Self::Recovery),
            "parent" => Some(Self::Parent),
            "device" => Some(Self::Device),
            "oidc" => Some(Self::Oidc),
            _ => None,
        }
    }
}

/// A server-side session record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Session {
    /// Public pseudonym, never the account record.
    pub subject: Pseudonym,
    /// Authentication strength.
    pub auth_level: AuthLevel,
    /// Methods used.
    pub amr: Vec<AuthMethod>,
    /// Unix seconds.
    pub issued_at: i64,
    /// Unix seconds.
    pub expires_at: i64,
    /// Unix seconds when explicitly revoked.
    pub revoked_at: Option<i64>,
}

impl Session {
    /// Whether the session may be used at `now`.
    #[must_use]
    pub fn is_valid_at(&self, now: i64) -> bool {
        self.revoked_at.is_none() && now < self.expires_at
    }
}

/// The hash stored by the session store.
#[derive(Clone, Copy, Eq, PartialEq, Hash)]
pub struct SessionHash([u8; 32]);

impl SessionHash {
    /// Wrap a digest.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Raw digest for database binding.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Reconstruct a digest read from storage.
    #[must_use]
    pub fn from_slice(bytes: &[u8]) -> Option<Self> {
        <[u8; 32]>::try_from(bytes).ok().map(Self)
    }
}

impl fmt::Debug for SessionHash {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SessionHash(<redacted>)")
    }
}

/// A bearer token shown to the browser exactly once.
#[derive(Clone)]
pub struct SessionToken(SecretString);

impl SessionToken {
    /// Generate a new token from OS entropy.
    pub fn generate() -> Result<Self> {
        Ok(Self(SecretString::from(opaque_token()?)))
    }

    /// Reconstruct from a cookie value.
    pub fn parse(value: &str) -> Result<Self> {
        if value.len() != 43
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        {
            return Err(Error::Parse("invalid session token".to_owned()));
        }
        Ok(Self(SecretString::from(value.to_owned())))
    }

    /// Store and compare the hash, never the token.
    #[must_use]
    pub fn hash(&self) -> SessionHash {
        SessionHash(sha256(self.0.expose_secret().as_bytes()))
    }

    /// Cookie value.
    #[must_use]
    pub fn expose(&self) -> &str {
        self.0.expose_secret()
    }
}

impl fmt::Debug for SessionToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SessionToken(<redacted>)")
    }
}

/// Persistence seam for sessions.
#[async_trait]
pub trait SessionStore: Send + Sync + fmt::Debug {
    /// Insert a new session.
    async fn create(&self, hash: &SessionHash, session: &Session) -> Result<()>;
    /// Find a live session.
    async fn find(&self, hash: &SessionHash, now: i64) -> Result<Option<Session>>;
    /// List every live session for one account, oldest first.
    async fn list_for(&self, subject: &Pseudonym, now: i64) -> Result<Vec<(SessionHash, Session)>>;
    /// Revoke one session.
    async fn revoke(&self, hash: &SessionHash, now: i64) -> Result<()>;
    /// Revoke every session for a pseudonym.
    async fn revoke_all(&self, subject: &Pseudonym, now: i64) -> Result<()>;
}

/// An issued token and its record.
#[derive(Clone, Debug)]
pub struct IssuedSession {
    /// Bearer token. Give it to the browser once.
    pub token: SessionToken,
    /// Server-side record.
    pub session: Session,
}

/// Session orchestration with a bounded cache.
#[derive(Debug)]
pub struct SessionManager {
    store: Arc<dyn SessionStore>,
    cache: SessionCache,
    clock: SharedClock,
}

impl SessionManager {
    /// Build a manager.
    #[must_use]
    pub fn new(store: Arc<dyn SessionStore>, cache: SessionCache, clock: SharedClock) -> Self {
        Self {
            store,
            cache,
            clock,
        }
    }

    /// Issue a session for a subject.
    pub async fn create(
        &self,
        subject: Pseudonym,
        auth_level: AuthLevel,
        amr: Vec<AuthMethod>,
        ttl_secs: i64,
    ) -> Result<IssuedSession> {
        if ttl_secs <= 0 {
            return Err(Error::Config("session ttl must be positive".to_owned()));
        }
        let token = SessionToken::generate()?;
        let now = self.clock.unix_secs();
        let session = Session {
            subject,
            auth_level,
            amr,
            issued_at: now,
            expires_at: now.saturating_add(ttl_secs),
            revoked_at: None,
        };
        self.store.create(&token.hash(), &session).await?;
        Ok(IssuedSession { token, session })
    }

    /// Resolve a token through the cache and then the store.
    pub async fn get(&self, token: &SessionToken) -> Result<Option<Session>> {
        let hash = token.hash();
        let now = self.clock.unix_secs();
        if let Some(session) = self.cache.get(&hash, now) {
            return Ok(Some(session));
        }
        let session = self.store.find(&hash, now).await?;
        if let Some(session) = &session {
            self.cache.insert(hash, session.clone(), now);
        }
        Ok(session)
    }

    /// List every live browser session for an account, oldest first.
    pub async fn list_for(&self, subject: &Pseudonym) -> Result<Vec<(SessionHash, Session)>> {
        self.store.list_for(subject, self.clock.unix_secs()).await
    }

    /// Revoke one token. The cache is invalidated first.
    pub async fn revoke(&self, token: &SessionToken) -> Result<()> {
        let hash = token.hash();
        self.cache.remove(&hash);
        self.store.revoke(&hash, self.clock.unix_secs()).await
    }

    /// Revoke every session for a subject. Used by recovery and support.
    pub async fn revoke_all(&self, subject: &Pseudonym) -> Result<()> {
        self.cache.remove_subject(subject);
        self.store.revoke_all(subject, self.clock.unix_secs()).await
    }

    /// Clear the cache. Used after a trust change.
    pub fn clear_cache(&self) {
        self.cache.clear();
    }

    /// Cached session count, for tests and diagnostics.
    #[must_use]
    pub fn cached_len(&self) -> usize {
        self.cache.len()
    }
}

/// In-memory session store for tests and local development.
#[derive(Debug, Clone)]
pub struct MemorySessionStore {
    sessions: Arc<Mutex<HashMap<SessionHash, Session>>>,
}

impl Default for MemorySessionStore {
    fn default() -> Self {
        Self::new()
    }
}

impl MemorySessionStore {
    /// Empty store.
    #[must_use]
    pub fn new() -> Self {
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

#[async_trait]
impl SessionStore for MemorySessionStore {
    async fn create(&self, hash: &SessionHash, session: &Session) -> Result<()> {
        let mut sessions = self
            .sessions
            .lock()
            .map_err(|_| Error::Crypto("session store lock poisoned".to_owned()))?;
        sessions.insert(*hash, session.clone());
        Ok(())
    }

    async fn find(&self, hash: &SessionHash, now: i64) -> Result<Option<Session>> {
        let mut sessions = self
            .sessions
            .lock()
            .map_err(|_| Error::Crypto("session store lock poisoned".to_owned()))?;
        if sessions
            .get(hash)
            .is_some_and(|session| !session.is_valid_at(now))
        {
            sessions.remove(hash);
        }
        Ok(sessions.get(hash).cloned())
    }

    async fn list_for(&self, subject: &Pseudonym, now: i64) -> Result<Vec<(SessionHash, Session)>> {
        let mut sessions = self
            .sessions
            .lock()
            .map_err(|_| Error::Crypto("session store lock poisoned".to_owned()))?;
        sessions.retain(|_, session| session.is_valid_at(now));
        let mut live: Vec<(SessionHash, Session)> = sessions
            .iter()
            .filter(|(_, session)| &session.subject == subject)
            .map(|(hash, session)| (*hash, session.clone()))
            .collect();
        live.sort_by_key(|(_, session)| (session.issued_at, session.expires_at));
        Ok(live)
    }

    async fn revoke(&self, hash: &SessionHash, now: i64) -> Result<()> {
        let mut sessions = self
            .sessions
            .lock()
            .map_err(|_| Error::Crypto("session store lock poisoned".to_owned()))?;
        if let Some(session) = sessions.get_mut(hash) {
            session.revoked_at = Some(now);
        }
        Ok(())
    }

    async fn revoke_all(&self, subject: &Pseudonym, now: i64) -> Result<()> {
        let mut sessions = self
            .sessions
            .lock()
            .map_err(|_| Error::Crypto("session store lock poisoned".to_owned()))?;
        for session in sessions.values_mut() {
            if &session.subject == subject {
                session.revoked_at = Some(now);
            }
        }
        Ok(())
    }
}

/// Build a `Set-Cookie` header for a new session.
pub fn session_cookie(token: &SessionToken, ttl_secs: i64) -> Result<HeaderValue> {
    let cookie = Cookie::build((SESSION_COOKIE, token.expose()))
        .path("/")
        .secure(true)
        .http_only(true)
        .same_site(SameSite::Lax)
        .max_age(cookie::time::Duration::seconds(ttl_secs))
        .build();
    HeaderValue::from_str(&cookie.to_string())
        .map_err(|error| Error::Config(format!("invalid session cookie: {error}")))
}

/// Viewer-hint cookie name. It says "a session exists" and nothing else, so a page can skip `/v1/me` for an
/// anonymous visitor without asking the server who they are. It carries no identity and grants nothing.
pub const VIEWER_HINT_COOKIE: &str = "decay_viewer";

/// Lifetime of the hint: the longest session the config accepts, because a hint that expires before its session
/// would turn the static chrome back into a signed-out one while the person is still signed in. It carries nothing,
/// is re-stated on every signed-in response, and is cleared on sign-out.
pub const VIEWER_HINT_TTL_SECS: i64 = 2_592_000;

/// Build the `Set-Cookie` header for the viewer hint.
pub fn viewer_hint_cookie() -> Result<HeaderValue> {
    // Deliberately readable by the page: it says "a session exists" and nothing else, which is what lets the static
    // chrome skip `/v1/me` for an anonymous visitor. It carries no identity and grants nothing, so a script reading it
    // learns only what the Sign in button already shows.
    let cookie = Cookie::build((VIEWER_HINT_COOKIE, "1"))
        .path("/")
        .secure(true)
        .http_only(false)
        .same_site(SameSite::Lax)
        .max_age(cookie::time::Duration::seconds(VIEWER_HINT_TTL_SECS))
        .build();
    HeaderValue::from_str(&cookie.to_string())
        .map_err(|error| Error::Config(format!("invalid viewer hint cookie: {error}")))
}

/// Build the `Set-Cookie` header that clears the viewer hint.
pub fn clear_viewer_hint_cookie() -> Result<HeaderValue> {
    let cookie = Cookie::build((VIEWER_HINT_COOKIE, ""))
        .path("/")
        .secure(true)
        .http_only(false)
        .same_site(SameSite::Lax)
        .max_age(cookie::time::Duration::ZERO)
        .build();
    HeaderValue::from_str(&cookie.to_string())
        .map_err(|error| Error::Config(format!("invalid viewer hint cookie: {error}")))
}

/// Build a `Set-Cookie` header that clears the session cookie.
pub fn clear_session_cookie() -> Result<HeaderValue> {
    let cookie = Cookie::build((SESSION_COOKIE, ""))
        .path("/")
        .secure(true)
        .http_only(true)
        .same_site(SameSite::Lax)
        .max_age(cookie::time::Duration::ZERO)
        .build();
    HeaderValue::from_str(&cookie.to_string())
        .map_err(|error| Error::Config(format!("invalid session cookie: {error}")))
}

/// Whether the cookie header carries the viewer hint. The hint is a hint: what it says is "a session may exist",
/// never who the session belongs to.
#[must_use]
pub fn has_viewer_hint(header: &str) -> bool {
    header.split(';').any(|pair| {
        matches!(pair.trim().split_once('='), Some((name, value))
            if name.trim() == VIEWER_HINT_COOKIE && value.trim() == "1")
    })
}

/// Extract the session token from a raw `Cookie` header without trusting it.
#[must_use]
pub fn token_from_cookie_header(header: &str) -> Option<SessionToken> {
    header.split(';').find_map(|pair| {
        let (name, value) = pair.trim().split_once('=')?;
        if name == SESSION_COOKIE {
            SessionToken::parse(value).ok()
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::session_cache::SessionCache;
    use crate::time::TestClock;

    fn manager() -> (Arc<TestClock>, SessionManager) {
        let clock = Arc::new(TestClock::at(1_000));
        let cache = SessionCache::new(100, 30, clock.clone());
        let manager =
            SessionManager::new(Arc::new(MemorySessionStore::new()), cache, clock.clone());
        (clock, manager)
    }

    #[tokio::test]
    async fn f04_tokens_are_opaque_and_hashed() {
        let (_clock, manager) = manager();
        let issued = manager
            .create(
                Pseudonym::parse("decay_fan").unwrap(),
                AuthLevel::Authenticated,
                vec![AuthMethod::Passkey],
                3_600,
            )
            .await
            .unwrap();
        assert_eq!(issued.token.expose().len(), 43);
        assert_ne!(
            issued.token.expose().as_bytes(),
            issued.token.hash().as_bytes()
        );
        assert!(!format!("{:?}", issued.token).contains(issued.token.expose()));
        let found = manager.get(&issued.token).await.unwrap().unwrap();
        assert_eq!(found.subject.as_str(), "decay_fan");
        assert_eq!(found.auth_level, AuthLevel::Authenticated);
    }

    #[tokio::test]
    async fn f04_revocation_is_immediate_in_cache() {
        let (clock, manager) = manager();
        let issued = manager
            .create(
                Pseudonym::parse("decay_fan").unwrap(),
                AuthLevel::Authenticated,
                vec![AuthMethod::Passkey],
                3_600,
            )
            .await
            .unwrap();
        assert!(manager.get(&issued.token).await.unwrap().is_some());
        assert_eq!(manager.cached_len(), 1);
        manager.revoke(&issued.token).await.unwrap();
        assert_eq!(manager.cached_len(), 0);
        assert!(manager.get(&issued.token).await.unwrap().is_none());
        clock.advance(1);
        assert!(manager.get(&issued.token).await.unwrap().is_none());
    }

    #[test]
    fn cookies_use_host_prefix_and_are_hardened() {
        let token = SessionToken::generate().unwrap();
        let header = session_cookie(&token, 3_600).unwrap();
        let value = header.to_str().unwrap();
        assert!(value.starts_with("__Host-decay_session="));
        assert!(value.contains("Secure"));
        assert!(value.contains("HttpOnly"));
        assert!(value.contains("SameSite=Lax"));
        assert!(!value.contains("Domain="));
        let parsed = token_from_cookie_header(value).unwrap();
        assert_eq!(parsed.expose(), token.expose());
        let hint = viewer_hint_cookie().unwrap();
        let hint = hint.to_str().unwrap();
        assert!(hint.starts_with("decay_viewer=1"));
        assert!(has_viewer_hint(hint));
        assert!(!has_viewer_hint("__Host-decay_session=x"));
        assert!(!hint.contains("Domain="));
        assert!(
            clear_viewer_hint_cookie()
                .unwrap()
                .to_str()
                .unwrap()
                .contains("Max-Age=0")
        );
        assert!(
            clear_session_cookie()
                .unwrap()
                .to_str()
                .unwrap()
                .contains("Max-Age=0")
        );
    }
}
