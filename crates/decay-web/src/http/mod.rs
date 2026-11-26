//! HTTP boundary: correlation, admission, limits, headers and health.
//!
//! Middleware order matters. Request identity first, then admission control,
//! then host/origin validation, then metrics. The security header layer wraps
//! every response, including errors.
//!
//! @requirements F-03, F-05, F-16, F-17, F-24

pub mod api_json;
pub mod client_ip;
pub mod csrf;
pub mod edge;
pub mod fault;
pub mod health;
pub mod metrics;
pub mod origin;
pub mod overload;
pub mod rate_limit;
pub mod request_id;
pub mod security_headers;
pub mod shard;
pub mod viewer;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{Method, Uri};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};

use crate::app::AppState;
use crate::error::AppError;
use crate::http::rate_limit::RequestClass;

pub use api_json::ApiJson;
pub use client_ip::{ClientIp, client_ip};
pub use csrf::require as require_csrf;
pub use health::{Readiness, live, ready};
pub use overload::Overload;
pub use rate_limit::RateLimiter;

/// Redirect a trailing-slash path to its canonical no-slash equivalent.
pub async fn trim_trailing_slash(request: Request, next: Next) -> Response {
    if let Some(location) = canonical_path(request.uri()) {
        return Redirect::permanent(&location).into_response();
    }
    next.run(request).await
}

fn canonical_path(uri: &Uri) -> Option<String> {
    let path = uri.path();
    if path.len() <= 1 || !path.ends_with('/') {
        return None;
    }
    let trimmed = path.trim_end_matches('/');
    let base = if trimmed.is_empty() { "/" } else { trimmed };
    Some(match uri.query() {
        Some(query) => format!("{base}?{query}"),
        None => base.to_owned(),
    })
}

/// Attach the static security headers to a response.
pub async fn security(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = security_headers::headers(state.settings.server.environment);
    for (name, value) in &headers {
        response.headers_mut().insert(name, value.clone());
    }
    response
}

/// Reject a foreign Host and a cross-origin write.
pub async fn guard(State(state): State<AppState>, request: Request, next: Next) -> Response {
    if let Err(error) = state.hosts.check(request.method(), request.headers()) {
        // Log what was refused, not only that something was: "cross-origin write refused" cannot tell a proxy or an
        // extension rewriting Origin apart from a page that really was served from somewhere else.
        let refused = |name: &str| {
            request
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
        };
        tracing::warn!(
            error = %error,
            method = %request.method(),
            host = refused("host"),
            origin = refused("origin"),
            site = refused("sec-fetch-site"),
            "request refused by host/origin policy"
        );
        return AppError::BadRequest.into_response();
    }
    next.run(request).await
}

/// Apply concurrency admission and source rate limits.
pub async fn admission(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let Some(_permit) = state.overload.try_enter() else {
        return AppError::Unavailable.into_response();
    };
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map_or_else(
            || SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            |connect| connect.0,
        );
    let forwarded = request
        .headers()
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok());
    let client = client_ip(peer, forwarded, &state.trusted_proxies);
    let class = if origin::is_safe(request.method()) {
        RequestClass::Read
    } else {
        RequestClass::Write
    };
    let key = format!("{}:{}", client.0, class.as_str());
    if !state.rate_limiter.check(&key, state.clock.unix_secs()) {
        if let Some(metrics) = &state.metrics {
            metrics.rate_limited();
        }
        return AppError::TooManyRequests {
            retry_after_secs: 60,
        }
        .into_response();
    }
    next.run(request).await
}

/// Ensure the request id header name is exported for downstream code.
pub use request_id::REQUEST_ID as REQUEST_ID_HEADER;

/// Convenience alias for the method class used by tests.
#[must_use]
pub fn class_for(method: &Method) -> RequestClass {
    if origin::is_safe(method) {
        RequestClass::Read
    } else {
        RequestClass::Write
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canonical(uri: &str) -> Option<String> {
        canonical_path(&uri.parse().unwrap())
    }

    #[test]
    fn trailing_slashes_have_one_canonical_target() {
        assert_eq!(canonical("/users/1/"), Some("/users/1".to_owned()));
        assert_eq!(
            canonical("/games/1/?tab=info"),
            Some("/games/1?tab=info".to_owned())
        );
        assert_eq!(canonical("/home/"), Some("/home".to_owned()));
        assert_eq!(canonical("////"), Some("/".to_owned()));
    }

    #[test]
    fn canonical_paths_are_left_alone() {
        assert_eq!(canonical("/"), None);
        assert_eq!(canonical("/users/1"), None);
    }
}
