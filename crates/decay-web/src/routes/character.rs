//! Placeholder character customization shell.

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;

use crate::app::AppState;
use crate::templates::{CharacterTab, character_page};

/// Optional character catalog tab selection.
#[derive(Debug, Deserialize)]
pub struct CharacterQuery {
    /// The selected tab; unknown values fall back to Hair.
    tab: Option<String>,
}

/// Render the character editor shell.
pub async fn character(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<CharacterQuery>,
) -> Response {
    let locale = state.i18n.negotiate(
        headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|value| value.to_str().ok()),
    );
    let tab = CharacterTab::from_query(query.tab.as_deref());
    let page = character_page(locale, &state.i18n, &state.asset_urls, tab).into_string();
    let mut response = Html(page).into_response();
    let response_headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        response_headers.insert(header::CONTENT_LANGUAGE, value);
    }
    response_headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    response_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
