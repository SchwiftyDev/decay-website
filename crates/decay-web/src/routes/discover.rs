//! Full Recommended walls for discovery, favourites, and recent surfaces.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{Html, IntoResponse, Redirect, Response};

use crate::app::AppState;
use crate::data::catalog::PAGE_LIMIT;
use crate::data::favourites::Favourites;
use crate::routes::catalog::viewer_account;
use crate::routes::catalog_pages::{card, owners_of};
use crate::routes::device::{current_session_checked, locale};
use crate::routes::not_found;
use crate::templates::{FavouritesView, favourites_page, recommended_page};

fn render(
    state: &AppState,
    headers: &HeaderMap,
    title_key: &str,
    heading_id: &str,
    path: &str,
) -> Response {
    let locale = state.i18n.negotiate(
        headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|value| value.to_str().ok()),
    );
    let page = recommended_page(
        locale,
        &state.i18n,
        &state.asset_urls,
        title_key,
        heading_id,
        path,
    )
    .into_string();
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

fn listing_title_key(slug: &str) -> Option<&'static str> {
    match slug {
        "featured" => Some("listings.featured.heading"),
        "popular" => Some("listings.popular.heading"),
        "trending" => Some("listings.trending.heading"),
        "promising" => Some("listings.promising.heading"),
        "play-with-friends" => Some("listings.play_with_friends.heading"),
        "most-returned-to" => Some("listings.most_returned_to.heading"),
        "most-earning" => Some("listings.most_earning.heading"),
        "most-rated" => Some("listings.most_rated.heading"),
        _ => None,
    }
}

/// A discovery wall reached from a listing rail heading.
pub async fn section(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(title_key) = listing_title_key(&slug) else {
        let path = format!("/discovery/{slug}");
        return not_found::not_found_response(&state, &headers, Some(&path));
    };
    let heading_id = format!("{slug}-heading");
    let path = format!("/discovery/{slug}");
    render(&state, &headers, title_key, &heading_id, &path)
}

/// The popular Recommended wall.
pub async fn popular(State(state): State<AppState>, headers: HeaderMap) -> Response {
    render(
        &state,
        &headers,
        "discover.popular.title",
        "popular-heading",
        "/discover/popular",
    )
}

/// The trending Recommended wall.
pub async fn trending(State(state): State<AppState>, headers: HeaderMap) -> Response {
    render(
        &state,
        &headers,
        "discover.trending.title",
        "trending-heading",
        "/discover/trending",
    )
}

/// The promising Recommended wall.
pub async fn promising(State(state): State<AppState>, headers: HeaderMap) -> Response {
    render(
        &state,
        &headers,
        "discover.promising.title",
        "promising-heading",
        "/discover/promising",
    )
}

/// The recommended Recommended wall.
pub async fn recommended(State(state): State<AppState>, headers: HeaderMap) -> Response {
    render(
        &state,
        &headers,
        "discover.recommended.title",
        "discover-recommended-heading",
        "/discover/recommended",
    )
}

/// Recent work is the catalog's newest view, so the old wall redirects to it rather than showing a sentence in front
/// of assets that exist.
pub async fn recent() -> Redirect {
    Redirect::permanent("/catalog?sort=recent")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_headings_resolve_to_discovery_walls() {
        for (slug, key) in [
            ("featured", "listings.featured.heading"),
            ("popular", "listings.popular.heading"),
            ("trending", "listings.trending.heading"),
            ("promising", "listings.promising.heading"),
            ("play-with-friends", "listings.play_with_friends.heading"),
            ("most-returned-to", "listings.most_returned_to.heading"),
            ("most-earning", "listings.most_earning.heading"),
            ("most-rated", "listings.most_rated.heading"),
        ] {
            assert_eq!(listing_title_key(slug), Some(key));
        }
        assert_eq!(listing_title_key("unknown"), None);
    }
}
