//! Placeholder exchange shell.

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;

use crate::app::AppState;
use crate::templates::{ExchangeCategory, exchange_page};

/// Optional exchange category selection.
#[derive(Debug, Deserialize)]
pub struct ExchangeQuery {
    /// The selected category; unknown values fall back to Assets.
    category: Option<String>,
}

/// Render the exchange catalog shell.
pub async fn exchange(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ExchangeQuery>,
) -> Response {
    let locale = state.i18n.negotiate(
        headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|value| value.to_str().ok()),
    );
    let category = ExchangeCategory::from_query(query.category.as_deref());
    let page = exchange_page(locale, &state.i18n, &state.asset_urls, category).into_string();
    let mut response = Html(page).into_response();
    let response_headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        response_headers.insert(header::CONTENT_LANGUAGE, value);
    }
    response_headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    response_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
