//! Public foundation pages.
//!
//! The home page renders what exists: the signed-in person's friends from the friendship table, and one sentence in
//! every rail where nothing is published yet. There is no sample card and no invented friend, because a card that
//! points nowhere is worse than an empty rail that says so.

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use uuid::Uuid;

use crate::app::AppState;
use crate::auth::session::{SESSION_COOKIE, Session, has_viewer_hint};
use crate::data::accounts::Accounts;
use crate::data::catalog::PgCatalog;
use crate::data::experiences::PgExperiences;
use crate::data::favourites::Favourites;
use crate::data::friends::Friends;
use crate::routes::catalog::viewer_account;
use crate::routes::catalog_pages::{card, owners_of};
use crate::routes::device::current_session_checked;
use crate::templates::{
    CatalogCard, ExperienceCardView, FriendRow, HOME_FRIEND_LIMIT, HOME_RAIL_LIMIT, HomeView,
    home_page,
};

/// Redirect the bare origin to the canonical home path.
pub async fn root() -> Redirect {
    Redirect::permanent("/home")
}

/// The home page: the support card, the real friends, and the rails that say what they do not have.
pub async fn home(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let locale = state.i18n.negotiate(
        headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|value| value.to_str().ok()),
    );
    let view = home_view(&state, &headers).await;
    let page = home_page(locale, &state.i18n, &state.asset_urls, &view).into_string();
    let mut response = Html(page).into_response();
    let response_headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        response_headers.insert(header::CONTENT_LANGUAGE, value);
    }
    response_headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    // A home page can be this reader's own: their friends, their saved assets, their waiting requests. A shared
    // cache must never hand one account's page to another, so any session marker makes the answer uncacheable.
    // Validation is not what decides this - it needs the database, and a stale cookie still means the reader expects
    // their own page.
    response_headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(if is_personal(&headers) {
            "no-store"
        } else {
            crate::render::PAGE_CACHE
        }),
    );
    response
}

/// The real part of the home page: friends and waiting requests, when somebody is signed in and a database exists.
async fn home_view(state: &AppState, headers: &HeaderMap) -> HomeView {
    let mut view = HomeView {
        experiences: recent_experiences(state).await,
        assets: recent_assets(state, viewer_account(state, headers).await).await,
        ..HomeView::default()
    };
    let Ok(Some((_token, session))) = current_session_checked(state, headers).await else {
        return view;
    };
    view.signed_in = true;
    let Some(db) = state.db.as_ref() else {
        return view;
    };
    let Some(account) = account_of(&session, db).await else {
        return view;
    };
    let friends = Friends::new(db.pool().clone());
    view.favourites = favourite_assets(state, db, account).await;
    match friends.friends(account).await {
        Ok(rows) => {
            view.friends = rows
                .into_iter()
                .take(HOME_FRIEND_LIMIT)
                .map(friend_row)
                .collect();
        }
        Err(error) => tracing::error!(error = %error, "friends could not be read for /home"),
    }
    match friends.incoming(account).await {
        Ok(rows) => view.has_requests = !rows.is_empty(),
        Err(error) => tracing::error!(error = %error, "requests could not be read for /home"),
    }
    view
}

/// The newest published experiences, which is what this platform is for.
///
/// Unlike the friends and favourites rails this needs no session: a published game is public, and
/// the home page's first section should be the same for a visitor deciding whether to sign up.
async fn recent_experiences(state: &AppState) -> Vec<ExperienceCardView> {
    let Some(db) = state.db.as_ref() else {
        return Vec::new();
    };
    match PgExperiences::new(db.pool().clone())
        .page(None, HOME_RAIL_LIMIT)
        .await
    {
        Ok(cards) => cards
            .iter()
            .map(crate::routes::experiences::card_view)
            .collect(),
        Err(error) => {
            tracing::error!(error = %error, "experiences could not be read for /home");
            Vec::new()
        }
    }
}

/// The newest published assets, which is what the Recent rail can honestly show.
async fn recent_assets(state: &AppState, viewer: Option<Uuid>) -> Vec<CatalogCard> {
    let assets = if let Some(db) = state.db.as_ref() {
        match PgCatalog::new(db.pool().clone())
            .recent(viewer, HOME_RAIL_LIMIT)
            .await
        {
            Ok(assets) => assets,
            Err(error) => {
                tracing::error!(error = %error, "recent assets could not be read for /home");
                return Vec::new();
            }
        }
    } else {
        state.catalog.recent(viewer, HOME_RAIL_LIMIT)
    };
    let owners = owners_of(state, &assets).await;
    assets.iter().map(|asset| card(asset, &owners)).collect()
}

/// The assets the person saved, which is what the Favourites rail can honestly show.
async fn favourite_assets(
    state: &AppState,
    db: &crate::data::Db,
    account: Uuid,
) -> Vec<CatalogCard> {
    let assets = match Favourites::new(db.pool().clone())
        .list(account, HOME_RAIL_LIMIT)
        .await
    {
        Ok(assets) => assets,
        Err(error) => {
            tracing::error!(error = %error, "favourites could not be read for /home");
            return Vec::new();
        }
    };
    let owners = owners_of(state, &assets).await;
    assets.iter().map(|asset| card(asset, &owners)).collect()
}

async fn account_of(session: &Session, db: &crate::data::Db) -> Option<Uuid> {
    match Accounts::new(db.pool().clone())
        .find_by_pseudonym(session.subject.as_str())
        .await
    {
        Ok(Some(account)) => Some(account.id),
        Ok(None) => None,
        Err(error) => {
            tracing::error!(error = %error, "account could not be read for /home");
            None
        }
    }
}

fn friend_row(friend: crate::data::friends::Friend) -> FriendRow {
    FriendRow {
        account: friend.account.to_string(),
        handle: friend.handle.clone(),
        display_name: friend.display_name.unwrap_or(friend.handle),
        user_number: friend.user_number.to_string(),
    }
}

/// Whether this browser presented a session, whether or not it still resolves.
///
/// The cookie's name decides, not the token: a cookie that no longer parses is still a browser that expects its own
/// page, and validating it needs the database, which is the one thing this cannot wait for.
fn is_personal(headers: &HeaderMap) -> bool {
    let cookie = headers
        .get(header::COOKIE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    cookie.split(';').any(|pair| {
        pair.trim()
            .split_once('=')
            .is_some_and(|(name, _)| name == SESSION_COOKIE)
    }) || has_viewer_hint(cookie)
}

/// The site is not indexed while it has no published games to index.
pub async fn robots() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        "User-agent: *\nDisallow: /\n",
    )
}
#[cfg(test)]
mod tests {
    use super::*;

    fn headers(cookie: Option<&str>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        if let Some(cookie) = cookie {
            headers.insert(
                header::COOKIE,
                HeaderValue::from_str(cookie).expect("cookie"),
            );
        }
        headers
    }

    /// A home page that could carry an account's friends and favourites is never cacheable by a shared cache.
    #[test]
    fn a_home_page_with_a_session_is_not_cacheable() {
        assert!(!is_personal(&headers(None)));
        assert!(!is_personal(&headers(Some("theme=dark"))));
        assert!(is_personal(&headers(Some("__Host-decay_session=stale"))));
        assert!(is_personal(&headers(Some(
            "theme=dark; __Host-decay_session=abc"
        ))));
        assert!(is_personal(&headers(Some("decay_viewer=1"))));
        // A name that merely starts the same is a different cookie.
        assert!(!is_personal(&headers(Some(
            "__Host-decay_session_backup=abc"
        ))));
    }
}
