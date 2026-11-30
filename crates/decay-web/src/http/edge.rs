//! Edge authentication: the origin refuses a request that did not come through the Worker (P2, D4).
//!
//! The Worker is the only public door once P2 lands. A request that reaches the Fly hostname directly is either
//! a scanner or an attempt to skip the Worker's map, so the origin answers 404 and logs the miss - it never
//! explains that it is the origin. The signature is HMAC-SHA256 over the method, the path, the body digest and a
//! timestamp, separated by newlines; the timestamp bounds replay to [`MAX_SKEW_SECS`], and the body digest means a
//! captured header cannot carry different bytes to the same path inside that window. `HMAC-SHA256` rather than
//! [`LocalKey::keyed_hash`] because the signer is a Cloudflare Worker, and `WebCrypto` has no `BLAKE3`.
//!
//! Buffering the body to hash it is bounded by `security.max_body_bytes` and only happens on dynamic paths, which
//! are the ones that carry a form or a `/v1` command. A rendered page never comes through here.
//!
//! When no key is configured the check is off, which is the development and test state. Production refuses to
//! start without a key (see `config::validate_production`), so "off" is never a production accident.
//!
//! @requirements F-03, F-05

use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderValue, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::app::AppState;
use crate::crypto::{LocalKey, ct_eq, decode_hex, hex_lower, sha256};
use crate::error::AppError;

/// Header carrying the signature.
pub const SIGNATURE_HEADER: &str = "x-decay-edge";
/// Header carrying the Unix seconds the signature was made for.
pub const TIMESTAMP_HEADER: &str = "x-decay-edge-ts";
/// How far a signature's clock may differ from the origin's.
pub const MAX_SKEW_SECS: i64 = 60;

/// Paths the origin serves itself: sessions, account pages, the play endpoint, moderation.
///
/// A rendered page is in the manifest, so anything here is by definition dynamic. The list is a prefix test
/// rather than a router table because a table is a second inventory that drifts from `routes::router`.
///
/// Health probes are deliberately absent: the platform checks the origin directly, so they are D4's named
/// exception rather than a path the Worker has to sign.
pub const DYNAMIC_PREFIXES: &[&str] = &[
    "/login",
    "/signup",
    "/signout",
    // The profile step a Discord sign-in lands on: it reads a session and answers with that account's own form.
    "/welcome",
    // Settings are session-scoped account state; the static site has no copy of them.
    "/settings",
    // The product pages read the market, the account's saved assets, the look record or the friendship table. The
    // static tree holds copy pages only, so these come from the origin even though they render HTML.
    "/market",
    "/catalog",
    // The games list and one game's page read the publish path and mint launch codes, so the origin owns
    // them for the same reason it owns the market.
    "/games",
    "/experiences",
    "/listings",
    "/recent",
    "/discover",
    "/search",
    "/character",
    "/friends",
    "/auth/",
    "/v1/",
    "/admin/",
    "/static/",
    // The home page is the account's own page: it names their friends and their saved assets, and no snapshot can.
    // The origin serves it; the anonymous answer is the same page for everybody, so it stays cacheable at the edge.
    "/home",
    // The root is the origin's permanent redirect to `/home`. Leaving it on the static host would send a signed-in
    // reader to the snapshot the redirect exists to avoid.
    "/",
    // Profiles are rendered from the database, so the origin owns them.
    "/users/",
    // The short name people type for their own page. It is a redirect to `/users/me`, and it has to reach the origin
    // for the same reason the canonical profile does: the static tree has no copy of it and would answer its 404.
    "/profile",
];

/// Whether a path must come through the edge.
#[must_use]
pub fn is_dynamic(path: &str) -> bool {
    DYNAMIC_PREFIXES.iter().any(|prefix| {
        if *prefix == "/" {
            // The root is one page, not a directory of them: stripped, `/` would be the empty prefix and every path
            // would come through here.
            path == "/"
        } else if let Some(prefix) = prefix.strip_suffix('/') {
            // A directory prefix owns everything under it.
            path == prefix || path.starts_with(&format!("{prefix}/"))
        } else {
            // A page prefix owns itself and its children, never a word that merely starts the same.
            path == *prefix || path.starts_with(&format!("{prefix}/"))
        }
    })
}

/// The body digest the signature binds: lowercase hex SHA-256, empty body included.
#[must_use]
pub fn body_digest(bytes: &[u8]) -> String {
    hex_lower(&sha256(bytes))
}

/// Signs and verifies edge requests with the shared secret.
#[derive(Clone)]
pub struct EdgeSigner {
    key: LocalKey,
}

impl EdgeSigner {
    /// Bind a signer.
    #[must_use]
    pub fn new(key: LocalKey) -> Self {
        Self { key }
    }

    /// The signature for one request: lowercase hex HMAC-SHA256 over method, path, body digest and timestamp.
    ///
    /// Hex rather than base64url because every other digest this crate compares is hex, and one encoding is one
    /// thing to get wrong. The input string is spelled out once so the Worker's copy cannot drift from it.
    #[must_use]
    pub fn sign(&self, method: &str, path: &str, body_digest: &str, timestamp: i64) -> String {
        hex_lower(
            &self
                .key
                .hmac_sha256(&[signing_input(method, path, body_digest, timestamp).as_bytes()]),
        )
    }

    /// Verify a presented signature. A stale timestamp is a refusal even when the digest matches.
    #[must_use]
    pub fn verify(
        &self,
        method: &str,
        path: &str,
        body_digest: &str,
        timestamp: &str,
        signature: &str,
        now: i64,
    ) -> bool {
        let Ok(stamp) = timestamp.parse::<i64>() else {
            return false;
        };
        if (now - stamp).abs() > MAX_SKEW_SECS {
            return false;
        }
        let Ok(given) = decode_hex::<32>(signature) else {
            return false;
        };
        let expected = self
            .key
            .hmac_sha256(&[signing_input(method, path, body_digest, stamp).as_bytes()]);
        ct_eq(&given, &expected)
    }
}

/// The bytes both ends sign: `METHOD\nPATH\nBODY_DIGEST\nTIMESTAMP`.
///
/// `/deploy/cloudflare/worker/src/index.js` builds the identical string, so a change here is a Worker change.
fn signing_input(method: &str, path: &str, body_digest: &str, timestamp: i64) -> String {
    format!("{method}\n{path}\n{body_digest}\n{timestamp}")
}

/// Refuse a dynamic request that did not come through the Worker.
pub async fn require(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let Some(edge) = state.edge.as_ref() else {
        return next.run(request).await;
    };
    let path = request.uri().path().to_owned();
    if !is_dynamic(&path) {
        return next.run(request).await;
    }

    let limit = state.settings.security.max_body_bytes;
    let (parts, body) = request.into_parts();
    let Ok(bytes) = to_bytes(body, limit).await else {
        return AppError::PayloadTooLarge.into_response();
    };
    let method = parts.method.as_str().to_owned();
    let timestamp = parts
        .headers
        .get(TIMESTAMP_HEADER)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let signature = parts
        .headers
        .get(SIGNATURE_HEADER)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let digest = body_digest(&bytes);
    if edge.verify(&method, &path, &digest, timestamp, signature, state.now()) {
        return next
            .run(Request::from_parts(parts, Body::from(bytes)))
            .await;
    }

    tracing::warn!(path = %path, "request refused: not signed by the edge");
    // Not 403: the origin must not confirm that it is the origin.
    let mut response = AppError::NotFound.into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signer() -> EdgeSigner {
        EdgeSigner::new(
            LocalKey::parse_encoded("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA").expect("key"),
        )
    }

    #[test]
    fn f03_a_signed_request_verifies_and_a_changed_path_does_not() {
        let edge = signer();
        let now = 1_795_219_200;
        let digest = body_digest(b"");
        let signature = edge.sign("POST", "/login", &digest, now);
        assert!(edge.verify("POST", "/login", &digest, &now.to_string(), &signature, now));
        assert!(!edge.verify(
            "POST",
            "/signup",
            &digest,
            &now.to_string(),
            &signature,
            now
        ));
        assert!(!edge.verify("GET", "/login", &digest, &now.to_string(), &signature, now));
    }

    #[test]
    fn f03_a_different_body_cannot_ride_a_captured_header() {
        let edge = signer();
        let now = 1_795_219_200;
        let signed = edge.sign("POST", "/signup", &body_digest(b"name=moon"), now);
        assert!(edge.verify(
            "POST",
            "/signup",
            &body_digest(b"name=moon"),
            &now.to_string(),
            &signed,
            now
        ));
        assert!(!edge.verify(
            "POST",
            "/signup",
            &body_digest(b"name=admin"),
            &now.to_string(),
            &signed,
            now
        ));
    }

    #[test]
    fn f03_a_replayed_signature_expires() {
        let edge = signer();
        let now = 1_795_219_200;
        let digest = body_digest(b"");
        let signature = edge.sign("POST", "/login", &digest, now);
        assert!(edge.verify(
            "POST",
            "/login",
            &digest,
            &now.to_string(),
            &signature,
            now + MAX_SKEW_SECS
        ));
        assert!(!edge.verify(
            "POST",
            "/login",
            &digest,
            &now.to_string(),
            &signature,
            now + MAX_SKEW_SECS + 1
        ));
        let older = now - MAX_SKEW_SECS - 1;
        assert!(!edge.verify(
            "POST",
            "/login",
            &digest,
            &older.to_string(),
            &edge.sign("POST", "/login", &digest, older),
            now
        ));
    }

    #[test]
    fn f03_a_malformed_signature_is_refused_rather_than_parsed() {
        let edge = signer();
        let now = 1_795_219_200;
        let digest = body_digest(b"");
        assert!(!edge.verify("POST", "/login", &digest, &now.to_string(), "not-hex", now));
        assert!(!edge.verify("POST", "/login", &digest, &now.to_string(), "", now));
        assert!(!edge.verify(
            "POST",
            "/login",
            &digest,
            "nope",
            &edge.sign("POST", "/login", &digest, now),
            now
        ));
    }

    #[test]
    fn f02_the_dynamic_prefixes_are_exact_or_prefixed() {
        assert!(is_dynamic("/login"));
        assert!(is_dynamic("/login/"));
        assert!(is_dynamic("/v1/me/presence"));
        assert!(is_dynamic("/home"));
        assert!(is_dynamic("/home/"));
        // The root is a page the origin owns, not a directory of them.
        assert!(is_dynamic("/"));
        assert!(!is_dynamic("/homebrew"));
        assert!(!is_dynamic("/loginfo"));
        // A page prefix owns its children, never a word that merely starts the same.
        assert!(is_dynamic("/home/preferences"));
        assert!(!is_dynamic("/marketplace"));
        assert!(!is_dynamic("/loginfo"));
        assert!(is_dynamic("/signup/confirm"));
        // The origin's own stylesheets live here, so the edge signs and forwards them too.
        assert!(is_dynamic("/static/abc/site.css"));
        assert!(is_dynamic("/users/1/placeholder-username"));
        assert!(is_dynamic("/market"));
        assert!(is_dynamic("/market/00000000-0000-0000-0000-000000000000"));
        assert!(is_dynamic("/search"));
        assert!(is_dynamic("/friends/requests"));
        assert!(!is_dynamic("/marketplace"));
        // The platform's own health checks reach the origin directly (D4's exception).
        assert!(!is_dynamic("/healthz"));
        assert!(!is_dynamic("/readyz"));
    }
}
