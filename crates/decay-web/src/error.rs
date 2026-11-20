//! Error taxonomy.
//!
//! Internal errors never reach a browser verbatim. [`AppError`] exposes a
//! stable, non-sensitive code and a status; logs keep the diagnostic detail.

use std::borrow::Cow;

use axum::Json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use thiserror::Error;

/// Errors that can stop the process or a background service.
#[derive(Debug, Error)]
pub enum Error {
    /// Invalid or missing configuration.
    #[error("configuration error: {0}")]
    Config(String),
    /// Filesystem failure.
    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),
    /// Postgres failure.
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    /// A migration could not be applied.
    #[error("migration error: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),
    /// A cryptographic primitive failed.
    #[error("crypto error: {0}")]
    Crypto(String),
    /// A parsed document was invalid.
    #[error("parse error: {0}")]
    Parse(String),
    /// A state transition conflicts with the current state.
    #[error("conflict: {0}")]
    Conflict(String),
    /// A media type or file signature is not accepted.
    #[error("unsupported media: {0}")]
    UnsupportedMedia(String),
    /// An outbound request violated the egress policy.
    #[error("egress error: {0}")]
    Egress(String),
    /// An invariant inside the process failed.
    #[error("internal error: {0}")]
    Internal(String),
    /// The service is not configured for the requested operation.
    #[error("{0} is not configured")]
    NotConfigured(&'static str),
}

/// Convenient result alias for service and startup code.
pub type Result<T> = std::result::Result<T, Error>;

/// A safe, client-facing HTTP error.
#[derive(Debug, Error)]
pub enum AppError {
    /// The request was malformed.
    #[error("bad request")]
    BadRequest,
    /// Authentication is required.
    #[error("authentication required")]
    Unauthorized,
    /// The principal may not perform the action.
    #[error("forbidden")]
    Forbidden,
    /// The resource does not exist.
    #[error("not found")]
    NotFound,
    /// The method is not allowed for this path.
    #[error("method not allowed")]
    MethodNotAllowed,
    /// The body exceeded the configured boundary.
    #[error("payload too large")]
    PayloadTooLarge,
    /// A rate limit or concurrency limit shed the request.
    #[error("too many requests")]
    TooManyRequests {
        /// Suggested wait, in seconds.
        retry_after_secs: u64,
    },
    /// A dependency is unavailable and the path fails closed.
    #[error("service unavailable")]
    Unavailable,
    /// An unexpected internal failure.
    #[error("internal error")]
    Internal,
}

impl AppError {
    /// Stable machine-readable code. These are safe to log and to show.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::BadRequest => "bad_request",
            Self::Unauthorized => "unauthorized",
            Self::Forbidden => "forbidden",
            Self::NotFound => "not_found",
            Self::MethodNotAllowed => "method_not_allowed",
            Self::PayloadTooLarge => "payload_too_large",
            Self::TooManyRequests { .. } => "too_many_requests",
            Self::Unavailable => "service_unavailable",
            Self::Internal => "internal_error",
        }
    }

    /// HTTP status for the error.
    #[must_use]
    pub const fn status(&self) -> StatusCode {
        match self {
            Self::BadRequest => StatusCode::BAD_REQUEST,
            Self::Unauthorized => StatusCode::UNAUTHORIZED,
            Self::Forbidden => StatusCode::FORBIDDEN,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::MethodNotAllowed => StatusCode::METHOD_NOT_ALLOWED,
            Self::PayloadTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            Self::TooManyRequests { .. } => StatusCode::TOO_MANY_REQUESTS,
            Self::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            Self::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    /// Human-facing fallback text. Deliberately terse and non-sensitive.
    #[must_use]
    pub const fn public_message(&self) -> &'static str {
        match self {
            Self::BadRequest => "The request could not be understood.",
            Self::Unauthorized => "Sign in to continue.",
            Self::Forbidden => "You do not have access to this resource.",
            Self::NotFound => "This page does not exist.",
            Self::MethodNotAllowed => "That method is not allowed here.",
            Self::PayloadTooLarge => "The request is too large.",
            Self::TooManyRequests { .. } => "Please slow down and try again.",
            Self::Unavailable => "This is temporarily unavailable.",
            Self::Internal => "Something went wrong.",
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = self.status();
        let retry_after = match self {
            Self::TooManyRequests { retry_after_secs } => Some(retry_after_secs),
            _ => None,
        };
        let body = json!({
            "error": self.code(),
            "message": self.public_message(),
        });
        let mut response = (status, Json(body)).into_response();
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        if let Some(seconds) = retry_after
            && let Ok(value) = HeaderValue::from_str(&seconds.to_string())
        {
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
        response
    }
}

/// Internal result alias for HTTP handlers.
pub type AppResult<T> = std::result::Result<T, AppError>;

/// Convert an internal error into a safe response while logging the detail.
pub fn internal(error: &Error) -> AppError {
    tracing::error!(error = %error, "internal failure");
    AppError::Internal
}

/// Convert a store error into a fail-closed response.
pub fn unavailable(error: &impl std::fmt::Display) -> AppError {
    tracing::error!(error = %error, "dependency unavailable");
    AppError::Unavailable
}

/// A borrowed or owned display string with no allocation in the common case.
pub type Text = Cow<'static, str>;
