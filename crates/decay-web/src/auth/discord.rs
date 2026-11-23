//! Discord sign-in: the one external provider, and never the only way back into an account.
//!
//! The flow is the code flow with PKCE. The state and the PKCE verifier live in one signed, `HttpOnly`, ten-minute
//! cookie rather than in a table, because a pending sign-in is not worth a row and a row is a thing to clean up. The
//! cookie is bound to the CSRF key under a distinct label, so a token from one purpose cannot be spent as another.
//!
//! The callback exchanges the code and reads the account's `id` from the userinfo endpoint over TLS. The snowflake id
//! is the identity; the username, the email and the avatar are deliberately not requested, not stored and not logged,
//! so this database still cannot produce a contact for a player.
//!
//! @requirements F-04, F-05

use std::fmt;
use std::time::Duration;

use axum::http::HeaderValue;
use secrecy::ExposeSecret;
use serde::Deserialize;

use crate::config::DiscordConfig;
use crate::crypto::{LocalKey, ct_eq, decode_hex, hex_lower, opaque_token, pkce_challenge};
use crate::error::{Error, Result};

/// The provider name stored beside a subject.
pub const DISCORD_PROVIDER: &str = "discord";
/// Cookie carrying the pending sign-in.
pub const OAUTH_COOKIE: &str = "decay_oauth";
/// How long a started sign-in may be finished, in seconds.
pub const OAUTH_TTL_SECS: i64 = 600;

/// A sign-in in flight: the state we will compare, the PKCE verifier we will present, and where the browser asked to
/// land afterwards.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Pending {
    /// Opaque round-trip value, echoed by the provider.
    pub state: String,
    /// PKCE verifier; only its S256 challenge travels.
    pub verifier: String,
    /// A same-site path to land on after the callback, such as `/auth/device?user_code=ABCD-EFGH`. The editor's sign-in
    /// is the reason this exists: without it, approving a device means signing in, landing on `/home`, and losing the
    /// code the editor is still waiting on.
    pub next: Option<String>,
}

impl Pending {
    /// A fresh pair from OS entropy.
    pub fn new() -> Result<Self> {
        Ok(Self {
            state: opaque_token()?,
            verifier: opaque_token()?,
            next: None,
        })
    }

    /// The `Set-Cookie` header that carries this sign-in.
    pub fn cookie(&self, key: &LocalKey) -> Result<HeaderValue> {
        let next = self.next.as_deref().unwrap_or_default();
        let mac = hex_lower(&key.keyed_hash(&[
            b"oauth",
            self.state.as_bytes(),
            self.verifier.as_bytes(),
            next.as_bytes(),
        ]));
        let value = format!("{}.{}.{}.{}", self.state, self.verifier, next, mac);
        let cookie = cookie::Cookie::build((OAUTH_COOKIE, value))
            .path("/")
            .secure(true)
            .http_only(true)
            .same_site(cookie::SameSite::Lax)
            .max_age(cookie::time::Duration::seconds(OAUTH_TTL_SECS))
            .build();
        HeaderValue::from_str(&cookie.to_string())
            .map_err(|error| Error::Config(format!("invalid oauth cookie: {error}")))
    }

    /// Read a pending sign-in back, refusing a value that was not signed for this purpose.
    #[must_use]
    pub fn parse(value: &str, key: &LocalKey) -> Option<Self> {
        let mut parts = value.split('.');
        let state = parts.next()?.to_owned();
        let verifier = parts.next()?.to_owned();
        let next = parts.next()?.to_owned();
        let mac = parts.next()?;
        if parts.next().is_some() {
            return None;
        }
        let given = decode_hex::<32>(mac).ok()?;
        let expected = key.keyed_hash(&[
            b"oauth",
            state.as_bytes(),
            verifier.as_bytes(),
            next.as_bytes(),
        ]);
        if !ct_eq(&given, &expected) {
            return None;
        }
        Some(Self {
            state,
            verifier,
            next: (!next.is_empty()).then_some(next),
        })
    }
}

/// A path the callback may send the browser to: local, absolute, and boring. The value rides in a signed cookie, but it
/// still becomes a `Location` header, so the shape is checked here rather than trusted because it was signed.
#[must_use]
pub fn safe_next(value: &str) -> Option<String> {
    if value.is_empty() || value.len() > 512 {
        return None;
    }
    if !value.starts_with('/') || value.starts_with("//") || value.contains("..") {
        return None;
    }
    let allowed = |c: char| {
        c.is_ascii_alphanumeric()
            || matches!(c, '/' | '-' | '_' | '.' | '?' | '=' | '&' | '%' | '+' | ':')
    };
    value.chars().all(allowed).then(|| value.to_owned())
}

/// Clear the pending-sign-in cookie.
pub fn clear_cookie() -> Result<HeaderValue> {
    let cookie = cookie::Cookie::build((OAUTH_COOKIE, ""))
        .path("/")
        .secure(true)
        .http_only(true)
        .same_site(cookie::SameSite::Lax)
        .max_age(cookie::time::Duration::ZERO)
        .build();
    HeaderValue::from_str(&cookie.to_string())
        .map_err(|error| Error::Config(format!("invalid oauth cookie: {error}")))
}

/// A configured Discord client.
#[derive(Clone)]
pub struct DiscordOAuth {
    config: DiscordConfig,
    key: LocalKey,
    http: reqwest::Client,
}

impl fmt::Debug for DiscordOAuth {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DiscordOAuth")
            .field("client_id", &self.config.client_id)
            .field("redirect_uri", &self.config.redirect_uri)
            .field("secret", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl DiscordOAuth {
    /// Bind a client to the key that signs its pending cookie.
    #[must_use]
    pub fn new(config: DiscordConfig, key: LocalKey) -> Self {
        Self {
            config,
            key,
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap_or_default(),
        }
    }

    /// The cookie-signing key.
    #[must_use]
    pub fn key(&self) -> &LocalKey {
        &self.key
    }

    /// A fresh pending sign-in.
    pub fn pending(&self) -> Result<Pending> {
        Pending::new()
    }

    /// Where to send the browser.
    pub fn authorize_url(&self, pending: &Pending) -> Result<String> {
        let mut url = url::Url::parse(&self.config.authorize_url)
            .map_err(|error| Error::Config(format!("auth.discord.authorize_url: {error}")))?;
        url.query_pairs_mut()
            .append_pair("client_id", &self.config.client_id)
            .append_pair("redirect_uri", &self.config.redirect_uri)
            .append_pair("response_type", "code")
            .append_pair("scope", "identify")
            .append_pair("state", &pending.state)
            .append_pair("code_challenge", &pkce_challenge(&pending.verifier))
            .append_pair("code_challenge_method", "S256")
            .append_pair("prompt", "consent");
        Ok(url.to_string())
    }

    /// Exchange an authorization code for an access token.
    pub async fn exchange(&self, code: &str, verifier: &str) -> Result<String> {
        let form = [
            ("client_id", self.config.client_id.as_str()),
            ("client_secret", self.config.client_secret.expose_secret()),
            ("code", code),
            ("grant_type", "authorization_code"),
            ("redirect_uri", self.config.redirect_uri.as_str()),
            ("code_verifier", verifier),
        ];
        let response = self
            .http
            .post(&self.config.token_url)
            .form(&form)
            .send()
            .await
            .map_err(|error| Error::Egress(format!("discord token endpoint: {error}")))?;
        if !response.status().is_success() {
            return Err(Error::Egress(format!(
                "discord token endpoint answered {}",
                response.status()
            )));
        }
        let body = response
            .bytes()
            .await
            .map_err(|error| Error::Egress(format!("discord token answer: {error}")))?;
        let answer: TokenAnswer = serde_json::from_slice(&body)
            .map_err(|error| Error::Parse(format!("discord token answer: {error}")))?;
        Ok(answer.access_token)
    }

    /// The provider's opaque subject for an access token.
    pub async fn subject(&self, access_token: &str) -> Result<String> {
        let response = self
            .http
            .get(&self.config.userinfo_url)
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|error| Error::Egress(format!("discord userinfo: {error}")))?;
        if !response.status().is_success() {
            return Err(Error::Egress(format!(
                "discord userinfo answered {}",
                response.status()
            )));
        }
        let body = response
            .bytes()
            .await
            .map_err(|error| Error::Egress(format!("discord userinfo answer: {error}")))?;
        let info: UserInfo = serde_json::from_slice(&body)
            .map_err(|error| Error::Parse(format!("discord userinfo answer: {error}")))?;
        if info.id.is_empty() || info.id.chars().count() > 128 {
            return Err(Error::Parse("discord subject is not usable".to_owned()));
        }
        Ok(info.id)
    }
}

#[derive(Deserialize)]
struct TokenAnswer {
    access_token: String,
}

#[derive(Deserialize)]
struct UserInfo {
    id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> LocalKey {
        LocalKey::parse_encoded("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA").expect("key")
    }

    fn config() -> DiscordConfig {
        DiscordConfig {
            client_id: "client".to_owned(),
            client_secret: secrecy::SecretString::from("secret".to_owned()),
            redirect_uri: "https://d8.ie/auth/discord/callback".to_owned(),
            authorize_url: "https://discord.com/oauth2/authorize".to_owned(),
            token_url: "https://discord.com/api/oauth2/token".to_owned(),
            userinfo_url: "https://discord.com/api/users/@me".to_owned(),
        }
    }

    #[test]
    #[test]
    fn f10_only_a_local_path_may_be_returned_to() {
        assert_eq!(
            safe_next("/auth/device?user_code=ABCD-EFGH").as_deref(),
            Some("/auth/device?user_code=ABCD-EFGH")
        );
        assert!(safe_next("https://evil.example/").is_none());
        assert!(safe_next("//evil.example/").is_none());
        assert!(safe_next("/a/../b").is_none());
        assert!(safe_next("home").is_none());
        assert!(safe_next("/home\r\nSet-Cookie: x=y").is_none());
    }

    #[test]
    fn f04_a_pending_cookie_round_trips_and_refuses_tampering() {
        let key = key();
        let pending = Pending::new().expect("pending");
        let header = pending.cookie(&key).expect("cookie");
        let raw = header.to_str().expect("text");
        let value = raw
            .split(';')
            .next()
            .and_then(|pair| pair.strip_prefix("decay_oauth="))
            .expect("value");
        assert_eq!(Pending::parse(value, &key).as_ref(), Some(&pending));
        let mut tampered = value.to_owned();
        tampered.push('a');
        assert!(Pending::parse(&tampered, &key).is_none());
        // The return path is signed with the rest: changing it invalidates the cookie.
        let mut with_next = pending.clone();
        with_next.next = Some("/auth/device?user_code=ABCD-EFGH".to_owned());
        let header = with_next.cookie(&key).expect("cookie");
        let raw = header.to_str().expect("text");
        let signed = raw
            .split(';')
            .next()
            .and_then(|pair| pair.strip_prefix("decay_oauth="))
            .expect("value");
        assert_eq!(Pending::parse(signed, &key).as_ref(), Some(&with_next));
        let swapped = signed.replace("user_code=ABCD", "user_code=ABCE");
        assert_ne!(swapped, signed);
        assert!(Pending::parse(&swapped, &key).is_none());
        assert!(Pending::parse(value, &LocalKey::generate().expect("other key")).is_none());
        assert!(raw.contains("HttpOnly") && raw.contains("Secure"));
    }

    #[test]
    fn f04_the_authorize_url_carries_pkce_state_and_identify() {
        let client = DiscordOAuth::new(config(), key());
        let pending = client.pending().expect("pending");
        let url = client.authorize_url(&pending).expect("url");
        assert!(url.starts_with("https://discord.com/oauth2/authorize?"));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("scope=identify"));
        assert!(url.contains(&format!("state={}", pending.state)));
        assert!(
            !url.contains(&pending.verifier),
            "the verifier never travels"
        );
    }

    #[test]
    fn f04_pkce_matches_the_rfc_vector() {
        // RFC 7636 appendix B: verifier -> S256 challenge.
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }
}
