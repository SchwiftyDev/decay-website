//! HTML 404 with the same shell and security policy as every other page.

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{Html, IntoResponse, Response};

use crate::app::AppState;
use crate::templates::error_page;

/// Fallback handler.
pub async fn not_found(State(state): State<AppState>, uri: Uri, headers: HeaderMap) -> Response {
    not_found_response(&state, &headers, Some(uri.path()))
}

/// Shared by the fallback and the asset handler.
#[must_use]
pub fn not_found_response(
    state: &AppState,
    headers: &HeaderMap,
    current_path: Option<&str>,
) -> Response {
    // `/v1` is the editor's API: a machine client gets JSON, never a page of HTML it cannot parse.
    if current_path.is_some_and(|path| path == "/v1" || path.starts_with("/v1/")) {
        let body = "{\"error\":\"not_found\",\"message\":\"This resource does not exist.\"}";
        let mut response = (StatusCode::NOT_FOUND, body).into_response();
        let response_headers = response.headers_mut();
        response_headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        response_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return response;
    }
    let locale = state.i18n.negotiate(
        headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|value| value.to_str().ok()),
    );
    let page = error_page(
        404,
        locale,
        &state.i18n,
        &state.asset_urls,
        current_path,
        "error.not_found.title",
        "error.not_found.body",
    )
    .into_string();
    let mut response = (StatusCode::NOT_FOUND, Html(page)).into_response();
    let response_headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        response_headers.insert(header::CONTENT_LANGUAGE, value);
    }
    response_headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    response_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
