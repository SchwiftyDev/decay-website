//! Public foundation pages.

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;

use crate::app::AppState;
use crate::templates::{HOME_RECOMMENDED_BATCH, home_page, listings_page, recommended_items};

/// Bounded cursor for the Recommended fragment endpoint.
#[derive(Debug, Deserialize)]
pub struct RecommendedFeedQuery {
    /// Number of placeholders already rendered on the page.
    #[serde(default)]
    offset: usize,
}

/// Redirect the bare origin to the canonical home path.
pub async fn root() -> Redirect {
    Redirect::permanent("/home")
}

/// The shell home with placeholder sections.
pub async fn home(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let locale = state.i18n.negotiate(
        headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|value| value.to_str().ok()),
    );
    let page = home_page(locale, &state.i18n, &state.asset_urls).into_string();
    let mut response = Html(page).into_response();
    let response_headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        response_headers.insert(header::CONTENT_LANGUAGE, value);
    }
    response_headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    response_headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=60"),
    );
    response
}

/// Stacked listing rails built from the Recent carousel.
pub async fn listings(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let locale = state.i18n.negotiate(
        headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|value| value.to_str().ok()),
    );
    let page = listings_page(locale, &state.i18n, &state.asset_urls).into_string();
    let mut response = Html(page).into_response();
    let response_headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        response_headers.insert(header::CONTENT_LANGUAGE, value);
    }
    response_headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    response_headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=60"),
    );
    response
}

/// A server-rendered batch of Recommended placeholders. The template caps the
/// offset and count, so an arbitrary query cannot exceed the 400-card wall.
pub async fn recommended_feed(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<RecommendedFeedQuery>,
) -> Response {
    let locale = state.i18n.negotiate(
        headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|value| value.to_str().ok()),
    );
    let fragment =
        recommended_items(locale, &state.i18n, query.offset, HOME_RECOMMENDED_BATCH).into_string();
    let mut response = Html(fragment).into_response();
    let response_headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        response_headers.insert(header::CONTENT_LANGUAGE, value);
    }
    response_headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    response_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The site is not indexed while it only has placeholder surfaces.
pub async fn robots() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        "User-agent: *\nDisallow: /\n",
    )
}
