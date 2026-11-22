//! JSON bodies for `/v1` handlers.
//!
//! Axum's own [`Json`](axum::Json) answers a malformed or mistyped body with
//! `text/plain`, which a machine client has to special-case. Every other `/v1`
//! failure is `{"error","message"}` JSON, so body failures are too.

use std::ops::{Deref, DerefMut};

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequest, Request};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

/// A parsed JSON body, or a JSON error response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApiJson<T>(pub T);

impl<T> Deref for ApiJson<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> DerefMut for ApiJson<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<S, T> FromRequest<S> for ApiJson<T>
where
    Json<T>: FromRequest<S, Rejection = JsonRejection>,
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        match Json::<T>::from_request(request, state).await {
            Ok(Json(value)) => Ok(Self(value)),
            Err(rejection) => Err(rejection_response(&rejection)),
        }
    }
}

/// The API shape for a body that could not be parsed.
fn rejection_response(rejection: &JsonRejection) -> Response {
    let (code, message) = match rejection.status() {
        StatusCode::UNSUPPORTED_MEDIA_TYPE => (
            "unsupported_media_type",
            "Send this request as application/json.",
        ),
        StatusCode::PAYLOAD_TOO_LARGE => ("payload_too_large", "The request body is too large."),
        StatusCode::UNPROCESSABLE_ENTITY => (
            "invalid_body",
            "The request body is missing a required field or has the wrong type.",
        ),
        _ => ("invalid_json", "The request body is not valid JSON."),
    };
    let body = json!({ "error": code, "message": message });
    let mut response = (rejection.status(), Json(body)).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
