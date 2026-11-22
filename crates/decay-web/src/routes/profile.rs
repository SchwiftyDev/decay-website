//! Profiles rendered from the account row.
//!
//! The canonical address is `/users/{number}/{handle}`, where the number is `account.user_number` and the handle is the
//! one the person chose. `/users/{number}` redirects to it, `/users/me` finds the number from the session, and a stale
//! or misspelled handle redirects to the canonical one instead of showing the same person at two addresses. A number
//! that names no live account is a real 404: profiles are not placeholders any more.
//!
//! @requirements F-02, F-04

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, Uri, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;

use crate::app::AppState;
use crate::data::accounts::{AccountRow, Accounts, check_handle};
use crate::routes::device::current_session;
use crate::routes::not_found::not_found_response;
use crate::templates::{ProfileTab, profile_page};

/// Optional profile tab selection.
#[derive(Debug, Deserialize)]
pub struct ProfileQuery {
    /// The selected tab; unknown values fall back to About.
    tab: Option<String>,
}

/// `/users/me`: send a signed-in person to their own canonical profile.
pub async fn me(State(state): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    let Some((_token, session)) = current_session(&state, &headers).await else {
        return sign_in();
    };
    let Some(account) = account_by_pseudonym(&state, session.subject.as_str()).await else {
        return not_found_response(&state, &headers, Some(uri.path()));
    };
    match account.handle.as_deref() {
        Some(handle) => redirect(&canonical(account.user_number, handle)),
        // An unfinished account has no public address yet; the viewer middleware normally sends it to `/welcome`
        // before this handler runs, so reaching here means there is nothing to show.
        None => not_found_response(&state, &headers, Some(uri.path())),
    }
}

/// `/users/{id}`: the number is enough to find a person, and it redirects to the canonical handle.
pub async fn user(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Response {
    let Some(account) = account_by_number(&state, &id).await else {
        return not_found_response(&state, &headers, Some(uri.path()));
    };
    match account.handle.as_deref() {
        Some(handle) => redirect(&canonical(account.user_number, handle)),
        None => not_found_response(&state, &headers, Some(uri.path())),
    }
}

/// `/users/{id}/{username}`: the profile itself.
pub async fn profile(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Path((id, username)): Path<(String, String)>,
    Query(query): Query<ProfileQuery>,
) -> Response {
    let Some(account) = account_by_number(&state, &id).await else {
        return not_found_response(&state, &headers, Some(uri.path()));
    };
    let Some(handle) = account.handle.as_deref() else {
        return not_found_response(&state, &headers, Some(uri.path()));
    };
    if check_handle(&username).is_err() || username != handle {
        return redirect(&canonical(account.user_number, handle));
    }
    let locale = state.i18n.negotiate(
        headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|value| value.to_str().ok()),
    );
    let display_name = account.preferred_name().unwrap_or(handle);
    let tab = ProfileTab::from_query(query.tab.as_deref());
    let is_self = viewer_number(&state, &headers).await == Some(account.user_number);
    let page = profile_page(
        locale,
        &state.i18n,
        &state.asset_urls,
        account.user_number,
        display_name,
        handle,
        is_self,
        tab,
    )
    .into_string();
    let mut response = Html(page).into_response();
    let response_headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(locale.tag()) {
        response_headers.insert(header::CONTENT_LANGUAGE, value);
    }
    response_headers.insert(header::VARY, HeaderValue::from_static("accept-language"));
    response_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The canonical profile path for an account.
fn canonical(number: i64, handle: &str) -> String {
    format!("/users/{number}/{handle}")
}

/// A temporary way in. Never cached: whether `/login` is the right answer depends on the session.
fn sign_in() -> Response {
    let mut response = Redirect::to("/login").into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// A permanent redirect that a cache is allowed to keep: the target is the only address for that person.
fn redirect(target: &str) -> Response {
    let mut response = Redirect::permanent(target).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn account_by_number(state: &AppState, raw: &str) -> Option<AccountRow> {
    let number = raw.parse::<i64>().ok().filter(|number| *number > 0)?;
    let db = state.db.as_ref()?;
    Accounts::new(db.pool().clone())
        .find_by_number(number)
        .await
        .ok()
        .flatten()
}

async fn account_by_pseudonym(state: &AppState, pseudonym: &str) -> Option<AccountRow> {
    let db = state.db.as_ref()?;
    Accounts::new(db.pool().clone())
        .find_by_pseudonym(pseudonym)
        .await
        .ok()
        .flatten()
}

async fn viewer_number(state: &AppState, headers: &HeaderMap) -> Option<i64> {
    let (_token, session) = current_session(state, headers).await?;
    account_by_pseudonym(state, session.subject.as_str())
        .await
        .map(|account| account.user_number)
}

