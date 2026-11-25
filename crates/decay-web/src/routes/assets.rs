//! Immutable static assets.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::app::AppState;
use crate::routes::not_found::not_found_response;

/// Serve an asset by its path, with the hash naming the generation it came from.
pub async fn asset(
    State(state): State<AppState>,
    Path((hash, path)): Path<(String, String)>,
    request_headers: HeaderMap,
) -> Response {
    let Some(asset) = state.assets.lookup_any(&path) else {
        return not_found_response(&state, &request_headers, None);
    };
    // A page rendered before a restart still names the hash that was current then. The path identifies the file, so
    // that page keeps its stylesheet instead of losing it in the middle of a deploy; the answer is revalidated rather
    // than cached for a year, because the hash it asked for is no longer true.
    let current = asset.hash() == hash;
    let etag = format!("\"{}\"", asset.hash());
    let cache = if current {
        HeaderValue::from_static("public, max-age=31536000, immutable")
    } else {
        HeaderValue::from_static("no-cache")
    };
    if let Some(inm) = request_headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        && inm.split(',').any(|tag| tag.trim() == etag)
    {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        response.headers_mut().insert(
            header::ETAG,
            HeaderValue::from_str(&etag).unwrap_or_else(|_| HeaderValue::from_static("\"\"")),
        );
        response.headers_mut().insert(header::CACHE_CONTROL, cache);
        return response;
    }
    let mut response = Response::new(Body::from(asset.bytes().clone()));
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(asset.content_type()) {
        headers.insert(header::CONTENT_TYPE, value);
    }
    headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&asset.bytes().len().to_string())
            .unwrap_or_else(|_| HeaderValue::from_static("0")),
    );
    headers.insert(
        header::ETAG,
        HeaderValue::from_str(&etag).unwrap_or_else(|_| HeaderValue::from_static("\"\"")),
    );
    headers.insert(header::CACHE_CONTROL, cache);
    response
}
