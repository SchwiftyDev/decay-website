//! `/v1/market` (D1): the read API for assets.
//!
//! Public reads see visible assets only. A signed-in owner additionally sees their own hidden assets, which is
//! what makes a draft preview possible without a second endpoint. The cursor is `(slug, id)`, so a page is stable
//! while assets are added behind it.
//!
//! The route serves the in-memory market when no database is configured and the `PostgreSQL` query when one is.
//! Both answer the same shape, and both apply the same visibility rule, so a development run and a deployment
//! cannot disagree about what is public.
//!
//! @requirements F-25

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::app::AppState;
use crate::data::accounts::Accounts;
use crate::data::market::{MAX_PAGE_LIMIT, MarketCursor, MarketQuery, PAGE_LIMIT, PgMarket};
use crate::error::AppError;
use crate::routes::device::current_session_checked;

/// The query string `GET /v1/market` accepts.
#[derive(Debug, Deserialize)]
pub struct MarketParams {
    /// One kind registry entry.
    pub kind: Option<String>,
    /// One account's assets.
    pub owner: Option<Uuid>,
    /// Where the previous page stopped.
    pub cursor: Option<String>,
    /// A case-insensitive substring of a title or slug.
    pub q: Option<String>,
    /// How many to return, at most [`MAX_PAGE_LIMIT`].
    pub limit: Option<usize>,
}

/// The answer.
#[derive(Debug, Serialize)]
struct MarketView {
    items: Vec<ItemView>,
    next: Option<String>,
}

/// One asset as the API shows it.
#[derive(Debug, Serialize)]
struct ItemView {
    id: Uuid,
    owner: Uuid,
    slug: String,
    title: String,
    kind: String,
    moderation: &'static str,
    custody: &'static str,
    price_debucks: Option<i64>,
    license: &'static str,
    version: u32,
    content_hash: Option<String>,
    bytes: Option<i64>,
}

/// `/catalog` and everything under it: the store's address before it was named the Market. One permanent redirect,
/// because there is one page and only its name changed.
pub async fn legacy_root() -> axum::response::Response {
    axum::response::Redirect::permanent("/market").into_response()
}

/// The same redirect for a child of the old address, with the rest of the path carried across.
pub async fn legacy_endpoint(
    axum::extract::Path(rest): axum::extract::Path<String>,
) -> axum::response::Response {
    axum::response::Redirect::permanent(&format!("/market/{rest}")).into_response()
}

/// Read one page of the market.
pub async fn market_endpoint(
    State(state): State<AppState>,
    Query(params): Query<MarketParams>,
    headers: HeaderMap,
) -> Response {
    let limit = params.limit.unwrap_or(PAGE_LIMIT).clamp(1, MAX_PAGE_LIMIT);
    let query = MarketQuery {
        kind: params.kind,
        search: params
            .q
            .map(|q| q.trim().to_owned())
            .filter(|q| !q.is_empty()),
        owner: params.owner,
        viewer: viewer_account(&state, &headers).await,
        after: params.cursor.as_deref().and_then(MarketCursor::parse),
        limit,
    };

    let page = if let Some(db) = state.db.as_ref() {
        match PgMarket::new(db.pool().clone()).page(&query).await {
            Ok(Ok(page)) => page,
            Ok(Err(error)) => return refusal(&error),
            Err(error) => {
                tracing::error!(error = %error, "market could not be read");
                return AppError::Unavailable.into_response();
            }
        }
    } else {
        match state.market.page(&query) {
            Ok(page) => page,
            Err(error) => return refusal(&error),
        }
    };

    let view = MarketView {
        items: page.items.iter().map(item).collect(),
        next: page.next.map(|cursor| cursor.encode()),
    };
    no_store((StatusCode::OK, axum::Json(view)).into_response())
}

fn item(asset: &crate::data::market::Asset) -> ItemView {
    let latest = asset.latest();
    ItemView {
        id: asset.id,
        owner: asset.account_id,
        slug: asset.slug.clone(),
        title: asset.title.clone(),
        kind: asset.kind.clone(),
        moderation: asset.moderation.as_str(),
        custody: asset.custody.as_str(),
        price_debucks: asset.price_debucks,
        license: asset.license.as_str(),
        version: asset.current_version,
        content_hash: latest.map(|version| version.content_hash.clone()),
        bytes: latest.map(|version| version.bytes),
    }
}

/// The account id behind a session, when there is one. A market read is public, so a malformed or expired
/// session degrades to the public view rather than refusing the page a browser could see signed out.
pub(crate) async fn viewer_account(state: &AppState, headers: &HeaderMap) -> Option<Uuid> {
    let (_, session) = current_session_checked(state, headers).await.ok()??;
    let db = state.db.as_ref()?;
    Accounts::new(db.pool().clone())
        .find_by_pseudonym(session.subject.as_str())
        .await
        .ok()
        .flatten()
        .map(|account| account.id)
}

fn refusal(error: &crate::data::market::MarketError) -> Response {
    let body = serde_json::json!({ "error": error.to_string() });
    no_store((StatusCode::BAD_REQUEST, axum::Json(body)).into_response())
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
