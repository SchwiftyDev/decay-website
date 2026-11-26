//! `/search` (F-25): one query over games, catalog items and people.
//!
//! The search box in the header has always posted here, and the handler behind it was the catalog's
//! page read — so a search could not find a published experience or an account, and the only way to
//! see a body was to have narrowed the catalog to that kind first. The box asks one question, so it
//! gets one answer: every kind of thing this site holds, ranked together, each result linking to the
//! page that owns it. The catalog keeps its own kind filter, which is browsing rather than searching.
//!
//! With no query the page is the form and a sentence, which is also the honest page when the site has
//! nothing to find.
//!
//! @requirements F-25, F-27

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;

use crate::app::AppState;
use crate::data::search;
use crate::error::AppError;
use crate::render::PAGE_CACHE;
use crate::routes::catalog::viewer_account;
use crate::routes::device::locale;
use crate::templates::{SearchHit, SearchView, search_page};

/// The query string the page accepts.
#[derive(Debug, Deserialize)]
pub struct SearchParams {
    /// What the person typed.
    q: Option<String>,
}

/// `GET /search`: everything matching `q`, in one list.
pub async fn search_page_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<SearchParams>,
) -> Response {
    let locale = locale(&state, &headers);
    let query = params
        .q
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);

    let mut hits: Vec<SearchHit> = Vec::new();
    if let (Some(text), Some(db)) = (query.as_deref(), state.db.as_ref()) {
        let viewer = viewer_account(&state, &headers).await;
        match search::search(db.pool(), viewer, text, search::LIMIT).await {
            Ok(found) => {
                hits = found
                    .into_iter()
                    .map(|hit| SearchHit {
                        label: hit.kind.label_key().to_owned(),
                        href: hit.href,
                        title: hit.title,
                        meta: hit.meta,
                    })
                    .collect();
            }
            Err(error) => {
                tracing::error!(error = %error, "search could not be read");
                return AppError::Unavailable.into_response();
            }
        }
    }

    let view = SearchView { query, hits };
    let mut response =
        Html(search_page(locale, &state.i18n, &state.asset_urls, &view).into_string())
            .into_response();
    let response_headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        response_headers.insert(header::CONTENT_LANGUAGE, value);
    }
    response_headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    response_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(PAGE_CACHE));
    response
}
