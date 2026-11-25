//! The retired discovery walls redirect to the catalog, and `/discover/favourites` is the real saved list.
//!
//! The walls used to render a heading and a sentence about unpublished games. There are no games in this product, so a
//! URL that used to paint an empty game surface now lands on the assets that exist.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{Html, IntoResponse, Redirect, Response};

use crate::app::AppState;
use crate::data::catalog::PAGE_LIMIT;
use crate::data::favourites::Favourites;
use crate::routes::catalog::viewer_account;
use crate::routes::catalog_pages::{card, owners_of};
use crate::routes::device::{current_session_checked, locale};
use crate::templates::{FavouritesView, favourites_page};

/// A retired listing or discovery wall now lands on the catalog.
pub async fn wall() -> Redirect {
    Redirect::permanent("/catalog")
}

/// Every `/discovery/{section}` wall is the same retired surface.
pub async fn section(Path(_section): Path<String>) -> Redirect {
    Redirect::permanent("/catalog")
}

/// Recent work is the catalog's newest view.
pub async fn recent() -> Redirect {
    Redirect::permanent("/catalog?sort=recent")
}

/// People look for their own page at `/profile`. The canonical URL carries the number and the handle, and a signed-out
/// visitor is sent on to sign-in from there, so the short path is a redirect rather than a second profile surface.
pub async fn profile() -> Redirect {
    Redirect::permanent("/users/me")
}

/// The assets this account saved, or the sentence that says there are none.
pub async fn favourites(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let locale = locale(&state, &headers);
    let signed_in = current_session_checked(&state, &headers)
        .await
        .ok()
        .flatten()
        .is_some();
    let mut cards = Vec::new();
    if let (Some(viewer), Some(db)) = (viewer_account(&state, &headers).await, state.db.as_ref()) {
        match Favourites::new(db.pool().clone())
            .list(viewer, PAGE_LIMIT)
            .await
        {
            Ok(assets) => {
                let owners = owners_of(&state, &assets).await;
                cards = assets.iter().map(|asset| card(asset, &owners)).collect();
            }
            Err(error) => tracing::error!(error = %error, "favourites could not be read"),
        }
    }
    let view = FavouritesView { signed_in, cards };
    let markup = favourites_page(locale, &state.i18n, &state.asset_urls, &view).into_string();
    let mut response = Html(markup).into_response();
    let response_headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        response_headers.insert(header::CONTENT_LANGUAGE, value);
    }
    response_headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    response_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
